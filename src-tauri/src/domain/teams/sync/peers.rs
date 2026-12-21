//! Peer persistence for P2P sync bootstrap.
//!
//! Only stores NodeIds, relay URLs are resolved at runtime via DNS discovery
//! (Pkarr/iroh-dns). See `address_lookup::DnsAddressLookup` in iroh.

use sqlx::SqlitePool;

use crate::domain::teams::error::Result;

/// Peer node info for P2P bootstrap.
#[derive(sqlx::FromRow)]
pub struct PeerInfo {
    pub node_id: String,
}

/// Repository for team peer node addresses.
pub struct PeerRepository {
    pool: SqlitePool,
}

impl PeerRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all known peer NodeIds for a team.
    pub async fn get_peers(&self, team_id: &str) -> Result<Vec<PeerInfo>> {
        let rows =
            sqlx::query_as::<_, PeerInfo>("SELECT node_id FROM team_peers WHERE team_id = ?")
                .bind(team_id)
                .fetch_all(&self.pool)
                .await?;
        Ok(rows)
    }

    /// Inserts or updates a peer for a team.
    pub async fn upsert_peer(&self, team_id: &str, node_id: &str) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO team_peers (team_id, node_id, updated_at)
               VALUES (?, ?, ?)
               ON CONFLICT (team_id, node_id) DO UPDATE SET
                   updated_at = excluded.updated_at"#,
        )
        .bind(team_id)
        .bind(node_id)
        .bind(crate::infra::now_rfc3339())
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Repository for personal peer node addresses (cross-device discovery).
pub struct PersonalPeerRepository {
    pool: SqlitePool,
}

impl PersonalPeerRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all known personal peer NodeIds.
    pub async fn node_ids(&self) -> Result<Vec<String>> {
        let rows = sqlx::query_scalar("SELECT node_id FROM personal_peers ORDER BY node_id")
            .fetch_all(&self.pool)
            .await?;
        Ok(rows)
    }

    /// Inserts or updates a personal peer.
    pub async fn upsert(&self, node_id: &str) -> Result<()> {
        Self::upsert_on(&self.pool, node_id).await
    }

    /// A snapshot from another device can omit this node. Restore its address
    /// for the next export without touching discoveries made during publication.
    pub(super) async fn record_publication(&self, own_node_id: &str, version: u64) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::upsert_on(&mut *tx, own_node_id).await?;
        crate::domain::settings::repository::set_personal_blob_version(&mut *tx, version).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn upsert_on<'e>(executor: impl sqlx::SqliteExecutor<'e>, node_id: &str) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO personal_peers (node_id, updated_at)
               VALUES (?, ?)
               ON CONFLICT (node_id) DO UPDATE SET
                   updated_at = excluded.updated_at"#,
        )
        .bind(node_id)
        .bind(crate::infra::now_rfc3339())
        .execute(executor)
        .await?;
        Ok(())
    }

    /// Same-version snapshots contribute addresses without removing other discoveries.
    pub(super) async fn merge(&self, node_ids: &[String]) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let added = Self::insert_missing(&mut tx, node_ids).await?;
        tx.commit().await?;
        Ok(added)
    }

    /// The new addresses and their version must become visible together.
    pub(crate) async fn replace_snapshot(&self, node_ids: &[String], version: u64) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::replace_snapshot_on(&mut tx, node_ids, version).await?;
        tx.commit().await?;
        Ok(())
    }

    pub(crate) async fn replace_snapshot_on(
        tx: &mut sqlx::SqliteConnection,
        node_ids: &[String],
        version: u64,
    ) -> Result<()> {
        sqlx::query("DELETE FROM personal_peers")
            .execute(&mut *tx)
            .await?;
        Self::insert_missing(tx, node_ids).await?;
        crate::domain::settings::repository::set_personal_blob_version(tx, version).await?;
        Ok(())
    }

    async fn insert_missing(tx: &mut sqlx::SqliteConnection, node_ids: &[String]) -> Result<u64> {
        let now = crate::infra::now_rfc3339();
        let mut added = 0;
        for node_id in node_ids {
            added += sqlx::query(
                "INSERT INTO personal_peers (node_id, updated_at) VALUES (?, ?)
                 ON CONFLICT (node_id) DO NOTHING",
            )
            .bind(node_id)
            .bind(&now)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        }
        Ok(added)
    }
}

/// Only remote, parseable addresses can bootstrap a gossip subscription.
pub(super) fn bootstrap<'a>(
    ids: impl Iterator<Item = &'a str>,
    own: &str,
) -> Vec<iroh::EndpointId> {
    ids.filter(|id| *id != own)
        .filter_map(|id| id.parse().ok())
        .collect()
}
