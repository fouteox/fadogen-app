use super::*;

impl Rollout<'_> {
    pub(super) async fn check_serving(&self, rollout_failure: &mut Option<ServiceError>) {
        let state = self.state;
        let resolved = self.resolved;
        let needing = self.needing;
        let boot_pending = self.boot_pending;
        let unit_paths = self.unit_paths;

        // Every switched-on pod the pass leaves running must
        // serve, and must not serve members that are still owed
        // their data: a pod whose service alone came back, or a
        // copy a killed VM interrupted, would otherwise pass for
        // a clean launch (issues #361, #362 and #363). A pod
        // blocked or not fully deposited already reported why.
        // A pod no gesture of this pass drove and found serving
        // is reconciled: a pod failure recorded before this
        // pass, its serving check among them, is repaired, and
        // keeping it would hold the banner over a clean pass. A
        // driven pod's own loop decided its record.
        let driven: HashSet<&str> = needing
            .iter()
            .map(|pod| pod.slug.as_str())
            .chain(boot_pending.keys().map(String::as_str))
            .collect();
        let handles = mode::manager::ModeHandles {
            podman: &state.podman,
            unit_paths,
            pool: &state.db,
            emitter: &state.emitter,
            mode_switch_lock: &state.mode_switch_lock,
            platform: mode::Platform::current(),
        };
        for pod in resolved.iter().filter(|pod| {
            pod.enabled
                && !self.deposit.ghost_blocked.contains(&pod.slug)
                && !self.deposit.stale_blocked.contains(&pod.slug)
        }) {
            let fully_deposited = self.deposit.complete(pod);
            if !fully_deposited {
                continue;
            }
            match mode::serving::settle_at_launch(&handles, pod).await {
                Ok(serving) => {
                    if serving && !driven.contains(pod.slug.as_str()) {
                        state
                            .clear_project_error_scoped(
                                &pod.project_id,
                                crate::state::ProjectErrorScope::PodReconciliation,
                            )
                            .await;
                    }
                }
                Err(e) => {
                    error!("[Startup] Pod {} not settled: {e}", pod.slug);
                    let summary = format!("pod {} is not serving: {e}", pod.slug);
                    let error: AppError = e.into();
                    state
                        .record_project_reconciliation_error(&pod.project_id, &error)
                        .await;
                    rollout_failure.get_or_insert(ServiceError::InitFailed(summary));
                }
            }
        }
    }
}
