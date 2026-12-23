use super::*;
use crate::domain::identity::service::derive_public_key;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::teams::crypto;
use crate::domain::teams::model::{HostAccess, Server, ServerTunnel};
use sqlx::sqlite::SqlitePoolOptions;

/// Spins up a fresh on-disk SQLite team, returning the temp dir (kept alive so
/// the db file survives), the pool, the team id, and the admin secret key.
async fn setup() -> (tempfile::TempDir, sqlx::SqlitePool, String, String) {
    let dir = tempfile::tempdir().expect("temp dir");
    let db_path = dir.path().join("fadogen-test.sqlite");
    let url = format!("sqlite:{}?mode=rwc", db_path.display());
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&url)
        .await
        .expect("connect temp sqlite");
    sqlx::migrate!().run(&pool).await.expect("run migrations");

    let secret = crypto::test_helpers::generate_secret_key();
    let creator_pk = derive_public_key(&secret).expect("derive public key");
    let team_id = uuid::Uuid::new_v4().to_string();
    let mut tx = pool.begin().await.unwrap();
    let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
    TeamService::create_team_in_tx(
        &mut tx,
        &team_id,
        "t",
        None,
        &creator_pk,
        "creator",
        &creator_sk,
    )
    .await
    .expect("create team");
    tx.commit().await.unwrap();

    (dir, pool, team_id, secret)
}

fn tunneled_server(
    id: &str,
    provisioned: bool,
    rotated_generation: u64,
    materialized: bool,
) -> Server {
    Server {
        id: id.to_string(),
        name: id.to_string(),
        provider: None,
        ip: "203.0.113.1".to_string(),
        status: ServerStatus::Ready,
        provider_server_id: None,
        integration_id: None,
        provisioning_integration_id: None,
        provider_ssh_key_id: None,
        username: Some("root".to_string()),
        port: Some(22),
        sshd_port: 22,
        password: None,
        sudo_password: None,
        initial_private_key: None,
        initial_agent_public_key: None,
        host_access: HostAccess::Initial,
        managed_username: provisioned.then(|| "deploy".to_string()),
        managed_private_key: Some("PRIV".to_string()),
        managed_public_key: Some("PUB".to_string()),
        admin_private_key: Some("ADMIN".to_string()),
        admin_public_key: Some("ADMINPUB".to_string()),
        tunnel: Some(ServerTunnel {
            integration_id: "int-cf".to_string(),
            zone_id: "z".to_string(),
            zone_name: "example.com".to_string(),
            ssh_subdomain: "ssh".to_string(),
            tunnel_id: materialized.then(|| "old-id".to_string()),
            tunnel_token: materialized.then(|| "old-tok".to_string()),
            dns_record_id: materialized.then(|| "rec".to_string()),
            previous_tunnel_id: None,
            previous_tunnel_token: None,
        }),
        dns_providers: vec![],
        rotated_generation,
        rotation_in_progress: false,
        rotation_error: None,
        previous_initial_public: None,
        previous_managed_public: None,
        previous_admin_public: None,
        rotation: None,
        created_at: "2025-01-01T00:00:00Z".to_string(),
    }
}

/// Adds a member to `team_id` and returns its secret key.
async fn add_member(team: &TeamService, team_id: &str) -> String {
    let member = crypto::test_helpers::generate_secret_key();
    let member_signing = TeamService::signing_keypair_from_secret(&member).unwrap();
    team.add_member(
        team_id,
        &derive_public_key(&member).unwrap(),
        &crypto::verifying_key_to_base64(&member_signing.verifying_key()),
        "Member",
        crate::domain::teams::model::TeamRole::Member,
    )
    .await
    .expect("add a member");
    member
}

/// An unprovisioned **cloud** server (a bootstrap key + a provider key id),
/// last rotated at `rotated_generation`. With an empty `ip` it is `WaitingForIp`
/// (the provider hasn't assigned an address yet), otherwise `Created`.
fn cloud_server(id: &str, rotated_generation: u64, ip: &str) -> Server {
    Server {
        id: id.to_string(),
        name: id.to_string(),
        provider: Some(IntegrationType::DigitalOcean),
        ip: ip.to_string(),
        status: if ip.is_empty() {
            ServerStatus::WaitingForIp
        } else {
            ServerStatus::Created
        },
        provider_server_id: Some("123".to_string()),
        integration_id: Some("int-do".to_string()),
        provisioning_integration_id: Some("int-do".to_string()),
        provider_ssh_key_id: Some("key-1".to_string()),
        username: Some("root".to_string()),
        port: Some(22),
        sshd_port: 22,
        password: None,
        sudo_password: None,
        initial_private_key: Some(format!("BOOTSTRAP-{id}")),
        initial_agent_public_key: None,
        host_access: HostAccess::Initial,
        managed_username: None,
        managed_private_key: Some("PRIV".to_string()),
        managed_public_key: Some("PUB".to_string()),
        admin_private_key: Some("ADMIN".to_string()),
        admin_public_key: Some("ADMINPUB".to_string()),
        tunnel: None,
        dns_providers: vec![],
        rotated_generation,
        rotation_in_progress: false,
        rotation_error: None,
        previous_initial_public: None,
        previous_managed_public: None,
        previous_admin_public: None,
        rotation: None,
        created_at: "2025-01-01T00:00:00Z".to_string(),
    }
}

mod access;
mod keys;
mod tunnels;
