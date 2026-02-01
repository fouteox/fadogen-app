//! Metadata fetching orchestration.
//!
//! Fetches PHP, Composer, Node.js, and services metadata in parallel at startup.
//! Errors are logged but don't affect application functionality.

use crate::domain::services::{bun, composer, datastore, node, php};
use crate::shared::constants::events;
use crate::AppState;
use log::{debug, info, warn};
use tauri::{Emitter, Manager};

/// Fetches all metadata in parallel and stores in AppState.
///
/// Called after auto_start_services to avoid blocking window display.
/// Errors are logged but not propagated - metadata is optional.
pub async fn fetch_all_metadata(app_handle: &tauri::AppHandle) {
    debug!("[Metadata] Starting background fetch...");

    let (php_result, composer_result, node_result, bun_result, services_result) = tokio::join!(
        php::download::fetch_metadata(),
        composer::download::fetch_metadata(),
        node::download::fetch_metadata(),
        bun::download::fetch_metadata(),
        datastore::download::fetch_metadata()
    );

    let state = app_handle.state::<AppState>();

    match php_result {
        Ok(meta) => {
            info!("[Metadata] PHP: {} versions", meta.len());
            *state.php_metadata.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] PHP fetch failed: {}", e),
    }

    match composer_result {
        Ok(meta) => {
            info!("[Metadata] Composer: v{}", meta.latest);
            *state.composer_metadata.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] Composer fetch failed: {}", e),
    }

    match node_result {
        Ok(meta) => {
            info!("[Metadata] Node: {} versions", meta.len());
            *state.node_metadata.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] Node fetch failed: {}", e),
    }

    match bun_result {
        Ok(meta) => {
            info!("[Metadata] Bun: v{}", meta.latest);
            *state.bun_metadata.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] Bun fetch failed: {}", e),
    }

    match services_result {
        Ok(meta) => {
            info!("[Metadata] Services: {} types", meta.len());
            *state.services_metadata.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] Services fetch failed: {}", e),
    }

    let _ = app_handle.emit(events::METADATA_LOADED, ());
    debug!("[Metadata] Background fetch complete");
}
