//! Settings domain models.

use serde::{Deserialize, Serialize};

use crate::domain::projects::model::DevMode;

/// UI color theme.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Theme {
    Light,
    Dark,
    #[default]
    System,
}

/// Application settings.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type, sqlx::FromRow)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// Whether the onboarding flow has been completed.
    pub onboarding_completed: bool,
    /// Default PHP version for new projects.
    pub php_default_version: String,
    /// UI theme.
    pub theme: Theme,
    /// User's display name (set during onboarding).
    pub user_name: Option<String>,
    /// UI language: "en" or "fr".
    pub language: Option<String>,
    /// The mode the project creation form preselects: the last one chosen
    /// there (ADR 0025). Every project carries its own mode, so this
    /// decides nothing but the default of the next form.
    pub last_project_mode: DevMode,
    /// Preferred IDE for "Open in Editor".
    pub preferred_ide: Option<String>,
    /// Whether to start the app minimized to the system tray.
    pub minimize_on_startup: bool,
    /// Whether to launch the app automatically at system boot.
    pub autostart: bool,
    /// Whether PKI setup has completed successfully at least once.
    /// This is historical state, not an authoritative trust signal.
    pub pki_completed: bool,
    /// Email used for Let's Encrypt (ACME) registration when deployed sites
    /// obtain certificates via the DNS-01 challenge (site deployment flow).
    pub acme_email: Option<String>,
    /// Whether the developer silenced the data notice for good. The notice
    /// itself opens once per project (`Project::mode_notice_acknowledged`);
    /// this is the "never show it again" the dialog offers, and it hides it
    /// for every project, acknowledged or not (ADR 0025).
    pub mode_data_notice_acknowledged: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            php_default_version: String::new(),
            theme: Theme::System,
            user_name: None,
            language: None,
            last_project_mode: DevMode::Native,
            preferred_ide: None,
            minimize_on_startup: false,
            autostart: false,
            pki_completed: false,
            acme_email: None,
            mode_data_notice_acknowledged: false,
        }
    }
}

impl Settings {
    pub fn merge(self, u: SettingsUpdate) -> Self {
        Self {
            onboarding_completed: u.onboarding_completed.unwrap_or(self.onboarding_completed),
            php_default_version: self.php_default_version,
            theme: u.theme.unwrap_or(self.theme),
            user_name: u.user_name.or(self.user_name),
            language: u.language.or(self.language),
            last_project_mode: self.last_project_mode,
            preferred_ide: u.preferred_ide.or(self.preferred_ide),
            minimize_on_startup: u.minimize_on_startup.unwrap_or(self.minimize_on_startup),
            autostart: u.autostart.unwrap_or(self.autostart),
            pki_completed: self.pki_completed,
            acme_email: u.acme_email.or(self.acme_email),
            mode_data_notice_acknowledged: u
                .mode_data_notice_acknowledged
                .unwrap_or(self.mode_data_notice_acknowledged),
        }
    }
}

/// Partial settings update - all fields optional.
#[derive(Debug, Default, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdate {
    #[specta(optional)]
    pub onboarding_completed: Option<bool>,
    #[specta(optional)]
    pub theme: Option<Theme>,
    #[specta(optional)]
    pub user_name: Option<String>,
    #[specta(optional)]
    pub language: Option<String>,
    #[specta(optional)]
    pub preferred_ide: Option<String>,
    #[specta(optional)]
    pub minimize_on_startup: Option<bool>,
    #[specta(optional)]
    pub autostart: Option<bool>,
    #[specta(optional)]
    pub acme_email: Option<String>,
    #[specta(optional)]
    pub mode_data_notice_acknowledged: Option<bool>,
}
