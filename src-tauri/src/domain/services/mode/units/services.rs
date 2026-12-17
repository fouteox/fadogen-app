use super::*;

/// Whether `service` has run at all since the Machine booted: systemd
/// keeps an InvocationID from the moment a unit first starts, so an
/// `inactive` service WITH one was deliberately stopped, never to be
/// revived by a launch, while one WITHOUT never participated in the boot
/// and the ADR 0017 boot exception may start it (review of PR #63).
pub async fn service_ran_since_boot(podman: &impl PodmanPort, service: &str) -> Result<bool> {
    match podman
        .systemctl_user(&["show", "-p", "InvocationID", "--value", service])
        .await
    {
        Ok(output) if output.success() => Ok(!output.stdout.trim().is_empty()),
        Ok(output) => Err(ServiceError::MachineUnavailable(format!(
            "`systemctl --user show` failed: {}",
            output.stderr.trim()
        ))),
        Err(e) => Err(machine::unavailable(e)),
    }
}

/// Explicitly starts `services`, one grouped `systemctl --user start`.
///
/// Beyond the standalone containers the deposit owns, the switch to the
/// Container mode drives this for the project pods whose desired state is
/// on: a daemon-reload never starts anything, and the switch is a user
/// gesture, the "the app never starts a pod by itself" invariant only
/// covers the app launch, where systemd alone decides (ADR 0017).
///
/// Every start is attempted; the first failure comes back as
/// [`ServiceError::UnitFailed`]. Only a broken boundary aborts.
pub async fn start_services(podman: &impl PodmanPort, services: &[String]) -> Result<()> {
    drive_services(podman, "start", services).await
}

/// Explicitly restarts `services`, one grouped `systemctl --user restart`:
/// the reconciliation gesture for a pod running on an outdated deposited
/// configuration, a `start` on an active service reloads nothing.
pub async fn restart_services(podman: &impl PodmanPort, services: &[String]) -> Result<()> {
    drive_services(podman, "restart", services).await
}

/// Restarts `services` only where they are still running (`systemctl
/// try-restart`, a no-op on a stopped service): the reconciliation gesture
/// for a pod whose desired state is off but that was observed active, the
/// observation is a snapshot, and a pod that stopped in the meantime (the
/// image pre-pull can sit in between) must not be revived against its
/// desired state. systemd itself checks activity at the moment of the
/// gesture.
pub async fn try_restart_services(podman: &impl PodmanPort, services: &[String]) -> Result<()> {
    drive_services(podman, "try-restart", services).await
}

/// [`drive_services_attributed`] collapsed to its first failure.
async fn drive_services(podman: &impl PodmanPort, verb: &str, services: &[String]) -> Result<()> {
    let outcomes = drive_services_attributed(podman, verb, services).await?;
    outcomes
        .into_iter()
        .find_map(Result::err)
        .map_or(Ok(()), Err)
}

/// One grouped `systemctl --user <verb>` over `services` (issue #58): a
/// bounded round-trip count instead of one `podman machine ssh` each. The
/// grouped exit code only says whether everything succeeded, so a failure
/// is attributed per service afterwards, and durable state must never
/// advance on an unconfirmed item:
///
/// - `start` is attributed by one grouped `is-active` probe: active IS the
///   goal state, and `start` reloads no configuration, so an active answer
///   fully confirms the service. An unattributable answer (a probe that
///   did not run, or the wrong line count) confirms nothing, every
///   service reads failed.
/// - `restart` and `try-restart` recycle onto a NEW configuration, and an
///   active answer cannot tell a completed recycle from a canceled job
///   that left the old container running: each service is re-driven alone
///   instead, its own exit code authoritative, the same per-item fallback
///   the grouped write probe uses. A service whose grouped job already
///   completed is recycled once more, a redundant but correct gesture on
///   this failure path.
///
/// A single-service failure needs neither: the exit already names the
/// culprit. Only a broken boundary aborts as an `Err`.
pub(super) async fn drive_services_attributed(
    podman: &impl PodmanPort,
    verb: &str,
    services: &[String],
) -> Result<Vec<Result<()>>> {
    drive_services_chunked(podman, verb, services, SYSTEMCTL_RUN_LIMIT).await
}

/// Upper bound of services per grouped `systemctl` invocation: the whole
/// word list travels through the local `podman machine ssh` process argv,
/// and an unbounded list could hit the platform's exec argument limit
/// before systemctl runs (Codex review of PR #66). 64 services keep the
/// argv in the kilobytes while one invocation still covers every
/// realistic installation.
const SYSTEMCTL_RUN_LIMIT: usize = 64;

/// Limit-parametrized core of [`drive_services_attributed`], so tests can
/// exercise the chunking without 64 services. Outcomes come back in
/// argument order across chunks.
pub(super) async fn drive_services_chunked(
    podman: &impl PodmanPort,
    verb: &str,
    services: &[String],
    run_limit: usize,
) -> Result<Vec<Result<()>>> {
    let mut outcomes = Vec::with_capacity(services.len());
    for chunk in services.chunks(run_limit.max(1)) {
        outcomes.extend(drive_chunk_attributed(podman, verb, chunk).await?);
    }
    Ok(outcomes)
}

/// One grouped `systemctl --user <verb>` over a single bounded chunk, with
/// the per-service attribution described on [`drive_services_attributed`].
async fn drive_chunk_attributed(
    podman: &impl PodmanPort,
    verb: &str,
    services: &[String],
) -> Result<Vec<Result<()>>> {
    if services.is_empty() {
        return Ok(Vec::new());
    }
    let mut args = vec![verb];
    args.extend(services.iter().map(String::as_str));
    let detail = match podman.systemctl_user(&args).await {
        Ok(output) if output.success() => return Ok(services.iter().map(|_| Ok(())).collect()),
        Ok(output) => output.stderr.trim().to_string(),
        Err(e) => return Err(machine::unavailable(e)),
    };
    log::error!("[Units] {} failed to {verb}: {detail}", services.join(", "));
    let failed = |service: &String| {
        Err(ServiceError::UnitFailed {
            name: service.clone(),
            detail: detail.clone(),
        })
    };
    if let [service] = services {
        return Ok(vec![failed(service)]);
    }
    if verb != "start" {
        let mut outcomes = Vec::with_capacity(services.len());
        for service in services {
            match podman.systemctl_user(&[verb, service]).await {
                Ok(output) if output.success() => outcomes.push(Ok(())),
                Ok(output) => {
                    let detail = output.stderr.trim().to_string();
                    log::error!("[Units] {service} failed to {verb}: {detail}");
                    outcomes.push(Err(ServiceError::UnitFailed {
                        name: service.clone(),
                        detail,
                    }));
                }
                Err(e) => return Err(machine::unavailable(e)),
            }
        }
        return Ok(outcomes);
    }
    let mut probe = vec!["is-active"];
    probe.extend(services.iter().map(String::as_str));
    let states: Vec<String> = match podman.systemctl_user(&probe).await {
        Ok(output) => output.stdout.lines().map(str::to_string).collect(),
        Err(e) => return Err(machine::unavailable(e)),
    };
    if states.len() != services.len() {
        return Ok(services.iter().map(failed).collect());
    }
    Ok(services
        .iter()
        .zip(states)
        .map(|(service, state)| {
            if state == "active" {
                Ok(())
            } else {
                failed(service)
            }
        })
        .collect())
}
