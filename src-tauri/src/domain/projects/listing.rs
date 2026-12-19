//! Visibility belongs to the project list. Discovery keeps every registered
//! row, its hostname and its settings, even when its files disappear.
use super::{
    error::Result,
    model::{DevMode, Project, VERSION_DEFAULT},
    recognition::has_project_files,
    repository::SqliteProjectRepository,
    server::ProjectServer,
};

#[derive(serde::Serialize, specta::Type)]
pub struct ProjectListEntry {
    #[serde(flatten)]
    pub project: Project,
    /// True only for a watched folder without project files or explicit configuration.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unrecognized: bool,
}

#[derive(sqlx::FromRow)]
struct Candidate {
    #[sqlx(flatten)]
    project: Project,
    has_process: bool,
}

impl Candidate {
    fn classify(self) -> ProjectListEntry {
        let project = self.project;
        // PHP was also the original database default for plain directories.
        // A custom server can be a PHP site with a root index or a JS app.
        let unrecognized = project.watched_directory_id.is_some()
            && matches!(project.server, ProjectServer::Php | ProjectServer::Custom)
            && !self.has_process
            && project.mode == DevMode::Native
            && project.container_port.is_none()
            && !project.octane
            && project.sharing_password.is_none()
            && project.php_version == VERSION_DEFAULT
            && !has_project_files(project.path.as_ref());
        ProjectListEntry {
            project,
            unrecognized,
        }
    }
}

impl SqliteProjectRepository {
    pub async fn list_entries(&self) -> Result<Vec<ProjectListEntry>> {
        // Commands without a port also count. Read them in the same snapshot.
        let candidates = sqlx::query_as::<_, Candidate>(
            "SELECT p.*, EXISTS (SELECT 1 FROM project_processes WHERE project_id = p.id) AS has_process
             FROM projects p ORDER BY p.name",
        )
        .fetch_all(&self.pool)
        .await?;
        // A single blocking task per list read keeps filesystem calls off
        // the async runtime without starting a task for every marker.
        Ok(tokio::task::spawn_blocking(move || {
            candidates.into_iter().map(Candidate::classify).collect()
        })
        .await
        .map_err(std::io::Error::other)?)
    }
}
