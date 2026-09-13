//! Real loopback QUIC/gossip through the production subscription and listener.
use super::*;
use crate::domain::servers::deployment::{
    secrets::{IncidentKind, IncidentScope, SecretStatus, SiteSecretService},
    shared::DeploymentSiteService,
    shared_tests,
};
use crate::domain::servers::{model::AddCustomServerParams, service::ServerService};
use crate::domain::teams::{repository::TeamRepository, service::TeamService};
use futures_lite::StreamExt;
use iroh::{address_lookup::memory::MemoryLookup, protocol::Router};
use iroh_gossip::{ALPN, net::Gossip};
use std::time::Duration;

/// A device serving the team blobs of `db`, decrypted with `secret`, wired like
/// `transport::spawn_transport`.
async fn replica(
    emitter: EventEmitter,
    db: &SqlitePool,
    secret: &str,
) -> (SyncState, MemoryLookup) {
    let (endpoint, lookup) = loopback_endpoint().await;
    let gossip = Gossip::builder()
        .max_message_size(super::protocol::MAX_SYNC_MESSAGE_BYTES)
        .spawn(endpoint.clone());
    let published = blob_transfer::PublishedBlobs::default();
    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .accept(
            blob_transfer::TEAM_BLOB_ALPN,
            blob_transfer::BlobServer::new(published.clone(), db.clone()).with_secret_key(secret),
        )
        .spawn();
    (
        SyncState {
            endpoint,
            gossip,
            router,
            published,
            topics: Arc::new(RwLock::new(HashMap::new())),
            blob_versions: Arc::new(RwLock::new(HashMap::new())),
            invite: crate::domain::teams::invite::InviteHandler::new(emitter),
            cancel: CancellationToken::new(),
            personal_topic: Arc::new(RwLock::new(None)),
            personal_version: Arc::new(RwLock::new(0)),
            known_device_ids: Arc::new(RwLock::new(Vec::new())),
        },
        lookup,
    )
}

/// A second device's database holding `team` exactly as the first device stores it.
async fn second_device(first: &SqlitePool, team: &str) -> SqlitePool {
    let row = TeamRepository::new(first.clone())
        .get_by_id(team)
        .await
        .unwrap();
    let db = shared_tests::pool().await;
    let mut tx = db.begin().await.unwrap();
    TeamRepository::create_full_tx(
        &mut tx,
        team,
        &row.created_at,
        row.encrypted_blob.as_deref().unwrap(),
        row.trusted_genesis_hash.as_deref().unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    db
}

/// Size of every message a plain gossip member of the topic receives, recorded
/// without the Fadogen listener: the sync message as it actually crosses the wire.
type WireSizes = Arc<std::sync::Mutex<Vec<usize>>>;

async fn wire_observer(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (Router, WireSizes, tokio::task::JoinHandle<()>) {
    let (endpoint, lookup) = loopback_endpoint().await;
    for device in devices {
        lookup.add_endpoint_info(device.endpoint.addr());
    }
    for other in lookups {
        other.add_endpoint_info(endpoint.addr());
    }
    let gossip = Gossip::builder()
        .max_message_size(super::protocol::MAX_SYNC_MESSAGE_BYTES)
        .spawn(endpoint.clone());
    let router = Router::builder(endpoint)
        .accept(ALPN, gossip.clone())
        .spawn();
    let topic: [u8; 32] = hex::decode(topic).unwrap().try_into().unwrap();
    let mut messages = gossip
        .subscribe_and_join(
            TopicId::from(topic),
            devices.iter().map(|device| device.endpoint.id()).collect(),
        )
        .await
        .unwrap();
    let sizes = WireSizes::default();
    let recorded = sizes.clone();
    let recorder = tokio::spawn(async move {
        while let Some(Ok(event)) = messages.next().await {
            if let iroh_gossip::api::Event::Received(message) = event {
                recorded.lock().unwrap().push(message.content.len());
            }
        }
    });
    (router, sizes, recorder)
}

#[tokio::test]
async fn shared_site_creation_and_removal_converge_over_real_gossip() {
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let changed = changes.clone();
    let emitter: EventEmitter = Arc::new(move |name: &str, _: serde_json::Value| {
        if name == events::TEAM_BLOB_UPDATED {
            changed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let (a, a_lookup) = replica(emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(emitter.clone(), &b_db, &secret).await;
    a_lookup.add_endpoint_info(b.endpoint.addr());
    b_lookup.add_endpoint_info(a.endpoint.addr());
    peers::PeerRepository::new(a_db.clone())
        .upsert_peer(&team, &b.endpoint.id().to_string())
        .await
        .unwrap();
    peers::PeerRepository::new(b_db.clone())
        .upsert_peer(&team, &a.endpoint.id().to_string())
        .await
        .unwrap();
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    let b_teams = TeamService::with_key(b_db.clone(), secret.clone());
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    let a_sites = DeploymentSiteService::new(TeamService::with_key(a_db, secret.clone()));
    let (site, linked) = a_sites
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    a.broadcast_blob(&team, &linked.0, linked.1).await.unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if b_teams
                .get_team(&team)
                .await
                .unwrap()
                .deployment_sites
                .iter()
                .any(|s| s == &site)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("shared site must arrive over QUIC");
    let b_sites = DeploymentSiteService::new(TeamService::with_key(b_db, secret));
    b_sites
        .request_removal(&team, &server, &site.id)
        .await
        .unwrap();
    let removed = b_sites
        .finish_removal(&team, &server, &site.id)
        .await
        .unwrap();
    b.broadcast_blob(&team, &removed.0, removed.1)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if a_teams
                .get_team(&team)
                .await
                .unwrap()
                .deployment_sites
                .iter()
                .any(|s| s.id == site.id && s.removed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("removal must converge back to the first device");
    assert!(a_sites.get_active(&team, &server, &site.id).await.is_err());
    assert!(changes.load(std::sync::atomic::Ordering::Relaxed) >= 2);
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A security-critical change reaches every device even after ordinary writes grew
/// the team blob past one gossip frame, and every sync message on the topic, measured
/// on the wire, still fits one frame.
#[tokio::test]
async fn an_incident_declared_past_one_gossip_frame_reaches_the_other_device() {
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    let (a, a_lookup) = replica(emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(emitter.clone(), &b_db, &secret).await;
    a_lookup.add_endpoint_info(b.endpoint.addr());
    b_lookup.add_endpoint_info(a.endpoint.addr());
    peers::PeerRepository::new(a_db.clone())
        .upsert_peer(&team, &b.endpoint.id().to_string())
        .await
        .unwrap();
    peers::PeerRepository::new(b_db.clone())
        .upsert_peer(&team, &a.endpoint.id().to_string())
        .await
        .unwrap();
    let a_teams = || TeamService::with_key(a_db.clone(), secret.clone());
    let topic = a_teams().get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (observer, sizes, recorder) =
        wire_observer(&topic, &[&a, &b], &[&a_lookup, &b_lookup]).await;

    let servers = ServerService::new(a_teams());
    let mut added = 0;
    loop {
        let (_, (blob, version)) = servers
            .add_custom_server(
                &team,
                AddCustomServerParams {
                    name: format!("Server {added}"),
                    ip: "192.0.2.10".into(),
                    username: None,
                    port: None,
                    password: None,
                    sudo_password: None,
                    agent_public_key: None,
                    tunnel: None,
                },
            )
            .await
            .unwrap();
        a.broadcast_blob(&team, &blob, version).await.unwrap();
        added += 1;
        if blob.len() > super::protocol::MAX_SYNC_MESSAGE_BYTES {
            break;
        }
        assert!(added < 100, "the team blob never outgrew one gossip frame");
    }

    let (declared, version) = SiteSecretService::new(a_teams())
        .declare_incident(
            &team,
            IncidentScope::Server(server),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    a.broadcast_blob(&team, &declared, version).await.unwrap();

    let b_teams = TeamService::with_key(b_db, secret);
    tokio::time::timeout(Duration::from_secs(20), async {
        while b_teams
            .get_team_payload(&team)
            .await
            .unwrap()
            .payload
            .site_secret_incidents
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the incident must reach the other device");

    let sizes = sizes.lock().unwrap().clone();
    assert!(!sizes.is_empty(), "the observer received no sync message");
    assert!(
        sizes
            .iter()
            .all(|&size| size <= super::protocol::MAX_SYNC_PAYLOAD_BYTES),
        "a sync message outgrew one gossip frame: {sizes:?}"
    );
    recorder.abort();
    observer.shutdown().await.unwrap();
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// Two devices of one admin issue site secrets while offline. Each blob fits one
/// gossip frame, but their merged history does not: the listener's merge still
/// converges, and a later incident still reaches the other device.
#[tokio::test]
async fn site_secret_histories_grown_offline_converge_and_carry_a_later_incident() {
    // An emission adds about 650 bytes to the team blob.
    const OFFLINE_ISSUANCES: usize = 45;
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(a_db.clone(), secret.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let b_db = second_device(&a_db, &team).await;
    let a_secrets = SiteSecretService::new(TeamService::with_key(a_db.clone(), secret.clone()));
    let b_secrets = SiteSecretService::new(TeamService::with_key(b_db.clone(), secret.clone()));
    let (mut a_update, mut b_update) = (None, None);
    for _ in 0..OFFLINE_ISSUANCES {
        a_update = Some(
            a_secrets
                .generate_app_secret(&team, &server, &site.id)
                .await
                .unwrap()
                .1,
        );
        b_update = Some(
            b_secrets
                .generate_app_secret(&team, &server, &site.id)
                .await
                .unwrap()
                .1,
        );
    }
    let (a_blob, a_version) = a_update.unwrap();
    let (b_blob, b_version) = b_update.unwrap();
    for blob in [&a_blob, &b_blob] {
        assert!(
            blob.len() <= super::protocol::MAX_SYNC_MESSAGE_BYTES,
            "each offline history must fit one gossip frame, got {} bytes",
            blob.len()
        );
    }

    let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    let (a, a_lookup) = replica(emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(emitter.clone(), &b_db, &secret).await;
    a_lookup.add_endpoint_info(b.endpoint.addr());
    b_lookup.add_endpoint_info(a.endpoint.addr());
    peers::PeerRepository::new(a_db.clone())
        .upsert_peer(&team, &b.endpoint.id().to_string())
        .await
        .unwrap();
    peers::PeerRepository::new(b_db.clone())
        .upsert_peer(&team, &a.endpoint.id().to_string())
        .await
        .unwrap();
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    let b_teams = TeamService::with_key(b_db.clone(), secret.clone());
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    a.broadcast_blob(&team, &a_blob, a_version).await.unwrap();
    b.broadcast_blob(&team, &b_blob, b_version).await.unwrap();
    for teams in [&a_teams, &b_teams] {
        tokio::time::timeout(Duration::from_secs(30), async {
            while teams
                .get_team_payload(&team)
                .await
                .unwrap()
                .payload
                .site_secret_emissions
                .len()
                < 2 * OFFLINE_ISSUANCES
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("both offline histories must converge on each device");
    }
    let merged = TeamRepository::new(a_db.clone())
        .get_blob(&team)
        .await
        .unwrap()
        .unwrap();
    assert!(
        merged.len() > super::protocol::MAX_SYNC_MESSAGE_BYTES,
        "the merged history must outgrow one gossip frame, got {} bytes",
        merged.len()
    );

    let (blob, version) = b_secrets
        .declare_incident(
            &team,
            IncidentScope::Site(site.id.clone()),
            IncidentKind::Disclosure,
        )
        .await
        .unwrap();
    b.broadcast_blob(&team, &blob, version).await.unwrap();
    tokio::time::timeout(Duration::from_secs(30), async {
        while a_teams
            .get_team_payload(&team)
            .await
            .unwrap()
            .payload
            .site_secret_incidents
            .is_empty()
        {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the incident must reach the first device");
    assert_eq!(
        a_secrets
            .get_status(&team, &server, &site.id)
            .await
            .unwrap(),
        SecretStatus::RecoveryRequired
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A team blob larger than peers fetch is refused before anything is announced, so the
/// caller learns that the change stays on this device instead of a broadcast no peer
/// can apply.
#[tokio::test]
async fn a_team_blob_beyond_what_peers_fetch_is_refused_before_announcing() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    let (device, _lookup) = replica(emitter.clone(), &db, &secret).await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&emitter, &db, &team, &topic, &secret)
        .await
        .unwrap();
    let oversized = "x".repeat(super::protocol::MAX_TEAM_BLOB_BYTES + 1);
    let refusal = device
        .broadcast_blob(&team, &oversized, 2)
        .await
        .expect_err("no peer could ever fetch this blob");
    assert!(refusal.to_string().contains("peers fetch"), "{refusal}");
    device.stop().await.unwrap();
}

/// A member removed while its device is offline learns of the removal once it comes
/// back: the removing device keeps the tombstone past later changes and announces it
/// again when the member reconnects.
#[tokio::test]
async fn a_member_removed_while_offline_authenticates_its_eviction_on_reconnect() {
    use crate::domain::teams::{crypto, model::TeamRole};
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = || TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_public_key =
        crate::domain::identity::service::derive_public_key(&member_secret).unwrap();
    let member_identity = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&member_secret)
            .unwrap()
            .verifying_key(),
    );
    a_teams()
        .add_member(
            &team,
            &member_public_key,
            &member_identity,
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let b_db = second_device(&a_db, &team).await;

    let evicted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen = evicted.clone();
    let b_emitter: EventEmitter = Arc::new(move |name: &str, _: serde_json::Value| {
        if name == events::TEAM_EVICTED {
            seen.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let a_emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    let (a, a_lookup) = replica(a_emitter.clone(), &a_db, &admin_secret).await;
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    a_lookup.add_endpoint_info(b.endpoint.addr());
    b_lookup.add_endpoint_info(a.endpoint.addr());
    peers::PeerRepository::new(a_db.clone())
        .upsert_peer(&team, &b.endpoint.id().to_string())
        .await
        .unwrap();
    peers::PeerRepository::new(b_db.clone())
        .upsert_peer(&team, &a.endpoint.id().to_string())
        .await
        .unwrap();
    let topic = a_teams().get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&a_emitter, &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();

    // The member's device is offline while the admin removes it.
    let removal = a_teams()
        .remove_member(&team, &member_public_key)
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
    )
    .await
    .unwrap();
    // More changes than the recent-blob cache holds come before it is back.
    for change in 0..blob_transfer::PUBLISHED_CAPACITY {
        let ((), (blob, version)) = a_teams()
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Change {change}"));
                Ok(())
            })
            .await
            .unwrap();
        a.broadcast_blob(&team, &blob, version).await.unwrap();
    }

    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), async {
        while !evicted.load(std::sync::atomic::Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the removed member must authenticate its eviction once back online");
    assert!(
        TeamRepository::new(b_db.clone())
            .get_by_id(&team)
            .await
            .unwrap()
            .evicted_at
            .is_some()
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
