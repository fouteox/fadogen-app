//! Settings domain models.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// Development mode for local services.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DevMode {
    /// Native services: Caddy + PHP-FPM + local databases/caches.
    #[default]
    Native,
    /// Docker mode: Traefik container + Spin CLI.
    Docker,
}

impl fmt::Display for DevMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DevMode::Native => write!(f, "native"),
            DevMode::Docker => write!(f, "docker"),
        }
    }
}

impl FromStr for DevMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "native" => Ok(DevMode::Native),
            "docker" => Ok(DevMode::Docker),
            _ => Err(format!("Unknown dev mode: {}", s)),
        }
    }
}

/// Application settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Whether the onboarding flow has been completed.
    pub onboarding_completed: bool,
    /// Default PHP version for new projects.
    pub php_default_version: String,
    /// UI theme: "light", "dark", or "system".
    pub theme: String,
    /// Whether the sidebar is expanded.
    pub sidebar_expanded: bool,
    /// User's display name (set during onboarding).
    pub user_name: Option<String>,
    /// UI language: "en" or "fr".
    pub language: Option<String>,
    /// Development mode: native or docker.
    pub dev_mode: DevMode,
    /// Preferred IDE for "Open in Editor".
    pub preferred_ide: Option<String>,
    /// Whether to start the app minimized to the system tray.
    pub minimize_on_startup: bool,
    /// Whether to launch the app automatically at system boot.
    pub autostart: bool,
    /// Whether PKI setup has been completed at least once.
    pub pki_completed: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            php_default_version: String::new(),
            theme: "system".to_string(),
            sidebar_expanded: true,
            user_name: None,
            language: None,
            dev_mode: DevMode::Native,
            preferred_ide: None,
            minimize_on_startup: false,
            autostart: false,
            pki_completed: false,
        }
    }
}

/// Partial settings update - all fields optional.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    pub onboarding_completed: Option<bool>,
    pub php_default_version: Option<String>,
    pub theme: Option<String>,
    pub sidebar_expanded: Option<bool>,
    pub user_name: Option<String>,
    pub language: Option<String>,
    pub dev_mode: Option<DevMode>,
    pub preferred_ide: Option<String>,
    pub minimize_on_startup: Option<bool>,
    pub autostart: Option<bool>,
}
