use super::*;
use crate::domain::projects::model::CreateProjectRequest;
use crate::domain::projects::repository::SqliteProjectRepository;
use crate::domain::units::catalog::{self, ProjectPodSpec};
use crate::domain::units::quadlet::Quadlet;
use crate::shared::event_emitter::EventEmitter;
use sqlx::SqlitePool;
use std::sync::Arc;

fn test_state(pool: SqlitePool) -> AppState {
    let emitter: EventEmitter = Arc::new(|_: &str, _: serde_json::Value| {});
    AppState::new(pool, emitter)
}

#[sqlx::test]
async fn the_drive_transport_is_read_again_each_time_the_machine_comes_up(pool: SqlitePool) {
    // The repair of the 9p warning restarts the Machine while the app
    // runs: the first poll that sees it running again reads the
    // transport, and the polls after it read nothing more.
    let state = test_state(pool);
    assert!(state.machine_came_up(true));
    assert!(!state.machine_came_up(true));
    assert!(!state.machine_came_up(false));
    assert!(!state.machine_came_up(false));
    assert!(state.machine_came_up(true));
    assert!(!state.machine_came_up(true));
}

#[sqlx::test]
async fn the_app_runs_podman_over_the_channel_the_pod_specs_are_built_for(pool: SqlitePool) {
    // The write probe reads the user of the PHP member off the channel
    // of this handle, and the pod spec off the channel of the current
    // platform: one channel behind both keeps the probe and the member
    // under the same user (ADR 0014).
    use crate::infra::podman::PodmanPort;
    let state = test_state(pool);
    assert_eq!(state.podman.channel(), Platform::current().podman_channel());
}

mod native_switch;
mod octane;
