//! Cross-platform command creation with hidden console on Windows.

use std::process::Command;

/// Creates a `Command` that won't open a visible console window on Windows.
///
/// On Windows release builds, spawning a console process from a GUI app
/// (windows_subsystem = "windows") creates a visible console window.
/// This function sets the `CREATE_NO_WINDOW` creation flag to prevent that.
pub fn silent_cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let cmd = Command::new(program);
    #[cfg(windows)]
    let cmd = {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

        let mut cmd = cmd;
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    };
    cmd
}

/// Async variant of [`silent_cmd`] so potentially long subprocesses
/// (e.g. `podman machine start` booting the Machine) don't block a tokio worker.
pub fn silent_async_cmd(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    silent_cmd(program).into()
}

/// Removes ANSI escape sequences (colors, styles, cursor moves) from CLI
/// output so it can be shown to the user as plain text.
pub fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        // CSI sequence: ESC [ <params> <final byte in 0x40..=0x7e>
        if chars.next_if_eq(&'[').is_some() {
            for c in chars.by_ref() {
                if ('\x40'..='\x7e').contains(&c) {
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool that vp runs may color its diagnostics despite `NO_COLOR`, and
    /// the app shows that text verbatim in its error banner.
    #[test]
    fn strip_ansi_removes_color_and_style_sequences() {
        let colored = "\x1b[1m\x1b[31merror:\x1b[39m\x1b[0m yarn v1.0.0 is not installed";
        assert_eq!(strip_ansi(colored), "error: yarn v1.0.0 is not installed");
    }

    #[test]
    fn strip_ansi_leaves_plain_text_untouched() {
        assert_eq!(
            strip_ansi("Installed yarn v4.18.0"),
            "Installed yarn v4.18.0"
        );
    }
}
