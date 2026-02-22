//! Tauri commands for Reverb management.

use super::model::{ReverbConfig, ReverbStatusResponse, REVERB_DEFAULT_PORT};
use super::{download, manager, repository};
use crate::domain::services::common;
use crate::domain::services::ServiceId;
use crate::error::Result;
use crate::AppState;
use tauri::State;

struct ReverbOps;

crate::singleton_ops_impl!(
    ReverbOps, ReverbConfig, ServiceId::Reverb, REVERB_DEFAULT_PORT,
    build_config: |version, port, auto_start| {
        Ok(ReverbConfig {
            version,
            port,
            auto_start,
            installed_at: crate::infrastructure::now_rfc3339(),
        })
    },
    start_fn: manager::start_reverb_internal,
    stop_fn: manager::stop_reverb_internal
);

crate::singleton_commands!(reverb, reverb, ReverbOps, ReverbStatusResponse);
crate::singleton_trivial_commands!(reverb, reverb);
