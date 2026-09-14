//! Settings repository - database operations.

use sqlx::SqlitePool;

use crate::infra::error::Result;

use super::model::{DevMode, Settings, SettingsUpdate};

/// Gets all settings from the database.
pub async fn get_settings(pool: &SqlitePool) -> Result<Settings> {
    Ok(sqlx::query_as(
        "SELECT onboarding_completed, php_default_version, theme, dev_mode,
                sidebar_expanded, user_name, language, preferred_ide,
                minimize_on_startup, autostart, pki_completed, acme_email,
                mode_data_notice_acknowledged
         FROM settings WHERE id = 1",
    )
    .fetch_one(pool)
    .await?)
}

/// Updates settings with partial data and returns the updated settings.
///
/// `dev_mode` and `php_default_version` are deliberately absent from both
/// [`SettingsUpdate`] and this statement: they are owned by their
/// orchestrators (`switch_dev_mode`, and the PHP default command through
/// `services::php::repository`), which sequence service stops, pending tokens,
/// the shell marker and the project pins around the write. Writing them back
/// here would also clobber a concurrent orchestrated change with the value
/// read at the top of this function.
pub async fn update_settings(pool: &SqlitePool, updates: SettingsUpdate) -> Result<Settings> {
    let merged = get_settings(pool).await?.merge(updates);
    sqlx::query(
        "UPDATE settings SET
            onboarding_completed = ?, theme = ?,
            sidebar_expanded = ?, user_name = ?, language = ?,
            preferred_ide = ?, minimize_on_startup = ?, autostart = ?,
            acme_email = ?, mode_data_notice_acknowledged = ?
         WHERE id = 1",
    )
    .bind(merged.onboarding_completed)
    .bind(merged.theme)
    .bind(merged.sidebar_expanded)
    .bind(&merged.user_name)
    .bind(&merged.language)
    .bind(&merged.preferred_ide)
    .bind(merged.minimize_on_startup)
    .bind(merged.autostart)
    .bind(&merged.acme_email)
    .bind(merged.mode_data_notice_acknowledged)
    .execute(pool)
    .await?;
    // Re-read rather than return `merged`: the two orchestrated fields it
    // carries were observed before the write and may have moved since.
    get_settings(pool).await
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

/// Gets the last sequence this device signed into a team blob announcement.
pub async fn get_announcement_sequence(pool: &SqlitePool) -> Result<u64> {
    let sequence: i64 =
        sqlx::query_scalar("SELECT announcement_sequence FROM settings WHERE id = 1")
            .fetch_one(pool)
            .await?;
    Ok(sequence as u64)
}

/// Records the last sequence this device signed into a team blob announcement, never below
/// the one recorded already: a draw stopped during its write may still land after a later
/// draw, and must not bring back a sequence that draw handed out.
pub async fn set_announcement_sequence(pool: &SqlitePool, sequence: u64) -> Result<()> {
    sqlx::query(
        "UPDATE settings SET announcement_sequence = MAX(announcement_sequence, ?) WHERE id = 1",
    )
    .bind(sequence as i64)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A migrated SQLite database in a temp dir, with the settings singleton
    /// row the migrations insert.
    async fn test_pool() -> (tempfile::TempDir, SqlitePool) {
        let dir = tempfile::tempdir().expect("temp dir");
        let url = format!(
            "sqlite:{}?mode=rwc",
            dir.path().join("fadogen.sqlite").display()
        );
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(2)
            .connect(&url)
            .await
            .expect("connect temp sqlite");
        sqlx::migrate!().run(&pool).await.expect("run migrations");
        (dir, pool)
    }

    #[tokio::test]
    async fn a_recorded_announcement_sequence_never_goes_back() {
        let pool = crate::domain::servers::deployment::shared_tests::pool().await;
        set_announcement_sequence(&pool, 10).await.unwrap();
        // A draw whose write lands after a later draw's leaves the later sequence recorded.
        set_announcement_sequence(&pool, 7).await.unwrap();
        assert_eq!(get_announcement_sequence(&pool).await.unwrap(), 10);
    }

    #[tokio::test]
    async fn mode_data_notice_acknowledgement_is_persisted() {
        // The first-switch data notice (ADR 0016) shows once: the UI reads
        // the flag before switching to Container mode and sets it when the
        // developer acknowledges that each mode owns its data.
        let (_dir, pool) = test_pool().await;
        assert!(
            !get_settings(&pool)
                .await
                .unwrap()
                .mode_data_notice_acknowledged
        );

        let updated = update_settings(
            &pool,
            SettingsUpdate {
                mode_data_notice_acknowledged: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();

        assert!(updated.mode_data_notice_acknowledged);
        assert!(
            get_settings(&pool)
                .await
                .unwrap()
                .mode_data_notice_acknowledged
        );
    }
}
