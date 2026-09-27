//! Tauri commands for Typesense management.

use crate::AppState;
use crate::domain::services::core::{ServiceCredentials, ServiceId};
use crate::domain::services::singleton;
use crate::domain::services::typesense::model::{
    TYPESENSE_DEFAULT_PORT, TypesenseConfig, TypesenseStatusResponse,
};
use crate::domain::services::typesense::{credentials, download, manager, repository};
use crate::error::Result;
use tauri::State;

pub(crate) struct TypesenseOps;

crate::singleton_ops_impl!(
    TypesenseOps, TypesenseConfig, ServiceId::Typesense, TYPESENSE_DEFAULT_PORT,
    build_config: |version, archive_sha256, port, auto_start| {
        Ok(TypesenseConfig {
            version,
            archive_sha256,
            port,
            auto_start,
            installed_at: crate::infra::now_rfc3339(),
        })
    },
    start_fn: manager::start_typesense_internal
);

crate::singleton_installable!(
    TypesenseOps,
    service: ServiceId::Typesense,
    install_dir: crate::infra::paths::typesense_binary_dir()?,
    verify_path: crate::infra::paths::typesense_binary_path()?,
    executable: true,
);

crate::singleton_commands!(typesense, typesense, TypesenseOps, TypesenseStatusResponse);
crate::singleton_trivial_commands!(typesense, typesense, ServiceId::Typesense);

/// The block of variables the Typesense page offers to copy into a
/// project's `.env`, addressing the installed Typesense.
#[tauri::command]
#[specta::specta]
pub async fn get_typesense_credentials(state: State<'_, AppState>) -> Result<ServiceCredentials> {
    Ok(credentials::installed(&state.db).await?)
}
