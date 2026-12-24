//! Parsing of Ansible's human-readable stdout.
//!
//! [`SshClient`](crate::infra::ssh::SshClient) streams raw bytes, so this module
//! provides a [`LineAssembler`] to recover complete lines across chunk
//! boundaries, plus pure helpers to turn those lines into progress labels and
//! failure summaries. Everything here is deterministic and unit-tested.

const MAX_LINE_BYTES: usize = 8192;
const MAX_FAILURES: usize = 16;
const MAX_REASON_CHARS: usize = 1000;

/// Stream progress and keep only a bounded summary for a nonzero exit.
#[derive(Default)]
pub struct LineAssembler {
    buffer: Vec<u8>,
    truncated: bool,
    in_recap: bool,
    /// Why the last failed task failed: a rescued one is followed by the run's
    /// own failure, or by a recap without any.
    reason: Option<String>,
    failures: Vec<String>,
}

impl LineAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push<F: FnMut(&str)>(&mut self, bytes: &[u8], mut on_line: F) {
        for chunk in bytes.split_inclusive(|&b| b == b'\n') {
            let line = chunk.strip_suffix(b"\n").unwrap_or(chunk);
            let take = line.len().min(MAX_LINE_BYTES - self.buffer.len());
            self.buffer.extend_from_slice(&line[..take]);
            self.truncated |= take < line.len();
            if chunk.ends_with(b"\n") {
                self.emit(&mut on_line);
            }
        }
    }

    pub fn flush<F: FnMut(&str)>(&mut self, mut on_line: F) {
        if !self.buffer.is_empty() {
            self.emit(&mut on_line);
        }
    }

    fn emit(&mut self, on_line: &mut impl FnMut(&str)) {
        let text = String::from_utf8_lossy(&self.buffer);
        let line = text.trim_end_matches('\r');
        if self.truncated {
            on_line(&format!("{line} [truncated]"));
        } else {
            if line.contains("PLAY RECAP") {
                self.in_recap = true;
            } else if line.starts_with("fatal: [") {
                self.reason = failure_reason(line);
            } else if self.in_recap
                && self.failures.len() < MAX_FAILURES
                && !line.contains("***")
                && let Some(stats) = parse_recap_line(line)
            {
                if stats.failed > 0 {
                    let reason = self
                        .reason
                        .take()
                        .map(|reason| format!(": {reason}"))
                        .unwrap_or_default();
                    self.failures.push(format!(
                        "{}: {} failed task(s){reason}",
                        stats.host, stats.failed
                    ));
                }
                if stats.unreachable > 0 && self.failures.len() < MAX_FAILURES {
                    self.failures.push(format!("{}: unreachable", stats.host));
                }
            }
            on_line(line);
        }
        self.buffer.clear();
        self.truncated = false;
    }

    pub fn failure_summary(&self) -> Option<String> {
        (!self.failures.is_empty()).then(|| self.failures.join("\n"))
    }
}

/// What a failed task reports in its `fatal: [host]: FAILED! => {…}` line: the
/// end of the error output of its command, or else the module's own message.
/// Ansible censors both for a task marked `no_log`.
fn failure_reason(line: &str) -> Option<String> {
    let (_, result) = line.split_once(" => ")?;
    let result: serde_json::Value = serde_json::from_str(result).ok()?;
    let reason = ["stderr", "msg"]
        .iter()
        .filter_map(|key| result[key].as_str())
        .map(str::trim)
        .find(|reason| !reason.is_empty())?;
    let skipped = reason.chars().count().saturating_sub(MAX_REASON_CHARS);
    Some(reason.chars().skip(skipped).collect())
}

/// A user-facing progress label derived from a `TASK [...]` header line.
///
/// Role tasks (`TASK [rolename : description]`) surface the role; plain tasks
/// surface the task name.
pub fn task_label(line: &str) -> Option<String> {
    let start = line.find("TASK [")? + "TASK [".len();
    let end = line[start..].find(']')? + start;
    let inner = line[start..end].trim();

    match inner.split_once(" : ") {
        Some((role, _)) => Some(format!("Applying: {role}")),
        None => Some(format!("Running: {inner}")),
    }
}

/// Per-host counters extracted from a `PLAY RECAP` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecapStats {
    /// Host the stats belong to.
    pub host: String,
    /// Number of failed tasks.
    pub failed: u32,
    /// Whether the host was unreachable (`unreachable=N`).
    pub unreachable: u32,
}

/// Parses a single `PLAY RECAP` stats line, e.g.
/// `web : ok=10 changed=3 unreachable=0 failed=1 ...`. Returns `None` for
/// separators or non-stats lines.
pub fn parse_recap_line(line: &str) -> Option<RecapStats> {
    let (host, stats) = line.split_once(':')?;
    let host = host.trim();
    if host.is_empty() || !stats.contains("ok=") {
        return None;
    }

    Some(RecapStats {
        host: host.to_string(),
        failed: stat_count(stats, "failed"),
        unreachable: stat_count(stats, "unreachable"),
    })
}

/// Extracts the integer following `key=` in an Ansible stats line.
fn stat_count(stats: &str, key: &str) -> u32 {
    stats
        .split_whitespace()
        .find_map(|token| {
            token
                .strip_prefix(key)
                .and_then(|rest| rest.strip_prefix('='))
        })
        .and_then(|digits| digits.parse().ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_lines(assembler: &mut LineAssembler, chunk: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        assembler.push(chunk, |line| lines.push(line.to_string()));
        lines
    }

    #[test]
    fn line_assembler_splits_across_chunk_boundaries() {
        let mut assembler = LineAssembler::new();
        assert_eq!(collect_lines(&mut assembler, b"hel"), Vec::<String>::new());
        assert_eq!(collect_lines(&mut assembler, b"lo\nwor"), vec!["hello"]);

        let mut tail = Vec::new();
        assembler.flush(|line| tail.push(line.to_string()));
        assert_eq!(tail, vec!["wor"]);
    }

    #[test]
    fn line_assembler_strips_crlf() {
        let mut assembler = LineAssembler::new();
        assert_eq!(collect_lines(&mut assembler, b"a\r\nb\n"), vec!["a", "b"]);
    }

    #[test]
    fn task_label_handles_plain_and_role_tasks() {
        assert_eq!(
            task_label("TASK [Gathering Facts] ***").as_deref(),
            Some("Running: Gathering Facts")
        );
        assert_eq!(
            task_label("TASK [podman : Install Podman and its rootless dependencies] ***")
                .as_deref(),
            Some("Applying: podman")
        );
        assert_eq!(task_label("PLAY [all] ***"), None);
    }

    #[test]
    fn parse_recap_line_extracts_counts() {
        let line = "web : ok=10   changed=3    unreachable=0    failed=2    skipped=1";
        assert_eq!(
            parse_recap_line(line),
            Some(RecapStats {
                host: "web".to_string(),
                failed: 2,
                unreachable: 0,
            })
        );
        assert_eq!(parse_recap_line("PLAY RECAP *********"), None);
    }

    fn summarize_failures(lines: &[&str]) -> Option<String> {
        let mut assembler = LineAssembler::new();
        assembler.push(lines.join("\n").as_bytes(), |_| {});
        assembler.flush(|_| {});
        assembler.failure_summary()
    }

    #[test]
    fn oversized_chunks_do_not_hide_the_final_unterminated_recap() {
        let mut assembler = LineAssembler::new();
        for _ in 0..64 {
            assembler.push(&[b'x'; MAX_LINE_BYTES], |_| panic!("still one line"));
        }
        assert_eq!(assembler.buffer.len(), MAX_LINE_BYTES);
        let lines = collect_lines(&mut assembler, b"\nPLAY RECAP ***\nhost : ok=1 failed=1");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("[truncated]"));
        assembler.flush(|_| {});
        assert_eq!(
            assembler.failure_summary().as_deref(),
            Some("host: 1 failed task(s)")
        );
    }

    #[test]
    fn stats_outside_the_recap_are_ignored_and_failure_storage_is_bounded() {
        let mut assembler = LineAssembler::new();
        let stats = b"host : ok=1 failed=1 unreachable=1\n";
        assembler.push(stats, |_| {});
        assert!(assembler.failure_summary().is_none());
        assembler.push(b"PLAY RECAP ***\n", |_| {});
        for _ in 0..1000 {
            assembler.push(stats, |_| {});
        }
        assert_eq!(assembler.failures.len(), MAX_FAILURES);
    }

    #[test]
    fn summarize_failures_reports_failed_and_unreachable() {
        let lines = [
            "PLAY RECAP **********",
            "web : ok=5 changed=1 unreachable=0 failed=2 skipped=0",
            "db  : ok=0 changed=0 unreachable=1 failed=0 skipped=0",
        ];
        let summary = summarize_failures(&lines).unwrap();
        assert!(summary.contains("web: 2 failed task(s)"));
        assert!(summary.contains("db: unreachable"));
    }

    #[test]
    fn a_failed_task_says_why() {
        let recap = [
            "PLAY RECAP **********",
            "web : ok=5 changed=1 unreachable=0 failed=1 skipped=0",
        ];
        let summary = |fatal: &str| summarize_failures(&[fatal, recap[0], recap[1]]).unwrap();
        assert_eq!(
            summary(
                r#"fatal: [web]: FAILED! => {"changed": false, "msg": "non-zero return code", "stderr": "The previous proxy is back in place\n"}"#
            ),
            "web: 1 failed task(s): The previous proxy is back in place"
        );
        assert_eq!(
            summary(r#"fatal: [web]: FAILED! => {"msg": "No package found", "stderr": ""}"#),
            "web: 1 failed task(s): No package found"
        );
        assert_eq!(
            summary("fatal: [web]: FAILED! => {\"msg\": \"cut"),
            "web: 1 failed task(s)"
        );
        let long = format!(
            r#"fatal: [web]: FAILED! => {{"msg": "{}end"}}"#,
            "é".repeat(4000)
        );
        let summary = summary(&long);
        assert!(summary.ends_with("éend"));
        assert!(summary.chars().count() < 1100);
    }

    #[test]
    fn summarize_failures_is_none_on_clean_run() {
        let lines = [
            "PLAY RECAP **********",
            "web : ok=12 changed=4 unreachable=0 failed=0 skipped=2",
        ];
        assert_eq!(summarize_failures(&lines), None);
    }
}
