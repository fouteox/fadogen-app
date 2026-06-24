//! Tauri commands for Garage management.

use crate::AppState;
use crate::domain::services::core::ServiceId;
use crate::domain::services::garage::model::{
    GARAGE_DEFAULT_S3_PORT, GarageConfig, GarageStatusResponse,
};
use crate::domain::services::garage::{config, download, initializer, manager, repository};
use crate::domain::services::singleton::{
    self, SingletonConfig, SingletonProcess, StandardServiceState,
};
use crate::domain::settings::DevMode;
use crate::domain::settings::repository::get_dev_mode;
use crate::error::Result;
use crate::shared::constants::events;
use crate::shared::events::{InstallPhase, ServiceInstallComplete, emit_install_phase};
use tauri::State;

pub(crate) struct GarageOps;

crate::singleton_ops_impl!(
    GarageOps, GarageConfig, ServiceId::Garage, GARAGE_DEFAULT_S3_PORT,
    build_config: |version, port, auto_start| {
        let rpc_secret = config::generate_rpc_secret()?;
        config::generate_config(port, &rpc_secret)?;

        Ok(GarageConfig {
            version,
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

            let mode = get_dev_mode(pool).await?;
            if mode == DevMode::Docker {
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
                    let init_result = initializer::ensure_initialized(pool).await;
                    emitter.emit_serialized(
                        events::SERVICE_INSTALL_COMPLETE,
                        &ServiceInstallComplete {
                            service_id: "garage".to_string(),
                        },
                    );
                    if let Err(e) = init_result {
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
