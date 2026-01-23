//! Settings domain models.

use serde::{Deserialize, Serialize};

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
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            php_default_version: "8.4".to_string(),
            theme: "system".to_string(),
            sidebar_expanded: true,
            user_name: None,
            language: None,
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
}
