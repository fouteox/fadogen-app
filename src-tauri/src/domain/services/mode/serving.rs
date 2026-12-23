//! Whether a switched-on pod serves once its service runs.
//!
//! The service of a pod comes up before its members, and a member that is
//! active has only started its process: MariaDB still replays InnoDB for a
//! few seconds, and refuses every connection meanwhile (issue #361). A pod
//! can also run without some of its members, or without the network it
//! joins, when anything behind the app took them away (issue #362). A
//! gesture that switches a pod on, and a launch that finds one running,
//! therefore read every member and the network, then wait for each data
//! member to answer, before they call the pod switched on. A unit that is
//! not active, or a member that never answers, is a failure that names it.

use std::time::Duration;

use crate::domain::services::error::{Result, ServiceError};
use crate::domain::units::catalog;
use crate::domain::units::model::Unit;
use crate::domain::units::quadlet::Quadlet;
use crate::infra::podman::PodmanPort;
use crate::shared::shell::{Script, shell_quote};

use super::cache_copy;
use super::copy_due::CopyMember;
use super::data_copy::{self, CopyOccasion, OwedCopies};
use super::database;
use super::manager::ModeHandles;
use super::member_wait::{self, Settled, Unsettled};
use super::projects::ProjectPod;
use super::schema_dump;
use super::units;

/// What a launch owes a switched-on pod it finds running, once its own
/// gestures are done: the proof that it serves, then the copy its members
/// are still owed (issue #363). A copy that failed at a gesture, a VM
/// killed under it, left its tokens standing, and nothing else would replay
/// it before the next gesture: the site would serve empty members until
/// then. A copy never replaces tables the pod has written since it failed:
/// it is held, and the project's page asks. The schema dump follows at every pass, as at the launch's
/// reconciliation boundary.
///
/// A pod whose service does not run is left alone: stopped by hand, it
/// keeps its stop (ADR 0017), and a start that failed in this pass was
/// already reported by it. A service that failed is named. Answers whether
/// the pod was found serving with its data owed nothing.
pub async fn settle_at_launch(
    handles: &ModeHandles<'_, impl PodmanPort>,
    pod: &ProjectPod,
) -> Result<bool> {
    if !pod.enabled {
        return Ok(false);
    }
    let podman = handles.podman;
    let service = pod.pod_service();
    let bound = Duration::from_secs(pod_start_timeout(&pod.units()).unwrap_or_default().into());
    match member_wait::settled(podman, &service, bound).await {
        Ok(Settled::Active) => {}
        Ok(Settled::Inactive) => return Ok(false),
        Ok(Settled::Failed) => return Err(not_running(&service, "failed")),
        Err(Unsettled::TimedOut(bound)) => {
            return Err(not_running(
                &service,
                &Unsettled::still_activating("it", bound),
            ));
        }
        Err(Unsettled::Unobserved | Unsettled::Indeterminate) => {
            return Err(not_running(&service, "unobservable"));
        }
    }
    verify(podman, pod).await?;
    let owed =
        data_copy::copy_into_member(handles, pod, handles.unit_paths, CopyOccasion::Settling)
            .await?;
    // Every pass, not only the one whose copy landed: the load keeps a
    // database that has a table, and a load that failed after its copy
    // consumed the token is owed until a pass completes it.
    schema_dump::load_into_member(podman, pod).await?;
    Ok(owed == OwedCopies::Settled)
}

fn not_running(service: &str, state: &str) -> ServiceError {
    ServiceError::UnitFailed {
        name: service.to_string(),
        detail: format!("the switched-on pod is {state}"),
    }
}

/// Checks that the switched-on pod `pod`, whose service runs, serves: every
/// member and the shared network are active, and each data member answers
/// on the pod's loopback, within the start timeout its own Unit writes.
pub async fn verify(podman: &impl PodmanPort, pod: &ProjectPod) -> Result<()> {
    units_active(podman, pod).await?;
    if let Some(database) = &pod.database {
        let mut script = database::application_client(database)?;
        wait_ready(
            podman,
            &catalog::project_database_container_name(&pod.slug),
            &mut script,
            pod.member_start_timeout(CopyMember::Database),
            "the database member did not accept connections",
        )
        .await?;
    }
    if let Some(cache) = &pod.cache {
        let mut script = cache_copy::member_client(cache)?;
        wait_ready(
            podman,
            &catalog::project_cache_container_name(&pod.slug),
            &mut script,
            pod.member_start_timeout(CopyMember::Cache),
            "the cache member did not answer PING",
        )
        .await?;
    }
    Ok(())
}

/// The `TimeoutStartSec=` the pod's own Unit writes, in seconds.
fn pod_start_timeout(units: &[Unit]) -> Option<u32> {
    units.iter().find_map(|unit| match unit {
        Unit::Pod(pod) => pod.start_timeout_seconds,
        _ => None,
    })
}

/// The members of `pod` with the start timeout each may take, then the
/// shared network its pod joins, when the host has one.
fn expected_services(pod: &ProjectPod, network: Option<String>) -> Vec<(String, Duration)> {
    let units = pod.units();
    let pod_bound = pod_start_timeout(&units);
    let mut expected: Vec<(String, Duration)> = units
        .iter()
        .filter_map(|unit| match unit {
            Unit::Container(container) => Some((
                container.service_name(),
                Duration::from_secs(
                    container
                        .start_timeout_seconds
                        .or(pod_bound)
                        .unwrap_or_default()
                        .into(),
                ),
            )),
            Unit::Pod(_) | Unit::Network(_) | Unit::Volume(_) => None,
        })
        .collect();
    if let Some(network) = network {
        expected.push((network, Duration::ZERO));
    }
    expected
}

/// Reads every member and the network in one `is-active`, then waits for
/// those still `activating`.
async fn units_active(podman: &impl PodmanPort, pod: &ProjectPod) -> Result<()> {
    let network = units::shared_network(podman.channel()).map(|network| network.service_name());
    let expected = expected_services(pod, network);
    let services: Vec<String> = expected
        .iter()
        .map(|(service, _)| service.clone())
        .collect();
    let states = units::observe_service_states(podman, &services)
        .await
        .map_err(|e| ServiceError::UnitFailed {
            name: pod.pod_service(),
            detail: format!("its members could not be observed: {e}"),
        })?;
    for ((service, bound), state) in expected.iter().zip(states) {
        let settled = if state == "activating" {
            member_wait::settled(podman, service, *bound).await
        } else {
            Ok(match state.as_str() {
                "active" => Settled::Active,
                "inactive" => Settled::Inactive,
                "failed" => Settled::Failed,
                _ => return Err(not_active(service, &state)),
            })
        };
        match settled {
            Ok(Settled::Active) => {}
            Ok(Settled::Inactive) => return Err(not_active(service, "inactive")),
            Ok(Settled::Failed) => return Err(not_active(service, "failed")),
            Err(Unsettled::TimedOut(bound)) => {
                return Err(ServiceError::UnitFailed {
                    name: service.clone(),
                    detail: format!(
                        "{} while its pod runs",
                        Unsettled::still_activating("it", bound)
                    ),
                });
            }
            Err(Unsettled::Unobserved | Unsettled::Indeterminate) => {
                return Err(not_active(service, "unobservable"));
            }
        }
    }
    Ok(())
}

fn not_active(service: &str, state: &str) -> ServiceError {
    ServiceError::UnitFailed {
        name: service.to_string(),
        detail: format!("it is {state} while its pod runs"),
    }
}

/// Runs, in `container`, `script`'s own `ready` until it answers, once a
/// second for `bound` at most. The wait lives in the member, so it costs
/// one round trip however long the server takes.
async fn wait_ready(
    podman: &impl PodmanPort,
    container: &str,
    script: &mut Script,
    bound: Duration,
    detail: &str,
) -> Result<()> {
    let service = format!("{container}.service");
    // At least one try: a Unit that writes no timeout still gets read once.
    script.var("READY_BOUND", bound.as_secs().max(1).to_string())?;
    script.line(WAIT_READY);
    let failure = |detail: String| ServiceError::UnitFailed {
        name: service.clone(),
        detail,
    };
    let output = podman
        .exec_script(&shell_quote(container), script)
        .await
        .map_err(|_| failure("the member could not be reached".into()))?;
    if output.success() {
        return Ok(());
    }
    Err(failure(match output.code {
        Some(10) => format!("{detail} within {} s", bound.as_secs()),
        _ => "the member could not be reached".into(),
    }))
}

/// Tries `ready` once a second, `READY_BOUND` times at most, exiting 10
/// when it never answers.
const WAIT_READY: &str = "i=0
until ready; do i=$((i+1)); [ \"$i\" -lt \"$READY_BOUND\" ] || exit 10; sleep 1; done";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::php::model::PhpConfig;
    use crate::domain::units::catalog::{
        CacheEngine, CachePrefixes, DatabaseEngine, ProjectCache, ProjectDatabase,
    };
    use crate::domain::units::model::test_tree;
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
    use crate::infra::podman::{Channel, CommandOutput};

    const PHP: &str = "fadogen-app-php.service";
    const DB: &str = "fadogen-app-db.service";
    const CACHE: &str = "fadogen-app-cache.service";
    const NETWORK: &str = "fadogen-network.service";

    fn pod(database: bool, cache: bool) -> ProjectPod {
        ProjectPod {
            project_id: "ab123456".into(),
            slug: "app".into(),
            path: test_tree("/tmp/app"),
            mount: crate::domain::services::mode::projects::ProjectMount::resolve(
                crate::domain::services::mode::engine::Platform::current(),
                &test_tree("/tmp/app"),
                &test_tree("/tmp/app/public"),
            )
            .unwrap(),
            server: crate::domain::projects::server::ProjectServer::Php,
            php_config: PhpConfig::default(),
            image: catalog::frankenphp_image("8.4").unwrap(),
            container_port: 18080,
            enabled: true,
            octane: false,
            replayed_off: false,
            volume_key: "ab123456".into(),
            database: database.then(|| ProjectDatabase {
                engine: DatabaseEngine::MariaDb,
                image: catalog::database_image(DatabaseEngine::MariaDb, "12").unwrap(),
                port: 3306,
                database: "app".into(),
                username: "app".into(),
                password: "secret".into(),
                administrator_password: "admin-secret".into(),
                options: vec![],
                url_scheme: None,
                foreign_url: false,
            }),
            schema_connection: None,
            cache: cache.then(|| ProjectCache {
                engine: CacheEngine::Redis,
                image: catalog::cache_image(CacheEngine::Redis, "8").unwrap(),
                port: 6379,
                username: String::new(),
                password: "cache-secret".into(),
                redis_database: None,
                options: vec![],
                prefixes: CachePrefixes::Known(vec![]),
            }),
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        }
    }

    fn output(code: i32, stdout: &str) -> CommandOutput {
        CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    fn states(states: &[&str]) -> CommandOutput {
        let code = if states.iter().all(|state| *state == "active") {
            0
        } else {
            3
        };
        output(code, &format!("{}\n", states.join("\n")))
    }

    fn is_active(services: &[&str]) -> PodmanCall {
        let mut command = vec!["systemctl", "--user", "is-active"];
        command.extend(services);
        PodmanCall::ssh(&command)
    }

    /// The container and the script of an `exec_script` call.
    fn exec_in(call: &PodmanCall) -> (String, String) {
        let PodmanCall::Ssh {
            command,
            stdin: Some(stdin),
        } = call
        else {
            panic!("not a script: {call:?}");
        };
        assert_eq!(command[..3], ["podman", "exec", "-i"]);
        (
            command[3].clone(),
            String::from_utf8_lossy(stdin).into_owned(),
        )
    }

    #[tokio::test]
    async fn a_pod_serves_once_its_members_and_network_run_and_its_data_members_answer() {
        let podman = ScriptedPodman::new()
            .ssh_output(states(&["active"; 4]))
            .ssh_output(output(0, ""))
            .ssh_output(output(0, ""));

        verify(&podman, &pod(true, true)).await.unwrap();

        let calls = podman.calls();
        assert_eq!(calls.len(), 3);
        // Members first, in the order the pod carries them, then the
        // network the pod joins, in one read.
        assert_eq!(calls[0], is_active(&[PHP, DB, CACHE, NETWORK]));
        // The database is waited for over TCP on the pod's loopback, as the
        // site connects, within the start timeout of its own Unit: the
        // socket answers while a fresh volume's bootstrap server runs.
        let (container, script) = exec_in(&calls[1]);
        assert_eq!(container, "'fadogen-app-db'");
        assert!(script.contains("READY_BOUND='90'"), "{script}");
        assert!(
            script.contains("ready() { \"$MYSQLADMIN\" --protocol=tcp -h127.0.0.1"),
            "{script}"
        );
        assert!(script.contains("until ready;"), "{script}");
        // The cache answers PING with the identity the `.env` names.
        let (container, script) = exec_in(&calls[2]);
        assert_eq!(container, "'fadogen-app-cache'");
        assert!(script.contains("REDIS_PASSWORD='cache-secret'"), "{script}");
        assert!(script.contains("ready() { member_ready; }"), "{script}");
    }

    #[tokio::test]
    async fn a_member_down_while_its_pod_runs_is_named() {
        // Issue #362: the pod's service alone ran, its members did not.
        let podman =
            ScriptedPodman::new().ssh_output(states(&["active", "inactive", "failed", "active"]));

        let failure = verify(&podman, &pod(true, true)).await.unwrap_err();

        assert!(
            matches!(&failure, ServiceError::UnitFailed { name, .. } if name == DB),
            "{failure:?}"
        );
        assert_eq!(podman.calls().len(), 1, "no member down is waited for");
    }

    #[tokio::test]
    async fn a_pod_without_its_network_is_named() {
        let podman = ScriptedPodman::new().ssh_output(states(&["active", "inactive"]));

        let failure = verify(&podman, &pod(false, false)).await.unwrap_err();

        assert!(
            matches!(&failure, ServiceError::UnitFailed { name, .. } if name == NETWORK),
            "{failure:?}"
        );
    }

    #[tokio::test]
    async fn a_host_whose_pods_join_no_network_reads_the_members_alone() {
        let podman = ScriptedPodman::on(Channel::Local).ssh_output(states(&["active"]));

        verify(&podman, &pod(false, false)).await.unwrap();

        assert_eq!(podman.calls(), vec![is_active(&[PHP])]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_member_still_activating_is_waited_for() {
        let podman = ScriptedPodman::new()
            .ssh_output(states(&["active", "activating", "active"]))
            .ssh_output(output(3, "activating\n"))
            .ssh_output(output(0, "active\n"))
            .ssh_output(output(0, ""));

        verify(&podman, &pod(true, false)).await.unwrap();

        let calls = podman.calls();
        assert_eq!(calls[1], is_active(&[DB]));
        assert_eq!(calls[2], is_active(&[DB]));
        assert_eq!(exec_in(&calls[3]).0, "'fadogen-app-db'");
    }

    #[tokio::test]
    async fn a_database_that_never_accepts_connections_is_named() {
        // Issue #361: the member is active, InnoDB still replays, and the
        // site's first write is refused.
        let podman = ScriptedPodman::new()
            .ssh_output(states(&["active"; 3]))
            .ssh_output(output(10, ""));

        let failure = verify(&podman, &pod(true, false)).await.unwrap_err();

        let ServiceError::UnitFailed { name, detail } = &failure else {
            panic!("{failure:?}");
        };
        assert_eq!(name, DB);
        assert_eq!(
            detail,
            "the database member did not accept connections within 90 s"
        );
    }

    #[tokio::test]
    async fn an_unreadable_observation_is_a_failure_of_the_pod() {
        let podman = ScriptedPodman::new().ssh_output(output(255, ""));

        let failure = verify(&podman, &pod(false, false)).await.unwrap_err();

        assert!(
            matches!(&failure, ServiceError::UnitFailed { name, .. } if name == "fadogen-app-pod.service"),
            "{failure:?}"
        );
    }
}
