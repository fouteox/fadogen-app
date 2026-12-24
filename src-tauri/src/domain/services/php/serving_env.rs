//! The environment of a PHP that serves requests, which its requests hand to
//! the programs they start: `php_binary()` of Laravel, its `Concurrency` and
//! `Process`, or a package that runs `node`.

use crate::domain::services::error::{Result, ServiceError};
use crate::infra::paths;
use fadogen_shim::projects;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

/// How many requests a php-cgi serves at once, the workers PHP-FPM has at
/// most. Without this variable it serves them one after the other, and ends
/// for good after 500; with it, a parent replaces each worker that ends.
#[cfg(windows)]
const CGI_WORKERS: (&str, &str) = ("PHP_FCGI_CHILDREN", "5");

/// What the PHP-FPM or php-cgi of `version` starts with, `inherited_path`
/// being the `PATH` of the app. A `php` its requests start is that same
/// version, whether they look for it by the variable Symfony reads or by its
/// name, which the app's shims answer first.
pub(super) fn serving_environment(
    version: &str,
    inherited_path: Option<&OsStr>,
) -> Result<Vec<(&'static str, OsString)>> {
    let (host, only) = projects::HOST_OVERRIDE;
    let mut environment = paths::php_ini_env(&paths::php_config_dir(version)?);
    environment.extend([
        ("PATH", path_from(paths::shims_dir()?, inherited_path)?),
        (
            "PHP_BINARY",
            paths::php_binary_path(version, "cli")?.into_os_string(),
        ),
        (host, only.into()),
        (projects::VERSION_OVERRIDE, version.into()),
    ]);
    #[cfg(windows)]
    environment.push((CGI_WORKERS.0, CGI_WORKERS.1.into()));
    Ok(environment)
}

/// The `PATH` that starts with `first` and goes on with `inherited`.
pub(super) fn path_from(first: PathBuf, inherited: Option<&OsStr>) -> Result<OsString> {
    let mut path = vec![first];
    if let Some(inherited) = inherited {
        path.extend(std::env::split_paths(inherited));
    }
    std::env::join_paths(path)
        .map_err(|e| ServiceError::InvalidInput(format!("a directory cannot join the PATH: {e}")))
}
