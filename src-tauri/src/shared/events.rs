//! Typed event structs for tauri-specta event registration.
//!
//! Each struct represents a Tauri event payload. Implementing `tauri_specta::Event`
//! links the struct to its event name constant, enabling type-safe `events.xxx.listen()`
//! on the TypeScript side without any string literals.

use serde::Serialize;

use crate::domain::projects::model::Project;
use crate::domain::services::cloudflared::model::TunnelState;
use crate::domain::services::datastore::model::ServiceStatus;
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;

// =============================================================================
// Team events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamBlobUpdated {
    pub team_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamPeerConnected {
    pub team_id: String,
    pub node_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamPeerDisconnected {
    pub team_id: String,
    pub node_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TeamEvicted {
    pub team_id: String,
}

// =============================================================================
// Invitation events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InviteJoinRequest {
    pub invite_id: String,
    pub display_name: String,
    pub age_public_key: String,
    pub timeout_secs: u32,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InviteVerificationCode {
    pub code: String,
    pub timeout_secs: u32,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InviteJoinAccepted {
    pub team_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct InviteJoinRejected {
    pub reason: String,
}

// =============================================================================
// Tunnel events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TunnelStateChanged {
    pub project_id: String,
    pub state: TunnelState,
}

// =============================================================================
// Project events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectCreated {
    pub project: Project,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectUpdated {
    pub project: Project,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectDeleted {
    pub project_id: String,
}

// =============================================================================
// Project generation events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGenerationProgress {
    pub step: String,
    pub progress: f64,
    pub current_step: u32,
    pub total_steps: u32,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGenerationLog {
    pub line: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProjectGenerationState {
    pub generating: bool,
}

// =============================================================================
// Provisioning events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvisioningProgress {
    pub server_id: String,
    pub progress: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProvisioningLog {
    pub server_id: String,
    pub line: String,
}

// =============================================================================
// App-level events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppFatalError {
    pub message: String,
}

// =============================================================================
// Signal events (no payload)
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
pub struct PersonalBlobUpdated;

#[derive(Clone, Serialize, specta::Type)]
pub struct ModeChanged;

#[derive(Clone, Serialize, specta::Type)]
pub struct ServicesReady;

#[derive(Clone, Serialize, specta::Type)]
pub struct MetadataLoaded;

#[derive(Clone, Serialize, specta::Type)]
pub struct SyncReady;

/// Live connectivity status of the P2P sync endpoint, derived from the home
/// relay watcher. Emitted whenever the online state or active relay changes.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SyncConnectivity {
    pub online: bool,
    pub relay_url: Option<String>,
}

// =============================================================================
// Download progress events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDownloadProgress {
    pub service_id: String,
    pub progress: crate::infra::DownloadProgress,
}

// =============================================================================
// Install phase events (unified across all service families)
// =============================================================================

/// Granular installation phase emitted by all service families.
#[derive(Debug, Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum InstallPhase {
    Requested,
    Downloading,
    Extracting,
    Initializing,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInstallPhase {
    pub service_id: String,
    pub phase: InstallPhase,
}

/// Emits a `service:install-phase` event for any service.
pub fn emit_install_phase(emitter: &EventEmitter, service_id: &str, phase: InstallPhase) {
    emitter.emit_serialized(
        events::SERVICE_INSTALL_PHASE,
        &ServiceInstallPhase {
            service_id: service_id.to_string(),
            phase,
        },
    );
}

// =============================================================================
// Download / install complete events
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceInstallComplete {
    pub service_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceUpdateComplete {
    pub service_id: String,
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusChanged {
    pub service_id: String,
    pub status: ServiceStatus,
}

// =============================================================================
// tauri_specta::Event implementations
//
// Each NAME points to the existing constant — zero string literals here.
// =============================================================================

impl tauri_specta::Event for TeamBlobUpdated {
    const NAME: &'static str = events::TEAM_BLOB_UPDATED;
}

impl tauri_specta::Event for TeamPeerConnected {
    const NAME: &'static str = events::TEAM_PEER_CONNECTED;
}

impl tauri_specta::Event for TeamPeerDisconnected {
    const NAME: &'static str = events::TEAM_PEER_DISCONNECTED;
}

impl tauri_specta::Event for TeamEvicted {
    const NAME: &'static str = events::TEAM_EVICTED;
}

impl tauri_specta::Event for InviteJoinRequest {
    const NAME: &'static str = events::INVITE_JOIN_REQUEST;
}

impl tauri_specta::Event for InviteVerificationCode {
    const NAME: &'static str = events::INVITE_VERIFICATION_CODE;
}

impl tauri_specta::Event for InviteJoinAccepted {
    const NAME: &'static str = events::INVITE_JOIN_ACCEPTED;
}

impl tauri_specta::Event for InviteJoinRejected {
    const NAME: &'static str = events::INVITE_JOIN_REJECTED;
}

impl tauri_specta::Event for TunnelStateChanged {
    const NAME: &'static str = events::TUNNEL_STATE;
}

impl tauri_specta::Event for ProjectCreated {
    const NAME: &'static str = events::PROJECT_CREATED;
}

impl tauri_specta::Event for ProjectUpdated {
    const NAME: &'static str = events::PROJECT_UPDATED;
}

impl tauri_specta::Event for ProjectDeleted {
    const NAME: &'static str = events::PROJECT_DELETED;
}

impl tauri_specta::Event for AppFatalError {
    const NAME: &'static str = events::APP_FATAL_ERROR;
}

impl tauri_specta::Event for PersonalBlobUpdated {
    const NAME: &'static str = events::PERSONAL_BLOB_UPDATED;
}

impl tauri_specta::Event for ModeChanged {
    const NAME: &'static str = events::MODE_CHANGED;
}

impl tauri_specta::Event for ServicesReady {
    const NAME: &'static str = events::SERVICES_READY;
}

impl tauri_specta::Event for MetadataLoaded {
    const NAME: &'static str = events::METADATA_LOADED;
}

impl tauri_specta::Event for SyncReady {
    const NAME: &'static str = events::SYNC_READY;
}

impl tauri_specta::Event for SyncConnectivity {
    const NAME: &'static str = events::SYNC_CONNECTIVITY;
}

impl tauri_specta::Event for ServiceInstallPhase {
    const NAME: &'static str = events::SERVICE_INSTALL_PHASE;
}

impl tauri_specta::Event for ServiceInstallComplete {
    const NAME: &'static str = events::SERVICE_INSTALL_COMPLETE;
}

impl tauri_specta::Event for ServiceUpdateComplete {
    const NAME: &'static str = events::SERVICE_UPDATE_COMPLETE;
}

impl tauri_specta::Event for ServiceStatusChanged {
    const NAME: &'static str = events::SERVICE_STATUS_CHANGED;
}

impl tauri_specta::Event for ServiceDownloadProgress {
    const NAME: &'static str = events::SERVICE_DOWNLOAD_PROGRESS;
}

impl tauri_specta::Event for ProjectGenerationProgress {
    const NAME: &'static str = events::PROJECT_GENERATION_PROGRESS;
}

impl tauri_specta::Event for ProjectGenerationLog {
    const NAME: &'static str = events::PROJECT_GENERATION_LOG;
}

impl tauri_specta::Event for ProjectGenerationState {
    const NAME: &'static str = events::PROJECT_GENERATION_STATE;
}

impl tauri_specta::Event for ProvisioningProgress {
    const NAME: &'static str = events::PROVISIONING_PROGRESS;
}

impl tauri_specta::Event for ProvisioningLog {
    const NAME: &'static str = events::PROVISIONING_LOG;
}
