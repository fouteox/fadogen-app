//! Traefik tunnel configuration management.
//!
//! Generates dynamic Traefik configs for cloudflared tunnels in Docker mode.
//! Each tunnel gets a `tunnel-{hostname}.yaml` in the dynamic config directory.
//! Traefik watches this directory and picks up changes automatically.
//!
//! Uses a hybrid cross-provider approach:
//! - File-provider router references the Docker-discovered service (`{name}@docker`)
//! - Host header is rewritten to the local `.dev.localhost` hostname (so Vite accepts it)
//! - `X-Forwarded-Host` is set to the public cloudflare hostname (so Laravel generates correct URLs)

use crate::domain::projects::Project;
use crate::domain::services::caddy::sanitize_hostname;
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::{command::silent_async_cmd, paths};

/// Discovers the Traefik service name for a project by inspecting Docker container labels.
///
/// Looks for containers on `spin-network` whose `traefik.http.routers.*.rule` is an
/// exact `Host(hostname)` match (excluding PathPrefix rules like reverb, or prefixed
/// hostnames like vite-*). Returns the service name (e.g. `pingcrm`) which can be
/// referenced as `pingcrm@docker` in a file-provider config.
async fn discover_docker_service(local_hostname: &str) -> Option<String> {
    let output = silent_async_cmd("docker")
        .args([
            "ps",
            "--filter",
            "network=spin-network",
            "--format",
            "{{.Names}}",
        ])
        .output()
        .await
        .ok()?;

    let stdout = String::from_utf8_lossy(&output.stdout);
    let exact_rule = format!("Host(`{}`)", local_hostname);

    for container_name in stdout.lines() {
        let container_name = container_name.trim();
        if container_name.is_empty() {
            continue;
        }

        let inspect_output = silent_async_cmd("docker")
            .args([
                "inspect",
                container_name,
                "--format",
                "{{json .Config.Labels}}",
            ])
            .output()
            .await
            .ok();

        let Some(inspect_output) = inspect_output else {
            continue;
        };

        let labels_json = String::from_utf8_lossy(&inspect_output.stdout);
        let Ok(labels) =
            serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(labels_json.trim())
        else {
            continue;
        };

        // Require an exact Host() rule (no PathPrefix, no hostname prefix)
        let has_exact_host_rule = labels.iter().any(|(k, v)| {
            k.starts_with("traefik.http.routers.")
                && k.ends_with(".rule")
                && v.as_str().is_some_and(|rule| rule == exact_rule)
        });

        if !has_exact_host_rule {
            continue;
        }

        // Find the service name from traefik.http.services.{NAME}.loadbalancer.*
        for key in labels.keys() {
            if let Some(rest) = key.strip_prefix("traefik.http.services.")
                && let Some(service_name) = rest.split('.').next()
                && service_name != "fallback"
                && service_name != "mailpit"
            {
                return Some(service_name.to_string());
            }
        }
    }

    None
}

/// Writes a Traefik tunnel config for public access via cloudflared.
///
/// Uses a hybrid cross-provider approach:
/// 1. Discovers the Docker service name and routes directly to it
/// 2. Rewrites the Host header to the local `.dev.localhost` hostname (Vite accepts it)
/// 3. Sets `X-Forwarded-Host` to the public cloudflare hostname (Laravel uses it for URL generation)
///
/// Returns `true` if the file content changed.
pub async fn write_tunnel_traefik_config(
    project: &Project,
    public_hostname: &str,
    password_hash: Option<&str>,
) -> Result<bool> {
    let hostname = sanitize_hostname(&project.name);
    let local_hostname = format!("{}.dev.localhost", hostname);
    let dynamic_dir = paths::traefik_dynamic_dir()?;
    let config_path = dynamic_dir.join(format!("tunnel-{}.yaml", hostname));

    let router_name = format!("tunnel-{}", hostname);

    // Discover the Docker service for this project
    let docker_service = discover_docker_service(&local_hostname)
        .await
        .ok_or_else(|| {
            ServiceError::ConfigGeneration(format!(
                "Could not find Docker service for {}",
                local_hostname
            ))
        })?;

    let mut middlewares_list = format!("\n        - {}-headers", router_name);
    if password_hash.is_some() {
        middlewares_list.push_str(&format!("\n        - {}-auth", router_name));
    }

    let auth_middleware = if let Some(hash) = password_hash {
        format!(
            r#"
    {router_name}-auth:
      basicAuth:
        users:
          - "user:{hash}""#,
            router_name = router_name,
            hash = hash,
        )
    } else {
        String::new()
    };

    let content = format!(
        r#"# Tunnel config for project: {name}
# Auto-generated by Spin - do not edit
http:
  routers:
    {router_name}:
      rule: "Host(`{public_hostname}`)"
      entryPoints:
        - websecure
      middlewares:{middlewares_list}
      service: {docker_service}@docker
      tls: {{}}
  middlewares:
    {router_name}-headers:
      headers:
        customRequestHeaders:
          Host: "{local_hostname}"
          X-Forwarded-Host: "{public_hostname}"{auth_middleware}
"#,
        name = project.name,
        router_name = router_name,
        public_hostname = public_hostname,
        middlewares_list = middlewares_list,
        docker_service = docker_service,
        local_hostname = local_hostname,
        auth_middleware = auth_middleware,
    );

    // Check if file exists and content is the same
    if config_path.exists()
        && let Ok(existing) = std::fs::read_to_string(&config_path)
        && existing == content
    {
        return Ok(false);
    }

    std::fs::write(&config_path, &content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("tunnel-{}.yaml: {}", hostname, e)))?;

    Ok(true)
}

/// Removes a tunnel Traefik config for a project.
pub fn remove_tunnel_traefik_config(project_name: &str) -> Result<()> {
    let hostname = sanitize_hostname(project_name);
    let dynamic_dir = paths::traefik_dynamic_dir()?;
    let config_path = dynamic_dir.join(format!("tunnel-{}.yaml", hostname));

    if config_path.exists() {
        std::fs::remove_file(&config_path)?;
    }

    Ok(())
}

/// Removes all tunnel Traefik configs (called during shutdown/cleanup).
pub fn remove_all_tunnel_traefik_configs() {
    let Ok(dynamic_dir) = paths::traefik_dynamic_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&dynamic_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let filename = entry.file_name().to_string_lossy().to_string();
        if filename.starts_with("tunnel-") && filename.ends_with(".yaml") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}
