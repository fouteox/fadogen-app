use super::*;
use crate::domain::projects::generation::{
    NativeDatabase,
    pipeline::{EnvServicePorts, select_database_service},
};
use crate::domain::services::{
    datastore::repository,
    mode::native_plan::{NativeBuilds, SharedUse},
};

pub(super) struct Services {
    pub ports: EnvServicePorts,
    pub native: Option<NativeDatabase>,
    pub builds: NativeBuilds,
}

pub(super) async fn prepare(
    state: &AppState,
    request: &Request,
    extra: &laravel_cli::LaravelExtensions,
) -> Result<Services> {
    let container = extra.mode == DevMode::Container;
    let database = request.database().and_then(|db| db.service_type());
    let asked = SharedUse {
        typesense: extra.search == "typesense",
        garage: extra.disk == "garage",
    };
    let builds = if asked.any() {
        crate::commands::services::mode::native_builds_or_served(state, asked).await
    } else {
        NativeBuilds::all_served()
    };
    if !container && ((asked.typesense && !builds.typesense) || (asked.garage && !builds.garage)) {
        return Err(ProjectError::InvalidInput(
            "The selected shared service has no native build for this platform".into(),
        )
        .into());
    }
    let requirements = extra.requirements(database).carried_by_the_pod(builds);
    let plan = if requirements.datastores.is_empty() && requirements.singletons.is_empty() {
        PrePipelinePlan::empty()
    } else {
        build_pre_pipeline_plan(&requirements, &gather_service_status(state).await)
    };
    let choices = &extra.outdated_datastore_choices;
    let (mut ports, native) =
        prepare_services(state, &plan, 1, container, database, choices).await?;
    if !container && database.is_some() && native.is_none() {
        return Err(ProjectError::InvalidInput(
            "The selected database is not running on its assigned port".into(),
        )
        .into());
    }
    ports.garage_in_pod = container && asked.garage && !builds.garage;
    if let Some(cache) = extra.cache_service() {
        // Redis and Valkey can both be installed, each with several versions.
        ports.redis_port = if container {
            None
        } else {
            let installed = repository::get_all_services(&state.db).await?;
            let running = state.datastore.running_services.read().await;
            let port = select_database_service(&installed, cache, choices)
                .filter(|s| {
                    running
                        .values()
                        .any(|r| r.service_type == cache && r.port == s.port)
                })
                .ok_or_else(|| {
                    ProjectError::InvalidInput("The selected cache is not running".into())
                })?
                .port;
            Some(port)
        };
    }
    Ok(Services {
        ports,
        native,
        builds,
    })
}
