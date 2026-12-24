//! Reverb process management.

use super::repository;
use crate::domain::services::core::ServiceId;
use crate::domain::services::core::port_check;
use crate::domain::services::core::process::{
    PrimaryStream, SINGLETON_READY_TIMEOUT, SingletonProcess, spawn_singleton,
};
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton::RunningSingleton;
use crate::infra::paths;
use crate::shared::event_emitter::EventEmitter;
use log::{debug, info};
use semver::{Version, VersionReq};
use sqlx::SqlitePool;
use std::collections::VecDeque;
use std::sync::Arc;
use tokio::sync::RwLock;

pub const SERVICE: ServiceId = ServiceId::Reverb;

/// Refuses a PHP older than the one the application's `composer.json`
/// requires, which would stop on its first line, before any log of its own.
/// A constraint that is no plain range is left to PHP itself.
fn require_php(manifest: &str, version: &str) -> Result<()> {
    let manifest: serde_json::Value = serde_json::from_str(manifest)
        .map_err(|e| ServiceError::InitFailed(format!("Unreadable Reverb composer.json: {e}")))?;
    let minimum = manifest["require"]["php"]
        .as_str()
        .and_then(|constraint| VersionReq::parse(constraint).ok())
        .and_then(|constraint| {
            let floor = constraint.comparators.first()?;
            Some((floor.major, floor.minor?))
        });
    let default = Version::parse(&format!("{version}.0"))
        .map(|version| (version.major, version.minor))
        .ok();
    if let (Some(minimum), Some(default)) = (minimum, default)
        && default < minimum
    {
        return Err(ServiceError::DefaultPhpTooOld {
            service: SERVICE.display_name().to_string(),
            version: version.to_string(),
            minimum: format!("{}.{}", minimum.0, minimum.1),
        });
    }
    Ok(())
}

/// Starts the Reverb WebSocket server.
pub async fn start_reverb_internal(
    emitter: EventEmitter,
    pool: &SqlitePool,
    running_reverb: Arc<RwLock<Option<RunningSingleton>>>,
    reverb_logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
) -> Result<()> {
    info!("[Reverb] Starting server...");

    let config = repository::get_config(pool)
        .await?
        .ok_or_else(|| ServiceError::NotFound("Reverb not installed".to_string()))?;

    let port = config.port;
    port_check::require_available(port, SERVICE.display_name())?;

    let reverb_dir = paths::reverb_binary_dir()?;
    debug!("[Reverb] Binary dir: {}", reverb_dir.display());

    let default_php =
        crate::domain::services::php::repository::get_default_php_version(pool).await?;
    let php_binary = paths::php_binary_path(&default_php, "cli")?;

    if !php_binary.exists() {
        return Err(ServiceError::InitFailed(format!(
            "PHP {} CLI binary not found",
            default_php
        )));
    }

    let artisan_path = reverb_dir.join("artisan");
    if !artisan_path.exists() {
        return Err(ServiceError::InitFailed(
            "Reverb artisan not found - installation may be corrupted".to_string(),
        ));
    }

    let manifest = std::fs::read_to_string(reverb_dir.join("composer.json"))?;
    require_php(&manifest, &default_php)?;

    debug!("[Reverb] Spawning process...");
    let mut cmd = paths::php_command(&default_php)?;
    cmd.current_dir(&reverb_dir).args([
        "artisan",
        "reverb:start",
        "--host=127.0.0.1",
        &format!("--port={}", port),
    ]);

    spawn_singleton(
        SingletonProcess {
            service: SERVICE,
            command: cmd,
            primary: PrimaryStream::Stdout,
            ready_timeout: SINGLETON_READY_TIMEOUT,
        },
        &running_reverb,
        emitter,
        reverb_logs,
        move |pid| port_check::is_listening_as(port, pid),
        |spawned| RunningSingleton {
            child: spawned.child,
            pid: spawned.pid,
        },
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_default_php_older_than_the_application_requires_is_refused_by_name() {
        let manifest = r#"{"require":{"php":"^8.4"}}"#;
        let refused = require_php(manifest, "8.3").unwrap_err();
        assert!(
            matches!(
                &refused,
                ServiceError::DefaultPhpTooOld { version, minimum, .. }
                    if version == "8.3" && minimum == "8.4"
            ),
            "{refused}"
        );
        for version in ["8.4", "8.5", "8.10"] {
            require_php(manifest, version).unwrap();
        }
    }

    #[test]
    fn a_constraint_it_cannot_read_is_left_to_php() {
        for manifest in [
            r#"{"require":{"php":"^8.3|^9.0"}}"#,
            r#"{"require":{}}"#,
            "{}",
        ] {
            require_php(manifest, "8.1").unwrap();
        }
        assert!(require_php("[", "8.4").is_err());
    }
}
