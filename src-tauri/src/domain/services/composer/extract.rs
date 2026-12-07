//! Composer extraction module.
//!
//! Installs the bundled composer.phar when it is newer than the installed one.

use std::path::Path;

use log::info;
use sqlx::SqlitePool;

use super::repository as composer_repo;
use crate::domain::services::error::Result;
use crate::infra::paths;

/// Installs the bundled composer.phar unless the installed one is at least as
/// recent, then records the version in place. The versions come from the
/// phars themselves, not from the app version: `setup:binaries` refreshes the
/// resource of a development build whose version never moves, and an update
/// of the app leaves alone a Composer the user already updated past the
/// bundled one.
pub async fn ensure_bundled_composer_extracted(pool: &SqlitePool) -> Result<()> {
    let phar_path = paths::composer_phar_path()?;
    let source_path = paths::resolve_resource("resources/composer.phar")?;

    let installed = phar_version(&phar_path);
    let mut current = installed.clone();
    if needs_bundled(installed.as_deref(), phar_version(&source_path).as_deref()) {
        info!("[Composer] Installing the bundled Composer...");
        tokio::fs::create_dir_all(paths::bin_dir()?).await?;
        tokio::fs::copy(&source_path, &phar_path).await?;
        current = phar_version(&phar_path);
        info!(
            "[Composer] Composer {} installed",
            current.as_deref().unwrap_or("unknown")
        );
    }

    let current = current.unwrap_or_else(|| "unknown".to_string());
    if composer_repo::get_installed_composer_version(pool)
        .await?
        .as_deref()
        != Some(current.as_str())
    {
        composer_repo::set_composer_version(pool, &current).await?;
    }
    Ok(())
}

/// Whether the bundled phar replaces the installed one: when nothing is
/// installed, or when the bundled one is newer. A version that cannot be
/// ordered, a snapshot build's commit hash for one, is a Composer the user
/// chose and is kept, and an unreadable resource never replaces anything.
fn needs_bundled(installed: Option<&str>, bundled: Option<&str>) -> bool {
    let Some(installed) = installed else {
        return true;
    };
    match (
        ComposerVersion::parse(installed),
        bundled.and_then(ComposerVersion::parse),
    ) {
        (Some(installed), Some(bundled)) => installed < bundled,
        _ => false,
    }
}

/// A Composer release, `X.Y.Z` or a preview of it such as `X.Y.Z-RC1`,
/// ordered as Composer orders them: alpha, then beta, then RC, then the
/// release itself.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct ComposerVersion {
    release: [u64; 3],
    stage: Stage,
    preview: u64,
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Stage {
    Alpha,
    Beta,
    Rc,
    Stable,
}

impl ComposerVersion {
    fn parse(version: &str) -> Option<Self> {
        let (release, suffix) = match version.split_once('-') {
            Some((release, suffix)) => (release, Some(suffix)),
            None => (version, None),
        };
        let mut parts = release.split('.').map(number);
        let release = [parts.next()??, parts.next()??, parts.next()??];
        if parts.next().is_some() {
            return None;
        }
        let (stage, preview) = match suffix {
            None => (Stage::Stable, 0),
            Some(suffix) => {
                let lower = suffix.to_ascii_lowercase();
                let (stage, rest) = [
                    ("alpha", Stage::Alpha),
                    ("beta", Stage::Beta),
                    ("rc", Stage::Rc),
                ]
                .into_iter()
                .find_map(|(name, stage)| lower.strip_prefix(name).map(|rest| (stage, rest)))?;
                let preview = if rest.is_empty() { 0 } else { number(rest)? };
                (stage, preview)
            }
        };
        Some(Self {
            release,
            stage,
            preview,
        })
    }
}

fn number(part: &str) -> Option<u64> {
    (!part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
        .then(|| part.parse().ok())
        .flatten()
}

/// The version a phar declares, `None` when the file is missing or declares
/// none.
///
/// Composer's phar stores its entries uncompressed, so the source of
/// `src/Composer/Composer.php`, which holds `const VERSION = '...'`, is
/// present as plain text in the file. Since the marker is pure ASCII, the
/// raw bytes are searched without UTF-8 conversion.
fn phar_version(phar_path: &Path) -> Option<String> {
    let bytes = std::fs::read(phar_path).ok()?;

    let marker = b"const VERSION = '";
    let pos = bytes.windows(marker.len()).position(|w| w == marker)?;
    let start = pos + marker.len();
    let end = start + bytes[start..].iter().position(|&b| b == b'\'')?;
    let version = std::str::from_utf8(&bytes[start..end]).ok()?;
    (!version.is_empty()).then(|| version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_bundled_composer_replaces_the_installed_one() {
        assert!(needs_bundled(Some("2.8.12"), Some("2.9.0")));
        assert!(needs_bundled(Some("2.9.9"), Some("2.10.0")));
        assert!(needs_bundled(Some("2.9.0-RC2"), Some("2.9.0")));
    }

    #[test]
    fn a_composer_updated_past_the_bundled_one_is_kept() {
        assert!(!needs_bundled(Some("2.9.1"), Some("2.9.0")));
        assert!(!needs_bundled(Some("2.9.0"), Some("2.9.0")));
    }

    #[test]
    fn a_preview_composer_the_user_installed_is_kept() {
        // `composer self-update --preview` installs such a release.
        assert!(!needs_bundled(Some("2.10.0-RC1"), Some("2.9.0")));
        assert!(!needs_bundled(Some("2.10.0-alpha1"), Some("2.9.8")));
        // A snapshot build declares its commit, which orders against nothing.
        assert!(!needs_bundled(
            Some("6b7f1ad6d6c8f8e1d0e0f2bd77b0d1a9c4c6e5f3"),
            Some("2.9.0")
        ));
    }

    #[test]
    fn a_missing_install_takes_the_bundled_one() {
        assert!(needs_bundled(None, Some("2.9.0")));
        assert!(needs_bundled(None, None));
    }

    #[test]
    fn an_unreadable_resource_never_replaces_a_working_composer() {
        assert!(!needs_bundled(Some("2.9.0"), None));
        assert!(!needs_bundled(Some("2.9.0"), Some("@package_version@")));
    }

    #[test]
    fn previews_order_before_their_release() {
        let order = [
            "2.9.0-alpha1",
            "2.9.0-alpha2",
            "2.9.0-beta1",
            "2.9.0-RC1",
            "2.9.0-RC2",
            "2.9.0",
            "2.9.1",
            "2.10.0-RC1",
        ]
        .map(|version| ComposerVersion::parse(version).expect(version));
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
        for unordered in ["2.9", "2.9.0.1", "2.9.0-dev", "2.9.0-RCx", "v2.9.0", ""] {
            assert_eq!(ComposerVersion::parse(unordered), None, "{unordered}");
        }
    }

    #[test]
    fn the_version_is_read_from_the_phar_bytes() {
        let temp = tempfile::tempdir().unwrap();
        let phar = temp.path().join("composer.phar");
        std::fs::write(
            &phar,
            b"<?php\x00class Composer { const VERSION = '2.9.3'; }",
        )
        .unwrap();

        assert_eq!(phar_version(&phar).as_deref(), Some("2.9.3"));
        assert_eq!(phar_version(&temp.path().join("missing.phar")), None);

        std::fs::write(
            &phar,
            b"<?php\x00class Composer { const VERSION = '2.10.0-RC1'; }",
        )
        .unwrap();
        assert_eq!(phar_version(&phar).as_deref(), Some("2.10.0-RC1"));
    }
}
