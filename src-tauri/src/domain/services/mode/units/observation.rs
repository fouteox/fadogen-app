use super::*;

/// What a test reads of an observation: service, owning project identity
/// and desired state. One reader, so the modules that compose the
/// observation and the ones that scan for it assert the same shape.
#[cfg(test)]
pub fn observed(units: &[ObservableUnit]) -> Vec<(&str, Option<&str>, bool)> {
    units
        .iter()
        .map(|observable| {
            (
                observable.service.as_str(),
                observable
                    .project
                    .as_ref()
                    .map(|project| project.identity.as_str()),
                observable.desired_active,
            )
        })
        .collect()
}

/// One service an observation panel probes, with what the panel needs to
/// read the answer: whether it is meant to run, and which project it
/// belongs to. A service is all the probe and the journal ever need, so a
/// deposited container never has to be resolved back into a full Unit.
pub struct ObservableUnit {
    pub service: String,
    /// The static catalog always is meant to run; a project's pod and its
    /// members follow the `[Install]` presence of the deposited pod file
    /// (review of PR #63).
    pub desired_active: bool,
    /// See [`UnitStatus::project`]: the owning project, `None` for the
    /// catalog.
    pub project: Option<ProjectUnit>,
}

/// Observes `units` through one `is-active` call and pairs each answer with
/// its desired state and its project. The exit code only says whether all
/// are active, the per-service answer is one stdout line each, in argument
/// order.
pub async fn observe_units(
    podman: &impl PodmanPort,
    units: &[ObservableUnit],
) -> podman::Result<Vec<UnitStatus>> {
    let services: Vec<String> = units.iter().map(|o| o.service.clone()).collect();
    let states = observe_service_states(podman, &services).await?;
    Ok(units
        .iter()
        .zip(states)
        .map(|(observable, state)| UnitStatus {
            name: observable.service.clone(),
            active: state == "active",
            desired_active: observable.desired_active,
            project: observable.project.clone(),
        })
        .collect())
}

/// The raw `is-active` state of each service of `units`, in order: `active`,
/// `activating`, `deactivating`, `inactive`, `failed`, ... The
/// reconciliation needs the raw states: a pod in a transient activation is
/// in flight, not stopped. `is-active` prints one line per argument when it
/// actually ran (a non-zero exit only means not all are active), so an
/// answer with a different line count is a failed probe, reading missing
/// lines as inactive would mark a still-running pod applied for good.
pub async fn observe_unit_states(
    podman: &impl PodmanPort,
    units: &[Unit],
) -> podman::Result<Vec<String>> {
    observe_service_states(podman, &service_names(units)).await
}

/// [`observe_unit_states`] on service names already derived.
pub(in crate::domain::services::mode) async fn observe_service_states(
    podman: &impl PodmanPort,
    services: &[String],
) -> podman::Result<Vec<String>> {
    let mut args = vec!["is-active"];
    args.extend(services.iter().map(String::as_str));
    let output = podman.systemctl_user(&args).await?;
    let states: Vec<String> = output.stdout.lines().map(str::to_string).collect();
    if states.len() != services.len() {
        return Err(podman::PodmanError::UnexpectedOutput(format!(
            "`is-active` answered {} line(s) for {} service(s): {}",
            states.len(),
            services.len(),
            output.stderr.trim()
        )));
    }
    Ok(states)
}

/// The file names the Machine's Quadlet directory currently holds, BEFORE a
/// redeposit: the pre-deposit inventory of what the Machine's boot could
/// actually start. A recreated VM lost some or all deposited files, an
/// enabled pod whose `.pod` is missing here did not participate in the
/// boot, and the redeposit's daemon-reload never starts it: the startup
/// then starts it itself, the boot semantics ADR 0017 delegates to systemd
/// (review of PR #63). One listing; ONLY an absent directory reads as
/// empty (`test ! -d || ls`): any other listing failure, permissions, a
/// transient I/O error, surfaces instead of masquerading as an empty
/// Machine, which would schedule boot restarts for pods the user
/// deliberately stopped (review of PR #63). An empty file is not listed: a
/// VM killed before the deposit reached its disk leaves the names behind
/// with nothing in them, and the generator boots something else from them
/// (issue #235), so the redeposit must rewrite them and the boot gestures
/// must treat their pods as never booted.
pub async fn quadlet_dir_listing(
    podman: &impl PodmanPort,
) -> Result<std::collections::HashSet<String>> {
    let dir = quadlet_dir(podman.channel());
    let output = require_success(
        "ls",
        podman
            .ssh(
                &[
                    "test",
                    "!",
                    "-d",
                    dir,
                    "||",
                    "find",
                    dir,
                    "-mindepth",
                    "1",
                    "-maxdepth",
                    "1",
                    "-type",
                    "f",
                    "!",
                    "-empty",
                    "-exec",
                    "basename",
                    "{}",
                    "\\;",
                ],
                None,
            )
            .await,
    )?;
    Ok(output
        .stdout
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect())
}

/// Journal of one Unit service, most recent lines. Only a service of
/// `allowed` is readable, the observed services and nothing more: the name
/// ends up on a remote shell command line, nothing user-supplied may reach
/// it. The list grows with the observation (a pod's members came with
/// issue #139); the comparison stays an exact match.
pub async fn unit_logs(
    podman: &impl PodmanPort,
    allowed: &[String],
    service: &str,
) -> Result<Vec<String>> {
    if !allowed.iter().any(|observed| observed == service) {
        return Err(ServiceError::InvalidInput(format!(
            "unknown unit service: {service}"
        )));
    }
    let output = require_success(
        "journalctl --user",
        podman
            .journalctl_user(&["-u", service, "-n", LOG_LINES, "--no-pager"])
            .await,
    )?;
    Ok(output.stdout.lines().map(str::to_string).collect())
}
