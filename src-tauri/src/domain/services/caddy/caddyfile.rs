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

/// The host the Proxy local serves a shared native service on. The blocks
/// below are mounted here, and a generated project's `.env` addresses the
/// service by the same name: both sides compose it here, so neither can drift
/// onto a name the other does not know.
pub fn shared_service_host(subdomain: &str) -> String {
    format!("{subdomain}.dev.localhost")
}

/// Generates a reverse proxy block for a service with HTTPS + TLS internal + HTTP redirect.
fn generate_reverse_proxy_block(comment: &str, subdomain: &str, port: u16) -> String {
    let host = shared_service_host(subdomain);
    format!(
        r#"
# {comment}
https://{host} {{
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    reverse_proxy 127.0.0.1:{port}
}}

http://{host} {{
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
# HTTPS fallback for unconfigured domains (low priority due to wildcard)
https://*.dev.localhost {{
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    header Content-Type text/html
    respond <<HTML
{fallback_html}
HTML 404
}}

# HTTP -> HTTPS redirect for fallback
http://*.dev.localhost {{
    redir https://{{host}}{{uri}} permanent
}}
"#,
        ca_name = CA_NAME,
        cert = escape_caddy_value(cert),
        key = escape_caddy_value(key),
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
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    root * `{phpinfo_dir}`
    php_fastcgi {php_address}
    file_server
}}

http://phpinfo.dev.localhost {{
    redir https://{{host}}{{uri}} permanent
}}
"#,
        phpinfo_dir = escape_caddy_value(native.phpinfo_dir),
        php_address = native.php_address,
    )
}

/// Writes content to a file only if it differs from the existing content.
/// Returns true if the file was written (content changed or file was new).
fn write_if_changed(path: &Path, content: &str) -> Result<bool> {
    if std::fs::read_to_string(path).is_ok_and(|existing| existing == content) {
        return Ok(false);
    }
    std::fs::write(path, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("{}: {}", path.display(), e)))?;
    Ok(true)
}

/// Removes a Caddyfile for a project by name and suffix.
fn remove_caddyfile_by_suffix(hostname: &str, suffix: &str) -> Result<()> {
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(format!("{}{}", hostname, suffix));
    if caddyfile_path.exists() {
        std::fs::remove_file(&caddyfile_path)?;
    }
    Ok(())
}

/// The longest a project slug may be: a DNS label, and within the identifier
/// limits of PostgreSQL and MySQL the database name inherits.
const MAX_SLUG_LEN: usize = 63;

/// Cuts an ASCII slug to `max` characters without leaving a trailing hyphen.
fn cut_slug(slug: &str, max: usize) -> &str {
    slug[..slug.len().min(max)].trim_end_matches('-')
}

/// Sanitizes a project name into a valid hostname of at most
/// [`MAX_SLUG_LEN`] characters.
pub fn sanitize_hostname(name: &str) -> String {
    let hostname: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '_' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();

    let hostname = cut_slug(hostname.trim_start_matches('-'), MAX_SLUG_LEN);

    if hostname.is_empty() {
        return "project".to_string();
    }

    if RESERVED_HOSTNAMES.contains(&hostname) {
        format!("{}-project", hostname)
    } else {
        hostname.to_string()
    }
}

/// The `n`th candidate for a sanitized `base`: the base itself for 1, else
/// the base shortened so that it and its `-n` fit in [`MAX_SLUG_LEN`].
pub fn hostname_candidate(base: &str, n: u32) -> String {
    if n == 1 {
        return base.to_string();
    }
    let suffix = format!("-{n}");
    format!("{}{suffix}", cut_slug(base, MAX_SLUG_LEN - suffix.len()))
}

/// Resolves the effective PHP version for a project, falling back to the default.
fn effective_php_version<'a>(project: &'a Project, default: &'a str) -> &'a str {
    if project.php_version == VERSION_DEFAULT {
        default
    } else {
        &project.php_version
    }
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

/// Generates Caddyfile content for a PHP project with HTTPS.
/// Hostname slug a project's Caddyfile serves and is named after: the host
/// label of its local URL, the deduplicated authority every other surface
/// (pods, UI) uses. A URL of an unexpected shape falls back to the sanitized
/// project name, the historical derivation.
pub(crate) fn project_hostname_slug(project: &Project) -> String {
    project
        .local_url
        .strip_prefix("https://")
        .and_then(|rest| rest.split('/').next())
        .and_then(|host| host.strip_suffix(".dev.localhost"))
        .filter(|slug| !slug.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| sanitize_hostname(&project.name))
}

/// The body of a site that serves a native project through the PHP-FPM at
/// `listen_address`, indented for a site block. Its own domain and its
/// tunnel render the same one.
///
/// Caddy picks the web root per request, from what the project holds then:
///
/// - `public/index.php`, a Laravel or Symfony project: only `public/` is
///   reachable, the way their own servers serve it.
/// - `index.php` at the root, a classic PHP project: the root is the web
///   root.
/// - neither, a project with no PHP entry point: nothing is served, so the
///   source tree of a Rust, Go or JavaScript project stays private.
///
/// A path with a segment that starts with a dot answers 404 in every case,
/// `.env` and `.git` above all. `/.well-known/` is the one exception, and
/// a dot segment below it is refused too.
fn native_php_site_body(project_path: &str, listen_address: &str) -> String {
    let root = escape_caddy_value(project_path);
    let public_root = escape_caddy_value(&Path::new(project_path).join("public").to_string_lossy());
    format!(
        r#"    root * `{root}`
    @hidden {{
        path_regexp /\.
        not path_regexp ^/\.well-known(/[^./][^/]*)*/?$
    }}
    @public file /public/index.php
    @classic file /index.php
    handle @hidden {{
        respond 404
    }}
    handle @public {{
        root * `{public_root}`
        php_fastcgi {listen_address}
        file_server
    }}
    handle @classic {{
        php_fastcgi {listen_address}
        file_server
    }}
    handle {{
        respond "{NO_PHP_ENTRY_POINT}" 404
    }}"#
    )
}

/// What a native project with no PHP entry point answers.
const NO_PHP_ENTRY_POINT: &str =
    "Fadogen serves this project from public/index.php or index.php, and it has neither.";

fn generate_project_caddyfile_content(
    project: &Project,
    default_php_version: &str,
) -> Result<String> {
    let hostname = project_hostname_slug(project);
    let php_version = effective_php_version(project, default_php_version);
    let listen_address = crate::domain::services::php::service::fpm_address(php_version)?;

    Ok(format!(
        r#"# Project: {name}
# Auto-generated by Fadogen

https://{hostname}.dev.localhost {{
    tls {{
        issuer internal {{
            ca local
        }}
    }}
{body}
}}
"#,
        name = escape_caddy_value(&project.name),
        body = native_php_site_body(&project.path, &listen_address),
    ))
}

/// Generates Caddyfile content for a project in Container mode: a pure
/// reverse proxy to the pod's published loopback port (ADR 0014). The web
/// tier lives in the pod, so no php_fastcgi, no file_server, and no
/// Vite/HMR handling: HMR never traverses the domain (ADR 0018).
fn generate_container_project_caddyfile_content(project: &Project, container_port: u16) -> String {
    proxy_site(
        project,
        &format!("reverse_proxy 127.0.0.1:{container_port}"),
    )
}

fn proxy_site(project: &Project, upstream: &str) -> String {
    let hostname = project_hostname_slug(project);

    format!(
        r#"# Project: {name}
# Auto-generated by Fadogen

https://{hostname}.dev.localhost {{
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    {upstream}
}}
"#,
        name = escape_caddy_value(&project.name),
    )
}

pub(super) fn waiting_proxy(pages: &Pages, port: Option<u16>, tunnel: bool) -> String {
    let root = escape_caddy_value(&pages.dir.to_string_lossy());
    let file = if tunnel { "public.html" } else { "local.html" };
    let proxy = port
        .map(|port| {
            format!(
                r#"@ready file /ready
        handle @ready {{
            reverse_proxy 127.0.0.1:{port}
        }}"#
            )
        })
        .unwrap_or_default();
    format!(
        r#"route {{
        root * `{root}`
        {proxy}
        error 502
    }}
    handle_errors 502 {{
        header Cache-Control no-store
        root * `{root}`
        rewrite * /{file}
        file_server
    }}"#
    )
}

pub(super) fn native_upstream(project: &Project, tunnel: bool) -> Result<Option<String>> {
    if project.mode != DevMode::Native {
        return Ok(None);
    }
    if project.manual_port.is_some()
        || matches!(
            project.server,
            ProjectServer::LaravelRust | ProjectServer::LaravelGo
        )
    {
        let port = project.manual_port.or(project.process_port);
        let pages = Pages::project(&project.id, port)?;
        return Ok(Some(waiting_proxy(&pages, port, tunnel)));
    }
    Ok(match project.server {
        ProjectServer::Php | ProjectServer::Custom if project.octane => project
            .octane_port
            .map(|port| format!("reverse_proxy 127.0.0.1:{port}")),
        _ => None,
    })
}

/// Everything one reconciliation pass needs to render EVERY project,
/// whatever its mode (ADR 0025): the default PHP version a native project's
/// `php_fastcgi` resolves, and the reference directory a container project's
/// desired state is read from. The form is chosen per project, so one pass
/// writes a `php_fastcgi` block for one project and a `reverse_proxy` for
/// the next.
pub struct ProjectProxyTargets {
    pub default_php_version: String,
    /// Host copies of the deposited pod files (ADR 0017): a switched-off pod
    /// is stopped, and proxying to it would trade the 404 fallback for a 502.
    pub reference_dir: std::path::PathBuf,
}

/// The Caddyfile content a project should carry, `None` when the project
/// should have no Caddyfile at all: a container project without a published
/// port has no pod, and a switched-off pod is stopped, in both cases the
/// hostname falls back to the 404 page instead of proxying into the void.
pub fn project_caddyfile_content(
    project: &Project,
    targets: &ProjectProxyTargets,
) -> Result<Option<String>> {
    match project.mode {
        // A native Octane project is served by its own FrankenPHP, on the
        // loopback port it keeps for life (ADR 0028), as a pod is.
        DevMode::Native => Ok(Some(match native_upstream(project, false)? {
            Some(body) => proxy_site(project, &body),
            None => generate_project_caddyfile_content(project, &targets.default_php_version)?,
        })),
        DevMode::Container => {
            let reference_dir = &targets.reference_dir;
            // The desired state is arbitrated by the project identity: a
            // ghost copy left by a deleted homonym reads as off for THIS
            // project (review of PR #63).
            let volume_key = crate::domain::services::mode::projects::volume_key(&project.id)
                .ok_or_else(|| {
                    ServiceError::InvalidInput(format!(
                        "project {} has an unusable id: {}",
                        project.name, project.id
                    ))
                })?;
            let switched_on = crate::domain::services::mode::projects::project_is_switched_on(
                reference_dir,
                &project_hostname_slug(project),
                &volume_key,
            )?;
            Ok(project
                .container_port
                .filter(|_| switched_on)
                .map(|port| generate_container_project_caddyfile_content(project, port)))
        }
    }
}

/// Writes (or removes, when the project yields no content) a project's
/// Caddyfile. Returns true if something changed on disk.
pub fn write_project_caddyfile(project: &Project, targets: &ProjectProxyTargets) -> Result<bool> {
    let hostname = project_hostname_slug(project);
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(format!("{}.caddy", hostname));
    match project_caddyfile_content(project, targets)? {
        Some(content) => write_if_changed(&caddyfile_path, &content),
        None => {
            if caddyfile_path.exists() {
                std::fs::remove_file(&caddyfile_path)?;
                Ok(true)
            } else {
                Ok(false)
            }
        }
    }
}

/// Removes a project's Caddyfile, keyed on the same hostname slug the
/// writer used.
pub fn remove_project_caddyfile(project: &Project) -> Result<()> {
    remove_caddyfile_by_suffix(&project_hostname_slug(project), ".caddy")
}

/// Writes a tunnel Caddyfile for password-protected public access.
/// The file is imported by `import projects/*` in the main Caddyfile.
/// Uses TLS internal since cloudflared connects via HTTPS with `--no-tls-verify`.
/// Returns true if content changed.
pub fn write_tunnel_caddyfile(
    project: &Project,
    public_hostname: &str,
    password_hash: Option<&str>,
    default_php_version: &str,
) -> Result<bool> {
    let hostname = project_hostname_slug(project);
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(format!("{}-tunnel.caddy", hostname));
    let content =
        tunnel_caddyfile_content(project, public_hostname, password_hash, default_php_version)?;
    write_if_changed(&caddyfile_path, &content)
}

/// The content of a project's tunnel Caddyfile, see [`write_tunnel_caddyfile`].
pub(super) fn tunnel_caddyfile_content(
    project: &Project,
    public_hostname: &str,
    password_hash: Option<&str>,
    default_php_version: &str,
) -> Result<String> {
    let php_version = effective_php_version(project, default_php_version);

    let basicauth_block = if let Some(hash) = password_hash {
        format!(
            r#"
    basicauth {{
        user {}
    }}"#,
            hash
        )
    } else {
        String::new()
    };

    // The tunnel serves the project the way its own domain does: a native
    // Octane project through its server (ADR 0028), any other through the
    // PHP-FPM of its version.
    let upstream = match native_upstream(project, true)? {
        Some(body) => body,
        None => native_php_site_body(
            &project.path,
            &crate::domain::services::php::service::fpm_address(php_version)?,
        )
        .trim_start()
        .to_string(),
    };
    let content = format!(
        r#"# Tunnel proxy for project: {name}
# Auto-generated by Fadogen - do not edit

https://{public_hostname} {{
    tls internal{basicauth_block}
    {upstream}
}}
"#,
        name = escape_caddy_value(&project.name),
        public_hostname = public_hostname,
        basicauth_block = basicauth_block,
    );
    Ok(content)
}

/// Removes a tunnel Caddyfile for a project, keyed like the writer.
pub fn remove_tunnel_caddyfile(project: &Project) -> Result<()> {
    remove_caddyfile_by_suffix(&project_hostname_slug(project), "-tunnel.caddy")
}

/// Removes all tunnel Caddyfiles (called during shutdown/cleanup).
pub fn remove_all_tunnel_caddyfiles() {
    let Ok(projects_dir) = paths::caddy_projects_dir() else {
        return;
    };
    let Ok(entries) = std::fs::read_dir(&projects_dir) else {
        return;
    };
    for entry in entries.flatten() {
        let filename = entry.file_name().to_string_lossy().to_string();
        if filename.ends_with("-tunnel.caddy") {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_backticks() {
        // A backtick would close the `root * `...`` token → must be removed.
        assert_eq!(escape_caddy_value("a`b"), "ab");
    }

    #[test]
    fn strips_control_characters() {
        // Newlines/CR/tab must not survive, in a `#` comment a newline would
        // start a fresh directive line.
        let escaped = escape_caddy_value("a\nb\rc\td");
        assert!(!escaped.contains('\n'));
        assert!(!escaped.contains('\r'));
        assert!(!escaped.contains('\t'));
    }

    #[test]
    fn preserves_backslashes_and_quotes() {
        // Inside backticks these are literal; keeping them preserves Windows paths.
        let value = r#"C:\Users\me\my "app""#;
        assert_eq!(escape_caddy_value(value), value);
    }

    #[test]
    fn leaves_plain_values_untouched() {
        assert_eq!(escape_caddy_value("/Users/me/my-app"), "/Users/me/my-app");
    }

    #[test]
    fn a_long_name_is_cut_to_a_dns_label() {
        // The slug is the local domain's label, the database name and the
        // bucket name: 63 characters is the DNS label bound, and PostgreSQL
        // would silently truncate a longer identifier there.
        assert_eq!(sanitize_hostname(&"a".repeat(100)), "a".repeat(63));
    }

    #[test]
    fn a_cut_never_leaves_a_trailing_hyphen() {
        let name = format!("{}-bcd", "a".repeat(62));
        assert_eq!(sanitize_hostname(&name), "a".repeat(62));
    }

    #[test]
    fn a_long_name_cut_down_to_a_reserved_host_still_gets_the_suffix() {
        let name = format!("mailpit{}tail", " ".repeat(56));
        assert_eq!(sanitize_hostname(&name), "mailpit-project");
    }

    const CERT: &str = "/Users/me/fadogen/ca.pem";
    const KEY: &str = "/Users/me/fadogen/ca.key";
    const MAILPIT_BLOCK: &str = "reverse_proxy 127.0.0.1:8025";

    fn native_targets() -> NativeTargets<'static> {
        NativeTargets {
            phpinfo_dir: "/Users/me/fadogen/phpinfo",
            php_address: "127.0.0.1:9000",
        }
    }

    fn mailpit_block() -> String {
        generate_reverse_proxy_block("Mailpit email testing UI", "mail", 8025)
    }

    /// The body of the HTTPS block serving `host`, or `None` when none does.
    /// Bounded to that one block: the shared services are rendered together,
    /// so an unscoped search would accept a directive belonging to Mailpit.
    fn https_block_for<'a>(blocks: &'a str, host: &str) -> Option<&'a str> {
        blocks
            .split_once(&format!("https://{host} {{"))?
            .1
            .split_once("\n}")
            .map(|(body, _)| body)
    }

    #[test]
    fn the_reverb_block_serves_the_host_a_generated_project_addresses() {
        // A project generated with Reverb gets `REVERB_HOST=reverb.dev.localhost`
        // in its `.env`, and its browser opens the WebSocket on that name. Serve
        // anything else and the `*.dev.localhost` catch-all answers the 404 page
        // instead of the WebSocket server.
        let host = shared_service_host(REVERB_PROXY_SUBDOMAIN);
        let blocks = shared_service_blocks(Some(8080), None, None);

        let reverb = https_block_for(&blocks, &host)
            .unwrap_or_else(|| panic!("no block serves {host}: {blocks}"));
        assert!(
            reverb.contains("reverse_proxy 127.0.0.1:8080"),
            "the block must reach the running Reverb: {reverb}"
        );

        // Nothing is mounted for a Reverb that is not installed.
        let without = shared_service_blocks(None, None, None);
        assert!(
            https_block_for(&without, &host).is_none(),
            "an absent Reverb must leave the name unserved: {without}"
        );
    }

    #[test]
    fn main_caddyfile_emits_paths_in_backticks_preserving_backslashes() {
        // Windows absolute paths contain backslashes, which Caddy treats as
        // escapes inside double quotes. The CA cert/key and phpinfo root must be
        // emitted in backtick tokens so the paths survive verbatim.
        let cert = r"C:\Users\me\AppData\fadogen\ca.pem";
        let key = r"C:\Users\me\AppData\fadogen\ca.key";
        let phpinfo = r"C:\Users\me\AppData\fadogen\phpinfo";
        let native = NativeTargets {
            phpinfo_dir: phpinfo,
            php_address: "127.0.0.1:9000",
        };
        let content = build_main_caddyfile_content(cert, key, &native, "", ADMIN_SOCKET);

        assert!(content.contains(&format!("cert `{cert}`")));
        assert!(content.contains(&format!("key `{key}`")));
        assert!(content.contains(&format!("root * `{phpinfo}`")));
        // The buggy double-quoted form must not appear.
        assert!(!content.contains(&format!("cert \"{cert}\"")));
    }

    #[test]
    fn the_main_caddyfile_imports_projects_and_serves_phpinfo_through_fpm() {
        // The phpinfo block is always rendered: the default PHP-FPM runs
        // whatever the projects' modes are (ADR 0025).
        let content = build_main_caddyfile_content(
            CERT,
            KEY,
            &native_targets(),
            &mailpit_block(),
            ADMIN_SOCKET,
        );

        assert!(content.contains("import projects/*"));
        assert!(content.contains("https://phpinfo.dev.localhost {"));
        assert!(content.contains("php_fastcgi 127.0.0.1:9000"));
        assert!(content.contains(MAILPIT_BLOCK));
        assert!(content.contains("https://*.dev.localhost {"));
        assert!(content.contains("HTML 404"));
        assert!(content.contains(&format!("name \"{CA_NAME}\"")));
    }

    #[test]
    fn one_pass_renders_a_native_project_to_fpm_and_a_container_one_to_its_pod() {
        // The two modes run side by side (ADR 0025): the same reconciliation
        // pass writes a `php_fastcgi` block for a native project and a
        // `reverse_proxy` one for a container project.
        let native = project("myapp", "/Users/dev/projects/myapp", DevMode::Native);
        let mut containerized = project("other", "/Users/dev/projects/other", DevMode::Container);
        containerized.id = "p2".into();

        let (_ref_dir, targets) = targets_with_state(&[("other", "p2", true)]);

        let native_content = project_caddyfile_content(&native, &targets)
            .unwrap()
            .expect("native content");
        assert!(native_content.contains("php_fastcgi"));
        assert!(!native_content.contains("reverse_proxy"));

        let container_content = project_caddyfile_content(&containerized, &targets)
            .unwrap()
            .expect("container content");
        assert!(container_content.contains("reverse_proxy 127.0.0.1:20001"));
        assert!(!container_content.contains("php_fastcgi"));
    }

    #[test]
    fn native_laravel_servers_route_domain_and_tunnel_to_the_same_loopback_port() {
        paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
        let (_ref, targets) = targets_with_state(&[]);
        for kind in [ProjectServer::LaravelRust, ProjectServer::LaravelGo] {
            let mut app = project("shop", "/projects/shop", DevMode::Native);
            app.server = kind;
            app.process_port = Some(22451);
            for site in [
                project_caddyfile_content(&app, &targets).unwrap().unwrap(),
                tunnel_caddyfile_content(&app, "shop.example.com", None, "8.4").unwrap(),
            ] {
                assert!(site.contains("reverse_proxy 127.0.0.1:22451"), "{site}");
                assert!(!site.contains("php_fastcgi"), "{site}");
            }
        }
    }

    #[test]
    fn a_native_octane_project_is_proxied_to_its_own_server() {
        // ADR 0028: Octane on, in the Native mode, with the ports of a first
        // native start, the project's own FrankenPHP serves it.
        let mut octane = project("shop", "/Users/dev/projects/shop", DevMode::Native);
        octane.octane = true;
        octane.octane_port = Some(20010);
        octane.octane_admin_port = Some(20011);
        let (_ref_dir, targets) = targets_with_state(&[]);

        let content = project_caddyfile_content(&octane, &targets)
            .unwrap()
            .expect("native content");
        assert_eq!(
            content,
            generate_container_project_caddyfile_content(&octane, 20010)
        );
        assert!(!content.contains("php_fastcgi"));
        // The admin API is never proxied.
        assert!(!content.contains("20011"));

        // Octane off, or no ports yet: the PHP-FPM of its version, as before.
        let mut off = octane.clone();
        off.octane = false;
        let mut unallocated = octane.clone();
        unallocated.octane_port = None;
        for native in [off, unallocated] {
            let content = project_caddyfile_content(&native, &targets)
                .unwrap()
                .unwrap();
            assert!(content.contains("php_fastcgi"), "{content}");
            assert!(!content.contains("reverse_proxy"), "{content}");
        }

        // In the Container mode the pod serves it, whatever its Octane ports.
        let mut container = octane.clone();
        container.mode = DevMode::Container;
        let (_ref_dir, targets) = targets_with_state(&[("shop", "p1", true)]);
        let content = project_caddyfile_content(&container, &targets)
            .unwrap()
            .unwrap();
        assert!(
            content.contains("reverse_proxy 127.0.0.1:20001"),
            "{content}"
        );
    }

    #[test]
    fn a_native_project_serves_the_same_site_on_its_domain_and_its_tunnel() {
        // The tunnel publishes the project to the internet, so it must never
        // serve more than the local domain does: both render one body, whose
        // behavior native_site_tests.rs qualifies against a real Caddy.
        let native = project("shop", "/Users/dev/projects/shop", DevMode::Native);
        let body = native_php_site_body(
            &native.path,
            &crate::domain::services::php::service::fpm_address("8.4").unwrap(),
        );
        let domain = generate_project_caddyfile_content(&native, "8.4").unwrap();
        let tunnel = tunnel_caddyfile_content(&native, "shop.example.com", None, "8.4").unwrap();
        assert!(domain.contains(&body), "{domain}");
        assert!(tunnel.contains(body.trim_start()), "{tunnel}");
        // No fallback onto the project root for a project with a public/.
        assert!(!body.contains("try_files"), "{body}");
        assert!(body.contains("@public file /public/index.php"), "{body}");
    }

    #[test]
    fn a_tunnel_serves_a_native_octane_project_through_its_server() {
        let mut octane = project("shop", "/Users/dev/projects/shop", DevMode::Native);
        let classic = tunnel_caddyfile_content(&octane, "shop.example.com", None, "8.4").unwrap();
        assert!(classic.contains("php_fastcgi"), "{classic}");
        assert!(
            classic.contains("root * `/Users/dev/projects/shop`"),
            "{classic}"
        );

        octane.octane = true;
        octane.octane_port = Some(20010);
        let served =
            tunnel_caddyfile_content(&octane, "shop.example.com", Some("$2a$hash"), "8.4").unwrap();
        assert_eq!(
            served,
            "# Tunnel proxy for project: shop\n# Auto-generated by Fadogen - do not edit\n\n\
             https://shop.example.com {\n    tls internal\n    basicauth {\n        user $2a$hash\n    }\n\
             \x20   reverse_proxy 127.0.0.1:20010\n}\n"
        );
    }

    /// Proxy targets over a temp reference dir holding a pod file per
    /// `(slug, project id, enabled)`, each recorded under its project's
    /// identity (`# FadogenProject=<id>`).
    fn targets_with_state(pods: &[(&str, &str, bool)]) -> (tempfile::TempDir, ProjectProxyTargets) {
        let dir = tempfile::tempdir().unwrap();
        for (slug, project_id, enabled) in pods {
            let install = if *enabled {
                "\n[Install]\nWantedBy=default.target\n"
            } else {
                ""
            };
            std::fs::write(
                dir.path().join(format!("fadogen-{slug}.pod")),
                format!("# FadogenProject={project_id}\n[Pod]\nPodName=fadogen-{slug}\n{install}"),
            )
            .unwrap();
        }
        let targets = ProjectProxyTargets {
            default_php_version: "8.4".into(),
            reference_dir: dir.path().to_path_buf(),
        };
        (dir, targets)
    }

    #[test]
    fn a_container_project_gets_no_file_while_its_pod_is_switched_off() {
        // A switched-off pod is stopped: proxying to its port would trade
        // the 404 fallback for a 502.
        let project = project("myapp", "/Users/dev/projects/myapp", DevMode::Container);
        let (_ref_dir, targets) = targets_with_state(&[("myapp", "p1", false)]);
        let content = project_caddyfile_content(&project, &targets).unwrap();
        assert_eq!(content, None);
    }

    #[test]
    fn a_container_project_gets_no_file_without_a_published_port() {
        // A project that never went through a switch has no pod and no port:
        // no Caddyfile at all, so its hostname falls back to the 404 page
        // instead of proxying into the void.
        let mut project = project("myapp", "/Users/dev/projects/myapp", DevMode::Container);
        project.container_port = None;

        let (_ref_dir, targets) = targets_with_state(&[("myapp", "p1", true)]);
        let content = project_caddyfile_content(&project, &targets).unwrap();
        assert_eq!(content, None);
    }

    fn project(name: &str, path: &str, mode: DevMode) -> Project {
        Project {
            id: "p1".into(),
            path: path.into(),
            name: name.into(),
            local_url: format!("https://{}.dev.localhost", sanitize_hostname(name)),
            php_version: VERSION_DEFAULT.into(),
            watched_directory_id: None,
            mode,
            mode_notice_acknowledged: false,
            container_born_on: false,
            octane: false,
            sharing_password: None,
            sharing_password_hash: None,
            container_port: Some(20001),
            octane_port: None,
            octane_admin_port: None,
            process_port: None,
            manual_port: None,
            server: crate::domain::projects::server::ProjectServer::Php,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    #[test]
    fn container_project_caddyfile_is_a_pure_reverse_proxy() {
        // ADR 0014: the web tier lives in the pod, the Proxy local only
        // reverse proxies HTTP to the pod's published loopback port. No
        // php_fastcgi, no file_server, no root, and no Vite/HMR handling:
        // HMR never traverses the domain (ADR 0018).
        let project = project("My App", "/Users/dev/My Projects/myapp", DevMode::Container);
        let content = generate_container_project_caddyfile_content(&project, 20001);
        let expected = "\
# Project: My App
# Auto-generated by Fadogen

https://my-app.dev.localhost {
    tls {
        issuer internal {
            ca local
        }
    }
    reverse_proxy 127.0.0.1:20001
}
";
        assert_eq!(content, expected);
    }

    #[test]
    fn the_main_caddyfile_keeps_the_ca_the_shared_services_and_the_fallback() {
        // Whatever the projects run in, the Proxy local serves the CA, the
        // shared services (Mailpit on its published port), the project
        // imports and the fallback page (ADR 0002, ADR 0025).
        let content = build_main_caddyfile_content(
            CERT,
            KEY,
            &native_targets(),
            &mailpit_block(),
            ADMIN_SOCKET,
        );

        assert!(content.contains("import projects/*"));
        assert!(content.contains(&format!("cert `{CERT}`")));
        assert!(content.contains(&format!("name \"{CA_NAME}\"")));
        assert!(content.contains("https://mail.dev.localhost {"));
        assert!(content.contains(MAILPIT_BLOCK));
        assert!(content.contains("https://*.dev.localhost {"));
        assert!(content.contains("HTML 404"));
        assert!(content.contains("http://*.dev.localhost {"));
    }

    /// The admin socket of a macOS install: the data directory of the app
    /// holds a space, which the token must keep.
    const ADMIN_SOCKET: &str =
        "/Users/me/Library/Application Support/app.fadogen.dev/caddy/admin.sock";

    /// The global options block of a rendered main Caddyfile.
    fn global_block(content: &str) -> &str {
        content
            .split_once("\n{\n")
            .and_then(|(_, rest)| rest.split_once("\n}\n"))
            .map(|(body, _)| body)
            .unwrap_or_else(|| panic!("no global block: {content}"))
    }

    #[test]
    fn the_admin_api_listens_on_the_private_socket_only() {
        // A pod reaches a TCP port of the host through its gateway, and a
        // forged `Host` header passes the guard of Caddy (issue #313). The
        // admin API listens on a socket file only its owner can open, and on
        // no TCP address at all.
        let content = build_main_caddyfile_content(
            CERT,
            KEY,
            &native_targets(),
            &mailpit_block(),
            ADMIN_SOCKET,
        );

        let global = global_block(&content);
        assert!(
            global.contains(&format!("    admin `unix/{ADMIN_SOCKET}|0600`\n")),
            "the global block must carry the private socket: {global}"
        );
        assert_eq!(
            content
                .lines()
                .filter(|line| line.trim_start().starts_with("admin"))
                .count(),
            1,
            "no other admin address may be rendered: {content}"
        );
        assert!(!content.contains("2019"), "{content}");
    }

    #[test]
    fn a_windows_socket_path_is_rendered_intact() {
        // Windows serves the admin API on an AF_UNIX socket too, issue #315.
        // Its path holds backslashes, which the backtick token keeps
        // verbatim, and the space of a user name.
        const WINDOWS_SOCKET: &str =
            r"C:\Users\Jane Doe\AppData\Roaming\app.fadogen.dev\caddy\admin.sock";
        let content = build_main_caddyfile_content(
            CERT,
            KEY,
            &native_targets(),
            &mailpit_block(),
            WINDOWS_SOCKET,
        );

        let global = global_block(&content);
        assert!(
            global.contains(&format!("    admin `unix/{WINDOWS_SOCKET}|0600`\n")),
            "the global block must carry the socket intact: {global}"
        );
        assert_eq!(
            content
                .lines()
                .filter(|line| line.trim_start().starts_with("admin"))
                .count(),
            1,
            "no other admin address may be rendered: {content}"
        );
        assert!(!content.contains("2019"), "{content}");
    }
}
