//! Peer persistence for P2P sync bootstrap.

use chrono::Utc;
use sqlx::SqlitePool;

use crate::error::Result;

/// Peer node info for P2P bootstrap.
#[derive(sqlx::FromRow)]
pub struct PeerInfo {
    pub node_id: String,
    pub relay_url: Option<String>,
}

/// Repository for team peer node addresses.
pub struct PeerRepository {
    pool: SqlitePool,
}

impl PeerRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all known peers for a team.
    pub async fn get_peers(&self, team_id: &str) -> Result<Vec<PeerInfo>> {
        let rows = sqlx::query_as::<_, PeerInfo>(
            "SELECT node_id, relay_url FROM team_peers WHERE team_id = ?",
        )
        .bind(team_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(rows)
    }

    /// Inserts or updates a peer for a team.
    /// Uses COALESCE to preserve an existing relay_url when the new value is NULL.
    pub async fn upsert_peer(
        &self,
        team_id: &str,
        node_id: &str,
        relay_url: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO team_peers (team_id, node_id, relay_url, updated_at)
               VALUES (?, ?, ?, ?)
               ON CONFLICT (team_id, node_id) DO UPDATE SET
                   relay_url = COALESCE(excluded.relay_url, team_peers.relay_url),
                   updated_at = excluded.updated_at"#,
        )
        .bind(team_id)
        .bind(node_id)
        .bind(relay_url)
        .bind(Utc::now().to_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Removes peers not seen for `max_age_days` days.
    pub async fn prune_stale_peers(&self, max_age_days: i64) -> Result<u64> {
        let cutoff = (Utc::now() - chrono::Duration::days(max_age_days)).to_rfc3339();
        let result = sqlx::query("DELETE FROM team_peers WHERE updated_at < ?")
            .bind(&cutoff)
            .execute(&self.pool)
            .await?;
        Ok(result.rows_affected())
    }
}
