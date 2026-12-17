//! Repair incomplete Quadlet deposits during startup and project switches.

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::model::Unit;
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::PodmanPort;

use super::model::UnitPaths;
use super::projects::ProjectPod;
use super::units;

impl ProjectPod {
    /// A broken deposit boundary leaves every unit unverified. A completed
    /// batch reports failures by file name across all projects and the network.
    pub(crate) fn unverified_units(
        &self,
        failed: Option<&std::collections::HashSet<String>>,
    ) -> Vec<Unit> {
        let mut units = self.units();
        if let Some(failed) = failed {
            units.retain(|unit| failed.contains(&unit.file_name()));
        }
        units
    }
}

/// Repairs the Unit files of a pod whose rendering did not verifiably land
/// under the current gesture: each one is re-pinned to its surviving host
/// copy (the recorded state wins), or removed from the Machine when no copy
/// exists, a failed first deposit must not leave an untracked runnable
/// Quadlet behind, invisible to the stop inventory, the stale-member
/// removal and the orphan sweep (review of PR #63). Every file is
/// attempted; the first failure surfaces.
pub(crate) async fn repair_unrecorded_units(
    podman: &impl PodmanPort,
    unit_paths: &UnitPaths,
    failed_units: &[Unit],
) -> Result<()> {
    let mut first_failure: Option<ServiceError> = None;
    let mut to_remove: Vec<Unit> = Vec::new();
    for unit in failed_units {
        let file_name = unit.file_name();
        match std::fs::read_to_string(unit_paths.reference_dir.join(&file_name)) {
            Ok(surviving_copy) => {
                if let Err(failure) = units::redeposit_raw_file(
                    podman,
                    &file_name,
                    &surviving_copy,
                    &unit_paths.reference_dir,
                )
                .await
                {
                    first_failure.get_or_insert(failure);
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => to_remove.push(unit.clone()),
            Err(e) => {
                first_failure.get_or_insert(ServiceError::InitFailed(format!(
                    "unreadable pod reference copy {file_name}: {e}"
                )));
            }
        }
    }
    if !to_remove.is_empty()
        && let Err(failure) =
            units::remove_units(podman, &to_remove, &unit_paths.reference_dir).await
    {
        first_failure.get_or_insert(failure);
    }
    first_failure.map_or(Ok(()), Err)
}
