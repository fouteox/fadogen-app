use super::*;

#[test]
fn only_this_pods_unverified_files_need_repair() {
    let pod = plain_pod("alpha");
    let files = |failed: Option<&std::collections::HashSet<String>>| {
        pod.unverified_units(failed)
            .iter()
            .map(Quadlet::file_name)
            .collect::<Vec<_>>()
    };
    let mut failures = std::collections::HashSet::from(["fadogen-beta.pod".to_owned()]);
    assert!(files(Some(&failures)).is_empty());
    failures.insert("fadogen-alpha-php.container".to_owned());
    assert_eq!(files(Some(&failures)), ["fadogen-alpha-php.container"]);
    assert_eq!(
        files(None),
        ["fadogen-alpha.pod", "fadogen-alpha-php.container"]
    );
}

#[test]
fn the_applied_marker_can_be_probed_and_invalidated() {
    // A boot-time gesture that fails after the redeposit must not leave
    // a current marker behind: on the next launch the remote inventory
    // is complete again, and only a pending marker keeps the pod in the
    // reconciliation's sight (review of PR #63). Clearing an absent
    // marker is a no-op.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    let pod = plain_pod("markers");

    assert!(!has_applied_marker(reference_dir, "markers").unwrap());
    clear_applied_marker(reference_dir, "markers").unwrap();

    mark_applied(reference_dir, &pod).unwrap();
    assert!(has_applied_marker(reference_dir, "markers").unwrap());

    clear_applied_marker(reference_dir, "markers").unwrap();
    assert!(!has_applied_marker(reference_dir, "markers").unwrap());
    assert_eq!(
        pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).len(),
        1,
        "a cleared marker reads as pending again"
    );
}

#[test]
fn reconciliation_follows_the_applied_marker() {
    // The applied marker records the configuration the pod was last
    // known to run (or to be stopped) with, separate from the
    // deposited reference copies, whose advancing only means the files
    // landed, not that the running containers reloaded them. A pod
    // without a marker, or whose marker records another configuration,
    // needs a restart; marking is what ends the retry loop.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    let pod = plain_pod("recon");

    let needing = pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir);
    assert_eq!(needing.len(), 1, "no marker: reconciliation needed");

    mark_applied(reference_dir, &pod).unwrap();
    assert!(
        pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).is_empty(),
        "marker up to date: nothing to reconcile"
    );

    // The configuration moves (a member added by the .env): the marker
    // records the old rendering, reconciliation is needed again.
    let mut grown = plain_pod("recon");
    grown.cache = Some(ProjectCache {
        engine: CacheEngine::Redis,
        image: catalog::cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: String::new(),
        password: String::new(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    });
    assert_eq!(
        pods_needing_reconciliation(std::slice::from_ref(&grown), reference_dir).len(),
        1
    );
}

#[test]
fn a_stale_pod_gets_its_gesture_from_its_observed_state() {
    let pod = |enabled, replayed_off| ProjectPod {
        enabled,
        replayed_off,
        ..plain_pod("stale")
    };
    for (enabled, replayed_off, state, expected) in [
        (true, false, "active", Some(StaleGesture::Restart)),
        (true, false, "activating", Some(StaleGesture::Restart)),
        (true, false, "failed", Some(StaleGesture::Restart)),
        (true, false, "inactive", None),
        (false, false, "active", Some(StaleGesture::TryRestart)),
        (false, true, "active", Some(StaleGesture::Stop)),
        (false, false, "failed", None),
        (false, false, "inactive", None),
    ] {
        assert_eq!(
            stale_gesture(&pod(enabled, replayed_off), state),
            expected,
            "enabled {enabled}, replayed off {replayed_off}, {state}"
        );
    }
}

#[tokio::test]
async fn a_marker_older_than_the_start_bound_recycles_only_a_running_pod() {
    use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
    // The marker a release without the start bound recorded: the same
    // rendering, less the pod's `[Service]` section and the members'
    // `TimeoutStartSec=` line. Nothing else differs.
    let previous_marker = |pod: &ProjectPod| {
        pod_configuration(pod)
            .replace("\n[Service]\nTimeoutStartSec=90\n", "")
            .replace("TimeoutStartSec=90\n", "")
    };
    let switched_off = || ProjectPod {
        enabled: false,
        ..plain_pod("bound")
    };
    for (pod, state, verb) in [
        // A running pod is recycled onto the redeposited files, once.
        (plain_pod("bound"), "active", Some("restart")),
        // A pod stopped by hand stays down and reads the new files at
        // its next start: the launch never starts a pod (ADR 0017).
        (plain_pod("bound"), "inactive", None),
        // A switched-off pod still running is recycled only if it still
        // runs at the moment of the gesture, never revived.
        (switched_off(), "active", Some("try-restart")),
        (switched_off(), "inactive", None),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let marker = previous_marker(&pod);
        assert_ne!(marker, pod_configuration(&pod));
        assert!(!marker.contains("TimeoutStartSec") && !marker.contains("\n\n\n"));
        std::fs::write(applied_marker_path(dir.path(), &pod.slug), marker).unwrap();
        assert_eq!(
            pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
            1,
            "the start bound alone makes the marker stale"
        );

        let podman = ScriptedPodman::new().ssh_output(crate::infra::podman::CommandOutput {
            code: Some(0),
            ..Default::default()
        });
        if let Some(gesture) = stale_gesture(&pod, state) {
            gesture.drive(&podman, &pod).await.unwrap();
        }

        let expected: Vec<PodmanCall> = verb
            .map(|verb| PodmanCall::ssh(&["systemctl", "--user", verb, &pod.pod_service()]))
            .into_iter()
            .collect();
        assert_eq!(podman.calls(), expected, "{state}, enabled {}", pod.enabled);
    }
}

#[test]
fn a_renamed_garage_bucket_reaches_reconciliation() {
    // The bucket renders in no Unit: the marker records it beside them,
    // or a `.env` naming another bucket would never have it created.
    let dir = tempfile::tempdir().unwrap();
    let mut pod = plain_pod("bucketed");
    pod.garage_member = Some(ProjectGarage {
        image: catalog::garage_image(),
        bucket: Some("first".into()),
    });
    mark_applied(dir.path(), &pod).unwrap();
    assert!(pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).is_empty());

    pod.garage_member.as_mut().unwrap().bucket = Some("second".into());
    assert_eq!(
        pods_needing_reconciliation(std::slice::from_ref(&pod), dir.path()).len(),
        1
    );

    // A pod without the member records its Units and nothing else, so
    // no pod deposited before the members existed reads as stale.
    let plain = plain_pod("plain");
    assert_eq!(
        pod_configuration(&plain),
        plain
            .units()
            .iter()
            .map(|unit| format!("# {}\n{}", unit.file_name(), unit.render()))
            .collect::<String>()
    );
}

#[test]
fn a_php_settings_change_reaches_reconciliation() {
    // A memory_limit raised in the settings changes the rendered PHP
    // member, so the existing redeposit path catches it: the applied
    // marker records the old rendering and the pod reads as pending
    // again, no dedicated wiring (issue #56).
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    let pod = plain_pod("phpcfg");
    mark_applied(reference_dir, &pod).unwrap();
    assert!(pods_needing_reconciliation(std::slice::from_ref(&pod), reference_dir).is_empty());

    let mut changed = plain_pod("phpcfg");
    changed.php_config.memory_limit = 512;
    assert_eq!(
        pods_needing_reconciliation(std::slice::from_ref(&changed), reference_dir).len(),
        1,
        "a PHP settings change must re-enter reconciliation"
    );
}

#[test]
fn stale_member_units_keep_only_the_deposited_files() {
    // A member file is stale when a past deposit wrote it and the
    // current spec no longer emits it; a file never deposited has
    // nothing to remove, and other projects' files are untouched.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    let pod = ProjectPod {
        project_id: "weird-id".into(),
        replayed_off: false,
        slug: "stale1".into(),
        path: test_tree("/tmp/stale1"),
        mount: ProjectMount::resolve(
            Platform::MACOS_ARM64,
            &test_tree("/tmp/stale1"),
            &test_tree("/tmp/stale1/public"),
        )
        .unwrap(),
        server: crate::domain::projects::server::ProjectServer::Php,
        php_config: PhpConfig::default(),
        image: catalog::frankenphp_image("8.4").expect("PHP 8.4 image"),
        container_port: 20001,
        enabled: true,
        octane: false,
        volume_key: "aaaa1111".into(),
        database: Some(ProjectDatabase {
            administrator_password: String::new(),
            engine: DatabaseEngine::MariaDb,
            image: catalog::database_image(DatabaseEngine::MariaDb, "11").unwrap(),
            port: 3306,
            database: "stale1".into(),
            username: "root".into(),
            password: String::new(),
            options: Vec::new(),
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
    };
    // Deposited before: a stale MySQL volume and a stale cache container,
    // a still-current member, and a file of another project.
    for name in [
        "fadogen-stale1-aaaa1111-mysql8-data.volume",
        "fadogen-stale1-cache.container",
        "fadogen-stale1-aaaa1111-mariadb11-data.volume",
        "fadogen-other-db.container",
    ] {
        std::fs::write(reference_dir.join(name), "").unwrap();
    }

    let stale = stale_member_units(&[pod], reference_dir);

    let names: Vec<String> = stale.iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        [
            "fadogen-stale1-aaaa1111-mysql8-data.volume",
            "fadogen-stale1-cache.container"
        ]
    );
}
