//! PHP configuration file generation and parsing.
//!
//! Generates php.ini and php-fpm.conf files for each PHP version,
//! and provides functions to read/update PHP configuration values.

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;

use super::model::PhpConfig;

/// A path as a double-quoted php.ini string. PHP's ini scanner turns `\\`,
/// `\"` and `\$` back into the character and keeps any other backslash, so
/// with those three escaped any path reads back whole: a quote does not end
/// it, and a `${` expands nothing.
pub fn ini_quoted(path: &std::path::Path) -> String {
    let path = path.to_string_lossy();
    let mut quoted = String::with_capacity(path.len() + 2);
    quoted.push('"');
    for character in path.chars() {
        if matches!(character, '\\' | '"' | '$') {
            quoted.push('\\');
        }
        quoted.push(character);
    }
    quoted.push('"');
    quoted
}

/// The php.ini directive of each PECL DLL a Windows package may carry, by
/// extension name. A package carries one once its stable release supports
/// the PHP branch, so a new branch can ship without it and gain it later.
#[cfg(any(windows, test))]
const PECL_DIRECTIVES: [(&str, &str); 2] = [
    ("redis", "extension=redis"),
    ("xdebug", "zend_extension=xdebug"),
];

/// The extension a php.ini line loads, active or commented out: the file
/// stem of its value, without the `php_` prefix of a Windows DLL.
#[cfg(any(windows, test))]
fn loaded_extension(line: &str) -> Option<String> {
    let (key, value) = line.trim().trim_start_matches(';').split_once('=')?;
    if !matches!(key.trim(), "extension" | "zend_extension") {
        return None;
    }
    let file = ini_effective_value(value)
        .rsplit(['/', '\\'])
        .next()?
        .to_ascii_lowercase();
    Some(file.trim_suffix(".dll").trim_prefix("php_").to_string())
}

/// The lines of an ini file, whatever its encoding: a file saved in a
/// legacy code page still parses in PHP, and the directive names and
/// extension values read here are ASCII.
#[cfg(any(windows, test))]
fn ini_lines(ini: &[u8]) -> impl Iterator<Item = (usize, std::borrow::Cow<'_, str>)> {
    ini.split_inclusive(|byte| *byte == b'\n')
        .scan(0, |end, line| {
            *end += line.len();
            Some((*end, String::from_utf8_lossy(line)))
        })
}

/// The PECL directives the scanned ini files lack: one for each DLL the
/// package carries that no line of any of them names yet. PHP reads every
/// file of the scan directory, so a directive in another file already
/// loads the extension, and a line the user commented out still names
/// it, so their choice stands.
#[cfg(any(windows, test))]
fn missing_pecl_directives<'a>(
    inis: impl IntoIterator<Item = &'a [u8]>,
    carried: impl Fn(&str) -> bool,
) -> Vec<&'static str> {
    let named: Vec<String> = inis
        .into_iter()
        .flat_map(ini_lines)
        .filter_map(|(_, line)| loaded_extension(&line))
        .collect();
    PECL_DIRECTIVES
        .iter()
        .filter(|(name, _)| carried(name) && !named.iter().any(|named| named == name))
        .map(|(_, directive)| *directive)
        .collect()
}

/// `ini` with `directives` placed after its last extension line, or at its
/// end when it has none, in the line ending the file already uses. Every
/// other byte stays as it was.
#[cfg(any(windows, test))]
fn with_directives(ini: &[u8], directives: &[&str]) -> Vec<u8> {
    if directives.is_empty() {
        return ini.to_vec();
    }
    let eol: &[u8] = if ini.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let at = ini_lines(ini)
        .filter(|(_, line)| loaded_extension(line).is_some())
        .last()
        .map_or(ini.len(), |(end, _)| end);
    let mut block = Vec::new();
    if !ini[..at].is_empty() && !ini[..at].ends_with(b"\n") {
        block.extend_from_slice(eol);
    }
    for directive in directives {
        block.extend_from_slice(directive.as_bytes());
        block.extend_from_slice(eol);
    }
    let mut content = ini.to_vec();
    content.splice(at..at, block);
    content
}

/// Whether the Windows package of `version` carries the PECL DLL `name`.
#[cfg(windows)]
fn carries_dll(version: &str) -> Result<impl Fn(&str) -> bool> {
    let extensions_dir = paths::extensions_dir(version)?;
    Ok(move |name: &str| extensions_dir.join(format!("php_{name}.dll")).is_file())
}

/// The content of every ini file the native PHP of `config_dir` loads.
#[cfg(windows)]
fn loaded_inis(config_dir: &std::path::Path) -> Result<Vec<Vec<u8>>> {
    loaded_ini_files(config_dir)?
        .iter()
        .map(|path| {
            std::fs::read(path).map_err(|e| {
                ServiceError::ConfigGeneration(format!("Failed to read {}: {}", path.display(), e))
            })
        })
        .collect()
}

/// Generates php.ini if it doesn't exist. On Windows, an existing php.ini
/// also gains the directive of each PECL DLL a newer package carries.
pub fn ensure_php_ini(version: &str) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    std::fs::create_dir_all(paths::php_scan_dir_of(&config_dir))?;

    let ini_path = config_dir.join("php.ini");

    if ini_path.exists() {
        #[cfg(windows)]
        {
            let inis = loaded_inis(&config_dir)?;
            let missing =
                missing_pecl_directives(inis.iter().map(Vec::as_slice), carries_dll(version)?);
            if !missing.is_empty() {
                let ini = std::fs::read(&ini_path)
                    .map_err(|e| ServiceError::ConfigGeneration(format!("php.ini: {}", e)))?;
                std::fs::write(&ini_path, with_directives(&ini, &missing))
                    .map_err(|e| ServiceError::ConfigGeneration(format!("php.ini: {}", e)))?;
            }
        }
        return Ok(());
    }

    // Build extension_dir with absolute path (needed for Windows)
    let extensions_dir = paths::extensions_dir(version)?;
    let extension_dir_line = if extensions_dir.exists() {
        format!("extension_dir={}\n", ini_quoted(&extensions_dir))
    } else {
        String::new()
    };

    // Windows: extensions are loaded as DLLs, need explicit directives
    // Unix: extensions are compiled statically, these lines are ignored
    // Excluded: opcache/pdo_firebird (missing in PHP 8.5), snmp (missing MIBs on Windows)
    // The PECL directives follow the last bundled one, unless another
    // scanned ini file already names the extension.
    #[cfg(windows)]
    let extensions_block = {
        let inis = loaded_inis(&config_dir)?;
        let pecl = missing_pecl_directives(inis.iter().map(Vec::as_slice), carries_dll(version)?);
        let mut block = String::from(
            r#"extension=bz2
extension=curl
extension=dba
extension=enchant
extension=exif
extension=ffi
extension=fileinfo
extension=ftp
extension=gd
extension=gettext
extension=gmp
extension=intl
extension=ldap
extension=mbstring
extension=mysqli
extension=odbc
extension=openssl
extension=pdo_mysql
extension=pdo_odbc
extension=pdo_pgsql
extension=pdo_sqlite
extension=pgsql
extension=shmop
extension=soap
extension=sockets
extension=sodium
extension=sqlite3
extension=sysvshm
extension=tidy
extension=xsl
extension=zip
"#,
        );
        for directive in pecl {
            block.push_str(directive);
            block.push('\n');
        }
        block
    };
    #[cfg(not(windows))]
    let extensions_block = String::new();

    let cacert_section = format!("{}\n", super::cacert::ssl_ini_section()?);

    let content = php_ini_content(&cacert_section, &extension_dir_line, &extensions_block);
    std::fs::write(&ini_path, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("php.ini: {}", e)))?;

    Ok(())
}

/// The php.ini Fadogen writes for a version, around the sections that
/// depend on the host: the CA bundle, the extension directory and, on
/// Windows, the extension directives.
fn php_ini_content(
    cacert_section: &str,
    extension_dir_line: &str,
    extensions_block: &str,
) -> String {
    let defaults = PhpConfig::default();
    format!(
        r#"; Fadogen PHP configuration
; Auto-generated - edit freely

{cacert_section}; === Extensions ===
{extension_dir_line}{extensions_block}
; === Stability ===
pcre.jit=0

; === Performance ===
output_buffering=4096

; === Development ===
display_errors=On
error_reporting=E_ALL
; OPcache checks every script it holds on each request, so an edit shows
; on the next one, as in the PHP member of a pod
opcache.validate_timestamps=1
opcache.revalidate_freq=0

; === Timezone ===
date.timezone=UTC

; === Limits ===
upload_max_filesize={upload}M
post_max_size={upload}M
memory_limit={memory}M
"#,
        upload = defaults.upload_max_filesize,
        memory = defaults.memory_limit,
    )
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
    let listen_address = super::service::fpm_address(version)?;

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
clear_env = no
"#
    );

    std::fs::write(&conf_path, content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("php-fpm.conf: {}", e)))?;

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

/// The effective value of a php.ini directive as PHP reads it: the content
/// of a double- or single-quoted string, or the raw value with any inline
/// `;` comment cut off. Deliberately minimal, this module only reads size
/// directives and extension names, never strings with embedded semicolons
/// or escapes.
fn ini_effective_value(raw: &str) -> &str {
    let trimmed = raw.trim();
    for quote in ['"', '\''] {
        if let Some(rest) = trimmed.strip_prefix(quote)
            && let Some((inside, _)) = rest.split_once(quote)
        {
            return inside;
        }
    }
    trimmed
        .split_once(';')
        .map_or(trimmed, |(value, _)| value)
        .trim()
}

/// Whether an ini section header opens a `[PATH=...]` / `[HOST=...]` scope:
/// FPM applies the directives under it only to matching scripts, so the
/// global parse must not record them. Every other section name is cosmetic
/// in ini files.
fn is_scoped_section(header: &str) -> bool {
    let upper = header.trim().to_ascii_uppercase();
    upper.starts_with("PATH=") || upper.starts_with("HOST=")
}

/// Parses a size value with optional suffix (K, M, G) to megabytes.
///
/// Returns `None` for empty, unparseable, or non-positive values, notably PHP's
/// `-1` ("unlimited"), which this app's fixed-MB model cannot represent, so the
/// caller falls back to a sane default instead of silently collapsing to `0`
/// (which would later be written back as a service-breaking `0M`).
fn parse_size_to_mb(value: &str) -> Option<u32> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }

    let (num_str, suffix) = if value.ends_with(|c: char| c.is_ascii_alphabetic()) {
        let len = value.len();
        (&value[..len - 1], value.chars().last())
    } else {
        (value, None)
    };

    let num: f64 = num_str.trim().parse().ok()?;
    if num <= 0.0 {
        return None;
    }

    let mb = match suffix {
        Some('G') | Some('g') => (num * 1024.0) as u32,
        Some('K') | Some('k') => ((num / 1024.0).ceil() as u32).max(1),
        // PHP's shorthand notation reads a bare number as bytes; sub-MB
        // rounds up like the K case so a positive value never becomes 0M.
        None => ((num / (1024.0 * 1024.0)).ceil() as u32).max(1),
        _ => num as u32,
    };
    Some(mb)
}

/// Every ini file the native PHP of a version loads, in the order it
/// applies them, later files overriding earlier ones. Under Windows that is
/// its main php.ini, then the `.ini` files of its scan directory; under
/// macOS and Linux the `.ini` files of its config directory, php.ini among
/// them, see [`paths::php_scan_dir_of`]. A missing file or directory adds
/// nothing, and one that cannot be read is an error.
fn loaded_ini_files(config_dir: &std::path::Path) -> Result<Vec<std::path::PathBuf>> {
    let scanned = scanned_ini_files(&paths::php_scan_dir_of(config_dir))?;
    #[cfg(windows)]
    {
        let main = config_dir.join("php.ini");
        let exists = main.try_exists().map_err(|e| {
            ServiceError::ConfigGeneration(format!("Failed to read {}: {}", main.display(), e))
        })?;
        Ok(exists.then_some(main).into_iter().chain(scanned).collect())
    }
    #[cfg(not(windows))]
    {
        Ok(scanned)
    }
}

/// Every `.ini` file PHP scans in `scan_dir`, in its alphabetical scan
/// order: none when the directory does not exist, and an error when it
/// cannot be listed.
fn scanned_ini_files(scan_dir: &std::path::Path) -> Result<Vec<std::path::PathBuf>> {
    let list_error = |e: std::io::Error| {
        ServiceError::ConfigGeneration(format!("Failed to list the PHP config directory: {}", e))
    };
    let entries = match std::fs::read_dir(scan_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(list_error(e)),
    };
    let mut ini_files = Vec::new();
    for entry in entries {
        let path = entry.map_err(list_error)?.path();
        if path.extension().is_some_and(|ext| ext == "ini") {
            ini_files.push(path);
        }
    }
    // Alphabetical like PHP's scan order; same directory, so sorting the
    // full paths is sorting the file names.
    ini_files.sort();
    Ok(ini_files)
}

/// Reads the PHP configuration from php.ini for a version.
pub fn parse_php_config(version: &str) -> Result<PhpConfig> {
    parse_php_config_in(&paths::php_settings_root()?, version)
}

/// Reads the PHP configuration for `version` under an explicit settings
/// root: the Container resolution injects the root so it never depends on
/// the process-global app paths (tests use a temp dir).
///
/// The effective configuration is every ini file the native PHP of the
/// version loads, in the order it applies them, see [`loaded_ini_files`]:
/// the parse reads the same set. A missing directory resolves to the
/// defaults; an unreadable directory or file is an error,
/// `Path::exists()`-style probing would swallow a permission error and pass
/// the defaults off as the user's settings.
pub fn parse_php_config_in(root: &std::path::Path, version: &str) -> Result<PhpConfig> {
    let ini_files = loaded_ini_files(&paths::php_config_dir_in(root, version))?;

    let mut upload_max_filesize: Option<u32> = None;
    let mut post_max_size: Option<u32> = None;
    let mut memory_limit: Option<u32> = None;

    for ini_path in &ini_files {
        let content = std::fs::read_to_string(ini_path).map_err(|e| {
            ServiceError::ConfigGeneration(format!("Failed to read {}: {}", ini_path.display(), e))
        })?;

        // A [PATH=...]/[HOST=...] section scopes everything until the next
        // header or the end of THIS file; the next scanned file starts
        // unscoped again.
        let mut in_scoped_section = false;
        for line in content.lines() {
            let line = line.trim();

            // Skip comments and empty lines
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }

            if let Some(header) = line
                .strip_prefix('[')
                .and_then(|rest| rest.split(']').next())
            {
                in_scoped_section = is_scoped_section(header);
                continue;
            }
            if in_scoped_section {
                continue;
            }

            // Parse directive = value
            if let Some((key, value)) = line.split_once('=') {
                let key = key.trim();
                let value = ini_effective_value(value);

                match key {
                    "upload_max_filesize" => upload_max_filesize = parse_size_to_mb(value),
                    "post_max_size" => post_max_size = parse_size_to_mb(value),
                    "memory_limit" => memory_limit = parse_size_to_mb(value),
                    _ => {}
                }
            }
        }
    }

    let defaults = PhpConfig::default();
    let upload = upload_max_filesize
        .or(post_max_size)
        .unwrap_or(defaults.upload_max_filesize);
    let memory = memory_limit.unwrap_or(defaults.memory_limit);

    Ok(PhpConfig {
        upload_max_filesize: upload,
        memory_limit: memory,
    })
}

/// Updates the PHP configuration in php.ini for a version.
/// Preserves comments and other directives.
pub fn update_php_config(version: &str, config: &PhpConfig) -> Result<()> {
    let config_dir = paths::php_config_dir(version)?;
    let ini_path = config_dir.join("php.ini");

    // Ensure config exists first
    ensure_php_ini(version)?;

    let content = std::fs::read_to_string(&ini_path)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to read php.ini: {}", e)))?;

    let mut lines: Vec<String> = Vec::new();
    let mut found_upload = false;
    let mut found_post = false;
    let mut found_memory = false;

    for line in content.lines() {
        let trimmed = line.trim();

        // Check if this line is a directive we need to update
        if !trimmed.is_empty()
            && !trimmed.starts_with(';')
            && !trimmed.starts_with('#')
            && let Some((key, _)) = trimmed.split_once('=')
        {
            let key = key.trim();
            match key {
                "upload_max_filesize" => {
                    lines.push(format!(
                        "upload_max_filesize={}M",
                        config.upload_max_filesize
                    ));
                    found_upload = true;
                    continue;
                }
                "post_max_size" => {
                    // Keep post_max_size in sync with upload_max_filesize
                    lines.push(format!("post_max_size={}M", config.upload_max_filesize));
                    found_post = true;
                    continue;
                }
                "memory_limit" => {
                    lines.push(format!("memory_limit={}M", config.memory_limit));
                    found_memory = true;
                    continue;
                }
                _ => {}
            }
        }

        lines.push(line.to_string());
    }

    // Append missing directives
    if !found_upload || !found_post || !found_memory {
        lines.push(String::new());
        lines.push("; === Limits (added) ===".to_string());
    }
    if !found_upload {
        lines.push(format!(
            "upload_max_filesize={}M",
            config.upload_max_filesize
        ));
    }
    if !found_post {
        lines.push(format!("post_max_size={}M", config.upload_max_filesize));
    }
    if !found_memory {
        lines.push(format!("memory_limit={}M", config.memory_limit));
    }

    let new_content = lines.join("\n");
    std::fs::write(&ini_path, new_content)
        .map_err(|e| ServiceError::ConfigGeneration(format!("Failed to write php.ini: {}", e)))?;

    Ok(())
}

/// Returns the path to the PHP config directory for a version.
pub fn get_config_dir_path(version: &str) -> Result<std::path::PathBuf> {
    Ok(paths::php_config_dir(version)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_quoted_with_the_three_escapes_php_reads_back() {
        for (path, quoted) in [
            (
                "/Users/o'brien/Library/Application Support/Fadogen",
                r#""/Users/o'brien/Library/Application Support/Fadogen""#,
            ),
            (
                r"C:\Users\Jean (Work) & Co!\ext",
                r#""C:\\Users\\Jean (Work) & Co!\\ext""#,
            ),
            (r#"/a"b/${HOME}/c;d"#, r#""/a\"b/\${HOME}/c;d""#),
            (r"C:\trailing\", r#""C:\\trailing\\""#),
        ] {
            assert_eq!(ini_quoted(std::path::Path::new(path)), quoted, "{path}");
        }
    }

    #[test]
    fn a_php_ini_line_names_the_extension_it_loads_even_commented_out() {
        assert_eq!(
            loaded_extension("extension=redis").as_deref(),
            Some("redis")
        );
        assert_eq!(
            loaded_extension(" ;zend_extension = \"C:/php/ext/php_xdebug.dll\"").as_deref(),
            Some("xdebug")
        );
        assert_eq!(
            loaded_extension("extension=php_Redis.dll").as_deref(),
            Some("redis")
        );
        assert_eq!(
            loaded_extension("extension=php_php_redis.dll.dll").as_deref(),
            Some("php_redis.dll")
        );
        assert_eq!(
            loaded_extension("extension=redis ; cache").as_deref(),
            Some("redis")
        );
        assert_eq!(loaded_extension("extension_dir=\"C:/php/ext\""), None);
        assert_eq!(loaded_extension("; === Extensions ==="), None);
    }

    #[test]
    fn a_new_php_ini_revalidates_every_script_on_each_request() {
        // The PHP member of a pod does the same (#481): an edit shows on the
        // next request in both modes, where PHP's default of two seconds
        // would serve a page reloaded the moment it is saved stale.
        let content = php_ini_content("", "", "");
        let lines: Vec<&str> = content.lines().collect();
        assert!(
            lines.contains(&"opcache.validate_timestamps=1"),
            "{content}"
        );
        assert!(lines.contains(&"opcache.revalidate_freq=0"), "{content}");
    }

    #[test]
    fn a_new_php_ini_loads_only_the_pecl_dlls_the_package_carries() {
        // PHP 8.6 shipped before Xdebug and the Redis DLL supported it: a
        // directive without its DLL would warn on every PHP start.
        assert!(missing_pecl_directives([], |_| false).is_empty());
        assert_eq!(
            missing_pecl_directives([], |name| name == "redis"),
            ["extension=redis"]
        );
        assert_eq!(
            missing_pecl_directives([], |_| true),
            ["extension=redis", "zend_extension=xdebug"]
        );
    }

    #[test]
    fn an_existing_php_ini_gains_a_newly_carried_dll_but_keeps_a_commented_one_off() {
        let ini: &[u8] = b"extension=zip\n;zend_extension=xdebug\n";
        assert_eq!(
            missing_pecl_directives([ini], |_| true),
            ["extension=redis"]
        );
        assert!(
            missing_pecl_directives([b"extension=redis\n".as_slice()], |name| name == "redis")
                .is_empty()
        );
    }

    #[test]
    fn a_directive_in_another_scanned_ini_file_already_loads_the_extension() {
        // PHP reads every ini file of the scan directory: a second directive
        // in php.ini would warn that the module is already loaded.
        let php_ini: &[u8] = b"extension=zip\n";
        let xdebug_ini: &[u8] = b"zend_extension=xdebug\nxdebug.mode=debug\n";
        assert_eq!(
            missing_pecl_directives([php_ini, xdebug_ini], |_| true),
            ["extension=redis"]
        );
    }

    #[test]
    fn added_directives_follow_the_last_extension_line() {
        let ini = b"; === Extensions ===\nextension=bz2\nextension=zip\n\n; === Stability ===\npcre.jit=0\n";
        assert_eq!(
            with_directives(ini, &["zend_extension=xdebug"]),
            b"; === Extensions ===\nextension=bz2\nextension=zip\nzend_extension=xdebug\n\n; === Stability ===\npcre.jit=0\n"
        );
        assert_eq!(
            with_directives(b"pcre.jit=0", &["extension=redis"]),
            b"pcre.jit=0\nextension=redis\n"
        );
        assert_eq!(with_directives(b"extension=bz2\n", &[]), b"extension=bz2\n");
    }

    #[test]
    fn a_php_ini_in_a_legacy_code_page_keeps_every_byte_and_its_line_endings() {
        // "; R\xe9glages" is Windows-1252, which PHP parses and UTF-8 refuses.
        let ini: &[u8] = b"; R\xe9glages\r\nextension=zip\r\npcre.jit=0\r\n";
        assert_eq!(
            missing_pecl_directives([ini], |name| name == "xdebug"),
            ["zend_extension=xdebug"]
        );
        assert_eq!(
            with_directives(ini, &["zend_extension=xdebug"]),
            b"; R\xe9glages\r\nextension=zip\r\nzend_extension=xdebug\r\npcre.jit=0\r\n"
        );
    }

    #[test]
    fn parse_size_rejects_unlimited_and_garbage() {
        // PHP's "-1" (unlimited) and unparseable/zero values must NOT collapse to
        // 0, that would later be written back as a service-breaking `0M`.
        assert_eq!(parse_size_to_mb("-1"), None);
        assert_ne!(parse_size_to_mb("-1"), Some(0));
        assert_eq!(parse_size_to_mb("garbage"), None);
        assert_eq!(parse_size_to_mb(""), None);
        assert_eq!(parse_size_to_mb("0"), None);
    }

    #[test]
    fn a_missing_php_ini_is_the_defaults_but_an_unreadable_one_is_an_error() {
        // `Path::exists()` folds a permission error into `false`: probing
        // with it would pass the defaults off as the user's settings, and
        // the Container resolution would deposit 64M/256M over the real
        // limits. Only NotFound may resolve to the defaults.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(
            parse_php_config_in(root, "8.4").unwrap(),
            PhpConfig::default()
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let version_dir = paths::php_config_dir_in(root, "8.4");
            std::fs::create_dir_all(&version_dir).unwrap();
            let ini = version_dir.join("php.ini");
            std::fs::write(&ini, "memory_limit=512M\n").unwrap();
            std::fs::set_permissions(&ini, std::fs::Permissions::from_mode(0o000)).unwrap();
            let result = parse_php_config_in(root, "8.4");
            // Root ignores file modes; the guard only holds for real users.
            if !nix_is_root() {
                result.expect_err("an unreadable php.ini must refuse, not default");
            }
            std::fs::set_permissions(&ini, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(parse_php_config_in(root, "8.4").unwrap().memory_limit, 512);
        }
    }

    #[cfg(unix)]
    fn nix_is_root() -> bool {
        nix::unistd::Uid::effective().is_root()
    }

    #[test]
    fn quoted_values_and_inline_comments_parse_like_php_does() {
        // php.ini is explicitly hand-editable: PHP accepts
        // `memory_limit="512M"` and `upload_max_filesize=128M ; note`, so
        // the parse must too, falling back to the defaults would silently
        // change valid native limits at the switch.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let version_dir = paths::php_config_dir_in(root, "8.4");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("php.ini"),
            "memory_limit=\"512M\"\nupload_max_filesize=128M ; local override\n",
        )
        .unwrap();
        let config = parse_php_config_in(root, "8.4").unwrap();
        assert_eq!(config.memory_limit, 512);
        assert_eq!(config.upload_max_filesize, 128);

        // PHP also strips single quotes (raw strings, no expansion).
        std::fs::write(version_dir.join("php.ini"), "memory_limit='384M'\n").unwrap();
        assert_eq!(parse_php_config_in(root, "8.4").unwrap().memory_limit, 384);
    }

    #[test]
    fn path_and_host_scoped_sections_never_promote_to_global_settings() {
        // FPM applies directives under [PATH=...] / [HOST=...] only to the
        // matching scripts: recording them globally would hand one
        // project's scoped limit to every container of the version. Plain
        // sections ([PHP], [opcache]) are cosmetic in ini files and must
        // not stop the parse.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let version_dir = paths::php_config_dir_in(root, "8.4");
        std::fs::create_dir_all(&version_dir).unwrap();
        std::fs::write(
            version_dir.join("php.ini"),
            "[PHP]\nmemory_limit=512M\n[PATH=/projects/app-a]\nmemory_limit=2048M\n\
             [HOST=www.example.com]\nupload_max_filesize=1024M\n",
        )
        .unwrap();
        let config = parse_php_config_in(root, "8.4").unwrap();
        assert_eq!(
            config.memory_limit, 512,
            "scoped memory_limit must not leak"
        );
        assert_eq!(
            config.upload_max_filesize,
            PhpConfig::default().upload_max_filesize,
            "scoped upload_max_filesize must not leak"
        );
    }

    #[test]
    fn the_effective_config_is_every_ini_file_in_scan_order() {
        // Native PHP is launched with PHP_INI_SCAN_DIR pointing at the
        // version's scan directory (`paths::php_ini_env`): it loads EVERY
        // .ini file there in alphabetical order, later files overriding
        // earlier ones. The parse must read the same effective
        // configuration, or a native zz-overrides.ini limit would silently
        // revert to the base value at the switch.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let version_dir = paths::php_config_dir_in(root, "8.4");
        let scan_dir = paths::php_scan_dir_of(&version_dir);
        std::fs::create_dir_all(&scan_dir).unwrap();
        std::fs::write(version_dir.join("php.ini"), "memory_limit=256M\n").unwrap();
        std::fs::write(scan_dir.join("zz-overrides.ini"), "memory_limit=512M\n").unwrap();
        // Applies, and extension lookalikes PHP ignores do not.
        std::fs::write(scan_dir.join("aa-base.ini"), "upload_max_filesize=32M\n").unwrap();
        std::fs::write(scan_dir.join("notes.txt"), "memory_limit=9999M\n").unwrap();

        let config = parse_php_config_in(root, "8.4").unwrap();
        assert_eq!(
            config.memory_limit, 512,
            "zz-overrides.ini wins over php.ini"
        );
        assert_eq!(
            config.upload_max_filesize, 32,
            "aa-base.ini applies, notes.txt does not"
        );
    }

    #[test]
    fn php_ini_applies_where_the_native_php_loads_it() {
        // Under Windows php.ini is the main file of PHP, read before every
        // file of the scan directory; elsewhere it is one scanned file,
        // read in alphabetical order among the others.
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let version_dir = paths::php_config_dir_in(root, "8.4");
        let scan_dir = paths::php_scan_dir_of(&version_dir);
        std::fs::create_dir_all(&scan_dir).unwrap();
        std::fs::write(version_dir.join("php.ini"), "memory_limit=256M\n").unwrap();
        std::fs::write(scan_dir.join("aa-early.ini"), "memory_limit=1024M\n").unwrap();

        let memory = parse_php_config_in(root, "8.4").unwrap().memory_limit;
        #[cfg(windows)]
        assert_eq!(memory, 1024, "a file of conf.d overrides the main php.ini");
        #[cfg(not(windows))]
        assert_eq!(
            memory, 256,
            "php.ini sorts after aa-early.ini and overrides it"
        );
    }

    #[test]
    fn parse_size_handles_suffixes() {
        assert_eq!(parse_size_to_mb("512M"), Some(512));
        assert_eq!(parse_size_to_mb("2G"), Some(2048));
        // Sub-MB rounds up to at least 1 MB.
        assert_eq!(parse_size_to_mb("512K"), Some(1));
        // PHP's shorthand notation reads a bare number as BYTES: a
        // hand-edited `upload_max_filesize=67108864` is 64 MB, and must
        // not balloon into 67108864M in the container.
        assert_eq!(parse_size_to_mb("67108864"), Some(64));
        assert_eq!(parse_size_to_mb("256"), Some(1));
    }

    /// Whatever the launch wrote first, the ini file or the certificates.
    #[test]
    fn a_new_php_ini_names_the_certificates_before_they_are_there() {
        if paths::app_data_dir().is_err() {
            paths::init_test_app_data_dir(tempfile::tempdir().unwrap().keep());
        }
        let certificates = crate::domain::services::php::cacert::cacert_path().unwrap();
        assert!(!certificates.exists(), "control");

        ensure_php_ini("9.91").unwrap();

        let ini = std::fs::read_to_string(paths::php_config_dir("9.91").unwrap().join("php.ini"))
            .unwrap();
        let certificates = ini_quoted(&certificates);
        for directive in ["curl.cainfo", "openssl.cafile"] {
            assert!(
                ini.lines()
                    .any(|line| line == format!("{directive}={certificates}")),
                "{ini}"
            );
        }
    }
}
