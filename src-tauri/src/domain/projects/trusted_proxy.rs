use super::server::ProjectServer;
use std::{io, path::Path};

#[derive(serde::Serialize, specta::Type)]
pub struct ProxyNotice {
    pub path: String,
    pub line: String,
}

pub async fn notice(kind: ProjectServer, root: &Path) -> io::Result<Option<ProxyNotice>> {
    let (path, line) = match kind {
        ProjectServer::LaravelRust => (
            "src/app.rs",
            r#"middleware.trust_proxies(["127.0.0.1", "::1"]);"#,
        ),
        ProjectServer::LaravelGo => (
            "bootstrap/app.go",
            r#"m.Proxies = []string{"127.0.0.1", "::1"}"#,
        ),
        _ => return Ok(None),
    };
    match tokio::fs::read_to_string(root.join(path)).await {
        Ok(source) if configured(kind, &source) => return Ok(None),
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    Ok(Some(ProxyNotice {
        path: path.into(),
        line: line.into(),
    }))
}

// Only the identifiers and the next non-comment token matter. Skip literals
// before looking for comment delimiters, including URLs and raw strings.
fn configured(kind: ProjectServer, source: &str) -> bool {
    let rust = kind == ProjectServer::LaravelRust;
    let mut input = source.as_bytes();
    let mut call = false;
    while let Some((&first, rest)) = input.split_first() {
        if first.is_ascii_whitespace() {
            input = rest;
            continue;
        }
        if let Some(line) = input.strip_prefix(b"//") {
            input = line.splitn(2, |&b| b == b'\n').nth(1).unwrap_or_default();
            continue;
        }
        if let Some(block) = input.strip_prefix(b"/*") {
            input = skip_block(block, rust);
            continue;
        }
        if call && first == b'(' {
            return true;
        }
        call = false;
        if rust && first == b'r' {
            let hashes = rest.iter().take_while(|&&b| b == b'#').count();
            if rest.get(hashes) == Some(&b'"') {
                input = &rest[hashes + 1..];
                while let Some((byte, tail)) = input.split_first() {
                    input = tail;
                    if *byte == b'"'
                        && let Some(after) = tail.strip_prefix(&rest[..hashes])
                    {
                        input = after;
                        break;
                    }
                }
                continue;
            }
        }
        if first == b'"' || (!rust && matches!(first, b'`' | b'\'')) {
            input = rest;
            while let Some((&byte, tail)) = input.split_first() {
                input = tail;
                if byte == first {
                    break;
                }
                if byte == b'\\' && first != b'`' {
                    input = tail.get(1..).unwrap_or_default();
                }
            }
            continue;
        }
        let count = input
            .iter()
            .take_while(|&&b| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii())
            .count();
        let (token, tail) = input.split_at(count.max(1));
        if !rust && token == b"Proxies" {
            return true;
        }
        call = rust && token == b"trust_proxies";
        input = tail;
    }
    false
}

fn skip_block(mut input: &[u8], nested: bool) -> &[u8] {
    let mut depth = 1;
    while !input.is_empty() {
        if let Some(tail) = input.strip_prefix(b"*/") {
            depth -= 1;
            if depth == 0 {
                return tail;
            }
            input = tail;
        } else if nested && let Some(tail) = input.strip_prefix(b"/*") {
            depth += 1;
            input = tail;
        } else {
            input = &input[1..];
        }
    }
    input
}
#[cfg(test)]
mod tests {
    use super::*;
    use ProjectServer::{LaravelGo, LaravelRust};

    #[test]
    fn only_live_tokens_count() {
        for (kind, source) in [
            (LaravelRust, "/* outer /* nested */ trust_proxies([]) */"),
            (
                LaravelRust,
                r###"let docs = r#"example "trust_proxies([])" "#;"###,
            ),
            (
                LaravelRust,
                "// trust_proxies([])\ncustom_trust_proxies([])",
            ),
            (LaravelGo, "s := `m.Proxies`; /* m.Proxies */ // Proxies"),
            (LaravelGo, "m.OtherProxies = nil"),
        ] {
            assert!(!configured(kind, source), "{source}");
        }
        assert!(configured(
            LaravelRust,
            "middleware.trust_proxies /* local */ (hosts);"
        ));
        assert!(configured(
            LaravelGo,
            "url := \"https://site\"\nm.Proxies = hosts"
        ));
    }

    #[tokio::test]
    async fn the_notice_is_read_only_and_reflects_the_next_check() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(notice(LaravelGo, root).await.unwrap().is_some());
        std::fs::create_dir(root.join("bootstrap")).unwrap();
        let app = root.join("bootstrap/app.go");
        std::fs::write(&app, "// m.Proxies").unwrap();
        let hint = notice(LaravelGo, root).await.unwrap().unwrap();
        assert_eq!(hint.path, "bootstrap/app.go");
        assert_eq!(std::fs::read_to_string(&app).unwrap(), "// m.Proxies");
        std::fs::write(&app, hint.line).unwrap();
        assert!(notice(LaravelGo, root).await.unwrap().is_none());
        assert!(notice(ProjectServer::Php, root).await.unwrap().is_none());
    }
}
