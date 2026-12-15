use super::{Records, Status, Supervisor};
use crate::domain::services::core::supervised::{PortHolders, port_holders};
use parking_lot::Mutex;
use std::io;
use std::path::Path;
use std::sync::{Arc, Weak};

fn local_port(text: &str) -> Option<u16> {
    let url = tauri::Url::parse(text.trim()).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    let host = url.host_str()?.trim_end_matches('.');
    let local = host == "localhost"
        || host.ends_with(".localhost")
        || host
            .trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    local.then(|| url.port_or_known_default()).flatten()
}

pub async fn hot(root: &Path) -> io::Result<Option<String>> {
    match tokio::fs::read_to_string(root.join("public/hot")).await {
        Ok(text) => Ok(local_port(&text).map(|_| text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// A tunnel owns the pause. An explicit stop or a new process generation
/// cancels the restart, including during shutdown and mode changes.
pub struct Pause {
    records: Weak<Mutex<Records>>,
    id: String,
    name: String,
    generation: Arc<()>,
}

impl Drop for Pause {
    fn drop(&mut self) {
        let Some(records) = self.records.upgrade() else {
            return;
        };
        let mut records = records.lock();
        if let Some(record) = records
            .get_mut(&self.id)
            .and_then(|p| p.get_mut(&self.name))
            && Arc::ptr_eq(&record.generation, &self.generation)
            && record.status == Status::Paused
            && let Err(error) = record.restart(&self.id, &self.name)
        {
            log::error!("Could not resume Vite: {error}");
        }
    }
}

impl Supervisor {
    fn pause(&self, id: &str, name: &str) -> Option<Pause> {
        let mut records = self.records.lock();
        let record = records.get_mut(id)?.get_mut(name)?;
        record.running.as_ref()?;
        record.stop();
        record.status = Status::Paused;
        Some(Pause {
            records: Arc::downgrade(&self.records),
            id: id.into(),
            name: name.into(),
            generation: record.generation.clone(),
        })
    }

    pub fn pause_vite(&self, id: &str, text: &str) -> Option<Pause> {
        let port = local_port(text)?;
        let name = self
            .records
            .lock()
            .get(id)?
            .iter()
            .find_map(|(name, record)| {
                if name != "dev:vite" {
                    return None;
                }
                let process = record.running.as_ref()?;
                (port_holders(&process.group, port) == PortHolders::Server).then(|| name.clone())
            })?;
        self.pause(id, &name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_local_web_asset_server_needs_a_warning() {
        for url in [
            "https://localhost:5173",
            "http://127.0.0.1:5173/",
            "https://[::1]:5173",
            "https://shop.dev.localhost:5173\n",
        ] {
            assert_eq!(local_port(url), Some(5173), "{url}");
        }
        for url in [
            "http://localhost.example.com",
            "https://cdn.test/?localhost",
            "file:///localhost",
            "https://localhost@external.test:5173",
        ] {
            assert_eq!(local_port(url), None, "{url}");
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pause_resumes_only_the_process_that_was_sharing() {
        let processes = Supervisor::default();
        let mut cmd = std::process::Command::new("/bin/sh");
        cmd.args(["-c", "sleep 30"]);
        processes.start("site", "dev:vite", cmd, None).unwrap();
        let guard = processes.pause("site", "dev:vite").unwrap();
        assert_eq!(processes.views("site")[0].status, Status::Paused);
        drop(guard);
        assert!(processes.is_running("site", "dev:vite"));
        let guard = processes.pause("site", "dev:vite").unwrap();
        processes.stop("site", None);
        drop(guard);
        assert!(processes.views("site").is_empty());
    }
}
