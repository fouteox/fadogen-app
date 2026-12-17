use super::*;

/// Two devices of one admin subscribed to their team's topic, and a peer of that topic
/// that is no device of the team.
pub(super) struct Devices {
    pub(super) a: SyncState,
    pub(super) a_db: SqlitePool,
    b: SyncState,
    pub(super) b_db: SqlitePool,
    b_lookup: MemoryLookup,
    peer: Router,
    pub(super) sender: GossipSender,
    _drain: tokio::task::JoinHandle<()>,
}

impl Devices {
    /// The first device holds `a_db` and the second a copy of `team` taken from it, both
    /// decrypting with the admin's age key `secret`.
    pub(super) async fn subscribed(a_db: SqlitePool, secret: &str, team: &str) -> Self {
        let b_db = second_device(&a_db, team).await;
        let (a, a_lookup) = replica(quiet(), &a_db, secret).await;
        let (b, b_lookup) = replica(quiet(), &b_db, secret).await;
        introduce(team, [(&a, &a_db, &a_lookup), (&b, &b_db, &b_lookup)]).await;
        let topic = TeamService::with_key(a_db.clone(), secret.to_string())
            .get_team(team)
            .await
            .unwrap()
            .topic_id
            .unwrap();
        let (a_emitter, a_events) = recording();
        let (b_emitter, b_events) = recording();
        a.subscribe_team(&a_emitter, &a_db, team, &topic, secret)
            .await
            .unwrap();
        b.subscribe_team(&b_emitter, &b_db, team, &topic, secret)
            .await
            .unwrap();
        // Before the injector joins, each replica can only see the other one.
        eventually(
            Duration::from_secs(10),
            "both replicas must see each other before traffic is injected",
            async || {
                emitted(&a_events, events::TEAM_PEER_CONNECTED)
                    && emitted(&b_events, events::TEAM_PEER_CONNECTED)
            },
        )
        .await;
        let (peer, sender, _drain) = injector(&topic, &[&a, &b], &[&a_lookup, &b_lookup]).await;
        Self {
            a,
            a_db,
            b,
            b_db,
            b_lookup,
            peer,
            sender,
            _drain,
        }
    }

    /// A provider answering through `handler`, which the second device reaches.
    pub(super) async fn provider(&self, handler: impl ProtocolHandler) -> Router {
        blob_provider(handler, &[&self.b_lookup]).await
    }

    pub(super) async fn stop(self) {
        self.peer.shutdown().await.unwrap();
        self.a.stop().await.unwrap();
        self.b.stop().await.unwrap();
    }
}
