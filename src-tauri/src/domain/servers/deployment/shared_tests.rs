use super::{
    SiteRequest,
    shared::{DeploymentEnvironment, DeploymentSiteService},
};
use crate::domain::{
    identity::service::derive_public_key,
    servers::{model::AddCustomServerParams, service::ServerService},
    teams::{crypto, model::TeamRole, repository::TeamRepository, service::TeamService},
};
use sqlx::{SqlitePool, sqlite::SqlitePoolOptions};

pub(crate) async fn pool() -> SqlitePool {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::migrate!().run(&pool).await.unwrap();
    pool
}

pub(crate) async fn setup() -> (SqlitePool, String, String, String) {
    let db = pool().await;
    let secret = crypto::test_helpers::generate_secret_key();
    let signing = TeamService::signing_keypair_from_secret(&secret).unwrap();
    let team = uuid::Uuid::new_v4().to_string();
    let mut tx = db.begin().await.unwrap();
    TeamService::create_team_in_tx(
        &mut tx,
        &team,
        "Team",
        None,
        &derive_public_key(&secret).unwrap(),
        "Admin",
        &signing,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let teams = || TeamService::with_key(db.clone(), secret.clone());
    let (server, _) = ServerService::new(teams())
        .add_custom_server(
            &team,
            AddCustomServerParams {
                name: "Qualification".into(),
                ip: "192.0.2.1".into(),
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
    teams()
        .mutate_as_admin(&team, |payload, _| {
            payload.servers[0].managed_username = Some("deploy".into());
            Ok(())
        })
        .await
        .unwrap();
    (db, secret, team, server.id)
}

pub(crate) fn request() -> SiteRequest {
    SiteRequest {
        id: "my-app".into(),
        project_id: "originating-checkout-only".into(),
        domain: "shared.example.com".into(),
        repository: "ghcr.io/qualification/app".into(),
        container_port: 80,
        blue_port: 18080,
        green_port: 18081,
        health_path: "/".into(),
    }
}

#[tokio::test]
async fn shared_site_is_usable_on_a_second_device_without_the_local_checkout() {
    let (db, secret, team, server) = setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, (blob, _)) = sites
        .link(&team, &server, request(), "My app".into())
        .await
        .unwrap();
    let anchor: String = sqlx::query_scalar("SELECT trusted_genesis_hash FROM teams WHERE id = ?")
        .bind(&team)
        .fetch_one(&db)
        .await
        .unwrap();
    let other = pool().await;
    let mut tx = other.begin().await.unwrap();
    TeamRepository::create_full_tx(&mut tx, &team, &crate::infra::now_rfc3339(), &blob, &anchor)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let other_sites = DeploymentSiteService::new(TeamService::with_key(other.clone(), secret));
    let restored = other_sites
        .get_active(&team, &server, &linked.id)
        .await
        .unwrap();
    assert_eq!(restored, linked);
    assert_eq!(restored.environment, DeploymentEnvironment::Production);
    assert!(uuid::Uuid::parse_str(&restored.id).is_ok());
    assert_ne!(restored.id, restored.configuration.id);
    assert_eq!(restored.request().id, restored.id);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM projects")
        .fetch_one(&other)
        .await
        .unwrap();
    assert_eq!(count, 0);
    let configuration = restored.request().configuration().unwrap();
    assert!(
        super::workflow::render(&restored.request())
            .unwrap()
            .contains(&restored.id)
    );
    if let Ok(path) = std::env::var("FADOGEN_SHARED_SITE_FIXTURE") {
        std::fs::write(path, configuration).unwrap();
    }
}

#[tokio::test]
async fn shared_site_reserves_target_until_removal_and_never_reuses_identity() {
    let (db, secret, team, server) = setup().await;
    let teams = || TeamService::with_key(db.clone(), secret.clone());
    let sites = DeploymentSiteService::new(teams());
    assert!(
        sites
            .link(&team, "missing", request(), "App".into())
            .await
            .is_err()
    );
    let (linked, _) = sites
        .link(&team, &server, request(), "App".into())
        .await
        .unwrap();
    assert!(
        sites
            .link(&team, &server, request(), "App".into())
            .await
            .is_err()
    );
    assert!(
        sites
            .get_active(&team, "another-server", &linked.id)
            .await
            .is_err()
    );
    assert!(
        ServerService::new(teams())
            .delete_server(&team, &server)
            .await
            .is_err()
    );
    assert!(
        sites
            .finish_removal(&team, &server, &linked.id)
            .await
            .is_err()
    );
    sites
        .request_removal(&team, &server, &linked.id)
        .await
        .unwrap();
    assert!(sites.get_active(&team, &server, &linked.id).await.is_err());
    assert!(
        sites
            .link(&team, &server, request(), "App".into())
            .await
            .is_err()
    );
    sites
        .finish_removal(&team, &server, &linked.id)
        .await
        .unwrap();
    let (replacement, _) = sites
        .link(&team, &server, request(), "App".into())
        .await
        .unwrap();
    assert_ne!(replacement.id, linked.id);
    assert!(
        teams()
            .get_team(&team)
            .await
            .unwrap()
            .deployment_sites
            .iter()
            .any(|s| s.id == linked.id && s.removed)
    );
}

#[tokio::test]
async fn team_member_cannot_create_deploy_or_remove_shared_sites() {
    let (db, secret, team, server) = setup().await;
    let teams = TeamService::with_key(db.clone(), secret.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret));
    let (linked, _) = sites
        .link(&team, &server, request(), "App".into())
        .await
        .unwrap();
    let member = crypto::test_helpers::generate_secret_key();
    let member_signing = TeamService::signing_keypair_from_secret(&member).unwrap();
    teams
        .add_member(
            &team,
            &derive_public_key(&member).unwrap(),
            &crypto::verifying_key_to_base64(&member_signing.verifying_key()),
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db, member));
    assert!(
        sites
            .link(&team, &server, request(), "App".into())
            .await
            .is_err()
    );
    assert!(sites.get_active(&team, &server, &linked.id).await.is_err());
    assert!(
        sites
            .request_removal(&team, &server, &linked.id)
            .await
            .is_err()
    );
    assert!(
        sites
            .finish_removal(&team, &server, &linked.id)
            .await
            .is_err()
    );
}
