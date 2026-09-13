use super::*;
use crate::domain::servers::deployment::{shared::DeploymentSiteService, shared_tests};

async fn published(
    secrets: &SiteSecretService,
    team: &str,
    server: &str,
    site: &str,
) -> Result<SecretPublication> {
    secrets
        .publication(team, server, site)
        .await
        .map(|(publication, _)| publication)
}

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
    let publication = published(&secrets, &team, &server, &site.id).await.unwrap();
    assert_eq!(publication.id, id);
    assert_eq!(publication.value.0.len(), 64);
    assert!(!blob.contains(&publication.value.0));
    assert!(!format!("{publication:?}").contains(&publication.value.0));
    assert_eq!(
        publication,
        published(&secrets, &team, &server, &site.id).await.unwrap()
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
        emission.parents = vec![original.id.clone()];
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
    convergence.parents = recovered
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
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    // The sync frame refuses issuance long before this limit, so the publisher
    // contract is checked on the payload itself.
    let mut payload = TeamService::with_key(db.clone(), key.clone())
        .get_team_payload(&team)
        .await
        .unwrap()
        .payload;
    let template = payload.site_secret_emissions[0].clone();
    let add_emission = |payload: &mut TeamPayload| {
        let mut emission = template.clone();
        emission.id = uuid::Uuid::new_v4().to_string();
        payload.site_secret_emissions.push(emission);
    };
    for _ in 1..MAX_EMISSION_PREDECESSORS {
        add_emission(&mut payload);
    }
    // At the limit, the new head's ancestry is still publishable.
    assert_eq!(
        issuance_parents(&payload, &site.id).unwrap().len(),
        MAX_EMISSION_PREDECESSORS
    );
    // One more would persist a head that the publisher rejects forever.
    add_emission(&mut payload);
    assert!(issuance_parents(&payload, &site.id).is_err());
}

#[test]
fn issuance_limit_matches_the_publisher() {
    assert!(include_str!("../secret_publish.py").contains(&format!(
        "\nMAX_PREDECESSORS = {MAX_EMISSION_PREDECESSORS}\n"
    )));
}

/// A member's age public key and signing identity, as an invitation pins them.
fn new_member() -> (String, String) {
    let secret = crate::domain::teams::crypto::test_helpers::generate_secret_key();
    let identity = crate::domain::teams::crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&secret)
            .unwrap()
            .verifying_key(),
    );
    (
        crate::domain::identity::service::derive_public_key(&secret).unwrap(),
        identity,
    )
}

#[tokio::test]
async fn growth_writes_stop_at_the_budget_while_removals_and_incidents_persist() {
    use crate::domain::servers::model::{AddCustomServerParams, AddProviderServerParams};
    use crate::domain::servers::service::ServerService;
    use crate::domain::teams::model::TeamRole;
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(teams())
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let (leaving, leaving_identity) = new_member();
    teams()
        .add_member(
            &team,
            &leaving,
            &leaving_identity,
            "Leaving",
            TeamRole::Member,
        )
        .await
        .unwrap();
    // Any team blob stands past a two-byte limit and its one-byte growth budget.
    let past_budget = || teams().with_max_team_blob_bytes(2);
    let version = teams().get_team_payload(&team).await.unwrap().version;
    let refused = |error: String| assert!(error.contains("too large to synchronize"), "{error}");

    refused(
        SiteSecretService::new(past_budget())
            .generate_app_secret(&team, &server, &site.id)
            .await
            .unwrap_err()
            .to_string(),
    );
    let mut other_site = shared_tests::request();
    other_site.id = "other-app".into();
    other_site.domain = "other.example.com".into();
    other_site.blue_port = 18090;
    other_site.green_port = 18091;
    refused(
        DeploymentSiteService::new(past_budget())
            .link(&team, &server, other_site, "Other".into())
            .await
            .unwrap_err()
            .to_string(),
    );
    refused(
        ServerService::new(past_budget())
            .add_custom_server(
                &team,
                AddCustomServerParams {
                    name: "Refused".into(),
                    ip: "192.0.2.2".into(),
                    username: None,
                    port: None,
                    password: None,
                    sudo_password: None,
                    agent_public_key: None,
                    tunnel: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
    );
    // Refused before the provider is even resolved, so no cloud server is ever created.
    refused(
        ServerService::new(past_budget())
            .add_provider_server(
                &team,
                AddProviderServerParams {
                    name: "Refused".into(),
                    integration_id: "no-such-integration".into(),
                    region_slug: "fra1".into(),
                    size_slug: "s-1vcpu-1gb".into(),
                    tunnel: None,
                },
            )
            .await
            .unwrap_err()
            .to_string(),
    );
    let (newcomer, newcomer_identity) = new_member();
    refused(
        past_budget()
            .add_member(
                &team,
                &newcomer,
                &newcomer_identity,
                "Newcomer",
                TeamRole::Member,
            )
            .await
            .unwrap_err()
            .to_string(),
    );
    assert_eq!(
        teams().get_team_payload(&team).await.unwrap().version,
        version
    );

    // Revoking a member and declaring an incident are never refused.
    past_budget().remove_member(&team, &leaving).await.unwrap();
    SiteSecretService::new(past_budget())
        .declare_incident(
            &team,
            IncidentScope::Site(site.id.clone()),
            IncidentKind::Disclosure,
        )
        .await
        .unwrap();
    let payload = teams().get_team_payload(&team).await.unwrap().payload;
    assert!(payload.members.iter().all(|m| m.public_key != leaving));
    assert_eq!(payload.site_secret_incidents.len(), 1);
}

#[tokio::test]
async fn emissions_record_direct_parents_and_publication_derives_the_ancestry() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut ids = Vec::new();
    for _ in 0..3 {
        let (id, _) = secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .unwrap();
        ids.push(id);
    }
    let payload = teams.get_team_payload(&team).await.unwrap().payload;
    let head = payload
        .site_secret_emissions
        .iter()
        .find(|emission| emission.id == ids[2])
        .unwrap();
    assert_eq!(head.parents, vec![ids[1].clone()]);
    let publication = published(&secrets, &team, &server, &site.id).await.unwrap();
    assert_eq!(publication.id, ids[2]);
    let mut ancestry = vec![ids[0].clone(), ids[1].clone()];
    ancestry.sort();
    assert_eq!(publication.predecessors, ancestry);
}

#[tokio::test]
async fn incident_declaration_waits_for_an_in_flight_publication() {
    let (db, key, team, server) = shared_tests::setup().await;
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()))
        .link(&team, &server, shared_tests::request(), "App".into())
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    // A publication holds its lease until the remote call ends.
    let (_, lease) = secrets.publication(&team, &server, &site.id).await.unwrap();
    let declaring = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let (declared_team, declared_site) = (team.clone(), site.id.clone());
    let declaration = tokio::spawn(async move {
        declaring
            .declare_incident(
                &declared_team,
                IncidentScope::Site(declared_site),
                IncidentKind::Disclosure,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !lease::exclusive_waiting(&team) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the declaration waits for the publication in flight");
    assert!(matches!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::Ready(_)
    ));
    drop(lease);
    declaration.await.unwrap().unwrap();
    assert_eq!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::RecoveryRequired
    );
    assert!(published(&secrets, &team, &server, &site.id).await.is_err());
}

#[tokio::test]
async fn member_removal_waits_for_an_in_flight_publication() {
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
    let member = crypto::test_helpers::generate_secret_key();
    let member_public_key = derive_public_key(&member).unwrap();
    let signing = TeamService::signing_keypair_from_secret(&member).unwrap();
    teams
        .add_member(
            &team,
            &member_public_key,
            &crypto::verifying_key_to_base64(&signing.verifying_key()),
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let (_, lease) = secrets.publication(&team, &server, &site.id).await.unwrap();
    let removing = TeamService::with_key(db.clone(), key.clone());
    let removed_team = team.clone();
    let removal = tokio::spawn(async move {
        removing
            .remove_member(&removed_team, &member_public_key)
            .await
            .map(|_| ())
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !lease::exclusive_waiting(&team) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the member removal waits for the publication in flight");
    drop(lease);
    removal.await.unwrap().unwrap();
    assert_eq!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::RecoveryRequired
    );
}

#[tokio::test]
async fn deployment_channel_incident_covers_every_site_of_the_repository() {
    let (db, key, team, server) = shared_tests::setup().await;
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, repository) in [
        "ghcr.io/qualification/app",
        "ghcr.io/qualification/app",
        "ghcr.io/qualification/other",
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = shared_tests::request();
        request.id = format!("channel-{index}");
        request.project_id = format!("channel-{index}");
        request.domain = format!("channel-{index}.example.com");
        request.repository = repository.into();
        request.blue_port += 2 * index as u16;
        request.green_port += 2 * index as u16;
        let (site, _) = sites
            .link(&team, &server, request, format!("Channel {index}"))
            .await
            .unwrap();
        linked.push(site.id);
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .declare_incident(
            &team,
            IncidentScope::Site(linked[0].clone()),
            IncidentKind::DeploymentChannel,
        )
        .await
        .unwrap();
    // Every site deploying from the compromised repository shares its channel.
    for site in &linked[..2] {
        assert_eq!(
            secrets.get_status(&team, &server, site).await.unwrap(),
            SecretStatus::RecoveryRequired
        );
    }
    assert_eq!(
        secrets
            .get_status(&team, &server, &linked[2])
            .await
            .unwrap(),
        SecretStatus::Missing
    );
}

#[tokio::test]
async fn provider_credential_incident_survives_the_deletion_of_its_integration() {
    use crate::domain::{integrations::model::IntegrationType, teams::model::Integration};
    let (db, key, team, first_server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let second_server = uuid::Uuid::new_v4().to_string();
    let second = second_server.clone();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            payload.integrations.push(Integration {
                id: "vps".into(),
                provider: IntegrationType::Hetzner,
                credentials: "{}".into(),
                created_at: "2026-09-13T00:00:00Z".into(),
                rotated_generation: 0,
                rotation: None,
            });
            payload.servers[0].provider = Some(IntegrationType::Hetzner);
            payload.servers[0].integration_id = Some("vps".into());
            // Provider server creation records the integration that created it.
            payload.servers[0].provisioning_integration_id = Some("vps".into());
            let mut server = payload.servers[0].clone();
            server.id = second;
            payload.servers.push(server);
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, server) in [&first_server, &second_server].into_iter().enumerate() {
        let mut request = shared_tests::request();
        request.id = format!("provider-{index}");
        request.project_id = format!("provider-{index}");
        request.domain = format!("provider-{index}.example.com");
        let (site, _) = sites
            .link(&team, server, request, format!("Provider {index}"))
            .await
            .unwrap();
        linked.push((server.clone(), site.id));
    }
    // The integration is deleted and its servers detached, as ServerStrategy::Detach does.
    teams
        .mutate_as_admin(&team, |payload, _| {
            payload
                .integrations
                .retain(|integration| integration.id != "vps");
            for server in &mut payload.servers {
                server.integration_id = None;
            }
            Ok(())
        })
        .await
        .unwrap();
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    // The leaked token still controls both machines.
    secrets
        .declare_incident(
            &team,
            IncidentScope::Integration("vps".into()),
            IncidentKind::ProviderCredential,
        )
        .await
        .unwrap();
    for (server, site) in &linked {
        assert_eq!(
            secrets.get_status(&team, server, site).await.unwrap(),
            SecretStatus::RecoveryRequired
        );
    }
}

#[tokio::test]
async fn host_compromise_covers_every_record_of_the_same_machine() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    // The qualification machine registered a second time, and another machine.
    let (duplicate, elsewhere) = (
        "duplicate-server".to_string(),
        "elsewhere-server".to_string(),
    );
    let (added_duplicate, added_elsewhere) = (duplicate.clone(), elsewhere.clone());
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let template = payload.servers[0].clone();
            for (id, ip) in [
                (added_duplicate, "192.0.2.1"),
                (added_elsewhere, "192.0.2.2"),
            ] {
                let mut record = template.clone();
                record.id = id;
                record.ip = ip.into();
                payload.servers.push(record);
            }
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, record) in [&server, &duplicate, &elsewhere].into_iter().enumerate() {
        let mut request = shared_tests::request();
        request.id = format!("site-{index}");
        request.project_id = format!("site-{index}");
        request.domain = format!("site-{index}.example.com");
        let (site, _) = sites
            .link(&team, record, request, format!("Site {index}"))
            .await
            .unwrap();
        linked.push((record.clone(), site.id));
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .declare_incident(
            &team,
            IncidentScope::Server(server.clone()),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    for (record, site) in &linked[..2] {
        assert_eq!(
            secrets.get_status(&team, record, site).await.unwrap(),
            SecretStatus::RecoveryRequired,
            "every record of the compromised machine is covered"
        );
    }
    let (record, site) = &linked[2];
    assert_eq!(
        secrets.get_status(&team, record, site).await.unwrap(),
        SecretStatus::Missing,
        "another machine is not"
    );
}

#[tokio::test]
async fn host_compromise_follows_the_pinned_host_key_to_every_alias() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    // The qualification machine registered again under a host name, and another machine.
    let (alias, elsewhere) = ("alias-server".to_string(), "elsewhere-server".to_string());
    let (added_alias, added_elsewhere) = (alias.clone(), elsewhere.clone());
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let template = payload.servers[0].clone();
            for (id, ip) in [
                (added_alias, "prod.example.com"),
                (added_elsewhere, "198.51.100.7"),
            ] {
                let mut record = template.clone();
                record.id = id;
                record.ip = ip.into();
                payload.servers.push(record);
            }
            Ok(())
        })
        .await
        .unwrap();
    for (record, fingerprint) in [
        (&server, "SHA256:compromised"),
        (&alias, "SHA256:compromised"),
        (&elsewhere, "SHA256:other"),
    ] {
        sqlx::query(
            "INSERT INTO ssh_known_hosts (server_id, fingerprint, captured_at) VALUES (?, ?, ?)",
        )
        .bind(record.as_str())
        .bind(fingerprint)
        .bind("2026-09-13T00:00:00Z")
        .execute(&db)
        .await
        .unwrap();
    }
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, record) in [&server, &alias, &elsewhere].into_iter().enumerate() {
        let mut request = shared_tests::request();
        request.id = format!("site-{index}");
        request.project_id = format!("site-{index}");
        request.domain = format!("site-{index}.example.com");
        let (site, _) = sites
            .link(&team, record, request, format!("Site {index}"))
            .await
            .unwrap();
        linked.push((record.clone(), site.id));
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let (alias_record, alias_site) = &linked[1];
    secrets
        .generate_app_secret(&team, alias_record, alias_site)
        .await
        .unwrap();
    secrets
        .declare_incident(
            &team,
            IncidentScope::Server(server.clone()),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    assert_eq!(
        secrets
            .get_status(&team, alias_record, alias_site)
            .await
            .unwrap(),
        SecretStatus::RecoveryRequired,
        "the alias presents the compromised host key"
    );
    assert!(
        published(&secrets, &team, alias_record, alias_site)
            .await
            .is_err(),
        "no secret is published to the compromised machine"
    );
    let (record, site) = &linked[2];
    assert_eq!(
        secrets.get_status(&team, record, site).await.unwrap(),
        SecretStatus::Missing,
        "another machine is not"
    );
}
