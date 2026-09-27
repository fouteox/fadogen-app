//! Tauri commands for Reverb management.

use crate::AppState;
use crate::domain::services::core::ServiceId;
use crate::domain::services::reverb::model::{
    REVERB_DEFAULT_PORT, ReverbConfig, ReverbStatusResponse,
};
use crate::domain::services::reverb::{download, manager, repository};
use crate::domain::services::singleton;
use crate::error::Result;
use tauri::State;

pub(crate) struct ReverbOps;

crate::singleton_ops_impl!(
    ReverbOps, ReverbConfig, ServiceId::Reverb, REVERB_DEFAULT_PORT,
    build_config: |version, archive_sha256, port, auto_start| {
        Ok(ReverbConfig {
            version,
            archive_sha256,
            port,
            auto_start,
            installed_at: crate::infra::now_rfc3339(),
        })
    },
    start_fn: manager::start_reverb_internal
);

crate::singleton_installable!(
    ReverbOps,
    service: ServiceId::Reverb,
    install_dir: crate::infra::paths::reverb_binary_dir()?,
    verify_path: crate::infra::paths::reverb_binary_dir()?.join("artisan"),
    executable: false,
);

crate::singleton_commands!(reverb, reverb, ReverbOps, ReverbStatusResponse);
crate::singleton_trivial_commands!(reverb, reverb, ServiceId::Reverb);
