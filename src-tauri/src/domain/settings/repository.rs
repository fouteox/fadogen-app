//! Settings repository - database operations.

use sqlx::SqlitePool;

use crate::domain::projects::model::DevMode;
use crate::infra::error::Result;

use super::model::{Settings, SettingsUpdate};

/// Gets all settings from the database.
pub async fn get_settings(pool: &SqlitePool) -> Result<Settings> {
    Ok(sqlx::query_as(
        "SELECT onboarding_completed, php_default_version, theme, last_project_mode,
                user_name, language, preferred_ide,
                minimize_on_startup, autostart, pki_completed, acme_email,
                mode_data_notice_acknowledged
         FROM settings WHERE id = 1",
    )
    .fetch_one(pool)
    .await?)
}

/// Updates settings with partial data and returns the updated settings.
///
/// `last_project_mode` and `php_default_version` are deliberately absent
/// from both [`SettingsUpdate`] and this statement: they are owned by their
/// orchestrators (the creation command, and the PHP default command through
/// `services::php::repository`), which sequence the shell marker and the
/// project pins around the write. Writing them back here would also clobber
/// a concurrent orchestrated change with the value read at the top of this
/// function.
pub async fn update_settings(pool: &SqlitePool, updates: SettingsUpdate) -> Result<Settings> {
    let merged = get_settings(pool).await?.merge(updates);
    sqlx::query(
        "UPDATE settings SET
            onboarding_completed = ?, theme = ?, user_name = ?, language = ?,
            preferred_ide = ?, minimize_on_startup = ?, autostart = ?,
            acme_email = ?, mode_data_notice_acknowledged = ?
         WHERE id = 1",
    )
    .bind(merged.onboarding_completed)
    .bind(merged.theme)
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

/// Gets the uncovered login shell the user said they configured by hand.
pub async fn get_dismissed_uncovered_shell(pool: &SqlitePool) -> Result<Option<String>> {
    Ok(
        sqlx::query_scalar("SELECT dismissed_uncovered_shell FROM settings WHERE id = 1")
            .fetch_one(pool)
            .await?,
    )
}

/// Records that the user configured the uncovered login shell `shell` by
/// hand, replacing the shell recorded before.
pub async fn set_dismissed_uncovered_shell(pool: &SqlitePool, shell: &str) -> Result<()> {
    sqlx::query("UPDATE settings SET dismissed_uncovered_shell = ? WHERE id = 1")
        .bind(shell)
        .execute(pool)
        .await?;
    Ok(())
}

/// Records the mode a creation chose, so the next form opens on it.
pub async fn set_last_project_mode(pool: &SqlitePool, mode: DevMode) -> Result<()> {
    sqlx::query("UPDATE settings SET last_project_mode = ? WHERE id = 1")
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
    u64::try_from(v).map_err(|error| sqlx::Error::Decode(error.into()).into())
}

/// SQLite stores versions as signed integers. Reject exhaustion before mutation.
pub fn next_personal_version(current: u64) -> Result<u64> {
    if current >= i64::MAX as u64 {
        return Err(sqlx::Error::Protocol("Personal blob version exhausted".into()).into());
    }
    Ok(current + 1)
}

/// Sets the personal blob version counter.
pub async fn set_personal_blob_version<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    version: u64,
) -> Result<()> {
    sqlx::query("UPDATE settings SET personal_blob_version = ? WHERE id = 1")
        .bind(i64::try_from(version).map_err(|error| sqlx::Error::Encode(error.into()))?)
        .execute(executor)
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

    #[sqlx::test]
    async fn personal_versions_never_wrap_or_overwrite_a_valid_counter(
        pool: SqlitePool,
    ) -> Result<()> {
        let max = i64::MAX as u64;
        assert_eq!(next_personal_version(max - 1)?, max);
        assert!(next_personal_version(max).is_err());
        assert!(next_personal_version(u64::MAX).is_err());
        set_personal_blob_version(&pool, max).await?;
        assert!(set_personal_blob_version(&pool, max + 1).await.is_err());
        assert_eq!(get_personal_blob_version(&pool).await?, max);
        Ok(())
    }

    #[sqlx::test]
    async fn a_recorded_announcement_sequence_never_goes_back(pool: SqlitePool) {
        set_announcement_sequence(&pool, 10).await.unwrap();
        // A draw whose write lands after a later draw's leaves the later sequence recorded.
        set_announcement_sequence(&pool, 7).await.unwrap();
        assert_eq!(get_announcement_sequence(&pool).await.unwrap(), 10);
    }

    #[sqlx::test]
    async fn the_dismissed_uncovered_shell_is_the_last_one_recorded(pool: SqlitePool) {
        assert_eq!(get_dismissed_uncovered_shell(&pool).await.unwrap(), None);

        set_dismissed_uncovered_shell(&pool, "tcsh").await.unwrap();
        set_dismissed_uncovered_shell(&pool, "elvish")
            .await
            .unwrap();

        assert_eq!(
            get_dismissed_uncovered_shell(&pool)
                .await
                .unwrap()
                .as_deref(),
            Some("elvish")
        );
    }

    #[sqlx::test]
    async fn mode_data_notice_acknowledgement_is_persisted(pool: SqlitePool) {
        // The data notice (ADR 0025) opens once per project; this flag is
        // the "never show it again" the dialog offers, which silences it
        // for every project at once.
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

    #[sqlx::test]
    async fn the_last_creation_mode_is_persisted_for_the_next_form(pool: SqlitePool) {
        // The creation form preselects the mode the last creation chose
        // (ADR 0025); nothing else reads this setting.
        assert_eq!(
            get_settings(&pool).await.unwrap().last_project_mode,
            DevMode::Native
        );
        set_last_project_mode(&pool, DevMode::Container)
            .await
            .unwrap();
        assert_eq!(
            get_settings(&pool).await.unwrap().last_project_mode,
            DevMode::Container
        );
    }
}
