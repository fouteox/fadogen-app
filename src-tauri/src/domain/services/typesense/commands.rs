//! Tauri commands for Typesense management.

use super::model::{TypesenseConfig, TypesenseStatusResponse, TYPESENSE_DEFAULT_PORT};
use super::{download, manager, repository};
use crate::domain::services::common;
use crate::domain::services::ServiceId;
use crate::error::Result;
use crate::AppState;
use tauri::State;

struct TypesenseOps;

crate::singleton_ops_impl!(
    TypesenseOps, TypesenseConfig, ServiceId::Typesense, TYPESENSE_DEFAULT_PORT,
    build_config: |version, port, auto_start| {
        Ok(TypesenseConfig {
            version,
            port,
            auto_start,
            installed_at: crate::infrastructure::now_rfc3339(),
        })
    },
    start_fn: manager::start_typesense_internal,
    stop_fn: manager::stop_typesense_internal
);

crate::singleton_commands!(typesense, typesense, TypesenseOps, TypesenseStatusResponse);
crate::singleton_trivial_commands!(typesense, typesense);
