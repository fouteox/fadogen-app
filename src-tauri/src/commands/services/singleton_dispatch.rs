//! Dispatch singleton install/start operations by [`ProjectSingleton`].
//!
//! Used by project creation to orchestrate singleton service setup without
//! coupling the project command handler to individual Ops types. The enum makes
//! dispatch exhaustive — no stringly-typed "unknown service" arm.

use crate::AppState;
use crate::domain::services::error::Result;
use crate::domain::services::singleton::{self, ProjectSingleton};

use super::garage::GarageOps;
use super::reverb::ReverbOps;
use super::typesense::TypesenseOps;

pub async fn install_singleton(service: ProjectSingleton, state: &AppState) -> Result<()> {
    match service {
        ProjectSingleton::Reverb => {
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
        ProjectSingleton::Typesense => {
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
        ProjectSingleton::Garage => {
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
    }
    Ok(())
}

pub async fn start_singleton(service: ProjectSingleton, state: &AppState) -> Result<()> {
    match service {
        ProjectSingleton::Reverb => {
            singleton::start(&ReverbOps, state.emitter.clone(), &state.db, &state.reverb).await
        }
        ProjectSingleton::Typesense => {
            singleton::start(
                &TypesenseOps,
                state.emitter.clone(),
                &state.db,
                &state.typesense,
            )
            .await
        }
        ProjectSingleton::Garage => {
            singleton::start(&GarageOps, state.emitter.clone(), &state.db, &state.garage).await
        }
    }
}
