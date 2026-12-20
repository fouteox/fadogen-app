//! Visibility belongs to the project list. Discovery keeps every registered
//! row, its hostname and its settings, even when its files disappear.
use super::{
    error::Result,
    model::{DevMode, Project, VERSION_DEFAULT},
    processes::development::{self, DevelopmentPlan},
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub development: Option<DevelopmentPlan>,
}

#[derive(sqlx::FromRow)]
struct Candidate {
    #[sqlx(flatten)]
    project: Project,
    #[sqlx(json)]
    manual: Vec<(String, String)>,
}

impl Candidate {
    fn classify(self) -> ProjectListEntry {
        let project = self.project;
        // PHP was also the original database default for plain directories.
        // A compiled Laravel server, by contrast, was explicitly identified.
        let unrecognized = project.watched_directory_id.is_some()
            && matches!(project.server, ProjectServer::Php | ProjectServer::Custom)
            && self.manual.is_empty()
            && project.mode == DevMode::Native
            && !project.container_born_on
            && project.container_port.is_none()
            && !project.octane
            && project.sharing_password.is_none()
            && project.php_version == VERSION_DEFAULT
            && !has_project_files(project.path.as_ref());
        let development = (!unrecognized && project.supports_development_tools())
            .then(|| {
                development::discover(project.path.as_ref(), &project.local_url, &self.manual)
                    .summary
            })
            .filter(|plan| !plan.tools.is_empty() || !plan.issues.is_empty());
        ProjectListEntry {
            project,
            unrecognized,
            development,
        }
    }
}

impl SqliteProjectRepository {
    pub async fn list_entries(&self) -> Result<Vec<ProjectListEntry>> {
        // Commands without a port also count. Read them in the same snapshot.
        let candidates = sqlx::query_as::<_, Candidate>(
            "SELECT p.*, (SELECT json_group_array(json_array(name,command) ORDER BY name) FROM project_processes WHERE project_id = p.id) AS manual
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::{ProjectService, discovery::discovered, manual::ManualProcess};

    async fn watched_folder(
        pool: sqlx::SqlitePool,
    ) -> (tempfile::TempDir, SqliteProjectRepository, Project) {
        let dir = tempfile::tempdir().unwrap();
        let service = ProjectService::new(pool.clone());
        let watched = service
            .create_watched_directory(dir.path().to_str().unwrap())
            .await
            .unwrap();
        let repo = SqliteProjectRepository::new(pool);
        let path = dir.path().join("notes");
        std::fs::create_dir(&path).unwrap();
        let app = repo
            .create(
                discovered(&path, &watched.id).unwrap(),
                "https://notes.dev.localhost",
                VERSION_DEFAULT,
            )
            .await
            .unwrap();
        (dir, repo, app)
    }

    #[sqlx::test]
    async fn only_native_php_sites_receive_php_tools(pool: sqlx::SqlitePool) {
        let (_dir, _, app) = watched_folder(pool).await;
        let root = std::path::Path::new(&app.path);
        std::fs::write(root.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
        std::fs::create_dir(root.join("node_modules")).unwrap();
        for server in [
            ProjectServer::Php,
            ProjectServer::Custom,
            ProjectServer::LaravelGo,
            ProjectServer::LaravelRust,
        ] {
            for mode in [DevMode::Native, DevMode::Container] {
                for octane in [false, true] {
                    for manual_port in [None, Some(3000)] {
                        let project = Project {
                            server,
                            mode,
                            octane,
                            manual_port,
                            ..app.clone()
                        };
                        let listed = Candidate {
                            project,
                            manual: Vec::new(),
                        }
                        .classify();
                        let eligible = matches!(server, ProjectServer::Php | ProjectServer::Custom)
                            && mode == DevMode::Native
                            && manual_port.is_none();
                        assert_eq!(
                            listed.development.is_some(),
                            eligible,
                            "{server:?} {mode:?} {manual_port:?} {octane}"
                        );
                        if let Some(plan) = listed.development {
                            assert_eq!(plan.tools, ["dev:vite"]);
                        }
                    }
                }
            }
        }
    }

    #[sqlx::test]
    async fn previous_php_defaults_are_ambiguous_but_configured_sites_stay_visible(
        pool: sqlx::SqlitePool,
    ) {
        let (_dir, _, app) = watched_folder(pool).await;
        let hidden = |project| {
            Candidate {
                project,
                manual: Vec::new(),
            }
            .classify()
            .unrecognized
        };
        assert!(hidden(Project {
            server: ProjectServer::Php,
            ..app.clone()
        }));
        for project in [
            Project {
                server: ProjectServer::LaravelRust,
                ..app.clone()
            },
            Project {
                server: ProjectServer::LaravelGo,
                ..app.clone()
            },
            Project {
                mode: DevMode::Container,
                ..app.clone()
            },
            Project {
                container_born_on: true,
                ..app.clone()
            },
            Project {
                container_port: Some(3010),
                ..app.clone()
            },
            Project {
                octane: true,
                ..app.clone()
            },
            Project {
                sharing_password: Some("example".into()),
                ..app.clone()
            },
            Project {
                php_version: "8.5".into(),
                ..app
            },
        ] {
            assert!(!hidden(project));
        }
    }

    #[sqlx::test]
    async fn only_unconfigured_watched_folders_are_flagged(pool: sqlx::SqlitePool) {
        let (dir, repo, app) = watched_folder(pool).await;
        let list = repo.list_entries().await.unwrap();
        assert!(list[0].unrecognized);
        let wire = serde_json::to_value(&list[0]).unwrap();
        assert_eq!(wire["id"], app.id);
        assert_eq!(wire["unrecognized"], true);

        let worker = ManualProcess {
            name: "worker".into(),
            command: "program".into(),
            port: None,
            serves_domain: false,
        };
        repo.save_process(&app.id, None, &worker).await.unwrap();
        let list = repo.list_entries().await.unwrap();
        assert!(!list[0].unrecognized);
        assert_eq!(list[0].development.as_ref().unwrap().tools, ["worker"]);
        assert!(!serde_json::to_string(&list[0]).unwrap().contains("program"));
        assert!(
            serde_json::to_value(&list[0])
                .unwrap()
                .get("unrecognized")
                .is_none()
        );
        repo.remove_process(&app.id, "worker").await.unwrap();
        assert!(repo.list_entries().await.unwrap()[0].unrecognized);

        let path = dir.path().join("explicit");
        std::fs::create_dir(&path).unwrap();
        let mut request = discovered(&path, app.watched_directory_id.as_deref().unwrap()).unwrap();
        request.watched_directory_id = None;
        let explicit = repo
            .create(request, "https://explicit.dev.localhost", VERSION_DEFAULT)
            .await
            .unwrap();
        let list = repo.list_entries().await.unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].project.id, explicit.id);
        assert!(!list[0].unrecognized);
        assert_eq!(list[1].project.id, app.id);
        assert!(list[1].unrecognized);
    }
}
