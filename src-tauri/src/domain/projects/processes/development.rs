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
mod tests;

mod assets;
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
fn text(path: &Path) -> Result<Option<String>, DevelopmentIssue> {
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
