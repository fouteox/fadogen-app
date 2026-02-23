//! Fallback page utilities.
//!
//! Provides a unified 404 page for unconfigured domains.
//! The source template uses `__HOSTNAME__` placeholder, which each server
//! substitutes using its native method:
//! - Caddy: `{host}` placeholder in respond directive
//! - Nginx: `sub_filter '__HOSTNAME__' $host;`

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
