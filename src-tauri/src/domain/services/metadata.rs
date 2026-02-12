//! Metadata fetching orchestration.
//!
//! Fetches PHP, Composer, Node.js, and services metadata in parallel at startup.
//! Errors are logged but don't affect application functionality.

use crate::domain::services::{bun, composer, datastore, node, php};
use crate::error::Result;
use crate::shared::constants::events;
use crate::AppState;
use log::{debug, info, warn};
use tauri::{Emitter, Manager};
use tokio::sync::RwLock;

/// Stores a metadata result if successful, logs the outcome either way.
async fn store_metadata<T>(
    name: &str,
    result: Result<T>,
    lock: &RwLock<Option<T>>,
    describe: impl FnOnce(&T) -> String,
) {
    match result {
        Ok(meta) => {
            info!("[Metadata] {}: {}", name, describe(&meta));
            *lock.write().await = Some(meta);
        }
        Err(e) => warn!("[Metadata] {} fetch failed: {}", name, e),
    }
}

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

    store_metadata("PHP", php_result, &state.php.metadata, |m| {
        format!("{} versions", m.len())
    })
    .await;
    store_metadata(
        "Composer",
        composer_result,
        &state.node.composer_metadata,
        |m| format!("v{}", m.latest),
    )
    .await;
    store_metadata("Node", node_result, &state.node.metadata, |m| {
        format!("{} versions", m.len())
    })
    .await;
    store_metadata("Bun", bun_result, &state.node.bun_metadata, |m| {
        format!("v{}", m.latest)
    })
    .await;
    store_metadata(
        "Services",
        services_result,
        &state.datastore.services_metadata,
        |m| format!("{} types", m.len()),
    )
    .await;

    let _ = app_handle.emit(events::METADATA_LOADED, ());
    debug!("[Metadata] Background fetch complete");
}
