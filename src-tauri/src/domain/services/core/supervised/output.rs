//! Bounded output shared by the process readers and the project page.
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::Arc;

const OUTPUT_LINES: usize = 40;
const LINE_BYTES: usize = 8192;
const TRUNCATED: &str = " [truncated]";

pub(crate) type Output = Arc<parking_lot::Mutex<VecDeque<String>>>;

/// Return false for transient progress updates that do not belong in the journal.
pub(crate) type LineFilter = Arc<dyn Fn(&str, bool) -> bool + Send + Sync>;

/// Cargo rewrites its progress line without a newline. Return on CR immediately,
/// skipping a possible LF on the next read, even across buffer boundaries.
/// Other processes retain their original newline framing.
fn read_line(
    reader: &mut impl BufRead,
    bytes: &mut Vec<u8>,
    progress: bool,
    after_cr: &mut bool,
) -> io::Result<Option<String>> {
    bytes.clear();
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            if bytes.is_empty() {
                return Ok(None);
            }
            break;
        }
        if std::mem::take(after_cr) && chunk[0] == b'\n' {
            reader.consume(1);
            continue;
        }
        let end = chunk
            .iter()
            .position(|&b| b == b'\n' || (progress && b == b'\r'));
        let length = end.unwrap_or(chunk.len());
        // Drain even unterminated lines, retaining at most enough space for a trailing CR.
        bytes.extend_from_slice(&chunk[..length.min(LINE_BYTES + 2 - bytes.len())]);
        if let Some(i) = end {
            *after_cr = chunk[i] == b'\r';
            if !progress && bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
            reader.consume(i + 1);
            break;
        }
        reader.consume(length);
    }
    let text = String::from_utf8_lossy(bytes);
    if text.len() <= LINE_BYTES {
        return Ok(Some(text.into_owned()));
    }
    let end = text.floor_char_boundary(LINE_BYTES - TRUNCATED.len());
    Ok(Some(format!("{}{TRUNCATED}", &text[..end])))
}

pub(super) fn collect_output<R: Read + Send + 'static>(
    stream: R,
    prefix: String,
    output: Output,
    filter: Option<LineFilter>,
    stderr: bool,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        let mut after_cr = false;
        while let Ok(Some(line)) =
            read_line(&mut reader, &mut bytes, filter.is_some(), &mut after_cr)
        {
            if filter.as_ref().is_some_and(|accept| !accept(&line, stderr)) {
                continue;
            }
            log::info!("{prefix} {line}");
            let mut lines = output.lock();
            if lines.len() >= OUTPUT_LINES {
                lines.pop_front();
            }
            lines.push_back(line);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn capture(stream: impl Read + Send + 'static) -> VecDeque<String> {
        let output = Output::default();
        collect_output(stream, "test".into(), output.clone(), None, false)
            .join()
            .unwrap();
        output.lock().clone()
    }

    #[test]
    fn carriage_returns_publish_immediately_and_crlf_is_one_boundary() {
        let mut reader = BufReader::with_capacity(1, &b"one\rtwo\r\n\nlast"[..]);
        let mut after_cr = false;
        let mut bytes = vec![];
        let mut next = || read_line(&mut reader, &mut bytes, true, &mut after_cr).unwrap();
        for line in ["one", "two", "", "last"] {
            assert_eq!(next().as_deref(), Some(line));
        }
        assert_eq!(next(), None);
    }

    #[test]
    fn oversized_output_is_drained_before_the_next_line() {
        let stream = io::repeat(b'x')
            .take(2 * 1024 * 1024)
            .chain(&b"\nready\n"[..]);
        let lines = capture(stream);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].len(), LINE_BYTES);
        assert!(lines[0].ends_with(TRUNCATED));
        assert_eq!(lines[1], "ready");
    }

    #[test]
    fn decoding_errors_do_not_end_capture_or_split_characters() {
        let mut bytes = vec![0xff; LINE_BYTES];
        bytes.extend_from_slice(b"\n\xff\n\r\nlast");
        let lines = capture(io::Cursor::new(bytes));
        assert!(lines[0].len() <= LINE_BYTES);
        assert!(lines[0].ends_with(TRUNCATED));
        assert_eq!(lines[1], "\u{fffd}");
        assert_eq!(lines[2], "");
        assert_eq!(lines[3], "last");
    }

    #[test]
    fn the_boundary_accepts_crlf_and_the_buffer_keeps_the_latest_lines() {
        let full = "a".repeat(LINE_BYTES);
        let lines = capture(io::Cursor::new(format!(
            "{}{full}\r\n",
            "old\n".repeat(OUTPUT_LINES)
        )));
        assert_eq!(lines.len(), OUTPUT_LINES);
        assert_eq!(lines.back(), Some(&full));
    }
}
