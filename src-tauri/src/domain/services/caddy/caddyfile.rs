//! Caddyfile generation and management.
//!
//! Generates Caddyfile configurations for PHP projects.

use super::pki::CA_NAME;
use crate::domain::projects::DevMode;
use crate::domain::projects::Project;
use crate::domain::projects::model::{RESERVED_HOSTNAMES, VERSION_DEFAULT};
use crate::domain::projects::{processes::waiting::Pages, server::ProjectServer};
use crate::domain::services::core::fallback::get_fallback_html_for_caddy;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mailpit::MAILPIT_UI_PORT;
use crate::domain::services::reverb::model::REVERB_PROXY_SUBDOMAIN;
use crate::infra::paths;
use std::path::Path;

mod files;
mod host;
mod site;
#[cfg(test)]
mod tests;

pub(super) use files::{is_tunnel_file, project_file_name, write_project_caddyfile};
pub use files::{
    remove_all_tunnel_caddyfiles, remove_project_caddyfile, remove_tunnel_caddyfile,
    write_tunnel_caddyfile,
};
pub(crate) use host::project_hostname_slug;
pub use host::{hostname_candidate, sanitize_hostname};
pub(super) use site::ProjectProxyTargets;
#[cfg(test)]
pub(super) use site::{native_upstream, tunnel_caddyfile_content, waiting_proxy};

/// The host the Proxy local serves a shared native service on. The blocks
/// below are mounted here, and a generated project's `.env` addresses the
/// service by the same name: both sides compose it here, so neither can drift
/// onto a name the other does not know.
pub fn shared_service_host(subdomain: &str) -> String {
    format!("{subdomain}.dev.localhost")
}

/// Announces `localhost` as another address of a local site (RFC 7838).
///
/// Safari sends every name but `localhost` to iCloud Private Relay, which
/// cannot reach a local site: it warns before the page, and refuses what the
/// page loads. Once a site has answered with this header, Safari connects to
/// `localhost` over HTTP/3 for it, without the relay, and the URL, the
/// certificate and the cookies stay those of the site. The directive sets the
/// header before the site answers, so that an error page cannot bring back
/// the default of Caddy, which names the site itself. A tunnel never carries
/// it: a visitor would look for the site on their own machine.
const LOCALHOST_ALTERNATIVE: &str = r#"header Alt-Svc `h3="localhost:443"; ma=2592000; persist=1`"#;

/// Closes the connection of any other computer, ahead of whatever the site
/// serves: the Proxy local listens on every address of the machine, macOS
/// letting no user bind port 443 of the loopback alone, and what it serves is
/// for this computer. `cloudflared` reaches it from the loopback too, and a pod
/// joins the native services by their own ports.
const THIS_COMPUTER_ONLY: &str = "@elsewhere not remote_ip 127.0.0.0/8 ::1\n    abort @elsewhere";

/// The global option [`THIS_COMPUTER_ONLY`] needs: Caddy runs `abort` after
/// `redir` and `handle` by default, which would have answered already.
pub(super) const ABORT_FIRST: &str = "order abort first";

/// Where the Proxy local listens: every address, Caddy's own default.
#[cfg(not(all(feature = "webdriver", target_os = "linux")))]
const LISTENER: &str = "";

/// Some hosted Linux runners hold `127.0.0.2:443` for a proxy of their own,
/// which refuses port 443 on every address to anyone else. The end-to-end
/// suite joins the Proxy local on `127.0.0.1`, so its build listens there
/// alone and leaves the runner's proxy in place. A shipped build never carries
/// the feature, `src-tauri/src/app/mod.rs` refusing it out of debug.
#[cfg(all(feature = "webdriver", target_os = "linux"))]
const LISTENER: &str = "\n    default_bind 127.0.0.1";

/// Generates a reverse proxy block for a service with HTTPS + TLS internal + HTTP redirect.
fn generate_reverse_proxy_block(comment: &str, subdomain: &str, port: u16) -> String {
    let host = shared_service_host(subdomain);
    format!(
        r#"
# {comment}
https://{host} {{
    {THIS_COMPUTER_ONLY}
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    {LOCALHOST_ALTERNATIVE}
    reverse_proxy 127.0.0.1:{port}
}}

http://{host} {{
    {THIS_COMPUTER_ONLY}
    redir https://{{host}}{{uri}} permanent
}}
"#
    )
}

/// The blocks the Proxy local serves for the shared native services: Mailpit
/// always, the three optional singletons once they are installed and their
/// port is known. Pure (no IO) so the hostnames a generated project's `.env`
/// addresses are testable against what is actually mounted.
fn shared_service_blocks(
    reverb_port: Option<u16>,
    garage_s3_port: Option<u16>,
    typesense_port: Option<u16>,
) -> String {
    let mailpit_block =
        generate_reverse_proxy_block("Mailpit email testing UI", "mail", MAILPIT_UI_PORT);
    let reverb_block = reverb_port
        .map(|p| generate_reverse_proxy_block("Reverb WebSocket server", REVERB_PROXY_SUBDOMAIN, p))
        .unwrap_or_default();
    let garage_block = garage_s3_port
        .map(|p| generate_reverse_proxy_block("Garage S3-compatible storage", "s3", p))
        .unwrap_or_default();
    let typesense_block = typesense_port
        .map(|p| generate_reverse_proxy_block("Typesense search server", "typesense", p))
        .unwrap_or_default();
    format!("{mailpit_block}{reverb_block}{garage_block}{typesense_block}")
}

/// What the Proxy local serves for the native stack, on top of the shared
/// services and the fallback page: the projects directory import and the
/// phpinfo page, both of which target the default PHP-FPM.
pub struct NativeTargets<'a> {
    pub phpinfo_dir: &'a str,
    pub php_address: &'a str,
}

/// The certificate of the wildcard host and of `localhost`, issued by the app.
///
/// A browser that follows [`LOCALHOST_ALTERNATIVE`] asks for the certificate
/// of `localhost` and accepts it only if it also covers the site, which none
/// of those Caddy issues does, each for one name.
pub struct ServerCertificate<'a> {
    pub cert: &'a str,
    pub key: &'a str,
}

/// Generates the main Caddyfile: PKI configuration, shared service reverse
/// proxies (Mailpit always, Reverb/Garage/Typesense when a port is given),
/// the project Caddyfiles import, the phpinfo page served through the
/// default PHP-FPM, and the fallback catch-all.
///
/// The phpinfo block is always rendered: the default PHP-FPM runs whatever
/// the projects' modes are (ADR 0025), and the projects directory is
/// imported in every case, each project's own file decides whether it is a
/// `php_fastcgi` or a `reverse_proxy`.
pub fn generate_main_caddyfile(
    default_php_version: &str,
    reverb_port: Option<u16>,
    garage_s3_port: Option<u16>,
    typesense_port: Option<u16>,
) -> Result<()> {
    let caddyfile = paths::caddyfile_path()?;
    let cert_path = paths::ca_cert_path()?;
    let key_path = paths::ca_key_path()?;

    let proxy_blocks = shared_service_blocks(reverb_port, garage_s3_port, typesense_port);

    let phpinfo_dir = paths::phpinfo_dir()?;
    std::fs::create_dir_all(&phpinfo_dir)?;
    let phpinfo_file = phpinfo_dir.join("index.php");
    if !phpinfo_file.exists() {
        std::fs::write(&phpinfo_file, "<?php phpinfo();")?;
    }
    let php_address = crate::domain::services::php::service::fpm_address(default_php_version)?;
    let native = NativeTargets {
        phpinfo_dir: &phpinfo_dir.to_string_lossy(),
        php_address: &php_address,
    };

    let admin_socket = paths::caddy_admin_socket_path()?;
    let content = build_main_caddyfile_content(
        &cert_path.to_string_lossy(),
        &key_path.to_string_lossy(),
        &ServerCertificate {
            cert: &paths::server_cert_path()?.to_string_lossy(),
            key: &paths::server_key_path()?.to_string_lossy(),
        },
        &native,
        &proxy_blocks,
        &admin_socket.to_string_lossy(),
    );

    std::fs::write(&caddyfile, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Caddyfile: {}", e)))?;

    Ok(())
}

/// Builds the main Caddyfile content. Pure (no IO) so it is unit-testable.
///
/// `native` carries the blocks that target the default PHP-FPM (project
/// import, phpinfo); both are always rendered (ADR 0025).
///
/// `admin_socket` moves the admin API off its default TCP address onto that
/// AF_UNIX socket, which no pod reaches through the host gateway, issues
/// #313 and #315. Under Unix the `0600` mode keeps it to the user. Under
/// Windows the mode only clears the read-only attribute: the socket file
/// inherits the ACL of the app data directory, and the suffix stays so one
/// form is rendered everywhere. `caddy reload --config` reads the address
/// back from the adapted Caddyfile, so the reload needs no flag.
///
/// Filesystem paths (`cert`/`key`/`phpinfo_dir`/`admin_socket`) are emitted as
/// backtick-quoted tokens after `escape_caddy_value`, so Windows backslashes
/// survive verbatim, inside double quotes Caddy would treat them as escape
/// sequences.
pub(super) fn build_main_caddyfile_content(
    cert: &str,
    key: &str,
    server: &ServerCertificate<'_>,
    native: &NativeTargets<'_>,
    proxy_blocks: &str,
    admin_socket: &str,
) -> String {
    let native_blocks = build_native_blocks(native);
    format!(
        r#"# Fadogen main Caddyfile
# Auto-generated - do not edit

{{
    admin `unix/{admin_socket}|0600`
    skip_install_trust
    {ABORT_FIRST}{LISTENER}
    pki {{
        ca local {{
            name "{ca_name}"
            root {{
                format pem_file
                cert `{cert}`
                key `{key}`
            }}
        }}
    }}
}}

import projects/*
{native_blocks}{proxy_blocks}
# HTTPS fallback for unconfigured domains (low priority due to wildcard), and
# the certificate of localhost, which every site announces
https://*.dev.localhost, https://localhost {{
    {THIS_COMPUTER_ONLY}
    tls `{server_cert}` `{server_key}`
    {LOCALHOST_ALTERNATIVE}
    header Content-Type text/html
    respond <<HTML
{fallback_html}
HTML 404
}}

# HTTP -> HTTPS redirect for fallback
http://*.dev.localhost {{
    {THIS_COMPUTER_ONLY}
    redir https://{{host}}{{uri}} permanent
}}
"#,
        ca_name = CA_NAME,
        cert = escape_caddy_value(cert),
        key = escape_caddy_value(key),
        server_cert = escape_caddy_value(server.cert),
        server_key = escape_caddy_value(server.key),
        admin_socket = escape_caddy_value(admin_socket),
        native_blocks = native_blocks,
        proxy_blocks = proxy_blocks,
        fallback_html = get_fallback_html_for_caddy(),
    )
}

/// The Native mode blocks: the phpinfo page served through the default
/// PHP-FPM. The project import is shared by both modes, in Container mode
/// the project files carry reverse proxy blocks to the pods (ADR 0014).
fn build_native_blocks(native: &NativeTargets<'_>) -> String {
    format!(
        r#"
# phpinfo utility page
https://phpinfo.dev.localhost {{
    {THIS_COMPUTER_ONLY}
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    {LOCALHOST_ALTERNATIVE}
    root * `{phpinfo_dir}`
    php_fastcgi {php_address}
    file_server
}}

http://phpinfo.dev.localhost {{
    {THIS_COMPUTER_ONLY}
    redir https://{{host}}{{uri}} permanent
}}
"#,
        phpinfo_dir = escape_caddy_value(native.phpinfo_dir),
        php_address = native.php_address,
    )
}

/// Sanitizes a value before interpolating it into generated Caddyfile text.
///
/// Paths are emitted as backtick-quoted tokens (`root * ` `` `{path}` ``), inside
/// which Caddy treats every character literally, so backslashes (Windows paths)
/// and double quotes are preserved as-is and the only character that could close
/// the token is a backtick. Names appear in `#` comments where a newline would
/// start a directive line. We therefore strip ASCII control characters and
/// backticks, leaving everything else intact.
fn escape_caddy_value(s: &str) -> String {
    s.chars().filter(|c| !c.is_control() && *c != '`').collect()
}
