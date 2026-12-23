use super::*;

#[tokio::test]
async fn the_copy_announces_each_phase_it_runs() {
    // A logical dump never announces its size, so the copy names what
    // it is doing instead of counting bytes. The gesture around it is
    // what closes the project's copy, once for its two members.
    let dir = tempfile::tempdir().unwrap();
    let copy = DataCopy {
        direction: CopyDirection::ToContainer,
        member: member(),
        gateway: "host.containers.internal",
        backup_dir: dir.path(),
        member_start_timeout: MEMBER_START_TIMEOUT,
        spares_a_filled_target: false,
        project_id: "ab123456",
    };

    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(0, ""));
    let (emitter, events) = recording_emitter();
    copy_database(&podman, &copy, &emitter).await.unwrap();
    let phases: Vec<(String, String)> = events
        .lock()
        .unwrap()
        .iter()
        .map(|(event, payload)| {
            (
                event.clone(),
                payload["phase"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    assert_eq!(
        phases,
        vec![
            (
                events::MODE_DATA_COPY_PROGRESS.into(),
                "savingTarget".into()
            ),
            (events::MODE_DATA_COPY_PROGRESS.into(), "copying".into()),
        ]
    );

    let podman = member_running()
        .ssh_output(output(0, "1\n")) // the native instance holds the database
        .ssh_output(output(0, "H4sIAAAAAAAAA+3BMQ==\n"))
        .ssh_output(output(21, ""))
        .ssh_output(output(0, ""));
    let (emitter, events) = recording_emitter();
    copy_database(&podman, &copy, &emitter).await.unwrap_err();
    let phases: Vec<String> = events
        .lock()
        .unwrap()
        .iter()
        .map(|(event, payload)| match payload["phase"].as_str() {
            Some(phase) => phase.to_string(),
            None => event.clone(),
        })
        .collect();
    assert_eq!(phases, vec!["savingTarget", "copying", "restoringTarget"]);
}

#[test]
fn one_gesture_closes_a_project_once_whatever_its_members_did() {
    // A project has two members and one gesture: the page listens for
    // exactly one closing event, and what it says is whether any of
    // the project's data crossed. A member that failed is what
    // surfaces, even beside one that landed.
    for (outcomes, announced, fails) in [
        (vec![Ok(Crossing::Landed)], Some("copied"), false),
        (vec![], Some("skipped"), false),
        (vec![Ok(Crossing::NothingToCopy)], Some("skipped"), false),
        (
            vec![Ok(Crossing::NothingToCopy), Ok(Crossing::Landed)],
            Some("copied"),
            false,
        ),
        (
            vec![
                Ok(Crossing::Landed),
                Err(ServiceError::DataCopyFailed {
                    name: "app".into(),
                    detail: "the data could not be copied".into(),
                }),
            ],
            Some("failed"),
            true,
        ),
    ] {
        let (emitter, events) = recording_emitter();
        let mut project = ProjectCopy::default();
        for outcome in outcomes {
            project.record(outcome);
        }
        assert_eq!(
            project.close(&emitter, "ab123456", "app", true).is_err(),
            fails
        );
        let closings: Vec<String> = events
            .lock()
            .unwrap()
            .iter()
            .filter(|(event, _)| event == events::MODE_DATA_COPY_COMPLETE)
            .map(|(_, payload)| payload["outcome"].as_str().unwrap_or_default().to_string())
            .collect();
        assert_eq!(closings, announced.into_iter().collect::<Vec<_>>());
    }
    // A redeposit with nothing to copy says nothing at all: the
    // developer made no gesture that carries data.
    let (emitter, events) = recording_emitter();
    ProjectCopy::default()
        .close(&emitter, "ab123456", "app", false)
        .unwrap();
    assert!(events.lock().unwrap().is_empty());
}
