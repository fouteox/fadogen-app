use super::*;
use crate::domain::servers::deployment::{shared::DeploymentSiteService, shared_tests};

#[tokio::test]
async fn issuance_is_persisted_encrypted_before_publication_and_replays_the_same_value() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(teams())
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(teams());
    let (id, (blob, _)) = secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let publication = secrets.publication(&team, &server, &site.id).await.unwrap();
    assert_eq!(publication.id, id);
    assert_eq!(publication.value.0.len(), 64);
    assert!(!blob.contains(&publication.value.0));
    assert!(!format!("{publication:?}").contains(&publication.value.0));
    assert_eq!(
        publication,
        secrets.publication(&team, &server, &site.id).await.unwrap()
    );
    let ipc = serde_json::to_string(&teams().get_team(&team).await.unwrap()).unwrap();
    assert!(!ipc.contains(&publication.value.0));
}

#[tokio::test]
async fn concurrent_issuances_and_incidents_survive_merge_without_mixing_values() {
    use crate::domain::teams::crdt;
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let payload = teams.get_team_payload(&team).await.unwrap().payload;
    let base = crdt::snapshot_from_payload(&payload).unwrap();
    let original = payload.site_secret_emissions[0].clone();
    let mut left = payload.clone();
    let mut right = payload.clone();
    for (branch, value) in [(&mut left, 'a'), (&mut right, 'b')] {
        let mut emission = original.clone();
        emission.id = uuid::Uuid::new_v4().to_string();
        emission.value = SecretValue(value.to_string().repeat(64));
        emission.predecessors = vec![original.id.clone()];
        branch.site_secret_emissions.push(emission);
    }
    let a = crdt::apply_onto(&base, &left).unwrap();
    let b = crdt::apply_onto(&base, &right).unwrap();
    let merged = crdt::merge(&a, &b).unwrap().snapshot().unwrap();
    let mut recovered = crdt::hydrate(&merged).unwrap();
    assert_eq!(recovered.site_secret_emissions.len(), 3);
    for emission in left
        .site_secret_emissions
        .iter()
        .chain(&right.site_secret_emissions)
    {
        assert!(recovered.site_secret_emissions.contains(emission));
    }
    assert_eq!(
        status(&recovered, &site.id),
        SecretStatus::ConcurrentIssuances
    );
    let mut convergence = original.clone();
    convergence.id = uuid::Uuid::new_v4().to_string();
    convergence.value = SecretValue("c".repeat(64));
    convergence.predecessors = recovered
        .site_secret_emissions
        .iter()
        .map(|e| e.id.clone())
        .collect();
    let head = convergence.id.clone();
    recovered.site_secret_emissions.push(convergence);
    assert_eq!(status(&recovered, &site.id), SecretStatus::Ready(head));
    // Absence in a stale payload cannot delete any issued value.
    let retained = crdt::hydrate(&crdt::apply_onto(&merged, &payload).unwrap()).unwrap();
    assert_eq!(retained.site_secret_emissions.len(), 3);
    let mut rewritten = payload.clone();
    rewritten.site_secret_emissions[0].value = SecretValue("d".repeat(64));
    assert!(crdt::apply_onto(&base, &rewritten).is_err());

    for branch in [&mut left, &mut right] {
        branch.site_secret_incidents.push(SecretIncident {
            id: uuid::Uuid::new_v4().to_string(),
            coverage: IncidentCoverage::Site(site.id.clone()),
            kind: IncidentKind::Disclosure,
        });
    }
    let a = crdt::apply_onto(&base, &left).unwrap();
    let b = crdt::apply_onto(&base, &right).unwrap();
    let merged = crdt::merge(&a, &b).unwrap().snapshot().unwrap();
    let retained = crdt::hydrate(&merged).unwrap();
    assert_eq!(retained.site_secret_incidents.len(), 2);
    assert_eq!(status(&retained, &site.id), SecretStatus::RecoveryRequired);
    assert_eq!(
        crdt::hydrate(&crdt::apply_onto(&merged, &payload).unwrap())
            .unwrap()
            .site_secret_incidents
            .len(),
        2
    );
}

#[tokio::test]
async fn incidents_block_the_affected_scope_and_ssh_rotation_never_settles_recovery() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let (first, _) = sites
        .link(&team, &server, shared_tests::request(), "First".into())
        .await
        .unwrap();
    let mut request = shared_tests::request();
    request.id = "second".into();
    request.project_id = "second".into();
    request.domain = "second.example.com".into();
    request.blue_port += 2;
    request.green_port += 2;
    let (second, _) = sites
        .link(&team, &server, request, "Second".into())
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
        secrets
            .publication(&team, &server, &first.id)
            .await
            .unwrap()
            .value
            != secrets
                .publication(&team, &server, &second.id)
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
        secrets
            .publication(&team, &server, &first.id)
            .await
            .is_err()
    );
    assert!(
        secrets
            .publication(&team, &server, &second.id)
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
        secrets
            .publication(&team, &server, &second.id)
            .await
            .is_err()
    );
    assert!(teams.get_team(&team).await.unwrap().rotation_required);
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
    assert!(teams.get_team(&team).await.unwrap().rotation_required);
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
    let (site, _) = sites
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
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
    assert!(secrets.publication(&team, &server, &site.id).await.is_err());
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
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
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
    assert!(secrets.publication(&team, &server, &site.id).await.is_err());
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

#[tokio::test]
async fn provider_credential_incident_covers_every_server_of_its_integration() {
    use crate::domain::{integrations::model::IntegrationType, teams::model::Integration};
    let (db, key, team, first_server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let second_server = uuid::Uuid::new_v4().to_string();
    let custom_server = uuid::Uuid::new_v4().to_string();
    let (second, custom) = (second_server.clone(), custom_server.clone());
    teams
        .mutate_as_admin(&team, move |payload, _| {
            for (id, provider) in [
                ("vps", IntegrationType::Hetzner),
                ("dns", IntegrationType::Bunny),
            ] {
                payload.integrations.push(Integration {
                    id: id.into(),
                    provider,
                    credentials: "{}".into(),
                    created_at: "2026-09-13T00:00:00Z".into(),
                    rotated_generation: 0,
                    rotation: None,
                });
            }
            let template = payload.servers[0].clone();
            payload.servers[0].integration_id = Some("vps".into());
            for (id, integration) in [(second, Some("vps")), (custom, None)] {
                let mut server = template.clone();
                server.id = id;
                server.integration_id = integration.map(Into::into);
                payload.servers.push(server);
            }
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, server) in [&first_server, &second_server, &custom_server]
        .into_iter()
        .enumerate()
    {
        let mut request = shared_tests::request();
        request.id = format!("site-{index}");
        request.project_id = format!("site-{index}");
        request.domain = format!("site-{index}.example.com");
        let (site, _) = sites
            .link(&team, server, request, format!("Site {index}"))
            .await
            .unwrap();
        linked.push((server.clone(), site.id));
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    // A provider credential is declared on the VPS provider integration holding it,
    // never on a single server or on an integration that controls no server.
    for scope in [
        IncidentScope::Server(first_server.clone()),
        IncidentScope::Integration("dns".into()),
        IncidentScope::Integration("unknown".into()),
    ] {
        assert!(
            secrets
                .declare_incident(&team, scope, IncidentKind::ProviderCredential)
                .await
                .is_err()
        );
    }
    secrets
        .declare_incident(
            &team,
            IncidentScope::Integration("vps".into()),
            IncidentKind::ProviderCredential,
        )
        .await
        .unwrap();
    // The provider token controls every server created through it.
    for (server, site) in &linked[..2] {
        assert_eq!(
            secrets.get_status(&team, server, site).await.unwrap(),
            SecretStatus::RecoveryRequired
        );
        assert!(
            secrets
                .generate_app_secret(&team, server, site)
                .await
                .is_err()
        );
    }
    let (server, site) = &linked[2];
    assert_eq!(
        secrets.get_status(&team, server, site).await.unwrap(),
        SecretStatus::Missing
    );
    // Detaching a server leaves it within the provider's reach, and a server linked
    // after the declaration falls under the same credential.
    let (second, custom) = (second_server.clone(), custom_server.clone());
    teams
        .mutate_as_admin(&team, move |payload, _| {
            for server in &mut payload.servers {
                if server.id == second {
                    server.integration_id = None;
                } else if server.id == custom {
                    server.integration_id = Some("vps".into());
                }
            }
            Ok(())
        })
        .await
        .unwrap();
    for (server, site) in &linked[1..] {
        assert_eq!(
            secrets.get_status(&team, server, site).await.unwrap(),
            SecretStatus::RecoveryRequired
        );
    }
}

#[tokio::test]
async fn issuance_stops_where_the_publisher_would_reject_the_predecessors() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    teams
        .mutate_as_admin(&team, |payload, _| {
            let template = payload.site_secret_emissions[0].clone();
            for _ in 1..MAX_EMISSION_PREDECESSORS {
                let mut emission = template.clone();
                emission.id = uuid::Uuid::new_v4().to_string();
                payload.site_secret_emissions.push(emission);
            }
            Ok(())
        })
        .await
        .unwrap();
    // At the limit, the new head's predecessors are still publishable.
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    // One more would persist a head that the publisher rejects forever.
    assert!(
        secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .is_err()
    );
}

#[test]
fn issuance_limit_matches_the_publisher() {
    assert!(include_str!("../secret_publish.py").contains(&format!(
        "\nMAX_PREDECESSORS = {MAX_EMISSION_PREDECESSORS}\n"
    )));
}
