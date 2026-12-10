//! Cross-service orchestration logic.

use crate::domain::services::core::process::stop_service;
use crate::domain::services::{error::Result, reverb, singleton::StandardServiceState};
use crate::shared::event_emitter::EventEmitter;
use log::info;
use sqlx::SqlitePool;

/// Restarts the services that run on the default PHP version, Reverb today,
/// after the default changes or its runtime or configuration does.
pub async fn restart_php_dependents(
    emitter: &EventEmitter,
    pool: &SqlitePool,
    reverb_state: &StandardServiceState,
) -> Result<()> {
    if reverb_state.running.read().await.is_some() {
        info!("[Services] Restarting Reverb on the default PHP");
        stop_service(reverb_state.running.clone(), reverb::SERVICE).await;
        reverb::start_reverb_internal(
            emitter.clone(),
            pool,
            reverb_state.running.clone(),
            reverb_state.logs.clone(),
        )
        .await?;
    }
    Ok(())
}
