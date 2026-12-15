//! Cloudflared tunnel management.
//!
//! Handles starting/stopping cloudflared Quick Tunnels (trycloudflare.com).

use super::model::{RunningTunnel, TunnelState};
use crate::domain::projects::DevMode;
use crate::domain::projects::Project;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::{command::silent_cmd, paths, pid};
use crate::shared::constants::events;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events as typed_events;
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::Stdio;
use std::sync::Arc;
use tokio::sync::RwLock;

/// Starts a Quick Tunnel for a project.
/// Returns the public URL on success.
pub async fn start_tunnel_internal(
    emitter: &EventEmitter,
    project_id: &str,
    target_url: &str,
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) -> Result<(String, u32, tokio::sync::oneshot::Receiver<()>)> {
    {
        let tunnels = running_tunnels.read().await;
        if tunnels.contains_key(project_id) {
            return Err(ServiceError::TunnelAlreadyActive(project_id.to_string()));
        }
    }

    let binary_path = paths::cloudflared_binary_path()?;
    if !binary_path.exists() {
        return Err(ServiceError::CloudflaredNotFound);
    }

    emitter.emit_serialized(
        events::TUNNEL_STATE,
        &typed_events::TunnelStateChanged {
            project_id: project_id.to_string(),
            state: TunnelState::Starting,
        },
    );

    info!(
        "[Cloudflared] Starting tunnel for project {} -> {}",
        project_id, target_url
    );

    let resolved_url = resolve_tunnel_target_url(target_url);

    #[cfg(windows)]
    if resolved_url != target_url {
        debug!(
            "[Cloudflared] Resolved target URL for Windows: {} -> {}",
            target_url, resolved_url
        );
    }

    let mut cmd = silent_cmd(&binary_path);
    cmd.args(["tunnel", "--url", &resolved_url, "--no-tls-verify"]);

    #[cfg(windows)]
    if resolved_url != target_url
        && let Some(origin_host) = extract_origin_host(target_url)
    {
        cmd.args(["--origin-server-name", origin_host]);
    }

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| ServiceError::TunnelStartFailed(format!("spawn failed: {}", e)))?;

    let pid_num = child.id();
    let pid_name = tunnel_pid_name(project_id);
    let _ = pid::write_pid_file(&pid_name, pid_num);

    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| ServiceError::TunnelStartFailed("no stderr".into()))?;

    let (tx, rx) = tokio::sync::oneshot::channel::<std::result::Result<String, String>>();
    let (exit_tx, exit_rx) = tokio::sync::oneshot::channel::<()>();

    let project_id_clone = project_id.to_string();

    std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        let mut tx = Some(tx);
        let mut url_found = false;
        let short_id = truncate_id(&project_id_clone);

        for line in reader.lines().map_while(|r| r.ok()) {
            debug!("[Cloudflared {}] {}", short_id, line);

            if !url_found {
                if let Some(url) = extract_tunnel_url(&line) {
                    url_found = true;
                    if let Some(tx) = tx.take() {
                        let _ = tx.send(Ok(url));
                    }
                } else if line.contains("failed") || line.contains("error") {
                    let lower = line.to_lowercase();
                    if (lower.contains("failed to connect") || lower.contains("unable to"))
                        && let Some(tx) = tx.take()
                    {
                        let _ = tx.send(Err(line));
                    }
                }
            }
        }

        if let Some(tx) = tx.take() {
            let _ = tx.send(Err("cloudflared process exited before providing URL".into()));
        }

        // The process exited: signal the async supervisor to reconcile. The reader
        // thread deliberately does NOT emit Idle itself, it cannot remove the map
        // entry, reap the child, or clean up the PID file and proxy config, so
        // doing so would leave a zombie tunnel still reported as Running.
        let _ = exit_tx.send(());
    });

    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for _line in reader.lines().map_while(|r| r.ok()) {}
        });
    }

    let result = tokio::time::timeout(std::time::Duration::from_secs(60), rx).await;

    let fail = |child: &mut std::process::Child, error: String, app_error: ServiceError| {
        let _ = child.kill();
        // Reap it: `std::process::Child` is not reaped on drop, so without this
        // the killed cloudflared lingers as a zombie until the app exits.
        let _ = child.wait();
        let _ = pid::remove_pid_file(&pid_name);
        emitter.emit_serialized(
            events::TUNNEL_STATE,
            &typed_events::TunnelStateChanged {
                project_id: project_id.to_string(),
                state: TunnelState::Failed { error },
            },
        );
        app_error
    };

    match result {
        Ok(Ok(Ok(url))) => {
            if let Some(hostname) = extract_hostname(&url) {
                crate::infra::dns::wait_for_tunnel_ready(&hostname, 20, 250).await;
            }

            info!("[Cloudflared] Tunnel ready: {} -> {}", url, target_url);

            emitter.emit_serialized(
                events::TUNNEL_STATE,
                &typed_events::TunnelStateChanged {
                    project_id: project_id.to_string(),
                    state: TunnelState::Running { url: url.clone() },
                },
            );

            let mut tunnels = running_tunnels.write().await;
            tunnels.insert(
                project_id.to_string(),
                RunningTunnel {
                    child,
                    pid: pid_num,
                    public_url: url.clone(),
                },
            );

            Ok((url, pid_num, exit_rx))
        }
        Ok(Ok(Err(err_msg))) => {
            error!("[Cloudflared] Tunnel startup failed: {}", err_msg);
            Err(fail(
                &mut child,
                err_msg.clone(),
                ServiceError::TunnelStartFailed(err_msg),
            ))
        }
        Ok(Err(_)) => Err(fail(
            &mut child,
            "Tunnel process exited unexpectedly".into(),
            ServiceError::TunnelStartFailed("cloudflared process exited unexpectedly".into()),
        )),
        Err(_) => {
            error!("[Cloudflared] Tunnel startup timed out after 60s");
            Err(fail(
                &mut child,
                "Tunnel startup timed out".into(),
                ServiceError::TunnelTimeout,
            ))
        }
    }
}

/// Stops a tunnel for a specific project.
pub async fn stop_tunnel_internal(
    emitter: &EventEmitter,
    project_id: &str,
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) {
    let Some(mut tunnel) = running_tunnels.write().await.remove(project_id) else {
        return;
    };

    emitter.emit_serialized(
        events::TUNNEL_STATE,
        &typed_events::TunnelStateChanged {
            project_id: project_id.to_string(),
            state: TunnelState::Stopping,
        },
    );

    info!("[Cloudflared] Stopping tunnel for project {}", project_id);

    let pid_name = tunnel_pid_name(project_id);
    let _ = tokio::task::spawn_blocking(move || {
        crate::domain::services::core::process::graceful_stop(&mut tunnel.child, tunnel.pid);
        let _ = pid::remove_pid_file(&pid_name);
    })
    .await;

    emitter.emit_serialized(
        events::TUNNEL_STATE,
        &typed_events::TunnelStateChanged {
            project_id: project_id.to_string(),
            state: TunnelState::Idle,
        },
    );

    info!("[Cloudflared] Tunnel stopped for project {}", project_id);
}

/// Reconciles a tunnel that exited on its own (cloudflared crashed or was killed
/// out-of-band). Mirrors [`stop_tunnel_internal`]: removes the map entry, reaps
/// the child, deletes the PID file, and emits `Idle`. Returns `true` if the
/// tunnel was still registered, an unexpected exit now cleaned up, or `false`
/// if it had already been stopped deliberately (nothing to do).
pub async fn reconcile_exited_tunnel(
    emitter: &EventEmitter,
    project_id: &str,
    expected_pid: u32,
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) -> bool {
    // Remove-and-act, but only for the exact instance that exited. If the entry is
    // gone (stopped deliberately) or carries a different pid (a newer tunnel was
    // started under the same project after a stop), this is a stale supervisor and
    // it must not touch the live tunnel.
    let mut map = running_tunnels.write().await;
    if map.get(project_id).is_none_or(|t| t.pid != expected_pid) {
        return false;
    }
    let Some(mut tunnel) = map.remove(project_id) else {
        return false;
    };
    drop(map);

    warn!(
        "[Cloudflared] Tunnel for project {} exited unexpectedly, cleaning up",
        project_id
    );

    let pid_name = tunnel_pid_name(project_id);
    let _ = tokio::task::spawn_blocking(move || {
        crate::domain::services::core::process::graceful_stop(&mut tunnel.child, tunnel.pid);
        let _ = pid::remove_pid_file(&pid_name);
    })
    .await;

    emitter.emit_serialized(
        events::TUNNEL_STATE,
        &typed_events::TunnelStateChanged {
            project_id: project_id.to_string(),
            state: TunnelState::Idle,
        },
    );

    true
}

/// Stops all running tunnels (called during app shutdown).
pub async fn stop_all_tunnels_internal(
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) {
    let tunnels: Vec<(String, RunningTunnel)> = running_tunnels.write().await.drain().collect();

    let handles: Vec<_> = tunnels
        .into_iter()
        .map(|(project_id, mut tunnel)| {
            tokio::task::spawn_blocking(move || {
                info!(
                    "[Cloudflared] Shutting down tunnel for project {}",
                    project_id
                );
                crate::domain::services::core::process::graceful_stop(
                    &mut tunnel.child,
                    tunnel.pid,
                );
                let _ = pid::remove_pid_file(&tunnel_pid_name(&project_id));
            })
        })
        .collect();

    for h in handles {
        let _ = h.await;
    }

    crate::domain::services::caddy::remove_all_tunnel_caddyfiles();
}

/// A tunnel Caddyfile is built for PHP-FPM only, so it cannot serve a
/// project that runs in a pod: opening a tunnel for a CONTAINER project is
/// refused with a typed error until the tunnels learn to target the pods
/// (ADR 0025). A native project is unaffected by what its neighbours run.
pub fn require_tunnels_available(project: &Project) -> Result<()> {
    match project.mode {
        DevMode::Native => Ok(()),
        DevMode::Container => Err(ServiceError::TunnelUnavailableInContainerMode),
    }
}

/// Routes a tunnel's reverse-proxy config through the Proxy local: writes the
/// tunnel Caddyfile and reloads Caddy. This is what makes the public tunnel URL
/// actually resolve to the project.
pub async fn apply_tunnel_config(
    project: &Project,
    hostname: &str,
    password_hash: Option<&str>,
    default_php: &str,
) -> Result<()> {
    use crate::domain::services::caddy;
    caddy::write_tunnel_caddyfile(project, hostname, password_hash, default_php)?;
    caddy::reload_caddy_internal().await?;
    Ok(())
}

/// Best-effort teardown of a tunnel's reverse-proxy config, the inverse of
/// [`apply_tunnel_config`]. Errors are swallowed: it runs on stop/cleanup paths
/// where a missing or already-removed config is not fatal.
pub async fn remove_tunnel_config(project: &crate::domain::projects::Project) {
    use crate::domain::services::caddy;
    let _ = caddy::remove_tunnel_caddyfile(project);
    let _ = caddy::reload_caddy_internal().await;
}

/// Truncates a project ID to at most 8 characters (for log prefixes and PID file names).
fn truncate_id(project_id: &str) -> &str {
    &project_id[..8.min(project_id.len())]
}

/// Builds the PID file name for a tunnel process.
fn tunnel_pid_name(project_id: &str) -> String {
    format!("cloudflared-{}", truncate_id(project_id))
}

/// Strips the scheme (`https://` or `http://`) from a URL, returning the rest.
fn strip_scheme(url: &str) -> Option<(&str, &str)> {
    for scheme in ["https://", "http://"] {
        if let Some(rest) = url.strip_prefix(scheme) {
            return Some((&url[..scheme.len()], rest));
        }
    }
    None
}

/// On Windows, replaces the hostname in a target URL with 127.0.0.1.
///
/// Windows' DNS resolver does not resolve subdomains of `.localhost`
/// (e.g., `foo.dev.localhost`), causing cloudflared to fail with
/// "no such host". Since `--url` is only used for the TCP destination
/// (not the Host header), replacing with 127.0.0.1 is safe.
fn resolve_tunnel_target_url(url: &str) -> String {
    #[cfg(windows)]
    {
        if let Some((scheme, rest)) = strip_scheme(url) {
            let after_host = rest.find('/').map(|i| &rest[i..]).unwrap_or("");
            let host_part = rest.split('/').next().unwrap_or("");
            return match host_part.rsplit_once(':') {
                Some((_, port)) => format!("{}127.0.0.1:{}{}", scheme, port, after_host),
                None => format!("{}127.0.0.1{}", scheme, after_host),
            };
        }
        url.to_string()
    }
    #[cfg(not(windows))]
    {
        url.to_string()
    }
}

/// Extracts the authority (host + optional port, no scheme or path) from a URL.
pub fn extract_hostname(url: &str) -> Option<String> {
    let (_, rest) = strip_scheme(url)?;
    let authority = rest.split('/').next()?;
    Some(authority.to_string())
}

/// Extracts just the hostname (no port, no scheme, no path) from a URL.
/// Used on Windows to set `--origin-server-name` for cloudflared.
#[cfg(any(windows, test))]
fn extract_origin_host(url: &str) -> Option<&str> {
    let (_, rest) = strip_scheme(url)?;
    let authority = rest.split('/').next()?;
    Some(authority.split(':').next().unwrap_or(authority))
}

/// Extracts a trycloudflare.com tunnel URL from a log line.
pub fn extract_tunnel_url(line: &str) -> Option<String> {
    let https_idx = line.find("https://")?;
    let url_start = &line[https_idx..];

    let url_end = url_start
        .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == '>')
        .unwrap_or(url_start.len());
    let url = &url_start[..url_end];

    if url.contains(".trycloudflare.com") {
        Some(url.to_string())
    } else {
        None
    }
}

/// Generates a random sharing password.
/// 12 characters, A-Z/a-z/0-9, with at least one uppercase, one lowercase, one digit.
pub fn generate_sharing_password() -> Result<String> {
    const CHARSET_UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const CHARSET_LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const CHARSET_DIGIT: &[u8] = b"0123456789";
    const CHARSET_ALL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const PASSWORD_LEN: usize = 12;

    let mut bytes = [0u8; PASSWORD_LEN];
    getrandom::fill(&mut bytes)
        .map_err(|e| ServiceError::ConfigGeneration(format!("RNG failed: {e}")))?;

    let mut password: Vec<u8> = Vec::with_capacity(PASSWORD_LEN);

    password.push(CHARSET_UPPER[(bytes[0] as usize) % CHARSET_UPPER.len()]);
    password.push(CHARSET_LOWER[(bytes[1] as usize) % CHARSET_LOWER.len()]);
    password.push(CHARSET_DIGIT[(bytes[2] as usize) % CHARSET_DIGIT.len()]);

    for &b in &bytes[3..] {
        password.push(CHARSET_ALL[(b as usize) % CHARSET_ALL.len()]);
    }

    let mut shuffle_bytes = [0u8; PASSWORD_LEN];
    getrandom::fill(&mut shuffle_bytes)
        .map_err(|e| ServiceError::ConfigGeneration(format!("RNG failed: {e}")))?;
    for i in (1..PASSWORD_LEN).rev() {
        let j = (shuffle_bytes[i] as usize) % (i + 1);
        password.swap(i, j);
    }

    String::from_utf8(password)
        .map_err(|e| ServiceError::ConfigGeneration(format!("password encoding: {e}")))
}

/// Hashes a password using Caddy's built-in bcrypt.
pub fn hash_password_with_caddy(password: &str) -> Result<String> {
    let caddy_path = paths::caddy_binary_path()?;
    if !caddy_path.exists() {
        return Err(ServiceError::NotRunning("Caddy".into()));
    }

    let output = silent_cmd(&caddy_path)
        .args(["hash-password", "--plaintext", password])
        .output()
        .map_err(|e| {
            ServiceError::ConfigGeneration(format!("caddy hash-password failed: {}", e))
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(ServiceError::ConfigGeneration(format!(
            "caddy hash-password failed: {}",
            stderr
        )));
    }

    let hash = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_container_project_is_refused_a_tunnel_with_a_typed_error() {
        // The refusal follows the PROJECT, not a global mode: a native
        // project keeps its tunnel while its neighbour runs in a pod
        // (ADR 0025).
        let project = |mode| Project {
            id: "p1".into(),
            path: "/Users/dev/projects/myapp".into(),
            name: "myapp".into(),
            local_url: "https://myapp.dev.localhost".into(),
            php_version: "default".into(),
            watched_directory_id: None,
            mode,
            mode_notice_acknowledged: false,
            container_born_on: false,
            octane: false,
            sharing_password: None,
            sharing_password_hash: None,
            container_port: None,
            octane_port: None,
            octane_admin_port: None,
            process_port: None,
            manual_port: None,
            server: crate::domain::projects::server::ProjectServer::Php,
            created_at: String::new(),
            updated_at: String::new(),
        };
        assert!(require_tunnels_available(&project(DevMode::Native)).is_ok());
        assert!(matches!(
            require_tunnels_available(&project(DevMode::Container)),
            Err(ServiceError::TunnelUnavailableInContainerMode)
        ));
    }

    #[test]
    fn test_extract_tunnel_url() {
        assert_eq!(
            extract_tunnel_url("INF |  https://abc-def-123.trycloudflare.com"),
            Some("https://abc-def-123.trycloudflare.com".to_string())
        );

        assert_eq!(
            extract_tunnel_url(
                "2024-01-01 https://my-tunnel.trycloudflare.com connection registered"
            ),
            Some("https://my-tunnel.trycloudflare.com".to_string())
        );

        assert_eq!(extract_tunnel_url("some random log line without url"), None);

        assert_eq!(extract_tunnel_url("https://example.com not a tunnel"), None);
    }

    #[test]
    fn test_resolve_tunnel_target_url() {
        let result = resolve_tunnel_target_url("https://myapp.dev.localhost");
        #[cfg(windows)]
        assert_eq!(result, "https://127.0.0.1");
        #[cfg(not(windows))]
        assert_eq!(result, "https://myapp.dev.localhost");
    }

    #[test]
    fn test_resolve_tunnel_target_url_with_port() {
        let result = resolve_tunnel_target_url("https://myapp.dev.localhost:8443");
        #[cfg(windows)]
        assert_eq!(result, "https://127.0.0.1:8443");
        #[cfg(not(windows))]
        assert_eq!(result, "https://myapp.dev.localhost:8443");
    }

    #[test]
    fn test_extract_origin_host() {
        assert_eq!(
            extract_origin_host("https://myapp.dev.localhost"),
            Some("myapp.dev.localhost")
        );
        assert_eq!(
            extract_origin_host("https://myapp.dev.localhost:8443"),
            Some("myapp.dev.localhost")
        );
        assert_eq!(
            extract_origin_host("http://localhost:80/path"),
            Some("localhost")
        );
        assert_eq!(extract_origin_host("invalid"), None);
    }

    #[test]
    fn test_strip_scheme() {
        assert_eq!(
            strip_scheme("https://example.com"),
            Some(("https://", "example.com"))
        );
        assert_eq!(
            strip_scheme("http://example.com"),
            Some(("http://", "example.com"))
        );
        assert_eq!(strip_scheme("ftp://example.com"), None);
        assert_eq!(strip_scheme("invalid"), None);
    }

    #[test]
    fn test_truncate_id() {
        assert_eq!(truncate_id("abcdefghijkl"), "abcdefgh");
        assert_eq!(truncate_id("abc"), "abc");
        assert_eq!(truncate_id("12345678"), "12345678");
    }

    #[test]
    fn test_generate_sharing_password() {
        let pw = generate_sharing_password().unwrap();
        assert_eq!(pw.len(), 12);
        assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    /// An unexpectedly-exited tunnel must be fully reconciled: the map entry is
    /// removed (so status is no longer Running and a restart is allowed) and the
    /// child reaped. A second reconcile (e.g. after a deliberate stop) is a no-op.
    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_exited_tunnel_removes_entry_and_is_idempotent() {
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let tunnels = Arc::new(RwLock::new(HashMap::new()));

        // A real, short-lived child process standing in for cloudflared.
        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = child.id();
        tunnels.write().await.insert(
            "proj-1".to_string(),
            RunningTunnel {
                child,
                pid,
                public_url: "https://x.trycloudflare.com".to_string(),
            },
        );

        assert!(
            reconcile_exited_tunnel(&emitter, "proj-1", pid, tunnels.clone()).await,
            "an unexpected exit must reconcile and report it happened"
        );
        assert!(
            tunnels.read().await.is_empty(),
            "the entry must be removed so status is no longer Running"
        );

        assert!(
            !reconcile_exited_tunnel(&emitter, "proj-1", pid, tunnels.clone()).await,
            "a second reconcile (already stopped) must be a no-op"
        );
    }

    /// A stale supervisor (from a tunnel that was stopped then restarted under the
    /// same project) must NOT tear down the newer, live instance.
    #[cfg(unix)]
    #[tokio::test]
    async fn reconcile_exited_tunnel_ignores_a_newer_instance() {
        let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
        let tunnels = Arc::new(RwLock::new(HashMap::new()));

        let child = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let new_pid = child.id();
        tunnels.write().await.insert(
            "proj-1".to_string(),
            RunningTunnel {
                child,
                pid: new_pid,
                public_url: "https://new.trycloudflare.com".to_string(),
            },
        );

        // A stale supervisor reconciling its OLD pid must leave the new one alone.
        let stale_pid = new_pid.wrapping_add(1);
        assert!(
            !reconcile_exited_tunnel(&emitter, "proj-1", stale_pid, tunnels.clone()).await,
            "a stale supervisor must not reconcile a newer instance"
        );
        assert!(
            tunnels.read().await.contains_key("proj-1"),
            "the live tunnel must remain registered"
        );

        // Cleanup: remove and reap the still-running child.
        if let Some(mut t) = tunnels.write().await.remove("proj-1") {
            let _ = t.child.kill();
            let _ = t.child.wait();
        }
    }
}
