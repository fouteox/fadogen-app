use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn host_compromise_is_declared_on_a_server_whose_record_was_deleted() {
    use crate::domain::servers::service::ServerService;
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let compromised = uuid::Uuid::new_v4().to_string();
    let added = compromised.clone();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let mut record = payload.servers[0].clone();
            record.id = added;
            payload.servers.push(record);
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let remaining = link_app(&sites, &team, &server).await;
    let mut request = shared_tests::request();
    request.id = "compromised".into();
    request.project_id = "compromised".into();
    request.domain = "compromised.example.com".into();
    let (removed, _) = sites
        .link(
            &team,
            &compromised,
            request,
            DeploymentEnvironment::Production,
            "Compromised".into(),
            None,
        )
        .await
        .unwrap();
    // The sites of the compromised machine are removed and its record deleted before its
    // compromise is reported...
    sites
        .request_removal(&team, &compromised, &removed.id)
        .await
        .unwrap();
    sites
        .finish_removal(&team, &compromised, &removed.id)
        .await
        .unwrap();
    ServerService::new(TeamService::with_key(db.clone(), key.clone()))
        .delete_server(&team, &compromised)
        .await
        .unwrap();
    // ...which proves nothing about the machine, so the incident still covers the team.
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    secrets
        .declare_incident(
            &team,
            IncidentScope::Server(compromised),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    assert_eq!(
        secrets
            .get_status(&team, &server, &remaining.id)
            .await
            .unwrap(),
        SecretStatus::RecoveryRequired
    );
}

#[tokio::test]
async fn host_compromise_is_refused_on_a_server_nothing_names() {
    use crate::domain::teams::repository::TeamRepository;
    let (db, key, team, server) = shared_tests::setup().await;
    let site = link_test_app(&db, &key, &team, &server).await;
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let repository = TeamRepository::new(db.clone());
    let before = repository.get_blob(&team).await.unwrap();
    // An incident stays in the team blob forever, so neither a site id, an unknown server nor
    // an oversized string is recorded as a compromised host.
    for named in [
        site.id.clone(),
        uuid::Uuid::new_v4().to_string(),
        "x".repeat(1 << 20),
    ] {
        assert!(
            secrets
                .declare_incident(
                    &team,
                    IncidentScope::Server(named),
                    IncidentKind::HostCompromise
                )
                .await
                .is_err()
        );
    }
    assert_eq!(repository.get_blob(&team).await.unwrap(), before);
    assert_eq!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::Missing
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
            .link(
                &team,
                &server,
                request,
                DeploymentEnvironment::Production,
                format!("Channel {index}"),
                None,
            )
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
async fn host_compromise_blocks_every_site_of_the_team() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let other = "other-server".to_string();
    let added = other.clone();
    teams
        .mutate_as_admin(&team, move |payload, _| {
            let mut record = payload.servers[0].clone();
            record.id = added;
            record.ip = "198.51.100.7".into();
            payload.servers.push(record);
            Ok(())
        })
        .await
        .unwrap();
    let sites = DeploymentSiteService::new(TeamService::with_key(db.clone(), key.clone()));
    let mut linked = Vec::new();
    for (index, record) in [&server, &other].into_iter().enumerate() {
        let mut request = shared_tests::request();
        request.id = format!("site-{index}");
        request.project_id = format!("site-{index}");
        request.domain = format!("site-{index}.example.com");
        let (site, _) = sites
            .link(
                &team,
                record,
                request,
                DeploymentEnvironment::Production,
                format!("Site {index}"),
                None,
            )
            .await
            .unwrap();
        linked.push((record.clone(), site.id));
    }
    let secrets = SiteSecretService::new(TeamService::with_key(db.clone(), key.clone()));
    let (other_record, other_site) = &linked[1];
    secrets
        .generate_app_secret(&team, other_record, other_site)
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
    // Nothing the compromised machine cannot replace tells its records apart, so every
    // site of the team waits for recovery.
    assert_eq!(
        secrets
            .get_status(&team, other_record, other_site)
            .await
            .unwrap(),
        SecretStatus::RecoveryRequired
    );
    assert!(
        published(&secrets, &team, other_record, other_site)
            .await
            .is_err()
    );
    assert!(
        secrets
            .generate_app_secret(&team, other_record, other_site)
            .await
            .is_err()
    );
}
