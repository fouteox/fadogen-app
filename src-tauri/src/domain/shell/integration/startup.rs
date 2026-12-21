use super::*;

/// `content` ending with the Fadogen block sourcing `line`, or `None` when it
/// already does. The block goes last so that no PATH change of the file,
/// `brew shellenv` for one, lands ahead of the shim; one found elsewhere,
/// or naming the script of another build of the app, is moved or replaced.
pub(super) fn with_source_line(content: &str, line: &str) -> Option<String> {
    let mut lines = content.lines().peekable();
    let mut kept = Vec::new();
    while let Some(current) = lines.next() {
        if current == FADOGEN_MARKER {
            // The marker can outlive its generated line after a manual edit.
            lines.next_if(|next| *next == line || generated_source(next));
            continue;
        }
        kept.push(current);
    }

    let mut output = kept.join("\n").trim_end().to_string();
    if !output.is_empty() {
        output.push_str("\n\n");
    }
    output.push_str(&format!("{FADOGEN_MARKER}\n{line}\n"));
    (output.trim_end() != content.trim_end()).then_some(output)
}

fn generated_source(line: &str) -> bool {
    let Some(quoted) = line
        .strip_prefix("if [ -r '")
        .and_then(|s| s.split_once("' ]; then . "))
        .map(|(path, _)| path)
    else {
        return false;
    };
    let path = quoted.replace(r"'\''", "'");
    let path = Path::new(&path);
    path.is_absolute() && path.ends_with("shell/env") && source_line(path) == line
}

/// Adds the Fadogen block to the startup file `rc`, after backing it up.
/// A symlinked file belongs to a dotfile manager, or to a read-only store
/// under home-manager, and is left alone, as is a file that cannot be read
/// or written; each is skipped so the other startup files are still
/// configured, and returned as a warning that carries `line` for the user.
pub(super) fn add_source_line(rc: &Path, line: &str) -> Result<Option<ShellWarning>> {
    let leave_alone = |reason| {
        Ok(Some(ShellWarning {
            path: Some(rc.to_path_buf()),
            line: line.to_string(),
            reason,
        }))
    };
    if rc.is_symlink() {
        return leave_alone(ShellWarningReason::Symlink);
    }
    let existing = match std::fs::read_to_string(rc) {
        Ok(content) => Some(content),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            return leave_alone(ShellWarningReason::Unreadable {
                detail: e.to_string(),
            });
        }
    };
    let Some(updated) = with_source_line(existing.as_deref().unwrap_or_default(), line) else {
        return Ok(None);
    };

    if existing.is_some() {
        create_backup(rc)?;
    }
    let written = rc
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(rc, updated));
    if let Err(e) = written {
        return leave_alone(ShellWarningReason::Unwritable {
            detail: e.to_string(),
        });
    }
    log::info!("[Shell] Enabled integration in {}", rc.display());
    Ok(None)
}

fn create_backup(config_path: &Path) -> Result<()> {
    let backup_dir = paths::shell_backups_dir()?;
    std::fs::create_dir_all(&backup_dir)?;

    let timestamp = chrono::Utc::now().format("%Y%m%d_%H%M%S");
    let file_name = config_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config");
    let backup_path = backup_dir.join(format!("{}.fadogen-backup-{}", file_name, timestamp));

    std::fs::copy(config_path, &backup_path)?;
    log::info!("[Shell] Created backup: {}", backup_path.display());

    Ok(())
}

/// Writes at `target` the file the app generates for a shell, which runs
/// `line`. A file that cannot be written, in a read-only directory for one,
/// comes back as a warning that carries `line` for the user.
pub(super) fn install_generated(target: &Path, line: &str) -> Option<ShellWarning> {
    let script = format!("{GENERATED_HEADER}\n{line}\n");
    let error = install_file(target, script.as_bytes(), Mode::Regular).err()?;
    Some(ShellWarning {
        path: Some(target.to_path_buf()),
        line: line.to_string(),
        reason: ShellWarningReason::Unwritable {
            detail: error.to_string(),
        },
    })
}

/// Writes the env script and returns its path.
pub(super) fn install_env_script() -> Result<PathBuf> {
    let env_script = paths::shell_env_script()?;
    install_file(
        &env_script,
        posix_env_script(&paths::shims_dir()?).as_bytes(),
        Mode::Regular,
    )?;
    Ok(env_script)
}
