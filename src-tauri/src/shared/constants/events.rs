pub const METADATA_LOADED: &str = "metadata:loaded";
/// The set of versions vp has installed changed on disk.
pub const VP_ENV_CHANGED: &str = "vp:env-changed";
pub const SERVICE_STATUS_CHANGED: &str = "service:status-changed";
pub const SERVICES_READY: &str = "services:ready";
pub const APP_FATAL_ERROR: &str = "app:fatal-error";
pub const MACHINE_STATE_CHANGED: &str = "mode:machine-state-changed";
pub const MODE_IMAGE_PULL_PROGRESS: &str = "mode:image-pull-progress";
pub const MODE_IMAGE_PULL_COMPLETE: &str = "mode:image-pull-complete";
pub const MODE_DATA_COPY_PROGRESS: &str = "mode:data-copy-progress";
pub const MODE_DATA_COPY_COMPLETE: &str = "mode:data-copy-complete";
pub const SYNC_READY: &str = "sync:ready";
pub const SYNC_CONNECTIVITY: &str = "sync:connectivity";

pub const PROJECT_CREATED: &str = "project:created";
pub const PROJECT_DELETED: &str = "project:deleted";
pub const PROJECT_UPDATED: &str = "project:updated";
pub const PROJECT_GENERATION_PROGRESS: &str = "project:generation-progress";
pub const PROJECT_GENERATION_LOG: &str = "project:generation-log";
pub const PROJECT_GENERATION_STATE: &str = "project:generation-state";

pub const SERVICE_DOWNLOAD_PROGRESS: &str = "service:download-progress";
pub const SERVICE_INSTALL_PHASE: &str = "service:install-phase";
pub const SERVICE_INSTALL_COMPLETE: &str = "service:install-complete";
pub const SERVICE_UPDATE_COMPLETE: &str = "service:update-complete";

pub const TUNNEL_STATE: &str = "tunnel:state";

pub const PROVISIONING_PROGRESS: &str = "provisioning:progress";
pub const PROVISIONING_LOG: &str = "provisioning:log";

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
