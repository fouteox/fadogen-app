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
                        PathBuf::from(l)
                            .join(r"Programs\cursor\resources\app\bin\cursor.cmd"),
                    );
                    paths.push(PathBuf::from(l).join(r"Programs\cursor\Cursor.exe"));
                    paths.push(PathBuf::from(l).join(r"cursor\Cursor.exe"));
                }
            }
            Ide::Phpstorm => {
                if let Some(l) = &local {
                    paths.push(
                        PathBuf::from(l).join(r"JetBrains\Toolbox\scripts\phpstorm.cmd"),
                    );
                    paths.push(PathBuf::from(l).join(r"Programs\PhpStorm\bin\phpstorm64.exe"));
                }
                if let Some(p) = &progfiles {
                    paths.push(
                        PathBuf::from(p).join(r"JetBrains\PhpStorm\bin\phpstorm64.exe"),
                    );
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
        let mut cmd = Command::new(check_cmd);
        cmd.arg(self.cli_command());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(output) = cmd.output() {
            if output.status.success() {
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
        }

        self.known_paths().into_iter().find(|p| p.is_file())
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

        let is_batch = cfg!(windows)
            && binary
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("cmd") || e.eq_ignore_ascii_case("bat"));

        let mut cmd = if is_batch {
            let mut c = Command::new("cmd.exe");
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                // Extra outer quotes required: cmd.exe /C strips the first and last
                // quote characters, so we wrap everything in an additional pair.
                c.raw_arg(format!("/C \"\"{}\" \"{}\"\"", binary.display(), path));
            }
            #[cfg(not(windows))]
            {
                // Unreachable: is_batch is always false on non-Windows
                c.args(["/C", &binary.to_string_lossy()]).arg(path);
            }
            c
        } else {
            let mut c = Command::new(&binary);
            c.arg(path);
            c
        };

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        cmd.spawn()?;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeInfo {
    pub id: Ide,
    pub display_name: String,
}
