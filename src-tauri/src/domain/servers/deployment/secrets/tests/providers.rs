use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn provider_credential_incident_covers_every_site_of_the_team() {
    use crate::domain::{
        integrations::model::IntegrationType,
        teams::model::{Integration, Server},
    };
    let (db, key, team, first_server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let [sibling_server, other_server, custom_server] =
        [(); 3].map(|()| uuid::Uuid::new_v4().to_string());
    let (sibling, other, custom) = (
        sibling_server.clone(),
        other_server.clone(),
        custom_server.clone(),
    );
    teams
        .mutate_as_admin(&team, move |payload, _| {
            // Two Hetzner records, which may hold tokens of the same project, a record of
            // another provider and a DNS record.
            for (id, provider) in [
                ("vps", IntegrationType::Hetzner),
                ("sibling", IntegrationType::Hetzner),
                ("other", IntegrationType::DigitalOcean),
                ("dns", IntegrationType::Bunny),
            ] {
                payload.integrations.push(Integration {
                    id: id.into(),
                    provider,
                    credentials: "{}".into(),
                    created_at: "2026-09-14T00:00:00Z".into(),
                    rotated_generation: 0,
                    rotation: None,
                });
            }
            let created = |server: &mut Server, integration: &str, provider| {
                server.provider = Some(provider);
                server.integration_id = Some(integration.into());
                server.provisioning_integration_id = Some(integration.into());
            };
            let template = payload.servers[0].clone();
            created(&mut payload.servers[0], "vps", IntegrationType::Hetzner);
            for (id, integration, provider) in [
                (sibling, "sibling", IntegrationType::Hetzner),
                (other, "other", IntegrationType::DigitalOcean),
            ] {
                let mut server = template.clone();
                server.id = id;
                created(&mut server, integration, provider);
                payload.servers.push(server);
            }
            // A server added by hand, which may run in the same project too.
            let mut server = template;
            server.id = custom;
            payload.servers.push(server);
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, server) in [
        &first_server,
        &sibling_server,
        &other_server,
        &custom_server,
    ]
    .into_iter()
    .enumerate()
    {
        let mut request = shared_tests::request();
        request.id = format!("site-{index}");
        request.project_id = format!("site-{index}");
        request.domain = format!("site-{index}.example.com");
        let (site, _) = sites
            .link(
                &team,
                server,
                request,
                DeploymentEnvironment::Production,
                format!("Site {index}"),
                None,
            )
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
    // The theft amounts to a host compromise, which reaches every site, whether a sibling
    // record, another provider or a server added by hand runs it.
    for (server, site) in &linked {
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
            .link(
                &team,
                server,
                request,
                DeploymentEnvironment::Production,
                format!("Provider {index}"),
                None,
            )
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
async fn provider_credential_incident_names_an_integration_deleted_with_its_servers() {
    use crate::domain::{
        integrations::{
            model::{IntegrationType, ServerStrategy},
            service::IntegrationService,
        },
        teams::model::Integration,
    };
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    teams
        .mutate_as_admin(&team, |payload, _| {
            payload.integrations.push(Integration {
                id: "vps".into(),
                provider: IntegrationType::Hetzner,
                credentials: "{}".into(),
                created_at: "2026-09-14T00:00:00Z".into(),
                rotated_generation: 0,
                rotation: None,
            });
            let mut created = payload.servers[0].clone();
            created.id = uuid::Uuid::new_v4().to_string();
            created.provider = Some(IntegrationType::Hetzner);
            created.integration_id = Some("vps".into());
            created.provisioning_integration_id = Some("vps".into());
            payload.servers.push(created);
            Ok(())
        })
        .await
        .unwrap();
    let site = link_test_app(&db, &key, &team, &server).await;
    // The administrator deletes the stolen integration with the servers it created before
    // declaring the theft, so no server carries its provenance anymore...
    IntegrationService::new(TeamService::with_key(db.clone(), key.clone()))
        .delete_integration(&team, "vps", ServerStrategy::Delete)
        .await
        .unwrap();
    let payload = teams.get_team_payload(&team).await.unwrap().payload;
    assert!(
        payload
            .servers
            .iter()
            .all(|server| server.provisioning_integration_id.is_none())
    );
    // ...yet the credential may still control machines, so the theft can be declared and
    // reaches the sites left on other servers.
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .declare_incident(
            &team,
            IncidentScope::Integration("vps".into()),
            IncidentKind::ProviderCredential,
        )
        .await
        .unwrap();
    assert_eq!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::RecoveryRequired
    );
}

#[tokio::test]
async fn a_divergence_carries_the_integrations_a_branch_retired() {
    use crate::domain::{integrations::model::IntegrationType, teams::model::RetiredIntegration};
    let (db, key, team, _) = shared_tests::setup().await;
    let payload = TeamService::with_key(db, key)
        .get_team_payload(&team)
        .await
        .unwrap()
        .payload;
    let mut winner = payload.clone();
    let mut loser = payload;
    loser.retired_integrations.push(RetiredIntegration {
        id: "vps".into(),
        provider: IntegrationType::Hetzner,
    });
    // The branch losing the divergence retired an integration the winner never knew...
    assert!(carry_immutable_records(&mut winner, &loser));
    // ...and the winner keeps it, so the theft of its credential can still be declared.
    assert_eq!(winner.retired_integrations, loser.retired_integrations);
    assert!(!carry_immutable_records(&mut winner, &loser));
}
