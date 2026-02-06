//! IDE domain model.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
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

    #[cfg(not(target_os = "linux"))]
    fn known_paths(self) -> Vec<PathBuf> {
        Vec::new()
    }

    pub fn resolve_path(self) -> Option<PathBuf> {
        let check_cmd = if cfg!(windows) { "where" } else { "which" };
        if let Ok(output) = Command::new(check_cmd).arg(self.cli_command()).output() {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let path = PathBuf::from(stdout.trim());
                if path.is_file() {
                    return Some(path);
                }
            }
        }

        self.known_paths()
            .into_iter()
            .find(|p| p.is_file())
    }

    pub fn is_installed(self) -> bool {
        self.resolve_path().is_some()
    }

    pub fn open(self, path: &str) -> crate::error::Result<()> {
        let binary = self.resolve_path().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} not found", self.display_name()),
            )
        })?;
        Command::new(binary).arg(path).spawn()?;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeInfo {
    pub id: Ide,
    pub display_name: String,
}
