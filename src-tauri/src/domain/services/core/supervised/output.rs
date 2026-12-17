//! Bounded output shared by the process readers and the project page.
use std::collections::VecDeque;
use std::io::{self, BufRead, BufReader, Read};
use std::sync::Arc;

const OUTPUT_LINES: usize = 40;
const LINE_BYTES: usize = 8192;
const TRUNCATED: &str = " [truncated]";

pub(crate) type Output = Arc<parking_lot::Mutex<VecDeque<String>>>;

/// Bound the read itself, including when a child never prints a newline.
/// Leave room for CRLF and drain the rest of a long line without storing it.
fn read_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<Option<String>> {
    bytes.clear();
    let limit = (LINE_BYTES + 2) as u64;
    let read = reader.by_ref().take(limit).read_until(b'\n', bytes)?;
    if read == 0 {
        return Ok(None);
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    } else if read == LINE_BYTES + 2 {
        reader.skip_until(b'\n')?;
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
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut bytes = Vec::new();
        while let Ok(Some(line)) = read_line(&mut reader, &mut bytes) {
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
        collect_output(stream, "test".into(), output.clone())
            .join()
            .unwrap();
        output.lock().clone()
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
