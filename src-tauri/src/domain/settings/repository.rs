//! Settings repository - database operations.

use sqlx::SqlitePool;

use crate::infra::error::Result;

use super::model::{DevMode, Settings, SettingsUpdate};

/// Gets all settings from the database.
pub async fn get_settings(pool: &SqlitePool) -> Result<Settings> {
    Ok(sqlx::query_as(
        "SELECT onboarding_completed, php_default_version, theme, dev_mode,
                sidebar_expanded, user_name, language, preferred_ide,
                minimize_on_startup, autostart, pki_completed, acme_email
         FROM settings WHERE id = 1",
    )
    .fetch_one(pool)
    .await?)
}

/// Updates settings with partial data and returns the updated settings.
pub async fn update_settings(pool: &SqlitePool, updates: SettingsUpdate) -> Result<Settings> {
    let merged = get_settings(pool).await?.merge(updates);
    sqlx::query(
        "UPDATE settings SET
            onboarding_completed = ?, php_default_version = ?, theme = ?,
            dev_mode = ?, sidebar_expanded = ?, user_name = ?, language = ?,
            preferred_ide = ?, minimize_on_startup = ?, autostart = ?,
            acme_email = ?
         WHERE id = 1",
    )
    .bind(merged.onboarding_completed)
    .bind(&merged.php_default_version)
    .bind(merged.theme)
    .bind(merged.dev_mode)
    .bind(merged.sidebar_expanded)
    .bind(&merged.user_name)
    .bind(&merged.language)
    .bind(&merged.preferred_ide)
    .bind(merged.minimize_on_startup)
    .bind(merged.autostart)
    .bind(&merged.acme_email)
    .execute(pool)
    .await?;
    Ok(merged)
}

/// Gets the configured ACME (Let's Encrypt) email, if any.
pub async fn get_acme_email(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT acme_email FROM settings WHERE id = 1")
            .fetch_one(pool)
            .await?,
    )
}

/// Gets the current dev mode from settings.
pub async fn get_dev_mode(pool: &SqlitePool) -> Result<DevMode> {
    Ok(
        sqlx::query_scalar("SELECT dev_mode FROM settings WHERE id = 1")
            .fetch_one(pool)
            .await?,
    )
}

/// Updates only the dev mode setting.
pub async fn update_dev_mode(pool: &SqlitePool, mode: DevMode) -> Result<()> {
    sqlx::query("UPDATE settings SET dev_mode = ? WHERE id = 1")
        .bind(mode)
        .execute(pool)
        .await?;
    Ok(())
}

/// Marks PKI setup as completed.
pub async fn set_pki_completed(pool: &SqlitePool) -> Result<()> {
    sqlx::query("UPDATE settings SET pki_completed = 1 WHERE id = 1")
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the personal blob version counter.
pub async fn get_personal_blob_version(pool: &SqlitePool) -> Result<u64> {
    let v: i64 = sqlx::query_scalar("SELECT personal_blob_version FROM settings WHERE id = 1")
        .fetch_one(pool)
        .await?;
    Ok(v as u64)
}

/// Sets the personal blob version counter.
pub async fn set_personal_blob_version(pool: &SqlitePool, version: u64) -> Result<()> {
    sqlx::query("UPDATE settings SET personal_blob_version = ? WHERE id = 1")
        .bind(version as i64)
        .execute(pool)
        .await?;
    Ok(())
}

/// Gets the app version that last extracted bundled binaries.
pub async fn get_extracted_app_version(pool: &SqlitePool) -> Result<String> {
    Ok(
        sqlx::query_scalar("SELECT extracted_app_version FROM settings WHERE id = 1")
            .fetch_one(pool)
            .await?,
    )
}

/// Sets the app version that extracted bundled binaries.
pub async fn set_extracted_app_version(pool: &SqlitePool, version: &str) -> Result<()> {
    sqlx::query("UPDATE settings SET extracted_app_version = ? WHERE id = 1")
        .bind(version)
        .execute(pool)
        .await?;
    Ok(())
}
