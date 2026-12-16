use super::*;

#[tokio::test]
async fn incident_declaration_waits_for_an_in_flight_publication() {
    let (db, key, team, server) = shared_tests::setup().await;
    let site = link_test_app(&db, &key, &team, &server).await;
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
    wait_for_revocation(&team).await;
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
    use crate::domain::teams::model::TeamRole;
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let site = link_test_app(&db, &key, &team, &server).await;
    let (member_public_key, identity) = new_member();
    teams
        .add_member(
            &team,
            &member_public_key,
            &identity,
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
    wait_for_revocation(&team).await;
    drop(lease);
    removal.await.unwrap().unwrap();
    assert_eq!(
        secrets.get_status(&team, &server, &site.id).await.unwrap(),
        SecretStatus::RecoveryRequired
    );
}

async fn wait_for_revocation(team: &str) {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !lease::exclusive_waiting(team) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the revocation waits for the publication in flight");
}
