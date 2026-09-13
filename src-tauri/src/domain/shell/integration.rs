//! Shell configuration integration.
//!
//! Manages PATH integration for shims on all platforms:
//! - Unix: Adds bin_dir to PATH via shell config files (.zshenv, .bash_profile, etc.)
//! - Windows: Adds bin_dir to user PATH via registry

use crate::domain::services::error::ServiceError;
use crate::infra::paths;

type Result<T> = crate::domain::services::error::Result<T>;

#[cfg(unix)]
use std::path::Path;

#[cfg(unix)]
const FADOGEN_MARKER: &str = "# Fadogen PATH";

// ============================================================================
// UNIX IMPLEMENTATION
// ============================================================================

#[cfg(unix)]
fn generate_path_config(bin_dir: &Path) -> String {
    format!(
        r#"# Fadogen PATH
export PATH="{}:$PATH"
"#,
        bin_dir.display()
    )
}

#[cfg(unix)]
fn has_fadogen_config(content: &str) -> bool {
    content.contains(FADOGEN_MARKER)
}

#[cfg(unix)]
fn remove_fadogen_config(content: &str) -> String {
    let mut result = Vec::new();
    let mut skip_next = false;

    for line in content.lines() {
        if line.contains(FADOGEN_MARKER) {
            skip_next = true;
            continue;
        }
        if skip_next {
            skip_next = false;
            // Skip the export PATH line that follows the marker
            if line.trim().starts_with("export PATH=") {
                continue;
            }
        }
        result.push(line);
    }

    let mut output = result.join("\n");
    // Clean up trailing newlines
    while output.ends_with("\n\n") {
        output.pop();
    }
    if !output.ends_with('\n') && !output.is_empty() {
        output.push('\n');
    }
    output
}

#[cfg(unix)]
fn create_backup(config_path: &Path) -> Result<()> {
    if !config_path.exists() {
        return Ok(());
    }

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

/// Determines the shell config file to modify based on the user's shell.
#[cfg(unix)]
fn get_shell_config_path() -> Result<(std::path::PathBuf, String)> {
    let home = dirs::home_dir()
        .ok_or_else(|| ServiceError::Shell("Cannot determine home directory".into()))?;

    // Detect shell from SHELL env var or use zsh as default (most common on macOS)
    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".to_string());

    if shell.contains("fish") {
        let config_path = home.join(".config/fish/conf.d/fadogen.fish");
        Ok((config_path, "fish".to_string()))
    } else if shell.contains("bash") {
        let config_path = home.join(".bash_profile");
        Ok((config_path, "bash".to_string()))
    } else {
        // Default to zsh (most common on macOS)
        let config_path = home.join(".zshenv");
        Ok((config_path, "zsh".to_string()))
    }
}

#[cfg(unix)]
fn enable_shell_integration_unix() -> Result<()> {
    let bin_dir = paths::bin_dir()?;
    let (config_path, _shell_type) = get_shell_config_path()?;

    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let existing = std::fs::read_to_string(&config_path).unwrap_or_default();
    create_backup(&config_path)?;

    // Remove old config if present
    let cleaned = if has_fadogen_config(&existing) {
        remove_fadogen_config(&existing)
    } else {
        existing
    };

    // Generate new config (simple PATH export)
    let config_snippet = generate_path_config(&bin_dir);

    let new_content = if cleaned.is_empty() {
        config_snippet
    } else {
        format!("{}\n{}", cleaned.trim_end(), config_snippet)
    };

    std::fs::write(&config_path, new_content)?;
    log::info!("[Shell] Enabled integration in {}", config_path.display());

    Ok(())
}

// ============================================================================
// WINDOWS IMPLEMENTATION
// ============================================================================

#[cfg(windows)]
fn enable_shell_integration_windows() -> Result<()> {
    use winreg::RegKey;
    use winreg::enums::*;

    let bin_dir = paths::bin_dir()?;
    let bin_str = bin_dir.to_string_lossy().to_string();

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| ServiceError::Shell(format!("Failed to open registry: {}", e)))?;

    let current: String = env.get_value("Path").unwrap_or_default();

    // Check if already present (case-insensitive on Windows)
    if current.split(';').any(|p| p.eq_ignore_ascii_case(&bin_str)) {
        return Ok(());
    }

    // Prepend bin_dir to PATH
    let new_path = if current.is_empty() {
        bin_str
    } else {
        format!("{};{}", bin_str, current)
    };

    env.set_value("Path", &new_path)
        .map_err(|e| ServiceError::Shell(format!("Failed to set PATH: {}", e)))?;

    broadcast_environment_change();
    log::info!("[Shell] Added Fadogen to Windows PATH");

    Ok(())
}

#[cfg(windows)]
fn broadcast_environment_change() {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            "Environment\0"
                .encode_utf16()
                .collect::<Vec<u16>>()
                .as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            std::ptr::null_mut(),
        );
    }
}

// ============================================================================
// PUBLIC API
// ============================================================================

pub(crate) fn enable_shell_integration() -> Result<()> {
    #[cfg(unix)]
    return enable_shell_integration_unix();

    #[cfg(windows)]
    return enable_shell_integration_windows();
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    mod unix_tests {
        use super::super::*;

        #[test]
        fn test_has_fadogen_config() {
            assert!(has_fadogen_config("# Fadogen PATH\nexport PATH=..."));
            assert!(!has_fadogen_config("export PATH=/usr/bin"));
            assert!(!has_fadogen_config(""));
        }

        #[test]
        fn test_remove_fadogen_config() {
            let content = "export FOO=bar\n\n# Fadogen PATH\nexport PATH=\"/fadogen/bin:$PATH\"\n\nexport BAZ=qux\n";
            let result = remove_fadogen_config(content);

            assert!(!result.contains("Fadogen PATH"));
            assert!(!result.contains("/fadogen/bin"));
            assert!(result.contains("FOO=bar"));
            assert!(result.contains("BAZ=qux"));
        }

        #[test]
        fn test_generate_path_config() {
            let config = generate_path_config(Path::new("/app/bin"));
            assert!(config.contains("# Fadogen PATH"));
            assert!(config.contains("export PATH=\"/app/bin:$PATH\""));
        }
    }

    #[cfg(windows)]
    mod windows_tests {
        #[test]
        fn test_path_operations() {
            let bin_dir = r"C:\Fadogen\bin";
            let existing = r"C:\Windows\System32;C:\Git\bin";

            let prepended = format!("{};{}", bin_dir, existing);
            assert!(prepended.starts_with(bin_dir));

            let with_fadogen = format!("{};{}", bin_dir.to_lowercase(), existing);
            let removed: Vec<&str> = with_fadogen
                .split(';')
                .filter(|p| !p.eq_ignore_ascii_case(bin_dir))
                .collect();
            assert!(!removed.iter().any(|p| p.contains("Fadogen")));
        }
    }
}
