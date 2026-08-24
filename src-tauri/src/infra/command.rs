//! Cross-platform command creation with hidden console on Windows.

use std::process::Command;

/// Creates a `Command` that won't open a visible console window on Windows.
///
/// On Windows release builds, spawning a console process from a GUI app
/// (windows_subsystem = "windows") creates a visible console window.
/// This function sets the `CREATE_NO_WINDOW` creation flag to prevent that.
pub fn silent_cmd(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

/// Async variant of [`silent_cmd`] so potentially long subprocesses
/// (e.g. `podman machine start` booting the Machine) don't block a tokio worker.
pub fn silent_async_cmd(program: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut cmd = tokio::process::Command::new(program);
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}
