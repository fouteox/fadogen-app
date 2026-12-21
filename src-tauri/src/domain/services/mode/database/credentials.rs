use super::*;
/// The credential this member's volume was bootstrapped with, WITHOUT
/// creating one: `None` says no member of that engine and major ever ran
/// here. The readers that only address an existing server need this,
/// minting a fresh value would hand them a credential no server knows.
pub fn recorded_administrator_password(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
) -> Result<Option<String>> {
    let path = state_path(reference_dir, slug, volume_key, engine, major, "credential");
    read_credential(&path)
}

fn read_credential(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(value) if value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Ok(Some(value))
        }
        Ok(_) => Err(ServiceError::InitFailed(
            "invalid database administrator credential".into(),
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// The credential survives engine switches and removal of the Unit family,
/// like the volume itself. Atomic publication prevents a partial credential
/// becoming the next bootstrap value after an interrupted host write.
pub fn administrator_password(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
    engine: DatabaseEngine,
    major: &str,
) -> Result<String> {
    let path = state_path(reference_dir, slug, volume_key, engine, major, "credential");
    if let Some(value) = read_credential(&path)? {
        // A concurrent publisher may not have synced the directory yet.
        #[cfg(unix)]
        std::fs::File::open(state_directory(reference_dir))?.sync_all()?;
        return Ok(value);
    }
    let directory = &state_directory(reference_dir);
    private_directory(directory)?;
    let mut file = tempfile::NamedTempFile::new_in(directory)?;
    let value = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    file.write_all(value.as_bytes())?;
    file.as_file().sync_all()?;
    match file.persist_noclobber(&path) {
        Ok(_) => {
            #[cfg(unix)]
            std::fs::File::open(directory)?.sync_all()?;
            Ok(value)
        }
        Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {
            administrator_password(reference_dir, slug, volume_key, engine, major)
        }
        Err(e) => Err(e.error.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reading_an_absent_credential_creates_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let recorded =
            recorded_administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8")
                .unwrap();
        assert_eq!(recorded, None);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn damaged_credentials_are_never_replaced_or_returned() {
        let dir = tempfile::tempdir().unwrap();
        let engine = DatabaseEngine::MySql;
        let provision = || administrator_password(dir.path(), "app", "a123", engine, "8");
        let read = || recorded_administrator_password(dir.path(), "app", "a123", engine, "8");
        let published = provision().unwrap();
        assert_eq!(read().unwrap(), Some(published));
        let path = state_path(dir.path(), "app", "a123", engine, "8", "credential");
        for invalid in ["a".repeat(63), "g".repeat(64)] {
            std::fs::write(&path, &invalid).unwrap();
            assert!(matches!(read(), Err(ServiceError::InitFailed(_))));
            assert!(matches!(provision(), Err(ServiceError::InitFailed(_))));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
        }
    }
    #[test]
    fn administrator_survives_engine_switches_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let a =
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8").unwrap();
        let b = administrator_password(dir.path(), "app", "a123", DatabaseEngine::PostgreSql, "17")
            .unwrap();
        assert_ne!(a, b);
        assert_eq!(
            a,
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "8").unwrap()
        );
        // The credential is scoped to the volume, and the volume is keyed by
        // major too: another major is another data directory (ADR 0025).
        assert_ne!(
            a,
            administrator_password(dir.path(), "app", "a123", DatabaseEngine::MySql, "9").unwrap()
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = state_path(
                dir.path(),
                "app",
                "a123",
                DatabaseEngine::MySql,
                "8",
                "credential",
            );
            assert_eq!(
                std::fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }
}
