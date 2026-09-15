//! Team repository implementation.

use super::crypto::sha256_hex;
use super::error::{Result, TeamError};
use super::model::{TeamRow, TombstoneRow};
use sqlx::SqlitePool;

const TEAM_COLUMNS: &str =
    "id, encrypted_blob, trusted_genesis_hash, created_at, updated_at, evicted_at";

/// SQLite implementation for Team persistence.
pub struct TeamRepository {
    pool: SqlitePool,
}

impl TeamRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    pub fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    /// Gets all team rows.
    pub async fn get_all(&self) -> Result<Vec<TeamRow>> {
        let query = format!("SELECT {} FROM teams ORDER BY created_at", TEAM_COLUMNS);
        let teams = sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(query))
            .fetch_all(&self.pool)
            .await?;
        Ok(teams)
    }

    /// Gets a team row by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<TeamRow> {
        let query = format!("SELECT {} FROM teams WHERE id = ?", TEAM_COLUMNS);
        sqlx::query_as::<_, TeamRow>(sqlx::AssertSqlSafe(query))
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| TeamError::NotFound(id.to_string()))
    }

    /// Checks if a team with this ID already exists.
    pub async fn exists(&self, id: &str) -> Result<bool> {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ?)")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        Ok(exists)
    }

    /// Creates a complete team row with blob and the pinned genesis anchor using the
    /// given transaction. Used when atomicity across multiple tables is required.
    pub async fn create_full_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        now: &str,
        blob_content: &str,
        genesis_hash: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO teams (id, encrypted_blob, blob_hash, trusted_genesis_hash, created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(blob_content)
        .bind(sha256_hex(blob_content.as_bytes()))
        .bind(genesis_hash)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;

        Ok(())
    }

    /// Creates a team with a specific ID, timestamps, optional blob and optional pinned
    /// genesis anchor.
    pub async fn create_with_id(
        &self,
        id: &str,
        created_at: &str,
        updated_at: &str,
        encrypted_blob: Option<&str>,
        trusted_genesis_hash: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO teams (id, encrypted_blob, blob_hash, trusted_genesis_hash, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?)"#,
        )
        .bind(id)
        .bind(encrypted_blob)
        .bind(encrypted_blob.map(|blob| sha256_hex(blob.as_bytes())))
        .bind(trusted_genesis_hash)
        .bind(created_at)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Deletes a team by ID (cascades to `team_peers`).
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM teams WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // =========================================================================
    // SOFT EVICTION (eclipse-forged eviction is recoverable within a grace window)
    // =========================================================================

    /// Marks a team soft-evicted at `now`, WITHOUT clearing its blob or subscription,
    /// so the survivor's branch can still recover it. Idempotent and monotone: an
    /// already-evicted team keeps its ORIGINAL timestamp (the `WHERE evicted_at IS NULL`
    /// guard), so a re-sent forged eviction frame cannot keep pushing the purge deadline
    /// out.
    pub async fn mark_evicted(&self, id: &str, now: &str) -> Result<()> {
        sqlx::query("UPDATE teams SET evicted_at = ? WHERE id = ? AND evicted_at IS NULL")
            .bind(now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Clears the soft-eviction marker — the team is active again (recovered onto an
    /// authenticated branch that lists us). A no-op on a team that was not evicted.
    pub async fn clear_evicted(&self, id: &str) -> Result<()> {
        sqlx::query("UPDATE teams SET evicted_at = NULL WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Whether the team is soft-evicted.
    pub async fn is_evicted(&self, id: &str) -> Result<bool> {
        let evicted: Option<bool> =
            sqlx::query_scalar("SELECT evicted_at IS NOT NULL FROM teams WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(evicted.unwrap_or(false))
    }

    /// The IDs of teams soft-evicted strictly before `cutoff` (RFC3339) — the ones whose
    /// recovery grace window has elapsed and that the caller should hard-purge (delete +
    /// cancel their gossip subscription).
    pub async fn evicted_before(&self, cutoff: &str) -> Result<Vec<String>> {
        let ids: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM teams WHERE evicted_at IS NOT NULL AND evicted_at < ?",
        )
        .bind(cutoff)
        .fetch_all(&self.pool)
        .await?;
        Ok(ids)
    }

    /// Writes the blob of a member removal and the tombstone that tells the removed member in
    /// one transaction, once the tombstones whose retention ended by `now`, an RFC 3339
    /// instant, are forgotten, so that neither is written unless both are.
    pub async fn write_removal(
        &self,
        team_id: &str,
        blob_content: &str,
        tombstone: &TombstoneRow,
        now: &str,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        Self::write_blob_with(&mut *tx, team_id, blob_content).await?;
        sqlx::query("DELETE FROM team_tombstones WHERE expires_at <= ?")
            .bind(now)
            .execute(&mut *tx)
            .await?;
        sqlx::query(
            "INSERT OR REPLACE INTO team_tombstones (blob_hash, team_id, recipient, blob, version, expires_at) VALUES (?, ?, ?, ?, ?, ?)",
        )
        .bind(&tombstone.blob_hash)
        .bind(&tombstone.team_id)
        .bind(&tombstone.recipient)
        .bind(&tombstone.blob)
        .bind(tombstone.version)
        .bind(&tombstone.expires_at)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(())
    }

    /// The removal tombstones whose retention runs past `now`, an RFC 3339 instant, in the
    /// order they were recorded, once those whose retention ended are forgotten.
    pub async fn pending_tombstones(&self, now: &str) -> Result<Vec<TombstoneRow>> {
        self.forget_expired_tombstones(now).await?;
        let tombstones = sqlx::query_as::<_, TombstoneRow>(
            "SELECT blob_hash, team_id, recipient, blob, version, expires_at FROM team_tombstones WHERE expires_at > ? ORDER BY rowid",
        )
        .bind(now)
        .fetch_all(&self.pool)
        .await?;
        Ok(tombstones)
    }

    /// Deletes the team `id` unless one of its removal tombstones runs past `now`, an RFC 3339
    /// instant, in one statement, and returns whether it was deleted.
    pub async fn delete_unless_tombstones_pending(&self, id: &str, now: &str) -> Result<bool> {
        let deleted = sqlx::query(
            "DELETE FROM teams WHERE id = ? AND NOT EXISTS (SELECT 1 FROM team_tombstones WHERE team_id = ? AND expires_at > ?)",
        )
        .bind(id)
        .bind(id)
        .bind(now)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(deleted > 0)
    }

    /// The end of the latest retention among the removal tombstones of `team_id` that run
    /// past `now`, an RFC 3339 instant, or `None` when this device owes none.
    pub async fn tombstones_pending_until(
        &self,
        team_id: &str,
        now: &str,
    ) -> Result<Option<String>> {
        let until = sqlx::query_scalar(
            "SELECT MAX(expires_at) FROM team_tombstones WHERE team_id = ? AND expires_at > ?",
        )
        .bind(team_id)
        .bind(now)
        .fetch_one(&self.pool)
        .await?;
        Ok(until)
    }

    /// Forgets the removal tombstones whose retention ended by `now`, an RFC 3339 instant.
    async fn forget_expired_tombstones(&self, now: &str) -> Result<()> {
        sqlx::query("DELETE FROM team_tombstones WHERE expires_at <= ?")
            .bind(now)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // =========================================================================
    // CURRENT TEAM SELECTION
    // =========================================================================

    /// Reads the persisted current team ID.
    pub async fn get_current_team_id(&self) -> Result<Option<String>> {
        let value: Option<String> =
            sqlx::query_scalar("SELECT current_team_id FROM settings WHERE id = 1")
                .fetch_one(&self.pool)
                .await?;
        Ok(value)
    }

    /// Persists the current team ID selection.
    pub async fn set_current_team_id(&self, team_id: Option<&str>) -> Result<()> {
        sqlx::query("UPDATE settings SET current_team_id = ? WHERE id = 1")
            .bind(team_id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Selects the given team only if no team is currently selected.
    pub async fn select_if_none(&self, team_id: &str) -> Result<()> {
        if self.get_current_team_id().await?.is_none() {
            self.set_current_team_id(Some(team_id)).await?;
        }
        Ok(())
    }

    // =========================================================================
    // SYNC METADATA
    // =========================================================================

    /// Gets the pinned genesis-op hash for a team (control-plane TOFU anchor). It is
    /// set once at create/join and never advanced, so a remote blob whose genesis
    /// differs is a forgery (eclipse-#4 defense).
    pub async fn get_trusted_genesis_hash(&self, team_id: &str) -> Result<Option<String>> {
        let hash: Option<String> =
            sqlx::query_scalar("SELECT trusted_genesis_hash FROM teams WHERE id = ?")
                .bind(team_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(hash)
    }

    // =========================================================================
    // BLOB STORAGE
    // =========================================================================

    /// Persists `blob_content` as the team's encrypted state. The TOFU anchor is the
    /// genesis hash, pinned once at create/join and NEVER advanced here (the eclipse-#4
    /// defense), so a blob write touches only the blob, its digest and the timestamp.
    /// A lone UPDATE is already atomic in SQLite, so no explicit transaction is needed;
    /// this is the single source of truth for the blob write that both the
    /// local-mutation and remote-apply entry points delegate to.
    async fn write_blob(&self, team_id: &str, blob_content: &str) -> Result<()> {
        Self::write_blob_with(&self.pool, team_id, blob_content).await
    }

    /// The blob write of [`Self::write_blob`], through `executor`, which a transaction may
    /// be.
    async fn write_blob_with<'e>(
        executor: impl sqlx::SqliteExecutor<'e>,
        team_id: &str,
        blob_content: &str,
    ) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        let result = sqlx::query(
            "UPDATE teams SET encrypted_blob = ?, blob_hash = ?, updated_at = ? WHERE id = ?",
        )
        .bind(blob_content)
        .bind(sha256_hex(blob_content.as_bytes()))
        .bind(&now)
        .bind(team_id)
        .execute(executor)
        .await?;

        if result.rows_affected() == 0 {
            return Err(TeamError::NotFound(team_id.to_string()));
        }
        Ok(())
    }

    /// Updates the encrypted blob after a local mutation.
    pub async fn update_blob(&self, team_id: &str, blob_content: &str) -> Result<()> {
        self.write_blob(team_id, blob_content).await
    }

    /// Gets the encrypted blob for a team.
    pub async fn get_blob(&self, team_id: &str) -> Result<Option<String>> {
        let blob: Option<String> =
            sqlx::query_scalar("SELECT encrypted_blob FROM teams WHERE id = ?")
                .bind(team_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(blob)
    }

    /// Gets the team whose stored blob has the SHA-256 hex digest `blob_hash`, with that
    /// blob, through the digest index, so that an unknown digest reads no blob.
    pub async fn find_blob_by_hash(&self, blob_hash: &str) -> Result<Option<(String, String)>> {
        let row: Option<(String, Option<String>)> =
            sqlx::query_as("SELECT id, encrypted_blob FROM teams WHERE blob_hash = ? LIMIT 1")
                .bind(blob_hash)
                .fetch_optional(&self.pool)
                .await?;
        Ok(row.and_then(|(team_id, blob)| blob.map(|blob| (team_id, blob))))
    }

    /// Gets the id of the team whose stored blob has the SHA-256 hex digest `blob_hash`, and
    /// the byte length of that blob, through the digest index and without reading the blob,
    /// since SQLite takes the length of a text column from the header of its row.
    pub async fn find_team_by_blob_hash(&self, blob_hash: &str) -> Result<Option<(String, u64)>> {
        let found: Option<(String, u64)> = sqlx::query_as(
            "SELECT id, octet_length(encrypted_blob) FROM teams WHERE blob_hash = ? LIMIT 1",
        )
        .bind(blob_hash)
        .fetch_optional(&self.pool)
        .await?;
        Ok(found)
    }

    /// Gets the SHA-256 hex digest of a team's stored blob.
    pub async fn get_blob_hash(&self, team_id: &str) -> Result<Option<String>> {
        let blob_hash: Option<Option<String>> =
            sqlx::query_scalar("SELECT blob_hash FROM teams WHERE id = ?")
                .bind(team_id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(blob_hash.flatten())
    }

    // =========================================================================
    // REMOTE BLOB APPLICATION
    // =========================================================================

    /// Applies a remote blob: persists it as the new encrypted state. The genesis
    /// anchor is immutable (pinned at join), and servers/integrations live inside the
    /// blob — the single source of truth — so there is no relational mirror to update.
    pub async fn apply_remote_blob(&self, team_id: &str, blob_content: &str) -> Result<()> {
        self.write_blob(team_id, blob_content).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_blob_is_found_by_its_digest_until_it_is_replaced() {
        let repo =
            TeamRepository::new(crate::domain::servers::deployment::shared_tests::pool().await);
        let now = crate::infra::now_rfc3339();
        repo.create_with_id("team", &now, &now, Some("first"), None)
            .await
            .unwrap();
        assert_eq!(
            repo.find_blob_by_hash(&sha256_hex(b"first")).await.unwrap(),
            Some(("team".to_string(), "first".to_string()))
        );
        repo.update_blob("team", "second").await.unwrap();
        assert_eq!(
            repo.find_blob_by_hash(&sha256_hex(b"first")).await.unwrap(),
            None
        );
        assert_eq!(
            repo.find_blob_by_hash(&sha256_hex(b"second"))
                .await
                .unwrap(),
            Some(("team".to_string(), "second".to_string()))
        );
        let mut tx = repo.pool().begin().await.unwrap();
        TeamRepository::create_full_tx(&mut tx, "joined", &now, "third", "genesis")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(
            repo.find_blob_by_hash(&sha256_hex(b"third")).await.unwrap(),
            Some(("joined".to_string(), "third".to_string()))
        );
    }
}
