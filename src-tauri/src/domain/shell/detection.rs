//! Shell detection utilities.

use crate::error::{AppError, Result};

use super::model::{ShellInfo, ShellType};

/// Parses a shell path to determine the shell type.
fn parse_shell_type(shell_path: &str) -> Result<ShellType> {
    if shell_path.contains("zsh") {
        Ok(ShellType::Zsh)
    } else if shell_path.contains("bash") {
        Ok(ShellType::Bash)
    } else if shell_path.contains("fish") {
        Ok(ShellType::Fish)
    } else {
        Err(AppError::UnsupportedShell(shell_path.to_string()))
    }
}

/// Detects the user's default shell using dscl (Directory Service).
/// On macOS, GUI apps don't have access to the SHELL env var.
#[cfg(target_os = "macos")]
pub fn detect_user_shell() -> Result<ShellInfo> {
    use std::process::Command;

    let username = std::env::var("USER")
        .or_else(|_| std::env::var("LOGNAME"))
        .map_err(|_| AppError::Shell("Cannot determine username".into()))?;

    let output = Command::new("dscl")
        .args([".", "-read", &format!("/Users/{}", username), "UserShell"])
        .output()
        .map_err(|e| AppError::Shell(format!("Failed to run dscl: {}", e)))?;

    if !output.status.success() {
        return Err(AppError::Shell("dscl command failed".into()));
    }

    // Output format: "UserShell: /bin/zsh"
    let shell_path = String::from_utf8_lossy(&output.stdout)
        .lines()
        .find(|line| line.starts_with("UserShell:"))
        .map(|line| line.trim_start_matches("UserShell:").trim().to_string())
        .ok_or_else(|| AppError::Shell("UserShell not found in dscl output".into()))?;

    let shell_type = parse_shell_type(&shell_path)?;
    let home = dirs::home_dir()
        .ok_or_else(|| AppError::Shell("Cannot determine home directory".into()))?;

    Ok(ShellInfo {
        config_path: shell_type.config_path(&home),
        shell_type,
    })
}

/// Detects the user's default shell from the SHELL environment variable.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn detect_user_shell() -> Result<ShellInfo> {
    let shell_path = std::env::var("SHELL")
        .map_err(|_| AppError::Shell("SHELL environment variable not set".into()))?;

    let shell_type = parse_shell_type(&shell_path)?;
    let home = dirs::home_dir()
        .ok_or_else(|| AppError::Shell("Cannot determine home directory".into()))?;

    Ok(ShellInfo {
        config_path: shell_type.config_path(&home),
        shell_type,
    })
}

#[cfg(windows)]
pub fn detect_user_shell() -> Result<ShellInfo> {
    Err(AppError::Shell(
        "Shell detection not applicable on Windows".into(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn test_parse_shell_type() {
        assert_eq!(parse_shell_type("/bin/zsh").unwrap(), ShellType::Zsh);
        assert_eq!(parse_shell_type("/usr/bin/bash").unwrap(), ShellType::Bash);
        assert_eq!(parse_shell_type("/usr/local/bin/fish").unwrap(), ShellType::Fish);

        assert!(matches!(parse_shell_type("/bin/sh"), Err(AppError::UnsupportedShell(_))));
        assert!(matches!(parse_shell_type(""), Err(AppError::UnsupportedShell(_))));
    }

    #[test]
    fn test_config_paths() {
        let home = Path::new("/home/user");

        assert_eq!(ShellType::Zsh.config_path(home), Path::new("/home/user/.zshenv"));
        assert_eq!(ShellType::Bash.config_path(home), Path::new("/home/user/.bash_profile"));
        assert_eq!(
            ShellType::Fish.config_path(home),
            Path::new("/home/user/.config/fish/conf.d/spin.fish")
        );
    }

    #[test]
    #[cfg(target_os = "macos")]
    fn test_detect_user_shell_macos() {
        // On macOS, we use dscl which should always work
        let result = detect_user_shell();
        // Most macOS users have zsh, bash, or fish as their shell
        match result {
            Ok(info) => {
                assert!(info.config_path.starts_with(dirs::home_dir().unwrap()));
            }
            Err(AppError::UnsupportedShell(_)) => {
                // Valid if user has an unsupported shell like sh
            }
            Err(e) => panic!("Unexpected error: {:?}", e),
        }
    }

    #[test]
    #[cfg(all(unix, not(target_os = "macos")))]
    fn test_detect_user_shell_linux() {
        if let Ok(shell) = std::env::var("SHELL") {
            let result = detect_user_shell();
            let is_supported =
                shell.contains("zsh") || shell.contains("bash") || shell.contains("fish");

            if is_supported {
                let info = result.expect("Should detect supported shell");
                assert!(info.config_path.starts_with(dirs::home_dir().unwrap()));
            } else {
                assert!(matches!(result, Err(AppError::UnsupportedShell(_))));
            }
        }
    }

    #[test]
    #[cfg(windows)]
    fn test_detect_user_shell_windows() {
        assert!(matches!(detect_user_shell(), Err(AppError::Shell(_))));
    }
}
