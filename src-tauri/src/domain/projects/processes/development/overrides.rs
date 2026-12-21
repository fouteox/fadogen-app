//! Manual entries own only the commands they explicitly cover.
use super::{Launch, ToolCommand};

pub(in super::super) struct Overrides<'a>(Vec<Vec<&'a str>>);

impl<'a> Overrides<'a> {
    pub fn new(manual: &'a [(String, String)]) -> Self {
        Self(
            manual
                .iter()
                .map(|(_, cmd)| cmd.split_whitespace().collect())
                .collect(),
        )
    }

    pub fn composer_scripts(&self) -> impl Iterator<Item = &str> {
        self.0.iter().filter_map(|words| match words.as_slice() {
            ["composer", "run" | "run-script", script, ..] | ["composer", script, ..] => {
                Some(*script)
            }
            _ => None,
        })
    }

    /// Laravel 13 delegates to Artisan. Earlier starters often group quoted
    /// commands using concurrently. Read just the referenced Composer scripts.
    pub fn with_composer<'b>(&'b self, scripts: &'b serde_json::Value) -> Overrides<'b> {
        let mut commands = self.0.clone();
        for key in self
            .composer_scripts()
            .collect::<std::collections::BTreeSet<_>>()
        {
            let script = &scripts[key];
            let entries = script
                .as_array()
                .map_or_else(|| std::slice::from_ref(script), Vec::as_slice);
            for command in entries.iter().filter_map(serde_json::Value::as_str) {
                for part in command.split(['"', '\'']) {
                    let words: Vec<_> = part.split_whitespace().collect();
                    if !words.is_empty() {
                        commands.push(words);
                    }
                }
            }
        }
        Overrides(commands)
    }

    pub fn worker(&self, driver: &str, queue: &str) -> bool {
        self.0.iter().any(|words| {
            let Some(index) = words.windows(2).position(|pair| {
                pair[0].trim_start_matches("./") == "artisan"
                    && matches!(pair[1], "queue:listen" | "queue:work")
            }) else {
                return false;
            };
            let mut args = words[index + 2..].iter().copied();
            let mut covered = true;
            while let Some(arg) = args.next() {
                // Symfony Console accepts both --option=value and --option value.
                // A separated value is not a positional connection name.
                if matches!(
                    arg,
                    "--name"
                        | "--tries"
                        | "--sleep"
                        | "--max-jobs"
                        | "--max-time"
                        | "--timeout"
                        | "--rest"
                        | "--memory"
                        | "--delay"
                        | "--backoff"
                        | "--stop-when-empty-for"
                ) {
                    if args.next().is_none() {
                        return false;
                    }
                    continue;
                }
                let queues = if arg == "--queue" {
                    let Some(value) = args.next() else {
                        return false;
                    };
                    Some(value)
                } else {
                    arg.strip_prefix("--queue=")
                };
                if let Some(list) = queues {
                    covered = list
                        .trim_matches(['\'', '"'])
                        .split(',')
                        .any(|item| item == queue);
                } else if !arg.starts_with('-') && arg != driver {
                    return false;
                }
            }
            covered
        })
    }

    pub fn script(&self, script: &str, vite: bool) -> bool {
        self.0.iter().any(|words| {
            words.windows(3).any(|p| {
                matches!(p[0], "npm" | "yarn" | "pnpm" | "bun" | "vp")
                    && matches!(p[1], "run" | "run-script")
                    && p[2] == script
            }) || words
                .windows(2)
                .any(|p| p[1] == script && matches!(p[0], "yarn" | "pnpm" | "bun" | "vp"))
                || (vite && super::super::plan::starts_vite(&words.join(" ")))
        })
    }

    pub fn replaces(&self, launch: &Launch) -> bool {
        if matches!(
            launch.name,
            "dev:vite" | "dev:assets" | "dev:queue" | "dev:horizon" | "dev:pail"
        ) && self
            .0
            .iter()
            .any(|words| words.windows(2).any(|p| p == ["artisan", "dev"]))
        {
            return true;
        }
        let args = match launch.command {
            ToolCommand::Script { script, .. } => {
                return self.script(script, launch.name == "dev:vite");
            }
            // The connection and queue were matched before adding this worker.
            ToolCommand::Php(_) if launch.name == "dev:queue" => return false,
            ToolCommand::Php(args) => args,
        };
        self.0.iter().any(|words| {
            words.windows(2).enumerate().any(|(index, pair)| {
                if pair[0].trim_start_matches("./") != args[0] || pair[1] != args[1] {
                    return false;
                }
                if launch.name != "dev:messenger" {
                    return true;
                }
                let mut receivers = words[index + 2..].iter().copied();
                let mut owns = false;
                while let Some(value) = receivers.next() {
                    if value == "--exclude-receivers" || value.starts_with("--exclude-receivers=") {
                        let excluded = value
                            .split_once('=')
                            .map(|(_, list)| list)
                            .or_else(|| receivers.next());
                        if excluded.is_none_or(|list| list.split(',').any(|name| name == "async")) {
                            return false;
                        }
                    } else if matches!(value, "async" | "--all") {
                        owns = true;
                    }
                }
                owns
            })
        })
    }
}
