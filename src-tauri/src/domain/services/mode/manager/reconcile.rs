use super::*;

pub(super) async fn members(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &projects::ProjectPod,
    entering_container: bool,
    first_failure: &mut Option<ServiceError>,
) {
    let &ModeHandles {
        podman, unit_paths, ..
    } = handles;
    let incomplete = |e: ServiceError| {
        log::warn!(
            "[Mode] Reconciliation of {} did not complete: {e}",
            pod.slug
        );
        ServiceError::InitFailed(format!(
            "the reconciliation of {} did not complete: {e}",
            pod.slug
        ))
    };
    match super::super::database::reconcile_identity(podman, &unit_paths.reference_dir, pod).await {
        Ok(identity) => {
            // The member is active and its identity reconciled:
            // the project's data can now follow it (ADR 0025),
            // before the other members, whose failure must not
            // hold the copy back (issue #496). A pod switched
            // off has no member to copy into, and keeps what it
            // is owed until the gesture that switches it on.
            if pod.enabled {
                match data_copy::copy_into_member(handles, pod, unit_paths, entering_container)
                    .await
                {
                    // The schema dump follows the copy, which
                    // empties and refills the member (issue
                    // #153). A copy that failed is retried by the
                    // next gesture, and the load with it.
                    Ok(()) => {
                        if let Err(e) = schema_dump::load_into_member(podman, pod).await {
                            // Its detail is a fixed phase, never
                            // what a client said.
                            log::warn!("[Mode] {e}");
                            first_failure.get_or_insert(e);
                        }
                    }
                    Err(e) => {
                        log::warn!("[Mode] The data of {} was not copied: {e}", pod.slug);
                        first_failure.get_or_insert(e);
                    }
                }
            }
            if identity == super::super::database::Identity::Reconciled
                && let Err(e) =
                    super::super::database::finish_members(podman, &unit_paths.reference_dir, pod)
                        .await
            {
                first_failure.get_or_insert(incomplete(e));
            }
        }
        Err(e) => {
            first_failure.get_or_insert(incomplete(e));
        }
    }
}
