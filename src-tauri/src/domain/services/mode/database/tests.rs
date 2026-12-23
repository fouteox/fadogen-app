use super::*;
use crate::domain::services::php::model::PhpConfig;
use crate::domain::units::catalog;
use crate::domain::units::model::test_tree;
use crate::infra::podman::{
    CommandOutput,
    fake::{PodmanCall, ScriptedPodman},
};

fn pod(engine: DatabaseEngine) -> ProjectPod {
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
        database: Some(ProjectDatabase {
            engine,
            image: catalog::database_image(engine, catalog::highest_database_major(engine))
                .unwrap(),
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
        cache: None,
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

#[tokio::test]
async fn stopped_delta_survives_deposits_until_the_next_active_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut pod = pod(DatabaseEngine::MySql);
    let running = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&running, dir.path(), &pod).await.unwrap();
    assert!(
        projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).is_empty()
    );
    pod.enabled = false;
    pod.database.as_mut().unwrap().password = "changed".into();
    for _ in 0..2 {
        let stopped = ScriptedPodman::new().ssh_output(output(3, "inactive\n"));
        finish(&stopped, dir.path(), &pod).await.unwrap();
        assert_eq!(stopped.calls().len(), 1, "no exec in an inactive member");
        assert_eq!(
            projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
            1
        );
    }
    pod.enabled = true;
    let running = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&running, dir.path(), &pod).await.unwrap();
    assert!(
        projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).is_empty()
    );
    let unchanged = ScriptedPodman::new();
    finish(&unchanged, dir.path(), &pod).await.unwrap();
    assert!(
        unchanged.calls().is_empty(),
        "no SQL without an identity delta"
    );
}

#[tokio::test]
async fn a_new_slug_has_a_new_volume_and_cannot_inherit_a_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let mut pod = pod(DatabaseEngine::MySql);
    let original = administrator_password(
        dir.path(),
        &pod.slug,
        &pod.volume_key,
        DatabaseEngine::MySql,
        "8",
    )
    .unwrap();
    let running = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&running, dir.path(), &pod).await.unwrap();
    pod.slug = "renamed".into();
    let new = administrator_password(
        dir.path(),
        &pod.slug,
        &pod.volume_key,
        DatabaseEngine::MySql,
        "8",
    )
    .unwrap();
    assert_ne!(original, new);
    assert!(needs_reconciliation(dir.path(), &pod));
    let running = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&running, dir.path(), &pod).await.unwrap();
    assert_eq!(running.calls().len(), 2);
}

#[tokio::test]
async fn recreated_machine_forgets_receipts_but_retains_bootstrap_credentials() {
    let dir = tempfile::tempdir().unwrap();
    let pod = pod(DatabaseEngine::MySql);
    let password = administrator_password(
        dir.path(),
        &pod.slug,
        &pod.volume_key,
        DatabaseEngine::MySql,
        "8",
    )
    .unwrap();
    let initial = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&initial, dir.path(), &pod).await.unwrap();
    invalidate_receipts(dir.path()).unwrap();
    assert_eq!(
        password,
        administrator_password(
            dir.path(),
            &pod.slug,
            &pod.volume_key,
            DatabaseEngine::MySql,
            "8"
        )
        .unwrap()
    );
    assert!(needs_reconciliation(dir.path(), &pod));
    let recreated = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&recreated, dir.path(), &pod).await.unwrap();
    assert_eq!(recreated.calls().len(), 2);
    assert!(!needs_reconciliation(dir.path(), &pod));
}

#[tokio::test]
async fn reverting_env_after_partial_sql_failure_still_reconciles() {
    let dir = tempfile::tempdir().unwrap();
    let mut pod = pod(DatabaseEngine::MySql);
    let initial = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&initial, dir.path(), &pod).await.unwrap();
    pod.database.as_mut().unwrap().password = "replacement".into();
    let partial = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(1, ""));
    assert!(finish(&partial, dir.path(), &pod).await.is_err());
    pod.database.as_mut().unwrap().password = "secret".into();
    assert_eq!(
        projects::pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
        1,
        "the server may already use the failed replacement, despite the restored .env"
    );
    let restored = ScriptedPodman::new()
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&restored, dir.path(), &pod).await.unwrap();
    assert_eq!(restored.calls().len(), 2);
}

#[tokio::test]
async fn failure_retains_pending_work_and_never_exposes_sql_or_credentials() {
    for engine in [
        DatabaseEngine::MariaDb,
        DatabaseEngine::MySql,
        DatabaseEngine::PostgreSql,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let pod = pod(engine);
        let mut failed = output(1, "");
        failed.stderr = "secret SQL admin-secret".into();
        let fake = ScriptedPodman::new()
            .ssh_output(output(0, "active\n"))
            .ssh_output(failed);
        let error = finish(&fake, dir.path(), &pod).await.unwrap_err();
        assert!(
            matches!(&error, ServiceError::UnitFailed { name, .. } if name == &pod.pod_service())
        );
        assert!(!error.to_string().contains("secret"));
        assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
        let calls = fake.calls();
        let PodmanCall::Ssh { command, stdin } = &calls[1] else {
            panic!("exec expected")
        };
        assert_eq!(
            command,
            &["podman", "exec", "-i", "'fadogen-app-db'", "sh", "-s"]
        );
        assert!(!command.join(" ").contains("secret"));
        assert!(stdin.is_some());
    }
}

#[tokio::test]
async fn a_failed_enabled_database_is_not_reported_as_applied() {
    let dir = tempfile::tempdir().unwrap();
    let pod = pod(DatabaseEngine::MySql);
    let failed = ScriptedPodman::new().ssh_output(output(3, "failed\n"));
    let error = finish(&failed, dir.path(), &pod).await.unwrap_err();
    assert!(matches!(error, ServiceError::UnitFailed { name, .. } if name == pod.pod_service()));
    assert_eq!(failed.calls().len(), 1, "never exec in a failed member");
    assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
}

#[tokio::test(start_paused = true)]
async fn an_activating_member_is_waited_for_and_then_reconciled() {
    // On a local host the member is still `activating` when the gesture
    // reads it, no Machine round trip covering the window (issue #203).
    let dir = tempfile::tempdir().unwrap();
    let pod = pod(DatabaseEngine::MariaDb);
    let podman = ScriptedPodman::new()
        .ssh_output(output(3, "activating\n"))
        .ssh_output(output(0, "active\n"))
        .ssh_output(output(0, ""));
    finish(&podman, dir.path(), &pod).await.unwrap();
    assert_eq!(podman.calls().len(), 3, "two reads, then the identity SQL");
    assert!(projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
    assert!(!needs_reconciliation(dir.path(), &pod));
}

#[tokio::test(start_paused = true)]
async fn a_member_activating_past_its_start_timeout_names_the_wait() {
    let dir = tempfile::tempdir().unwrap();
    let pod = pod(DatabaseEngine::MariaDb);
    let bound = pod.member_start_timeout(CopyMember::Database);
    assert_eq!(
        bound.as_secs(),
        90,
        "the bound is the member's TimeoutStartSec"
    );
    let mut podman = ScriptedPodman::new();
    // One read every quarter of a second, and the one at the bound.
    for _ in 0..=bound.as_secs() * 4 {
        podman = podman.ssh_output(output(3, "activating\n"));
    }
    let before = tokio::time::Instant::now();
    let error = finish(&podman, dir.path(), &pod).await.unwrap_err();
    assert_eq!(before.elapsed(), bound);
    let ServiceError::UnitFailed { detail, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(detail, "database member was still activating after 90 s");
    assert!(!projects::has_applied_marker(dir.path(), &pod.slug).unwrap());
}

#[tokio::test(start_paused = true)]
async fn a_member_that_fails_while_activating_keeps_its_own_failure() {
    let dir = tempfile::tempdir().unwrap();
    let pod = pod(DatabaseEngine::MariaDb);
    let podman = ScriptedPodman::new()
        .ssh_output(output(3, "activating\n"))
        .ssh_output(output(3, "failed\n"));
    let error = finish(&podman, dir.path(), &pod).await.unwrap_err();
    let ServiceError::UnitFailed { detail, .. } = error else {
        panic!("{error}");
    };
    assert_eq!(detail, "database member failed before reconciliation");
    assert_eq!(podman.calls().len(), 2, "never exec in a failed member");
}

mod statements;
