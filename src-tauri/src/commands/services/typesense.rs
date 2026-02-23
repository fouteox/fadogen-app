//! Tauri commands for Typesense management.

use crate::AppState;
use crate::domain::services::core::ServiceId;
use crate::domain::services::singleton;
use crate::domain::services::typesense::model::{
    TYPESENSE_DEFAULT_PORT, TypesenseConfig, TypesenseStatusResponse,
};
use crate::domain::services::typesense::{download, manager, repository};
use crate::error::Result;
use tauri::State;

struct TypesenseOps;

crate::singleton_ops_impl!(
    TypesenseOps, TypesenseConfig, ServiceId::Typesense, TYPESENSE_DEFAULT_PORT,
    build_config: |version, port, auto_start| {
        Ok(TypesenseConfig {
            version,
            port,
            auto_start,
            installed_at: crate::infra::now_rfc3339(),
        })
    },
    start_fn: manager::start_typesense_internal,
    stop_fn: manager::stop_typesense_internal
);

crate::singleton_commands!(typesense, typesense, TypesenseOps, TypesenseStatusResponse);
crate::singleton_trivial_commands!(typesense, typesense);
