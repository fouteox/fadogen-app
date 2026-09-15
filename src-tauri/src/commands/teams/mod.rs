//! Tauri commands for team management.

mod invitation;
mod member;
mod team;

pub use invitation::*;
pub use member::*;
pub use team::*;

use crate::AppState;
use crate::domain::identity;
use crate::domain::teams::error::TeamError;
use crate::domain::teams::service::{BlobUpdate, TeamService};
use crate::domain::teams::sync::protocol::peers_fetch;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events as ev;
use tauri::State;

/// Returns both a TeamService and the raw secret key (for callers that also need the key directly).
fn service_and_key(state: &AppState) -> Result<(TeamService, String)> {
    let key = identity::service::require_private_key()?;
    Ok((TeamService::with_key(state.db.clone(), key.clone()), key))
}

/// Creates a TeamService pre-loaded with the user's secret key (single keychain lookup).
pub(crate) fn service_with_key(state: &AppState) -> Result<TeamService> {
    service_and_key(state).map(|(s, _)| s)
}

fn sync_not_active_error() -> TeamError {
    TeamError::Sync("Sync not active".into())
}

/// Helper: broadcast the personal blob to all devices if sync is active.
pub(crate) async fn maybe_broadcast_personal(state: &AppState) {
    let secret_key = match identity::service::require_private_key() {
        Ok(k) => k,
        Err(_) => return,
    };
    if let Some(sync) = state.sync.read().await.as_ref()
        && let Err(e) = sync.broadcast_personal_blob(&state.db, &secret_key).await
    {
        log::warn!("[Sync] Personal broadcast failed: {}", e);
    }
}

/// Helper: broadcast a blob update to peers if sync is active. A team blob larger than
/// peers fetch is persisted but reaches no other device, so the change fails with an
/// actionable error instead of reporting success. Other broadcast failures are only
/// logged: a later announcement retries them.
pub(crate) async fn maybe_broadcast(
    state: &AppState,
    team_id: &str,
    blob_update: Option<BlobUpdate>,
) -> Result<()> {
    let Some((blob, version)) = blob_update else {
        return Ok(());
    };
    if let Some(sync) = state.sync.read().await.as_ref() {
        let broadcast = match identity::service::require_private_key() {
            Ok(secret_key) => {
                sync.broadcast_blob(team_id, &blob, version, &secret_key)
                    .await
            }
            Err(e) => Err(TeamError::Identity(e.to_string())),
        };
        if let Err(e) = broadcast {
            log::warn!("[Sync] Broadcast failed for team {}: {}", team_id, e);
        }
    }
    if !peers_fetch(blob.len()) {
        return Err(TeamError::InvalidInput(
            "This change is recorded on this device, but the team data is too large to synchronize it with other devices".into(),
        )
        .into());
    }
    Ok(())
}

/// Emits a local `team:blob-updated` so the current window refetches team-scoped
/// data after a blob change that no awaiting mutation will surface (background
/// work or mid-command status transitions).
pub(crate) fn notify_blob_changed(state: &AppState, team_id: &str) {
    state.emitter.emit_serialized(
        events::TEAM_BLOB_UPDATED,
        &ev::TeamBlobUpdated {
            team_id: team_id.to_string(),
        },
    );
}

/// Broadcasts a blob update to peers and notifies the local window, which shows the
/// change even when [`maybe_broadcast`] reports that no peer can receive it.
pub(crate) async fn broadcast_and_notify(
    state: &AppState,
    team_id: &str,
    blob_update: Option<BlobUpdate>,
) -> Result<()> {
    let changed = blob_update.is_some();
    let broadcast = maybe_broadcast(state, team_id, blob_update).await;
    if changed {
        notify_blob_changed(state, team_id);
    }
    broadcast
}

/// Helper: publishes a removal tombstone to the removed member if sync is active.
/// Failures are only logged, the tombstone being best-effort: once published, it stays
/// servable to that member and is announced again whenever a neighbor connects.
pub(crate) async fn maybe_publish_tombstone(
    state: &AppState,
    team_id: &str,
    tombstone: Option<BlobUpdate>,
    recipient_signing_identity: &str,
) {
    let Some((blob, version)) = tombstone else {
        return;
    };
    if let Some(sync) = state.sync.read().await.as_ref() {
        let published = match identity::service::require_private_key() {
            Ok(secret_key) => {
                sync.publish_tombstone(
                    team_id,
                    &blob,
                    version,
                    recipient_signing_identity,
                    &secret_key,
                )
                .await
            }
            Err(e) => Err(TeamError::Identity(e.to_string())),
        };
        if let Err(e) = published {
            log::warn!(
                "[Sync] Tombstone publication failed for team {}: {}",
                team_id,
                e
            );
        }
    }
}

/// Resolves the current team ID from settings, or errors if none is selected.
pub(crate) async fn require_current_team_id(state: &AppState) -> Result<String> {
    crate::domain::teams::repository::TeamRepository::new(state.db.clone())
        .get_current_team_id()
        .await?
        .ok_or(TeamError::NoTeamSelected.into())
}

/// Returns the local iroh EndpointId, or None if sync is not running.
#[tauri::command]
#[specta::specta]
pub async fn get_sync_node_id(state: State<'_, AppState>) -> Result<Option<String>> {
    Ok(state
        .sync
        .read()
        .await
        .as_ref()
        .map(|s| s.endpoint().id().to_string()))
}

/// Returns whether the team is subscribed to gossip.
#[tauri::command]
#[specta::specta]
pub async fn get_team_sync_status(state: State<'_, AppState>) -> Result<bool> {
    let team_id = require_current_team_id(&state).await?;
    let sync_guard = state.sync.read().await;
    let Some(sync) = sync_guard.as_ref() else {
        return Ok(false);
    };
    let subscribed = sync.is_team_subscribed(&team_id).await;
    Ok(subscribed)
}
