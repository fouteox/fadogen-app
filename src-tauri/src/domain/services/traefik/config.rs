//! Traefik configuration file management.
//!
//! Copies bundled config files from resources to the config directory.
//! The compose file uses environment variables for paths.

use std::fs;
use std::path::{Path, PathBuf};

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths::{self, app_data_dir, pki_dir, traefik_config_dir, traefik_dynamic_dir};

/// Container and network names.
pub const TRAEFIK_CONTAINER_NAME: &str = "spin-traefik";
pub const SPIN_NETWORK_NAME: &str = "spin-network";

/// Ensures Traefik config files are in place.
/// Copies from resources if they don't exist.
pub fn ensure_traefik_configs() -> Result<PathBuf> {
    let config_dir = traefik_config_dir()?;
    fs::create_dir_all(&config_dir)
        .map_err(|e| ServiceError::ConfigGeneration(format!("traefik config dir: {}", e)))?;

    // Dynamic config subdirectory (watched by Traefik file provider)
    let dynamic_dir = traefik_dynamic_dir()?;
    fs::create_dir_all(&dynamic_dir)
        .map_err(|e| ServiceError::ConfigGeneration(format!("traefik dynamic dir: {}", e)))?;

    // Always copy templates to ensure latest version
    let compose_dest = config_dir.join("compose.traefik.yaml");
    copy_resource("compose.traefik.yaml", &compose_dest)?;

    let traefik_dest = config_dir.join("traefik.yaml");
    copy_resource("traefik.yaml", &traefik_dest)?;

    // TLS + serversTransport config into dynamic/
    let tls_dest = dynamic_dir.join("tls.yaml");
    copy_resource("tls.yaml", &tls_dest)?;

    // Cleanup: remove old traefik-dynamic.yaml if it exists
    let old_dynamic = config_dir.join("traefik-dynamic.yaml");
    if old_dynamic.exists() {
        let _ = fs::remove_file(&old_dynamic);
    }

    // Cleanup: remove stale tunnel configs (tunnels don't survive restarts)
    cleanup_stale_tunnel_configs(&dynamic_dir);

    // Fallback page for unconfigured domains
    let fallback_html_dest = config_dir.join("fallback.html");
    copy_resource("fallback.html", &fallback_html_dest)?;

    let fallback_nginx_dest = config_dir.join("fallback-nginx.conf");
    copy_resource("fallback-nginx.conf", &fallback_nginx_dest)?;

    Ok(compose_dest)
}

/// Returns environment variables needed for docker compose.
pub fn get_compose_env() -> Result<Vec<(String, String)>> {
    let pki = pki_dir()?;
    let config = traefik_config_dir()?;
    let data = app_data_dir()?.join("data");

    Ok(vec![
        (
            "SPIN_PKI_DIR".to_string(),
            pki.to_string_lossy().to_string(),
        ),
        (
            "SPIN_CONFIG_DIR".to_string(),
            config.to_string_lossy().to_string(),
        ),
        (
            "SPIN_DATA_DIR".to_string(),
            data.to_string_lossy().to_string(),
        ),
    ])
}

/// Copies a resource file to the destination.
fn copy_resource(name: &str, dest: &Path) -> Result<()> {
    let resource_path = paths::resolve_resource(&format!("templates/{}", name))?;

    fs::copy(&resource_path, dest).map_err(|e| {
        ServiceError::ConfigGeneration(format!(
            "Failed to copy {}: {} -> {}: {}",
            name,
            resource_path.display(),
            dest.display(),
            e
        ))
    })?;

    Ok(())
}

/// Removes stale tunnel-*.yaml files from the dynamic config directory.
fn cleanup_stale_tunnel_configs(dynamic_dir: &Path) {
    let Ok(entries) = fs::read_dir(dynamic_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let filename = entry.file_name().to_string_lossy().to_string();
        if filename.starts_with("tunnel-") && filename.ends_with(".yaml") {
            let _ = fs::remove_file(entry.path());
        }
    }
}
