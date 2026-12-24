//! The Redis-protocol service the `.env` of a creation names.

use std::collections::HashSet;

use super::*;
use crate::domain::projects::generation::prerequisites::{
    ServiceStatusSnapshot, build_pre_pipeline_plan,
};
use crate::domain::services::datastore::repository as datastore_repo;

/// The port the `.env` of a creation gets for its queue, and the port of the
/// service the plan of that same creation starts.
async fn queue_ports(
    pool: &sqlx::SqlitePool,
    backend: QueueBackend,
    installed: &[ServiceVersion],
) -> (Option<u16>, u16) {
    for service in installed {
        datastore_repo::register_service(pool, service)
            .await
            .unwrap();
    }
    let mut request = base_request();
    request.mode = crate::domain::projects::DevMode::Native;
    request.database = Database::Sqlite;
    request.queue_service = QueueService::Horizon;
    request.queue_backend = backend;
    let requirements = request.service_requirements();
    let plan = build_pre_pipeline_plan(
        &requirements,
        &ServiceStatusSnapshot {
            installed_datastores: installed.to_vec(),
            available_datastores: Vec::new(),
            running_datastore_ids: HashSet::new(),
            singleton_statuses: Vec::new(),
        },
    );
    assert_eq!(plan.datastore_starts.len(), 1);
    let started = installed
        .iter()
        .find(|service| service.id == plan.datastore_starts[0])
        .unwrap();
    let ports = resolve_env_service_ports(
        pool,
        None,
        request.cache_service(),
        &requirements.outdated_choices,
    )
    .await;
    (ports.redis_port, started.port)
}

#[sqlx::test]
async fn the_env_names_the_valkey_the_creation_starts(pool: sqlx::SqlitePool) {
    let (env, started) = queue_ports(
        &pool,
        QueueBackend::Valkey,
        &[
            ServiceVersion::new(ServiceType::Redis, "8", "8.0.0", "sha", 6379),
            ServiceVersion::new(ServiceType::Valkey, "9", "9.0.0", "sha", 6380),
        ],
    )
    .await;
    assert_eq!(env, Some(started), "REDIS_PORT against the started service");
}

#[sqlx::test]
async fn the_env_names_the_redis_version_the_creation_starts(pool: sqlx::SqlitePool) {
    let (env, started) = queue_ports(
        &pool,
        QueueBackend::Redis,
        &[
            ServiceVersion::new(ServiceType::Redis, "7", "7.0.0", "sha", 6379),
            ServiceVersion::new(ServiceType::Redis, "8", "8.0.0", "sha", 6380),
        ],
    )
    .await;
    assert_eq!(env, Some(started), "REDIS_PORT against the started service");
}
