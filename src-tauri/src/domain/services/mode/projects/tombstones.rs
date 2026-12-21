use super::*;

/// The deletion tombstone of `slug`: written at every project deletion,
/// whatever the active mode, and consumed by the next Container sweep. A
/// first deposit can land remote Quadlets and lose the Machine before ANY
/// host reference copy is written; once the row is gone, possibly while
/// Native mode was active, only this durable identity can make that
/// residue discoverable (review of PR #63). The `.tombstone` extension
/// keeps it out of every Unit-file scan.
fn tombstone_file_name(slug: &str) -> String {
    format!("fadogen-{slug}.tombstone")
}

/// Serializes every tombstone read-modify-write: a deletion appending a
/// reused slug's new identity can otherwise interleave with the sweep's
/// consumption, whose stale snapshot would then overwrite, and lose, the
/// freshly appended key, the residue's only durable identity (review of
/// PR #63). Both critical sections are fully synchronous, so a plain mutex
/// is never held across an await.
static TOMBSTONE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Records a deleted project's identity for the next Container sweep. A
/// tombstone already standing for the slug is MERGED, never overwritten: a
/// reused hostname deleted again must not erase the first deletion's
/// identity, whose keyed volume Quadlets would then stay undiscoverable
/// forever, one identity per line (review of PR #63).
pub fn write_deletion_tombstone(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> std::io::Result<()> {
    if !catalog::valid_project_slug(slug) || !catalog::valid_volume_key(volume_key) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid project deletion identity",
        ));
    }
    let _guard = TOMBSTONE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(reference_dir)?;
    let path = reference_dir.join(tombstone_file_name(slug));
    let mut keys: Vec<String> = match std::fs::read_to_string(&path) {
        Ok(existing) => existing
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e),
    };
    if !keys.iter().any(|key| key == volume_key) {
        keys.push(volume_key.to_string());
    }
    // Atomic: a truncate-then-write could lose every pending identity if
    // the process dies in between, the token is those identities' only
    // durable trace (review of PR #63).
    crate::domain::services::mode::units::write_atomically(&path, &keys.join("\n"))
}

/// The pending deletion tombstones: (slug, volume key), shell-safe only.
pub(super) fn deletion_tombstones(reference_dir: &Path) -> Result<Vec<(String, String)>> {
    let entries = match std::fs::read_dir(reference_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            )));
        }
    };
    let mut tombstones = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| {
            ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            ))
        })?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let Some(slug) = name
            .strip_prefix("fadogen-")
            .and_then(|rest| rest.strip_suffix(".tombstone"))
        else {
            continue;
        };
        // A tombstone that cannot be read, or whose identity is malformed
        //, may be the only evidence of another identity's remote residue:
        // the sweep fails closed instead of silently reporting a clean run
        // the per-project guard would then trust (review of PR #63).
        let content = std::fs::read_to_string(entry.path())
            .map_err(|e| ServiceError::InitFailed(format!("unreadable tombstone {name}: {e}")))?;
        let keys: Vec<&str> = content
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        if !is_shell_safe_stem(slug)
            || keys.is_empty()
            || keys
                .iter()
                .any(|key| !key.chars().all(|c| c.is_ascii_alphanumeric()))
        {
            return Err(ServiceError::InitFailed(format!(
                "malformed tombstone {name}"
            )));
        }
        for key in keys {
            tombstones.push((slug.to_string(), key.to_string()));
        }
    }
    tombstones.sort();
    Ok(tombstones)
}

/// Whether a deletion tombstone stands under `slug` with ANOTHER identity:
/// a deleted project's residue may exist only remotely, no host reference
/// family for [`foreign_identity_copy`] to see, and a per-project deposit
/// over that slug must run the sweep first, so the tombstone pass reclaims
/// the old family before the new one lands (review of PR #63).
pub fn has_differing_tombstone(reference_dir: &Path, slug: &str, volume_key: &str) -> bool {
    match std::fs::read_to_string(reference_dir.join(tombstone_file_name(slug))) {
        Ok(key) => key.trim() != volume_key,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        // An unreadable tombstone may be the ONLY remaining evidence that
        // the remote workload belongs to another identity: failing open
        // would deposit over the possibly running ghost. Conservatively
        // differing, the guard then runs the sweep, whose own reads
        // surface the real story (review of PR #63).
        Err(_) => true,
    }
}

/// Consumes ONE identity from a slug's tombstone, removing the file once
/// no identity remains. Fallible: a token that cannot be consumed would
/// repeat the blind removal at every later sweep and recreate the banner
/// whenever the Machine is unavailable, the sweep must not report a
/// completed run over it (review of PR #63).
pub(super) fn clear_deletion_tombstone_key(
    reference_dir: &Path,
    slug: &str,
    volume_key: &str,
) -> Result<()> {
    let _guard = TOMBSTONE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let path = reference_dir.join(tombstone_file_name(slug));
    let io_err = |e: std::io::Error| {
        ServiceError::InitFailed(format!(
            "the tombstone of {slug} could not be consumed: {e}"
        ))
    };
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io_err(e)),
    };
    let remaining: Vec<&str> = content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != volume_key)
        .collect();
    if remaining.is_empty() {
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    } else {
        // Atomic for the same reason as the merging write: the remaining
        // identities must never be lost to a truncated rewrite (review of
        // PR #63).
        crate::domain::services::mode::units::write_atomically(&path, &remaining.join("\n"))
            .map_err(io_err)
    }
}
