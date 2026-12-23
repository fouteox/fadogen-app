use super::TeamService;
use crate::domain::identity::service::derive_public_key;
use crate::domain::integrations::model::IntegrationType;
use crate::domain::teams::crdt;
use crate::domain::teams::crypto;
use crate::domain::teams::envelope::TeamPayload;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::model::{HostAccess, Integration, Server, ServerStatus, TeamRole};
use sqlx::sqlite::SqlitePoolOptions;

fn integration(id: &str, rotated_generation: u64) -> Integration {
    Integration {
        id: id.to_string(),
        provider: IntegrationType::DigitalOcean,
        credentials: "{}".to_string(),
        created_at: "2025-01-01T00:00:00Z".to_string(),
        rotated_generation,
        rotation: None,
    }
}

/// A server whose `managed_username` is `Some` exactly when `provisioned`, last
/// rotated at `rotated_generation`. Its app-managed keypairs are unique strings
/// so a regeneration is observable.
fn server(id: &str, provisioned: bool, rotated_generation: u64) -> Server {
    Server {
        id: id.to_string(),
        name: id.to_string(),
        provider: None,
        ip: "203.0.113.1".to_string(),
        status: if provisioned {
            ServerStatus::Ready
        } else {
            ServerStatus::Created
        },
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
        managed_private_key: Some(format!("PRIV-{id}")),
        managed_public_key: Some(format!("PUB-{id}")),
        admin_private_key: Some(format!("ADMIN-{id}")),
        admin_public_key: Some(format!("ADMINPUB-{id}")),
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

fn payload(integrations: Vec<Integration>) -> TeamPayload {
    TeamPayload {
        deployment_sites: vec![],
        site_secret_emissions: vec![],
        site_secret_incidents: vec![],
        retired_integrations: vec![],
        name: "T".to_string(),
        description: None,
        topic_id: None,
        integrations,
        servers: vec![],
        members: vec![],
        rotation_generation: 0,
    }
}

/// Sets up an on-disk team and returns (dir, pool, team_id, founder secret).
async fn team_on_disk() -> (tempfile::TempDir, sqlx::SqlitePool, String, String) {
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
    let creator_sk = TeamService::signing_keypair_from_secret(&secret).expect("signing key");
    let team_id = uuid::Uuid::new_v4().to_string();
    let mut tx = pool.begin().await.unwrap();
    TeamService::create_team_in_tx(
        &mut tx,
        &team_id,
        "t",
        None,
        &creator_pk,
        "founder",
        &creator_sk,
    )
    .await
    .expect("create team");
    tx.commit().await.unwrap();
    (dir, pool, team_id, secret)
}

fn signing_identity_of(secret: &str) -> String {
    crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(secret)
            .unwrap()
            .verifying_key(),
    )
}

async fn add_test_member(teams: &TeamService, team: &str, role: TeamRole) -> String {
    let secret = crypto::test_helpers::generate_secret_key();
    let key = derive_public_key(&secret).unwrap();
    teams
        .add_member(team, &key, &signing_identity_of(&secret), "Member", role)
        .await
        .unwrap();
    key
}
mod concurrency;
mod control_log;
mod eviction;
mod membership;
mod merge;
mod persistence;
mod removal;
mod rotation;
