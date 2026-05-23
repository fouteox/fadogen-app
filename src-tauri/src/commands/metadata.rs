//! Metadata fetching orchestration.
//!
//! Fetches PHP, Composer, and services metadata in parallel at startup.
//! Errors are logged but don't affect application functionality.

use crate::AppState;
use crate::domain::services::{composer, datastore, garage, php, reverb, typesense};
use crate::shared::constants::events;
use crate::shared::events as typed_events;
use log::{debug, info, warn};
use tokio::sync::RwLock;

/// Stores a metadata result if successful, logs the outcome either way.
async fn store_metadata<T, E: std::fmt::Display>(
    name: &str,
    result: std::result::Result<T, E>,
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
pub async fn fetch_all_metadata(state: &AppState) {
    debug!("[Metadata] Starting background fetch...");

    let (
        php_result,
        composer_result,
        services_result,
        reverb_result,
        garage_result,
        typesense_result,
    ) = tokio::join!(
        php::download::fetch_metadata(),
        composer::download::fetch_metadata(),
        datastore::download::fetch_metadata(),
        reverb::download::fetch_metadata(),
        garage::download::fetch_metadata(),
        typesense::download::fetch_metadata(),
    );

    store_metadata("PHP", php_result, &state.php.service.metadata, |m| {
        format!("{} versions", m.len())
    })
    .await;
    store_metadata(
        "Composer",
        composer_result,
        &state.php.service.composer_metadata,
        |m| format!("v{}", m.latest),
    )
    .await;
    store_metadata(
        "Services",
        services_result,
        state.datastore.service.metadata_cache(),
        |m| format!("{} types", m.len()),
    )
    .await;
    store_metadata("Reverb", reverb_result, &state.reverb.metadata, |m| {
        format!("v{}", m.latest)
    })
    .await;
    store_metadata("Garage", garage_result, &state.garage.metadata, |m| {
        format!("v{}", m.latest)
    })
    .await;
    store_metadata(
        "Typesense",
        typesense_result,
        &state.typesense.metadata,
        |m| format!("v{}", m.latest),
    )
    .await;

    state
        .emitter
        .emit_serialized(events::METADATA_LOADED, &typed_events::MetadataLoaded);
    debug!("[Metadata] Background fetch complete");
}
