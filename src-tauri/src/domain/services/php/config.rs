//! PHP configuration file generation.
//!
//! Generates php.ini and php-fpm.conf files for each PHP version.

use crate::error::{AppError, Result};
use crate::infrastructure::paths;

/// Generates php.ini if it doesn't exist.
pub fn ensure_php_ini(version: &str) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    std::fs::create_dir_all(&config_dir)?;

    let ini_path = config_dir.join("php.ini");

    if ini_path.exists() {
        return Ok(());
    }

    // Build extension_dir with absolute path (needed for Windows)
    let extensions_dir = paths::extensions_dir(version)?;
    let extension_dir_line = if extensions_dir.exists() {
        format!(
            "extension_dir = \"{}\"\n",
            extensions_dir.to_string_lossy().replace('\\', "/")
        )
    } else {
        String::new()
    };

    let content = format!(
        r#"; Fadogen PHP configuration
; Auto-generated - edit freely

; === Extensions ===
{extension_dir_line}
; === Stability ===
pcre.jit=0

; === Performance ===
output_buffering=4096

; === Development ===
display_errors=On
error_reporting=E_ALL

; === Timezone ===
date.timezone=UTC

; === Limits ===
upload_max_filesize=64M
post_max_size=64M
memory_limit=256M
"#
    );

    std::fs::write(&ini_path, content)
        .map_err(|e| AppError::ConfigGeneration(format!("php.ini: {}", e)))?;

    Ok(())
}

/// Generates php-fpm.conf if it doesn't exist.
#[cfg(not(windows))]
pub fn ensure_fpm_conf(version: &str) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    std::fs::create_dir_all(&config_dir)?;

    let conf_path = config_dir.join("php-fpm.conf");

    if conf_path.exists() {
        return Ok(());
    }

    let short = paths::version_short(version);
    let listen_address = paths::php_fpm_address(version);

    let content = format!(
        r#"[global]
daemonize = no
error_log = /dev/stderr
log_level = notice

[fadogen_{short}]
listen = {listen_address}

pm = dynamic
pm.max_children = 5
pm.start_servers = 2
pm.min_spare_servers = 1
pm.max_spare_servers = 3
pm.max_requests = 500

catch_workers_output = yes
request_terminate_timeout = 30s
"#,
        short = short,
        listen_address = listen_address
    );

    std::fs::write(&conf_path, content)
        .map_err(|e| AppError::ConfigGeneration(format!("php-fpm.conf: {}", e)))?;

    Ok(())
}

/// Ensures all config files exist for a version.
pub fn ensure_configs(version: &str) -> Result<()> {
    paths::ensure_dirs()?;
    ensure_php_ini(version)?;

    // php-fpm.conf is only needed on Unix (Windows uses php-cgi with -b flag)
    #[cfg(not(windows))]
    ensure_fpm_conf(version)?;

    Ok(())
}
