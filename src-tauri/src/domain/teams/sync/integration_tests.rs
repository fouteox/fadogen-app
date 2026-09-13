//! Real loopback QUIC/gossip through the production subscription and listener.
use super::*;
use crate::domain::servers::deployment::{shared::DeploymentSiteService, shared_tests};
use crate::domain::teams::{repository::TeamRepository, service::TeamService};
use iroh::{Endpoint, address_lookup::memory::MemoryLookup, endpoint::presets, protocol::Router};
use iroh_gossip::{ALPN, net::Gossip};
use std::time::Duration;

async fn replica(emitter: EventEmitter) -> (SyncState, MemoryLookup) {
    let lookup = MemoryLookup::new();
    let endpoint = Endpoint::builder(presets::Minimal)
        .address_lookup(lookup.clone())
        .bind_addr("127.0.0.1:0".parse::<std::net::SocketAddr>().unwrap())
        .unwrap()
        .bind()
        .await
        .unwrap();
    let gossip = Gossip::builder()
        .max_message_size(super::protocol::MAX_SYNC_MESSAGE_BYTES)
        .spawn(endpoint.clone());
    let router = Router::builder(endpoint.clone())
        .accept(ALPN, gossip.clone())
        .spawn();
    (
        SyncState {
            endpoint,
            gossip,
            router,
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

#[tokio::test]
async fn shared_site_creation_and_removal_converge_over_real_gossip() {
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let b_db = shared_tests::pool().await;
    let row = TeamRepository::new(a_db.clone())
        .get_by_id(&team)
        .await
        .unwrap();
    let mut tx = b_db.begin().await.unwrap();
    TeamRepository::create_full_tx(
        &mut tx,
        &team,
        &row.created_at,
        row.encrypted_blob.as_deref().unwrap(),
        row.trusted_genesis_hash.as_deref().unwrap(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let changes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let changed = changes.clone();
    let emitter: EventEmitter = Arc::new(move |name: &str, _: serde_json::Value| {
        if name == events::TEAM_BLOB_UPDATED {
            changed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    });
    let (a, a_lookup) = replica(emitter.clone()).await;
    let (b, b_lookup) = replica(emitter.clone()).await;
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
