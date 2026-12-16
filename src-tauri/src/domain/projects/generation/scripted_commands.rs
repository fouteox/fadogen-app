//! Scripted fake of the process seam for tests.
//!
//! A test scripts the answer each command will get, in order, then runs the
//! orchestration under test and asserts on the recorded commands. A command
//! run without a scripted answer panics, so a test cannot silently drift from
//! the scenario it describes.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Command;
use std::sync::Mutex;

use super::process::CommandRunner;
use crate::domain::projects::error::ProjectError;
use crate::shared::event_emitter::EventEmitter;

type Result<T> = crate::domain::projects::error::Result<T>;

/// One command handed to the seam, as recorded by [`ScriptedCommands`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedCommand {
    pub step: String,
    pub program: String,
    pub args: Vec<String>,
    pub current_dir: Option<PathBuf>,
    /// The variables the command sets explicitly, `None` for a removal.
    pub envs: Vec<(String, Option<String>)>,
    /// Whether the step asked for its output lines to be streamed.
    pub streamed: bool,
}

impl RecordedCommand {
    /// The value the command sets for `key`, when it sets one.
    pub fn env(&self, key: &str) -> Option<&str> {
        self.envs
            .iter()
            .find(|(name, _)| name == key)
            .and_then(|(_, value)| value.as_deref())
    }
}

#[derive(Default)]
pub struct ScriptedCommands {
    answers: Mutex<VecDeque<Result<String>>>,
    scaffold: Option<fn(&std::path::Path)>,
    calls: Mutex<Vec<RecordedCommand>>,
}

impl ScriptedCommands {
    pub fn new() -> Self {
        Self::default()
    }

    /// Populate the target only when the simulated create-project succeeds.
    pub fn with_scaffold(mut self, create: fn(&std::path::Path)) -> Self {
        self.scaffold = Some(create);
        self
    }

    /// Scripts the next answer as a success carrying `stdout`.
    pub fn ok(self, stdout: &str) -> Self {
        self.result(Ok(stdout.to_string()))
    }

    /// Scripts `count` successes with an empty stdout.
    pub fn oks(self, count: usize) -> Self {
        (0..count).fold(self, |runner, _| runner.ok(""))
    }

    pub fn result(self, result: Result<String>) -> Self {
        self.answers.lock().unwrap().push_back(result);
        self
    }

    /// Every command run through the seam so far, in order.
    pub fn calls(&self) -> Vec<RecordedCommand> {
        self.calls.lock().unwrap().clone()
    }

    /// The step names of the recorded commands, in order.
    pub fn steps(&self) -> Vec<String> {
        self.calls().into_iter().map(|call| call.step).collect()
    }
}

impl CommandRunner for ScriptedCommands {
    async fn run(
        &self,
        cmd: Command,
        step_name: &str,
        emitter: Option<&EventEmitter>,
    ) -> Result<String> {
        let text = |value: &std::ffi::OsStr| value.to_string_lossy().into_owned();
        self.calls.lock().unwrap().push(RecordedCommand {
            step: step_name.to_string(),
            program: text(cmd.get_program()),
            args: cmd.get_args().map(text).collect(),
            current_dir: cmd.get_current_dir().map(PathBuf::from),
            envs: cmd
                .get_envs()
                .map(|(key, value)| (text(key), value.map(text)))
                .collect(),
            streamed: emitter.is_some(),
        });
        let result = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("ScriptedCommands: unscripted call to `{step_name}`"));
        if result.is_ok()
            && step_name == "scaffold"
            && let Some(create) = self.scaffold
        {
            let parent = cmd.get_current_dir().expect("composer working directory");
            let name = cmd.get_args().nth(3).expect("create-project target");
            create(&parent.join(name));
        }
        result
    }
}

/// An emitter that drops every event, for tests that assert on commands.
pub fn silent_emitter() -> EventEmitter {
    std::sync::Arc::new(|_: &str, _: serde_json::Value| {})
}

/// Convenience for tests that script a refused command.
pub fn command_failed(step: &str, stderr: &str) -> ProjectError {
    ProjectError::CommandFailed {
        command: step.to_string(),
        exit_code: 1,
        stderr: stderr.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[should_panic(expected = "ScriptedCommands: unscripted call to `git:init`")]
    async fn a_call_without_a_scripted_answer_fails_loudly() {
        let runner = ScriptedCommands::new();
        let _ = runner.run(Command::new("git"), "git:init", None).await;
    }

    #[tokio::test]
    async fn a_command_is_recorded_without_being_started() {
        let runner = ScriptedCommands::new().ok("done");
        let mut cmd = Command::new("/no/such/program");
        cmd.args(["one", "two"])
            .current_dir("/somewhere")
            .env("PHP_INI_SCAN_DIR", "/conf/");

        let stdout = runner.run(cmd, "scaffold", None).await.unwrap();

        assert_eq!(stdout, "done");
        assert_eq!(
            runner.calls(),
            vec![RecordedCommand {
                step: "scaffold".into(),
                program: "/no/such/program".into(),
                args: vec!["one".into(), "two".into()],
                current_dir: Some(PathBuf::from("/somewhere")),
                envs: vec![("PHP_INI_SCAN_DIR".into(), Some("/conf/".into()))],
                streamed: false,
            }]
        );
    }
}
