use super::*;
use crate::domain::services::mode::machine;

/// Steps whose runtime assurance is the real Machine reconciliation, so
/// the call journal of a whole gesture says what it asked of the Machine.
struct MachineReconcilingSteps<'a> {
    podman: &'a ScriptedPodman,
    emitter: &'a EventEmitter,
    reference_dir: &'a std::path::Path,
}

impl ProjectSwitchSteps for MachineReconcilingSteps<'_> {
    async fn verify_serving(
        &mut self,
        _podman: &impl PodmanPort,
        _pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        Ok(())
    }

    async fn ensure_container_runtime(&mut self) -> Result<()> {
        machine::reconcile_for_switch(self.podman, self.emitter, Some(self.reference_dir)).await
    }

    async fn stop_project_tunnel(&mut self) {}

    async fn ensure_project_fpm(&mut self, _php_version: &str) -> Result<()> {
        Ok(())
    }

    async fn probe_project_write(
        &mut self,
        _pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        Ok(())
    }

    async fn apply_project_proxy(&mut self) -> Result<()> {
        Ok(())
    }
}

/// Moves a native project into the Container mode over `podman`, the
/// Machine reconciled for real.
async fn enter_the_container_mode(pool: SqlitePool, podman: &ScriptedPodman) -> (DevMode, bool) {
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let repo = crate::domain::projects::repository::SqliteProjectRepository::new(pool.clone());
    repo.set_mode(&alpha.id, DevMode::Native)
        .await
        .expect("the project starts native");
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let handles = ModeHandles {
        podman,
        unit_paths: &unit_paths,
        pool: &pool,
        emitter: &emitter,
        mode_switch_lock: &lock,
        platform: Platform::MACOS_ARM64,
    };
    let mut steps = MachineReconcilingSteps {
        podman,
        emitter: &emitter,
        reference_dir: &unit_paths.reference_dir,
    };

    switch_project(
        &handles,
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds");

    (
        repo.get_by_id(&alpha.id).await.unwrap().mode,
        crate::domain::services::mode::markers::machine_boot_pending(&unit_paths.reference_dir)
            .unwrap(),
    )
}

fn machine_calls(podman: &ScriptedPodman) -> Vec<PodmanCall> {
    podman
        .calls()
        .into_iter()
        .filter(|call| {
            matches!(
                call,
                PodmanCall::ListMachines
                    | PodmanCall::InitDefaultMachine
                    | PodmanCall::StartDefaultMachine
            )
        })
        .collect()
}

#[sqlx::test]
async fn entering_the_container_mode_on_a_local_host_asks_nothing_of_a_machine(pool: SqlitePool) {
    // No machine answer is scripted: any `podman machine` command of the
    // gesture would panic.
    let podman = ScriptedPodman::on(Channel::Local)
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service

    let (mode, boot_pending) = enter_the_container_mode(pool, &podman).await;

    assert_eq!(mode, DevMode::Container);
    assert!(!boot_pending);
    assert!(machine_calls(&podman).is_empty());
}

#[sqlx::test]
async fn entering_the_container_mode_on_a_machine_host_still_boots_it(pool: SqlitePool) {
    let podman = ScriptedPodman::new()
        .machines(vec![Machine {
            name: crate::infra::podman::DEFAULT_MACHINE_NAME.into(),
            running: false,
            starting: false,
        }])
        .start_result(Ok(()))
        .ssh_output(ok_ssh()) // image exists php: present
        .ssh_output(ok_ssh()) // batched deposit
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart the pod service

    let (mode, boot_pending) = enter_the_container_mode(pool, &podman).await;

    assert_eq!(mode, DevMode::Container);
    assert_eq!(
        machine_calls(&podman),
        vec![PodmanCall::ListMachines, PodmanCall::StartDefaultMachine]
    );
    // Still written before the boot and left for the launch that
    // follows: a gesture that settles does not consume it here.
    assert!(boot_pending);
}
