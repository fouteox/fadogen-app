use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_an_admin_gets_a_server_to_act_on_its_host() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    team.mutate_as_admin(&team_id, |p, _| {
        p.servers.push(tunneled_server("srv-1", true, 0, false));
        Ok(())
    })
    .await
    .expect("inject server");
    let member = add_member(&team, &team_id).await;

    let admin = ServerService::new(TeamService::with_key(pool.clone(), secret));
    let server = admin
        .get_server_for_admin(&team_id, "srv-1", "Re-provision a server")
        .await
        .expect("an admin gets the server");
    assert!(server.admin_private_key.is_some());

    let member = ServerService::new(TeamService::with_key(pool, member));
    let refused = member
        .get_server_for_admin(&team_id, "srv-1", "Re-provision a server")
        .await;
    assert!(
        matches!(
            refused,
            Err(ServerError::Team(
                crate::domain::teams::error::TeamError::NotAdmin(_)
            ))
        ),
        "a member is refused before any host action: {refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_dns01_zone_joins_the_server_once_and_the_gesture_replays() {
    use crate::domain::dns01::provider::{Dns01Credential, Dns01Provider};
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret.clone());
    let service = ServerService::new(TeamService::with_key(pool.clone(), secret.clone()));
    team.mutate_as_admin(&team_id, |p, _| {
        let mut server = tunneled_server("srv-1", true, 0, false);
        server.tunnel = None;
        p.servers.push(server);
        Ok(())
    })
    .await
    .expect("inject server");
    let zone = |zone: &str| Dns01Credential {
        provider: Dns01Provider::Cloudflare,
        zone: zone.into(),
    };

    for credential in [
        zone("example.com"),
        zone("example.com"),
        zone("example.org"),
    ] {
        service
            .register_dns01_credential(&team_id, "srv-1", credential)
            .await
            .expect("register the credential");
    }
    let server = service.get_server(&team_id, "srv-1").await.unwrap();
    assert_eq!(
        server.dns_providers,
        vec![zone("example.com"), zone("example.org")]
    );

    let missing = service
        .register_dns01_credential(&team_id, "srv-2", zone("example.com"))
        .await;
    assert!(
        matches!(missing, Err(ServerError::Team(crate::domain::teams::error::TeamError::InvalidInput(message))) if message == "Server srv-2 not found")
    );
}

/// The provider creates a billed server before the blob write that would
/// refuse a member, so the refusal comes first. The integration is unknown,
/// which keeps the test off the network whatever the order.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_member_is_refused_before_the_provider_creates_a_server() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool.clone(), secret);
    let member = add_member(&team, &team_id).await;

    let refused = ServerService::new(TeamService::with_key(pool, member))
        .add_provider_server(
            &team_id,
            AddProviderServerParams {
                name: "web".to_string(),
                integration_id: "int-missing".to_string(),
                region_slug: "fra1".to_string(),
                size_slug: "s-1vcpu-1gb".to_string(),
                tunnel: None,
            },
        )
        .await;
    assert!(
        matches!(
            refused,
            Err(ServerError::Team(
                crate::domain::teams::error::TeamError::NotAdmin(_)
            ))
        ),
        "a member is refused before any provider call: {refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_a_server_only_changes_its_trimmed_name() {
    let (_dir, pool, team_id, secret) = setup().await;
    let team = TeamService::with_key(pool, secret);
    team.mutate_as_admin(&team_id, |payload, _| {
        payload
            .servers
            .push(tunneled_server("first", true, 0, true));
        payload
            .servers
            .push(tunneled_server("second", true, 0, false));
        Ok(())
    })
    .await
    .unwrap();
    let service = ServerService::new(team);
    let first = service.get_server(&team_id, "first").await.unwrap();
    let mut second = service.get_server(&team_id, "second").await.unwrap();
    service
        .rename_server(&team_id, "second", "  staging  ".into())
        .await
        .unwrap();
    second.name = "staging".into();
    assert_eq!(service.get_server(&team_id, "first").await.unwrap(), first);
    assert_eq!(
        service.get_server(&team_id, "second").await.unwrap(),
        second
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn custom_creation_separates_the_admin_record_from_the_returned_view() {
    let (_dir, pool, team_id, secret) = setup().await;
    let service = ServerService::new(TeamService::with_key(pool, secret));
    let (view, _) = service
        .add_custom_server(
            &team_id,
            AddCustomServerParams {
                name: "web".into(),
                ip: "203.0.113.1".into(),
                username: None,
                port: Some(2222),
                password: Some("initial".into()),
                sudo_password: Some("become".into()),
                agent_public_key: None,
                tunnel: Some(crate::domain::servers::model::TunnelConfigParams {
                    integration_id: "cf".into(),
                    zone_id: "zone".into(),
                    zone_name: "example.com".into(),
                    ssh_subdomain: "login".into(),
                }),
            },
            22,
        )
        .await
        .unwrap();
    assert_eq!(view.port, Some(2222));
    assert_eq!(view.username.as_deref(), Some("root"));
    assert!(view.password.is_none() && view.sudo_password.is_none());
    assert!(view.admin_private_key.is_none() && view.managed_private_key.is_none());
    let saved = service
        .get_server_for_admin(&team_id, &view.id, "Inspect server")
        .await
        .unwrap();
    assert_eq!(saved.sshd_port, 22, "a router forwards 2222 to it");
    assert_eq!(saved.password.as_deref(), Some("initial"));
    assert_eq!(saved.sudo_password.as_deref(), Some("become"));
    assert!(saved.admin_private_key.is_some() && saved.managed_private_key.is_some());
    assert_ne!(
        saved.admin_public_key.unwrap(),
        saved.managed_public_key.unwrap()
    );
    let tunnel = saved.tunnel.unwrap();
    assert_eq!(tunnel.ssh_hostname(), "login.example.com");
    assert!(tunnel.tunnel_token.is_none() && tunnel.tunnel_id.is_none());
}
