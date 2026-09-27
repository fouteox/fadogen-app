//! What the shell integration leaves to the user.

use serde::Serialize;
use std::path::PathBuf;

/// A startup file the user has to complete by hand for the shims directory
/// to come first on PATH in their terminals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ShellWarning {
    /// The file that takes the line, `None` for a shell whose startup
    /// files the app does not know.
    pub path: Option<PathBuf>,
    /// The exact line to add, or the directory to put first on PATH when
    /// the shell is unknown.
    pub line: String,
    pub reason: ShellWarningReason,
}

/// Why the app did not write the line itself. Only the Unix integration
/// writes startup files, so no warning exists on Windows, whose integration
/// is the user `Path`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ShellWarningReason {
    /// The login shell is not a covered shell. The user says when the line
    /// is in place, for this shell only.
    #[cfg(unix)]
    UncoveredShell {
        /// The shell, named as its binary is.
        shell: String,
    },
    /// The file is a symlink, owned by a dotfile manager or a read-only
    /// store.
    #[cfg(unix)]
    Symlink,
    /// The file could not be read.
    #[cfg(unix)]
    Unreadable { detail: String },
    /// The file could not be written.
    #[cfg(unix)]
    Unwritable { detail: String },
    /// `nu` did not name its vendor autoload directory: it is missing,
    /// failed or did not answer in time.
    #[cfg(unix)]
    NuUnanswered,
}

impl ShellWarningReason {
    /// The uncovered login shell the warning is about, if it is about one.
    pub fn uncovered_shell(&self) -> Option<&str> {
        match *self {
            #[cfg(unix)]
            Self::UncoveredShell { ref shell } => Some(shell),
            #[cfg(unix)]
            _ => None,
        }
    }
}

impl ShellWarning {
    /// Whether its file, read through a symlink, now holds the line as a
    /// line of its own, indented or not: a comment or a longer line that
    /// quotes it runs nothing.
    fn line_in_place(&self) -> bool {
        self.path
            .as_deref()
            .and_then(|path| std::fs::read(path).ok())
            .is_some_and(|content| {
                String::from_utf8_lossy(&content)
                    .lines()
                    .any(|line| line.trim() == self.line)
            })
    }
}

/// The uncovered login shell among `warnings`, the one "Done" is said for.
pub fn uncovered_shell(warnings: &[ShellWarning]) -> Option<&str> {
    warnings
        .iter()
        .find_map(|warning| warning.reason.uncovered_shell())
}

/// The warnings still owed: those whose file does not hold the line yet,
/// less the uncovered shell the user said was done, `dismissed_shell`.
pub fn outstanding(warnings: &[ShellWarning], dismissed_shell: Option<&str>) -> Vec<ShellWarning> {
    warnings
        .iter()
        .filter(|warning| !warning.line_in_place())
        .filter(|warning| {
            dismissed_shell.is_none() || warning.reason.uncovered_shell() != dismissed_shell
        })
        .cloned()
        .collect()
}

#[cfg(all(unix, test))]
mod tests {
    use super::*;

    /// Only a line the shell runs counts: a comment, or a longer line that
    /// quotes the command, leaves the warning owed.
    #[test]
    fn the_line_counts_only_as_a_whole_line() {
        let temp = tempfile::TempDir::new().unwrap();
        let rc = temp.path().join(".zshrc");
        let line = "if [ -r '/app/env' ]; then . '/app/env'; fi";
        let warnings = [ShellWarning {
            path: Some(rc.clone()),
            line: line.into(),
            reason: ShellWarningReason::Symlink,
        }];

        for owed in [format!("# {line}\n"), format!("echo \"{line}\"\n")] {
            std::fs::write(&rc, &owed).unwrap();
            assert_eq!(outstanding(&warnings, None), warnings, "{owed}");
        }
        std::fs::write(&rc, format!("export FOO=bar\n  {line}\n")).unwrap();
        assert_eq!(outstanding(&warnings, None), vec![]);
    }

    fn uncovered(shell: &str) -> ShellWarning {
        ShellWarning {
            path: None,
            line: "/app/shell/bin".into(),
            reason: ShellWarningReason::UncoveredShell {
                shell: shell.into(),
            },
        }
    }

    /// "Done" holds for the login shell it was said for, and a new login
    /// shell brings the warning back.
    #[test]
    fn a_dismissed_uncovered_shell_is_owed_until_the_login_shell_changes() {
        assert_eq!(outstanding(&[uncovered("tcsh")], Some("tcsh")), vec![]);
        assert_eq!(
            outstanding(&[uncovered("elvish")], Some("tcsh")),
            vec![uncovered("elvish")]
        );
        assert_eq!(
            outstanding(&[uncovered("tcsh")], None),
            vec![uncovered("tcsh")]
        );
    }
}
