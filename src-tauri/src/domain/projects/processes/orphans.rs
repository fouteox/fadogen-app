//! Windows jobs close with the app. Unix groups need a launch identity that
//! survives the death of both the app and a group's original leader.
use crate::infra::error::Result;
use crate::infra::{
    files::{Mode, install_file},
    paths,
};
use std::ffi::OsStr;
use uuid::Uuid;

pub const OWNER: &str = "FADOGEN_PROCESS_SESSION";

fn owns<'a>(environment: impl IntoIterator<Item = &'a OsStr>, session: Uuid) -> bool {
    let marker = format!("{OWNER}={session}");
    environment
        .into_iter()
        .any(|entry| entry == OsStr::new(&marker))
}

fn sweep(session: Uuid) -> Result<()> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
    let mut system = System::new().map_err(std::io::Error::other)?;
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_environ(UpdateKind::Always),
    );
    for process in system.processes().values() {
        if owns(
            process.environ().iter().map(|value| value.as_os_str()),
            session,
        ) && !process.kill()
        {
            log::warn!("Failed to stop orphan process {}", process.pid());
        }
    }
    Ok(())
}

pub fn begin() -> Result<Uuid> {
    let path = paths::app_data_dir()?.join("process-session");
    match std::fs::read_to_string(&path) {
        Ok(previous) => {
            if let Ok(session) = Uuid::parse_str(&previous) {
                sweep(session)?;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let session = Uuid::new_v4();
    install_file(&path, session.to_string().as_bytes(), Mode::Regular)?;
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_previous_app_session_is_eligible_for_cleanup() {
        let session = Uuid::new_v4();
        let marker = format!("{OWNER}={session}");
        assert!(owns(
            [OsStr::new("PATH=/usr/bin"), OsStr::new(&marker)],
            session
        ));
        assert!(!owns([OsStr::new(&marker)], Uuid::new_v4()));
        assert!(!owns([OsStr::new(&format!("OTHER_{marker}"))], session));
    }
}
