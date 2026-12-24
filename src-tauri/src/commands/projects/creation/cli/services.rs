use super::*;
use crate::domain::projects::generation::{NativeDatabase, pipeline::EnvServicePorts};
use crate::domain::services::mode::native_plan::{NativeBuilds, SharedUse};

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
    let (mut ports, native) = prepare_services(
        state,
        &plan,
        1,
        container,
        database,
        extra.cache_service().filter(|_| !container),
        choices,
    )
    .await?;
    if !container && database.is_some() && native.is_none() {
        return Err(ProjectError::InvalidInput(
            "The selected database is not running on its assigned port".into(),
        )
        .into());
    }
    ports.garage_in_pod = container && asked.garage && !builds.garage;
    if let Some(cache) = extra.cache_service()
        && !container
    {
        let running = state.datastore.running_services.read().await;
        if !running
            .values()
            .any(|r| r.service_type == cache && Some(r.port) == ports.redis_port)
        {
            return Err(
                ProjectError::InvalidInput("The selected cache is not running".into()).into(),
            );
        }
    }
    Ok(Services {
        ports,
        native,
        builds,
    })
}
