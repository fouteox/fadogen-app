use super::*;
#[tokio::test]
async fn a_symfony_webapp_generation_requires_its_pack_inside_the_project() {
    let parent = tempfile::tempdir().unwrap();
    let project = parent.path().join("test");
    let pipeline = symfony_pipeline(ScriptedCommands::new().oks(2));

    pipeline.run(parent.path()).await.unwrap();

    let calls = pipeline.runner.calls();
    assert_eq!(pipeline.runner.steps(), ["scaffold", "scaffold:webapp"]);
    assert_eq!(worktree_files(&project), committed_tree(&project));
    assert_eq!(
        calls[0].args,
        strings(&[
            "/tools/composer.phar",
            "create-project",
            "symfony/skeleton",
            "test",
            "--no-interaction",
            "--remove-vcs",
            "--prefer-dist",
        ])
    );
    assert_eq!(calls[0].current_dir.as_deref(), Some(parent.path()));
    assert_eq!(
        calls[1].args,
        strings(&[
            "/tools/composer.phar",
            "require",
            "webapp",
            "--no-interaction"
        ])
    );
    assert_eq!(calls[1].current_dir.as_deref(), Some(project.as_path()));
}
