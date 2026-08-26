//! Settings domain models.

use serde::{Deserialize, Serialize};

/// Development mode for local services.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, specta::Type, sqlx::Type,
)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum DevMode {
    /// Native services: Caddy + PHP-FPM + local databases/caches.
    #[default]
    Native,
    /// Container mode: chosen deliberately by the developer, everything runs
    /// in Podman containers, with the sole exception of the Proxy local (the
    /// native Caddy, common to both modes).
    Container,
}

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
    /// Whether the sidebar is expanded.
    pub sidebar_expanded: bool,
    /// User's display name (set during onboarding).
    pub user_name: Option<String>,
    /// UI language: "en" or "fr".
    pub language: Option<String>,
    /// Development mode: native or container.
    pub dev_mode: DevMode,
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
    /// Whether the developer acknowledged the first-switch data notice:
    /// each local mode owns its services' data, the switch only promises
    /// the runtime (ADR 0016).
    pub mode_data_notice_acknowledged: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            onboarding_completed: false,
            php_default_version: String::new(),
            theme: Theme::System,
            sidebar_expanded: true,
            user_name: None,
            language: None,
            dev_mode: DevMode::Native,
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
            php_default_version: u.php_default_version.unwrap_or(self.php_default_version),
            theme: u.theme.unwrap_or(self.theme),
            sidebar_expanded: u.sidebar_expanded.unwrap_or(self.sidebar_expanded),
            user_name: u.user_name.or(self.user_name),
            language: u.language.or(self.language),
            dev_mode: u.dev_mode.unwrap_or(self.dev_mode),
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
    pub php_default_version: Option<String>,
    #[specta(optional)]
    pub theme: Option<Theme>,
    #[specta(optional)]
    pub sidebar_expanded: Option<bool>,
    #[specta(optional)]
    pub user_name: Option<String>,
    #[specta(optional)]
    pub language: Option<String>,
    #[specta(optional)]
    pub dev_mode: Option<DevMode>,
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
