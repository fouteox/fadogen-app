use super::*;

use crate::domain::projects::generation::{
    NativeDatabase, model::OutdatedDatastoreChoices, pipeline::EnvServicePorts,
};
use crate::domain::services::datastore::model::ServiceType;

pub(super) async fn prepare_services(
    state: &AppState,
    plan: &PrePipelinePlan,
    steps: u32,
    container: bool,
    database: Option<ServiceType>,
    cache: Option<ServiceType>,
    choices: &OutdatedDatastoreChoices,
) -> Result<(EnvServicePorts, Option<NativeDatabase>)> {
    execute_pre_pipeline_plan(plan, state, plan.step_count() + steps).await?;
    // Installations can change the ports. Only a running native database
    // matching the resulting environment may receive creation commands.
    let ports = resolve_env_service_ports(&state.db, database, cache, choices).await;
    let native = if container {
        None
    } else {
        resolve_native_database(state, database, &ports).await
    };
    Ok((ports, native))
}

/// Resolves the tooling a generation drives from the app paths, for the PHP
/// version of the request: the command resolves, the domain receives.
///
/// `octane` puts the FrankenPHP of that version on the search path, where
/// Octane's installer looks for one before it downloads its own into the
/// project (ADR 0028). [`prepare_frankenphp`] installs it.
///
/// [`prepare_frankenphp`]: crate::commands::services::native_octane::prepare_frankenphp
pub(super) fn resolve_generation_tooling(
    php_version: &str,
    vp: Option<std::path::PathBuf>,
    octane: bool,
) -> Result<GenerationTooling> {
    use crate::infra::paths;

    let mut dirs = vec![paths::shims_dir()?];
    if octane {
        dirs.push(paths::frankenphp_dir(php_version)?);
    }
    let path = crate::commands::project_processes::project_path(dirs, vp.as_deref())?;
    Ok(GenerationTooling {
        php_version: php_version.into(),
        path,
        php_cli: paths::php_binary_path(php_version, "cli")?,
        php_config_dir: paths::php_config_dir(php_version)?,
        composer_phar: paths::composer_phar_path()?,
        vp,
        server_cert: paths::server_cert_path()?,
        server_key: paths::server_key_path()?,
    })
}

/// Resolves the database-creation target: the running datastore matching the
/// engine and port the project's `.env` will point at, with the managed
/// binary directory its client lives in. `None` (service not observed
/// running, port drift, SQLite) keeps the pipeline's creation step inert
/// rather than acting on an unobserved state.
async fn resolve_native_database(
    state: &AppState,
    database: Option<crate::domain::services::datastore::model::ServiceType>,
    service_ports: &crate::domain::projects::generation::pipeline::EnvServicePorts,
) -> Option<crate::domain::projects::generation::NativeDatabase> {
    use crate::domain::projects::generation::matching_running_database;

    let running: Vec<_> = {
        let running = state.datastore.running_services.read().await;
        running
            .values()
            .map(|s| (s.service_type, s.major.clone(), s.port))
            .collect()
    };
    matching_running_database(database, &running, service_ports.db_port).and_then(
        |(service_type, major, port)| {
            crate::infra::paths::service_binary_dir(service_type.as_str(), &major)
                .ok()
                .map(|binary_dir| NativeDatabase {
                    service_type,
                    binary_dir,
                    port,
                })
        },
    )
}

/// Gathers current service status snapshot for the pre-pipeline plan.
pub(super) async fn gather_service_status(state: &AppState) -> ServiceStatusSnapshot {
    use crate::domain::services::datastore::repository as datastore_repo;
    use crate::domain::services::singleton::{self, ProjectSingleton};

    let installed_datastores = datastore_repo::get_all_services(&state.db)
        .await
        .unwrap_or_default();

    let metadata = state.datastore.service.refresh_metadata().await.ok();
    let available_datastores = match metadata {
        Some(ref m) => state
            .datastore
            .service
            .get_available_services(m)
            .await
            .unwrap_or_default(),
        None => Vec::new(),
    };

    let running_datastore_ids = {
        let running = state.datastore.running_services.read().await;
        running.keys().cloned().collect()
    };

    use crate::commands::services::garage::GarageOps;
    use crate::commands::services::reverb::ReverbOps;
    use crate::commands::services::typesense::TypesenseOps;

    let reverb_status = singleton::get_status(&ReverbOps, &state.db, &state.reverb)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);
    let typesense_status = singleton::get_status(&TypesenseOps, &state.db, &state.typesense)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);
    let garage_status = singleton::get_status(&GarageOps, &state.db, &state.garage)
        .await
        .map(|s| s.status)
        .unwrap_or(singleton::ServiceRunStatus::NotInstalled);

    ServiceStatusSnapshot {
        installed_datastores,
        available_datastores,
        running_datastore_ids,
        singleton_statuses: vec![
            (ProjectSingleton::Reverb, reverb_status),
            (ProjectSingleton::Typesense, typesense_status),
            (ProjectSingleton::Garage, garage_status),
        ],
    }
}

/// Executes the pre-pipeline actions (installs and starts).
async fn execute_pre_pipeline_plan(
    plan: &PrePipelinePlan,
    state: &AppState,
    total_steps: u32,
) -> Result<()> {
    use crate::commands::services::singleton_dispatch;
    use crate::domain::services::datastore::ports;

    let mut current_step: u32 = 0;

    for install in &plan.datastore_installs {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "installingService",
            current_step,
            total_steps,
        );
        let port = ports::suggest_port(&state.db, install.service_type)
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
        state
            .datastore
            .service
            .install_service(
                &state.emitter,
                install.service_type,
                &install.major,
                port,
                true,
            )
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
    }

    for &singleton in &plan.singleton_installs {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "installingService",
            current_step,
            total_steps,
        );
        singleton_dispatch::install_singleton(singleton, state)
            .await
            .map_err(|e| ProjectError::GenerationFailed {
                step: "installingService".into(),
                detail: e.to_string(),
            })?;
    }

    if plan.has_starts() {
        current_step += 1;
        emit_generation_progress(
            &state.emitter,
            "startingServices",
            current_step,
            total_steps,
        );

        for service_id in &plan.datastore_starts {
            if let Err(e) = state
                .datastore
                .service
                .start_service(&state.emitter, service_id)
                .await
            {
                warn!("[Projects] Failed to start datastore {}: {}", service_id, e);
            }
        }

        for &singleton in &plan.singleton_starts {
            if let Err(e) = singleton_dispatch::start_singleton(singleton, state).await {
                warn!("[Projects] Failed to start singleton {}: {}", singleton, e);
            }
        }
    }

    Ok(())
}
