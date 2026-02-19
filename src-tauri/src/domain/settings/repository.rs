//! Settings repository - database operations.

use sqlx::SqlitePool;
use std::collections::HashMap;

use crate::error::Result;
use crate::shared::constants::settings as keys;

use super::model::{DevMode, Settings, SettingsUpdate};

fn get_bool(map: &HashMap<String, String>, key: &str, default: bool) -> bool {
    map.get(key).map(|v| v == "true").unwrap_or(default)
}

/// Gets all settings from the database.
pub async fn get_settings(pool: &SqlitePool) -> Result<Settings> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT key, value FROM settings")
            .fetch_all(pool)
            .await?;

    let map: HashMap<String, String> = rows.into_iter().collect();

    Ok(Settings {
        onboarding_completed: get_bool(&map, keys::ONBOARDING_COMPLETED, false),
        php_default_version: map
            .get(keys::PHP_DEFAULT_VERSION)
            .cloned()
            .unwrap_or_default(),
        theme: map
            .get(keys::THEME)
            .cloned()
            .unwrap_or_else(|| "system".to_string()),
        sidebar_expanded: get_bool(&map, keys::SIDEBAR_EXPANDED, true),
        user_name: map.get(keys::USER_NAME).cloned(),
        language: map.get(keys::LANGUAGE).cloned(),
        dev_mode: map
            .get(keys::DEV_MODE)
            .and_then(|v| v.parse().ok())
            .unwrap_or_default(),
        preferred_ide: map.get(keys::PREFERRED_IDE).cloned(),
        minimize_on_startup: get_bool(&map, keys::MINIMIZE_ON_STARTUP, false),
        autostart: get_bool(&map, keys::AUTOSTART, false),
        pki_completed: get_bool(&map, keys::PKI_COMPLETED, false),
    })
}

/// Gets a single setting value by key.
pub async fn get_setting(pool: &SqlitePool, key: &str) -> Result<Option<String>> {
    let value: Option<String> = sqlx::query_scalar("SELECT value FROM settings WHERE key = ?")
        .bind(key)
        .fetch_optional(pool)
        .await?;
    Ok(value)
}

/// Gets the current dev mode from settings.
pub async fn get_dev_mode(pool: &SqlitePool) -> Result<DevMode> {
    Ok(get_setting(pool, keys::DEV_MODE)
        .await?
        .and_then(|v| v.parse().ok())
        .unwrap_or_default())
}

/// Updates settings with partial data and returns the updated settings.
pub async fn update_settings(pool: &SqlitePool, updates: SettingsUpdate) -> Result<Settings> {
    let mut tx = pool.begin().await?;

    if let Some(value) = updates.onboarding_completed {
        set_setting_tx(&mut tx, keys::ONBOARDING_COMPLETED, &value.to_string()).await?;
    }
    if let Some(ref value) = updates.php_default_version {
        set_setting_tx(&mut tx, keys::PHP_DEFAULT_VERSION, value).await?;
    }
    if let Some(ref value) = updates.theme {
        set_setting_tx(&mut tx, keys::THEME, value).await?;
    }
    if let Some(value) = updates.sidebar_expanded {
        set_setting_tx(&mut tx, keys::SIDEBAR_EXPANDED, &value.to_string()).await?;
    }
    if let Some(ref value) = updates.user_name {
        set_setting_tx(&mut tx, keys::USER_NAME, value).await?;
    }
    if let Some(ref value) = updates.language {
        set_setting_tx(&mut tx, keys::LANGUAGE, value).await?;
    }
    if let Some(value) = updates.dev_mode {
        set_setting_tx(&mut tx, keys::DEV_MODE, &value.to_string()).await?;
    }
    if let Some(ref value) = updates.preferred_ide {
        set_setting_tx(&mut tx, keys::PREFERRED_IDE, value).await?;
    }
    if let Some(value) = updates.minimize_on_startup {
        set_setting_tx(&mut tx, keys::MINIMIZE_ON_STARTUP, &value.to_string()).await?;
    }
    if let Some(value) = updates.autostart {
        set_setting_tx(&mut tx, keys::AUTOSTART, &value.to_string()).await?;
    }

    tx.commit().await?;

    get_settings(pool).await
}

/// Updates only the dev mode setting.
pub async fn update_dev_mode(pool: &SqlitePool, mode: DevMode) -> Result<()> {
    set_setting(pool, keys::DEV_MODE, &mode.to_string()).await
}

macro_rules! upsert_setting {
    ($executor:expr, $key:expr, $value:expr) => {
        sqlx::query("INSERT OR REPLACE INTO settings (key, value) VALUES (?, ?)")
            .bind($key)
            .bind($value)
            .execute($executor)
            .await?
    };
}

/// Sets a single setting value.
pub async fn set_setting(pool: &SqlitePool, key: &str, value: &str) -> Result<()> {
    upsert_setting!(pool, key, value);
    Ok(())
}

/// Sets a single setting value within a transaction.
async fn set_setting_tx(
    tx: &mut sqlx::SqliteConnection,
    key: &str,
    value: &str,
) -> Result<()> {
    upsert_setting!(&mut *tx, key, value);
    Ok(())
}
