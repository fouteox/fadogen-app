//! Cross-cutting constants shared across domains.

pub const RESERVED_HOSTNAMES: &[&str] = &["reverb", "typesense", "mail", "s3", "phpinfo"];

/// Sentinel value for project PHP/Node versions meaning "use the global default".
pub const VERSION_DEFAULT: &str = "default";

pub mod settings {
    pub const ONBOARDING_COMPLETED: &str = "onboarding_completed";
    pub const PHP_DEFAULT_VERSION: &str = "php_default_version";
    pub const NODE_DEFAULT_VERSION: &str = "node_default_version";
    pub const THEME: &str = "theme";
    pub const SIDEBAR_EXPANDED: &str = "sidebar_expanded";
    pub const USER_NAME: &str = "user_name";
    pub const LANGUAGE: &str = "language";
    pub const DEV_MODE: &str = "dev_mode";
    pub const PREFERRED_IDE: &str = "preferred_ide";
    pub const MINIMIZE_ON_STARTUP: &str = "minimize_on_startup";
    pub const AUTOSTART: &str = "autostart";
    pub const CURRENT_TEAM_ID: &str = "current_team_id";
    pub const PERSONAL_BLOB_VERSION: &str = "personal_blob_version";
    pub const PKI_COMPLETED: &str = "pki_completed";
}

pub mod events {
    pub const METADATA_LOADED: &str = "metadata-loaded";
    pub const SERVICE_STATUS_CHANGED: &str = "service:status-changed";
    pub const SERVICES_READY: &str = "services:ready";
    pub const APP_FATAL_ERROR: &str = "app:fatal-error";
    pub const MODE_CHANGED: &str = "mode:changed";
    pub const SYNC_READY: &str = "sync:ready";

    pub const PROJECT_CREATED: &str = "project-created";
    pub const PROJECT_DELETED: &str = "project-deleted";
    pub const PROJECT_UPDATED: &str = "project-updated";

    pub const SERVICE_INSTALL_COMPLETE: &str = "service-install-complete";
    pub const SERVICE_UPDATE_COMPLETE: &str = "service-update-complete";

    pub const PHP_DOWNLOAD_COMPLETE: &str = "php-download-complete";
    pub const NODE_DOWNLOAD_COMPLETE: &str = "node-download-complete";
    pub const BUN_DOWNLOAD_COMPLETE: &str = "bun-download-complete";
    pub const COMPOSER_DOWNLOAD_COMPLETE: &str = "composer-download-complete";

    pub const TUNNEL_STATE: &str = "tunnel:state";

    pub const TEAM_BLOB_UPDATED: &str = "team:blob-updated";
    pub const TEAM_PEER_CONNECTED: &str = "team:peer-connected";
    pub const TEAM_PEER_DISCONNECTED: &str = "team:peer-disconnected";

    pub const INVITE_JOIN_REQUEST: &str = "invite:join-request-received";
    pub const INVITE_VERIFICATION_CODE: &str = "invite:verification-code";
    pub const INVITE_JOIN_ACCEPTED: &str = "invite:join-accepted";
    pub const INVITE_JOIN_REJECTED: &str = "invite:join-rejected";

    pub const TEAM_EVICTED: &str = "team:evicted";
    pub const PERSONAL_BLOB_UPDATED: &str = "personal:blob-updated";

    pub fn datastore_log(service_id: &str) -> String {
        format!("service:log:{}", service_id)
    }
}

pub mod pki {
    #[cfg(debug_assertions)]
    pub const CA_NAME: &str = "Spin Local CA (Dev)";
    #[cfg(not(debug_assertions))]
    pub const CA_NAME: &str = "Spin Local CA";
    pub const CA_VALIDITY_DAYS: i64 = 3650;
    pub const SERVER_VALIDITY_DAYS: i64 = 365;
}
