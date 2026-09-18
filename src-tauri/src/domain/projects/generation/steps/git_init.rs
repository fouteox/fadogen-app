use crate::domain::projects::generation::process::{CommandRunner, git_command};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;
use std::process::Command;

type Result<T> = crate::domain::projects::error::Result<T>;

/// Builds the initial-commit command.
///
/// The git identity is supplied inline via `-c` so the commit never fails when
/// the user has no global `user.name` / `user.email` (or git is forbidden from
/// auto-deriving one), which would otherwise abort generation as the last
/// pipeline step and delete the freshly scaffolded project.
fn commit_command(project_path: &Path) -> Command {
    git_command(
        project_path,
        &[
            "-c",
            "user.name=Fadogen",
            "-c",
            "user.email=fadogen@localhost",
            "commit",
            "-m",
            "Initial commit",
        ],
    )
}

pub async fn git_init(
    runner: &impl CommandRunner,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    runner
        .run(
            git_command(project_path, &["init"]),
            "git:init",
            Some(emitter),
        )
        .await?;
    runner
        .run(
            git_command(project_path, &["add", "."]),
            "git:add",
            Some(emitter),
        )
        .await?;
    runner
        .run(commit_command(project_path), "git:commit", Some(emitter))
        .await?;
    Ok(())
}

#[cfg(test)]
mod orchestration_tests {
    use super::*;
    use crate::domain::projects::generation::scripted_commands::{
        ScriptedCommands, command_failed,
    };
    use std::sync::Arc;

    fn silent_emitter() -> EventEmitter {
        Arc::new(|_: &str, _: serde_json::Value| {})
    }

    #[tokio::test]
    async fn the_three_git_gestures_run_in_the_project_with_a_pinned_identity() {
        let runner = ScriptedCommands::new().oks(3);
        let project = Path::new("/projects/alpha");

        git_init(&runner, project, &silent_emitter()).await.unwrap();

        let calls = runner.calls();
        assert_eq!(runner.steps(), ["git:init", "git:add", "git:commit"]);
        for call in &calls {
            assert_eq!(call.program, "git");
            assert_eq!(call.current_dir.as_deref(), Some(project));
            assert!(call.streamed);
        }
        assert_eq!(calls[0].args, ["init"]);
        assert_eq!(calls[1].args, ["add", "."]);
        assert_eq!(
            calls[2].args,
            [
                "-c",
                "user.name=Fadogen",
                "-c",
                "user.email=fadogen@localhost",
                "commit",
                "-m",
                "Initial commit",
            ]
        );
    }

    #[tokio::test]
    async fn the_first_refusal_abandons_the_remaining_gestures() {
        let runner = ScriptedCommands::new().ok("").result(Err(command_failed(
            "git:add",
            "fatal: not a git repository",
        )));

        let error = git_init(&runner, Path::new("/projects/alpha"), &silent_emitter())
            .await
            .unwrap_err();

        assert!(matches!(
            error,
            crate::domain::projects::error::ProjectError::CommandFailed { ref command, .. }
                if command == "git:add"
        ));
        assert_eq!(runner.steps(), ["git:init", "git:add"]);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn initial_commit_succeeds_without_global_git_identity() {
        let base = tempfile::tempdir().unwrap();
        let repo = base.path().join("repo");
        std::fs::create_dir(&repo).unwrap();

        // A global config that forbids git from auto-deriving a `username@host`
        // identity, so a commit without an explicit identity fails, exactly the
        // situation (CI, containers, `useConfigOnly`) the inline `-c user.*` must
        // survive without aborting generation.
        let gitconfig = base.path().join("gitconfig");
        std::fs::write(&gitconfig, "[user]\n\tuseConfigOnly = true\n").unwrap();

        let isolate = |cmd: &mut Command| {
            cmd.current_dir(&repo)
                .env("GIT_CONFIG_GLOBAL", &gitconfig)
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env_remove("GIT_AUTHOR_NAME")
                .env_remove("GIT_AUTHOR_EMAIL")
                .env_remove("GIT_COMMITTER_NAME")
                .env_remove("GIT_COMMITTER_EMAIL");
        };

        let mut init = Command::new("git");
        init.args(["init"]);
        isolate(&mut init);
        assert!(init.status().expect("git init").success(), "git init");

        std::fs::write(repo.join("README.md"), b"hi").unwrap();

        let mut add = Command::new("git");
        add.args(["add", "."]);
        isolate(&mut add);
        assert!(add.status().expect("git add").success(), "git add");

        // The real commit command, run under the same identity-less environment.
        let mut commit = commit_command(&repo);
        isolate(&mut commit);
        assert!(
            commit.status().expect("git commit").success(),
            "initial commit must succeed without a global git identity"
        );
    }
}
