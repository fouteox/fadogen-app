//! IDE domain model.

use crate::infra::command::silent_cmd;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Ide {
    Vscode,
    Cursor,
    Phpstorm,
}

impl Ide {
    pub const ALL: &[Ide] = &[Ide::Vscode, Ide::Cursor, Ide::Phpstorm];

    pub fn display_name(self) -> &'static str {
        match self {
            Ide::Vscode => "VS Code",
            Ide::Cursor => "Cursor",
            Ide::Phpstorm => "PHPStorm",
        }
    }

    pub fn cli_command(self) -> &'static str {
        match self {
            Ide::Vscode => "code",
            Ide::Cursor => "cursor",
            Ide::Phpstorm => "phpstorm",
        }
    }

    #[cfg(target_os = "linux")]
    fn known_paths(self) -> Vec<PathBuf> {
        let home = dirs::home_dir();
        let mut paths = Vec::new();

        match self {
            Ide::Phpstorm => {
                if let Some(h) = &home {
                    paths.push(h.join(".local/share/JetBrains/Toolbox/scripts/phpstorm"));
                }
                paths.push(PathBuf::from("/snap/bin/phpstorm"));
                paths.push(PathBuf::from("/usr/local/bin/phpstorm"));
                paths.push(PathBuf::from("/opt/phpstorm/bin/phpstorm.sh"));
            }
            Ide::Cursor => {
                if let Some(h) = &home {
                    paths.push(h.join(".local/bin/cursor"));
                }
                paths.push(PathBuf::from("/opt/cursor/cursor"));
            }
            Ide::Vscode => {
                paths.push(PathBuf::from("/usr/bin/code"));
                paths.push(PathBuf::from("/snap/bin/code"));
            }
        }

        paths
    }

    #[cfg(target_os = "windows")]
    fn known_paths(self) -> Vec<PathBuf> {
        let local = std::env::var("LOCALAPPDATA").ok();
        let progfiles = std::env::var("ProgramFiles").ok();
        let mut paths = Vec::new();

        match self {
            Ide::Vscode => {
                if let Some(l) = &local {
                    paths.push(PathBuf::from(l).join(r"Programs\Microsoft VS Code\bin\code.cmd"));
                    paths.push(PathBuf::from(l).join(r"Programs\Microsoft VS Code\Code.exe"));
                }
                if let Some(p) = &progfiles {
                    paths.push(PathBuf::from(p).join(r"Microsoft VS Code\bin\code.cmd"));
                    paths.push(PathBuf::from(p).join(r"Microsoft VS Code\Code.exe"));
                }
            }
            Ide::Cursor => {
                if let Some(l) = &local {
                    paths.push(
                        PathBuf::from(l).join(r"Programs\cursor\resources\app\bin\cursor.cmd"),
                    );
                    paths.push(PathBuf::from(l).join(r"Programs\cursor\Cursor.exe"));
                    paths.push(PathBuf::from(l).join(r"cursor\Cursor.exe"));
                }
            }
            Ide::Phpstorm => {
                if let Some(l) = &local {
                    paths.push(PathBuf::from(l).join(r"JetBrains\Toolbox\scripts\phpstorm.cmd"));
                    paths.push(PathBuf::from(l).join(r"Programs\PhpStorm\bin\phpstorm64.exe"));
                }
                if let Some(p) = &progfiles {
                    paths.push(PathBuf::from(p).join(r"JetBrains\PhpStorm\bin\phpstorm64.exe"));
                }
            }
        }

        paths
    }

    #[cfg(target_os = "macos")]
    fn known_paths(self) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        match self {
            Ide::Vscode => {
                paths.push(PathBuf::from("/usr/local/bin/code"));
                paths.push(PathBuf::from(
                    "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
                ));
            }
            Ide::Cursor => {
                paths.push(PathBuf::from("/usr/local/bin/cursor"));
                paths.push(PathBuf::from(
                    "/Applications/Cursor.app/Contents/Resources/app/bin/cursor",
                ));
            }
            Ide::Phpstorm => {
                if let Some(h) = dirs::home_dir() {
                    paths.push(
                        h.join("Library/Application Support/JetBrains/Toolbox/scripts/phpstorm"),
                    );
                }
                paths.push(PathBuf::from("/usr/local/bin/phpstorm"));
            }
        }
        paths
    }

    pub fn resolve_path(self) -> Option<PathBuf> {
        let check_cmd = if cfg!(windows) { "where" } else { "which" };
        let mut cmd = silent_cmd(check_cmd);
        cmd.arg(self.cli_command());
        if let Ok(output) = cmd.output()
            && output.status.success()
        {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let first_line = stdout.lines().next().unwrap_or_default().trim();
            let path = PathBuf::from(first_line);
            if path.is_file() {
                // On Windows, prefer .cmd over extensionless files
                // (JetBrains Toolbox places both `PhpStorm` and `PhpStorm.cmd`)
                if cfg!(windows) && path.extension().is_none() {
                    let cmd_path = path.with_extension("cmd");
                    if cmd_path.is_file() {
                        return Some(cmd_path);
                    }
                }
                return Some(path);
            }
        }

        self.known_paths().into_iter().find(|p| p.is_file())
    }

    pub fn is_installed(self) -> bool {
        self.resolve_path().is_some()
    }

    pub fn open(self, path: &str) -> crate::error::Result<()> {
        validate_open_path(path)?;

        let binary = self.resolve_path().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} not found", self.display_name()),
            )
        })?;

        // Run the resolved binary directly. On Windows the Rust standard library
        // routes `.cmd`/`.bat` targets through the shell with proper argument
        // escaping, so no manual `cmd.exe` quoting (a shell-injection vector) is
        // needed; `path` is additionally validated above.
        let mut cmd = silent_cmd(&binary);
        cmd.arg(path);
        cmd.spawn()?;
        Ok(())
    }
}

/// Validates a path received over IPC before opening it in an IDE.
///
/// The path is passed to an external editor binary, so it must be an existing
/// absolute directory. Rejecting anything else also defuses shell-style
/// injection payloads (e.g. `C:\proj" & calc & "`), which can never name a real
/// directory.
fn validate_open_path(path: &str) -> crate::error::Result<()> {
    let p = std::path::Path::new(path);
    if !p.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "IDE path must be absolute",
        )
        .into());
    }
    if !p.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "IDE path is not an existing directory",
        )
        .into());
    }
    Ok(())
}

#[derive(Debug, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IdeInfo {
    pub id: Ide,
    pub display_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_or_empty_path() {
        assert!(validate_open_path("relative/dir").is_err());
        assert!(validate_open_path("").is_err());
    }

    #[test]
    fn rejects_nonexistent_path() {
        assert!(validate_open_path("/this/does/not/exist/fadogen-xyz").is_err());
    }

    #[test]
    fn rejects_injection_style_path() {
        // A cmd.exe-injection payload is not a real directory → rejected.
        assert!(validate_open_path("/tmp/proj\" & calc & \"").is_err());
    }

    #[test]
    fn rejects_file_path() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(validate_open_path(&file.path().display().to_string()).is_err());
    }

    #[test]
    fn accepts_existing_directory() {
        let dir = tempfile::tempdir().unwrap();
        assert!(validate_open_path(&dir.path().display().to_string()).is_ok());
    }
}
