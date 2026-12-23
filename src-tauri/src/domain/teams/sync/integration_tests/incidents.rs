use super::*;
use crate::domain::servers::deployment::secrets::IncidentCoverage;
use crate::domain::servers::deployment::shared::DeploymentEnvironment;

/// Size of every message a plain gossip member of the topic receives, recorded
/// without the Fadogen listener: the sync message as it actually crosses the wire.
type WireSizes = Arc<std::sync::Mutex<Vec<usize>>>;

async fn wire_observer(
    topic: &str,
    devices: &[&SyncState],
    lookups: &[&MemoryLookup],
) -> (Router, WireSizes, tokio::task::JoinHandle<()>) {
    let (router, mut messages) = topic_peer(topic, devices, lookups).await;
    let sizes = WireSizes::default();
    let recorded = sizes.clone();
    let recorder = tokio::spawn(async move {
        while let Some(Ok(event)) = messages.next().await {
            if let iroh_gossip::Event::Received(message) = event {
                recorded.lock().unwrap().push(message.content.len());
            }
        }
    });
    (router, sizes, recorder)
}

/// A security-critical change reaches every device even after ordinary writes grew
/// the team blob past one gossip frame, and every sync message on the topic, measured
/// on the wire, still fits one frame.
#[tokio::test]
async fn an_incident_declared_past_one_gossip_frame_reaches_the_other_device() {
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let b_db = second_device(&a_db, &team).await;
    let emitter = quiet();
    let (a, a_lookup) = replica(emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(emitter.clone(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let a_teams = || TeamService::with_key(a_db.clone(), secret.clone());
    let topic = a_teams().get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    let (observer, sizes, recorder) =
        wire_observer(&topic, &[&a, &b], &[&a_lookup, &b_lookup]).await;

    let servers = ServerService::new(a_teams());
    let mut added = 0;
    loop {
        let (_, (blob, version)) = servers
            .add_custom_server(
                &team,
                AddCustomServerParams {
                    name: format!("Server {added}"),
                    ip: "192.0.2.10".into(),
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
            .unwrap();
        a.broadcast_blob(&team, &blob, version, &secret)
            .await
            .unwrap();
        added += 1;
        if blob.len() > protocol::MAX_SYNC_MESSAGE_BYTES {
            break;
        }
        assert!(added < 100, "the team blob never outgrew one gossip frame");
    }

    let (declared, version) = SiteSecretService::new(a_teams())
        .declare_incident(
            &team,
            IncidentScope::Server(server.clone()),
            IncidentKind::HostCompromise,
        )
        .await
        .unwrap();
    a.broadcast_blob(&team, &declared, version, &secret)
        .await
        .unwrap();

    let source = a_teams();
    let b_teams = TeamService::with_key(b_db, secret);
    expect_incident(
        &source,
        &b_teams,
        &team,
        IncidentCoverage::Host { server },
        IncidentKind::HostCompromise,
        Duration::from_secs(20),
    )
    .await;

    let limit = a.team_sender(&team).await.unwrap().max_content_size();
    let sizes = sizes.lock().unwrap().clone();
    assert!(!sizes.is_empty(), "the observer received no sync message");
    assert!(
        sizes.iter().all(|&size| size <= limit),
        "a sync message outgrew one gossip frame: {sizes:?}"
    );
    recorder.abort();
    observer.shutdown().await.unwrap();
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

/// Two devices of one admin issue site secrets while offline. Each blob fits one
/// gossip frame, but their merged history does not: the listener's merge still
/// converges, and a later incident still reaches the other device.
#[tokio::test]
async fn site_secret_histories_grown_offline_converge_and_carry_a_later_incident() {
    // An emission adds about 650 bytes to the team blob.
    const OFFLINE_ISSUANCES: usize = 45;
    let (a_db, secret, team, server) = shared_tests::setup().await;
    let (site, _) = DeploymentSiteService::new(TeamService::with_key(a_db.clone(), secret.clone()))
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
    let b_db = second_device(&a_db, &team).await;
    let a_secrets = SiteSecretService::new(TeamService::with_key(a_db.clone(), secret.clone()));
    let b_secrets = SiteSecretService::new(TeamService::with_key(b_db.clone(), secret.clone()));
    let mut expected = Vec::with_capacity(2 * OFFLINE_ISSUANCES);
    let mut issue = async |secrets: &SiteSecretService| {
        let (id, update) = secrets
            .generate_app_secret(&team, &server, &site.id)
            .await
            .unwrap();
        expected.push(id);
        update
    };
    let mut a_update = issue(&a_secrets).await;
    let mut b_update = issue(&b_secrets).await;
    for _ in 1..OFFLINE_ISSUANCES {
        a_update = issue(&a_secrets).await;
        b_update = issue(&b_secrets).await;
    }
    expected.sort_unstable();
    let (a_blob, a_version) = a_update;
    let (b_blob, b_version) = b_update;
    for blob in [&a_blob, &b_blob] {
        assert!(
            blob.len() <= protocol::MAX_SYNC_MESSAGE_BYTES,
            "each offline history must fit one gossip frame, got {} bytes",
            blob.len()
        );
    }

    let emitter = quiet();
    let (a, a_lookup) = replica(emitter.clone(), &a_db, &secret).await;
    let (b, b_lookup) = replica(emitter.clone(), &b_db, &secret).await;
    introduce(&team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
    let a_teams = TeamService::with_key(a_db.clone(), secret.clone());
    let b_teams = TeamService::with_key(b_db.clone(), secret.clone());
    let topic = a_teams.get_team(&team).await.unwrap().topic_id.unwrap();
    a.subscribe_team(&emitter, &a_db, &team, &topic, &secret)
        .await
        .unwrap();
    b.subscribe_team(&emitter, &b_db, &team, &topic, &secret)
        .await
        .unwrap();
    a.broadcast_blob(&team, &a_blob, a_version, &secret)
        .await
        .unwrap();
    b.broadcast_blob(&team, &b_blob, b_version, &secret)
        .await
        .unwrap();
    for teams in [&a_teams, &b_teams] {
        eventually(
            Duration::from_secs(30),
            "each device must retain both sets of issuance IDs exactly once",
            async || {
                let mut ids = teams
                    .get_team_payload(&team)
                    .await
                    .unwrap()
                    .payload
                    .site_secret_emissions
                    .into_iter()
                    .map(|emission| emission.id)
                    .collect::<Vec<_>>();
                ids.sort_unstable();
                ids == expected
            },
        )
        .await;
    }
    let merged = TeamRepository::new(a_db.clone())
        .get_blob(&team)
        .await
        .unwrap()
        .unwrap();
    assert!(
        merged.len() > protocol::MAX_SYNC_MESSAGE_BYTES,
        "the merged history must outgrow one gossip frame, got {} bytes",
        merged.len()
    );

    let (blob, version) = b_secrets
        .declare_incident(
            &team,
            IncidentScope::Site(site.id.clone()),
            IncidentKind::Disclosure,
        )
        .await
        .unwrap();
    b.broadcast_blob(&team, &blob, version, &secret)
        .await
        .unwrap();
    expect_incident(
        &b_teams,
        &a_teams,
        &team,
        IncidentCoverage::Site(site.id.clone()),
        IncidentKind::Disclosure,
        Duration::from_secs(30),
    )
    .await;
    assert_eq!(
        a_secrets
            .get_status(&team, &server, &site.id)
            .await
            .unwrap(),
        SecretStatus::RecoveryRequired
    );
    a.stop().await.unwrap();
    b.stop().await.unwrap();
}

async fn expect_incident(
    source: &TeamService,
    receiver: &TeamService,
    team: &str,
    coverage: IncidentCoverage,
    kind: IncidentKind,
    limit: Duration,
) {
    let declared = source
        .get_team_payload(team)
        .await
        .unwrap()
        .payload
        .site_secret_incidents;
    assert_eq!(declared.len(), 1);
    assert_eq!(declared[0].kind, kind);
    assert_eq!(declared[0].coverage, coverage);
    eventually(
        limit,
        "the declared incident must arrive with its identity and coverage intact",
        async || {
            receiver
                .get_team_payload(team)
                .await
                .unwrap()
                .payload
                .site_secret_incidents
                == declared
        },
    )
    .await;
}
