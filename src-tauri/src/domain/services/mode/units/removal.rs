use super::*;

/// Removes `units` from the Machine in the strict order the pod lifecycle
/// requires (validation #38): stop every service (reverse dependency order),
/// then remove the deposited files, then one `daemon-reload`. A failing step
/// aborts the sequence, so no file is ever deleted while its service may
/// still run, a file removed first leaves a running `not-found` service
/// whose stop is incoherent. The reference copies are removed last.
///
/// The stop tolerates services systemd does not know (a recreated Machine,
/// a project whose Units were never deposited): there is nothing to stop,
/// which is exactly the state removal wants. Nothing is disabled here: the
/// desired state is the `[Install]` section of the deposited file, and the
/// Quadlet generator drops its `wants` link once the file is gone.
pub async fn remove_units(
    podman: &impl PodmanPort,
    units: &[Unit],
    reference_dir: &Path,
) -> Result<()> {
    let services: Vec<String> = units.iter().rev().map(Quadlet::service_name).collect();
    let files: Vec<String> = units.iter().map(Quadlet::file_name).collect();
    remove_deposited(podman, &services, &files, reference_dir).await
}

/// Removes the Units a past release deposited and this one no longer
/// delivers ([`catalog::RETIRED_UNITS`]), in the same order. Answers
/// whether any was there: their containers held host ports, and a caller
/// that was refused those ports before this ran can retry now.
///
/// Only the ones whose reference copy still stands are touched: the copy
/// only ever advances after a confirmed remote write, so its absence means
/// this Machine never held the Unit, a fresh install, a developer who
/// never entered the Container mode, and the reconciliation drives nothing
/// there, launch after launch. A Machine recreated since keeps the copy
/// without the file: the stop tolerates a service systemd does not know and
/// `rm -f` tolerates the missing file, which leaves exactly the intended
/// state.
pub async fn remove_retired_units(podman: &impl PodmanPort, reference_dir: &Path) -> Result<bool> {
    let deposited: Vec<&catalog::RetiredUnit> = catalog::RETIRED_UNITS
        .iter()
        .filter(|unit| reference_dir.join(unit.file_name).is_file())
        .collect();
    if deposited.is_empty() {
        return Ok(false);
    }
    let services: Vec<String> = deposited
        .iter()
        .rev()
        .map(|unit| unit.service_name.to_string())
        .collect();
    let files: Vec<String> = deposited
        .iter()
        .map(|unit| unit.file_name.to_string())
        .collect();
    remove_deposited(podman, &services, &files, reference_dir).await?;
    Ok(true)
}

/// What [`remove_diverging_network`] leaves its caller to finish.
#[derive(Debug, Default)]
pub struct NetworkReconciliation {
    /// The pod services this pass took down, or may have: each is owed a
    /// start once the deposit has run, failure or not, or it would stay
    /// down for a reason the user never chose.
    pub pods_to_start: Vec<String>,
    /// Why the network still holds its old options, when it does.
    pub failure: Option<ServiceError>,
}

/// Reconciles the options of the Podman network behind `network` with its
/// rendering.
///
/// The generated service of a `.network` creates with `--ignore` and never
/// removes, so a network that exists keeps the options it was created with
/// whatever the deposited file says. A network whose options differ from
/// the rendered ones is removed here, and the generated service creates it
/// again from the deposited file when the first pod that requires it
/// starts. The caller deposits that file first: removing the network under
/// the old file would only have it created again as it was.
pub(super) async fn remove_diverging_network(
    podman: &impl PodmanPort,
    network: &NetworkUnit,
    pod_services: &[String],
) -> NetworkReconciliation {
    let mut outcome = NetworkReconciliation::default();
    if let Err(failure) =
        drive_network_removal(podman, network, pod_services, &mut outcome.pods_to_start).await
    {
        outcome.failure = Some(failure);
    }
    outcome
}

/// Reconciles the options of the shared network the pods join over the
/// channel of `podman` ([`remove_diverging_network`]). Where the pods join
/// none, nothing is driven: no pod of Fadogen needs a `fadogen` network
/// there, and one the user holds is theirs.
pub async fn reconcile_shared_network(
    podman: &impl PodmanPort,
    pod_services: &[String],
) -> NetworkReconciliation {
    match shared_network(podman.channel()) {
        Some(network) => remove_diverging_network(podman, &network, pod_services).await,
        None => NetworkReconciliation::default(),
    }
}

/// The sequence behind [`remove_diverging_network`]. `stopped` is filled
/// before the stop is driven, so a failure past that point still reports
/// the pods it may have taken down.
async fn drive_network_removal(
    podman: &impl PodmanPort,
    network: &NetworkUnit,
    pod_services: &[String],
    stopped: &mut Vec<String>,
) -> Result<()> {
    let name = network.network_name.as_deref().unwrap_or(&network.name);
    let Some(observed) = podman
        .network_options(name)
        .await
        .map_err(machine::unavailable)?
    else {
        return Ok(());
    };
    if !network_options_diverge(&network.options, &observed) {
        return Ok(());
    }
    log::info!("[Units] Network {name} holds other options than its rendering: removing it");

    // A pod that is running or in flight holds the network, and is the
    // only kind this pass stops: a dead one has nothing attached.
    if !pod_services.is_empty() {
        let states = observe_service_states(podman, pod_services)
            .await
            .map_err(machine::unavailable)?;
        stopped.extend(
            pod_services
                .iter()
                .zip(states)
                .filter(|(_, state)| state != "inactive" && state != "failed")
                .map(|(service, _)| service.clone()),
        );
    }

    // Pods first, then the service of the network, whose stop would
    // otherwise take them down through `Requires=` (ADR 0013). A Machine
    // that lost the file does not know the service, which is no refusal.
    let mut stop_order = stopped.clone();
    stop_order.push(network.service_name());
    stop_service_names(podman, &stop_order, StopTolerance::AcceptNotLoaded).await?;

    // Never forced: a container of the user's own still attached refuses
    // the removal, and the refusal surfaces.
    require_success(
        "podman network rm",
        podman.ssh(&["podman", "network", "rm", name], None).await,
    )?;
    Ok(())
}

/// Whether a network observed with `observed` options lacks one of the
/// `rendered` ones. An option Podman holds beyond the rendered ones is not
/// a divergence.
fn network_options_diverge(
    rendered: &[(String, String)],
    observed: &std::collections::BTreeMap<String, String>,
) -> bool {
    rendered
        .iter()
        .any(|(key, value)| observed.get(key) != Some(value))
}

/// The removal sequence itself: `services` in stop order, `files` as their
/// Quadlet names. Empty input drives nothing.
async fn remove_deposited(
    podman: &impl PodmanPort,
    services: &[String],
    files: &[String],
    reference_dir: &Path,
) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    stop_service_names(podman, services, StopTolerance::AcceptNotLoaded).await?;

    let targets: Vec<String> = files
        .iter()
        .map(|file| quadlet_target(podman.channel(), file))
        .collect();
    let mut command = vec!["rm", "-f"];
    command.extend(targets.iter().map(String::as_str));
    require_success("rm", podman.ssh(&command, None).await)?;

    daemon_reload(podman).await?;

    for file in files {
        match std::fs::remove_file(reference_dir.join(file)) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

/// Stops the services of `units` in reverse dependency order (a member
/// before its pod, containers before the resources they depend on). The
/// Machine itself is never touched, and nothing is disabled: coming back to
/// the Container mode finds the desired state intact (ADR 0017).
pub async fn stop_units(podman: &impl PodmanPort, units: &[Unit]) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }
    stop_services(podman, units, StopTolerance::Strict).await
}

/// [`stop_units`] tolerating services systemd does not know (exit 5): the
/// cold-boot cleanup of a recreated Machine has nothing to stop under
/// those names, which is exactly the state it wants, while a genuine
/// stop failure still surfaces and refuses the switch (review of PR #63).
pub async fn stop_units_tolerant(podman: &impl PodmanPort, units: &[Unit]) -> Result<()> {
    if units.is_empty() {
        return Ok(());
    }
    stop_services(podman, units, StopTolerance::AcceptNotLoaded).await
}

/// How [`stop_services`] reads a non-zero `systemctl stop` exit.
#[derive(Clone, Copy, PartialEq, Eq)]
enum StopTolerance {
    /// Any failure surfaces.
    Strict,
    /// systemd's exit code 5, "unit not loaded", passes: nothing runs under
    /// that name, so there is nothing left to stop.
    AcceptNotLoaded,
}

/// One `systemctl --user stop` over the services of `units`, in reverse
/// dependency order.
async fn stop_services(
    podman: &impl PodmanPort,
    units: &[Unit],
    tolerance: StopTolerance,
) -> Result<()> {
    let services: Vec<String> = units.iter().rev().map(Quadlet::service_name).collect();
    stop_service_names(podman, &services, tolerance).await
}

/// [`stop_services`] on service names already in stop order.
async fn stop_service_names(
    podman: &impl PodmanPort,
    services: &[String],
    tolerance: StopTolerance,
) -> Result<()> {
    let mut args = vec!["stop"];
    args.extend(services.iter().map(String::as_str));
    match podman.systemctl_user(&args).await {
        Ok(output) if output.success() => Ok(()),
        Ok(output) if tolerance == StopTolerance::AcceptNotLoaded && output.code == Some(5) => {
            Ok(())
        }
        // A reachable Machine refusing the stop is NOT unavailability: a
        // transport failure is benign (no Machine, no ports) but a genuine
        // refusal must surface, a pod that failed to stop keeps running,
        // and the gesture that asked for it must say so (review of PR #63).
        Ok(output) => Err(ServiceError::UnitFailed {
            name: services.join(", "),
            detail: format!("`systemctl --user stop` failed: {}", output.stderr.trim()),
        }),
        Err(e) => Err(machine::unavailable(e)),
    }
}
