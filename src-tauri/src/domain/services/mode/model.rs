//! Mode models.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::domain::services::error::Result;
use crate::domain::services::mode::engine::PodmanStatus;
use crate::domain::services::mode::machine::MachineState;
use crate::domain::services::mode::native_plan::{NativeBuilds, SharedUse};
use crate::domain::services::mode::projects::ProjectPod;
use crate::domain::services::mode::units::UnitStatus;

/// Something about the host that leaves the Container mode working but
/// degraded, shown by the mode status until the host changes. Only a host
/// that runs the Engine itself ever carries one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum HostWarning {
    /// The user's linger is not known to be on: it reads as missing and the
    /// app could not turn it on, or it could not be read at all. The pods
    /// then stop when the user logs out and only come back at the next
    /// login.
    LingerDisabled {
        /// The command that turns the linger on with the rights the app
        /// does not have, ready to paste in a terminal.
        command: String,
        /// What the command that failed said, trimmed. Nothing is assumed
        /// about its wording.
        stderr: String,
    },
    /// The system `network-online.target` is not active: the wait service
    /// every generated service orders itself after loops on it for 90 s, so
    /// every pod starts 90 s late until something pulls the target in.
    NetworkOnlineInactive {
        /// The commands that pull the target in with the rights the app
        /// does not have, one per line, ready to paste in a terminal.
        command: String,
        /// What `systemctl is-active` answered, trimmed.
        state: String,
    },
    /// The default Machine, a WSL one the app did not create, runs without
    /// user-mode networking: no address reaches the host loopback from it,
    /// so no pod joins the shared native services. The app never changes
    /// the mode itself, which takes a stopped Machine (ADR 0025).
    UserModeNetworkingOff {
        /// The commands that turn the mode on, one per line, ready to paste
        /// in a terminal. The first one stops every container of the Machine.
        command: String,
    },
    /// The Windows drives reach the WSL Machine over 9p, the default of
    /// WSL: every page and every PHP command of a pod reads its project
    /// several times slower than over virtiofs. The app never writes the
    /// setting that changes it nor shuts WSL down to apply it (ADR 0014,
    /// amendment of 2026-12-08).
    DrivesOver9p {
        /// The file of the user the setting goes in, as Windows names it.
        file: String,
        /// The lines that serve the drives over virtiofs, under their
        /// section.
        setting: String,
        /// The commands that apply the setting, one per line, ready to
        /// paste in a terminal. The first one stops every WSL distribution
        /// of the user.
        command: String,
    },
}

/// Complete status information for the frontend.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ModeStatus {
    /// Whether at least one project runs in Container mode (ADR 0025).
    /// There is no global mode any more: this is what decides that the
    /// Machine is worth driving and that the Units section exists at all.
    pub has_container_projects: bool,
    /// State of the Engine and whether it makes the Container mode available.
    pub podman: PodmanStatus,
    /// Whether the Engine lives in a Machine on this host. `false` on a host
    /// that runs the Engine itself: there is no Machine state to show.
    pub has_machine: bool,
    /// State of the default Machine. `None` when it could not be observed,
    /// the Engine being unavailable or the list itself failing, and on a
    /// host that has none.
    pub machine: Option<MachineState>,
    /// What degrades the Container mode on this host, filled by the
    /// application layer from its state: the checks behind it run where the
    /// Engine is made ready and at launch, never at every poll.
    pub host_warnings: Vec<HostWarning>,
    /// State of Fadogen's Units, observed only with a container project on a
    /// ready host, a running Machine or a host that needs none, `None`
    /// otherwise.
    pub units: Option<Vec<UnitStatus>>,
    /// Whether the Proxy local is running.
    pub caddy_running: bool,
    /// Failure of the deferred startup reconciliation, the image pre-pull
    /// or the Unit rollout that follows it, filled by the application
    /// layer from its state (the domain observer knows nothing about it):
    /// that path has no caller to surface it to, and the dashboard must
    /// say the release reconciliation is still pending. Serialized
    /// `AppError` for i18n, like the service startup errors.
    #[specta(type = Option<crate::error::AppError>)]
    pub startup_reconciliation_error: Option<serde_json::Value>,
    /// The pinned image currently being pre-pulled, mirrored from the live
    /// events into the application state: a pull can start before the
    /// frontend mounts its event listeners (Tauri events are not
    /// replayed), and the polled status lets it catch up.
    #[specta(type = Option<crate::shared::events::ImagePullProgress>)]
    pub image_pull_progress: Option<serde_json::Value>,
}

/// Host-side directories the Unit deposit needs: where the reference copies
/// of the deposited Units are kept, and the per-version native PHP settings
/// the pod resolution reads.
pub struct UnitPaths {
    pub reference_dir: PathBuf,
    /// Where a data copy keeps the target's backup for the length of a
    /// switch (ADR 0025): under the app's data directory, beside nothing
    /// else, and emptied of a member's file as soon as its copy lands.
    pub data_backup_dir: PathBuf,
    /// Root of the per-version native PHP settings (`infra::paths::
    /// php_settings_root`): the pod resolution derives the containers'
    /// `PHP_*` variables from the php.ini found there (issue #56).
    pub php_settings_root: PathBuf,
}

/// The side effects a per-project switch drives outside the Machine, behind
/// a seam so the gesture sequence can be tested against the scripted Podman.
/// The application layer implements it on its state.
pub trait ProjectSwitchSteps {
    /// Makes the Engine and the default Machine ready for a project moving
    /// into the Container mode: the detection and the Machine reconciliation
    /// the global switch used to run once, now driven on demand by the first
    /// project that needs them (ADR 0025). A failure refuses the gesture
    /// while the project still runs natively. Never called for a project
    /// going the other way, so an app with no container project never
    /// touches the Machine.
    async fn ensure_container_runtime(&mut self) -> Result<()>;

    /// Enters the project's own gate, always before the mode switch lock:
    /// the way back holds it over the copy of the project's data, which runs
    /// outside that lock, so no other gesture on this project touches its
    /// pod or its members meanwhile. `None` for a gesture that holds it
    /// already.
    async fn enter_project(&mut self) -> Option<tokio::sync::OwnedMutexGuard<()>> {
        None
    }

    /// Probes that a container can really write through the shared mount at
    /// the project's path (ADR 0014); a failure refuses the gesture.
    async fn probe_project_write(&mut self, pod: &ProjectPod) -> Result<()>;

    /// Stops the project's tunnel before it enters the Container mode: the
    /// tunnel Caddyfile is built for PHP-FPM only, so it cannot serve a
    /// project that runs in a pod.
    async fn stop_project_tunnel(&mut self);

    /// Stops the project's native Octane server before it enters the
    /// Container mode, where its pod serves it (ADR 0028): the switch never
    /// leaves two servers running for one project. Stopping nothing is
    /// nothing.
    async fn stop_native_octane(&mut self) {}

    /// Starts the project's native Octane server once it is back in the
    /// Native mode with Octane on, its pod stopped, before the Proxy local
    /// renders the project to it (ADR 0028). A server that does not start
    /// leaves Octane off, so the Proxy local renders the project to its
    /// PHP-FPM instead of a port nothing serves, and its failure is the
    /// gesture's.
    async fn start_native_octane(&mut self) -> Result<()> {
        Ok(())
    }

    /// Starts the PHP-FPM of `php_version` when it is not running: the Proxy
    /// local renders a native project to it. No FPM ever stops for a mode
    /// (ADR 0025), so this only ever adds one.
    async fn ensure_project_fpm(&mut self, php_version: &str) -> Result<()>;

    /// Re-reconciles the project's Caddyfile from its mode and its deposited
    /// desired state, and reloads the Proxy local: a native project renders
    /// to the PHP-FPM of its version, a switched-on container project to its
    /// pod's published port, and a switched-off one falls back to the 404
    /// page instead of proxying into the void (ADR 0025).
    async fn apply_project_proxy(&mut self) -> Result<()>;

    /// Purges the caches the project's framework compiled with absolute
    /// paths, under `project_root` on the host: the switch calls it only
    /// where the Machine names the tree otherwise (ADR 0014). A failure
    /// stops the switch before the arriving side serves the project.
    async fn purge_path_caches(&mut self, project_root: &Path) -> Result<()> {
        super::path_caches::purge(project_root)
    }

    /// The native builds this platform serves for the shared services
    /// `asked` names, which decide whether a pod carries them as members
    /// (ADR 0025). The application layer answers from the one read behind
    /// the plan of a way back and the creation form. An answer it cannot
    /// get is an open question, reported as served like there.
    async fn native_builds(&mut self, _asked: SharedUse) -> NativeBuilds {
        NativeBuilds::all_served()
    }

    /// The gesture's ghost guard ran the GLOBAL orphan sweep and it
    /// succeeded: every pending tombstone was consumed, so a stale
    /// Cleanup-owned reconciliation error is resolved, the application
    /// layer clears it here, or the dashboard would keep reporting a
    /// cleanup that already completed (review of PR #63).
    async fn orphan_sweep_completed(&mut self) {}

    /// Checks that the pod the gesture has just started serves: every
    /// member and the shared network active, each data member answering
    /// (issues #361 and #362). A failure fails the gesture like a start
    /// that did not land.
    async fn verify_serving(
        &mut self,
        podman: &impl crate::infra::podman::PodmanPort,
        pod: &ProjectPod,
    ) -> Result<()> {
        super::serving::verify(podman, pod).await
    }
}
