//! Project and WatchedDirectory repository implementations.

use super::error::ProjectError;
use super::model::VERSION_DEFAULT;
use super::model::{CreateProjectRequest, DevMode, Project, WatchedDirectory};
use super::server::{ProjectServer, detect};

type Result<T> = super::error::Result<T>;
use sqlx::SqlitePool;
use uuid::Uuid;

// ============================================================================
// PROJECT REPOSITORY
// ============================================================================

/// SQLite-backed persistence for [`Project`].
#[derive(Clone)]
pub struct SqliteProjectRepository {
    pub(super) pool: SqlitePool,
}

impl SqliteProjectRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all projects.
    pub async fn get_all(&self) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>("SELECT * FROM projects ORDER BY name")
            .fetch_all(&self.pool)
            .await?;
        Ok(projects)
    }

    /// Gets a project by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<Project> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE id = ?")
            .bind(id)
            .fetch_optional(&self.pool)
            .await?
            .ok_or_else(|| ProjectError::NotFound(id.to_string()))?;
        Ok(project)
    }

    /// Gets a project by path.
    pub async fn get_by_path(&self, path: &str) -> Result<Option<Project>> {
        let project = sqlx::query_as::<_, Project>("SELECT * FROM projects WHERE path = ?")
            .bind(path)
            .fetch_optional(&self.pool)
            .await?;
        Ok(project)
    }

    /// Gets projects by watched directory ID.
    pub async fn get_by_watched_directory(&self, watched_dir_id: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE watched_directory_id = ? ORDER BY name",
        )
        .bind(watched_dir_id)
        .fetch_all(&self.pool)
        .await?;
        Ok(projects)
    }

    /// Checks if a local URL is already used.
    pub async fn local_url_exists(&self, local_url: &str) -> Result<bool> {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE local_url = ?)")
                .bind(local_url)
                .fetch_one(&self.pool)
                .await?;
        Ok(exists)
    }

    pub async fn detect_server(&self, id: &str) -> Result<Project> {
        let project = self.get_by_id(id).await?;
        let server = detect(project.path.as_ref()).await?;
        Ok(sqlx::query_as(
            "UPDATE projects SET server = ?, updated_at = ? WHERE id = ? RETURNING *",
        )
        .bind(server)
        .bind(crate::infra::now_rfc3339())
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Records the server the files of a native project name now, and returns
    /// the project when that changes it. Processes set by hand keep theirs.
    pub async fn identify_server(
        &self,
        id: &str,
        server: ProjectServer,
    ) -> Result<Option<Project>> {
        Ok(sqlx::query_as(
            "UPDATE projects SET server = ?1, updated_at = ?2 \
             WHERE id = ?3 AND server <> ?1 AND mode = ?4 \
             AND NOT EXISTS (SELECT 1 FROM project_processes WHERE project_id = ?3) \
             RETURNING *",
        )
        .bind(server)
        .bind(crate::infra::now_rfc3339())
        .bind(id)
        .bind(DevMode::Native)
        .fetch_optional(&self.pool)
        .await?)
    }

    /// Creates a new project.
    pub async fn create(
        &self,
        request: CreateProjectRequest,
        local_url: &str,
        php_version: &str,
    ) -> Result<Project> {
        let server = match request.mode {
            DevMode::Native => detect(request.path.as_ref()).await?,
            DevMode::Container => ProjectServer::Php,
        };
        self.create_with_server(request, local_url, php_version, server)
            .await
    }

    pub(super) async fn create_with_server(
        &self,
        request: CreateProjectRequest,
        local_url: &str,
        php_version: &str,
        server: ProjectServer,
    ) -> Result<Project> {
        let id = Uuid::new_v4().to_string();
        let now = crate::infra::now_rfc3339();

        sqlx::query(
            r#"INSERT INTO projects
               (id, path, name, local_url, php_version, watched_directory_id, mode, container_born_on, octane, server, created_at, updated_at)
               VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"#,
        )
        .bind(&id)
        .bind(&request.path)
        .bind(&request.name)
        .bind(local_url)
        .bind(php_version)
        .bind(&request.watched_directory_id)
        .bind(request.mode)
        .bind(request.container_born_on)
        .bind(request.octane)
        .bind(server)
        .bind(&now)
        .bind(&now)
        .execute(&self.pool)
        .await?;

        Ok(Project {
            id,
            path: request.path,
            name: request.name,
            local_url: local_url.to_string(),
            php_version: php_version.to_string(),
            watched_directory_id: request.watched_directory_id,
            mode: request.mode,
            mode_notice_acknowledged: false,
            container_born_on: request.container_born_on,
            octane: request.octane,
            server,
            sharing_password: None,
            sharing_password_hash: None,
            container_port: None,
            octane_port: None,
            octane_admin_port: None,
            process_port: None,
            manual_port: None,
            created_at: now.clone(),
            updated_at: now,
        })
    }

    /// Sets the project's Octane opt-in (ADR 0014).
    pub async fn set_octane(&self, id: &str, octane: bool) -> Result<()> {
        sqlx::query("UPDATE projects SET octane = ?, updated_at = ? WHERE id = ?")
            .bind(octane)
            .bind(crate::infra::now_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Updates a project's PHP version.
    /// Sets whether the project is born switched on in Container mode: the
    /// birth intent follows the FINAL serialized mode decision, in both
    /// directions, it can differ from the pre-pipeline snapshot the row
    /// was created with (review of PR #63).
    pub async fn set_container_born_on(&self, id: &str, born_on: bool) -> Result<i64> {
        let revision: i64 = sqlx::query_scalar(
            "UPDATE projects SET container_born_on = ?,              container_birth_revision = container_birth_revision + 1, updated_at = ?              WHERE id = ? RETURNING container_birth_revision",
        )
        .bind(born_on)
        .bind(crate::infra::now_rfc3339())
        .bind(id)
        .fetch_one(&self.pool)
        .await?;
        Ok(revision)
    }

    /// The birth flag and its revision, read together: the revision tells
    /// an explicit gesture whether ITS write is still the latest (review
    /// of PR #63).
    pub async fn birth_state(&self, id: &str) -> Result<(bool, i64)> {
        Ok(sqlx::query_as(
            "SELECT container_born_on, container_birth_revision FROM projects WHERE id = ?",
        )
        .bind(id)
        .fetch_one(&self.pool)
        .await?)
    }

    /// Persists the project's mode (ADR 0025): the write a switch gesture
    /// commits under the mode switch lock, before it drives anything.
    pub async fn set_mode(&self, id: &str, mode: DevMode) -> Result<()> {
        sqlx::query("UPDATE projects SET mode = ?, updated_at = ? WHERE id = ?")
            .bind(mode)
            .bind(crate::infra::now_rfc3339())
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }

    /// Records that the data notice was acknowledged for this project: the
    /// dialog announces the copy and the divergence of the two storages,
    /// and opens once per project (ADR 0025).
    pub async fn acknowledge_mode_notice(&self, id: &str) -> Result<()> {
        sqlx::query(
            "UPDATE projects SET mode_notice_acknowledged = 1, updated_at = ? WHERE id = ?",
        )
        .bind(crate::infra::now_rfc3339())
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Whether any CONTAINER project resolves its pod image from the
    /// default PHP version: what makes the default change (or a removal
    /// migrating it) subject to the FrankenPHP image guard (ADR 0025).
    pub async fn has_container_projects_on_default_php(&self) -> Result<bool> {
        Ok(sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE mode = 'container' AND php_version = 'default')",
        )
        .fetch_one(&self.pool)
        .await?)
    }

    /// Whether any project runs in Container mode: what decides that the
    /// launch ensures the Machine at all, and that the dashboard shows the
    /// Units section (ADR 0025).
    pub async fn has_container_projects(&self) -> Result<bool> {
        Ok(
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM projects WHERE mode = 'container')")
                .fetch_one(&self.pool)
                .await?,
        )
    }

    pub async fn update_php_version(&self, id: &str, php_version: &str) -> Result<()> {
        let now = crate::infra::now_rfc3339();

        sqlx::query("UPDATE projects SET php_version = ?, updated_at = ? WHERE id = ?")
            .bind(php_version)
            .bind(&now)
            .bind(id)
            .execute(&self.pool)
            .await?;

        Ok(())
    }

    /// Gets distinct PHP versions used by the NATIVE projects: a container
    /// project runs PHP in its pod and owes the native FPM nothing
    /// (ADR 0025).
    pub async fn get_distinct_native_php_versions(&self) -> Result<Vec<String>> {
        let versions: Vec<String> =
            sqlx::query_scalar("SELECT DISTINCT php_version FROM projects WHERE mode = 'native'")
                .fetch_all(&self.pool)
                .await?;
        Ok(versions)
    }

    /// Gets the NATIVE projects using a specific PHP version: a container
    /// project's version names the PHP line of its pod, which no native
    /// install or removal touches (ADR 0025).
    pub async fn get_native_projects_by_php_version(&self, version: &str) -> Result<Vec<Project>> {
        let projects = sqlx::query_as::<_, Project>(
            "SELECT * FROM projects WHERE php_version = ? AND mode = 'native'",
        )
        .bind(version)
        .fetch_all(&self.pool)
        .await?;
        Ok(projects)
    }

    /// Resets the NATIVE projects using a specific PHP version to "default".
    /// A container project keeps its version: its pod still serves it, and
    /// the plan of its way back installs the native build it needs.
    pub async fn reset_native_projects_php_version(&self, version: &str) -> Result<u64> {
        let now = crate::infra::now_rfc3339();
        let result = sqlx::query(
            "UPDATE projects SET php_version = ?, updated_at = ? WHERE php_version = ? AND mode = 'native'",
        )
        .bind(VERSION_DEFAULT)
        .bind(&now)
        .bind(version)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Gets the projects a removal of a native tool version affects,
    /// dispatched by tool name.
    pub async fn get_projects_by_tool_version(
        &self,
        tool: &str,
        version: &str,
    ) -> Result<Vec<Project>> {
        match tool {
            "php" => self.get_native_projects_by_php_version(version).await,
            _ => Ok(vec![]),
        }
    }

    /// Resets the projects a removal of a native tool version affects to
    /// "default".
    pub async fn reset_projects_tool_version(&self, tool: &str, version: &str) -> Result<u64> {
        match tool {
            "php" => self.reset_native_projects_php_version(version).await,
            _ => Ok(0),
        }
    }

    /// Updates the sharing password for a project.
    pub async fn update_sharing_password(
        &self,
        id: &str,
        password: Option<&str>,
        hash: Option<&str>,
    ) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        sqlx::query(
            "UPDATE projects SET sharing_password = ?, sharing_password_hash = ?, updated_at = ? WHERE id = ?",
        )
        .bind(password)
        .bind(hash)
        .bind(&now)
        .bind(id)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    pub(super) async fn replace_process_port(
        &self,
        id: &str,
        previous: Option<u16>,
        candidate: u16,
    ) -> Result<bool> {
        let result = sqlx::query(
            "UPDATE projects SET process_port = ?, updated_at = ?
            WHERE id = ? AND process_port IS ?
            AND NOT EXISTS (SELECT 1 FROM reserved_project_ports
                WHERE port = ?)",
        )
        .bind(candidate)
        .bind(crate::infra::now_rfc3339())
        .bind(id)
        .bind(previous)
        .bind(candidate)
        .execute(&self.pool)
        .await?;
        Ok(result.rows_affected() == 1)
    }

    /// Atomically claims a published container port for a project (ADR 0014).
    /// The guarded UPDATE persists in one statement and returns false when
    /// the claim loses: either another project already holds the port, or
    /// the project itself already holds one, the first claim is final, a
    /// concurrent same-project allocation must never move it.
    pub async fn try_claim_container_port(&self, id: &str, port: u16) -> Result<bool> {
        let now = crate::infra::now_rfc3339();
        let updated = sqlx::query(
            "UPDATE projects SET container_port = ?, updated_at = ? \
             WHERE id = ? AND container_port IS NULL \
             AND NOT EXISTS (SELECT 1 FROM reserved_project_ports \
                 WHERE port = ?)",
        )
        .bind(port)
        .bind(&now)
        .bind(id)
        .bind(port)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    /// Whether any project holds `port`, for its pod or for its own native
    /// Octane server.
    pub async fn is_port_held(&self, port: u16) -> Result<bool> {
        let held: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM reserved_project_ports \
             WHERE port = ?)",
        )
        .bind(port)
        .fetch_one(&self.pool)
        .await?;
        Ok(held)
    }

    /// Claims the two loopback ports of the project's native Octane server
    /// (ADR 0028) in one statement, like [`Self::try_claim_container_port`]:
    /// refused when the project already has its ports, or when any project
    /// holds either port, for its pod or for its own native Octane.
    pub async fn try_claim_octane_ports(
        &self,
        id: &str,
        port: u16,
        admin_port: u16,
    ) -> Result<bool> {
        if port == admin_port {
            return Ok(false);
        }
        let now = crate::infra::now_rfc3339();
        let updated = sqlx::query(
            "UPDATE projects SET octane_port = ?, octane_admin_port = ?, updated_at = ? \
             WHERE id = ? AND octane_port IS NULL AND octane_admin_port IS NULL \
             AND NOT EXISTS (SELECT 1 FROM reserved_project_ports \
                 WHERE port = ? \
                 OR port = ?)",
        )
        .bind(port)
        .bind(admin_port)
        .bind(&now)
        .bind(id)
        .bind(port)
        .bind(admin_port)
        .execute(&self.pool)
        .await?
        .rows_affected();
        Ok(updated == 1)
    }

    /// Gives up the pair of the project's native Octane server while it is
    /// still `port` and `admin_port`: another program took one of them, and
    /// the next allocation draws a free pair (ADR 0028).
    pub async fn release_octane_ports(&self, id: &str, port: u16, admin_port: u16) -> Result<()> {
        let now = crate::infra::now_rfc3339();
        sqlx::query(
            "UPDATE projects SET octane_port = NULL, octane_admin_port = NULL, updated_at = ? \
             WHERE id = ? AND octane_port = ? AND octane_admin_port = ?",
        )
        .bind(&now)
        .bind(id)
        .bind(port)
        .bind(admin_port)
        .execute(&self.pool)
        .await?;
        Ok(())
    }

    /// Deletes a project by ID.
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM projects WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[sqlx::test]
    async fn manual_ports_are_reserved_and_the_domain_follows_edits(pool: SqlitePool) {
        use crate::domain::projects::manual::ManualProcess;
        let repo = SqliteProjectRepository::new(pool);
        let app = create_project(&repo, "manual").await;
        let other = create_project(&repo, "other").await;
        let mut process = ManualProcess {
            name: "web".into(),
            command: "npm run dev".into(),
            port: Some(3100),
            serves_domain: true,
        };
        repo.save_process(&app.id, None, &process).await.unwrap();
        assert_eq!(
            repo.get_by_id(&app.id).await.unwrap().manual_port,
            Some(3100)
        );
        assert!(
            !repo
                .try_claim_container_port(&other.id, 3100)
                .await
                .unwrap()
        );
        assert!(repo.save_process(&other.id, None, &process).await.is_err());
        assert!(
            repo.try_claim_container_port(&other.id, 3200)
                .await
                .unwrap()
        );
        process.port = Some(3200);
        assert!(
            repo.save_process(&app.id, Some("web"), &process)
                .await
                .is_err()
        );
        assert_eq!(
            repo.get_by_id(&app.id).await.unwrap().manual_port,
            Some(3100)
        );
        process.name = "next".into();
        process.port = Some(3300);
        repo.save_process(&app.id, Some("web"), &process)
            .await
            .unwrap();
        assert_eq!(repo.manual_processes(&app.id).await.unwrap(), [process]);
        assert!(!repo.is_port_held(3100).await.unwrap());
        assert_eq!(
            repo.get_by_id(&app.id).await.unwrap().manual_port,
            Some(3300)
        );
        repo.remove_process(&app.id, "next").await.unwrap();
        assert_eq!(repo.get_by_id(&app.id).await.unwrap().manual_port, None);
        assert!(!repo.is_port_held(3300).await.unwrap());
    }
    use super::*;

    #[sqlx::test]
    async fn only_a_container_project_makes_the_launch_reconcile_the_machine(pool: SqlitePool) {
        // The gate of the whole container reconciliation (ADR 0025): an app
        // whose projects are all native never boots a VM, and one container
        // project is enough to make the Machine worth driving.
        let repo = SqliteProjectRepository::new(pool.clone());
        assert!(
            !repo.has_container_projects().await.unwrap(),
            "an empty database owes the Machine nothing"
        );

        let alpha = create_project(&repo, "alpha").await;
        create_project(&repo, "beta").await;
        assert!(
            !repo.has_container_projects().await.unwrap(),
            "native projects alone never boot a Machine"
        );

        repo.set_mode(&alpha.id, DevMode::Container).await.unwrap();
        assert!(repo.has_container_projects().await.unwrap());

        // And back: the last container project leaving takes the gate with it.
        repo.set_mode(&alpha.id, DevMode::Native).await.unwrap();
        assert!(!repo.has_container_projects().await.unwrap());
    }

    async fn create_project(repo: &SqliteProjectRepository, name: &str) -> Project {
        repo.create(
            CreateProjectRequest {
                name: name.to_string(),
                path: format!("/projects/{name}"),
                watched_directory_id: None,
                mode: DevMode::Native,
                container_born_on: false,
                octane: false,
            },
            &format!("https://{name}.dev.localhost"),
            VERSION_DEFAULT,
        )
        .await
        .expect("create project")
    }

    #[sqlx::test]
    async fn detection_is_persisted_until_requested_again(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);
        let dir = tempfile::tempdir().unwrap();
        let manifest = dir.path().join("go.mod");
        std::fs::write(&manifest, include_bytes!("fixtures/go.mod")).unwrap();
        let project = repo
            .create(
                CreateProjectRequest {
                    name: "starter".into(),
                    path: dir.path().to_str().unwrap().into(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: false,
                },
                "https://starter.dev.localhost",
                VERSION_DEFAULT,
            )
            .await
            .unwrap();
        std::fs::remove_file(manifest).unwrap();
        assert_eq!(
            repo.get_by_id(&project.id).await.unwrap().server,
            ProjectServer::LaravelGo
        );
        repo.detect_server(&project.id).await.unwrap();
        assert_eq!(
            repo.get_by_id(&project.id).await.unwrap().server,
            ProjectServer::Custom
        );
    }

    #[sqlx::test]
    async fn removing_a_native_php_version_leaves_container_projects_on_their_line(
        pool: SqlitePool,
    ) {
        // A container project's version is the PHP line of its pod: the
        // removal of the native build of that line moves only the native
        // projects back to the default (ADR 0025).
        let repo = SqliteProjectRepository::new(pool);
        let native = create_project(&repo, "native").await;
        let pod = create_project(&repo, "pod").await;
        for project in [&native, &pod] {
            repo.update_php_version(&project.id, "8.4").await.unwrap();
        }
        repo.set_mode(&pod.id, DevMode::Container).await.unwrap();

        let affected = repo
            .get_projects_by_tool_version("php", "8.4")
            .await
            .unwrap();
        assert_eq!(
            affected.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
            [native.id.as_str()]
        );
        assert_eq!(
            repo.reset_projects_tool_version("php", "8.4")
                .await
                .unwrap(),
            1
        );

        assert_eq!(
            repo.get_by_id(&native.id).await.unwrap().php_version,
            VERSION_DEFAULT
        );
        assert_eq!(repo.get_by_id(&pod.id).await.unwrap().php_version, "8.4");
    }

    #[sqlx::test]
    async fn octane_defaults_to_off_and_roundtrips(pool: SqlitePool) {
        // The Octane opt-in lives in the row (ADR 0014): off by default,
        // flipped by an explicit gesture, read back by the pod resolution.
        let repo = SqliteProjectRepository::new(pool);

        let project = create_project(&repo, "myapp").await;
        assert!(!project.octane);
        assert!(!repo.get_by_id(&project.id).await.expect("get by id").octane);

        repo.set_octane(&project.id, true)
            .await
            .expect("set octane");
        assert!(repo.get_by_id(&project.id).await.expect("get by id").octane);

        repo.set_octane(&project.id, false)
            .await
            .expect("unset octane");
        assert!(!repo.get_by_id(&project.id).await.expect("get by id").octane);
    }

    #[sqlx::test]
    async fn a_project_can_be_created_born_with_octane(pool: SqlitePool) {
        // A creation through Fadogen that installed Octane records the opt-in
        // at birth: the first deposit must already start octane:start.
        let repo = SqliteProjectRepository::new(pool);

        let project = repo
            .create(
                CreateProjectRequest {
                    name: "octaneapp".to_string(),
                    path: "/projects/octaneapp".to_string(),
                    watched_directory_id: None,
                    mode: DevMode::Native,
                    container_born_on: false,
                    octane: true,
                },
                "https://octaneapp.dev.localhost",
                VERSION_DEFAULT,
            )
            .await
            .expect("create project");
        assert!(project.octane);
        assert!(repo.get_by_id(&project.id).await.expect("get by id").octane);
    }

    #[sqlx::test]
    async fn container_port_defaults_to_none_and_roundtrips(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);

        let project = create_project(&repo, "myapp").await;
        assert_eq!(project.container_port, None);

        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(fetched.container_port, None);

        let claimed = repo
            .try_claim_container_port(&project.id, 20000)
            .await
            .expect("claim container port");
        assert!(claimed);

        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(fetched.container_port, Some(20000));
    }

    #[sqlx::test]
    async fn claiming_a_port_held_by_another_project_returns_false(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);

        let first = create_project(&repo, "first").await;
        let second = create_project(&repo, "second").await;

        assert!(
            repo.try_claim_container_port(&first.id, 20001)
                .await
                .expect("claim port on first project")
        );

        // The losing side of the race gets false, not an error, and the
        // owner's claim is untouched.
        assert!(
            !repo
                .try_claim_container_port(&second.id, 20001)
                .await
                .expect("losing claim must not error")
        );
        let first = repo.get_by_id(&first.id).await.expect("get first");
        let second = repo.get_by_id(&second.id).await.expect("get second");
        assert_eq!(first.container_port, Some(20001));
        assert_eq!(second.container_port, None);
    }

    #[sqlx::test]
    async fn claiming_when_the_project_already_holds_a_port_returns_false(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);

        let project = create_project(&repo, "myapp").await;
        assert!(
            repo.try_claim_container_port(&project.id, 20010)
                .await
                .expect("first claim")
        );

        // A concurrent allocation for the same project must not move the
        // port: the first claim is final (ADR 0014).
        assert!(
            !repo
                .try_claim_container_port(&project.id, 20011)
                .await
                .expect("second claim must not error")
        );
        let fetched = repo.get_by_id(&project.id).await.expect("get by id");
        assert_eq!(fetched.container_port, Some(20010));
    }

    #[sqlx::test]
    async fn container_port_is_unique_across_projects(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool.clone());

        let first = create_project(&repo, "first").await;
        let second = create_project(&repo, "second").await;

        assert!(
            repo.try_claim_container_port(&first.id, 20001)
                .await
                .expect("claim port on first project")
        );

        // Safety net behind the guarded claim: the UNIQUE index itself
        // rejects a raw write of a duplicate port.
        let err = sqlx::query("UPDATE projects SET container_port = ? WHERE id = ?")
            .bind(20001)
            .bind(&second.id)
            .execute(&pool)
            .await
            .expect_err("same port on a second project must violate UNIQUE");
        assert!(
            err.to_string().to_lowercase().contains("unique"),
            "expected a UNIQUE violation, got: {err}"
        );
    }

    #[sqlx::test]
    async fn container_port_null_never_collides(pool: SqlitePool) {
        let repo = SqliteProjectRepository::new(pool);

        // Two projects without an allocated port coexist: NULLs are distinct
        // in the unique index.
        let first = create_project(&repo, "first").await;
        let second = create_project(&repo, "second").await;
        assert_eq!(first.container_port, None);
        assert_eq!(second.container_port, None);
    }
}

// ============================================================================
// WATCHED DIRECTORY REPOSITORY
// ============================================================================

/// SQLite-backed persistence for [`WatchedDirectory`].
#[derive(Clone)]
pub struct SqliteWatchedDirectoryRepository {
    pool: SqlitePool,
}

impl SqliteWatchedDirectoryRepository {
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Gets all watched directories.
    pub async fn get_all(&self) -> Result<Vec<WatchedDirectory>> {
        let dirs = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories ORDER BY path",
        )
        .fetch_all(&self.pool)
        .await?;
        Ok(dirs)
    }

    /// Gets a watched directory by ID.
    pub async fn get_by_id(&self, id: &str) -> Result<Option<WatchedDirectory>> {
        let dir =
            sqlx::query_as::<_, WatchedDirectory>("SELECT * FROM watched_directories WHERE id = ?")
                .bind(id)
                .fetch_optional(&self.pool)
                .await?;
        Ok(dir)
    }

    /// Gets a watched directory by path.
    pub async fn get_by_path(&self, path: &str) -> Result<Option<WatchedDirectory>> {
        let dir = sqlx::query_as::<_, WatchedDirectory>(
            "SELECT * FROM watched_directories WHERE path = ?",
        )
        .bind(path)
        .fetch_optional(&self.pool)
        .await?;
        Ok(dir)
    }

    /// Creates a new watched directory.
    pub async fn create(&self, path: &str) -> Result<WatchedDirectory> {
        let id = Uuid::new_v4().to_string();
        let now = crate::infra::now_rfc3339();

        sqlx::query("INSERT INTO watched_directories (id, path, created_at) VALUES (?, ?, ?)")
            .bind(&id)
            .bind(path)
            .bind(&now)
            .execute(&self.pool)
            .await?;

        Ok(WatchedDirectory {
            id,
            path: path.to_string(),
            created_at: now,
        })
    }

    /// Deletes a watched directory by ID.
    /// Projects are deleted via ON DELETE CASCADE.
    pub async fn delete(&self, id: &str) -> Result<()> {
        sqlx::query("DELETE FROM watched_directories WHERE id = ?")
            .bind(id)
            .execute(&self.pool)
            .await?;
        Ok(())
    }
}
