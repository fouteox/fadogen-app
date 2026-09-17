//! Typed event payload structs shared across the app.
//!
//! Each struct represents an event payload emitted via the abstract `EventEmit`
//! trait, so this module carries no Tauri dependency. The Tauri-specific
//! `tauri_specta::Event` bindings that link each struct to its event-name
//! constant live in the app layer (`app::events`).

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
// Mode events
// =============================================================================

/// A transition of the default Machine driven by a reconciliation (switch or
/// startup), so the dashboard can show the progress while it lasts.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MachineStateChanged {
    pub state: crate::domain::services::mode::machine::MachineState,
}

/// One pinned image a pre-pull batch is about to fetch (ADR 0015), so the
/// dashboard can show which image is coming and how far the batch is.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImagePullProgress {
    /// Identity of the batch (see [`ImagePullComplete::batch`]).
    pub batch: u32,
    /// Full image reference (`repository:tag`).
    pub reference: String,
    /// 1-based position of this image among the missing ones.
    pub index: u32,
    /// How many images the batch pulls in total.
    pub total: u32,
}

/// What a data copy is doing right now (ADR 0025). A logical dump does not
/// announce its size, so the copy names its phase instead of counting
/// bytes.
#[derive(Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DataCopyPhase {
    /// The target is being dumped to the app's data directory.
    SavingTarget,
    /// The source is being read into the emptied target.
    Copying,
    /// The copy failed and the target is going back to its backup.
    RestoringTarget,
}

/// One phase of one project's data copy.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DataCopyProgress {
    /// The project whose data is travelling: the switch is per project, and
    /// so is what the page shows.
    pub project_id: String,
    pub phase: DataCopyPhase,
}

/// What became of a project's data at its switch.
#[derive(Clone, Copy, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DataCopyOutcome {
    /// The data crossed.
    Copied,
    /// Nothing crossed, and nothing was wrong: the project has no database,
    /// its engine is not driven yet, or it has no native instance the copy
    /// could reach (ADR 0025). Its rows stayed where they were.
    Skipped,
    /// The copy failed; the error travels on its own, with the target back
    /// on its backup.
    Failed,
}

/// End of a data copy, whatever became of it, so the page stops showing a
/// phase that is over and can say what happened.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DataCopyComplete {
    pub project_id: String,
    pub outcome: DataCopyOutcome,
}

/// End of a pre-pull batch, successful or not, so the dashboard clears the
/// progress display. Only emitted when the batch actually pulled something.
#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImagePullComplete {
    /// Identity of the batch being closed: two batches can overlap (the
    /// deferred startup pull runs outside the mode switch lock, a switch
    /// can start its own), and the completion of one must not clear the
    /// progress display of the other. `0` is the neutral sentinel of a
    /// re-published completion: it refreshes the listeners without
    /// claiming any live batch.
    pub batch: u32,
}

// =============================================================================
// Signal events (no payload)
// =============================================================================

#[derive(Clone, Serialize, specta::Type)]
pub struct PersonalBlobUpdated;

#[derive(Clone, Serialize, specta::Type)]
pub struct ServicesReady;

#[derive(Clone, Serialize, specta::Type)]
pub struct MetadataLoaded;

/// An installed Node.js or package-manager version appeared or disappeared
/// in vp's data directory.
#[derive(Clone, Serialize, specta::Type)]
pub struct VpEnvChanged;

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

/// Emits a `service:install-complete` event.
///
/// Signals that a service is fully installed, registered, and in its final
/// running state. Emitted by orchestrators once all install work is done — not
/// by the download pipeline, which has no knowledge of registration or startup.
pub fn emit_install_complete(emitter: &EventEmitter, service_id: &str) {
    emitter.emit_serialized(
        events::SERVICE_INSTALL_COMPLETE,
        &ServiceInstallComplete {
            service_id: service_id.to_string(),
        },
    );
}

/// Emits a `service:update-complete` event once an update is fully applied.
pub fn emit_update_complete(emitter: &EventEmitter, service_id: &str) {
    emitter.emit_serialized(
        events::SERVICE_UPDATE_COMPLETE,
        &ServiceUpdateComplete {
            service_id: service_id.to_string(),
        },
    );
}

#[derive(Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceStatusChanged {
    pub service_id: String,
    pub status: ServiceStatus,
}
