//! Cloudflared tunnel management.
//!
//! Handles starting/stopping cloudflared Quick Tunnels (trycloudflare.com).

use super::model::{RunningTunnel, TunnelState};
use crate::error::{AppError, Result};
use crate::infrastructure::{paths, pid};
use log::{debug, error, info, warn};
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tauri::Emitter;
use tokio::sync::RwLock;

/// Starts a Quick Tunnel for a project.
/// Returns the public URL on success.
pub async fn start_tunnel_internal(
    app: &tauri::AppHandle,
    project_id: &str,
    target_url: &str,
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) -> Result<String> {
    // Check no tunnel already active for this project
    {
        let tunnels = running_tunnels.read().await;
        if tunnels.contains_key(project_id) {
            return Err(AppError::TunnelAlreadyActive(project_id.to_string()));
        }
    }

    // Verify cloudflared binary exists
    let binary_path = paths::cloudflared_binary_path()?;
    if !binary_path.exists() {
        return Err(AppError::CloudflaredNotFound);
    }

    // Emit Starting state
    let _ = app.emit(
        "tunnel:state",
        serde_json::json!({
            "projectId": project_id,
            "state": TunnelState::Starting,
        }),
    );

    info!(
        "[Cloudflared] Starting tunnel for project {} -> {}",
        project_id, target_url
    );

    // Spawn cloudflared
    let mut child = Command::new(&binary_path)
        .args(["tunnel", "--url", target_url, "--no-tls-verify"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| AppError::TunnelStartFailed(format!("spawn failed: {}", e)))?;

    let pid_num = child.id();
    let pid_name = format!("cloudflared-{}", &project_id[..8.min(project_id.len())]);
    let _ = pid::write_pid_file(&pid_name, pid_num);

    // Read stderr to find the public URL
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| AppError::TunnelStartFailed("no stderr".into()))?;

    let (tx, rx) = tokio::sync::oneshot::channel::<std::result::Result<String, String>>();

    let project_id_clone = project_id.to_string();
    let app_clone = app.clone();

    // Stderr reader thread: parse URL and monitor process
    std::thread::spawn(move || {
        let reader = BufReader::new(stderr);
        let mut tx = Some(tx);
        let mut url_found = false;

        for line in reader.lines().map_while(|r| r.ok()) {
            debug!("[Cloudflared {}] {}", &project_id_clone[..8.min(project_id_clone.len())], line);

            // Try to extract tunnel URL before we've found one
            if !url_found {
                if let Some(url) = extract_tunnel_url(&line) {
                    url_found = true;
                    if let Some(tx) = tx.take() {
                        let _ = tx.send(Ok(url));
                    }
                } else if line.contains("failed") || line.contains("error") {
                    // Check for startup failure
                    if line.to_lowercase().contains("failed to connect")
                        || line.to_lowercase().contains("unable to")
                    {
                        if let Some(tx) = tx.take() {
                            let _ = tx.send(Err(line));
                        }
                    }
                }
            }
        }

        // Stream ended (process exited)
        if let Some(tx) = tx.take() {
            let _ = tx.send(Err("cloudflared process exited before providing URL".into()));
        }

        // If process crashed after URL was found, emit Idle
        if url_found {
            warn!(
                "[Cloudflared] Tunnel for project {} exited unexpectedly",
                project_id_clone
            );
            let _ = app_clone.emit(
                "tunnel:state",
                serde_json::json!({
                    "projectId": project_id_clone,
                    "state": TunnelState::Idle,
                }),
            );
        }
    });

    // Drain stdout in background
    if let Some(stdout) = child.stdout.take() {
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for _line in reader.lines().map_while(|r| r.ok()) {
                // Discard stdout
            }
        });
    }

    // Wait for URL with timeout
    let result = tokio::time::timeout(std::time::Duration::from_secs(60), rx).await;

    match result {
        Ok(Ok(Ok(url))) => {
            // Wait for DNS propagation (best-effort, ~5s max)
            if let Some(hostname) = extract_hostname(&url) {
                crate::infrastructure::dns::wait_for_dns_propagation(&hostname, 20, 250).await;
            }

            info!("[Cloudflared] Tunnel ready: {} -> {}", url, target_url);

            let _ = app.emit(
                "tunnel:state",
                serde_json::json!({
                    "projectId": project_id,
                    "state": TunnelState::Running { url: url.clone() },
                }),
            );

            // Store running tunnel
            let mut tunnels = running_tunnels.write().await;
            tunnels.insert(
                project_id.to_string(),
                RunningTunnel {
                    child,
                    pid: pid_num,
                    project_id: project_id.to_string(),
                    public_url: url.clone(),
                },
            );

            Ok(url)
        }
        Ok(Ok(Err(err_msg))) => {
            // Process reported an error
            error!("[Cloudflared] Tunnel startup failed: {}", err_msg);
            let _ = child.kill();
            let _ = pid::remove_pid_file(&pid_name);

            let _ = app.emit(
                "tunnel:state",
                serde_json::json!({
                    "projectId": project_id,
                    "state": TunnelState::Failed { error: err_msg.clone() },
                }),
            );

            Err(AppError::TunnelStartFailed(err_msg))
        }
        Ok(Err(_)) => {
            // Channel dropped (thread panicked or exited)
            let _ = child.kill();
            let _ = pid::remove_pid_file(&pid_name);

            let _ = app.emit(
                "tunnel:state",
                serde_json::json!({
                    "projectId": project_id,
                    "state": TunnelState::Failed { error: "Tunnel process exited unexpectedly".to_string() },
                }),
            );

            Err(AppError::TunnelStartFailed(
                "cloudflared process exited unexpectedly".into(),
            ))
        }
        Err(_) => {
            // Timeout
            error!("[Cloudflared] Tunnel startup timed out after 60s");
            let _ = child.kill();
            let _ = pid::remove_pid_file(&pid_name);

            let _ = app.emit(
                "tunnel:state",
                serde_json::json!({
                    "projectId": project_id,
                    "state": TunnelState::Failed { error: "Tunnel startup timed out".to_string() },
                }),
            );

            Err(AppError::TunnelTimeout)
        }
    }
}

/// Stops a tunnel for a specific project.
pub async fn stop_tunnel_internal(
    app: &tauri::AppHandle,
    project_id: &str,
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) {
    let Some(mut tunnel) = running_tunnels.write().await.remove(project_id) else {
        return;
    };

    let _ = app.emit(
        "tunnel:state",
        serde_json::json!({
            "projectId": project_id,
            "state": TunnelState::Stopping,
        }),
    );

    info!("[Cloudflared] Stopping tunnel for project {}", project_id);

    crate::domain::services::process::graceful_stop(&mut tunnel.child, tunnel.pid);

    let pid_name = format!("cloudflared-{}", &project_id[..8.min(project_id.len())]);
    let _ = pid::remove_pid_file(&pid_name);

    let _ = app.emit(
        "tunnel:state",
        serde_json::json!({
            "projectId": project_id,
            "state": TunnelState::Idle,
        }),
    );

    info!("[Cloudflared] Tunnel stopped for project {}", project_id);
}

/// Stops all running tunnels (called during app shutdown).
pub async fn stop_all_tunnels_internal(
    running_tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
) {
    let tunnels: Vec<(String, RunningTunnel)> =
        running_tunnels.write().await.drain().collect();

    for (project_id, mut tunnel) in tunnels {
        info!("[Cloudflared] Shutting down tunnel for project {}", project_id);
        crate::domain::services::process::graceful_stop(&mut tunnel.child, tunnel.pid);
        let pid_name = format!("cloudflared-{}", &project_id[..8.min(project_id.len())]);
        let _ = pid::remove_pid_file(&pid_name);
    }

    crate::domain::services::caddy::remove_all_tunnel_caddyfiles();
    crate::domain::services::traefik::remove_all_tunnel_traefik_configs();
}

/// Extracts hostname from a URL (strips scheme and path).
pub(super) fn extract_hostname(url: &str) -> Option<String> {
    let url = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let hostname = url.split('/').next()?;
    Some(hostname.to_string())
}

/// Extracts a trycloudflare.com tunnel URL from a log line.
/// Looks for `https://` followed by `.trycloudflare.com`.
pub fn extract_tunnel_url(line: &str) -> Option<String> {
    let https_idx = line.find("https://")?;
    let url_start = &line[https_idx..];

    // Find the end of the URL (whitespace or end of string)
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
pub fn generate_sharing_password() -> String {
    const CHARSET_UPPER: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";
    const CHARSET_LOWER: &[u8] = b"abcdefghijklmnopqrstuvwxyz";
    const CHARSET_DIGIT: &[u8] = b"0123456789";
    const CHARSET_ALL: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    const PASSWORD_LEN: usize = 12;

    let mut bytes = [0u8; PASSWORD_LEN];
    getrandom::fill(&mut bytes).expect("getrandom failed");

    let mut password: Vec<u8> = Vec::with_capacity(PASSWORD_LEN);

    // Ensure at least one of each type
    password.push(CHARSET_UPPER[(bytes[0] as usize) % CHARSET_UPPER.len()]);
    password.push(CHARSET_LOWER[(bytes[1] as usize) % CHARSET_LOWER.len()]);
    password.push(CHARSET_DIGIT[(bytes[2] as usize) % CHARSET_DIGIT.len()]);

    // Fill the rest
    for &b in &bytes[3..] {
        password.push(CHARSET_ALL[(b as usize) % CHARSET_ALL.len()]);
    }

    // Shuffle using Fisher-Yates with remaining randomness
    let mut shuffle_bytes = [0u8; PASSWORD_LEN];
    getrandom::fill(&mut shuffle_bytes).expect("getrandom failed");
    for i in (1..PASSWORD_LEN).rev() {
        let j = (shuffle_bytes[i] as usize) % (i + 1);
        password.swap(i, j);
    }

    String::from_utf8(password).expect("valid utf8")
}

/// Hashes a password using Caddy's built-in bcrypt.
pub fn hash_password_with_caddy(password: &str) -> Result<String> {
    let caddy_path = paths::caddy_binary_path()?;
    if !caddy_path.exists() {
        return Err(AppError::CaddyNotRunning);
    }

    let output = Command::new(&caddy_path)
        .args(["hash-password", "--plaintext", password])
        .output()
        .map_err(|e| AppError::ConfigGeneration(format!("caddy hash-password failed: {}", e)))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(AppError::ConfigGeneration(format!(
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
    fn test_extract_tunnel_url() {
        assert_eq!(
            extract_tunnel_url(
                "INF |  https://abc-def-123.trycloudflare.com"
            ),
            Some("https://abc-def-123.trycloudflare.com".to_string())
        );

        assert_eq!(
            extract_tunnel_url(
                "2024-01-01 https://my-tunnel.trycloudflare.com connection registered"
            ),
            Some("https://my-tunnel.trycloudflare.com".to_string())
        );

        assert_eq!(
            extract_tunnel_url("some random log line without url"),
            None
        );

        assert_eq!(
            extract_tunnel_url("https://example.com not a tunnel"),
            None
        );
    }

    #[test]
    fn test_generate_sharing_password() {
        let pw = generate_sharing_password();
        assert_eq!(pw.len(), 12);
        assert!(pw.chars().any(|c| c.is_ascii_uppercase()));
        assert!(pw.chars().any(|c| c.is_ascii_lowercase()));
        assert!(pw.chars().any(|c| c.is_ascii_digit()));
        assert!(pw.chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
