use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn incidents_block_the_affected_scope_and_ssh_rotation_never_settles_recovery() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let (first, _) = sites
        .link(
            &team,
            &server,
            shared_tests::request(),
            DeploymentEnvironment::Production,
            "First".into(),
            None,
        )
        .await
        .unwrap();
    let mut request = shared_tests::request();
    request.id = "second".into();
    request.project_id = "second".into();
    request.domain = "second.example.com".into();
    request.blue_port += 2;
    request.green_port += 2;
    let (second, _) = sites
        .link(
            &team,
            &server,
            request,
            DeploymentEnvironment::Production,
            "Second".into(),
            None,
        )
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    for site in [&first, &second] {
        assert_eq!(
            secrets.get_status(&team, &server, &site.id).await.unwrap(),
            SecretStatus::Missing
        );
        secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .unwrap();
    }
    assert!(
        published(&secrets, &team, &server, &first.id)
            .await
            .unwrap()
            .value
            != published(&secrets, &team, &server, &second.id)
                .await
                .unwrap()
                .value
    );
    assert!(
        secrets
            .declare_incident(
                &team,
                IncidentScope::Site(first.id.clone()),
                IncidentKind::HostCompromise
            )
            .await
            .is_err()
    );
    secrets
        .declare_incident(
            &team,
            IncidentScope::Site(first.id.clone()),
            IncidentKind::Disclosure,
        )
        .await
        .unwrap();
    assert_eq!(
        secrets.get_status(&team, &server, &first.id).await.unwrap(),
        SecretStatus::RecoveryRequired
    );
    assert!(
        secrets
            .generate_app_secret(&team, &server, &first.id)
            .await
            .is_err()
    );
    assert!(
        published(&secrets, &team, &server, &first.id)
            .await
            .is_err()
    );
    assert!(
        published(&secrets, &team, &server, &second.id)
            .await
            .is_ok()
    );
    secrets
        .declare_incident(
            &team,
            IncidentScope::Server(server.clone()),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    assert!(
        published(&secrets, &team, &server, &second.id)
            .await
            .is_err()
    );
    // No credential is exposed, so no rotation is required, even though both sites wait for a
    // recovery.
    let sorted = |mut ids: Vec<String>| {
        ids.sort();
        ids
    };
    let both = sorted(vec![first.id.clone(), second.id.clone()]);
    let blocked_for_recovery = |blocked: Vec<BlockedSiteSecret>| {
        assert!(
            blocked
                .iter()
                .all(|site| site.reason == SecretBlock::RecoveryRequired)
        );
        sorted(blocked.into_iter().map(|site| site.site_id).collect())
    };
    let view = teams.get_team(&team).await.unwrap();
    assert!(!view.rotation_required);
    assert_eq!(blocked_for_recovery(view.blocked_site_secrets), both);
    teams
        .mutate_as_admin(&team, |payload, _| {
            payload.rotation_generation += 1;
            for server in &mut payload.servers {
                server.rotated_generation = payload.rotation_generation;
            }
            Ok(())
        })
        .await
        .unwrap();
    // Rotating the keys settles no site secret, and requires no rotation either.
    let view = teams.get_team(&team).await.unwrap();
    assert!(!view.rotation_required);
    assert_eq!(blocked_for_recovery(view.blocked_site_secrets), both);
    assert!(
        secrets
            .generate_app_secret(&team, &server, &second.id)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn prior_team_exposure_and_site_removal_block_initial_publication() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let site = link_app(&sites, &team, &server).await;
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    assert!(
        secrets
            .generate_app_secret(&team, "wrong-server", &site.id)
            .await
            .is_err()
    );
    teams
        .mutate_as_admin(&team, |payload, _| {
            payload.rotation_generation += 1;
            Ok(())
        })
        .await
        .unwrap();
    assert!(
        secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .is_err()
    );
    sites
        .request_removal(&team, &server, &site.id)
        .await
        .unwrap();
    assert!(published(&secrets, &team, &server, &site.id).await.is_err());
    assert!(secrets.get_status(&team, &server, &site.id).await.is_err());
}

#[tokio::test]
async fn member_cannot_issue_publish_or_declare_incidents() {
    use crate::domain::{
        identity::service::derive_public_key,
        teams::{crypto, model::TeamRole},
    };
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let site = link_test_app(&db, &key, &team, &server).await;
    SiteSecretService::new(TeamService::with_key(db.clone(), key))
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let member = crypto::test_helpers::generate_secret_key();
    let signing = TeamService::signing_keypair_from_secret(&member).unwrap();
    teams
        .add_member(
            &team,
            &derive_public_key(&member).unwrap(),
            &crypto::verifying_key_to_base64(&signing.verifying_key()),
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db, member));
    assert!(
        secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .is_err()
    );
    assert!(published(&secrets, &team, &server, &site.id).await.is_err());
    assert!(secrets.get_status(&team, &server, &site.id).await.is_err());
    assert!(
        secrets
            .declare_incident(
                &team,
                IncidentScope::Site(site.id),
                IncidentKind::Disclosure
            )
            .await
            .is_err()
    );
}
