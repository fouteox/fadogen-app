use super::*;

/// Runs one member's copy: the target is saved first, then emptied and
/// reloaded from the source, and a load that fails puts the backup back
/// (ADR 0025). A preflight, when the copy has one, runs before all of that
/// and may refuse the copy, or find nothing to copy, with the target
/// untouched. The gesture around it is what closes the project's copy.
pub(in crate::domain::services::mode) async fn run_member_copy(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    preflight: Option<Preflight>,
    script: impl Fn(Phase, Option<&str>) -> Result<Script>,
) -> Result<Crossing> {
    // On the way back the member is the SOURCE, and a project whose pod is
    // switched off still carries its data out of it: the member runs for
    // the length of the copy and no longer, so a switch this copy refuses
    // leaves the pod exactly as it was (ADR 0025). That `start` blocks
    // until the member runs, so no phase can precede it.
    //
    // The other direction starts nothing, and nothing before it proves the
    // member runs: the gesture drove the pod's service alone, its members
    // start behind it, and the identity reconciliation reads the member
    // only when its receipt is stale. The copy therefore waits for the
    // member itself, within the start timeout its Unit writes, and runs no
    // phase in a member that did not settle active (issue #204). What the
    // wait proves is that `exec` reaches a running container; the server
    // inside it is each script's own `ready_loop` to wait for.
    //
    // A preflight runs in the member too, so after the wait, and before the
    // first phase, so a copy it refuses has touched nothing.
    let started = match copy.direction {
        CopyDirection::ToNative => start_member_if_stopped(podman, copy).await,
        CopyDirection::ToContainer => wait_for_member(podman, copy).await.map(|()| false),
    };
    match started {
        Ok(started) => {
            let settled = match &preflight {
                Some(preflight) => run_preflight(podman, copy, preflight).await,
                None => Ok(None),
            };
            let outcome = match settled {
                Ok(None) => run_copy(podman, copy, emitter, &script)
                    .await
                    .map(|()| Crossing::Landed),
                Ok(Some(settled)) => Ok(settled),
                Err(refused) => Err(refused),
            };
            if started {
                stop_member(podman, copy).await;
            }
            outcome
        }
        Err(failure) => Err(failure),
    }
}

/// Runs a preflight in the member and hands what it printed to its verdict.
/// Answers what the copy comes to when it stops there, `None` when it runs.
///
/// A backup still standing is what a failed gesture left of the target, and
/// only a copy that lands consumes it. A source that lost the database since
/// can no longer land one, so that is refused rather than settled.
async fn run_preflight(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    preflight: &Preflight,
) -> Result<Option<Crossing>> {
    let output = podman
        .exec_script(&shell_quote(&copy.container), &preflight.script)
        .await
        .map_err(|_| copy.failure("the member could not be reached"))?;
    if output.code == Some(SOURCE_ABSENT) {
        if copy.is_due() {
            return Err(copy.failure(&format!(
                "the native instance no longer holds the database, the backup of the target is \
                 kept at {}",
                copy.backup.display()
            )));
        }
        return Ok(Some(Crossing::NothingToCopy));
    }
    if output.code == Some(TARGET_FILLED) {
        log::warn!(
            "[Mode] The copy of {} is held: its member already has tables",
            copy.name
        );
        return Ok(Some(Crossing::Held));
    }
    if output.code == Some(TARGET_UNREAD) {
        return Err(copy.failure(
            "the tables of the member could not be counted, the target was left untouched",
        ));
    }
    if !output.success() {
        return Err(copy.failure(preflight.unread));
    }
    (preflight.verdict)(copy, &output.stdout).map(|()| None)
}

/// Waits for the member a copy into the container runs in, which nothing
/// else is known to have read.
async fn wait_for_member(podman: &impl PodmanPort, copy: &MemberCopy<'_>) -> Result<()> {
    // Only the way back is built without a bound. A copy into the container
    // that carries none is refused rather than left to wait for nothing.
    let Some(bound) = copy.start_timeout else {
        return Err(copy.failure("the copy was given no bound to wait for its member within"));
    };
    match member_wait::settled(podman, &copy.service, bound).await {
        Ok(Settled::Active) => Ok(()),
        Ok(Settled::Inactive) => Err(copy.failure("the member is not running")),
        Ok(Settled::Failed) => Err(copy.failure("the member failed to start")),
        Err(Unsettled::Unobserved) => {
            Err(copy.failure("the member's activity could not be observed"))
        }
        Err(Unsettled::TimedOut(bound)) => {
            Err(copy.failure(&Unsettled::still_activating("the member", bound)))
        }
        Err(Unsettled::Indeterminate) => {
            Err(copy.failure("the member's activity is indeterminate"))
        }
    }
}

/// Starts the member when it is not already running, answering whether
/// this gesture is the one that started it.
async fn start_member_if_stopped(podman: &impl PodmanPort, copy: &MemberCopy<'_>) -> Result<bool> {
    let output = podman
        .systemctl_user(&["is-active", &copy.service])
        .await
        .map_err(|_| copy.failure("the member's activity could not be observed"))?;
    if output.stdout.trim() == "active" && output.success() {
        return Ok(false);
    }
    podman
        .systemctl_user(&["start", &copy.service])
        .await
        .map_err(|_| copy.failure("the member could not be started for the copy"))
        .and_then(|output| {
            if output.success() {
                Ok(true)
            } else {
                Err(copy.failure("the member could not be started for the copy"))
            }
        })
}

/// Puts the member back where the copy found it. A stop that does not land
/// never fails the copy: the data crossed, and the switch that follows
/// stops the pod anyway.
async fn stop_member(podman: &impl PodmanPort, copy: &MemberCopy<'_>) {
    match podman.systemctl_user(&["stop", &copy.service]).await {
        Ok(output) if output.success() => {}
        outcome => log::warn!(
            "[Mode] Member of {} not stopped after its copy: {outcome:?}",
            copy.name
        ),
    }
}

async fn run_copy(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    script: &impl Fn(Phase, Option<&str>) -> Result<Script>,
) -> Result<()> {
    let encoded = run(podman, copy, emitter, script, Phase::Backup, None).await?;
    write_backup(&copy.backup, &encoded)?;
    let outcome = run(podman, copy, emitter, script, Phase::Load, None)
        .await
        .map(|_| ());
    if outcome.is_ok() {
        // The only trace of what the target held: rows no other side has,
        // when the two sides were written apart.
        return set_aside(&copy.backup);
    }
    run(
        podman,
        copy,
        emitter,
        script,
        Phase::Restore,
        Some(&encoded),
    )
    .await?;
    outcome
}

/// Runs one phase's script in the member, with everything it says on
/// standard input: a credential on a command line would be readable in the
/// Machine's process list.
async fn run(
    podman: &impl PodmanPort,
    copy: &MemberCopy<'_>,
    emitter: &EventEmitter,
    script: &impl Fn(Phase, Option<&str>) -> Result<Script>,
    phase: Phase,
    backup: Option<&str>,
) -> Result<String> {
    emitter.emit_serialized(
        events::MODE_DATA_COPY_PROGRESS,
        &typed_events::DataCopyProgress {
            project_id: copy.project_id.to_string(),
            phase: phase.announced(),
        },
    );
    let script = script(phase, backup)?;
    let output = podman
        .exec_script(&shell_quote(&copy.container), &script)
        .await
        .map_err(|_| copy.failure("the member could not be reached"))?;
    if !output.success() {
        return Err(copy.failure(&phase.detail(&copy.backup)));
    }
    Ok(output.stdout)
}

/// The backup travels base64-encoded, the transport reads standard output
/// as text, and is stored as the gzip stream it wraps.
fn write_backup(path: &Path, encoded: &str) -> Result<()> {
    let bytes = decode_base64(encoded)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)?;
    Ok(())
}

/// Moves a standing backup where nothing reads it as a copy still due: the
/// last save of what a member's copy replaced, one per member and direction,
/// each taking the place of the previous one. No backup standing is nothing
/// to move. A failure surfaces: left in place, the file would make the next
/// gesture copy again.
pub(super) fn set_aside(backup: &Path) -> Result<()> {
    let mut name = std::ffi::OsString::from("replaced.");
    name.push(backup.file_name().unwrap_or_default());
    let kept = backup.with_file_name(name);
    match std::fs::rename(backup, &kept) {
        Ok(()) => {
            log::info!("[Mode] Backup kept at {}", kept.display());
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(ServiceError::InitFailed(format!(
            "the backup at {} could not be set aside: {e}",
            backup.display()
        ))),
    }
}

/// Decodes what the member's `base64` wrote, line breaks included: the
/// coreutils default wraps at 76 columns and busybox has no `-w0`.
pub(super) fn decode_base64(encoded: &str) -> Result<Vec<u8>> {
    use base64::Engine;
    let compact: String = encoded
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    base64::engine::general_purpose::STANDARD
        .decode(compact)
        .map_err(|e| ServiceError::InitFailed(format!("unreadable database backup: {e}")))
}
