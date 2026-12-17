use super::*;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

#[tokio::test]
async fn shared_site_creation_and_removal_converge_over_real_gossip() {
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let (a_emitter, a_events) = recording();
    let (b_emitter, b_events) = recording();
    let (a, a_lookup) = replica(a_emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    let b_teams = TeamService::with_key(b_db.clone(), secret.clone());
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&a_emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    let a_sites = DeploymentSiteService::new(TeamService::with_key(a_db, secret.clone()));
    let (site, linked) = a_sites
        .link(
            &team,
            &server,
            shared_tests::request(),
            DeploymentEnvironment::Production,
            "App".into(),
            None,
        )
        .await
        .unwrap();
    a.broadcast_blob(&team, &linked.0, linked.1, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "shared site must arrive over QUIC",
        async || {
            emitted(&b_events, events::TEAM_BLOB_UPDATED)
                && b_teams
                    .get_team(&team)
                    .await
                    .unwrap()
                    .deployment_sites
                    .iter()
                    .any(|s| s == &site)
        },
    )
    .await;
    let b_sites = DeploymentSiteService::new(TeamService::with_key(b_db, secret.clone()));
    b_sites
        .request_removal(&team, &server, &site.id)
        .await
        .unwrap();
    let removed = b_sites
        .finish_removal(&team, &server, &site.id)
        .await
        .unwrap();
    b.broadcast_blob(&team, &removed.0, removed.1, &secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(15),
        "removal must converge back to the first device",
        async || {
            emitted(&a_events, events::TEAM_BLOB_UPDATED)
                && a_teams
                    .get_team(&team)
                    .await
                    .unwrap()
                    .deployment_sites
                    .iter()
                    .any(|s| s.id == site.id && s.removed)
        },
    )
    .await;
    assert!(matches!(
        a_sites.get_active(&team, &server, &site.id).await,
        Err(crate::domain::teams::error::TeamError::InvalidInput(reason)) if reason.contains("Site removal")
    ));
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// A member removed while its device is offline learns of the removal once it comes
/// back: the removing device keeps the tombstone past later changes and announces it
/// again when the member reconnects.
#[tokio::test]
async fn a_member_removed_while_offline_authenticates_its_eviction_on_reconnect() {
    let (a_db, admin_secret, team, _) = shared_tests::setup().await;
    let a_teams = || TeamService::with_key(a_db.clone(), admin_secret.clone());
    let member_secret = crypto::test_helpers::generate_secret_key();
    let member_public_key =
        crate::domain::identity::service::derive_public_key(&member_secret).unwrap();
    let member_identity = crypto::verifying_key_to_base64(
        &TeamService::signing_keypair_from_secret(&member_secret)
            .unwrap()
            .verifying_key(),
    );
    a_teams()
        .add_member(
            &team,
            &member_public_key,
            &member_identity,
            "Member",
            TeamRole::Member,
        )
        .await
        .unwrap();
    let b_db = second_device(&a_db, &team).await;

    let (b_emitter, b_events) = recording();
    let a_emitter = quiet();
    let (a, a_lookup) = replica(a_emitter.clone(), &a_db, &admin_secret).await;
    let (b, b_lookup) = replica(b_emitter.clone(), &b_db, &member_secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let topic = a_teams().get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&a_emitter, &a_db, &team, &topic, &admin_secret)
        .await
        .unwrap();

    // The member's device is offline while the admin removes it.
    let removal = a_teams()
        .remove_member(&team, &member_public_key)
        .await
        .unwrap();
    a.broadcast_blob(&team, &removal.blob.0, removal.blob.1, &admin_secret)
        .await
        .unwrap();
    let (tombstone, version) = removal.tombstone.unwrap();
    a.publish_tombstone(
        &team,
        &tombstone,
        version,
        &removal.removed_signing_identity,
        &admin_secret,
    )
    .await
    .unwrap();
    // More changes than the recent-blob cache holds come before it is back.
    for change in 0..blob_transfer::PUBLISHED_CAPACITY {
        let ((), (blob, version)) = a_teams()
            .mutate_as_admin(&team, move |payload, _| {
                payload.description = Some(format!("Change {change}"));
                Ok(())
            })
            .await
            .unwrap();
        a.broadcast_blob(&team, &blob, version, &admin_secret)
            .await
            .unwrap();
    }

    b.subscribe_team(&b_emitter, &b_db, &team, &topic, &member_secret)
        .await
        .unwrap();
    eventually(
        Duration::from_secs(20),
        "the removed member must authenticate its eviction once back online",
        async || emitted(&b_events, events::TEAM_EVICTED),
    )
    .await;
    assert!(
        TeamRepository::new(b_db.clone())
            .get_by_id(&team)
            .await
            .unwrap()
            .evicted_at
            .is_some()
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}
