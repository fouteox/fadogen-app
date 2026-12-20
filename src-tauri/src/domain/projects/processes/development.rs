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
    if let Err(issue) = php::detect(root, url, &mut result) {
        result.issue(issue);
    }
    result.launches.retain(|launch| {
        !manual
            .iter()
            .any(|(_, command)| launch.replaced_by(command))
    });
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

impl Launch {
    fn replaced_by(&self, command: &str) -> bool {
        let words: Vec<_> = command.split_whitespace().collect();
        let composer = match words.as_slice() {
            ["composer", "run" | "run-script", script, ..] | ["composer", script, ..] => {
                Some(*script)
            }
            _ => None,
        };
        if self.name == "dev:scheduler" && composer == Some("fadogen:schedule") {
            return true;
        }
        // The user's aggregate command already owns Laravel's default tools.
        if (composer == Some("dev") || words.windows(2).any(|p| p == ["artisan", "dev"]))
            && matches!(
                self.name,
                "dev:vite" | "dev:assets" | "dev:queue" | "dev:horizon" | "dev:pail"
            )
        {
            return true;
        }
        match self.command {
            ToolCommand::Script { script, .. } => {
                words.windows(2).any(|p| {
                    p[1] == script
                        && matches!(p[0], "run" | "run-script" | "yarn" | "pnpm" | "bun" | "vp")
                }) || (self.name == "dev:vite" && super::plan::starts_vite(command))
            }
            ToolCommand::Php(args) => words.windows(2).any(|pair| {
                let entry = pair[0].trim_start_matches("./");
                entry == args[0]
                    && (pair[1] == args[1]
                        || (matches!(self.name, "dev:queue" | "dev:horizon")
                            && matches!(pair[1], "queue:listen" | "queue:work" | "horizon")))
            }),
        }
    }
}
