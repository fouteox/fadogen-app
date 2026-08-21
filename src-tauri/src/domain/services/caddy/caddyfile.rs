//! Caddyfile generation and management.
//!
//! Generates Caddyfile configurations for PHP projects.

use super::pki::CA_NAME;
use crate::domain::projects::Project;
use crate::domain::projects::model::{RESERVED_HOSTNAMES, VERSION_DEFAULT};
use crate::domain::services::core::fallback::get_fallback_html_for_caddy;
use crate::domain::services::error::{Result, ServiceError};
use crate::domain::services::mailpit::MAILPIT_UI_PORT;
use crate::infra::paths;
use std::path::Path;

/// Generates a reverse proxy block for a service with HTTPS + TLS internal + HTTP redirect.
fn generate_reverse_proxy_block(comment: &str, hostname: &str, port: u16) -> String {
    format!(
        r#"
# {comment}
https://{hostname}.dev.localhost {{
    tls {{
        issuer internal {{
            ca local
        }}
    }}
    reverse_proxy 127.0.0.1:{port}
}}

http://{hostname}.dev.localhost {{
    redir https://{{host}}{{uri}} permanent
}}
"#
    )
}

/// Generates the main Caddyfile with PKI configuration and fallback catch-all.
/// If reverb_port is provided, includes the Reverb WebSocket reverse proxy block.
/// If garage_s3_port is provided, includes the Garage S3 reverse proxy block.
/// If typesense_port is provided, includes the Typesense search reverse proxy block.
pub fn generate_main_caddyfile(
    default_php_version: &str,
    reverb_port: Option<u16>,
    garage_s3_port: Option<u16>,
    typesense_port: Option<u16>,
) -> Result<()> {
    let caddyfile = paths::caddyfile_path()?;
    let cert_path = paths::ca_cert_path()?;
    let key_path = paths::ca_key_path()?;
    let phpinfo_dir = paths::phpinfo_dir()?;

    std::fs::create_dir_all(&phpinfo_dir)?;
    let phpinfo_file = phpinfo_dir.join("index.php");
    if !phpinfo_file.exists() {
        std::fs::write(&phpinfo_file, "<?php phpinfo();")?;
    }

    let php_address = crate::domain::services::php::service::fpm_address(default_php_version)?;

    let mailpit_block =
        generate_reverse_proxy_block("Mailpit email testing UI", "mail", MAILPIT_UI_PORT);
    let reverb_block = reverb_port
        .map(|p| generate_reverse_proxy_block("Reverb WebSocket server", "reverb", p))
        .unwrap_or_default();
    let garage_block = garage_s3_port
        .map(|p| generate_reverse_proxy_block("Garage S3-compatible storage", "s3", p))
        .unwrap_or_default();
    let typesense_block = typesense_port
        .map(|p| generate_reverse_proxy_block("Typesense search server", "typesense", p))
        .unwrap_or_default();

    let proxy_blocks = format!("{mailpit_block}{reverb_block}{garage_block}{typesense_block}");
    let content = build_main_caddyfile_content(
        &cert_path.to_string_lossy(),
        &key_path.to_string_lossy(),
        &phpinfo_dir.to_string_lossy(),
        &php_address,
        &proxy_blocks,
    );

    std::fs::write(&caddyfile, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Caddyfile: {}", e)))?;

    Ok(())
}

/// Builds the main Caddyfile content. Pure (no IO) so it is unit-testable.
///
/// Filesystem paths (`cert`/`key`/`phpinfo_dir`) are emitted as backtick-quoted
/// tokens after `escape_caddy_value`, so Windows backslashes survive verbatim —
/// inside double quotes Caddy would treat them as escape sequences.
fn build_main_caddyfile_content(
    cert: &str,
    key: &str,
    phpinfo_dir: &str,
    php_address: &str,
    proxy_blocks: &str,
) -> String {
    format!(
        r#"# Spin main Caddyfile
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
{proxy_blocks}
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
        phpinfo_dir = escape_caddy_value(phpinfo_dir),
        php_address = php_address,
        proxy_blocks = proxy_blocks,
        fallback_html = get_fallback_html_for_caddy(),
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
fn remove_caddyfile_by_suffix(project_name: &str, suffix: &str) -> Result<()> {
    let hostname = sanitize_hostname(project_name);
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
fn generate_project_caddyfile_content(
    project: &Project,
    default_php_version: &str,
) -> Result<String> {
    let hostname = sanitize_hostname(&project.name);
    let php_version = effective_php_version(project, default_php_version);
    let listen_address = crate::domain::services::php::service::fpm_address(php_version)?;

    Ok(format!(
        r#"# Project: {name}
# Auto-generated by Spin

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

/// Writes a project's Caddyfile to disk. Returns true if content changed.
/// `default_php_version` is used when project.php_version is "default".
pub fn write_project_caddyfile(project: &Project, default_php_version: &str) -> Result<bool> {
    let hostname = sanitize_hostname(&project.name);
    let projects_dir = paths::caddy_projects_dir()?;
    let caddyfile_path = projects_dir.join(format!("{}.caddy", hostname));
    let new_content = generate_project_caddyfile_content(project, default_php_version)?;
    write_if_changed(&caddyfile_path, &new_content)
}

/// Removes a project's Caddyfile by name.
pub fn remove_project_caddyfile(project_name: &str) -> Result<()> {
    remove_caddyfile_by_suffix(project_name, ".caddy")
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
    let hostname = sanitize_hostname(&project.name);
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
# Auto-generated by Spin - do not edit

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

/// Removes a tunnel Caddyfile for a project.
pub fn remove_tunnel_caddyfile(project_name: &str) -> Result<()> {
    remove_caddyfile_by_suffix(project_name, "-tunnel.caddy")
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

    #[test]
    fn main_caddyfile_emits_paths_in_backticks_preserving_backslashes() {
        // Windows absolute paths contain backslashes, which Caddy treats as
        // escapes inside double quotes. The CA cert/key and phpinfo root must be
        // emitted in backtick tokens so the paths survive verbatim.
        let cert = r"C:\Users\me\AppData\spin\ca.pem";
        let key = r"C:\Users\me\AppData\spin\ca.key";
        let phpinfo = r"C:\Users\me\AppData\spin\phpinfo";
        let content = build_main_caddyfile_content(cert, key, phpinfo, "127.0.0.1:9000", "");

        assert!(content.contains(&format!("cert `{cert}`")));
        assert!(content.contains(&format!("key `{key}`")));
        assert!(content.contains(&format!("root * `{phpinfo}`")));
        // The buggy double-quoted form must not appear.
        assert!(!content.contains(&format!("cert \"{cert}\"")));
    }
}
