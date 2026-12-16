use super::*;

/// Host file recording the configuration a project's pod was last known to
/// run, or to be stopped, with: the applied marker. Deliberately separate
/// from the deposited reference copies: those advancing only means the
/// files landed and systemd re-read them, not that the running containers
/// reloaded them.
pub(super) fn applied_marker_path(reference_dir: &Path, slug: &str) -> PathBuf {
    reference_dir.join(format!("fadogen-{slug}.applied"))
}

/// The configuration text the applied marker records: every rendered Unit
/// of the pod, keyed by file name, then what the pod is initialized with
/// that no Unit renders. The bucket of a Garage member is one: a `.env`
/// that names another bucket changes no file, and a marker blind to it
/// would leave the project storing on a bucket nobody created. A pod
/// without that member records nothing more than its Units.
pub(super) fn pod_configuration(pod: &ProjectPod) -> String {
    let mut configuration: String = pod
        .units()
        .iter()
        .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
        .collect();
    if let Some(bucket) = pod
        .garage_member
        .as_ref()
        .and_then(|garage| garage.bucket.as_deref())
    {
        configuration.push_str(&format!("# garage bucket\n{bucket}\n"));
    }
    configuration
}

/// The pods that may still run on an outdated configuration: their applied
/// marker is absent or records another rendering. The caller restarts the
/// running ones, `systemctl start` on an active service reloads nothing,
/// and [`mark_applied`] is what ends the retry: an observation or restart
/// failure leaves the marker behind, so the next launch tries again.
pub fn pods_needing_reconciliation<'a>(
    pods: &'a [ProjectPod],
    reference_dir: &Path,
) -> Vec<&'a ProjectPod> {
    pods.iter()
        .filter(|pod| {
            std::fs::read_to_string(applied_marker_path(reference_dir, &pod.slug))
                .map_or(true, |marker| marker != pod_configuration(pod))
                || crate::domain::services::mode::database::needs_reconciliation(reference_dir, pod)
        })
        .collect()
}

/// What a launch drives on a pod needing reconciliation that its observed
/// state shows running or in flight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StaleGesture {
    /// A switched-on pod is plainly restarted: reviving a failed one is the
    /// point.
    Restart,
    /// The missing stop of a failed explicit OFF gesture: stopped, never
    /// recycled.
    Stop,
    /// A switched-off pod's activity was a snapshot: `try-restart` recycles
    /// it only if it still runs, never reviving it against its desired
    /// state.
    TryRestart,
}

impl StaleGesture {
    /// Drives this gesture on the service of `pod`.
    pub async fn drive(
        self,
        podman: &impl crate::infra::podman::PodmanPort,
        pod: &ProjectPod,
    ) -> Result<()> {
        let service = pod.pod_service();
        let services = std::slice::from_ref(&service);
        match self {
            Self::Restart => {
                crate::domain::services::mode::units::restart_services(podman, services).await
            }
            Self::Stop => {
                crate::domain::services::mode::units::stop_units_tolerant(
                    podman,
                    std::slice::from_ref(&pod.pod_unit()),
                )
                .await
            }
            Self::TryRestart => {
                crate::domain::services::mode::units::try_restart_services(podman, services).await
            }
        }
    }
}

/// The gesture a pod needing reconciliation gets from its observed systemd
/// state, `None` when it gets none. Anything but a dead state is running or
/// in flight: an `activating` cold boot may still finish from the old
/// generated definition, so it is recycled too. An enabled pod that FAILED
/// its systemd boot is restarted as well, the fresh deposit may be the fix,
/// and marking it applied without a restart would strand it down for good. A
/// stopped pod stays down: the app never starts a pod at launch (ADR 0017).
pub fn stale_gesture(pod: &ProjectPod, state: &str) -> Option<StaleGesture> {
    if state == "inactive" || (state == "failed" && !pod.enabled) {
        return None;
    }
    Some(if pod.enabled {
        StaleGesture::Restart
    } else if pod.replayed_off {
        StaleGesture::Stop
    } else {
        StaleGesture::TryRestart
    })
}

/// Records that no container of `pod` runs on an older configuration: its
/// start or restart succeeded after the deposit, or nothing runs at all (a
/// switched-off pod always starts from the deposited files).
pub fn mark_applied(reference_dir: &Path, pod: &ProjectPod) -> std::io::Result<()> {
    crate::domain::services::mode::units::write_atomically(
        &applied_marker_path(reference_dir, &pod.slug),
        &pod_configuration(pod),
    )
}

/// Whether an applied marker exists for `slug`, whatever it records: an
/// enabled pod observed inactive WITHOUT one has no successful gesture on
/// record, its start failed at a switch or a launch, and the startup may
/// retry it, where a pod stopped by hand keeps its marker (review of
/// PR #63).
/// Whether a prior gesture verifiably recorded this pod as applied: the
/// marker must be READABLE, an unreadable one is indeterminate, and
/// classifying it as a prior success would skip the failed-start fallback
/// and overwrite it as current without ever starting the pod (review of
/// PR #63).
pub fn has_applied_marker(reference_dir: &Path, slug: &str) -> std::io::Result<bool> {
    match std::fs::read_to_string(applied_marker_path(reference_dir, slug)) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Drops the applied marker of `slug`, so the next launch sees the pod as
/// pending reconciliation again: the invalidation a failed boot-time
/// gesture leaves behind, without it, a current marker would read as
/// applied while the enabled pod stays down for good (review of PR #63).
/// An absent marker is a no-op.
pub fn clear_applied_marker(reference_dir: &Path, slug: &str) -> std::io::Result<()> {
    match std::fs::remove_file(applied_marker_path(reference_dir, slug)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        // A marker that cannot be removed is OVERWRITTEN with a value no
        // rendering ever matches: a failed gesture returning with the
        // stale marker still current would exclude the pod from every
        // later launch's reconciliation for good, the in-memory error
        // dies with the process (review of PR #63).
        Err(remove_error) => {
            match std::fs::write(applied_marker_path(reference_dir, slug), "#stale") {
                Ok(()) => Ok(()),
                Err(_) => Err(remove_error),
            }
        }
    }
}

/// The previously deposited member Units the current resolution no longer
/// emits: for each pod, the catalog's stale complement filtered to the files
/// a past deposit actually wrote (the host reference copy is the record of
/// what was deposited, ADR 0017). The redeposit removes them so a service
/// dropped from the `.env`, or moved to another engine, cannot restart with
/// the pod.
pub fn stale_member_units(pods: &[ProjectPod], reference_dir: &Path) -> Vec<Unit> {
    pods.iter()
        .flat_map(|pod| catalog::project_stale_member_units(&pod.spec()))
        .filter(|unit| reference_dir.join(unit.file_name()).is_file())
        .collect()
}
