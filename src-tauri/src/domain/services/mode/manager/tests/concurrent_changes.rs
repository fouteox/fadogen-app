use super::*;

/// Project switch steps that mutate the project mid-probe, standing in
/// for a user gesture landing while the unlocked pull runs.
struct MutatingProjectSteps {
    pool: SqlitePool,
    project_id: String,
    /// PHP version applied to the row on the first probe.
    new_php: Option<&'static str>,
    /// Whether the first probe deletes the row entirely.
    delete: bool,
}

impl ProjectSwitchSteps for MutatingProjectSteps {
    async fn verify_serving(
        &mut self,
        _podman: &impl PodmanPort,
        _pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        Ok(())
    }

    async fn ensure_container_runtime(&mut self) -> Result<()> {
        Ok(())
    }

    async fn stop_project_tunnel(&mut self) {}

    async fn ensure_project_fpm(&mut self, _php_version: &str) -> Result<()> {
        Ok(())
    }

    async fn probe_project_write(
        &mut self,
        _pod: &crate::domain::services::mode::projects::ProjectPod,
    ) -> Result<()> {
        let repo =
            crate::domain::projects::repository::SqliteProjectRepository::new(self.pool.clone());
        if let Some(version) = self.new_php.take() {
            repo.update_php_version(&self.project_id, version)
                .await
                .expect("update php version");
        }
        if self.delete {
            self.delete = false;
            repo.delete(&self.project_id).await.expect("delete project");
        }
        Ok(())
    }

    async fn apply_project_proxy(&mut self) -> Result<()> {
        Ok(())
    }
}

#[sqlx::test]
async fn switch_project_redeposits_the_fresh_spec_resolved_under_the_lock(pool: SqlitePool) {
    // The unlocked pull can take minutes: a PHP version or .env change
    // landing meanwhile must not be overwritten by the stale spec
    // resolved before the pull. The resolution is redone under the
    // lock, and when it needs other images the gesture releases the
    // lock and pulls again (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new()
        .ssh_output(ok_ssh()) // image exists php 8.4: present
        .ssh_output(ok_ssh()) // image exists php 8.3: present (fresh spec)
        .ssh_output(ok_ssh()) // batched deposit of the pod and its member
        .ssh_output(ok_ssh()) // daemon-reload
        .ssh_output(ok_ssh()); // restart fadogen-alpha-pod.service
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = MutatingProjectSteps {
        pool: pool.clone(),
        project_id: alpha.id.clone(),
        new_php: Some("8.3"),
        delete: false,
    };

    switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect("the gesture succeeds on the fresh spec");

    let calls = podman.calls();
    assert_eq!(calls.len(), 5);
    assert_eq!(
        calls[0],
        PodmanCall::ssh(&[
            "podman",
            "image",
            "exists",
            "docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4",
        ])
    );
    // The fresh spec needs another image: pulled (checked) before any
    // mutation, never left to the implicit `Pull=missing`.
    assert_eq!(
        calls[1],
        PodmanCall::ssh(&[
            "podman",
            "image",
            "exists",
            "docker.io/serversideup/php:8.3.37-frankenphp-v5.2.4",
        ])
    );
    // What landed is the fresh spec, not the stale one.
    let member =
        std::fs::read_to_string(unit_paths.reference_dir.join("fadogen-alpha-php.container"))
            .unwrap();
    assert!(member.contains("php:8.3.37-frankenphp-v5.2.4"));
}

#[sqlx::test]
async fn switch_project_refuses_when_the_project_vanished_during_the_pull(pool: SqlitePool) {
    // The project can be deleted while the unlocked pull runs: the
    // re-resolution under the lock surfaces it, and nothing is
    // deposited, the deletion cleanup must not be undone by a stale
    // spec (review of PR #63).
    let (_unit_dir, unit_paths) = test_unit_paths();
    let alpha = create_project(&pool, "alpha", "8.4").await;
    claim_port(&pool, &alpha.id, 20777).await;
    let podman = ScriptedPodman::new().ssh_output(ok_ssh()); // image exists php
    let (emitter, _events) = recording_emitter();
    let lock = tokio::sync::Mutex::new(());
    let mut steps = MutatingProjectSteps {
        pool: pool.clone(),
        project_id: alpha.id.clone(),
        new_php: None,
        delete: true,
    };

    let err = switch_project(
        &ModeHandles {
            podman: &podman,
            unit_paths: &unit_paths,
            pool: &pool,
            emitter: &emitter,
            mode_switch_lock: &lock,
            platform: Platform::MACOS_ARM64,
        },
        &alpha.id,
        ProjectTarget::Container(true),
        &mut steps,
    )
    .await
    .expect_err("the vanished project refuses the gesture");

    assert!(matches!(err, ServiceError::InvalidInput(_)));
    assert_eq!(podman.calls().len(), 1);
    assert!(!unit_paths.reference_dir.join("fadogen-alpha.pod").exists());
}
