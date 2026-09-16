//! Caddyfile generation and management.
//!
//! Generates Caddyfile configurations for PHP projects.

use super::pki::CA_NAME;
use crate::domain::projects::Project;
use crate::domain::projects::model::{RESERVED_HOSTNAMES, VERSION_DEFAULT};
use crate::domain::services::core::fallback::get_fallback_html_for_caddy;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mailpit::MAILPIT_UI_PORT;
use crate::domain::services::reverb::model::REVERB_PROXY_SUBDOMAIN;
use crate::domain::settings::DevMode;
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
/// phpinfo page, both of which target PHP-FPM. Absent in Container mode.
pub struct NativeTargets<'a> {
    pub phpinfo_dir: &'a str,
    pub php_address: &'a str,
}

/// Generates the main Caddyfile for `mode`: PKI configuration, shared service
/// reverse proxies (Mailpit always, Reverb/Garage/Typesense when a port is
/// given) and the fallback catch-all. In Native mode it also imports the
/// project Caddyfiles and serves phpinfo through the default PHP-FPM; in
/// Container mode nothing targets PHP-FPM.
pub fn generate_main_caddyfile(
    mode: DevMode,
    default_php_version: &str,
    reverb_port: Option<u16>,
    garage_s3_port: Option<u16>,
    typesense_port: Option<u16>,
) -> Result<()> {
    let caddyfile = paths::caddyfile_path()?;
    let cert_path = paths::ca_cert_path()?;
    let key_path = paths::ca_key_path()?;

    let proxy_blocks = shared_service_blocks(reverb_port, garage_s3_port, typesense_port);

    // Owned (phpinfo_dir, php_address) for the native stack, `None` in
    // Container mode, so the renderer is called exactly once below.
    let native_paths = match mode {
        DevMode::Native => {
            let phpinfo_dir = paths::phpinfo_dir()?;
            std::fs::create_dir_all(&phpinfo_dir)?;
            let phpinfo_file = phpinfo_dir.join("index.php");
            if !phpinfo_file.exists() {
                std::fs::write(&phpinfo_file, "<?php phpinfo();")?;
            }
            let php_address =
                crate::domain::services::php::service::fpm_address(default_php_version)?;
            Some((phpinfo_dir.to_string_lossy().into_owned(), php_address))
        }
        DevMode::Container => None,
    };
    let native = native_paths
        .as_ref()
        .map(|(phpinfo_dir, php_address)| NativeTargets {
            phpinfo_dir,
            php_address,
        });

    let content = build_main_caddyfile_content(
        &cert_path.to_string_lossy(),
        &key_path.to_string_lossy(),
        native.as_ref(),
        &proxy_blocks,
    );

    std::fs::write(&caddyfile, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Caddyfile: {}", e)))?;

    Ok(())
}

/// Builds the main Caddyfile content. Pure (no IO) so it is unit-testable.
///
/// `native` carries the blocks that target PHP-FPM (project import, phpinfo);
/// `None` renders the Container mode Caddyfile, where the Proxy local only
/// serves the CA, the shared services and the fallback page.
///
/// Filesystem paths (`cert`/`key`/`phpinfo_dir`) are emitted as backtick-quoted
/// tokens after `escape_caddy_value`, so Windows backslashes survive verbatim —
/// inside double quotes Caddy would treat them as escape sequences.
fn build_main_caddyfile_content(
    cert: &str,
    key: &str,
    native: Option<&NativeTargets<'_>>,
    proxy_blocks: &str,
) -> String {
    let native_blocks = native.map(build_native_blocks).unwrap_or_default();
    format!(
        r#"# Fadogen main Caddyfile
# Auto-generated - do not edit

{{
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
        native_blocks = native_blocks,
        proxy_blocks = proxy_blocks,
        fallback_html = get_fallback_html_for_caddy(),
    )
}

/// The Native mode blocks: the phpinfo page served through the default
/// PHP-FPM. The project import is shared by both modes — in Container mode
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

/// Sanitizes a project name into a valid hostname.
pub fn sanitize_hostname(name: &str) -> String {
    let hostname: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '_' { '-' } else { c })
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();

    let hostname = hostname.trim_matches('-');

    if hostname.is_empty() {
        return "project".to_string();
    }

    if RESERVED_HOSTNAMES.contains(&hostname) {
        format!("{}-project", hostname)
    } else {
        hostname.to_string()
    }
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
/// which Caddy treats every character literally — so backslashes (Windows paths)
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
    root * `{path}`
    php_fastcgi {listen_address} {{
        try_files /public{{path}} /public/index.php {{path}} /index.php
    }}
    file_server
}}
"#,
        name = escape_caddy_value(&project.name),
        hostname = hostname,
        path = escape_caddy_value(&project.path),
        listen_address = listen_address
    ))
}

/// Generates Caddyfile content for a project in Container mode: a pure
/// reverse proxy to the pod's published loopback port (ADR 0014). The web
/// tier lives in the pod, so no php_fastcgi, no file_server — and no
/// Vite/HMR handling: HMR never traverses the domain (ADR 0018).
fn generate_container_project_caddyfile_content(project: &Project, container_port: u16) -> String {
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
    reverse_proxy 127.0.0.1:{container_port}
}}
"#,
        name = escape_caddy_value(&project.name),
    )
}

/// What a project's Caddyfile proxies to, one variant per mode.
pub enum ProjectProxyTarget {
    /// Native mode: PHP-FPM serves the project directly.
    Fpm { default_php_version: String },
    /// Container mode: the project's pod serves it on its published loopback
    /// port (ADR 0014). The desired state is read from the pod's host
    /// reference copy under `reference_dir`: a switched-off pod is stopped,
    /// and proxying to it would trade the 404 fallback for a 502.
    Pod { reference_dir: std::path::PathBuf },
}

/// The Caddyfile content a project should carry for `target`, `None` when the
/// project should have no Caddyfile at all: in Container mode a project
/// without a published port has no pod, and a switched-off pod is stopped —
/// in both cases the hostname falls back to the 404 page instead of proxying
/// into the void.
pub fn project_caddyfile_content(
    project: &Project,
    target: &ProjectProxyTarget,
) -> Result<Option<String>> {
    match target {
        ProjectProxyTarget::Fpm {
            default_php_version,
        } => Ok(Some(generate_project_caddyfile_content(
            project,
            default_php_version,
        )?)),
        ProjectProxyTarget::Pod { reference_dir } => {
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

/// Writes (or removes, when `target` yields no content) a project's
/// Caddyfile. Returns true if something changed on disk.
pub fn write_project_caddyfile(project: &Project, target: &ProjectProxyTarget) -> Result<bool> {
    let hostname = project_hostname_slug(project);
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(format!("{}.caddy", hostname));
    match project_caddyfile_content(project, target)? {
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

    let content = format!(
        r#"# Tunnel proxy for project: {name}
# Auto-generated by Fadogen - do not edit

https://{public_hostname} {{
    tls internal{basicauth_block}
    root * `{path}`
    php_fastcgi {listen_address} {{
        try_files /public{{path}} /public/index.php {{path}} /index.php
    }}
    file_server
}}
"#,
        name = escape_caddy_value(&project.name),
        public_hostname = public_hostname,
        basicauth_block = basicauth_block,
        path = escape_caddy_value(&project.path),
        listen_address = crate::domain::services::php::service::fpm_address(php_version)?,
    );

    write_if_changed(&caddyfile_path, &content)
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
        // Newlines/CR/tab must not survive — in a `#` comment a newline would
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
        let content = build_main_caddyfile_content(cert, key, Some(&native), "");

        assert!(content.contains(&format!("cert `{cert}`")));
        assert!(content.contains(&format!("key `{key}`")));
        assert!(content.contains(&format!("root * `{phpinfo}`")));
        // The buggy double-quoted form must not appear.
        assert!(!content.contains(&format!("cert \"{cert}\"")));
    }

    #[test]
    fn native_caddyfile_imports_projects_and_serves_phpinfo_through_fpm() {
        let content =
            build_main_caddyfile_content(CERT, KEY, Some(&native_targets()), &mailpit_block());

        assert!(content.contains("import projects/*"));
        assert!(content.contains("https://phpinfo.dev.localhost {"));
        assert!(content.contains("php_fastcgi 127.0.0.1:9000"));
        assert!(content.contains(MAILPIT_BLOCK));
        assert!(content.contains("https://*.dev.localhost {"));
        assert!(content.contains("HTML 404"));
        assert!(content.contains(&format!("name \"{CA_NAME}\"")));
    }

    #[test]
    fn project_content_targets_fpm_in_native_mode_and_the_pod_in_container_mode() {
        let project = project("myapp", "/Users/dev/projects/myapp");

        let native = project_caddyfile_content(
            &project,
            &ProjectProxyTarget::Fpm {
                default_php_version: "8.4".into(),
            },
        )
        .unwrap()
        .expect("native content");
        assert!(native.contains("php_fastcgi"));
        assert!(!native.contains("reverse_proxy"));

        let (_ref_dir, pod_target) = pod_target_with_state("myapp", true);
        let container = project_caddyfile_content(&project, &pod_target)
            .unwrap()
            .expect("container content");
        assert_eq!(
            container,
            generate_container_project_caddyfile_content(&project, 20001)
        );
    }

    /// A Pod proxy target over a temp reference dir holding (or not) a pod
    /// file with an [Install] section for `slug`, recorded under the test
    /// project's identity (`# FadogenProject=p1`, its id being `p1`).
    fn pod_target_with_state(slug: &str, enabled: bool) -> (tempfile::TempDir, ProjectProxyTarget) {
        let dir = tempfile::tempdir().unwrap();
        let install = if enabled {
            "\n[Install]\nWantedBy=default.target\n"
        } else {
            ""
        };
        std::fs::write(
            dir.path().join(format!("fadogen-{slug}.pod")),
            format!("# FadogenProject=p1\n[Pod]\nPodName=fadogen-{slug}\n{install}"),
        )
        .unwrap();
        let target = ProjectProxyTarget::Pod {
            reference_dir: dir.path().to_path_buf(),
        };
        (dir, target)
    }

    #[test]
    fn project_content_is_absent_in_container_mode_for_a_switched_off_pod() {
        // A switched-off pod is stopped: proxying to its port would trade
        // the 404 fallback for a 502.
        let project = project("myapp", "/Users/dev/projects/myapp");
        let (_ref_dir, pod_target) = pod_target_with_state("myapp", false);
        let content = project_caddyfile_content(&project, &pod_target).unwrap();
        assert_eq!(content, None);
    }

    #[test]
    fn project_content_is_absent_in_container_mode_without_a_published_port() {
        // A project that never went through a switch has no pod and no port:
        // no Caddyfile at all, so its hostname falls back to the 404 page
        // instead of proxying into the void.
        let mut project = project("myapp", "/Users/dev/projects/myapp");
        project.container_port = None;

        let (_ref_dir, pod_target) = pod_target_with_state("myapp", true);
        let content = project_caddyfile_content(&project, &pod_target).unwrap();
        assert_eq!(content, None);
    }

    #[test]
    fn container_mode_caddyfile_keeps_ca_shared_services_and_fallback_without_php() {
        // In Container mode the Proxy local serves the CA, the shared services
        // (Mailpit on its published port), the project reverse proxies
        // (imported like in Native mode, their files carry the container
        // blocks) and the fallback page, and nothing targets the native
        // PHP-FPM: no phpinfo page.
        let content = build_main_caddyfile_content(CERT, KEY, None, &mailpit_block());

        assert!(content.contains("import projects/*"));
        assert!(!content.contains("php_fastcgi"));
        assert!(!content.contains("phpinfo"));
        assert!(content.contains(&format!("cert `{CERT}`")));
        assert!(content.contains(&format!("name \"{CA_NAME}\"")));
        assert!(content.contains("https://mail.dev.localhost {"));
        assert!(content.contains(MAILPIT_BLOCK));
        assert!(content.contains("https://*.dev.localhost {"));
        assert!(content.contains("HTML 404"));
        assert!(content.contains("http://*.dev.localhost {"));
    }

    fn project(name: &str, path: &str) -> Project {
        Project {
            id: "p1".into(),
            path: path.into(),
            name: name.into(),
            local_url: format!("https://{}.dev.localhost", sanitize_hostname(name)),
            php_version: VERSION_DEFAULT.into(),
            watched_directory_id: None,
            container_born_on: false,
            octane: false,
            sharing_password: None,
            sharing_password_hash: None,
            container_port: Some(20001),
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
        let project = project("My App", "/Users/dev/My Projects/myapp");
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
    fn container_mode_caddyfile_is_the_native_one_minus_the_php_targets() {
        // The two renderings share everything but the native blocks (phpinfo
        // through PHP-FPM), so the project import, the fallback page and the
        // shared services behave identically in both modes.
        let native =
            build_main_caddyfile_content(CERT, KEY, Some(&native_targets()), &mailpit_block());
        let container = build_main_caddyfile_content(CERT, KEY, None, &mailpit_block());
        let expected = native.replace(&build_native_blocks(&native_targets()), "");
        assert_eq!(container, expected);
        assert!(container.contains("import projects/*"));
    }
}
