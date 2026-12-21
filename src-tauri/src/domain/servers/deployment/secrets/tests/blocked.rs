use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn blocked_site_secrets_list_active_sites_holding_an_emission_and_why() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for index in 0..3 {
        let mut request = shared_tests::request();
        request.id = format!("case-{index}");
        request.project_id = format!("case-{index}");
        request.domain = format!("case-{index}.example.com");
        request.blue_port += 2 * index as u16;
        request.green_port += 2 * index as u16;
        let (site, _) = sites
            .link(
                &team,
                &server,
                request,
                DeploymentEnvironment::Production,
                format!("Case {index}"),
                None,
            )
            .await
            .unwrap();
        linked.push(site.id);
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    // Site 0 gets concurrent issuances, site 1 no emission, site 2 an emission and a removal.
    let (first, _) = secrets
        .generate_app_secret(&team, &server, &linked[0])
        .await
        .unwrap();
    secrets
        .generate_app_secret(&team, &server, &linked[2])
        .await
        .unwrap();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let original = payload
                .site_secret_emissions
                .iter()
                .find(|emission| emission.id == first)
                .unwrap()
                .clone();
            for value in ['a', 'b'] {
                let mut emission = original.clone();
                emission.id = uuid::Uuid::new_v4().to_string();
                emission.value = SecretValue(value.to_string().repeat(64));
                emission.parents = vec![original.id.clone()];
                payload.site_secret_emissions.push(emission);
            }
            Ok(())
        })
        .await
        .unwrap();
    let concurrent = linked[0].clone();
    assert_eq!(
        teams.get_team(&team).await.unwrap().blocked_site_secrets,
        vec![BlockedSiteSecret {
            site_id: concurrent.clone(),
            reason: SecretBlock::ConcurrentIssuances,
        }]
    );
    // A new secret settles concurrent issuances and becomes publishable.
    secrets
        .generate_app_secret(&team, &server, &concurrent)
        .await
        .unwrap();
    assert!(
        published(&secrets, &team, &server, &concurrent)
            .await
            .is_ok()
    );
    assert!(
        teams
            .get_team(&team)
            .await
            .unwrap()
            .blocked_site_secrets
            .is_empty()
    );
    // A removed site holding an emission and a site without emission are never listed, even
    // once an incident covers the whole team.
    let removed = linked[2].clone();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            for site in &mut payload.deployment_sites {
                if site.id == removed {
                    site.removal_requested = true;
                    site.removed = true;
                }
            }
            Ok(())
        })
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
        teams.get_team(&team).await.unwrap().blocked_site_secrets,
        vec![BlockedSiteSecret {
            site_id: concurrent,
            reason: SecretBlock::RecoveryRequired,
        }]
    );
}

#[tokio::test]
async fn a_site_whose_removal_was_requested_is_not_listed_as_blocked() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let site = link_app(&sites, &team, &server).await;
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let (first, _) = secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let original = payload
                .site_secret_emissions
                .iter()
                .find(|emission| emission.id == first)
                .unwrap()
                .clone();
            for value in ['a', 'b'] {
                let mut emission = original.clone();
                emission.id = uuid::Uuid::new_v4().to_string();
                emission.value = SecretValue(value.to_string().repeat(64));
                emission.parents = vec![original.id.clone()];
                payload.site_secret_emissions.push(emission);
            }
            Ok(())
        })
        .await
        .unwrap();
    // The administrator starts removing the site, whose remote cleanup has not finished, so
    // no new secret can be issued for it any more...
    sites
        .request_removal(&team, &server, &site.id)
        .await
        .unwrap();
    assert!(
        secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .is_err()
    );
    // ...and no notice suggests one.
    assert!(
        teams
            .get_team(&team)
            .await
            .unwrap()
            .blocked_site_secrets
            .is_empty()
    );
}
