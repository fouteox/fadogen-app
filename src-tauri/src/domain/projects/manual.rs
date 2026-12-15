use super::{
    error::{ProjectError, Result},
    repository::SqliteProjectRepository,
};
use sqlx::{Sqlite, Transaction};

#[derive(
    Debug, PartialEq, Eq, serde::Deserialize, serde::Serialize, specta::Type, sqlx::FromRow,
)]
pub struct ManualProcess {
    pub name: String,
    pub command: String,
    pub port: Option<u16>,
    pub serves_domain: bool,
}

impl ManualProcess {
    fn validate(&self) -> Result<()> {
        if self.name.trim().is_empty()
            || self.name.trim() != self.name
            || self.name.starts_with("dev:")
            || self.name.contains(char::is_control)
        {
            return Err(ProjectError::InvalidInput(
                "Choose a process name outside dev:*".into(),
            ));
        }
        if self.command.trim().is_empty() || self.command.contains('\0') {
            return Err(ProjectError::InvalidInput("A command is required".into()));
        }
        if self.port == Some(0) || (self.serves_domain && self.port.is_none()) {
            return Err(ProjectError::InvalidInput(
                "A domain server needs a valid port".into(),
            ));
        }
        Ok(())
    }
}

async fn delete(tx: &mut Transaction<'_, Sqlite>, id: &str, name: &str) -> Result<()> {
    let result = sqlx::query("DELETE FROM project_processes WHERE project_id = ? AND name = ?")
        .bind(id)
        .bind(name)
        .execute(&mut **tx)
        .await?;
    if result.rows_affected() == 0 {
        return Err(ProjectError::InvalidInput("Unknown project process".into()));
    }
    Ok(())
}

impl SqliteProjectRepository {
    pub async fn manual_processes(&self, id: &str) -> Result<Vec<ManualProcess>> {
        Ok(sqlx::query_as(
            "SELECT p.name, p.command, p.port,
            coalesce(p.port = projects.manual_port, 0) AS serves_domain
            FROM project_processes p JOIN projects ON projects.id = p.project_id
            WHERE project_id = ? ORDER BY p.name",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?)
    }

    pub async fn save_process(
        &self,
        id: &str,
        previous: Option<&str>,
        process: &ManualProcess,
    ) -> Result<()> {
        process.validate()?;
        let mut tx = self.pool.begin().await?;
        if let Some(name) = previous {
            delete(&mut tx, id, name).await?;
        }
        let inserted = sqlx::query(
            "INSERT INTO project_processes (project_id, name, command, port)
            SELECT ?, ?, ?, ? WHERE NOT EXISTS (SELECT 1 FROM reserved_project_ports WHERE port = ?)
            ON CONFLICT(project_id, name) DO NOTHING",
        )
        .bind(id)
        .bind(&process.name)
        .bind(&process.command)
        .bind(process.port)
        .bind(process.port)
        .execute(&mut *tx)
        .await?;
        if inserted.rows_affected() == 0 {
            return Err(ProjectError::InvalidInput(
                "Process name or port already in use".into(),
            ));
        }
        if process.serves_domain {
            sqlx::query("UPDATE projects SET manual_port = ? WHERE id = ?")
                .bind(process.port)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        Ok(())
    }

    pub async fn remove_process(&self, id: &str, name: &str) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        delete(&mut tx, id, name).await?;
        tx.commit().await?;
        Ok(())
    }
}
