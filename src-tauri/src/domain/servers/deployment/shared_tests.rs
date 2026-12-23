use super::{
    SiteRequest,
    shared::{DeploymentEnvironment, DeploymentSiteService, SiteLinkError},
};
use crate::domain::dns01::{
    binding::{Dns01Error, Dns01Request, SiteDns01},
    derivation::{Dns01Derivation, Dns01Refusal},
    provider::{Dns01Credential, Dns01Provider, DnsHost, UnservedReason},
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
            22,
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
        dns01: None,
        tunneled: false,
    }
}

#[tokio::test]
async fn shared_site_is_usable_on_a_second_device_without_the_local_checkout() {
    let (db, secret, team, server) = setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, (blob, _)) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "My app".into(),
            None,
        )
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
            .link(
                &team,
                "missing",
                request(),
                DeploymentEnvironment::Production,
                "App".into(),
                None
            )
            .await
            .is_err()
    );
    let (linked, _) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    assert!(
        sites
            .link(
                &team,
                &server,
                request(),
                DeploymentEnvironment::Production,
                "App".into(),
                None
            )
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
    assert!(
        sites
            .request_removal(&team, "another-server", &linked.id)
            .await
            .is_err()
    );
    assert!(sites.get_active(&team, &server, &linked.id).await.is_ok());
    sites
        .request_removal(&team, &server, &linked.id)
        .await
        .unwrap();
    assert!(sites.get_active(&team, &server, &linked.id).await.is_err());
    assert!(
        sites
            .link(
                &team,
                &server,
                request(),
                DeploymentEnvironment::Production,
                "App".into(),
                None
            )
            .await
            .is_err()
    );
    sites
        .finish_removal(&team, &server, &linked.id)
        .await
        .unwrap();
    let (replacement, _) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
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
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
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
            .link(
                &team,
                &server,
                request(),
                DeploymentEnvironment::Production,
                "App".into(),
                None
            )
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

fn cloudflare(zone: &str) -> Dns01Request {
    Dns01Request {
        derivation: Ok(Dns01Derivation {
            provider: Dns01Provider::Cloudflare,
            zone: zone.into(),
        }),
        acme_email: Some("ops@example.com".into()),
    }
}

async fn deposit(db: &SqlitePool, secret: &str, team: &str, server: &str, zone: &str) {
    ServerService::new(TeamService::with_key(db.clone(), secret.to_owned()))
        .register_dns01_credential(
            team,
            server,
            Dns01Credential {
                provider: Dns01Provider::Cloudflare,
                zone: zone.into(),
            },
        )
        .await
        .unwrap();
}

async fn linked_sites(db: &SqlitePool, secret: &str, team: &str) -> usize {
    TeamService::with_key(db.clone(), secret.to_owned())
        .get_team(team)
        .await
        .unwrap()
        .deployment_sites
        .len()
}

#[tokio::test]
async fn a_site_taking_dns01_keeps_its_binding_in_its_configuration() {
    let (db, secret, team, server) = setup().await;
    deposit(&db, &secret, &team, &server, "example.com").await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, _) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            Some(cloudflare("example.com")),
        )
        .await
        .unwrap();
    let expected = SiteDns01 {
        provider: Dns01Provider::Cloudflare,
        zone: "example.com".into(),
        acme_email: "ops@example.com".into(),
    };
    assert_eq!(linked.configuration.dns01.as_ref(), Some(&expected));
    let restored = sites.get_active(&team, &server, &linked.id).await.unwrap();
    assert_eq!(restored.request().dns01, Some(expected));
}

#[tokio::test]
async fn a_site_without_the_token_of_its_zone_is_not_linked() {
    let (db, secret, team, server) = setup().await;
    deposit(&db, &secret, &team, &server, "example.org").await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let refused = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            Some(cloudflare("example.com")),
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(SiteLinkError::Dns01(Dns01Error::TokenMissing { ref zone, .. })) if zone == "example.com"
        ),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

#[tokio::test]
async fn a_site_whose_zone_no_provider_serves_is_not_linked() {
    let (db, secret, team, server) = setup().await;
    deposit(&db, &secret, &team, &server, "example.com").await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let refusal = Dns01Refusal::UnservedHost {
        zone: "example.com".into(),
        host: DnsHost::Hetzner,
        reason: UnservedReason::NoZoneScopedToken,
    };
    let refused = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            Some(Dns01Request {
                derivation: Err(refusal.clone()),
                acme_email: Some("ops@example.com".into()),
            }),
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Dns01(Dns01Error::Derivation(ref r))) if *r == refusal),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

#[tokio::test]
async fn a_request_never_supplies_its_own_dns01_binding() {
    let (db, secret, team, server) = setup().await;
    deposit(&db, &secret, &team, &server, "example.com").await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let supplied = SiteRequest {
        dns01: Some(SiteDns01 {
            provider: Dns01Provider::Cloudflare,
            zone: "example.com".into(),
            acme_email: "ops@example.com".into(),
        }),
        ..request()
    };
    for dns01 in [None, Some(cloudflare("example.com"))] {
        let refused = sites
            .link(
                &team,
                &server,
                supplied.clone(),
                DeploymentEnvironment::Production,
                "App".into(),
                dns01,
            )
            .await;
        assert!(
            matches!(refused, Err(SiteLinkError::Team(_))),
            "{refused:?}"
        );
    }
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

/// Gives the qualification server a Cloudflare tunnel, materialized or not.
async fn tunnel(db: &SqlitePool, secret: &str, team: &str, tunnel_id: Option<&str>) {
    use crate::domain::teams::model::ServerTunnel;
    let tunnel = ServerTunnel {
        integration_id: "cloudflare".into(),
        zone_id: "zone".into(),
        zone_name: "example.com".into(),
        ssh_subdomain: "ssh".into(),
        tunnel_id: tunnel_id.map(Into::into),
        tunnel_token: None,
        dns_record_id: None,
        previous_tunnel_id: None,
        previous_tunnel_token: None,
    };
    TeamService::with_key(db.clone(), secret.to_owned())
        .mutate_as_admin(team, |payload, _| {
            payload.servers[0].tunnel = Some(tunnel);
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_site_of_a_tunneled_server_is_tunneled_and_routed_by_its_tunnel() {
    let (db, secret, team, server) = setup().await;
    tunnel(&db, &secret, &team, Some("tunnel")).await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, (blob, _)) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    assert!(linked.configuration.tunneled);
    assert!(
        sites
            .get_active(&team, &server, &linked.id)
            .await
            .unwrap()
            .request()
            .tunneled
    );
    let payload = TeamService::with_key(db.clone(), secret.clone())
        .get_team_payload(&team)
        .await
        .unwrap()
        .payload;
    assert_eq!(
        super::shared::tunneled_hostnames(&payload, &server),
        ["shared.example.com"]
    );
    assert!(!blob.is_empty());
}

#[tokio::test]
async fn a_site_of_an_exposed_server_is_not_tunneled() {
    let (db, secret, team, server) = setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, _) = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    assert!(!linked.configuration.tunneled);
}

#[tokio::test]
async fn a_tunneled_site_waits_for_its_tunnel_and_takes_no_certificate() {
    let (db, secret, team, server) = setup().await;
    tunnel(&db, &secret, &team, None).await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let refused = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    tunnel(&db, &secret, &team, Some("tunnel")).await;
    deposit(&db, &secret, &team, &server, "example.com").await;
    let refused = sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            Some(cloudflare("example.com")),
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

#[tokio::test]
async fn a_request_never_supplies_its_own_tunnel() {
    let (db, secret, team, server) = setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let supplied = SiteRequest {
        tunneled: true,
        ..request()
    };
    let refused = sites
        .link(
            &team,
            &server,
            supplied,
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

#[tokio::test]
async fn a_tunneled_site_never_takes_the_ssh_hostname() {
    let (db, secret, team, server) = setup().await;
    tunnel(&db, &secret, &team, Some("tunnel")).await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let ssh = SiteRequest {
        domain: "ssh.example.com".into(),
        ..request()
    };
    let refused = sites
        .link(
            &team,
            &server,
            ssh,
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}

fn preview() -> SiteRequest {
    SiteRequest {
        id: "previews".into(),
        domain: "preview.example.com".into(),
        blue_port: 19000,
        green_port: 19009,
        ..request()
    }
}

#[tokio::test]
async fn a_preview_takes_its_range_and_every_name_under_its_domain() {
    let (db, secret, team, server) = setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let (linked, _) = sites
        .link(
            &team,
            &server,
            preview(),
            DeploymentEnvironment::Preview,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    assert_eq!(linked.environment, DeploymentEnvironment::Preview);
    let clashes = [
        SiteRequest {
            domain: "pr-3.preview.example.com".into(),
            ..request()
        },
        SiteRequest {
            blue_port: 19004,
            green_port: 19100,
            ..request()
        },
    ];
    for clash in clashes {
        let refused = sites
            .link(
                &team,
                &server,
                clash,
                DeploymentEnvironment::Production,
                "App".into(),
                None,
            )
            .await;
        assert!(
            matches!(refused, Err(SiteLinkError::Team(_))),
            "{refused:?}"
        );
    }
    let over_production = SiteRequest {
        id: "other".into(),
        domain: "example.com".into(),
        blue_port: 20000,
        green_port: 20009,
        ..request()
    };
    sites
        .link(
            &team,
            &server,
            request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    let refused = sites
        .link(
            &team,
            &server,
            over_production,
            DeploymentEnvironment::Preview,
            "App".into(),
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 2);
}

#[tokio::test]
async fn a_preview_needs_an_exposed_server_and_takes_no_dns01() {
    let (db, secret, team, server) = setup().await;
    deposit(&db, &secret, &team, &server, "example.com").await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), secret.clone()));
    let refused = sites
        .link(
            &team,
            &server,
            preview(),
            DeploymentEnvironment::Preview,
            "App".into(),
            Some(cloudflare("example.com")),
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    tunnel(&db, &secret, &team, Some("tunnel")).await;
    let refused = sites
        .link(
            &team,
            &server,
            preview(),
            DeploymentEnvironment::Preview,
            "App".into(),
            None,
        )
        .await;
    assert!(
        matches!(refused, Err(SiteLinkError::Team(_))),
        "{refused:?}"
    );
    assert_eq!(linked_sites(&db, &secret, &team).await, 0);
}
