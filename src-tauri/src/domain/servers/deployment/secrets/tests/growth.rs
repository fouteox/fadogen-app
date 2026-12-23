use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn growth_writes_stop_at_the_budget_while_removals_and_incidents_persist() {
    use crate::domain::servers::model::{AddCustomServerParams, AddProviderServerParams};
    use crate::domain::servers::service::ServerService;
    use crate::domain::teams::model::TeamRole;
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let site = link_test_app(&db, &key, &team, &server).await;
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
    let past_budget = || teams().with_growth_budget_bytes(1);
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
            .link(
                &team,
                &server,
                other_site,
                DeploymentEnvironment::Production,
                "Other".into(),
                None,
            )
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
                22,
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
