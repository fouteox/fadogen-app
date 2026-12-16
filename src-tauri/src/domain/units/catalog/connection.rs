/// Rebuilds a normalized connection URL on the loopback: derived identity
/// in the components, residual options in the query (which outranks the
/// components on re-read, consistently with the derivation's own merge).
/// Components are percent-encoded.
///
/// The PHP member is pinned to it, and a native switch plan writes the same
/// shape back into the project's `.env` when its port moves, both address
/// 127.0.0.1, the pod loopback there and the machine's own here.
pub(crate) fn rebuild_connection_url(
    scheme: &str,
    username: &str,
    password: &str,
    port: u16,
    database: Option<&str>,
    options: &[(String, String)],
) -> String {
    use std::fmt::Write;
    let mut url = format!("{scheme}://");
    if !username.is_empty() || !password.is_empty() {
        url.push_str(&percent_encode(username));
        if !password.is_empty() {
            url.push(':');
            url.push_str(&percent_encode(password));
        }
        url.push('@');
    }
    let _ = write!(url, "127.0.0.1:{port}");
    if let Some(database) = database {
        url.push('/');
        url.push_str(&percent_encode(database));
    }
    let mut separator = '?';
    for (key, value) in options {
        url.push(separator);
        separator = '&';
        url.push_str(&percent_encode(key));
        url.push('=');
        url.push_str(&percent_encode(value));
    }
    url
}

/// `rawurlencode`: everything but the unreserved characters becomes `%XX`.
fn percent_encode(component: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(component.len());
    for byte in component.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(*byte as char);
            }
            byte => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}
