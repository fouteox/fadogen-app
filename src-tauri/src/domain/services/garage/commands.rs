//! Tauri commands for Garage management.

use super::model::{GarageConfig, GarageStatusResponse, GARAGE_DEFAULT_S3_PORT};
use super::{config, download, initializer, manager, repository};
use crate::domain::services::common::{
    self, SingletonConfig, SingletonProcess, StandardServiceState,
};
use crate::domain::services::ServiceId;
use crate::domain::settings::repository::get_dev_mode;
use crate::domain::settings::DevMode;
use crate::error::Result;
use crate::AppState;
use tauri::State;

struct GarageOps;

crate::singleton_ops_impl!(
    GarageOps, GarageConfig, ServiceId::Garage, GARAGE_DEFAULT_S3_PORT,
    build_config: |version, port, auto_start| {
        let rpc_secret = config::generate_rpc_secret();
        config::generate_config(port, &rpc_secret)?;

        Ok(GarageConfig {
            version,
            s3_port: port,
            auto_start,
            is_initialized: false,
            rpc_secret,
            installed_at: crate::infrastructure::now_rfc3339(),
        })
    },
    start_fn: manager::start_garage_internal,
    stop_fn: manager::stop_garage_internal,
    hooks: {
        async fn handle_auto_start(
            &self,
            app: &tauri::AppHandle,
            pool: &sqlx::SqlitePool,
            config: &GarageConfig,
            state: &StandardServiceState,
        ) -> crate::error::Result<()> {
            if !config.auto_start() {
                return Ok(());
            }

            let mode = get_dev_mode(pool).await?;
            if mode == DevMode::Docker {
                return Ok(());
            }

            if let Err(e) = self
                .start_process(app.clone(), pool, state.running.clone(), state.logs.clone())
                .await
            {
                log::warn!("[Garage] Auto-start after installation failed: {}", e);
            } else if let Err(e) = initializer::ensure_initialized(pool).await {
                log::error!("[Garage] Cluster initialization failed: {}", e);
                self.stop_process(state.running.clone()).await;
                return Err(e);
            }

            Ok(())
        }

        async fn post_start(
            &self,
            pool: &sqlx::SqlitePool,
            config: &GarageConfig,
            state: &StandardServiceState,
        ) -> crate::error::Result<()> {
            if config.is_initialized {
                return Ok(());
            }

            if let Err(e) = initializer::ensure_initialized(pool).await {
                log::error!("[Garage] Cluster initialization failed: {}", e);
                *state.startup_error.write().await = serde_json::to_value(&e).ok();
                return Err(e);
            }

            Ok(())
        }

        async fn on_port_changed(
            &self,
            new_port: u16,
            config: &GarageConfig,
        ) -> crate::error::Result<()> {
            config::generate_config(new_port, &config.rpc_secret)
        }
    }
);

crate::singleton_commands!(garage, garage, GarageOps, GarageStatusResponse);
crate::singleton_trivial_commands!(garage, garage);
