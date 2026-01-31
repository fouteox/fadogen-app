//! Shell integration types and models.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Supported shell types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellType {
    Zsh,
    Bash,
    Fish,
}

impl ShellType {
    /// Returns the configuration file path for this shell type.
    pub fn config_path(&self, home: &Path) -> PathBuf {
        match self {
            Self::Zsh => home.join(".zshenv"),
            Self::Bash => home.join(".bash_profile"),
            Self::Fish => home.join(".config/fish/conf.d/spin.fish"),
        }
    }
}

impl std::fmt::Display for ShellType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::Zsh => "zsh",
            Self::Bash => "bash",
            Self::Fish => "fish",
        };
        f.write_str(name)
    }
}

/// Information about the user's shell.
#[derive(Debug, Clone)]
pub struct ShellInfo {
    pub shell_type: ShellType,
    pub config_path: PathBuf,
}

/// Status of shell integration for frontend display.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellIntegrationStatus {
    /// Whether shell integration is currently enabled.
    pub is_enabled: bool,
    /// Detected shell type (zsh, bash, fish).
    pub shell_type: Option<String>,
    /// Path to the shell configuration file.
    pub config_file: Option<String>,
    /// Path to the bin directory added to PATH.
    pub bin_directory: String,
}
