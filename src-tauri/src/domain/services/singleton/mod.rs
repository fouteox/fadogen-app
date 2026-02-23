//! Shared types, traits, and orchestration for singleton services (Reverb, Garage, Typesense).

mod config;
mod download;
mod macros;
mod ops;
mod orchestration;
mod types;

pub use config::{SingletonConfig, StandardSingletonConfig};
pub use download::{download_singleton_binary, remove_dirs};
pub use ops::{
    SingletonDownloader, SingletonHooks, SingletonIdentity, SingletonProcess, SingletonRepository,
};
pub use orchestration::{
    check_update, get_status, install, remove, start, update_config, update_service,
};
pub use types::{
    MAX_LOG_LINES, RunningSingleton, ServiceMetadata, ServiceStatusResponse, SingletonServiceState,
    StandardServiceState, clear_logs, get_logs, refresh_singleton_metadata,
};
