//! Team repository implementation.

use super::model::{IntegrationRow, ServerRow, TeamRow};
use crate::error::{AppError, Result};
use chrono::Utc;
use sqlx::SqlitePool;
use uuid::Uuid;

/// SQLite implementation for Team persistence.
pub struct TeamRepository {
    pool: SqlitePool,
}

impl TeamRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all team rows.
    pub async fn get_all(&self) -> Result<Vec<TeamRow>> {
        let teams = sqlx::query_as::<_, TeamRow>(
            "SELECT id, name, description, sync_url, sync_status, last_sync_at, created_at, updated_at FROM teams ORDER BY name",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(teams)
    }

    /// Gets a team row by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<TeamRow> {
        sqlx::query_as::<_, TeamRow>(
            "SELECT id, name, description, sync_url, sync_status, last_sync_at, created_at, updated_at FROM teams WHERE id = ?",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        .ok_or_else(|| AppError::TeamNotFound(id.to_string()))
    }

    /// Checks if a team with this sync URL already exists.
    pub async fn exists_by_sync_url(&self, sync_url: &str) -> Result<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE sync_url = ?)")
                .bind(sync_url)
                .fetch_one(&self.pool)
                .await?;
        Ok(exists)
    }

    /// Checks if a team with this ID already exists.
    pub async fn exists(&self, id: &str) -> Result<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM teams WHERE id = ?)")
                .bind(id)
                .fetch_one(&self.pool)
                .await?;
        Ok(exists)
    }

    /// Creates a new local team (no sync_url).
    pub async fn create(&self, name: &str, description: Option<&str>) -> Result<TeamRow> {
        let id = Uuid::new_v4().to_string();
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"INSERT INTO teams (id, name, description, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?)"#,
        )
        .bind(&id)
        .bind(name)
        .bind(description)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        self.get_by_id(&id).await
    }

    /// Creates a local team with a specific ID and timestamps (for restore from backup).
    pub async fn create_with_id(
        &self,
        id: &str,
        name: &str,
        description: Option<&str>,
        created_at: &str,
        updated_at: &str,
    ) -> Result<TeamRow> {
        sqlx::query(
            r#"INSERT INTO teams (id, name, description, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?)"#,
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .bind(created_at)
        .bind(updated_at)
        .execute(&self.pool)
        .await?;

        self.get_by_id(id).await
    }

    /// Creates a new synced team (with sync_url).
    pub async fn create_synced(
        &self,
        id: &str,
        name: &str,
        description: Option<&str>,
        sync_url: &str,
    ) -> Result<TeamRow> {
        let now = Utc::now().to_rfc3339();

        sqlx::query(
            r#"INSERT INTO teams (id, name, description, sync_url, sync_status, created_at, updated_at)
               VALUES (?, ?, ?, ?, 'pending', ?, ?)"#,
        )
        .bind(id)
        .bind(name)
        .bind(description)
        .bind(sync_url)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        self.get_by_id(id).await
    }

    /// Updates a team's name and description.
    pub async fn update(&self, id: &str, name: &str, description: Option<&str>) -> Result<TeamRow> {
        let now = Utc::now().to_rfc3339();

        sqlx::query("UPDATE teams SET name = ?, description = ?, updated_at = ? WHERE id = ?")
            .bind(name)
            .bind(description)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        self.get_by_id(id).await
    }

    /// Updates sync status after a successful sync.
    pub async fn update_sync_success(&self, id: &str, etag: Option<&str>) -> Result<()> {
        let now = Utc::now();
        let timestamp = now.timestamp();
        let updated_at = now.to_rfc3339();

        sqlx::query(
            r#"UPDATE teams
               SET last_sync_at = ?, etag = ?, sync_status = 'synced', updated_at = ?
               WHERE id = ?"#,
        )
        .bind(timestamp)
        .bind(etag)
        .bind(&updated_at)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Marks a team as having a sync error.
    pub async fn update_sync_error(&self, id: &str) -> Result<()> {
        let now = Utc::now().to_rfc3339();

        sqlx::query("UPDATE teams SET sync_status = 'error', updated_at = ? WHERE id = ?")
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Deletes a team by ID (cascades to integrations and servers).
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM teams WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    // =========================================================================
    // INTEGRATIONS
    // =========================================================================

    /// Gets all integrations for a team.
    pub async fn get_integrations(&self, team_id: &str) -> Result<Vec<IntegrationRow>> {
        let integrations = sqlx::query_as::<_, IntegrationRow>(
            "SELECT id, provider, name, token, created_at FROM integrations WHERE team_id = ? ORDER BY name",
        )
        .bind(team_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(integrations)
    }

    /// Replaces all integrations for a team (used during sync).
    pub async fn replace_integrations(
        &self,
        team_id: &str,
        integrations: &[IntegrationRow],
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM integrations WHERE team_id = ?")
            .bind(team_id)
            .execute(&mut *tx)
            .await?;

        for integration in integrations {
            sqlx::query(
                r#"INSERT INTO integrations (id, team_id, provider, name, token, created_at)
                   VALUES (?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&integration.id)
            .bind(team_id)
            .bind(&integration.provider)
            .bind(&integration.name)
            .bind(&integration.token)
            .bind(&integration.created_at)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }

    // =========================================================================
    // SERVERS
    // =========================================================================

    /// Gets all servers for a team.
    pub async fn get_servers(&self, team_id: &str) -> Result<Vec<ServerRow>> {
        let servers = sqlx::query_as::<_, ServerRow>(
            "SELECT id, name, provider, ip, integration_id, created_at FROM servers WHERE team_id = ? ORDER BY name",
        )
        .bind(team_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(servers)
    }

    /// Replaces all servers for a team (used during sync).
    pub async fn replace_servers(&self, team_id: &str, servers: &[ServerRow]) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        sqlx::query("DELETE FROM servers WHERE team_id = ?")
            .bind(team_id)
            .execute(&mut *tx)
            .await?;

        for server in servers {
            sqlx::query(
                r#"INSERT INTO servers (id, team_id, name, provider, ip, integration_id, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?)"#,
            )
            .bind(&server.id)
            .bind(team_id)
            .bind(&server.name)
            .bind(&server.provider)
            .bind(&server.ip)
            .bind(&server.integration_id)
            .bind(&server.created_at)
            .execute(&mut *tx)
            .await?;
        }

        tx.commit().await?;
        Ok(())
    }
}
