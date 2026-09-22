//! The block of variables a service page offers to copy into a project's
//! `.env`.

use serde::Serialize;

/// The variables that connect a project to a service, formatted for .env
/// files.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceCredentials {
    /// List of (key, value) pairs for environment variables.
    pub env_vars: Vec<(String, String)>,
    /// Pre-formatted string for copying to .env file.
    pub env_string: String,
}

impl ServiceCredentials {
    /// The block for `env_vars`, one `KEY=value` line each, in order.
    pub fn from_env_values(env_vars: Vec<(&'static str, String)>) -> Self {
        let env_vars: Vec<(String, String)> = env_vars
            .into_iter()
            .map(|(key, value)| (key.to_string(), value))
            .collect();
        let env_string = env_vars
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join("\n");
        Self {
            env_vars,
            env_string,
        }
    }
}
