//! Shared types, traits, and orchestration for singleton services (Reverb, Garage, Typesense).

mod config;
mod download;
mod macros;
mod ops;
mod orchestration;
mod types;

pub use config::{SingletonConfig, StandardSingletonConfig};
pub use download::remove_dirs;
pub use ops::{
    SingletonBinaryOps, SingletonHooks, SingletonIdentity, SingletonProcess, SingletonRepository,
};
pub use orchestration::{
    check_update, get_status, install, remove, start, update_config, update_service,
};
pub use types::{
    MAX_LOG_LINES, ProjectSingleton, RunningSingleton, ServiceMetadata, ServiceRunStatus,
    ServiceStatusResponse, SingletonServiceState, StandardServiceState, clear_logs, get_logs,
    refresh_singleton_metadata,
};
#[cfg(test)]
pub(crate) use {ops::SingletonOps, orchestration::update_service_with};
