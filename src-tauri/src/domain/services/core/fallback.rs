//! Fallback page utilities.
//!
//! Provides the 404 page the Proxy local serves for unconfigured domains, in
//! both local modes. The source template uses a `__HOSTNAME__` placeholder
//! that Caddy substitutes through its `{host}` placeholder in the respond
//! directive.

/// Returns fallback HTML prepared for Caddyfile embedding.
/// - Escapes `{` with `\{` for Caddy (prevents placeholder interpretation)
/// - Replaces `__HOSTNAME__` with Caddy's `{host}` placeholder
pub fn get_fallback_html_for_caddy() -> String {
    const RAW_HTML: &str = include_str!("../../../../templates/fallback.html");

    // Escape braces for Caddy (use \{ to prevent placeholder parsing)
    // Then replace __HOSTNAME__ with unescaped {host} placeholder
    RAW_HTML
        .replace('{', r"\{")
        .replace("__HOSTNAME__", "{host}")
}
