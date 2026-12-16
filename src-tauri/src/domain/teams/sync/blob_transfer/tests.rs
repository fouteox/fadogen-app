use super::*;
use crate::domain::servers::deployment::shared_tests;
use crate::domain::teams::model::TeamRole;
use crate::domain::teams::service::TeamService;
use iroh::protocol::Router;

/// A device serving over `handler` and a device that can reach it.
async fn serving(handler: impl ProtocolHandler) -> (Router, Endpoint, EndpointId) {
    let (server, _) = super::super::loopback_endpoint().await;
    let (client, client_lookup) = super::super::loopback_endpoint().await;
    client_lookup.add_endpoint_info(server.addr());
    let id = server.id();
    let router = Router::builder(server)
        .accept(TEAM_BLOB_ALPN, handler)
        .spawn();
    (router, client, id)
}

/// One more device that can reach the server behind `router`.
async fn another_device(router: &Router) -> Endpoint {
    let (device, lookup) = super::super::loopback_endpoint().await;
    lookup.add_endpoint_info(router.endpoint().addr());
    device
}

/// The signing key of the member whose age key is `secret`.
fn signer_of(secret: &str) -> SigningKey {
    TeamService::signing_keypair_from_secret(secret).unwrap()
}

/// A signing key no team knows.
fn outsider(seed: u8) -> SigningKey {
    SigningKey::from_bytes(&[seed; 32])
}

/// The blob a team stores, and its SHA-256 hex digest.
async fn stored_blob(db: &SqlitePool, team: &str) -> (String, String) {
    let blob = TeamRepository::new(db.clone())
        .get_blob(team)
        .await
        .unwrap()
        .unwrap();
    let blob_hash = crypto::sha256_hex(blob.as_bytes());
    (blob, blob_hash)
}

mod authentication;
mod budgets;
mod deadlines;
mod fetching;
mod persisted;
mod sizes;
mod tombstones;
