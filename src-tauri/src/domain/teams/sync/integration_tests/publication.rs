use super::*;

/// Digests of the blobs announced on a topic, as a plain gossip peer receives them.
pub(super) type AnnouncedDigests = Arc<std::sync::Mutex<Vec<String>>>;

/// A plain gossip peer of `topic` that records the digest of every blob announced on it,
/// and broadcasts what a test hands it.
pub(super) async fn announcement_observer(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (
    Router,
    GossipSender,
    AnnouncedDigests,
    tokio::task::JoinHandle<()>,
) {
    let (router, subscription) = topic_peer(topic, devices, lookups).await;
    let (sender, mut messages) = subscription.split();
    let digests = AnnouncedDigests::default();
    let recorded = digests.clone();
    let recorder = tokio::spawn(async move {
        while let Some(Ok(event)) = messages.next().await {
            if let iroh_gossip::Event::Received(message) = event
                && let Ok(announcement) =
                    serde_json::from_slice::<protocol::SyncMessage>(&message.content)
            {
                recorded.lock().unwrap().push(announcement.blob_hash);
            }
        }
    });
    (router, sender, digests, recorder)
}

/// A device that stores a newer blob before announcing an older one announces the newer
/// one alone: peers would otherwise order the older one after it, under its later sequence.
#[tokio::test]
async fn a_blob_replaced_before_its_announcement_is_not_announced() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let (device, lookup) = replica(quiet(), &db, &secret).await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let (observer, _sender, announced, _recorder) =
        announcement_observer(&topic, &[&device], &[&lookup]).await;
    // Both blobs are stored before either is announced, the older one first.
    let mut sealed = Vec::new();
    for change in ["First change", "Second change"] {
        let ((), blob) = teams
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(change.into());
                Ok(())
            })
            .await
            .unwrap();
        sealed.push(blob);
    }
    let [(older, older_version), (newer, newer_version)] = sealed.try_into().unwrap();
    device
        .broadcast_blob(&team, &older, older_version, &secret)
        .await
        .unwrap();
    device
        .broadcast_blob(&team, &newer, newer_version, &secret)
        .await
        .unwrap();
    let newer_hash = crypto::sha256_hex(newer.as_bytes());
    eventually(
        Duration::from_secs(10),
        "the newer blob must be announced",
        async || announced.lock().unwrap().contains(&newer_hash),
    )
    .await;
    // Gossip delivers the announcements of one sender in order, so an announcement of the
    // older blob would have arrived first.
    let digests = announced.lock().unwrap().clone();
    assert!(
        !digests.contains(&crypto::sha256_hex(older.as_bytes())),
        "{digests:?}"
    );
    observer.shutdown().await.unwrap();
    device.stop().await.unwrap();
}

/// A device whose command announces a blob only once a newer one replaced it keeps
/// announcing the stored blob under the version that blob signs, so that a peer
/// connecting afterwards applies it.
#[tokio::test]
async fn a_peer_connecting_after_a_late_announcement_applies_the_stored_blob() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let teams = TeamService::with_key(a_db.clone(), secret.clone());
    let mut sealed = Vec::new();
    for change in ["First change", "Second change"] {
        let ((), blob) = teams
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(change.into());
                Ok(())
            })
            .await
            .unwrap();
        sealed.push(blob);
    }
    let [(older, older_version), (newer, newer_version)] = sealed.try_into().unwrap();
    let (a, a_lookup) = replica(quiet(), &a_db, &secret).await;
    let (b, b_lookup) = replica(quiet(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    // The newer blob is announced first, then the command that stored the older one
    // announces it too late.
    a.broadcast_blob(&team, &newer, newer_version, &secret)
        .await
        .unwrap();
    a.broadcast_blob(&team, &older, older_version, &secret)
        .await
        .unwrap();
    // A device that missed both connects afterwards.
    b.subscribe_team(&quiet(), &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "the connecting device must apply the stored blob",
        async || stored(&b_db, &team).await.as_deref() == Some(newer.as_str()),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A device announces again a stored blob whose version nothing recorded, such as one a
/// command persisted while its announcement failed, under the version it reads from that
/// blob, so that a peer connecting afterwards applies it.
#[tokio::test]
async fn a_stored_blob_without_a_recorded_version_reaches_a_connecting_peer() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let teams = TeamService::with_key(a_db.clone(), secret.clone());
    // A change persists, and no announcement records its version.
    let ((), (changed, _)) = teams
        .mutate_as_admin(&team, |payload, _| {
            payload.description = Some("Changed without an announcement".into());
            Ok(())
        })
        .await
        .unwrap();
    let (a, a_lookup) = replica(quiet(), &a_db, &secret).await;
    let (b, b_lookup) = replica(quiet(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&quiet(), &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "the connecting device must apply the stored blob",
        async || stored(&b_db, &team).await.as_deref() == Some(changed.as_str()),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
