//! Laravel CLI owns scaffold selection, dependency versions and installer defaults.
pub mod extensions;
use super::model::{Database, OutdatedDatastoreChoices};
use crate::domain::projects::DevMode;
use crate::domain::projects::{
    error::{ProjectError, Result},
    model::{validate_custom_starter_kit_repo, validate_project_name},
    server::ProjectServer,
};
use serde::Deserialize;
use std::{fs, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    Php,
    Rust,
    Go,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    pub directory: String,
    pub project_name: String,
    pub language: Language,
    pub php: Option<PhpOptions>,
    pub extensions: Option<LaravelExtensions>,
}

/// Only the installer fields above become CLI arguments. This separate,
/// optional selection is applied to a completed application in staging.
#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LaravelExtensions {
    pub mode: DevMode,
    pub database: Option<Database>,
    pub cache_store: String,
    pub session_driver: String,
    pub queue_connection: String,
    pub valkey: bool,
    pub scheduler: bool,
    pub broadcast: String,
    pub search: String,
    pub disk: String,
    pub mailer: String,
    pub octane: bool,
    pub horizon: bool,
    pub ssr: bool,
    pub runtime: Option<String>,
    pub log_channel: Option<String>,
    pub sms: Option<String>,
    pub encrypt_sessions: Option<bool>,
    pub queue_search: Option<bool>,
    #[serde(default)]
    pub outdated_datastore_choices: OutdatedDatastoreChoices,
}

#[derive(Debug, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhpOptions {
    pub version: String,
    pub database: String,
    pub starter: String,
    pub package: String,
    pub authentication: String,
    pub teams: bool,
    pub class_components: bool,
    pub testing: String,
    pub node: String,
    pub boost: String,
    pub force: bool,
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::InvalidInput(message.into())
}

impl Request {
    pub fn server(&self) -> ProjectServer {
        match self.language {
            Language::Php => ProjectServer::Php,
            Language::Rust => ProjectServer::LaravelRust,
            Language::Go => ProjectServer::LaravelGo,
        }
    }

    pub fn force(&self) -> bool {
        self.php.as_ref().is_some_and(|p| p.force)
    }

    pub fn args(&self) -> Result<Vec<&str>> {
        validate_project_name(&self.project_name)?;
        if let Some(extra) = &self.extensions {
            extra.validate(self)?;
        }
        let mut args = vec!["new", self.project_name.as_str()];
        match (self.language, &self.php) {
            (Language::Rust, None) => args.push("--rust"),
            (Language::Go, None) => args.push("--go"),
            (Language::Php, Some(php)) => {
                args.push("--php");
                match php.database.as_str() {
                    "default" => {}
                    "mysql" | "mariadb" | "pgsql" | "sqlite" | "sqlsrv" => {
                        args.extend(["--database", &php.database]);
                    }
                    _ => return Err(invalid("Invalid Laravel database")),
                }
                match php.starter.as_str() {
                    "none" => {}
                    "react" => args.push("--react"),
                    "vue" => args.push("--vue"),
                    "svelte" => args.push("--svelte"),
                    "livewire" => args.push("--livewire"),
                    "custom" => {
                        validate_custom_starter_kit_repo(&php.package)?;
                        args.extend(["--using", &php.package]);
                    }
                    _ => return Err(invalid("Invalid Laravel starter")),
                }
                if php.class_components {
                    if php.starter != "livewire" {
                        return Err(invalid("Class components require Livewire"));
                    }
                    args.push("--livewire-class-components");
                }
                match php.authentication.as_str() {
                    "native" => {}
                    "workos" => args.push("--workos"),
                    "none" => args.push("--no-authentication"),
                    _ => return Err(invalid("Invalid Laravel authentication")),
                }
                if php.teams {
                    args.push("--teams");
                }
                match php.testing.as_str() {
                    "default" => {}
                    "pest" => args.push("--pest"),
                    "phpunit" => args.push("--phpunit"),
                    _ => return Err(invalid("Invalid Laravel testing framework")),
                }
                match php.node.as_str() {
                    "default" => {}
                    "npm" => args.push("--npm"),
                    "no-node" => args.push("--no-node"),
                    _ => return Err(invalid("Invalid Laravel Node option")),
                }
                match php.boost.as_str() {
                    "default" => {}
                    "boost" => args.push("--boost"),
                    "no-boost" => args.push("--no-boost"),
                    _ => return Err(invalid("Invalid Laravel Boost option")),
                }
                if php.force {
                    args.push("--force");
                }
            }
            _ => return Err(invalid("Only Laravel PHP takes PHP options")),
        }
        Ok(args)
    }
}

/// Generate under a hidden sibling so the watcher sees only a complete project.
/// Even --force never gives the CLI the user's original directory. Keep an
/// existing tree in a hidden backup and restore it if publication fails.
pub fn publish(staged: &Path, target: &Path, force: bool) -> Result<()> {
    let backup = match target.symlink_metadata() {
        Ok(meta) if force && meta.is_dir() => {
            let backup = tempfile::Builder::new()
                .prefix(".fadogen-backup-")
                .tempdir_in(target.parent().ok_or_else(|| invalid("Missing parent"))?)?;
            let old = backup.path().join("original");
            fs::rename(target, &old)?;
            let _ = backup.keep();
            Some(old)
        }
        Ok(_) => return Err(ProjectError::AlreadyExists(target.display().to_string())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Err(e) = fs::rename(staged, target) {
        if let Some(old) = backup {
            fs::rename(old, target)?;
        }
        return Err(e.into());
    }
    Ok(())
}

#[cfg(test)]
mod tests;
