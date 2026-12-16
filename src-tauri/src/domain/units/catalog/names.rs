use super::member_volume_keys;

/// File name of the reference copy of a project's cache member.
pub fn project_cache_file_name(slug: &str) -> String {
    format!("{}.container", project_cache_container_name(slug))
}

/// Name of a project's cache member container, which is also the unit the
/// Quadlet generator derives from its file.
pub fn project_cache_container_name(slug: &str) -> String {
    format!("{}-cache", project_pod_unit_name(slug))
}

/// File name of the reference copy of a project's database member.
pub fn project_database_file_name(slug: &str) -> String {
    format!("{}.container", project_database_container_name(slug))
}

/// Name of a project's database member container, which is also the unit
/// the Quadlet generator derives from its file.
pub fn project_database_container_name(slug: &str) -> String {
    format!("{}-db", project_pod_unit_name(slug))
}

pub(crate) fn valid_project_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Asserts that a project slug is shell-safe: lowercase alphanumeric plus
/// hyphens, never empty. Always on, release builds included: the only slug
/// producer is `caddy::sanitize_hostname`, so a violation is a programming
/// error upstream, and the names reach remote shell command lines.
pub(super) fn assert_shell_safe_slug(slug: &str) {
    assert!(
        valid_project_slug(slug),
        "project slug {slug:?} is not shell-safe ([a-z0-9-] only)"
    );
}

/// Unit name of a project's pod; the member names derive from it so the
/// `Pod=` reference and the pod file can never drift apart.
pub(super) fn project_pod_unit_name(slug: &str) -> String {
    format!("fadogen-{slug}")
}

/// File name of a project's deposited pod Quadlet, for reading the desired
/// state back from its host reference copy (ADR 0017) without building the
/// full spec.
pub fn project_pod_file_name(slug: &str) -> String {
    format!("{}.pod", project_pod_unit_name(slug))
}

/// The member-container roles the catalog emits between the slug and the
/// `.container` extension (`fadogen-<slug>-<role>.container`), in the order
/// [`project_units`] deposits them, which is the order the project's own
/// panel reads them in.
pub const MEMBER_CONTAINER_ROLES: &[&str] = &["php", "db", "cache", "typesense", "garage"];

/// Whether `file_name` is a Unit file (or applied marker) this catalog and
/// the mode layer could have produced for `slug`. Attribution by shape, not
/// by prefix length: `fadogen-app-php.container` is the living `app` project's
/// PHP member, never a file of a deleted `app-php` project, a `.pod` (and
/// the `.applied` marker) carries the bare slug, a `.container` a known
/// member role, a `.volume` a bare volume key and a known engine (review of
/// PR #63).
/// Every Unit file name this catalog can have emitted for `slug` with
/// `volume_key`: the blind-removal set for a deleted project whose deposit
/// left NO host reference at all, a boundary failure during the first
/// deposit's reload can strand remote Quadlets with zero host files, and
/// once the row is gone only the identity the deletion still knows can
/// make that residue discoverable (review of PR #63).
pub fn project_unit_file_names(slug: &str, volume_key: &str) -> Vec<String> {
    let mut names = vec![format!("fadogen-{slug}.pod")];
    for role in MEMBER_CONTAINER_ROLES {
        names.push(format!("fadogen-{slug}-{role}.container"));
    }
    for engine in member_volume_keys() {
        names.push(format!("fadogen-{slug}-{volume_key}-{engine}-data.volume"));
    }
    names
}

/// The project slug a reference-directory file name claims through one of
/// the catalog's emitted shapes, if any: the inverse of
/// [`file_belongs_to_project`], for the orphan scan that must discover a
/// slug from ANY residue, a partial deposit can leave member copies behind
/// with no `.pod` copy at all, and a scan keyed on `.pod` files alone would
/// never reclaim them (review of PR #63).
pub fn project_slug_of_file(file_name: &str) -> Option<&str> {
    let rest = file_name.strip_prefix("fadogen-")?;
    if let Some(slug) = rest
        .strip_suffix(".pod")
        .or_else(|| rest.strip_suffix(".applied"))
        .or_else(|| rest.strip_suffix(".stop-pending"))
    {
        return (!slug.is_empty()).then_some(slug);
    }
    if let Some(stem) = rest.strip_suffix(".container") {
        return MEMBER_CONTAINER_ROLES.iter().find_map(|role| {
            stem.strip_suffix(role)
                .and_then(|s| s.strip_suffix('-'))
                .filter(|slug| !slug.is_empty())
        });
    }
    if let Some(identity) = rest.strip_suffix("-data.volume") {
        return member_volume_keys().iter().find_map(|engine| {
            identity
                .strip_suffix(engine.as_str())
                .and_then(|s| s.strip_suffix('-'))
                .and_then(|s| s.rsplit_once('-'))
                .filter(|(slug, key)| {
                    !slug.is_empty()
                        && !key.is_empty()
                        && key.chars().all(|c| c.is_ascii_alphanumeric())
                })
                .map(|(slug, _)| slug)
        });
    }
    None
}

pub fn file_belongs_to_project(slug: &str, file_name: &str) -> bool {
    let Some(rest) = file_name
        .strip_prefix("fadogen-")
        .and_then(|rest| rest.strip_prefix(slug))
    else {
        return false;
    };
    match rest {
        ".pod" | ".applied" | ".stop-pending" => true,
        _ => {
            let Some(tail) = rest.strip_prefix('-') else {
                return false;
            };
            if let Some(role) = tail.strip_suffix(".container") {
                return MEMBER_CONTAINER_ROLES.contains(&role);
            }
            if let Some(identity) = tail.strip_suffix("-data.volume") {
                // `<volume_key>-<engine>`: the key is bare alphanumeric
                // (see `volume_key`), the engine one this catalog pins.
                return identity.split_once('-').is_some_and(|(key, engine)| {
                    !key.is_empty()
                        && key.chars().all(|c| c.is_ascii_alphanumeric())
                        && member_volume_keys().iter().any(|pinned| pinned == engine)
                });
            }
            false
        }
    }
}

/// File name of the reference copy of a project's Typesense member.
pub fn project_typesense_file_name(slug: &str) -> String {
    format!("{}.container", project_typesense_container_name(slug))
}

/// Name of a project's Typesense member container.
pub fn project_typesense_container_name(slug: &str) -> String {
    format!("{}-typesense", project_pod_unit_name(slug))
}

/// File name of the reference copy of a project's Garage member.
pub fn project_garage_file_name(slug: &str) -> String {
    format!("{}.container", project_garage_container_name(slug))
}

/// Name of a project's PHP member container, the one a terminal in the
/// project runs its PHP in.
pub fn project_php_container_name(slug: &str) -> String {
    format!("{}-php", project_pod_unit_name(slug))
}

/// Name of a project's Garage member container.
pub fn project_garage_container_name(slug: &str) -> String {
    format!("{}-garage", project_pod_unit_name(slug))
}
