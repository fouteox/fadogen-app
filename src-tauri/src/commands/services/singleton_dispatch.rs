//! Dispatch singleton install/start operations by service_id string.
//!
//! Used by project creation to orchestrate singleton service setup
//! without coupling the project command handler to individual Ops types.

use crate::AppState;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::singleton;

use super::garage::GarageOps;
use super::reverb::ReverbOps;
use super::typesense::TypesenseOps;

pub async fn install_singleton(service_id: &str, state: &AppState) -> Result<()> {
    match service_id {
        "reverb" => {
            singleton::install(
                &ReverbOps,
                &state.emitter,
                &state.db,
                &state.reverb,
                &state.caddy.running,
                None,
                Some(true),
            )
            .await?;
        }
        "typesense" => {
            singleton::install(
                &TypesenseOps,
                &state.emitter,
                &state.db,
                &state.typesense,
                &state.caddy.running,
                None,
                Some(true),
            )
            .await?;
        }
        "garage" => {
            singleton::install(
                &GarageOps,
                &state.emitter,
                &state.db,
                &state.garage,
                &state.caddy.running,
                None,
                Some(true),
            )
            .await?;
        }
        _ => {
            return Err(ServiceError::InvalidInput(format!(
                "Unknown singleton service: {}",
                service_id
            )));
        }
    }
    Ok(())
}

pub async fn start_singleton(service_id: &str, state: &AppState) -> Result<()> {
    match service_id {
        "reverb" => {
            singleton::start(&ReverbOps, state.emitter.clone(), &state.db, &state.reverb).await
        }
        "typesense" => {
            singleton::start(
                &TypesenseOps,
                state.emitter.clone(),
                &state.db,
                &state.typesense,
            )
            .await
        }
        "garage" => {
            singleton::start(&GarageOps, state.emitter.clone(), &state.db, &state.garage).await
        }
        _ => Err(ServiceError::InvalidInput(format!(
            "Unknown singleton service: {}",
            service_id
        ))),
    }
}
