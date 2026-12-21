//! Only process identifiers and diagnostic codes can cross IPC. Never send
//! dotenv values, script bodies or command arguments to the WebView.
#[derive(Debug, Default, PartialEq, Eq, serde::Serialize, specta::Type)]
pub struct DevelopmentPlan {
    pub tools: Vec<String>,
    pub issues: Vec<DevelopmentIssue>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum DevelopmentIssue {
    InvalidPackage,
    InvalidComposer,
    MissingDependencies,
    MissingVendor,
    MissingEnv,
    InvalidEnv,
    MissingKey,
    UnsafeEnvironment,
    CachedConfig,
    UrlMismatch,
    QueueConfig,
    DatabaseConfig,
    RedisConfig,
    ReverbConfig,
    MissingPcntl,
    AmbiguousManager,
    Unreadable,
}

#[cfg(test)]
mod matrix;
#[cfg(test)]
mod tests;

mod assets;
pub(super) use assets::{dependencies_present, manager};
pub(super) use overrides::Overrides;
mod horizon;
mod overrides;
mod php;

use DevelopmentIssue::*;
use std::io::Read;
use std::path::Path;

#[derive(Default)]
pub struct Detected {
    pub summary: DevelopmentPlan,
    pub launches: Vec<Launch>,
    pub php_environment: PhpEnvironment,
}

/// Framework dotenv loaders preserve variables from the parent shell. Let the
/// project load the same settings we checked, without storing their values.
#[derive(Default)]
pub struct PhpEnvironment {
    references: std::collections::BTreeSet<String>,
}

impl PhpEnvironment {
    pub fn apply(&self, command: &mut std::process::Command) {
        for key in [
            "APP_ENV",
            "APP_KEY",
            "APP_CONFIG_CACHE",
            "APP_BASE_PATH",
            "LARAVEL_ENV",
            "QUEUE_CONNECTION",
            "QUEUE_DRIVER",
            "DB_QUEUE_CONNECTION",
            "DB_QUEUE",
            "DB_CONNECTION",
            "DB_DATABASE",
            "DB_HOST",
            "DB_PORT",
            "DB_SOCKET",
            "DB_URL",
            "DATABASE_URL",
            "REDIS_URL",
            "REDIS_HOST",
            "REDIS_PORT",
            "REDIS_QUEUE_CONNECTION",
            "REDIS_QUEUE",
            "REDIS_DB",
            "REDIS_CACHE_DB",
            "BEANSTALKD_QUEUE_HOST",
            "BEANSTALKD_QUEUE",
            "REVERB_HOST",
            "REVERB_PORT",
            "REVERB_SERVER_PORT",
            "REVERB_SERVER_HOST",
            "REVERB_APP_ID",
            "REVERB_APP_KEY",
            "REVERB_APP_SECRET",
            "BROADCAST_CONNECTION",
            "BROADCAST_DRIVER",
            "SYMFONY_DOTENV_PATH",
            "MESSENGER_TRANSPORT_DSN",
        ] {
            command.env_remove(key);
        }
        for key in &self.references {
            command.env_remove(key);
        }
    }
}

pub struct Launch {
    pub name: &'static str,
    pub command: ToolCommand,
}

pub enum ToolCommand {
    Script {
        manager: &'static str,
        script: &'static str,
        vite: bool,
    },
    Php(&'static [&'static str]),
}

impl Detected {
    fn add(&mut self, name: &'static str, command: ToolCommand) {
        self.launches.push(Launch { name, command });
    }
    fn issue(&mut self, issue: DevelopmentIssue) {
        if !self.summary.issues.contains(&issue) {
            self.summary.issues.push(issue);
        }
    }
}

// Read only bounded regular files. Listing a project never runs any of its
// code, loads a PHP bootstrap or installs dependencies.
pub(super) fn text(path: &Path) -> Result<Option<String>, DevelopmentIssue> {
    const LIMIT: u64 = 512 * 1024;
    match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && m.len() <= LIMIT => {}
        _ => return Err(Unreadable),
    }
    let mut contents = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(LIMIT + 1).read_to_string(&mut contents))
        .map_err(|_| Unreadable)?;
    if contents.len() as u64 > LIMIT {
        return Err(Unreadable);
    }
    Ok(Some(contents))
}

pub fn discover(root: &Path, url: &str, manual: &[(String, String)]) -> Detected {
    let mut result = Detected::default();
    if let Err(issue) = assets::detect(root, &mut result) {
        result.issue(issue);
    }
    let overrides = overrides::Overrides::new(manual);
    if let Err(issue) = php::detect(root, url, &mut result, &overrides) {
        result.issue(issue);
    }
    result.launches.retain(|launch| !overrides.replaces(launch));
    result
        .summary
        .tools
        .extend(result.launches.iter().map(|l| l.name.to_owned()));
    result
        .summary
        .tools
        .extend(manual.iter().map(|(name, _)| name.clone()));
    result
}
