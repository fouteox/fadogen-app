//! Parsing of Ansible's human-readable stdout.
//!
//! [`SshClient`](crate::infra::ssh::SshClient) streams raw bytes, so this module
//! provides a [`LineAssembler`] to recover complete lines across chunk
//! boundaries, plus pure helpers to turn those lines into progress labels and
//! failure summaries. Everything here is deterministic and unit-tested.

/// Reassembles complete lines from a byte stream delivered in arbitrary chunks.
#[derive(Default)]
pub struct LineAssembler {
    buffer: Vec<u8>,
}

impl LineAssembler {
    /// Creates an empty assembler.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk, invoking `on_line` once per completed line (trailing
    /// `\r`/`\n` stripped). Incomplete trailing data is retained until the next
    /// `push` or a final [`flush`](Self::flush).
    pub fn push<F: FnMut(&str)>(&mut self, bytes: &[u8], mut on_line: F) {
        self.buffer.extend_from_slice(bytes);
        while let Some(pos) = self.buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=pos).collect();
            let text = String::from_utf8_lossy(&line);
            on_line(text.trim_end_matches(['\r', '\n']));
        }
    }

    /// Emits any buffered partial line that was not newline-terminated.
    pub fn flush<F: FnMut(&str)>(&mut self, mut on_line: F) {
        if !self.buffer.is_empty() {
            let text = String::from_utf8_lossy(&self.buffer);
            on_line(text.trim_end_matches(['\r', '\n']));
            self.buffer.clear();
        }
    }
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

/// Summarizes failures found after the `PLAY RECAP` marker, or `None` if the
/// run reported no failed/unreachable hosts.
pub fn summarize_failures(lines: &[&str]) -> Option<String> {
    let recap_idx = lines.iter().position(|l| l.contains("PLAY RECAP"))?;

    let mut failures = Vec::new();
    for line in &lines[recap_idx + 1..] {
        if line.contains("***") || line.trim().is_empty() {
            continue;
        }
        if let Some(stats) = parse_recap_line(line) {
            if stats.failed > 0 {
                failures.push(format!("{}: {} failed task(s)", stats.host, stats.failed));
            }
            if stats.unreachable > 0 {
                failures.push(format!("{}: unreachable", stats.host));
            }
        }
    }

    (!failures.is_empty()).then(|| failures.join("\n"))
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
    fn summarize_failures_is_none_on_clean_run() {
        let lines = [
            "PLAY RECAP **********",
            "web : ok=12 changed=4 unreachable=0 failed=0 skipped=2",
        ];
        assert_eq!(summarize_failures(&lines), None);
    }
}
