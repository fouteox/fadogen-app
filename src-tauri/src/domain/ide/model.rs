//! IDE domain model.

use serde::{Deserialize, Serialize};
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

    pub fn is_installed(self) -> bool {
        let check_cmd = if cfg!(windows) { "where" } else { "which" };
        Command::new(check_cmd)
            .arg(self.cli_command())
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }

    pub fn open(self, path: &str) -> crate::error::Result<()> {
        Command::new(self.cli_command()).arg(path).spawn()?;
        Ok(())
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IdeInfo {
    pub id: Ide,
    pub display_name: String,
}
