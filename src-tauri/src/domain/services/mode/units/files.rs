use super::*;

/// The line that names the Quadlet directory `dir` for the shell of
/// `channel`, [`quadlet_dir`] spelled as an assignment: the expansion is
/// never re-split, and the deposit reads it back as `"$dir"`.
fn quadlet_dir_assignment(channel: Channel) -> &'static str {
    match channel {
        Channel::Machine => "dir=$HOME/.config/containers/systemd",
        Channel::Local => "dir=${XDG_CONFIG_HOME:-$HOME/.config}/containers/systemd",
    }
}

/// The `sh` script depositing every file of the batch, `set -e` so a
/// failing write aborts the rest, the whole batch then reads unconfirmed.
/// Each file travels as two positional parameters, its name then its
/// content, and is written by `printf '%s'`: the content reaches the file
/// byte for byte, and the shell never reads a line of it.
pub(in crate::domain::services::mode) fn deposit_script(
    channel: Channel,
    files: &[(&str, &str)],
) -> Result<Script> {
    let mut script = Script::new();
    for (file_name, content) in files {
        script.arg(file_name)?.arg(content)?;
    }
    script
        .line("set -e")
        .line("umask 077")
        .line(quadlet_dir_assignment(channel))
        .line("mkdir -p \"$dir\"")
        .line("while [ \"$#\" -gt 0 ]; do printf '%s' \"$2\" > \"$dir/$1\"; shift 2; done")
        // On disk before the batch reads as written: a VM killed in the
        // seconds after the write left every file empty, and the generator
        // then turns an empty `.pod` into a pod of another name (issue #235).
        .line("sync");
    Ok(script)
}

/// Every secret `units` mount, each once, in the order of its first mount.
pub(super) fn mounted_secrets(units: &[Unit]) -> Vec<&PodmanSecret> {
    let mut secrets: Vec<&PodmanSecret> = Vec::new();
    for mount in units.iter().flat_map(Unit::secrets) {
        if !secrets.iter().any(|known| known.name == mount.secret.name) {
            secrets.push(&mount.secret);
        }
    }
    secrets
}

/// The `sh` script creating every secret of `secrets` the Engine does not
/// hold yet, `set -e` so a failing creation aborts the rest. Each secret
/// travels as two positional parameters, its name then its content, and
/// `SECRETS` counts them, so a script that goes on to read parameters of
/// its own finds them shifted into place. A name stands for one content
/// ([`PodmanSecret::content_addressed`]), so a secret present is never
/// rewritten, and `--replace` only settles a race with another deposit
/// creating the same one. The content reaches `podman secret create` on a
/// pipe: the shell reads the script itself on its standard input, which a
/// bare `-` would consume.
pub(super) fn secrets_script(secrets: &[&PodmanSecret]) -> Result<Script> {
    let mut script = Script::new();
    script.var("SECRETS", secrets.len().to_string())?;
    for secret in secrets {
        script.arg(&secret.name)?.arg(&secret.content)?;
    }
    script
        .line("set -e")
        .line("i=0")
        .line("while [ \"$i\" -lt \"$SECRETS\" ]; do")
        .line(
            "  podman secret exists \"$1\" || printf '%s' \"$2\" \
             | podman secret create --replace \"$1\" - >/dev/null",
        )
        .line("  shift 2")
        .line("  i=$((i + 1))")
        .line("done");
    Ok(script)
}

/// Creates the secrets `units` mount, outside a batch: one call of the port
/// when the deposit writes no file.
pub(super) async fn create_secrets(
    podman: &impl PodmanPort,
    secrets: &[&PodmanSecret],
) -> Result<()> {
    let script = secrets_script(secrets)?;
    match podman.run_script(&script).await {
        Ok(output) if output.success() => Ok(()),
        Ok(output) => Err(ServiceError::UnitFailed {
            name: secrets
                .iter()
                .map(|secret| secret.name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            detail: output.stderr.trim().to_string(),
        }),
        Err(e) => Err(machine::unavailable(e)),
    }
}

/// Writes every file of the batch in ONE call of the port (issue #58):
/// the script travels on standard input, no re-splitting touches the
/// contents, and `sh` runs it, in the Machine or on the host. A non-zero
/// exit fails the whole batch: `set -e` stopped at the first failing
/// write, and which files landed before it is unknowable, so no file may
/// be individually confirmed.
///
/// The in-flight token brackets the remote write: written before the ssh
///, a write that cannot be recorded refuses the batch, or a killed
/// process could strand a truncated remote file invisible to the
/// short-circuit. The token is NOT consumed here: only the caller's
/// `daemon-reload` makes systemd read what landed, and a short-circuited
/// next launch skips the reload too, a token consumed before it would
/// leave freshly written files the generator never read behind an
/// unchanged copy, and `Unit not found` at every later launch (Codex
/// review of PR #66). See [`consume_deposit_token`].
///
/// The same call first creates the `secrets` the batch's Units mount,
/// which a file then never lands without.
pub(super) async fn deposit_files(
    podman: &impl PodmanPort,
    secrets: &[&PodmanSecret],
    files: &[(&str, &str)],
    reference_dir: &Path,
) -> Result<()> {
    let script = if secrets.is_empty() {
        deposit_script(podman.channel(), files)?
    } else {
        let mut script = secrets_script(secrets)?;
        script.append(deposit_script(podman.channel(), files)?);
        script
    };
    let token = reference_dir.join(DEPOSIT_PENDING_TOKEN);
    std::fs::write(&token, b"").map_err(|e| {
        ServiceError::InitFailed(format!("the deposit token could not be written: {e}"))
    })?;
    match podman.run_script(&script).await {
        Ok(output) if output.success() => Ok(()),
        Ok(output) => Err(ServiceError::UnitFailed {
            name: files
                .iter()
                .map(|(file_name, _)| *file_name)
                .collect::<Vec<_>>()
                .join(", "),
            detail: output.stderr.trim().to_string(),
        }),
        Err(e) => Err(machine::unavailable(e)),
    }
}

/// Consumes the in-flight deposit token once a FULL batch and its
/// `daemon-reload` both succeeded: the remote files are complete and
/// systemd read them, so the next launch may trust the short-circuit
/// again. Only [`deposit_and_start`] calls this, a lone repair redeposit
/// must never consume a marker it did not establish: the standing token
/// may cover a failed outer batch whose OTHER files are still
/// unconfirmed, and clearing it would let the next launch short-circuit
/// them for good (Codex review of PR #66). A token that cannot be
/// consumed only degrades the next launch to a full redeposit, the safe
/// side, like the token a repair leaves standing.
pub(super) fn consume_deposit_token(reference_dir: &Path) {
    if let Err(e) = std::fs::remove_file(reference_dir.join(DEPOSIT_PENDING_TOKEN)) {
        log::warn!("[Units] Deposit token not consumed: {e}");
    }
}

/// Writes one host reference copy atomically, without touching the Machine:
/// the local half of a state reversion when the remote side is unreachable
///, the copy is the source of truth every later resolution reads, and a
/// reachable Machine reconverges onto it at the next launch (review of
/// PR #63).
pub fn write_reference_copy(
    reference_dir: &Path,
    file_name: &str,
    content: &str,
) -> std::io::Result<()> {
    write_atomically(&reference_dir.join(file_name), content)
}

/// Redeposits one already-rendered Unit file, its content taken from a
/// host reference copy, not the emitter: the degraded switch-off of a
/// project whose tree is gone re-deposits the stripped identity (review of
/// PR #63), then reloads systemd and advances the copy.
///
/// The deposit token this write establishes is deliberately left
/// standing: the repair paths run this once per file of a FAILED outer
/// batch, and consuming the shared marker after one successful file would
/// let the next launch short-circuit the batch's other, still-unconfirmed
/// files for good (Codex review of PR #66). The next full
/// [`deposit_and_start`] redeposits everything once and consumes it.
pub async fn redeposit_raw_file(
    podman: &impl PodmanPort,
    file_name: &str,
    content: &str,
    reference_dir: &Path,
) -> Result<()> {
    deposit_files(podman, &[], &[(file_name, content)], reference_dir).await?;
    daemon_reload(podman).await?;
    write_atomically(&reference_dir.join(file_name), content)?;
    Ok(())
}
