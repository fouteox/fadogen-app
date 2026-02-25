//! Project domain models.

use serde::{Deserialize, Serialize};

pub const RESERVED_HOSTNAMES: &[&str] = &["reverb", "typesense", "mail", "s3", "phpinfo"];

/// Sentinel value for project PHP/Node versions meaning "use the global default".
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
    /// Node.js version to use for this project ("default" or specific version like "22").
    pub node_version: String,
    /// ID of the watched directory that contains this project (if any).
    pub watched_directory_id: Option<String>,
    /// Plaintext sharing password for tunnel basicauth (shown to user).
    pub sharing_password: Option<String>,
    /// Bcrypt hash of sharing password (used in Caddyfile basicauth).
    pub sharing_password_hash: Option<String>,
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
}
