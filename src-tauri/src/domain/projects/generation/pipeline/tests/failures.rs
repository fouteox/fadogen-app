use super::*;
#[tokio::test]
async fn a_refused_command_abandons_the_next_steps_and_removes_the_project() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("test");
    let runner = ScriptedCommands::new()
        .oks(3)
        .result(Err(command_failed("js-deps", "vp: install failed")));
    let pipeline = native_pipeline(runner);

    let error = pipeline.run(parent.path()).await.unwrap_err();

    assert!(matches!(
        error,
        crate::domain::projects::error::ProjectError::CommandFailed { ref command, .. }
            if command == "js-deps"
    ));
    assert_eq!(
        pipeline.runner.steps(),
        [
            "scaffold",
            "post-root-package-install",
            "key:generate",
            "js-deps"
        ]
    );
    assert!(
        !project.exists(),
        "the failed project's directory is removed"
    );
    assert!(
        parent.path().exists(),
        "the watched directory itself is kept"
    );
}

#[tokio::test]
async fn a_directory_created_after_the_name_check_is_left_intact() {
    let parent = tempfile::tempdir().unwrap();
    let existing = parent.path().join("test");
    std::fs::create_dir(&existing).unwrap();
    let file = existing.join("user.txt");
    std::fs::write(&file, "keep").unwrap();
    let pipeline = native_pipeline(ScriptedCommands::new());
    let result = pipeline.run(parent.path()).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "keep");
    assert!(matches!(
        result,
        Err(crate::domain::projects::error::ProjectError::AlreadyExists(
            _
        ))
    ));
    assert!(pipeline.runner.steps().is_empty());
    let symfony = symfony_pipeline(ScriptedCommands::new());
    assert!(matches!(
        symfony.run(parent.path()).await,
        Err(crate::domain::projects::error::ProjectError::AlreadyExists(
            _
        ))
    ));
    assert!(symfony.runner.steps().is_empty());
    assert_eq!(std::fs::read_to_string(file).unwrap(), "keep");
}

#[test]
fn progress_reports_completed_steps_through_the_event_boundary() {
    let messages = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let received = messages.clone();
    let emitter: EventEmitter = std::sync::Arc::new(move |name: &str, value: serde_json::Value| {
        assert_eq!(name, events::PROJECT_GENERATION_PROGRESS);
        received.lock().unwrap().push(value);
    });
    emit_generation_progress(&emitter, "creatingDatabase", 4, 10);
    let events = messages.lock().unwrap();
    assert_eq!(
        events.as_slice(),
        [serde_json::json!({
            "step":"creatingDatabase","progress":30.0,"currentStep":4,"totalSteps":10
        })]
    );
}

#[tokio::test]
async fn scaffold_failure_releases_the_reserved_name() {
    let parent = tempfile::tempdir().unwrap();
    let pipeline = symfony_pipeline(
        ScriptedCommands::new().result(Err(command_failed("scaffold", "composer failed"))),
    );
    let error = pipeline.run(parent.path()).await.unwrap_err();
    assert!(matches!(
        error,
        crate::domain::projects::error::ProjectError::CommandFailed { .. }
    ));
    assert_eq!(pipeline.runner.steps(), ["scaffold"]);
    assert!(!parent.path().join("test").exists());
}
