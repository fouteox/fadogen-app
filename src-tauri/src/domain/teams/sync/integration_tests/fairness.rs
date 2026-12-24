use super::*;

/// How long a change may take to arrive and still prove that no stalled fetch held it up:
/// those end long after. The encryption of a debug build takes seconds of it on a busy
/// machine.
const WHILE_STALLED: Duration = Duration::from_secs(blob_transfer::FETCH_TIMEOUT.as_secs() / 2);

/// A member whose announced provider takes the request and never answers holds up only
/// its own fetch: the admin's next change still reaches the other device at once.
#[tokio::test]
async fn a_stalled_provider_does_not_delay_another_members_announcement() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(
        &TeamService::with_key(a_db.clone(), secret.clone()),
        &team,
        &member_secret,
        TeamRole::Member,
    )
    .await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let stalling = RecordingProvider::stalling();
    let provider = devices.provider(stalling.clone()).await;

    // A member announces a blob that only a provider that never answers holds...
    let member = TeamService::signing_keypair_from_secret(&member_secret).unwrap();
    let stalled = crypto::sha256_hex(b"stalled");
    devices
        .sender
        .broadcast(announcement(
            &team,
            &member,
            1_000,
            &stalled,
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the second device must fetch the stalled blob",
        async || stalling.requested().contains(&stalled),
    )
    .await;
    // ...and the admin changes the team while that fetch hangs.
    let blob = change(&devices.a, &devices.a_db, &team, &secret).await;
    eventually(
        WHILE_STALLED,
        "a provider that never answers must not hold up the admin's change",
        async || stored(&devices.b_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// Announcements from identities the team does not know, each naming a provider that
/// never answers, do not hold up a member's change either.
#[tokio::test]
async fn a_flood_of_unknown_signers_does_not_delay_a_member_announcement() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let stalling = RecordingProvider::stalling();
    let provider = devices.provider(stalling.clone()).await;

    for seed in 1..=16u8 {
        devices
            .sender
            .broadcast(announcement(
                &team,
                &SigningKey::from_bytes(&[seed; 32]),
                1_000,
                &crypto::sha256_hex(&[seed]),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }
    eventually(
        Duration::from_secs(10),
        "the second device must take up the flood",
        async || !stalling.requested().is_empty(),
    )
    .await;
    let blob = change(&devices.a, &devices.a_db, &team, &secret).await;
    eventually(
        WHILE_STALLED,
        "identities the team does not know must not hold up a member's change",
        async || stored(&devices.b_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// The announcement of a removal tombstone for the member whose base64 signing identity is
/// `recipient`, served by `provider`, that `signer` sends for `team`.
fn tombstone_announcement(
    team: &str,
    signer: &SigningKey,
    recipient: &str,
    blob_hash: &str,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    let blob = protocol::AnnouncedBlob {
        version: 1_000,
        blob_hash: blob_hash.to_string(),
        size: 1_024,
    };
    let announcement = protocol::SyncMessage::announce(
        team,
        next_sequence(),
        blob,
        provider,
        Some(recipient.to_string()),
        signer,
    );
    serde_json::to_vec(&announcement).unwrap().into()
}

/// A member whose two lanes both hold a stalled fetch, another member with a stalled fetch
/// and an identity the team does not know take no more than their share of the device's
/// fetches: the admin's change still reaches the other device at once.
#[tokio::test]
async fn a_member_with_stalled_lanes_leaves_room_for_the_admins_change() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(a_db.clone(), secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    let other_member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&teams, &team, &member_secret, TeamRole::Member).await;
    add_member(&teams, &team, &other_member_secret, TeamRole::Member).await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let stalling = RecordingProvider::stalling();
    let provider = devices.provider(stalling.clone()).await;
    let provider_id = provider.endpoint().id();

    let member = TeamService::signing_keypair_from_secret(&member_secret).unwrap();
    let other_member = TeamService::signing_keypair_from_secret(&other_member_secret).unwrap();
    let stalled: Vec<String> = [
        "member blob",
        "member tombstone",
        "other member blob",
        "unknown",
    ]
    .iter()
    .map(|name| crypto::sha256_hex(name.as_bytes()))
    .collect();
    for message in [
        announcement(&team, &member, 1_000, &stalled[0], provider_id),
        tombstone_announcement(
            &team,
            &member,
            &identity_of(&secret),
            &stalled[1],
            provider_id,
        ),
        announcement(&team, &other_member, 1_000, &stalled[2], provider_id),
        announcement(
            &team,
            &SigningKey::from_bytes(&[7; 32]),
            1_000,
            &stalled[3],
            provider_id,
        ),
    ] {
        devices.sender.broadcast(message).await.unwrap();
    }
    eventually(
        Duration::from_secs(10),
        "the second device must start a fetch for each member and the shared lane",
        async || {
            let requested = stalling.requested();
            // The first member can hold only one place across its two kinds of blob.
            (requested.contains(&stalled[0]) || requested.contains(&stalled[1]))
                && requested.contains(&stalled[2])
                && requested.contains(&stalled[3])
        },
    )
    .await;
    let blob = change(&devices.a, &devices.a_db, &team, &secret).await;
    eventually(
        WHILE_STALLED,
        "stalled fetches must leave a place for the admin's change",
        async || stored(&devices.b_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    provider.shutdown().await.unwrap();
    devices.stop().await;
}
