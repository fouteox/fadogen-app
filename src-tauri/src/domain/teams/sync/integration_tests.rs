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
use iroh_gossip::{ALPN, Gossip, GossipSender};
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
) -> (Router, iroh_gossip::GossipTopic) {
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

mod admission;
mod devices;
mod divergence;
mod eviction;
mod fairness;
mod incidents;
mod messages;
mod providers;
mod publication;
mod rejection;
mod rounds;
mod sites;
mod versions;

use devices::Devices;
use messages::*;
use providers::*;
use publication::announcement_observer;
