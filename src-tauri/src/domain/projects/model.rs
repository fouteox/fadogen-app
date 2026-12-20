//! Project domain models.

use serde::{Deserialize, Serialize};

use crate::domain::projects::error::{ProjectError, Result};

pub const RESERVED_HOSTNAMES: &[&str] =
    &["reverb", "typesense", "mail", "s3", "phpinfo", "mailpit"];

/// Validates a project name received from the IPC boundary.
///
/// The name becomes a directory under the watched directory and a positional
/// argument to `composer create-project`, so it must never enable path
/// traversal (`/`, `..`) or argument injection (a leading `-`). Mirrors the
/// frontend `sanitizeProjectName` invariants, the command is the trust
/// boundary, so the backend cannot rely on the frontend having sanitized.
pub fn validate_project_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(ProjectError::InvalidInput("Project name is empty".into()));
    }
    if name.starts_with('-') {
        return Err(ProjectError::InvalidInput(
            "Project name must not start with '-'".into(),
        ));
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Err(ProjectError::InvalidInput(
            "Project name may only contain lowercase letters, digits and hyphens".into(),
        ));
    }
    if !name.chars().any(|c| c.is_ascii_alphanumeric()) {
        return Err(ProjectError::InvalidInput(
            "Project name must contain at least one letter or digit".into(),
        ));
    }
    Ok(())
}

/// Validates a custom Composer package spec (`vendor/package[:constraint]`)
/// typed by the user for a custom starter kit. It reaches
/// `composer create-project <spec>` as a single argv element (no shell), so the
/// principal risk is argument injection; whitespace and control characters are
/// rejected defensively.
pub fn validate_custom_starter_kit_repo(spec: &str) -> Result<()> {
    if spec.is_empty() {
        return Err(ProjectError::InvalidInput(
            "Custom starter kit repository is empty".into(),
        ));
    }
    if spec.starts_with('-') {
        return Err(ProjectError::InvalidInput(
            "Custom starter kit repository must not start with '-'".into(),
        ));
    }
    if spec.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(ProjectError::InvalidInput(
            "Custom starter kit repository must not contain whitespace or control characters"
                .into(),
        ));
    }
    // Composer packages are "vendor/name"; require the separator before any
    // version constraint (everything after the first ':').
    let package = spec.split(':').next().unwrap_or(spec);
    if !package.contains('/') {
        return Err(ProjectError::InvalidInput(
            "Custom starter kit repository must be in 'vendor/package' form".into(),
        ));
    }
    Ok(())
}

/// The local mode ONE project runs in (ADR 0025). Both modes run side by
/// side on the same machine, so this is a property of the project, never a
/// setting of the app.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum DevMode {
    /// Native: the Proxy local renders the project to the PHP-FPM of its
    /// version, and its services are the native ones.
    #[default]
    Native,
    /// Container: the project runs in a Podman pod and the Proxy local
    /// renders it to the pod's published port. The Proxy local itself is
    /// the one native service both modes share (ADR 0002).
    Container,
}

/// Sentinel value for project PHP version meaning "use the global default".
pub const VERSION_DEFAULT: &str = "default";

/// A local development project.
///
/// Projects are PHP/JS projects detected from watched directories
/// or manually added. Each project gets a local URL (e.g., `myapp.dev.localhost`).
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, specta::Type)]
pub struct Project {
    /// Unique identifier.
    pub id: String,
    /// Absolute path to the project directory.
    pub path: String,
    /// Display name (usually the directory name).
    pub name: String,
    /// Local development URL (e.g., `https://myapp.dev.localhost`).
    pub local_url: String,
    /// PHP version to use for this project ("default" or specific version like "8.4").
    pub php_version: String,
    /// ID of the watched directory that contains this project (if any).
    pub watched_directory_id: Option<String>,
    /// The mode this project runs in (ADR 0025).
    pub mode: DevMode,
    /// Whether the developer acknowledged the data notice for THIS project:
    /// each mode owns its services' data, the switch copies it and the two
    /// storages diverge afterwards (ADR 0025).
    pub mode_notice_acknowledged: bool,
    /// Plaintext sharing password for tunnel basicauth (shown to user).
    pub sharing_password: Option<String>,
    /// Bcrypt hash of sharing password (used in Caddyfile basicauth).
    pub sharing_password_hash: Option<String>,
    /// High loopback port published by the project's pod in container mode
    /// (ADR 0014). Allocated on the project's first switch to container mode,
    /// then reused for life; `None` until then.
    pub container_port: Option<u16>,
    /// Loopback port of the project's native Octane server (ADR 0028), from
    /// the range of the published ports. Allocated at its first native Octane
    /// start with [`Project::octane_admin_port`], then kept for life; `None`
    /// until then.
    pub octane_port: Option<u16>,
    /// Loopback port of the admin API of the Caddy inside the project's
    /// native Octane server, allocated and kept with [`Project::octane_port`].
    pub octane_admin_port: Option<u16>,
    pub process_port: Option<u16>,
    pub manual_port: Option<u16>,
    pub server: super::server::ProjectServer,
    /// Whether the project was created through Fadogen in Container mode:
    /// born switched on (ADR 0017). The intent lives in the row, a birth
    /// gesture failing before any reference copy lands must never silently
    /// degrade the project to the watched-directory OFF birth state
    /// (review of PR #63).
    pub container_born_on: bool,
    /// Whether the project opted into Laravel Octane (ADR 0014, ADR 0028):
    /// in the Container mode its PHP member runs `octane:start`, in the
    /// Native mode its own FrankenPHP serves it, and in both the native
    /// watcher drives `octane:reload` on saves (ADR 0018).
    pub octane: bool,
    /// When the project was created.
    pub created_at: String,
    /// When the project was last updated.
    pub updated_at: String,
}

/// A directory being watched for new projects.
///
/// When a new subdirectory is created in a watched directory,
/// it's automatically registered as a project.
#[derive(Debug, Clone, Serialize, Deserialize, sqlx::FromRow, specta::Type)]
pub struct WatchedDirectory {
    /// Unique identifier.
    pub id: String,
    /// Absolute path to the watched directory.
    pub path: String,
    /// When the directory was added to watch list.
    pub created_at: String,
}

/// Request to create a new project.
#[derive(Debug, Clone)]
pub struct CreateProjectRequest {
    /// Display name for the project.
    pub name: String,
    /// Absolute path to the project directory.
    pub path: String,
    /// ID of the watched directory (if auto-discovered).
    pub watched_directory_id: Option<String>,
    /// The mode the project is created in: chosen on the creation form, and
    /// always Native for a watcher-discovered project (ADR 0025).
    pub mode: DevMode,
    /// Whether the project is born switched on: true only for a creation
    /// through Fadogen in Container mode.
    pub container_born_on: bool,
    /// Whether the project is born with the Octane opt-in: true only for a
    /// creation through Fadogen that installed Laravel Octane.
    pub octane: bool,
}

/// Scope of a per-project pending failure: which reconciliation clears it
/// (review of PR #63).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ProjectErrorScope {
    /// A pod gesture or reconciliation failure: cleared by the project's
    /// own applied gesture, or by a startup rollout reconciling its pod.
    PodReconciliation,
    /// A watcher-driven project deletion that could not complete: the row
    /// survives while its directory is gone, and only the deletion
    /// actually finishing (the row pruned, or the startup catch-up
    /// replaying it) resolves it, no pod gesture or mode switch does.
    /// Surfaced in every mode (review of PR #63).
    DeletionReplay,
    /// A PHP repair that could not unpin a project from an uninstalled
    /// version (row reset or `.tool-versions` rewrite): no pod gesture or
    /// mode switch retries that write, cleared only by the repair
    /// completing for this project (a later launch's replay, a successful
    /// version change on its page) or the project's deletion. Surfaced in
    /// every mode: the shell shim misresolves in both (review of PR #63).
    PhpRepair,
}

/// A per-project pending failure, tagged with its scope.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectReconciliationError {
    pub scope: ProjectErrorScope,
    pub value: serde_json::Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_path_traversal_name() {
        assert!(validate_project_name("../evil").is_err());
        assert!(validate_project_name("foo/bar").is_err());
        assert!(validate_project_name("..").is_err());
        assert!(validate_project_name("/abs").is_err());
    }

    #[test]
    fn rejects_argument_injection_name() {
        assert!(validate_project_name("-rf").is_err());
        assert!(validate_project_name("--help").is_err());
    }

    #[test]
    fn rejects_empty_or_non_alnum_name() {
        assert!(validate_project_name("").is_err());
        assert!(validate_project_name("---").is_err());
        assert!(validate_project_name("My App").is_err());
        assert!(validate_project_name("naïve").is_err());
        assert!(validate_project_name("a\"b").is_err());
    }

    #[test]
    fn accepts_valid_name() {
        assert!(validate_project_name("my-app").is_ok());
        assert!(validate_project_name("app2").is_ok());
        assert!(validate_project_name("a").is_ok());
    }

    #[test]
    fn rejects_unsafe_custom_repo() {
        assert!(validate_custom_starter_kit_repo("").is_err());
        assert!(validate_custom_starter_kit_repo("-x/y").is_err());
        assert!(validate_custom_starter_kit_repo("no-slash").is_err());
        assert!(validate_custom_starter_kit_repo("ven dor/pkg").is_err());
        assert!(validate_custom_starter_kit_repo("vendor/pkg\nrm -rf").is_err());
    }

    #[test]
    fn accepts_valid_custom_repo() {
        assert!(validate_custom_starter_kit_repo("laravel/react-starter-kit").is_ok());
        assert!(validate_custom_starter_kit_repo("my-org/my-starter:^1.0").is_ok());
        assert!(validate_custom_starter_kit_repo("vendor/pkg:dev-main").is_ok());
    }
}

impl Project {
    pub fn supports_development_tools(&self) -> bool {
        self.mode == DevMode::Native
            && self.manual_port.is_none()
            && matches!(
                self.server,
                super::server::ProjectServer::Php | super::server::ProjectServer::Custom
            )
    }
}
