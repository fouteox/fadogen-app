use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn issuance_is_persisted_encrypted_before_publication_and_replays_the_same_value() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let site = link_test_app(&db, &key, &team, &server).await;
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
    let site = link_test_app(&db, &key, &team, &server).await;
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
async fn issuance_stops_where_the_publisher_would_reject_the_predecessors() {
    let (db, key, team, server) = shared_tests::setup().await;
    let site = link_test_app(&db, &key, &team, &server).await;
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
    // Same wire boundary as test_secret_publish.py, independent of both implementations.
    for _ in 1..4096 {
        add_emission(&mut payload);
    }
    // At the limit, the new head's ancestry is still publishable.
    assert_eq!(issuance_parents(&payload, &site.id).unwrap().len(), 4096);
    // One more would persist a head that the publisher rejects forever.
    add_emission(&mut payload);
    assert!(issuance_parents(&payload, &site.id).is_err());
}

#[tokio::test]
async fn a_publication_names_its_site_by_the_uuid_the_publisher_accepts() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = || TeamService::with_key(db.clone(), key.clone());
    let request = shared_tests::request();
    let label = request.id.clone();
    let (site, _) = DeploymentSiteService::new(teams())
        .link(
            &team,
            &server,
            request,
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    let secrets = SiteSecretService::new(teams());
    assert!(
        secrets
            .generate_app_secret(&team, &server, &label)
            .await
            .is_err()
    );
    secrets
        .generate_app_secret(&team, &server, &site.id)
        .await
        .unwrap();
    let publication = published(&secrets, &team, &server, &site.id).await.unwrap();
    // The publisher accepts only a lowercase, hyphenated RFC 4122 UUID v4 as site id.
    let site_id = uuid::Uuid::parse_str(&publication.site_id).unwrap();
    assert_eq!(site_id.get_version_num(), 4);
    assert_eq!(site_id.get_variant(), uuid::Variant::RFC4122);
    assert_eq!(publication.site_id, site_id.hyphenated().to_string());
}

#[tokio::test]
async fn emissions_record_direct_parents_and_publication_derives_the_ancestry() {
    let (db, key, team, server) = shared_tests::setup().await;
    let teams = TeamService::with_key(db.clone(), key.clone());
    let site = link_test_app(&db, &key, &team, &server).await;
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
