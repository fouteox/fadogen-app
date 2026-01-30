//! Settings repository - database operations.

use sqlx::SqlitePool;
use std::collections::HashMap;

use crate::error::Result;

use super::model::{DevMode, Settings, SettingsUpdate};

/// Gets all settings from the database.
pub async fn get_settings(pool: &SqlitePool) -> Result<Settings> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings")
            .fetch_all(pool)
            .await?;

    let map: HashMap<String, String> = rows.into_iter().collect();

    Ok(Settings {
        onboarding_completed: map
            .get("onboarding_completed")
            .map(|v| v == "true")
            .unwrap_or(false),
        php_default_version: map
            .get("php_default_version")
            .cloned()
            .unwrap_or_else(|| "8.4".to_string()),
        theme: map
            .get("theme")
            .cloned()
            .unwrap_or_else(|| "system".to_string()),
        sidebar_expanded: map
            .get("sidebar_expanded")
            .map(|v| v == "true")
            .unwrap_or(true),
        user_name: map.get("user_name").cloned(),
        language: map.get("language").cloned(),
        dev_mode: map
            .get("dev_mode")
            .and_then(|v| v.parse().ok())
            .unwrap_or_default(),
    })
}

/// Gets the current dev mode from settings.
pub async fn get_dev_mode(pool: &SqlitePool) -> Result<DevMode> {
    let settings = get_settings(pool).await?;
    Ok(settings.dev_mode)
}

/// Updates settings with partial data and returns the updated settings.
pub async fn update_settings(pool: &SqlitePool, updates: SettingsUpdate) -> Result<Settings> {
    if let Some(value) = updates.onboarding_completed {
        set_setting(pool, "onboarding_completed", &value.to_string()).await?;
    }
    if let Some(ref value) = updates.php_default_version {
        set_setting(pool, "php_default_version", value).await?;
    }
    if let Some(ref value) = updates.theme {
        set_setting(pool, "theme", value).await?;
    }
    if let Some(value) = updates.sidebar_expanded {
        set_setting(pool, "sidebar_expanded", &value.to_string()).await?;
    }
    if let Some(ref value) = updates.user_name {
        set_setting(pool, "user_name", value).await?;
    }
    if let Some(ref value) = updates.language {
        set_setting(pool, "language", value).await?;
    }
    if let Some(value) = updates.dev_mode {
        set_setting(pool, "dev_mode", &value.to_string()).await?;
    }

    get_settings(pool).await
}

/// Updates only the dev mode setting.
pub async fn update_dev_mode(pool: &SqlitePool, mode: DevMode) -> Result<()> {
    set_setting(pool, "dev_mode", &mode.to_string()).await
}

/// Sets a single setting value.
pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
        .bind(key)
        .bind(value)
        .execute(pool)
        .await?;

    Ok(())
}
