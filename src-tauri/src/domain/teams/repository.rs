//! Team repository implementation.

use super::model::{IntegrationRow, ServerRow, TeamRow};
use crate::error::{AppError, Result};
use crate::shared::constants;
use chrono::Utc;
use sqlx::SqlitePool;

const TEAM_COLUMNS: &str = "id, encrypted_blob, trusted_verifying_key, created_at, updated_at";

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
        let teams = sqlx::query_as::<_, TeamRow>(&query)
            .fetch_all(&self.pool)
            .await?;
        Ok(teams)
    }

    /// Gets a team row by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<TeamRow> {
        let query = format!("SELECT {} FROM teams WHERE id = ?", TEAM_COLUMNS);
        sqlx::query_as::<_, TeamRow>(&query)
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| AppError::TeamNotFound(id.to_string()))
    }

    /// Checks if a team with this ID already exists.
    pub async fn exists(&self, id: &str) -> Result<bool> {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ?)")
            .bind(id)
            .fetch_one(&self.pool)
            .await?;
        Ok(exists)
    }

    /// Creates a complete team row with blob and verifying key using the given transaction.
    /// Used when atomicity across multiple tables is required.
    pub async fn create_full_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        id: &str,
        now: &str,
        blob_content: &str,
        verifying_key: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO teams (id, encrypted_blob, trusted_verifying_key, created_at, updated_at) VALUES (?, ?, ?, ?, ?)",
        )
        .bind(id)
        .bind(blob_content)
        .bind(verifying_key)
        .bind(now)
        .bind(now)
        .execute(&mut **tx)
        .await?;

        Ok(())
    }

    /// Creates a team with a specific ID, timestamps, optional blob and optional verifying key.
    pub async fn create_with_id(
        &self,
        id: &str,
        created_at: &str,
        updated_at: &str,
        encrypted_blob: Option<&str>,
        trusted_verifying_key: Option<&str>,
    ) -> Result<()> {
        sqlx::query(
            r#"INSERT INTO teams (id, encrypted_blob, trusted_verifying_key, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?)"#,
        )
        .bind(id)
        .bind(encrypted_blob)
        .bind(trusted_verifying_key)
        .bind(created_at)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;

        Ok(())
    }

    /// Deletes a team by ID (cascades to integrations, servers, and peers).
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM teams WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // =========================================================================
    // CURRENT TEAM SELECTION
    // =========================================================================

    /// Reads the persisted current team ID.
    pub async fn get_current_team_id(&self) -> Result<Option<String>> {
        let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
            .bind(constants::settings::CURRENT_TEAM_ID)
            .fetch_optional(&self.pool)
            .await?;
        Ok(value.filter(|v| !v.is_empty()))
    }

    /// Persists the current team ID selection.
    pub async fn set_current_team_id(&self, team_id: Option<&str>) -> Result<()> {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
            .bind(constants::settings::CURRENT_TEAM_ID)
            .bind(team_id.unwrap_or(""))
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

    /// Gets the trusted verifying key for a team (TOFU anchor).
    pub async fn get_trusted_verifying_key(&self, team_id: &str) -> Result<Option<String>> {
        let key: Option<String> =
            sqlx::query_scalar("SELECT trusted_verifying_key FROM teams WHERE id = ?")
                .bind(team_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(key)
    }

    // =========================================================================
    // BLOB STORAGE
    // =========================================================================

    /// Updates the encrypted blob and trusted verifying key atomically in a transaction.
    pub async fn update_blob_with_verifying_key(
        &self,
        team_id: &str,
        blob_content: &str,
        verifying_key: &str,
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;

        let result = sqlx::query(
            "UPDATE teams SET previous_encrypted_blob = encrypted_blob, encrypted_blob = ?, trusted_verifying_key = ?, updated_at = ? WHERE id = ?",
        )
        .bind(blob_content)
        .bind(verifying_key)
        .bind(&now)
        .bind(team_id)
        .execute(&mut *tx)
        .await?;

        if result.rows_affected() == 0 {
            return Err(AppError::TeamNotFound(team_id.to_string()));
        }

        tx.commit().await?;
        Ok(())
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

    /// Gets the previous encrypted blob for three-way merge.
    pub async fn get_previous_blob(&self, team_id: &str) -> Result<Option<String>> {
        let blob: Option<String> =
            sqlx::query_scalar("SELECT previous_encrypted_blob FROM teams WHERE id = ?")
                .bind(team_id)
                .fetch_one(&self.pool)
                .await?;
        Ok(blob)
    }

    // =========================================================================
    // RELATIONAL TABLE HELPERS (used by apply_remote_blob and blob import)
    // =========================================================================

    /// Replaces all integrations for a team within an existing transaction.
    pub(crate) async fn replace_integrations_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        team_id: &str,
        integrations: &[IntegrationRow],
    ) -> Result<()> {
        sqlx::query("DELETE FROM integrations WHERE team_id = ?")
            .bind(team_id)
            .execute(&mut **tx)
            .await?;
        for row in integrations {
            sqlx::query(
                r#"INSERT INTO integrations (id, team_id, provider, created_at)
                   VALUES (?, ?, ?, ?)"#,
            )
            .bind(&row.id)
            .bind(team_id)
            .bind(&row.provider)
            .bind(&row.created_at)
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }

    /// Replaces all servers for a team within an existing transaction.
    pub(crate) async fn replace_servers_tx(
        tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
        team_id: &str,
        servers: &[ServerRow],
    ) -> Result<()> {
        sqlx::query("DELETE FROM servers WHERE team_id = ?")
            .bind(team_id)
            .execute(&mut **tx)
            .await?;
        for row in servers {
            sqlx::query(
                r#"INSERT INTO servers (id, team_id, name, provider, ip, status, provider_server_id, integration_id, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&row.id)
            .bind(team_id)
            .bind(&row.name)
            .bind(&row.provider)
            .bind(&row.ip)
            .bind(&row.status)
            .bind(&row.provider_server_id)
            .bind(&row.integration_id)
            .bind(&row.created_at)
            .execute(&mut **tx)
            .await?;
        }
        Ok(())
    }

    // =========================================================================
    // ATOMIC REMOTE BLOB APPLICATION
    // =========================================================================

    /// Applies a remote blob atomically: saves the blob, updates the verifying key,
    /// and replaces integrations and servers in a single transaction.
    pub async fn apply_remote_blob(
        &self,
        team_id: &str,
        blob_content: &str,
        verifying_key: &str,
        integrations: &[IntegrationRow],
        servers: &[ServerRow],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let mut tx = self.pool.begin().await?;

        // 1. Update blob (save current as previous)
        let result = sqlx::query("UPDATE teams SET previous_encrypted_blob = encrypted_blob, encrypted_blob = ?, updated_at = ? WHERE id = ?")
            .bind(blob_content)
            .bind(&now)
            .bind(team_id)
            .execute(&mut *tx)
            .await?;
        if result.rows_affected() == 0 {
            return Err(AppError::TeamNotFound(team_id.to_string()));
        }

        // 2. Update trusted verifying key
        sqlx::query("UPDATE teams SET trusted_verifying_key = ? WHERE id = ?")
            .bind(verifying_key)
            .bind(team_id)
            .execute(&mut *tx)
            .await?;

        // 3. Replace integrations
        Self::replace_integrations_tx(&mut tx, team_id, integrations).await?;

        // 4. Replace servers
        Self::replace_servers_tx(&mut tx, team_id, servers).await?;

        tx.commit().await?;
        Ok(())
    }
}
