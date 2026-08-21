//! Generic companion tool management (Composer, etc.).
//!
//! Provides the [`CompanionTool`] trait and orchestration functions that
//! deduplicate the identical info/download patterns shared between
//! companion tools attached to versioned runtimes.
//!
//! [`CompanionTool`] requires [`Installable`] as a super-trait, so the
//! download mechanics are unified with all other service families.

use std::fmt::Display;
use std::sync::Arc;

use log::info;
use serde::Serialize;
use tokio::sync::RwLock;

use super::installable::{self, Installable};
use crate::domain::services::error::{Result, ServiceError};
use crate::infra::cache;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::events::{InstallPhase, emit_install_complete, emit_install_phase};

/// Companion tool version info returned to frontend.
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct CompanionToolInfo {
    pub version: String,
    pub is_installed: bool,
    pub latest_version: Option<String>,
    pub update_available: bool,
}

/// Resolved installation state for a companion tool.
pub struct CompanionState {
    pub installed_version: Option<String>,
    pub binary_exists: bool,
}

/// Trait for companion tools (single-version tools attached to runtimes).
///
/// Requires [`Installable`] for download mechanics. This trait adds
/// companion-specific concerns: metadata caching, update detection, state.
pub trait CompanionTool: Installable {
    type MetadataError: Display;

    fn metadata_cache(&self) -> &Arc<RwLock<Option<Self::Metadata>>>;
    fn get_latest<'a>(&self, metadata: &'a Self::Metadata) -> &'a str;
    fn is_update(&self, installed: &str, latest: &str) -> bool;

    async fn fetch_metadata(&self) -> std::result::Result<Self::Metadata, Self::MetadataError>;
    async fn get_state(&self) -> Result<CompanionState>;
}

/// Gets companion tool info (version, update availability).
pub async fn companion_info<C: CompanionTool>(
    c: &C,
    force_refresh: bool,
) -> Result<CompanionToolInfo> {
    let state = c.get_state().await?;
    let is_installed = state.installed_version.is_some() && state.binary_exists;
    let installed_str = is_installed
        .then_some(state.installed_version.as_deref())
        .flatten();

    let (latest_version, update_available) = cache::check_for_update(
        installed_str,
        c.metadata_cache(),
        force_refresh,
        || c.fetch_metadata(),
        c.display_name(),
        |m| c.get_latest(m),
        |i, l| c.is_update(i, l),
    )
    .await;

    Ok(CompanionToolInfo {
        version: state.installed_version.unwrap_or_default(),
        is_installed,
        latest_version,
        update_available,
    })
}

/// Downloads and installs a companion tool.
///
/// Pipeline: emit Requested → delegate to [`installable::download_and_install`].
async fn companion_download<C: CompanionTool>(
    c: &C,
    emitter: &EventEmitter,
    metadata: &C::Metadata,
) -> Result<()> {
    let sid = c.service_id();
    let display = c.display_name();

    emit_install_phase(emitter, sid, InstallPhase::Requested);
    info!("[{display}] Starting download...");

    let latest_version = c.get_latest(metadata);
    installable::download_and_install(c, emitter, latest_version, metadata).await?;
    emit_install_complete(emitter, sid);
    Ok(())
}

/// Installs or updates a companion tool (force-refreshes metadata).
pub async fn install_or_update<C: CompanionTool>(c: &C, emitter: &EventEmitter) -> Result<()> {
    let metadata = cache::get_or_fetch(
        c.metadata_cache(),
        true,
        || c.fetch_metadata(),
        c.display_name(),
    )
    .await
    .ok_or_else(|| ServiceError::MetadataUnavailable(c.display_name().into()))?;
    companion_download(c, emitter, &metadata).await
}
