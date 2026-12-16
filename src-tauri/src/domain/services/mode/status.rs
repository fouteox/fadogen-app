//! Read-only observations for the dashboard and the unit log allowlist.

use sqlx::SqlitePool;
use tokio::sync::RwLock;

use crate::domain::services::caddy::RunningCaddy;
use crate::domain::services::error::Result;
use crate::infra::podman::{Channel, PodmanPort};

use super::engine::{self, Platform};
use super::machine::{self, HostState};
use super::model::{ModeStatus, UnitPaths};
use super::{projects, units};

/// Gets the complete mode status for the frontend.
pub async fn get_mode_status(
    podman: &impl PodmanPort,
    platform: Platform,
    unit_paths: Option<&UnitPaths>,
    caddy_running: &RwLock<Option<RunningCaddy>>,
    pool: &SqlitePool,
) -> ModeStatus {
    // The gate every Machine-facing observation hangs on, now that no
    // global mode exists (ADR 0025). An unreadable listing reads as "no
    // container project": the Engine, Machine and Caddy states below do not
    // depend on it, and probing the Machine on a guess would cost an ssh
    // round trip for an app that may own no pod at all.
    let has_container_projects =
        match crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone())
            .has_container_projects()
            .await
        {
            Ok(any) => any,
            Err(e) => {
                log::warn!("[Mode] Container projects not listed, none assumed: {e}");
                false
            }
        };
    let caddy_running = caddy_running.read().await.is_some();

    let podman_status = engine::detect(podman, platform).await;
    // The host is only worth observing when the Engine makes the Container
    // mode available; a failed observation degrades to "unknown", it does not
    // fail the whole status. A host without a Machine is read off the
    // channel alone, with no command at all.
    let host = if podman_status.unavailable_reason.is_none() {
        match machine::observe_host(podman).await {
            Ok(host) => Some(host),
            Err(e) => {
                log::warn!("[Mode] Machine observation failed: {e}");
                None
            }
        }
    } else {
        None
    };

    // The Units only run for a container project on a ready host, a running
    // Machine or a host that needs none; anywhere else the probe would only
    // add noise and latency.
    // Unresolvable host paths (`None`) degrade the same way: the rest of the
    // status does not depend on them. Unreadable reference copies degrade to
    // the static catalog: the project pods vanish from the panel, the rest
    // stays.
    let units = match unit_paths {
        Some(paths) if has_container_projects && host.is_some_and(HostState::ready) => {
            let observed = observable_units(paths, podman.channel()).unwrap_or_else(|e| {
                log::warn!(
                    "[Mode] Deposited project Units unreadable, observing the catalog alone: {e}"
                );
                units::catalog_observables(podman.channel())
            });
            match units::observe_units(podman, &observed).await {
                Ok(list) => Some(list),
                Err(e) => {
                    log::warn!("[Mode] Unit observation failed: {e}");
                    None
                }
            }
        }
        _ => None,
    };

    ModeStatus {
        has_container_projects,
        podman: podman_status,
        has_machine: podman.channel() == Channel::Machine,
        machine: host.and_then(HostState::machine),
        host_warnings: Vec::new(),
        units,
        caddy_running,
        startup_reconciliation_error: None,
        image_pull_progress: None,
    }
}

/// Every service an observation panel shows and whose journal is readable:
/// the static catalog, which belongs to no project, then each project's pod
/// and members, carrying that project's identity. One list feeds the
/// dashboard, every project's panel and the log allowlist, so a Unit is
/// shown exactly where it belongs and its journal is reachable exactly when
/// it is observed.
///
/// Each entry carries whether it is MEANT to run, always for the catalog
/// and the `[Install]` presence of the deposited pod file for a project, so
/// a deliberately switched-off pod is painted as normal instead of failed
/// (review of PR #63). See [`projects::deposited_project_units`] for how
/// the reference copies alone answer all of this.
pub fn observable_units(
    unit_paths: &UnitPaths,
    channel: Channel,
) -> Result<Vec<units::ObservableUnit>> {
    let mut observable = units::catalog_observables(channel);
    observable.extend(projects::deposited_project_units(
        &unit_paths.reference_dir,
    )?);
    Ok(observable)
}
