use super::{Records, Status, Supervisor};
use crate::domain::services::core::port_check::listening_socket_holders;
use crate::domain::services::core::supervised::{PortHolders, holders_of, port_holders};
use parking_lot::Mutex;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

const VITE: &str = "dev:vite";

fn local_port(text: &str) -> Option<u16> {
    let url = url::Url::parse(text.trim()).ok()?;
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

/// Where the Laravel Vite plugin writes the address of its server.
const HOT: &str = "public/hot";

pub async fn hot(root: &Path) -> io::Result<Option<String>> {
    match tokio::fs::read_to_string(root.join(HOT)).await {
        Ok(text) => Ok(local_port(&text).map(|_| text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The address in `public/hot` that no server answers once a process has
/// stopped. A forced stop cannot run the exit hook of the plugin, and a page
/// that finds the file looks for its assets on a server that is gone.
pub(super) struct Address {
    path: PathBuf,
    text: String,
}

impl Address {
    /// The address a project serves its assets from, when the processes that
    /// answer it all satisfy `stopping`, or when nothing answers it any more.
    /// The address of a server somebody else runs is not ours to withdraw.
    pub(super) fn ending_with(root: &Path, stopping: impl Fn(u32) -> bool) -> Option<Self> {
        let path = root.join(HOT);
        let text = std::fs::read_to_string(&path).ok()?;
        let sockets = listening_socket_holders(local_port(&text)?).ok()?;
        matches!(
            holders_of(sockets, stopping),
            PortHolders::Free | PortHolders::Server
        )
        .then_some(Self { path, text })
    }

    /// Removes the address, unless another server wrote its own meanwhile.
    pub(super) fn withdraw(self) {
        if std::fs::read_to_string(&self.path).is_ok_and(|text| text == self.text)
            && let Err(error) = std::fs::remove_file(&self.path)
        {
            log::warn!("Could not remove {}: {error}", self.path.display());
        }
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

    /// Starts a listener that names its own address in `public/hot`, as the
    /// Laravel Vite plugin does, and waits for that address.
    async fn start_vite(processes: &Supervisor, root: &Path) -> std::path::PathBuf {
        use std::time::Duration;
        std::fs::create_dir_all(root.join("public")).unwrap();
        let marker = root.join("public/hot");
        let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
        cmd.args([
            "--ignored",
            "--exact",
            "domain::projects::processes::sharing::tests::vite_listener",
        ])
        .current_dir(root)
        .env("VITE_TEST_ADDRESS", &marker);
        processes.start("site", VITE, cmd, None).unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while !std::fs::read_to_string(&marker).is_ok_and(|url| url.starts_with("https")) {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await
        .expect("the listener names its address");
        marker
    }

    #[tokio::test]
    async fn a_stopped_vite_leaves_no_address_behind() {
        let dir = tempfile::tempdir().unwrap();
        let processes = Supervisor::default();
        let marker = start_vite(&processes, dir.path()).await;
        processes.stop("site", Some(VITE));
        assert!(!marker.exists());

        let marker = start_vite(&processes, dir.path()).await;
        processes.stop("site", None);
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn an_address_no_server_answers_goes_with_the_next_stop() {
        let dir = tempfile::tempdir().unwrap();
        let processes = Supervisor::default();
        let marker = start_vite(&processes, dir.path()).await;
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = closed.local_addr().unwrap();
        drop(closed);
        std::fs::write(&marker, format!("https://{address}")).unwrap();
        processes.stop("site", Some(VITE));
        assert!(!marker.exists());
    }

    #[tokio::test]
    async fn the_address_of_another_server_outlives_the_stop() {
        let dir = tempfile::tempdir().unwrap();
        let processes = Supervisor::default();
        let external = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        for address in [
            format!("https://{}", external.local_addr().unwrap()),
            "https://vite.example.com".to_owned(),
        ] {
            let marker = start_vite(&processes, dir.path()).await;
            std::fs::write(&marker, &address).unwrap();
            processes.stop("site", Some(VITE));
            assert_eq!(std::fs::read_to_string(&marker).unwrap(), address);
            std::fs::remove_file(&marker).unwrap();
        }
    }
}
