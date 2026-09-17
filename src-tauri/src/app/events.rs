//! `tauri_specta::Event` implementations for the shared event payloads.
//!
//! The payload structs live in `shared::events` (consumed by the domain via the
//! abstract `EventEmit` trait). The Tauri-specific binding — linking each struct
//! to its event-name constant for type-safe `events.xxx.listen()` on the
//! TypeScript side — lives here in the app layer, so `shared` carries no Tauri
//! dependency. Each `NAME` points at the existing constant; zero string literals.

use crate::shared::constants::events;
use crate::shared::events::{
    AppFatalError, DataCopyComplete, DataCopyProgress, ImagePullComplete, ImagePullProgress,
    InviteJoinAccepted, InviteJoinRejected, InviteJoinRequest, InviteVerificationCode,
    MachineStateChanged, MetadataLoaded, PersonalBlobUpdated, ProjectCreated, ProjectDeleted,
    ProjectGenerationLog, ProjectGenerationProgress, ProjectGenerationState, ProjectUpdated,
    ProvisioningLog, ProvisioningProgress, ServiceDownloadProgress, ServiceInstallComplete,
    ServiceInstallPhase, ServiceStatusChanged, ServiceUpdateComplete, ServicesReady,
    SyncConnectivity, SyncReady, TeamBlobUpdated, TeamEvicted, TeamPeerConnected,
    TeamPeerDisconnected, TunnelStateChanged, VpEnvChanged,
};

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

impl tauri_specta::Event for MachineStateChanged {
    const NAME: &'static str = events::MACHINE_STATE_CHANGED;
}

impl tauri_specta::Event for ImagePullProgress {
    const NAME: &'static str = events::MODE_IMAGE_PULL_PROGRESS;
}

impl tauri_specta::Event for ImagePullComplete {
    const NAME: &'static str = events::MODE_IMAGE_PULL_COMPLETE;
}

impl tauri_specta::Event for DataCopyProgress {
    const NAME: &'static str = events::MODE_DATA_COPY_PROGRESS;
}

impl tauri_specta::Event for DataCopyComplete {
    const NAME: &'static str = events::MODE_DATA_COPY_COMPLETE;
}

impl tauri_specta::Event for ServicesReady {
    const NAME: &'static str = events::SERVICES_READY;
}

impl tauri_specta::Event for MetadataLoaded {
    const NAME: &'static str = events::METADATA_LOADED;
}

impl tauri_specta::Event for VpEnvChanged {
    const NAME: &'static str = events::VP_ENV_CHANGED;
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
