use crate::domain::projects::{self, WatcherHandle};
use crate::domain::services::{caddy::RunningCaddy, mailpit::RunningMailpit, php};
use crate::domain::services::{
    cloudflared::RunningTunnel, datastore, singleton::MAX_LOG_LINES, singleton::RunningSingleton,
    singleton::ServiceMetadata, singleton::SingletonServiceState,
};
use crate::domain::teams::sync::state::SyncState;
use crate::infra::podman::PodmanCli;
use crate::shared::event_emitter::EventEmitter;
use php::RunningFpm;
use sqlx::SqlitePool;
use std::collections::{HashMap, VecDeque};
use std::process::Child;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;

/// Application state shared across commands.
///
/// Uses `tokio::sync::RwLock` for data accessed in async contexts,
/// and `parking_lot::RwLock` for log buffers accessed from synchronous logger threads.
pub struct AppState {
    pub db: SqlitePool,
    pub emitter: EventEmitter,
    /// The Podman boundary (the only way the app talks to the Engine).
    pub podman: PodmanCli,
    pub projects: ProjectsState,
    pub php: PhpState,
    pub caddy: SingletonServiceState<RunningCaddy, ()>,
    pub mailpit: SingletonServiceState<RunningMailpit, ()>,
    pub reverb: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub garage: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub typesense: SingletonServiceState<RunningSingleton, ServiceMetadata>,
    pub datastore: DatastoreState,
    pub traefik: TraefikState,
    pub tunnels: Arc<RwLock<HashMap<String, RunningTunnel>>>,
    /// Cancellation tokens for in-flight provisioning runs, keyed by server id.
    ///
    /// Guarded by a `parking_lot::Mutex`: it is only ever locked for the brief,
    /// synchronous check-insert-remove of a run registration (never across an
    /// `.await`), so a sync lock is the right tool and lets the RAII run guard
    /// free the slot on drop without spawning a task.
    pub provisioning: Arc<parking_lot::Mutex<HashMap<String, CancellationToken>>>,
    pub sync: Arc<RwLock<Option<SyncState>>>,
    pub initial_minimize_pending: AtomicBool,
    pub generating_project: AtomicBool,
}

pub struct ProjectsState {
    pub service: projects::ProjectService,
    pub directory_watchers: Arc<RwLock<HashMap<String, WatcherHandle>>>,
}

pub struct PhpState {
    pub service: php::PhpService,
    pub running_fpm: Arc<RwLock<HashMap<String, RunningFpm>>>,
}

pub struct DatastoreState {
    pub service: datastore::DatastoreService,
    pub running_services: Arc<RwLock<HashMap<String, datastore::RunningService>>>,
    pub service_logs: Arc<parking_lot::RwLock<HashMap<String, VecDeque<String>>>>,
    pub startup_errors: Arc<RwLock<HashMap<String, serde_json::Value>>>,
}

pub struct TraefikState {
    pub running: Arc<RwLock<bool>>,
    pub logs: Arc<parking_lot::RwLock<VecDeque<String>>>,
    pub log_process: Arc<RwLock<Option<Child>>>,
}

impl AppState {
    pub(crate) fn new(pool: SqlitePool, emitter: EventEmitter) -> Self {
        let running_fpm = Arc::new(RwLock::new(HashMap::new()));
        let running_services = Arc::new(RwLock::new(HashMap::new()));
        let service_logs = Arc::new(parking_lot::RwLock::new(HashMap::new()));

        Self {
            db: pool.clone(),
            emitter,
            podman: PodmanCli::new(),
            projects: ProjectsState {
                service: projects::ProjectService::new(pool.clone()),
                directory_watchers: Arc::new(RwLock::new(HashMap::new())),
            },
            php: PhpState {
                service: php::PhpService::new(pool.clone(), running_fpm.clone()),
                running_fpm,
            },
            caddy: SingletonServiceState::new(),
            mailpit: SingletonServiceState::new(),
            reverb: SingletonServiceState::new(),
            garage: SingletonServiceState::new(),
            typesense: SingletonServiceState::new(),
            datastore: DatastoreState {
                service: datastore::DatastoreService::new(
                    pool,
                    running_services.clone(),
                    service_logs.clone(),
                ),
                running_services,
                service_logs,
                startup_errors: Arc::new(RwLock::new(HashMap::new())),
            },
            traefik: TraefikState {
                running: Arc::new(RwLock::new(false)),
                logs: Arc::new(parking_lot::RwLock::new(VecDeque::with_capacity(
                    MAX_LOG_LINES,
                ))),
                log_process: Arc::new(RwLock::new(None)),
            },
            tunnels: Arc::new(RwLock::new(HashMap::new())),
            provisioning: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            sync: Arc::new(RwLock::new(None)),
            initial_minimize_pending: AtomicBool::new(false),
            generating_project: AtomicBool::new(false),
        }
    }
}
