//! Real loopback QUIC/gossip through the production subscription and listener.
use super::*;
use crate::domain::servers::deployment::{
    secrets::{IncidentKind, IncidentScope, SecretStatus, SiteSecretService},
    shared::DeploymentSiteService,
    shared_tests,
};
use crate::domain::servers::{model::AddCustomServerParams, service::ServerService};
use crate::domain::teams::{
    crdt, crypto, envelope, model::TeamRole, repository::TeamRepository, service::TeamService,
};
use ed25519_dalek::SigningKey;
use futures_lite::StreamExt;
use iroh::{
    address_lookup::memory::MemoryLookup,
    endpoint::Connection,
    protocol::{AcceptError, ProtocolHandler, Router},
};
use iroh_gossip::{ALPN, api::GossipSender, net::Gossip};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// A device serving the team blobs of `db`, decrypted with `secret`, wired like
/// `transport::spawn_transport`.
async fn replica(
    emitter: EventEmitter,
    db: &SqlitePool,
    secret: &str,
) -> (SyncState, MemoryLookup) {
    replica_serving(emitter, db, secret, |server| server).await
}

/// A [`replica`] whose blob server answers through `serve`.
async fn replica_serving<H: ProtocolHandler>(
    emitter: EventEmitter,
    db: &SqlitePool,
    secret: &str,
    serve: impl FnOnce(blob_transfer::BlobServer) -> H,
) -> (SyncState, MemoryLookup) {
    let (endpoint, lookup) = loopback_endpoint().await;
    let gossip = Gossip::builder()
        .max_message_size(super::protocol::MAX_SYNC_MESSAGE_BYTES)
        .spawn(endpoint.clone());
    let published = blob_transfer::PublishedBlobs::default();
    published.load_tombstones(db).await.unwrap();
    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .accept(
            blob_transfer::TEAM_BLOB_ALPN,
            serve(
                blob_transfer::BlobServer::new(published.clone(), db.clone())
                    .with_secret_key(secret),
            ),
        )
        .spawn();
    (
        SyncState {
            endpoint,
            gossip,
            router,
            published,
            fetch_gate: Arc::default(),
            announcement_sequence: Arc::new(
                super::announcement_sequence::AnnouncementSequence::load(db.clone())
                    .await
                    .unwrap(),
            ),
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

/// A plain gossip peer of `topic` that reaches `devices` and that `lookups` resolve.
async fn topic_peer(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (Router, iroh_gossip::api::GossipTopic) {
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
    let subscription = gossip
        .subscribe_and_join(
            TopicId::from(topic),
            devices.iter().map(|device| device.endpoint.id()).collect(),
        )
        .await
        .unwrap();
    (router, subscription)
}

/// Size of every message a plain gossip member of the topic receives, recorded
/// without the Fadogen listener: the sync message as it actually crosses the wire.
type WireSizes = Arc<std::sync::Mutex<Vec<usize>>>;

async fn wire_observer(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (Router, WireSizes, tokio::task::JoinHandle<()>) {
    let (router, mut messages) = topic_peer(topic, devices, lookups).await;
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
        .link(&team, &server, shared_tests::request(), "App".into(), None)
        .await
        .unwrap();
    a.broadcast_blob(&team, &linked.0, linked.1, &secret)
        .await
        .unwrap();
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
    let b_sites = DeploymentSiteService::new(TeamService::with_key(b_db, secret.clone()));
    b_sites
        .request_removal(&team, &server, &site.id)
        .await
        .unwrap();
    let removed = b_sites
        .finish_removal(&team, &server, &site.id)
        .await
        .unwrap();
    b.broadcast_blob(&team, &removed.0, removed.1, &secret)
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
        a.broadcast_blob(&team, &blob, version, &secret)
            .await
            .unwrap();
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
    a.broadcast_blob(&team, &declared, version, &secret)
        .await
        .unwrap();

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
        .link(&team, &server, shared_tests::request(), "App".into(), None)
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
    a.broadcast_blob(&team, &a_blob, a_version, &secret)
        .await
        .unwrap();
    b.broadcast_blob(&team, &b_blob, b_version, &secret)
        .await
        .unwrap();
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
    b.broadcast_blob(&team, &blob, version, &secret)
        .await
        .unwrap();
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
        .broadcast_blob(&team, &oversized, 2, &secret)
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
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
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
        a.broadcast_blob(&team, &blob, version, &admin_secret)
            .await
            .unwrap();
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

/// Makes two devices of `team` reach each other, each seeded as the other's team peer.
async fn introduce(team: &str, devices: [(&SyncState, &SqlitePool, &MemoryLookup); 2]) {
    let [(a, a_db, a_lookup), (b, b_db, b_lookup)] = devices;
    a_lookup.add_endpoint_info(b.endpoint.addr());
    b_lookup.add_endpoint_info(a.endpoint.addr());
    peers::PeerRepository::new(a_db.clone())
        .upsert_peer(team, &b.endpoint.id().to_string())
        .await
        .unwrap();
    peers::PeerRepository::new(b_db.clone())
        .upsert_peer(team, &a.endpoint.id().to_string())
        .await
        .unwrap();
}

/// An emitter that drops every event.
fn quiet() -> EventEmitter {
    Arc::new(|_: &str, _: serde_json::Value| {})
}

/// Names of the events an emitter recorded.
type EmittedEvents = Arc<std::sync::Mutex<Vec<String>>>;

/// An emitter that records the name of every event.
fn recording() -> (EventEmitter, EmittedEvents) {
    let names = EmittedEvents::default();
    let recorded = names.clone();
    let emitter: EventEmitter = Arc::new(move |name: &str, _: serde_json::Value| {
        recorded.lock().unwrap().push(name.to_string());
    });
    (emitter, names)
}

/// Whether `recorded` holds an event named `name`.
fn emitted(recorded: &EmittedEvents, name: &str) -> bool {
    recorded
        .lock()
        .unwrap()
        .iter()
        .any(|emitted| emitted == name)
}

/// Waits up to `limit` for `condition` to hold, failing with `what` otherwise.
async fn eventually(limit: Duration, what: &str, mut condition: impl AsyncFnMut() -> bool) {
    let held = tokio::time::timeout(limit, async {
        while !condition().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(held.is_ok(), "{what}");
}

/// The team blob `db` stores.
async fn stored(db: &SqlitePool, team: &str) -> Option<String> {
    TeamRepository::new(db.clone())
        .get_blob(team)
        .await
        .unwrap()
}

/// The base64 signing identity of the member whose age key is `secret`.
fn identity_of(secret: &str) -> String {
    crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(secret)
            .unwrap()
            .verifying_key(),
    )
}

/// The age public key of the member whose age key is `secret`.
fn public_key_of(secret: &str) -> String {
    crate::domain::identity::service::derive_public_key(secret).unwrap()
}

/// Adds the member whose age key is `secret` to `team` as `role`.
async fn add_member(teams: &TeamService, team: &str, secret: &str, role: TeamRole) {
    teams
        .add_member(
            team,
            &public_key_of(secret),
            &identity_of(secret),
            "Member",
            role,
        )
        .await
        .unwrap();
}

/// Changes `team` as the admin whose age key is `secret`, on the device holding `db`,
/// and announces the change from `device`. Returns the new blob.
async fn change(device: &SyncState, db: &SqlitePool, team: &str, secret: &str) -> String {
    let ((), (blob, version)) = TeamService::with_key(db.clone(), secret.to_string())
        .mutate_as_admin(team, |payload, _| {
            payload.description = Some("Changed".into());
            Ok(())
        })
        .await
        .unwrap();
    let announced = device
        .broadcast_blob(team, &blob, version, secret)
        .await
        .unwrap();
    assert!(announced, "the admin's changed blob must be announced");
    blob
}

/// A blob provider that records the digest of every request, then answers nothing: at
/// once, or never when it stalls.
#[derive(Debug, Clone, Default)]
struct RecordingProvider {
    requested: Arc<std::sync::Mutex<Vec<String>>>,
    stalls: bool,
}

impl RecordingProvider {
    fn stalling() -> Self {
        Self {
            stalls: true,
            ..Self::default()
        }
    }

    /// The SHA-256 hex digests requested so far.
    fn requested(&self) -> Vec<String> {
        self.requested.lock().unwrap().clone()
    }
}

impl ProtocolHandler for RecordingProvider {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            return Ok(());
        };
        let mut request = [0u8; blob_transfer::REQUEST_BYTES];
        if recv.read_exact(&mut request).await.is_ok() {
            self.requested
                .lock()
                .unwrap()
                .push(hex::encode(&request[..32]));
            if !self.stalls {
                let _ = send.finish();
            }
        }
        // Held until the requester reads the empty answer or gives up.
        let _ = connection.closed().await;
        Ok(())
    }
}

/// Closes every team blob connection, counting it, while `available` is unset, and
/// serves through `inner` otherwise.
#[derive(Debug)]
struct Unavailable<H> {
    inner: H,
    available: Arc<AtomicBool>,
    refused: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Unavailable<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        if self.available.load(Ordering::Relaxed) {
            return self.inner.accept(connection).await;
        }
        self.refused.fetch_add(1, Ordering::Relaxed);
        connection.close(0u32.into(), b"unavailable");
        Ok(())
    }
}

/// A device answering team blob requests through `handler`, which `lookups` resolve.
async fn blob_provider(handler: impl ProtocolHandler, lookups: &[&MemoryLookup]) -> Router {
    let (endpoint, _) = loopback_endpoint().await;
    for lookup in lookups {
        lookup.add_endpoint_info(endpoint.addr());
    }
    Router::builder(endpoint)
        .accept(blob_transfer::TEAM_BLOB_ALPN, handler)
        .spawn()
}

/// A peer of `topic` that is no device of the team, broadcasting what a test hands it.
async fn injector(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (Router, GossipSender, tokio::task::JoinHandle<()>) {
    let (router, subscription) = topic_peer(topic, devices, lookups).await;
    let (sender, mut receiver) = subscription.split();
    let drain = tokio::spawn(async move { while let Some(Ok(_)) = receiver.next().await {} });
    (router, sender, drain)
}

/// The announcement of a 1 024-byte `blob_hash`, served by `provider`, that `signer` sends
/// for `team`.
fn announcement(
    team: &str,
    signer: &SigningKey,
    version: u64,
    blob_hash: &str,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    announcement_of_size(team, signer, version, blob_hash, 1_024, provider)
}

/// The announcement of a `size`-byte `blob_hash`, served by `provider`, that `signer` sends
/// for `team`.
fn announcement_of_size(
    team: &str,
    signer: &SigningKey,
    version: u64,
    blob_hash: &str,
    size: usize,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    let blob = super::protocol::AnnouncedBlob {
        version,
        blob_hash: blob_hash.to_string(),
        size,
    };
    let announcement =
        super::protocol::SyncMessage::announce(team, next_sequence(), blob, provider, None, signer);
    serde_json::to_vec(&announcement).unwrap().into()
}

/// An announcement that claims `claimed`'s identity for `team`, signed by another key.
fn forged_announcement(
    team: &str,
    claimed: &SigningKey,
    blob_hash: &str,
    provider: iroh::EndpointId,
) -> bytes::Bytes {
    let blob = super::protocol::AnnouncedBlob {
        version: 1_000,
        blob_hash: blob_hash.to_string(),
        size: 1_024,
    };
    let mut forged = super::protocol::SyncMessage::announce(
        team,
        next_sequence(),
        blob,
        provider,
        None,
        &SigningKey::from_bytes(&[0xee; 32]),
    );
    forged.signer = crypto::verifying_key_to_base64(&claimed.verifying_key());
    serde_json::to_vec(&forged).unwrap().into()
}

/// A sequence above every one handed out before in this test process, as the next
/// announcement of a provider carries.
fn next_sequence() -> u64 {
    static LAST: AtomicU64 = AtomicU64::new(0);
    LAST.fetch_add(1, Ordering::Relaxed) + 1
}

/// Two devices of one admin subscribed to their team's topic, and a peer of that topic
/// that is no device of the team.
struct Devices {
    a: SyncState,
    a_db: SqlitePool,
    b: SyncState,
    b_db: SqlitePool,
    b_lookup: MemoryLookup,
    peer: Router,
    sender: GossipSender,
    _drain: tokio::task::JoinHandle<()>,
}

impl Devices {
    /// The first device holds `a_db` and the second a copy of `team` taken from it, both
    /// decrypting with the admin's age key `secret`.
    async fn subscribed(a_db: SqlitePool, secret: &str, team: &str) -> Self {
        let b_db = second_device(&a_db, team).await;
        let (a, a_lookup) = replica(quiet(), &a_db, secret).await;
        let (b, b_lookup) = replica(quiet(), &b_db, secret).await;
        introduce(team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
        let topic = TeamService::with_key(a_db.clone(), secret.to_string())
            .get_team(team)
            .await
            .unwrap()
            .topic_id
            .unwrap();
        let (a_emitter, a_events) = recording();
        let (b_emitter, b_events) = recording();
        a.subscribe_team(&a_emitter, &a_db, team, &topic, secret)
            .await
            .unwrap();
        b.subscribe_team(&b_emitter, &b_db, team, &topic, secret)
            .await
            .unwrap();
        // Before the injector joins, each replica can only see the other one.
        eventually(
            Duration::from_secs(10),
            "both replicas must see each other before traffic is injected",
            async || {
                emitted(&a_events, events::TEAM_PEER_CONNECTED)
                    && emitted(&b_events, events::TEAM_PEER_CONNECTED)
            },
        )
        .await;
        let (peer, sender, _drain) = injector(&topic, &[&a, &b], &[&a_lookup, &b_lookup]).await;
        Self {
            a,
            a_db,
            b,
            b_db,
            b_lookup,
            peer,
            sender,
            _drain,
        }
    }

    /// A provider answering through `handler`, which the second device reaches.
    async fn provider(&self, handler: impl ProtocolHandler) -> Router {
        blob_provider(handler, &[&self.b_lookup]).await
    }

    async fn stop(self) {
        self.peer.shutdown().await.unwrap();
        self.a.stop().await.unwrap();
        self.b.stop().await.unwrap();
    }
}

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
        Duration::from_secs(5),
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
        Duration::from_secs(5),
        "identities the team does not know must not hold up a member's change",
        async || stored(&devices.b_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// An announcement whose signature does not verify, or that was signed for another team,
/// opens no connection, while a genuine one sent with them does.
#[tokio::test]
async fn a_forged_or_other_team_announcement_opens_no_connection() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let recording = RecordingProvider::default();
    let provider = devices.provider(recording.clone()).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let provider_id = provider.endpoint().id();
    let forged = crypto::sha256_hex(b"forged");
    let other_team = crypto::sha256_hex(b"other team");
    let genuine = crypto::sha256_hex(b"genuine");
    for message in [
        forged_announcement(&team, &admin, &forged, provider_id),
        announcement("another team", &admin, 1_000, &other_team, provider_id),
        announcement(&team, &admin, 1_000, &genuine, provider_id),
    ] {
        devices.sender.broadcast(message).await.unwrap();
    }
    eventually(
        Duration::from_secs(10),
        "the genuine announcement must be fetched",
        async || recording.requested().contains(&genuine),
    )
    .await;
    // A fetch of either of the other two would have started by then.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let requested = recording.requested();
    assert!(!requested.contains(&forged), "{requested:?}");
    assert!(!requested.contains(&other_team), "{requested:?}");
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// An announcement of a blob larger than peers fetch opens no connection, while a later one
/// within that bound does.
#[tokio::test]
async fn an_announcement_larger_than_peers_fetch_opens_no_connection() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let devices = Devices::subscribed(a_db, &secret, &team).await;
    let recording = RecordingProvider::default();
    let provider = devices.provider(recording.clone()).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let provider_id = provider.endpoint().id();
    let oversized = crypto::sha256_hex(b"oversized");
    let within = crypto::sha256_hex(b"within the bound");
    let too_large = super::protocol::MAX_TEAM_BLOB_BYTES + 1;
    devices
        .sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            1_000,
            &oversized,
            too_large,
            provider_id,
        ))
        .await
        .unwrap();
    // A fetch of the oversized blob would have reached the provider by then.
    tokio::time::sleep(Duration::from_secs(1)).await;
    devices
        .sender
        .broadcast(announcement(&team, &admin, 1_001, &within, provider_id))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the announcement within the bound must be fetched",
        async || recording.requested().contains(&within),
    )
    .await;
    let requested = recording.requested();
    assert!(!requested.contains(&oversized), "{requested:?}");
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// A removed member's device that stays connected gets its tombstone even though the
/// admin's device refused its first fetches, without any neighbor connecting again.
#[tokio::test]
async fn a_tombstone_first_refused_arrives_later_without_neighbor_up() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let available = Arc::new(AtomicBool::new(true));
    let refused = Arc::new(AtomicUsize::new(0));
    let (a, a_lookup) = replica_serving(quiet(), &a_db, &admin_secret, |server| Unavailable {
        inner: server,
        available: available.clone(),
        refused: refused.clone(),
    })
    .await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the member's device must connect",
        async || emitted(&b_events, events::TEAM_PEER_CONNECTED),
    )
    .await;

    // The admin's device stops answering, then removes the member...
    available.store(false, Ordering::Relaxed);
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...refuses the member's fetches of both announcements, and answers again.
    eventually(
        Duration::from_secs(10),
        "the member's device must try both fetches",
        async || refused.load(Ordering::Relaxed) >= 2,
    )
    .await;
    available.store(true, Ordering::Relaxed);
    eventually(
        Duration::from_secs(20),
        "the tombstone must arrive once the admin's device answers again",
        async || emitted(&b_events, events::TEAM_EVICTED),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A member removed by an admin its stale copy does not know still authenticates its
/// eviction: announcements from an unknown identity are fetched, never refused.
#[tokio::test]
async fn a_tombstone_from_an_admin_added_after_the_last_sync_still_evicts() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    // The member's device syncs, then stays away while another admin joins...
    let m_db = second_device(&a_db, &team).await;
    let second_admin_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &second_admin_secret, TeamRole::Admin).await;
    let s_db = second_device(&a_db, &team).await;
    let (s, s_lookup) = replica(quiet(), &s_db, &second_admin_secret).await;
    let (m_emitter, m_events) = recording();
    let (m, m_lookup) = replica(m_emitter.clone(), &m_db, &member_secret).await;
    introduce(&team, [(&s, &s_db, &s_lookup), (&m, &m_db, &m_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    s.subscribe_team(&quiet(), &s_db, &team, &topic, &second_admin_secret)
        .await
        .unwrap();
    // ...and removes it.
    let removal = TeamService::with_key(s_db.clone(), second_admin_secret.clone())
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    s.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &second_admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    s.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &second_admin_secret,
    )
    .await
    .unwrap();

    m.subscribe_team(&m_emitter, &m_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "a tombstone from an admin the stale copy does not know must still evict",
        async || emitted(&m_events, events::TEAM_EVICTED),
    )
    .await;
    s.stop().await.unwrap();
    m.stop().await.unwrap();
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
    let blob = super::protocol::AnnouncedBlob {
        version: 1_000,
        blob_hash: blob_hash.to_string(),
        size: 1_024,
    };
    let announcement = super::protocol::SyncMessage::announce(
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
        Duration::from_secs(5),
        "stalled fetches must leave a place for the admin's change",
        async || stored(&devices.b_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    provider.shutdown().await.unwrap();
    devices.stop().await;
}

/// Two devices of one admin change the team apart from each other and announce different
/// blobs at the same version: every device counts its versions on its own, so a third
/// device fetches both and merges them.
#[tokio::test]
async fn concurrent_versions_from_two_devices_of_a_member_are_both_fetched() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let first_db = second_device(&a_db, &team).await;
    let second_db = second_device(&a_db, &team).await;
    let ((), first) = TeamService::with_key(first_db.clone(), secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.description = Some("From the first device".into());
            Ok(())
        })
        .await
        .unwrap();
    let ((), second) = TeamService::with_key(second_db.clone(), secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Renamed on the second device".into();
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(first.1, second.1, "both devices sealed the same version");

    // Neither device listens to the topic, so none merges the other's blob on its own.
    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let serving = |db: &SqlitePool| {
        blob_transfer::BlobServer::new(blob_transfer::PublishedBlobs::default(), db.clone())
            .with_secret_key(&secret)
    };
    let first_provider = blob_provider(serving(&first_db), &[&lookup]).await;
    let second_provider = blob_provider(serving(&second_db), &[&lookup]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    for ((blob, version), provider) in [(&first, &first_provider), (&second, &second_provider)] {
        sender
            .broadcast(announcement_of_size(
                &team,
                &admin,
                *version,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }
    eventually(
        Duration::from_secs(15),
        "the device must fetch both blobs of the same version and merge them",
        async || {
            let merged = TeamService::with_key(a_db.clone(), secret.clone())
                .get_team(&team)
                .await
                .unwrap();
            merged.description.as_deref() == Some("From the first device")
                && merged.name == "Renamed on the second device"
        },
    )
    .await;
    for router in [first_provider, second_provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// A removed member's device that fails to record its eviction fetches the tombstone
/// again once it can, without any neighbor connecting again.
#[tokio::test]
async fn a_tombstone_whose_reconciliation_fails_is_fetched_again() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let (a, a_lookup) = replica(quiet(), &a_db, &admin_secret).await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the member's device must connect",
        async || emitted(&b_events, events::TEAM_PEER_CONNECTED),
    )
    .await;

    // The member's device writes down each attempt to record its eviction, then refuses
    // it: RAISE(FAIL) keeps what the statement wrote before failing...
    for statement in [
        "CREATE TABLE eviction_attempts (attempt INTEGER PRIMARY KEY)",
        "CREATE TRIGGER refuse_eviction BEFORE UPDATE OF evicted_at ON teams \
         WHEN NEW.evicted_at IS NOT NULL \
         BEGIN INSERT INTO eviction_attempts (attempt) VALUES (NULL); \
         SELECT RAISE(FAIL, 'eviction refused'); END",
    ] {
        sqlx::query(statement).execute(&b_db).await.unwrap();
    }
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...so the tombstone was fetched and its eviction refused once it shows there...
    eventually(
        Duration::from_secs(10),
        "the member's device must fail to record its eviction",
        async || {
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM eviction_attempts")
                .fetch_one(&b_db)
                .await
                .unwrap()
                > 0
        },
    )
    .await;
    // ...and the eviction can be recorded from now on.
    sqlx::query("DROP TRIGGER refuse_eviction")
        .execute(&b_db)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the tombstone must be fetched again once the eviction can be recorded",
        async || {
            TeamRepository::new(b_db.clone())
                .get_by_id(&team)
                .await
                .unwrap()
                .evicted_at
                .is_some()
        },
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A provider whose blob went back to a lower version, as when a device adopts the branch
/// of the survivors, still has its next announcement fetched by a device that fetched its
/// higher version.
#[tokio::test]
async fn a_provider_whose_version_went_back_is_fetched_again() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    // One branch runs six versions ahead of the common base...
    let ahead_db = second_device(&a_db, &team).await;
    let mut ahead = (String::new(), 0);
    for change in 0..6 {
        let ((), sealed) = TeamService::with_key(ahead_db.clone(), secret.clone())
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Ahead {change}"));
                Ok(())
            })
            .await
            .unwrap();
        ahead = sealed;
    }
    // ...and the branch the provider adopts next runs one version ahead of it.
    let behind_db = second_device(&a_db, &team).await;
    let ((), behind) = TeamService::with_key(behind_db, secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Renamed on the adopted branch".into();
            Ok(())
        })
        .await
        .unwrap();
    assert!(behind.1 < ahead.1);

    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let published = blob_transfer::PublishedBlobs::default();
    published.insert(&team, &ahead.0);
    published.insert(&team, &behind.0);
    let server = blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
        .with_secret_key(&secret);
    let provider = blob_provider(server, &[&lookup]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();

    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            ahead.1,
            &crypto::sha256_hex(ahead.0.as_bytes()),
            ahead.0.len(),
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the device must apply the blob ahead",
        async || stored(&a_db, &team).await.as_deref() == Some(ahead.0.as_str()),
    )
    .await;
    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            behind.1,
            &crypto::sha256_hex(behind.0.as_bytes()),
            behind.0.len(),
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "the provider's announcement below the version fetched from it must be fetched",
        async || {
            TeamService::with_key(a_db.clone(), secret.clone())
                .get_team(&team)
                .await
                .unwrap()
                .name
                == "Renamed on the adopted branch"
        },
    )
    .await;
    for router in [provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// Digests of the blobs announced on a topic, as a plain gossip peer receives them.
type AnnouncedDigests = Arc<std::sync::Mutex<Vec<String>>>;

/// A plain gossip peer of `topic` that records the digest of every blob announced on it,
/// and broadcasts what a test hands it.
async fn announcement_observer(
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
            if let iroh_gossip::api::Event::Received(message) = event
                && let Ok(announcement) =
                    serde_json::from_slice::<super::protocol::SyncMessage>(&message.content)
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

/// A device that loses an unmergeable divergence while holding a removal the winner lacks
/// re-signs that removal onto the winner's snapshot, so that the winner applies it even
/// if it never fetches the device's former blob. Here the device answers no fetch until
/// it has announced its current blob again, which ends the winner's wait for any older
/// announcement of that device.
#[tokio::test]
async fn an_unmergeable_loser_carries_its_removal_to_the_winner() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let removed_by_loser = crypto::test_helpers::generate_secret_key();
    let removed_by_winner = crypto::test_helpers::generate_secret_key();
    for member in [&removed_by_loser, &removed_by_winner] {
        add_member(&teams, &team, member, TeamRole::Member).await;
    }
    let winner_db = second_device(&db, &team).await;
    let winner_teams = TeamService::with_key(winner_db.clone(), secret.clone());
    // Each side removes another plain member, which rotates no key and leaves both
    // generations equal...
    winner_teams
        .remove_member(&team, &public_key_of(&removed_by_winner))
        .await
        .unwrap();
    teams
        .remove_member(&team, &public_key_of(&removed_by_loser))
        .await
        .unwrap();
    // ...the winner then signs a higher version...
    for change in 0..5 {
        winner_teams
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Winner {change}"));
                Ok(())
            })
            .await
            .unwrap();
    }
    // ...while the loser runs far ahead and compacts its history.
    let removed = teams.get_team_payload(&team).await.unwrap();
    let signing_key =
        crypto::signing_key_from_base64(removed.require_signing_key().unwrap()).unwrap();
    let mut ahead = removed.snapshot.clone();
    for change in 0..400 {
        let mut payload = crdt::hydrate(&ahead).unwrap();
        payload.description = Some(format!("Ahead {change}"));
        ahead = crdt::apply_onto(&ahead, &payload).unwrap();
    }
    let compacted = envelope::create_team_blob(
        &removed.payload.members,
        &crdt::compact(&ahead).unwrap(),
        &envelope::BlobAuthority {
            signing_key: &signing_key,
            control_log: &removed.control_log,
            version: removed.version + 1,
        },
    )
    .unwrap();
    TeamRepository::new(db.clone())
        .update_blob(&team, &compacted)
        .await
        .unwrap();

    let available = Arc::new(AtomicBool::new(false));
    let refused = Arc::new(AtomicUsize::new(0));
    let (loser, loser_lookup) = replica_serving(quiet(), &db, &secret, |server| Unavailable {
        inner: server,
        available: available.clone(),
        refused: refused.clone(),
    })
    .await;
    let (winner, winner_lookup) = replica(quiet(), &winner_db, &secret).await;
    introduce(
        &team,
        [
            (&loser, &db, &loser_lookup),
            (&winner, &winner_db, &winner_lookup),
        ],
    )
    .await;
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    loser
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    winner
        .subscribe_team(&quiet(), &winner_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (observer, _sender, announced, _recorder) =
        announcement_observer(&topic, &[&loser, &winner], &[&loser_lookup, &winner_lookup]).await;

    // The winner announces its blob, which the loser reconciles...
    let winner_blob = stored(&winner_db, &team).await.unwrap();
    let winner_version = winner_teams.get_team_payload(&team).await.unwrap().version;
    winner
        .broadcast_blob(&team, &winner_blob, winner_version, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the loser must reconcile the winner's blob",
        async || stored(&db, &team).await.as_deref() != Some(compacted.as_str()),
    )
    .await;
    // ...the winner fails to fetch what the loser announced then...
    eventually(
        Duration::from_secs(10),
        "the winner must try to fetch from the loser",
        async || refused.load(Ordering::Relaxed) >= 1,
    )
    .await;
    // ...and the loser announces its current blob again before answering.
    let current = stored(&db, &team).await.unwrap();
    let current_version = teams.get_team_payload(&team).await.unwrap().version;
    loser
        .broadcast_blob(&team, &current, current_version, &secret)
        .await
        .unwrap();
    let current_hash = crypto::sha256_hex(current.as_bytes());
    eventually(
        Duration::from_secs(10),
        "the announcement of the current blob must spread",
        async || {
            announced
                .lock()
                .unwrap()
                .iter()
                .filter(|digest| **digest == current_hash)
                .count()
                >= 2
        },
    )
    .await;
    available.store(true, Ordering::Relaxed);

    let removed_pk = public_key_of(&removed_by_loser);
    eventually(
        Duration::from_secs(20),
        "the winner must apply the removal only the loser held",
        async || {
            !winner_teams
                .get_team_payload(&team)
                .await
                .unwrap()
                .payload
                .members
                .iter()
                .any(|member| member.public_key == removed_pk)
        },
    )
    .await;
    observer.shutdown().await.unwrap();
    loser.stop().await.unwrap();
    winner.stop().await.unwrap();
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

/// A device that restarts after removing a member still serves and announces the
/// tombstone, so that the device of that member applies its eviction once it connects.
#[tokio::test]
async fn a_tombstone_outlives_a_restart_of_the_removing_device() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    add_member(&a_teams, &team, &member_secret, TeamRole::Member).await;
    let b_db = second_device(&a_db, &team).await;
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    // The admin's device removes the member while the member's device is away...
    let (a, _) = replica(quiet(), &a_db, &admin_secret).await;
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    let removal = a_teams
        .remove_member(&team, &public_key_of(&member_secret))
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // ...then restarts before that device connects.
    a.stop().await.unwrap();
    let (a, a_lookup) = replica(quiet(), &a_db, &admin_secret).await;
    let (b_emitter, b_events) = recording();
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    a.subscribe_team(&quiet(), &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the member's device must apply its eviction",
        async || emitted(&b_events, events::TEAM_EVICTED),
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// Publishing a tombstone waits for the turn of its team, which a round announcing the older
/// tombstones again holds, and never for the turn of another team.
#[tokio::test]
async fn a_tombstone_publication_waits_for_the_turn_of_its_team_only() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    // The turn of another team leaves the publication free...
    let other_turn = device
        .announcement_sequence
        .tombstone_turn("another team")
        .await;
    tokio::time::timeout(
        Duration::from_secs(5),
        device.publish_tombstone(&team, "first tombstone", 2, &recipient, &secret),
    )
    .await
    .expect("the turn of another team must not hold the publication")
    .unwrap();
    drop(other_turn);
    // ...while the turn of its own team holds it until released.
    let turn = device.announcement_sequence.tombstone_turn(&team).await;
    let publication = device.publish_tombstone(&team, "second tombstone", 2, &recipient, &secret);
    tokio::pin!(publication);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut publication)
            .await
            .is_err(),
        "the publication must wait for the turn of its team"
    );
    drop(turn);
    publication.await.unwrap();
    device.stop().await.unwrap();
}

/// A round whose broadcasts fail still draws a sequence for every tombstone, and a round
/// that cannot draw a sequence returns an error.
#[tokio::test]
async fn a_failed_broadcast_does_not_end_the_tombstone_round() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    // Far above the clock, so that each drawn sequence is the last one plus one.
    let base = 1_000_000_000_000_000u64;
    crate::domain::settings::repository::set_announcement_sequence(&db, base)
        .await
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    for tombstone in ["first", "second", "third"] {
        device
            .publish_tombstone(&team, tombstone, 2, &recipient, &secret)
            .await
            .unwrap();
    }
    let sender = device.team_sender(&team).await.unwrap();
    let signer = TeamService::signing_keypair_from_secret(&secret).unwrap();
    device.gossip.shutdown().await.unwrap();
    let before = crate::domain::settings::repository::get_announcement_sequence(&db)
        .await
        .unwrap();
    assert_eq!(before, base + 3);
    let announcer = device.announcer(&team, &sender, &signer);
    assert!(announcer.announce_tombstones().await.is_err());
    let after = crate::domain::settings::repository::get_announcement_sequence(&db)
        .await
        .unwrap();
    assert_eq!(
        after - before,
        3,
        "every tombstone of the round must be tried"
    );
    db.close().await;
    assert!(announcer.announce_tombstones().await.is_err());
}

/// A round with pending tombstones waits for the turn of its team, while a team without
/// tombstones returns at once even when its turn is held.
#[tokio::test]
async fn a_tombstone_round_waits_for_the_turn_of_its_team() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let topic = TeamService::with_key(db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    let (device, _lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&crypto::test_helpers::generate_secret_key())
            .unwrap()
            .verifying_key(),
    );
    device
        .publish_tombstone(&team, "pending", 2, &recipient, &secret)
        .await
        .unwrap();
    let sender = device.team_sender(&team).await.unwrap();
    let signer = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let announcer = device.announcer(&team, &sender, &signer);
    let turn = device.announcement_sequence.tombstone_turn(&team).await;
    let round = announcer.announce_tombstones();
    tokio::pin!(round);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), &mut round)
            .await
            .is_err()
    );
    drop(turn);
    round.await.unwrap();
    let _held = device
        .announcement_sequence
        .tombstone_turn("empty team")
        .await;
    let empty = device.announcer("empty team", &sender, &signer);
    tokio::time::timeout(Duration::from_secs(5), empty.announce_tombstones())
        .await
        .expect("a team without tombstones takes no turn")
        .unwrap();
    device.stop().await.unwrap();
}

/// Answers team blob requests through `inner`, counting the connections it takes.
#[derive(Debug)]
struct Counting<H> {
    inner: H,
    connections: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Counting<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        self.connections.fetch_add(1, Ordering::Relaxed);
        self.inner.accept(connection).await
    }
}

/// A fetched blob that does not authenticate is not fetched again when its provider
/// announces it again under a higher sequence, since it would fail the same way.
#[tokio::test]
async fn a_blob_that_does_not_authenticate_is_not_fetched_again() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    let (device, lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    // Two providers serve bytes that are no team blob, counting the fetches they answer.
    let mut providers = Vec::new();
    for bogus in [
        &["first bogus blob"][..],
        &["second bogus blob", "third bogus blob"],
    ] {
        let published = blob_transfer::PublishedBlobs::default();
        for blob in bogus {
            published.insert(&team, blob);
        }
        let fetches = Arc::new(AtomicUsize::new(0));
        let server = blob_transfer::BlobServer::new(published, second_device(&db, &team).await)
            .with_secret_key(&secret);
        let handler = Counting {
            inner: server,
            connections: fetches.clone(),
        };
        providers.push((blob_provider(handler, &[&lookup]).await, fetches));
    }
    let mut providers = providers.into_iter();
    let (first_provider, first_fetches) = providers.next().unwrap();
    let (second_provider, second_fetches) = providers.next().unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    async fn announce(
        sender: &GossipSender,
        team: &str,
        signer: &SigningKey,
        blob: &str,
        provider: &Router,
    ) {
        sender
            .broadcast(announcement_of_size(
                team,
                signer,
                1,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }

    // The lane of the announcer runs one fetch at a time, so the second bogus blob is
    // fetched once the first one is settled...
    announce(&sender, &team, &admin, "first bogus blob", &first_provider).await;
    eventually(
        Duration::from_secs(10),
        "the first bogus blob must be fetched",
        async || first_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    announce(
        &sender,
        &team,
        &admin,
        "second bogus blob",
        &second_provider,
    )
    .await;
    eventually(
        Duration::from_secs(10),
        "the second bogus blob must be fetched",
        async || second_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    // ...and the first one, announced again, would be fetched before the third one.
    announce(&sender, &team, &admin, "first bogus blob", &first_provider).await;
    announce(&sender, &team, &admin, "third bogus blob", &second_provider).await;
    eventually(
        Duration::from_secs(10),
        "the third bogus blob must be fetched",
        async || second_fetches.load(Ordering::Relaxed) == 2,
    )
    .await;
    assert_eq!(
        first_fetches.load(Ordering::Relaxed),
        1,
        "the first bogus blob must not be fetched again"
    );
    for router in [first_provider, second_provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// Holds each team blob connection until `open` grants it a permit, then answers through
/// `inner`, counting the connections it takes.
#[derive(Debug)]
struct Gated<H> {
    inner: H,
    open: Arc<tokio::sync::Semaphore>,
    connections: Arc<AtomicUsize>,
}

impl<H: ProtocolHandler> ProtocolHandler for Gated<H> {
    async fn accept(&self, connection: Connection) -> std::result::Result<(), AcceptError> {
        self.connections.fetch_add(1, Ordering::Relaxed);
        if let Ok(permit) = self.open.acquire().await {
            permit.forget();
        }
        self.inner.accept(connection).await
    }
}

/// A blob one provider delivered to no avail is not fetched from another provider whose
/// announcement of it was already waiting in the same lane.
#[tokio::test]
async fn a_blob_turned_away_is_not_fetched_from_a_provider_already_waiting() {
    let (db, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let topic = teams.get_team(&team).await.unwrap().topic_id.unwrap();
    let (device, lookup) = replica(quiet(), &db, &secret).await;
    device
        .subscribe_team(&quiet(), &db, &team, &topic, &secret)
        .await
        .unwrap();
    async fn serving(
        db: &SqlitePool,
        team: &str,
        secret: &str,
        blob: &str,
    ) -> blob_transfer::BlobServer {
        let published = blob_transfer::PublishedBlobs::default();
        published.insert(team, blob);
        blob_transfer::BlobServer::new(published, second_device(db, team).await)
            .with_secret_key(secret)
    }
    async fn announce(
        sender: &GossipSender,
        team: &str,
        signer: &SigningKey,
        blob: &str,
        provider: &Router,
    ) {
        sender
            .broadcast(announcement_of_size(
                team,
                signer,
                1,
                &crypto::sha256_hex(blob.as_bytes()),
                blob.len(),
                provider.endpoint().id(),
            ))
            .await
            .unwrap();
    }
    let bogus = "bogus blob";
    let open = Arc::new(tokio::sync::Semaphore::new(0));
    let [held_fetches, waiting_fetches, later_fetches, signal_fetches] =
        std::array::from_fn(|_| Arc::new(AtomicUsize::new(0)));
    let held = Gated {
        inner: serving(&db, &team, &secret, bogus).await,
        open: open.clone(),
        connections: held_fetches.clone(),
    };
    let held = blob_provider(held, &[&lookup]).await;
    let waiting = Counting {
        inner: serving(&db, &team, &secret, bogus).await,
        connections: waiting_fetches.clone(),
    };
    let waiting = blob_provider(waiting, &[&lookup]).await;
    let later = Counting {
        inner: serving(&db, &team, &secret, "later bogus blob").await,
        connections: later_fetches.clone(),
    };
    let later = blob_provider(later, &[&lookup]).await;
    let signal = Counting {
        inner: serving(&db, &team, &secret, "signal blob").await,
        connections: signal_fetches.clone(),
    };
    let signal = blob_provider(signal, &[&lookup]).await;
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let stranger = SigningKey::from_bytes(&[0x42; 32]);

    // One provider of the admin holds its answer while another one announces the same
    // blob, which waits behind it in the lane of the admin...
    announce(&sender, &team, &admin, bogus, &held).await;
    eventually(
        Duration::from_secs(10),
        "the holding provider must be asked",
        async || held_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    announce(&sender, &team, &admin, bogus, &waiting).await;
    // ...as the fetch that an unknown identity announced next shows.
    announce(&sender, &team, &stranger, "signal blob", &signal).await;
    eventually(
        Duration::from_secs(10),
        "the announcement of the unknown identity must be fetched",
        async || signal_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    // The held answer is delivered to no avail, and a third provider of the admin announces
    // another blob, which the waiting announcement would have preceded.
    open.add_permits(1);
    announce(&sender, &team, &admin, "later bogus blob", &later).await;
    eventually(
        Duration::from_secs(10),
        "the later blob must be fetched",
        async || later_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    assert_eq!(
        waiting_fetches.load(Ordering::Relaxed),
        0,
        "the waiting announcement must never be fetched"
    );
    for router in [held, waiting, later, signal, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// An announcement that names a genuine blob under a version the blob does not sign, from a
/// key the team does not know, never keeps the correct announcement of that blob by the
/// admin from being applied.
#[tokio::test]
async fn a_misversioned_announcement_leaves_the_genuine_blob_to_its_admin() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let elsewhere = second_device(&a_db, &team).await;
    let ((), (blob, version)) = TeamService::with_key(elsewhere, secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Changed elsewhere".into();
            Ok(())
        })
        .await
        .unwrap();
    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    // One provider holds the genuine blob, and another one a blob the same key announces next.
    let signal_blob = "signal blob";
    let mut providers = Vec::new();
    for served in [blob.as_str(), signal_blob] {
        let published = blob_transfer::PublishedBlobs::default();
        published.insert(&team, served);
        let fetches = Arc::new(AtomicUsize::new(0));
        let server = blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
            .with_secret_key(&secret);
        let handler = Counting {
            inner: server,
            connections: fetches.clone(),
        };
        providers.push((blob_provider(handler, &[&lookup]).await, fetches));
    }
    let mut providers = providers.into_iter();
    let (holder, holder_fetches) = providers.next().unwrap();
    let (signal, signal_fetches) = providers.next().unwrap();
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let admin = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let stranger = SigningKey::from_bytes(&[0x42; 32]);
    let blob_hash = crypto::sha256_hex(blob.as_bytes());

    // A key the team does not know names the genuine blob under a version it does not
    // sign...
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            version + 7,
            &blob_hash,
            blob.len(),
            holder.endpoint().id(),
        ))
        .await
        .unwrap();
    // ...and the shared lane, which runs one fetch at a time, fetches the next blob of that
    // key once it settled the genuine one.
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            1,
            &crypto::sha256_hex(signal_blob.as_bytes()),
            signal_blob.len(),
            signal.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the next blob of the unknown key must be fetched",
        async || signal_fetches.load(Ordering::Relaxed) == 1,
    )
    .await;
    assert_eq!(holder_fetches.load(Ordering::Relaxed), 1);
    // The correct announcement of the admin is then applied.
    sender
        .broadcast(announcement_of_size(
            &team,
            &admin,
            version,
            &blob_hash,
            blob.len(),
            holder.endpoint().id(),
        ))
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the correct announcement of the admin must be applied",
        async || stored(&a_db, &team).await.as_deref() == Some(blob.as_str()),
    )
    .await;
    for router in [holder, signal, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// An announcement that understates the size of a genuine blob, from a key the team does not
/// know and naming an honest provider, makes that provider send nothing, however often the
/// device tries the fetch again.
#[tokio::test]
async fn an_undersized_announcement_makes_the_provider_send_nothing() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let elsewhere = second_device(&a_db, &team).await;
    let ((), (blob, version)) = TeamService::with_key(elsewhere, secret.clone())
        .mutate_as_admin(&team, |payload, _| {
            payload.name = "Changed elsewhere".into();
            Ok(())
        })
        .await
        .unwrap();
    let (device, lookup) = replica(quiet(), &a_db, &secret).await;
    let published = blob_transfer::PublishedBlobs::default();
    published.insert(&team, &blob);
    let server = Arc::new(
        blob_transfer::BlobServer::new(published, second_device(&a_db, &team).await)
            .with_secret_key(&secret),
    );
    let connections = Arc::new(AtomicUsize::new(0));
    let handler = Counting {
        inner: Arc::clone(&server),
        connections: connections.clone(),
    };
    let provider = blob_provider(handler, &[&lookup]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    device
        .subscribe_team(&quiet(), &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (peer, sender, _drain) = injector(&topic, &[&device], &[&lookup]).await;
    let stranger = SigningKey::from_bytes(&[0x42; 32]);
    sender
        .broadcast(announcement_of_size(
            &team,
            &stranger,
            version,
            &crypto::sha256_hex(blob.as_bytes()),
            blob.len() - 1,
            provider.endpoint().id(),
        ))
        .await
        .unwrap();
    // The device tries the fetch, then tries it again...
    eventually(
        Duration::from_secs(10),
        "the device must try the fetch again",
        async || connections.load(Ordering::Relaxed) >= 2,
    )
    .await;
    // ...and the provider never answered with the blob.
    assert_eq!(server.answered_bytes(), 0);
    for router in [provider, peer] {
        router.shutdown().await.unwrap();
    }
    device.stop().await.unwrap();
}

/// A tombstone round never holds the listener: while one waits for the turn of its team,
/// the device still takes the announcements of its neighbors, and the round runs once the
/// turn is free.
#[tokio::test]
async fn a_waiting_tombstone_round_leaves_the_listener_free() {
    let (a_db, secret, team, _) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let (a_emitter, a_events) = recording();
    let (a, a_lookup) = replica(a_emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(quiet(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = TeamService::with_key(a_db.clone(), secret.clone())
        .get_team(&team)
        .await
        .unwrap()
        .topic_id
        .unwrap();
    a.subscribe_team(&a_emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    let recipient = identity_of(&crypto::test_helpers::generate_secret_key());
    a.publish_tombstone(&team, "pending", 2, &recipient, &secret)
        .await
        .unwrap();
    // The turn of the team is held, so the round the next neighbor starts waits...
    let turn = a.announcement_sequence.tombstone_turn(&team).await;
    b.subscribe_team(&quiet(), &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(10),
        "the second device must connect",
        async || emitted(&a_events, events::TEAM_PEER_CONNECTED),
    )
    .await;
    // ...yet the listener still takes the change the other device announces.
    change(&b, &b_db, &team, &secret).await;
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    eventually(
        Duration::from_secs(10),
        "the change must be applied while the round waits",
        async || {
            a_teams
                .get_team_payload(&team)
                .await
                .unwrap()
                .payload
                .description
                .as_deref()
                == Some("Changed")
        },
    )
    .await;
    let before = crate::domain::settings::repository::get_announcement_sequence(&a_db)
        .await
        .unwrap();
    drop(turn);
    eventually(
        Duration::from_secs(10),
        "the round must run once the turn is free",
        async || {
            crate::domain::settings::repository::get_announcement_sequence(&a_db)
                .await
                .unwrap()
                > before
        },
    )
    .await;
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
