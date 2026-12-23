use super::*;

/// One gesture on `project_id`, on a fixed platform: a test never
/// inherits the platform of the host it runs on.
pub(super) async fn gesture(
    podman: &ScriptedPodman,
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    target: ProjectTarget,
) -> Result<ProjectSwitch> {
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = RecordingProjectSteps::default();
    switch_project(
        &ModeHandles {
            podman,
            unit_paths,
            pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        project_id,
        target,
        &mut steps,
    )
    .await
}

pub(super) fn active() -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "active\n".into(),
        stderr: String::new(),
    }
}

/// What Podman answers when asked the creation date of a project's
/// data volumes, one per engine key, all created at the same instant.
pub(super) fn volumes_created(
    project_id: &str,
    slug: &str,
    engine_keys: &[&str],
) -> crate::infra::podman::CommandOutput {
    let volume_key = projects::volume_key(project_id).unwrap();
    crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: engine_keys
            .iter()
            .map(|key| {
                format!("fadogen-{slug}-{volume_key}-{key}-data 2026-11-15 17:02:11 +0000 UTC\n")
            })
            .collect(),
        stderr: String::new(),
    }
}

/// What a member's save answers: an empty gzip stream, base64-encoded.
pub(super) fn saved() -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(0),
        stdout: "H4sIAAAAAAAAA+3BMQ==\n".into(),
        stderr: String::new(),
    }
}

/// The scripts the gesture ran in `container`, in order.
pub(super) fn scripts_run_in(podman: &ScriptedPodman, container: &str) -> Vec<String> {
    podman
        .calls()
        .iter()
        .filter_map(|call| match call {
            PodmanCall::Ssh {
                command,
                stdin: Some(stdin),
            } if command.get(3).is_some_and(|name| name == container) => {
                Some(String::from_utf8(stdin.clone()).unwrap())
            }
            _ => None,
        })
        .collect()
}

/// An entry whose identity reconciliation fails: the mode is written,
/// the pod deposited and started, and no backup was ever taken.
pub(super) async fn enter_and_fail_the_reconciliation(
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
) {
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
        // An `activating` member is waited for since issue #203: the
        // reconciliation fails here on a state the wait does not know.
        .ssh_output(member_is("deactivating"));
    let failure = gesture(
        &podman,
        pool,
        unit_paths,
        project_id,
        ProjectTarget::Container(true),
    )
    .await
    .expect_err("the reconciliation's failure surfaces");
    assert!(failure.to_string().contains("reconciliation"), "{failure}");
    assert_eq!(
        project_mode(pool, project_id).await.unwrap(),
        DevMode::Container
    );
    assert!(
        !unit_paths.data_backup_dir.exists(),
        "the gesture failed before any backup"
    );
}

pub(super) fn copy_due_of(
    unit_paths: &UnitPaths,
    slug: &str,
    project_id: &str,
) -> copy_due::CopyDue {
    copy_due::of_project(
        &unit_paths.reference_dir,
        slug,
        &projects::volume_key(project_id).unwrap(),
    )
    .unwrap()
}

/// What `is-active` answers for a member in `state`.
pub(super) fn member_is(state: &str) -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(3),
        stdout: format!("{state}\n"),
        stderr: String::new(),
    }
}

/// The start of an entry with a MariaDB member, up to the restart of
/// the pod service: what follows is the member's own activity.
pub(super) fn entry_up_to_the_restart() -> ScriptedPodman {
    ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php
        .ssh_output(ok_ssh()) // image exists mariadb
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()) // restart the pod service
}

/// The backups a copy still owed left standing, those of the copies that
/// landed aside.
pub(super) fn standing_backups(unit_paths: &UnitPaths) -> Vec<String> {
    backups(unit_paths, |name| !name.starts_with("replaced."))
}

/// What the copies that landed replaced, by file name.
pub(super) fn replaced_backups(unit_paths: &UnitPaths) -> Vec<String> {
    backups(unit_paths, |name| name.starts_with("replaced."))
}

fn backups(unit_paths: &UnitPaths, accept: impl Fn(&str) -> bool) -> Vec<String> {
    std::fs::read_dir(&unit_paths.data_backup_dir)
        .map(|entries| {
            entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .filter(|name| accept(name))
                .collect()
        })
        .unwrap_or_default()
}

/// One way back of a project's data, the native instances `running` being
/// the ones Fadogen runs.
pub(super) async fn copy_back(
    podman: &ScriptedPodman,
    pool: &SqlitePool,
    unit_paths: &UnitPaths,
    project_id: &str,
    running: &[&str],
) -> Result<()> {
    let (emitter, _events) = recording_emitter();
    let running: Vec<String> = running.iter().map(|id| (*id).to_string()).collect();
    data_copy::copy_back_to_native(
        podman,
        pool,
        unit_paths,
        project_id,
        &running,
        &emitter,
        Platform::MACOS_ARM64,
    )
    .await
}

/// The answer of a script that ended on `code`, with nothing printed.
pub(super) fn exited(code: i32) -> crate::infra::podman::CommandOutput {
    crate::infra::podman::CommandOutput {
        code: Some(code),
        ..Default::default()
    }
}

/// The scripts among those run in the member of `slug` that empty a
/// database before loading it.
pub(super) fn emptied_databases(podman: &ScriptedPodman, slug: &str) -> Vec<String> {
    scripts_run_in(podman, &format!("'fadogen-{slug}-db'"))
        .iter()
        .filter_map(|script| script_var(script, "EMPTY_SQL"))
        .collect()
}
