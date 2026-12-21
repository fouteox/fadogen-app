#[cfg(windows)]
use super::*;
/// `path` with `entry` first and listed once, or `None` when it already
/// starts with it. Entries compare as Windows does: case-insensitively,
/// trailing `\` ignored.
#[cfg(any(windows, test))]
fn prepend_path_entry(path: &str, entry: &str) -> Option<String> {
    let normalize = |p: &str| p.trim().trim_end_matches('\\').to_lowercase();
    let wanted = normalize(entry);
    if path
        .split(';')
        .next()
        .is_some_and(|first| normalize(first) == wanted)
    {
        return None;
    }
    let rest = path
        .split(';')
        .filter(|p| normalize(p) != wanted)
        .collect::<Vec<_>>()
        .join(";");
    Some(if rest.is_empty() {
        entry.to_string()
    } else {
        format!("{entry};{rest}")
    })
}

/// Prepends the shims directory to the user `Path`. The value is written back
/// as `REG_EXPAND_SZ`, the type that keeps its `%USERPROFILE%`-style entries
/// expanding, and is left untouched when it cannot be read as a string.
#[cfg(windows)]
pub(super) fn enable_shell_integration_windows() -> Result<Vec<ShellWarning>> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_EXPAND_SZ, REG_SZ};
    use winreg::types::{FromRegValue, ToRegValue};

    let shims_dir = paths::shims_dir()?;
    let shims_str = shims_dir.to_string_lossy();

    let env = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| ServiceError::Shell(format!("Failed to open registry: {}", e)))?;

    let current = match env.get_raw_value("Path") {
        Ok(value) if matches!(value.vtype, REG_SZ | REG_EXPAND_SZ) => {
            String::from_reg_value(&value)?
        }
        Ok(value) => {
            log::warn!(
                "[Shell] The user Path is a {:?}, not a string; leaving it unchanged",
                value.vtype
            );
            return Ok(Vec::new());
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => {
            return Err(ServiceError::Shell(format!(
                "Failed to read the user Path: {e}"
            )));
        }
    };

    let Some(new_path) = prepend_path_entry(&current, &shims_str) else {
        return Ok(Vec::new());
    };
    let mut value = new_path.to_reg_value();
    value.vtype = REG_EXPAND_SZ;
    env.set_raw_value("Path", &value)
        .map_err(|e| ServiceError::Shell(format!("Failed to set PATH: {}", e)))?;

    if let Err(error) = wininskit::broadcast_environment_change() {
        log::warn!("[Shell] Updated the user Path but could not notify Windows: {error}");
    }
    log::info!("[Shell] Added Fadogen to Windows PATH");

    Ok(Vec::new())
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prepends_a_missing_entry() {
        assert_eq!(
            prepend_path_entry(r"C:\Windows;%USERPROFILE%\bin", r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin;C:\Windows;%USERPROFILE%\bin")
        );
    }

    #[test]
    fn an_empty_path_becomes_the_entry() {
        assert_eq!(
            prepend_path_entry("", r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin")
        );
    }

    #[test]
    fn a_first_entry_is_matched_as_windows_does() {
        let path = r"c:\fadogen\BIN\;C:\Windows;C:\Git\bin";
        assert_eq!(prepend_path_entry(path, r"C:\Fadogen\bin"), None);
    }

    /// Behind another PHP, a listed entry would lose to it.
    #[test]
    fn a_listed_entry_further_down_moves_to_the_front() {
        let path = r"C:\php;c:\fadogen\BIN\;C:\Git\bin";
        assert_eq!(
            prepend_path_entry(path, r"C:\Fadogen\bin").as_deref(),
            Some(r"C:\Fadogen\bin;C:\php;C:\Git\bin")
        );
    }
}
