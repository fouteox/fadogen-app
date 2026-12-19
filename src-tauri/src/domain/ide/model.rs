//! IDE domain model.

use super::platform;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Ide {
    Vscode,
    Vscodium,
    Cursor,
    Windsurf,
    Zed,
    SublimeText,
    Phpstorm,
    Webstorm,
    Goland,
    Rustrover,
    IntellijIdea,
}

impl Ide {
    pub const ALL: &[Ide] = &[
        Ide::Vscode,
        Ide::Vscodium,
        Ide::Cursor,
        Ide::Windsurf,
        Ide::Zed,
        Ide::SublimeText,
        Ide::Phpstorm,
        Ide::Webstorm,
        Ide::Goland,
        Ide::Rustrover,
        Ide::IntellijIdea,
    ];

    pub fn display_name(self) -> &'static str {
        match self {
            Ide::Vscode => "VS Code",
            Ide::Vscodium => "VSCodium",
            Ide::Cursor => "Cursor",
            Ide::Windsurf => "Windsurf",
            Ide::Zed => "Zed",
            Ide::SublimeText => "Sublime Text",
            Ide::Phpstorm => "PhpStorm",
            Ide::Webstorm => "WebStorm",
            Ide::Goland => "GoLand",
            Ide::Rustrover => "RustRover",
            Ide::IntellijIdea => "IntelliJ IDEA",
        }
    }

    #[cfg(not(target_os = "macos"))]
    pub(super) fn cli_command(self) -> &'static str {
        match self {
            Ide::Vscode => "code",
            Ide::Vscodium => "codium",
            Ide::Cursor => "cursor",
            Ide::Windsurf => "windsurf",
            Ide::Zed => "zed",
            Ide::SublimeText => "subl",
            Ide::Phpstorm => "phpstorm",
            Ide::Webstorm => "webstorm",
            Ide::Goland => "goland",
            Ide::Rustrover => "rustrover",
            Ide::IntellijIdea => "idea",
        }
    }

    pub fn is_installed(self) -> bool {
        platform::command(self).is_some()
    }

    pub fn open(self, path: &str) -> crate::error::Result<()> {
        validate_open_path(path)?;
        // An editor can disappear between showing the menu and opening a project.
        let mut command = platform::command(self).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("{} not found", self.display_name()),
            )
        })?;
        command.arg(path);
        #[cfg(target_os = "macos")]
        if !command.status()?.success() {
            return Err(
                std::io::Error::other(format!("Failed to open {}", self.display_name())).into(),
            );
        }
        #[cfg(not(target_os = "macos"))]
        command.spawn()?;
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
