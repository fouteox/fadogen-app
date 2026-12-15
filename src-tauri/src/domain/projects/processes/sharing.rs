use super::{Records, Status, Supervisor};
use crate::domain::services::core::supervised::{PortHolders, port_holders};
use parking_lot::Mutex;
use std::io;
use std::path::Path;
use std::sync::{Arc, Weak};

const VITE: &str = "dev:vite";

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
    generation: Arc<()>,
}

impl Drop for Pause {
    fn drop(&mut self) {
        let Some(records) = self.records.upgrade() else {
            return;
        };
        let mut records = records.lock();
        if let Some(record) = records.get_mut(&self.id).and_then(|p| p.get_mut(VITE))
            && Arc::ptr_eq(&record.generation, &self.generation)
            && record.status == Status::Paused
            && let Err(error) = record.restart(&self.id, VITE)
        {
            log::error!("Could not resume Vite: {error}");
        }
    }
}

impl Supervisor {
    pub fn pause_vite(&self, id: &str, text: &str) -> Option<Pause> {
        let port = local_port(text)?;
        let mut records = self.records.lock();
        let record = records.get_mut(id)?.get_mut(VITE)?;
        let process = record.running.as_ref()?;
        if port_holders(&process.group, port) != PortHolders::Server {
            return None;
        }
        record.stop();
        record.status = Status::Paused;
        Some(Pause {
            records: Arc::downgrade(&self.records),
            id: id.into(),
            generation: record.generation.clone(),
        })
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

    #[test]
    #[ignore = "Child process of the Vite ownership test"]
    fn vite_listener() {
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(
            std::env::var_os("VITE_TEST_ADDRESS").unwrap(),
            format!("https://{}", socket.local_addr().unwrap()),
        )
        .unwrap();
        std::thread::sleep(std::time::Duration::from_secs(30));
    }

    async fn pause_listener(processes: &Supervisor, marker: &Path) -> Pause {
        use std::time::Duration;
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let Ok(url) = std::fs::read_to_string(marker)
                    && let Some(pause) = processes.pause_vite("site", &url)
                {
                    return pause;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("Vite must own the listener before it is paused")
    }

    #[tokio::test]
    async fn pause_resumes_only_the_process_that_was_sharing() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("hot");
        let processes = Supervisor::default();
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "domain::projects::processes::sharing::tests::vite_listener",
        ])
        .env("VITE_TEST_ADDRESS", &marker);
        processes.start("site", VITE, cmd, None).unwrap();
        let foreign = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}", foreign.local_addr().unwrap());
        assert!(processes.pause_vite("site", &url).is_none());
        let guard = pause_listener(&processes, &marker).await;
        assert_eq!(processes.views("site")[0].status, Status::Paused);
        drop(guard);
        let guard = pause_listener(&processes, &marker).await;
        processes.stop("site", None);
        drop(guard);
        assert!(processes.views("site").is_empty());
    }
}
