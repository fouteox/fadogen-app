//! Tauri commands for Garage management.

use crate::AppState;
use crate::domain::services::core::{ServiceCredentials, ServiceId};
use crate::domain::services::garage::model::{
    GARAGE_DEFAULT_S3_PORT, GarageConfig, GarageStatusResponse,
};
use crate::domain::services::garage::{
    buckets, config, credentials, download, initializer, manager, repository,
};
use crate::domain::services::singleton::{
    self, SingletonConfig, SingletonProcess, StandardServiceState,
};
use crate::error::Result;
use crate::shared::events::{InstallPhase, emit_install_phase};
use tauri::State;

pub(crate) struct GarageOps;

crate::singleton_ops_impl!(
    GarageOps, GarageConfig, ServiceId::Garage, GARAGE_DEFAULT_S3_PORT,
    build_config: |version, archive_sha256, port, auto_start| {
        let rpc_secret = config::generate_rpc_secret()?;
        config::generate_config(port, &rpc_secret)?;

        Ok(GarageConfig {
            version,
            archive_sha256,
            s3_port: port,
            auto_start,
            is_initialized: false,
            rpc_secret,
            installed_at: crate::infra::now_rfc3339(),
        })
    },
    start_fn: manager::start_garage_internal,
    hooks: {
        async fn handle_auto_start(
            &self,
            emitter: &crate::shared::event_emitter::EventEmitter,
            pool: &sqlx::SqlitePool,
            config: &GarageConfig,
            state: &StandardServiceState,
        ) -> crate::domain::services::error::Result<()> {
            if !config.auto_start() {
                return Ok(());
            }

            match self
                .start_process(emitter.clone(), pool, state.running.clone(), state.logs.clone())
                .await
            {
                Err(e) => {
                    log::warn!("[Garage] Auto-start after installation failed: {}", e);
                }
                Ok(_) => {
                    emit_install_phase(emitter, "garage", InstallPhase::Initializing);
                    if let Err(e) = initializer::ensure_initialized(pool).await {
                        log::error!("[Garage] Cluster initialization failed: {}", e);
                        self.stop_process(state.running.clone()).await;
                        return Err(e);
                    }
                }
            }

            Ok(())
        }

        async fn post_start(
            &self,
            pool: &sqlx::SqlitePool,
            config: &GarageConfig,
            state: &StandardServiceState,
        ) -> crate::domain::services::error::Result<()> {
            if config.is_initialized {
                return Ok(());
            }

            if let Err(e) = initializer::ensure_initialized(pool).await {
                let message = e.to_string();
                log::error!("[Garage] Cluster initialization failed: {message}");
                // Store the serialized AppError so the frontend gets the typed,
                // i18n-formatted error its `AppError | null` contract expects.
                let app_error: crate::error::AppError = e.into();
                *state.startup_error.write().await = serde_json::to_value(&app_error).ok();
                return Err(crate::domain::services::error::ServiceError::InitFailed(
                    message,
                ));
            }

            Ok(())
        }

        async fn on_port_changed(
            &self,
            new_port: u16,
            config: &GarageConfig,
        ) -> crate::domain::services::error::Result<()> {
            config::generate_config(new_port, &config.rpc_secret)
        }
    }
);

crate::singleton_installable!(
    GarageOps,
    service: ServiceId::Garage,
    install_dir: crate::infra::paths::garage_binary_dir()?,
    verify_path: crate::infra::paths::garage_binary_path()?,
    executable: true,
);

crate::singleton_commands!(garage, garage, GarageOps, GarageStatusResponse);
crate::singleton_trivial_commands!(garage, garage, ServiceId::Garage);

/// The block of variables the Garage page offers to copy into a project's
/// `.env`, addressing the installed Garage.
#[tauri::command]
#[specta::specta]
pub async fn get_garage_credentials(state: State<'_, AppState>) -> Result<ServiceCredentials> {
    Ok(credentials::installed(&state.db).await?)
}

/// Creates the bucket the developer named on the native Garage and grants it
/// to the key the page's block carries. A bucket that already exists is
/// granted again, so the gesture can be replayed.
#[tauri::command]
#[specta::specta]
pub async fn create_garage_bucket(name: String) -> Result<()> {
    Ok(buckets::create_named_bucket(&name).await?)
}
