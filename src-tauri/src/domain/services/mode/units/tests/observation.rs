use super::*;

#[test]
fn service_names_derive_from_the_units_through_the_quadlet_generator() {
    let mut units = test_units();
    units.extend(project_units());
    assert_eq!(
        service_names(&units),
        vec![
            "fadogen-network.service",
            "standalone.service",
            "web-pod.service",
            "web-php.service",
        ]
    );
}

#[tokio::test]
async fn raw_states_surface_the_transient_activations() {
    // `is-active` answers activating/deactivating during a cold boot:
    // the reconciliation must see those raw states, a pod finishing
    // its start from the old definition is in flight, not stopped, and
    // marking it applied without a restart would strand it there.
    let units = test_units();
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(3),
        stdout: "activating\ninactive\n".into(),
        stderr: String::new(),
    });

    let states = observe_unit_states(&podman, &units).await.unwrap();

    assert_eq!(
        states,
        vec!["activating".to_string(), "inactive".to_string()]
    );
}

#[tokio::test]
async fn an_incomplete_is_active_answer_is_an_error_not_inactive() {
    // A transient ssh or user-bus failure can return fewer lines than
    // services: reading the missing ones as inactive would skip the
    // reconciliation restart and mark a still-running pod applied for
    // good. `is-active` prints one line per argument when it actually
    // ran, so an incomplete answer is a failed probe.
    let units = test_units();
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(1),
        stdout: String::new(),
        stderr: "Failed to connect to bus".into(),
    });

    let err = observe_unit_states(&podman, &units)
        .await
        .expect_err("an incomplete answer surfaces");
    assert!(matches!(
        err,
        crate::infra::podman::PodmanError::UnexpectedOutput(_)
    ));
}

#[tokio::test]
async fn observe_reads_one_is_active_line_per_service_project_units_included() {
    // The web pod is deliberately switched off: its inactive answer is
    // a normal state, not a failure, and the status carries that
    // through, for the pod and for the member its service drives, so
    // the dashboard never paints it destructive (review of PR #63).
    // Each answer keeps the project its service belongs to, the
    // catalog keeping none.
    let observable: Vec<ObservableUnit> = service_names(&test_units())
        .into_iter()
        .map(|service| ObservableUnit {
            service,
            desired_active: true,
            project: None,
        })
        .chain(
            service_names(&project_units())
                .into_iter()
                .zip([UnitRole::Pod, UnitRole::Php])
                .map(|(service, role)| ObservableUnit {
                    service,
                    desired_active: false,
                    project: Some(ProjectUnit {
                        identity: "a1b2c3d4".into(),
                        role,
                    }),
                }),
        )
        .collect();
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(3),
        stdout: "active\ninactive\ninactive\nactive\n".into(),
        stderr: String::new(),
    });

    let statuses = observe_units(&podman, &observable).await.unwrap();

    assert_eq!(
        statuses,
        vec![
            UnitStatus {
                name: "fadogen-network.service".into(),
                active: true,
                desired_active: true,
                project: None,
            },
            UnitStatus {
                name: "standalone.service".into(),
                active: false,
                desired_active: true,
                project: None,
            },
            UnitStatus {
                name: "web-pod.service".into(),
                active: false,
                desired_active: false,
                project: Some(ProjectUnit {
                    identity: "a1b2c3d4".into(),
                    role: UnitRole::Pod,
                }),
            },
            UnitStatus {
                name: "web-php.service".into(),
                active: true,
                desired_active: false,
                project: Some(ProjectUnit {
                    identity: "a1b2c3d4".into(),
                    role: UnitRole::Php,
                }),
            },
        ]
    );
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "systemctl",
            "--user",
            "is-active",
            "fadogen-network.service",
            "standalone.service",
            "web-pod.service",
            "web-php.service",
        ])]
    );
}

#[tokio::test]
async fn quadlet_dir_listing_reads_the_remote_inventory_in_one_tolerant_call() {
    // A recreated Machine can be started by the user before Fadogen
    // launches: it is observed Running, yet its Quadlet directory lost
    // some (or all) deposited files, systemd started nothing for
    // those at that boot and the redeposit's daemon-reload never will
    // (review of PR #63). The pre-deposit inventory names the files
    // that were actually there, per file: a directory retaining
    // standalone.container but missing an enabled pod's `.pod` must not
    // read as "everything booted". ONLY an absent directory reads as
    // empty (`test ! -d || find`).
    let podman = ScriptedPodman::new().ssh_output(ok_output(""));
    assert!(quadlet_dir_listing(&podman).await.unwrap().is_empty());
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "test",
            "!",
            "-d",
            QUADLET_DIR,
            "||",
            "find",
            QUADLET_DIR,
            "-mindepth",
            "1",
            "-maxdepth",
            "1",
            "-type",
            "f",
            "!",
            "-empty",
            "-exec",
            "basename",
            "{}",
            "\\;",
        ])]
    );

    let podman =
        ScriptedPodman::new().ssh_output(ok_output("standalone.container\nfadogen-alpha.pod\n"));
    let listing = quadlet_dir_listing(&podman).await.unwrap();
    assert!(listing.contains("standalone.container"));
    assert!(listing.contains("fadogen-alpha.pod"));
    assert!(!listing.contains("fadogen-beta.pod"));

    // A failing `ls` (permissions, transient I/O) surfaces instead of
    // reading as an empty Machine, which would schedule boot restarts
    // for pods the user deliberately stopped (review of PR #63).
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(2),
        stdout: String::new(),
        stderr: "ls: cannot open directory: Permission denied".into(),
    });
    quadlet_dir_listing(&podman)
        .await
        .expect_err("a failing listing surfaces");

    // A broken boundary surfaces: guessing either way could start pods
    // the user stopped, or leave enabled pods down.
    let podman =
        ScriptedPodman::new().ssh_result(Err(command_failed("machine ssh", "not running")));
    quadlet_dir_listing(&podman)
        .await
        .expect_err("a broken boundary surfaces");
}

#[test]
fn every_member_the_catalog_emits_has_a_role() {
    // The catalog keeps the one list of member segments; each of them
    // must be a role a panel can name, or the member would be observed
    // under no name at all.
    for segment in catalog::MEMBER_CONTAINER_ROLES {
        assert!(
            UnitRole::of_member_segment(segment).is_some(),
            "member segment {segment} has no role"
        );
    }
}

#[tokio::test]
async fn logs_read_the_journal_of_an_observed_service_only() {
    // The allowlist IS the observed services, members included: a pod
    // member's journal is what the project page opens, and it is
    // readable exactly because the observation lists that member.
    let mut allowed = service_names(&test_units());
    allowed.extend(service_names(&project_units()));
    let podman = ScriptedPodman::new().ssh_output(ok_output("line one\nline two\n"));

    let logs = unit_logs(&podman, &allowed, "web-php.service")
        .await
        .unwrap();
    assert_eq!(logs, vec!["line one", "line two"]);
    assert_eq!(
        podman.calls(),
        vec![PodmanCall::ssh(&[
            "journalctl",
            "--user",
            "-u",
            "web-php.service",
            "-n",
            LOG_LINES,
            "--no-pager",
        ])]
    );

    // A name outside the list never reaches the remote shell, and
    // growing the list to the members loosens nothing: the comparison
    // stays an exact match on an observed service.
    let podman = ScriptedPodman::new();
    for refused in ["evil; rm -rf /", "web-queue.service"] {
        let err = unit_logs(&podman, &allowed, refused)
            .await
            .expect_err("rejected");
        assert!(matches!(err, ServiceError::InvalidInput(_)));
    }
    assert!(podman.calls().is_empty());
}
