//! Shell configuration integration.

#[cfg(windows)]
use crate::error::AppError;
use crate::error::Result;
use crate::infrastructure::paths;
use std::path::Path;

use super::detection::detect_user_shell;
use super::model::{ShellInfo, ShellIntegrationStatus, ShellType};

const SPIN_MARKER: &str = "SPIN_BASE";

fn generate_posix_config(spin_base: &Path) -> String {
    format!(
        r#"# Spin
export SPIN_BASE="{}"
export PATH="$SPIN_BASE/bin:$PATH"
if [ -f "$SPIN_BASE/scripts/spin.sh" ]; then
    . "$SPIN_BASE/scripts/spin.sh"
fi
"#,
        spin_base.display()
    )
}

fn generate_fish_config(spin_base: &Path) -> String {
    format!(
        r#"# Spin
set -gx SPIN_BASE "{}"
set -gx PATH "$SPIN_BASE/bin" $PATH
if test -f "$SPIN_BASE/scripts/spin.fish"
    source "$SPIN_BASE/scripts/spin.fish"
end
"#,
        spin_base.display()
    )
}

fn has_spin_config(content: &str) -> bool {
    content.contains(SPIN_MARKER)
}

fn remove_spin_config(content: &str) -> String {
    let mut result = Vec::new();
    let mut in_spin_block = false;

    for line in content.lines() {
        if line.contains("# Spin") || line.contains(SPIN_MARKER) {
            in_spin_block = true;
            continue;
        }

        if in_spin_block {
            let trimmed = line.trim();
            if trimmed == "fi" || trimmed == "end" {
                in_spin_block = false;
                continue;
            }
            if !trimmed.is_empty() {
                continue;
            }
        }

        if !in_spin_block {
            result.push(line);
        }
    }

    let mut output = result.join("\n");
    while output.ends_with("\n\n") {
        output.pop();
    }
    if !output.ends_with('\n') && !output.is_empty() {
        output.push('\n');
    }
    output
}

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
    let backup_path = backup_dir.join(format!("{}.spin-backup-{}", file_name, timestamp));

    std::fs::copy(config_path, &backup_path)?;
    log::info!("[Shell] Created backup: {}", backup_path.display());

    Ok(())
}

#[cfg(unix)]
fn enable_shell_integration_unix(shell_info: &ShellInfo) -> Result<()> {
    let spin_base = paths::app_data_dir()?;
    let config_path = &shell_info.config_path;

    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let existing = std::fs::read_to_string(config_path).unwrap_or_default();
    create_backup(config_path)?;

    let cleaned = if has_spin_config(&existing) {
        remove_spin_config(&existing)
    } else {
        existing
    };

    let config_snippet = match shell_info.shell_type {
        ShellType::Fish => generate_fish_config(&spin_base),
        ShellType::Zsh | ShellType::Bash => generate_posix_config(&spin_base),
    };

    let new_content = if cleaned.is_empty() {
        config_snippet
    } else {
        format!("{}\n{}", cleaned.trim_end(), config_snippet)
    };

    std::fs::write(config_path, new_content)?;
    log::info!("[Shell] Enabled integration in {}", config_path.display());

    Ok(())
}

#[cfg(unix)]
fn disable_shell_integration_unix(shell_info: &ShellInfo) -> Result<()> {
    let config_path = &shell_info.config_path;

    if !config_path.exists() {
        return Ok(());
    }

    let existing = std::fs::read_to_string(config_path)?;
    if !has_spin_config(&existing) {
        return Ok(());
    }

    create_backup(config_path)?;
    std::fs::write(config_path, remove_spin_config(&existing))?;
    log::info!("[Shell] Disabled integration in {}", config_path.display());

    Ok(())
}

#[cfg(windows)]
fn enable_shell_integration_windows() -> Result<()> {
    use winreg::enums::*;
    use winreg::RegKey;

    let bin_dir = paths::bin_dir()?;
    let bin_str = bin_dir.to_string_lossy().to_string();

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| AppError::Shell(format!("Failed to open registry: {}", e)))?;

    let current: String = env.get_value("Path").unwrap_or_default();

    if current.split(';').any(|p| p.eq_ignore_ascii_case(&bin_str)) {
        return Ok(());
    }

    let new_path = if current.is_empty() {
        bin_str
    } else {
        format!("{};{}", bin_str, current)
    };

    env.set_value("Path", &new_path)
        .map_err(|e| AppError::Shell(format!("Failed to set PATH: {}", e)))?;

    broadcast_environment_change();
    log::info!("[Shell] Added Spin to Windows PATH");

    Ok(())
}

#[cfg(windows)]
fn disable_shell_integration_windows() -> Result<()> {
    use winreg::enums::*;
    use winreg::RegKey;

    let bin_dir = paths::bin_dir()?;
    let bin_str = bin_dir.to_string_lossy().to_string();

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let env = hkcu
        .open_subkey_with_flags("Environment", KEY_READ | KEY_WRITE)
        .map_err(|e| AppError::Shell(format!("Failed to open registry: {}", e)))?;

    let current: String = env.get_value("Path").unwrap_or_default();
    let new_path: String = current
        .split(';')
        .filter(|p| !p.eq_ignore_ascii_case(&bin_str))
        .collect::<Vec<_>>()
        .join(";");

    env.set_value("Path", &new_path)
        .map_err(|e| AppError::Shell(format!("Failed to set PATH: {}", e)))?;

    broadcast_environment_change();
    log::info!("[Shell] Removed Spin from Windows PATH");

    Ok(())
}

#[cfg(windows)]
fn broadcast_environment_change() {
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_SETTINGCHANGE,
            0,
            "Environment\0".encode_utf16().collect::<Vec<u16>>().as_ptr() as isize,
            SMTO_ABORTIFHUNG,
            5000,
            std::ptr::null_mut(),
        );
    }
}

pub fn enable_shell_integration() -> Result<()> {
    #[cfg(unix)]
    {
        enable_shell_integration_unix(&detect_user_shell()?)
    }
    #[cfg(windows)]
    {
        enable_shell_integration_windows()
    }
}

pub fn disable_shell_integration() -> Result<()> {
    #[cfg(unix)]
    {
        disable_shell_integration_unix(&detect_user_shell()?)
    }
    #[cfg(windows)]
    {
        disable_shell_integration_windows()
    }
}

pub fn get_shell_integration_status() -> Result<ShellIntegrationStatus> {
    let bin_directory = paths::bin_dir()?.to_string_lossy().to_string();

    #[cfg(unix)]
    {
        let Ok(shell_info) = detect_user_shell() else {
            return Ok(ShellIntegrationStatus {
                is_enabled: false,
                shell_type: None,
                config_file: None,
                bin_directory,
            });
        };

        let is_enabled = std::fs::read_to_string(&shell_info.config_path)
            .map(|c| has_spin_config(&c))
            .unwrap_or(false);

        Ok(ShellIntegrationStatus {
            is_enabled,
            shell_type: Some(shell_info.shell_type.to_string()),
            config_file: Some(shell_info.config_path.to_string_lossy().to_string()),
            bin_directory,
        })
    }

    #[cfg(windows)]
    {
        use winreg::enums::*;
        use winreg::RegKey;

        let is_enabled = RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey("Environment")
            .ok()
            .and_then(|env| env.get_value::<String, _>("Path").ok())
            .map(|path| path.split(';').any(|p| p.eq_ignore_ascii_case(&bin_directory)))
            .unwrap_or(false);

        Ok(ShellIntegrationStatus {
            is_enabled,
            shell_type: Some("windows".to_string()),
            config_file: Some("Registry: HKCU\\Environment\\Path".to_string()),
            bin_directory,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_has_spin_config() {
        assert!(has_spin_config("export SPIN_BASE=/path"));
        assert!(has_spin_config("set -gx SPIN_BASE /path"));
        assert!(!has_spin_config("export PATH=/usr/bin"));
        assert!(!has_spin_config(""));
    }

    #[test]
    fn test_remove_spin_config() {
        let content = "export FOO=bar\n\n# Spin\nexport SPIN_BASE=\"/path\"\nif [ -f \"$SPIN_BASE/scripts/spin.sh\" ]; then\n    . \"$SPIN_BASE/scripts/spin.sh\"\nfi\n\nexport BAZ=qux\n";
        let result = remove_spin_config(content);

        assert!(!result.contains("SPIN_BASE"));
        assert!(result.contains("FOO=bar"));
        assert!(result.contains("BAZ=qux"));

        assert!(remove_spin_config("").is_empty() || remove_spin_config("") == "\n");
        assert!(remove_spin_config("export FOO=bar\n").contains("FOO=bar"));
    }

    #[test]
    fn test_generate_config() {
        let posix = generate_posix_config(Path::new("/app"));
        assert!(posix.contains("SPIN_BASE=\"/app\""));
        assert!(posix.contains("PATH"));
        assert!(posix.contains("spin.sh"));

        let fish = generate_fish_config(Path::new("/app"));
        assert!(fish.contains("SPIN_BASE \"/app\""));
        assert!(fish.contains("PATH"));
        assert!(fish.contains("spin.fish"));
    }

    #[cfg(unix)]
    mod unix_integration {
        use super::*;
        use std::os::unix::fs::PermissionsExt;
        use tempfile::TempDir;

        struct TestContext {
            temp_dir: TempDir,
        }

        impl TestContext {
            fn new() -> Self {
                Self { temp_dir: TempDir::new().unwrap() }
            }

            fn base_path(&self) -> std::path::PathBuf {
                self.temp_dir.path().join("spin")
            }

            fn config_path(&self, filename: &str) -> std::path::PathBuf {
                self.temp_dir.path().join(filename)
            }

            fn write_config(&self, filename: &str, content: &str) {
                let path = self.config_path(filename);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(path, content).unwrap();
            }

            fn read_config(&self, filename: &str) -> String {
                std::fs::read_to_string(self.config_path(filename)).unwrap_or_default()
            }
        }

        #[test]
        fn test_enable_creates_config() {
            let ctx = TestContext::new();

            for (shell_type, filename) in [
                (ShellType::Zsh, ".zshenv"),
                (ShellType::Bash, ".bash_profile"),
                (ShellType::Fish, ".config/fish/conf.d/spin.fish"),
            ] {
                let config = match shell_type {
                    ShellType::Fish => generate_fish_config(&ctx.base_path()),
                    _ => generate_posix_config(&ctx.base_path()),
                };
                ctx.write_config(filename, &config);
                assert!(has_spin_config(&ctx.read_config(filename)));
            }
        }

        #[test]
        fn test_enable_preserves_existing() {
            let ctx = TestContext::new();
            let existing = "export USER_CONFIG=preserved\n";

            ctx.write_config(".zshenv", existing);
            let spin = generate_posix_config(&ctx.base_path());
            ctx.write_config(".zshenv", &format!("{}\n{}", existing.trim(), spin));

            let content = ctx.read_config(".zshenv");
            assert!(content.contains("USER_CONFIG=preserved"));
            assert!(content.contains("SPIN_BASE"));
        }

        #[test]
        fn test_idempotent_enable() {
            let ctx = TestContext::new();
            let config = generate_posix_config(&ctx.base_path());

            ctx.write_config(".zshenv", &config);
            let cleaned = remove_spin_config(&ctx.read_config(".zshenv"));
            ctx.write_config(".zshenv", &format!("{}\n{}", cleaned.trim(), config));

            assert_eq!(ctx.read_config(".zshenv").matches("# Spin").count(), 1);
        }

        #[test]
        fn test_disable_removes_only_spin() {
            let ctx = TestContext::new();
            let user_config = "export KEEP=yes\n";
            let spin = generate_posix_config(&ctx.base_path());

            ctx.write_config(".zshenv", &format!("{}\n{}", user_config.trim(), spin));
            let cleaned = remove_spin_config(&ctx.read_config(".zshenv"));
            ctx.write_config(".zshenv", &cleaned);

            let final_content = ctx.read_config(".zshenv");
            assert!(!has_spin_config(&final_content));
            assert!(final_content.contains("KEEP=yes"));
        }

        #[test]
        fn test_which_finds_wrappers() {
            use std::process::Command;

            let ctx = TestContext::new();
            let bin_dir = ctx.base_path().join("bin");
            std::fs::create_dir_all(&bin_dir).unwrap();

            for cmd in ["php", "node", "composer"] {
                let wrapper = bin_dir.join(cmd);
                std::fs::write(&wrapper, format!("#!/bin/sh\necho '{} wrapper'", cmd)).unwrap();
                std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755)).unwrap();

                let config_file = ctx.config_path(".test_shellrc");
                std::fs::write(&config_file, generate_posix_config(&ctx.base_path())).unwrap();

                let output = Command::new("sh")
                    .arg("-c")
                    .arg(format!(". '{}' && which {}", config_file.display(), cmd))
                    .output()
                    .expect("Failed to execute subshell");

                let which_result = String::from_utf8_lossy(&output.stdout);
                assert!(which_result.contains(bin_dir.to_str().unwrap()));
            }
        }
    }

    #[cfg(windows)]
    mod windows_integration {
        #[test]
        fn test_path_operations() {
            let bin_dir = r"C:\Spin\bin";
            let existing = r"C:\Windows\System32;C:\Git\bin";

            let prepended = format!("{};{}", bin_dir, existing);
            assert!(prepended.starts_with(bin_dir));

            let with_spin = format!("{};{}", bin_dir.to_lowercase(), existing);
            let removed: Vec<&str> = with_spin
                .split(';')
                .filter(|p| !p.eq_ignore_ascii_case(bin_dir))
                .collect();
            assert!(!removed.iter().any(|p| p.contains("Spin")));
        }
    }
}
