use super::*;

/// The deposited files of projects that no longer exist: a deleted project
/// keeps its pod running, holding its published port and coming back at
/// every Machine boot, and its ghost reference copy would hand its desired
/// state to a future project reusing the slug (ADR 0017). The orphan slugs
/// derive from the reference `.pod` stems, a deleted project's volume_key
/// is no longer in the database, and every file is attributed by the
/// shapes the catalog emits ([`catalog::file_belongs_to_project`]): a plain
/// prefix match would swallow the files of a living `app-db` under a
/// deleted `app` (review of PR #59), and a longest-slug rule would swallow
/// the living `app` project's `fadogen-app-php.container` under a deleted
/// `app-php` (review of PR #63).
///
/// `living` maps each living slug to its volume key, and the deposited
/// `.pod`'s `# FadogenProject=` line arbitrates a reused slug: a living slug
/// whose deposited pod records ANOTHER identity holds a deleted project's
/// ghost family, pod, containers, marker, and the volumes whose file name
/// carries a foreign key, which is removed so the living project can
/// deposit its own files (review of PR #63). A file the living identity
/// actually owns is never removed. Only Unit files and markers are listed:
/// the named volumes in the Machine survive their project, the purge stays
/// an explicit gesture.
pub fn orphan_project_units(
    reference_dir: &Path,
    living: &std::collections::HashMap<String, String>,
) -> Result<OrphanUnits> {
    let mut files: Vec<String> = Vec::new();
    match std::fs::read_dir(reference_dir) {
        Ok(entries) => {
            for entry in entries {
                let entry = entry.map_err(|e| {
                    ServiceError::InitFailed(format!(
                        "unreadable reference dir {}: {e}",
                        reference_dir.display()
                    ))
                })?;
                // A reference copy is a file: the directories beside them,
                // the copy-due tokens and the database receipts, hold
                // nothing this scan classifies.
                if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                if let Some(name) = entry.file_name().to_str() {
                    files.push(name.to_string());
                }
            }
        }
        // No reference dir: nothing was ever deposited.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(OrphanUnits {
                units: Vec::new(),
                markers: Vec::new(),
            });
        }
        Err(e) => {
            return Err(ServiceError::InitFailed(format!(
                "unreadable reference dir {}: {e}",
                reference_dir.display()
            )));
        }
    }

    // Every catalog-shaped file names a slug, not only the `.pod` copies:
    // a partial deposit can leave member copies behind with no pod file at
    // all, and a scan keyed on pods alone would report a clean sweep while
    // those members survive in the Machine and the reference dir for good
    // (review of PR #63). The orphans are the slugs no living project
    // claims, sorted for a deterministic attribution.
    let mut orphan_slugs: Vec<String> = files
        .iter()
        .filter_map(|name| catalog::project_slug_of_file(name))
        .filter(|slug| is_shell_safe_stem(slug) && !living.contains_key(*slug))
        .map(str::to_string)
        .collect();
    orphan_slugs.sort();
    orphan_slugs.dedup();

    // The living slugs whose deposited `.pod` records another identity: a
    // deleted project's ghost still holding a reused slug. Its whole file
    // family is reclaimed below. An unreadable copy aborts the sweep
    // instead, classifying it either way guesses: non-ghost would let the
    // sweep report success and a switch then adopt an unremoved ghost
    // under the living identity, ghost would tear down what may be the
    // living project's own pod (review of PR #63).
    let mut ghost_living: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (slug, key) in living {
        let path = reference_dir.join(catalog::project_pod_file_name(slug));
        let pod_file = catalog::project_pod_file_name(slug);
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                if recorded_identity(&content) != Some(key.as_str()) {
                    ghost_living.insert(slug.as_str());
                }
            }
            // No pod copy: a family without its identity bearer cannot
            // prove its owner, reclaimed conservatively, a living
            // project's own partial residue is redeposited whole by its
            // next rollout anyway (review of PR #63).
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if files
                    .iter()
                    .any(|f| f != &pod_file && catalog::file_belongs_to_project(slug, f))
                {
                    ghost_living.insert(slug.as_str());
                }
            }
            Err(e) => {
                return Err(ServiceError::InitFailed(format!(
                    "unreadable pod reference copy {}: {e}",
                    path.display()
                )));
            }
        }
    }

    // The volume key a member volume file name carries for `slug`
    // (`fadogen-<slug>-<key>-<engine>-data.volume`).
    let volume_file_key = |slug: &str, file_name: &str| -> Option<String> {
        file_name
            .strip_prefix("fadogen-")?
            .strip_prefix(slug)?
            .strip_prefix('-')?
            .strip_suffix("-data.volume")?
            .split_once('-')
            .map(|(key, _)| key.to_string())
    };

    // Grouped per orphan slug, slugs sorted for a deterministic sequence.
    #[derive(Default)]
    struct SlugFiles {
        pods: Vec<String>,
        volumes: Vec<String>,
        containers: Vec<String>,
    }
    let mut per_slug: std::collections::BTreeMap<String, SlugFiles> =
        std::collections::BTreeMap::new();
    let mut markers = Vec::new();
    for name in &files {
        // A foreign file's name must never reach a remote command line.
        let stem = name
            .rsplit_once('.')
            .map_or(name.as_str(), |(stem, _)| stem);
        if !is_shell_safe_stem(stem) {
            log::warn!("[Mode] Ignoring reference file with an unsafe name: {name}");
            continue;
        }
        // A file the living identity actually owns is never removed; a
        // living slug's ghost family (another identity in the deposited
        // pod, a foreign key in a volume name) is reclaimed.
        let living_owner = living
            .iter()
            .find(|(slug, _)| catalog::file_belongs_to_project(slug, name));
        let owner = match living_owner {
            Some((slug, key)) => {
                let ghost = if name.ends_with(".volume") {
                    volume_file_key(slug, name).as_deref() != Some(key.as_str())
                } else {
                    ghost_living.contains(slug.as_str())
                };
                if !ghost {
                    continue;
                }
                slug
            }
            None => {
                let Some(owner) = orphan_slugs
                    .iter()
                    .find(|slug| catalog::file_belongs_to_project(slug, name))
                else {
                    continue;
                };
                owner
            }
        };
        let slug_files = per_slug.entry(owner.clone()).or_default();
        if let Some(stem) = name.strip_suffix(".pod") {
            slug_files.pods.push(stem.to_string());
        } else if let Some(stem) = name.strip_suffix(".volume") {
            slug_files.volumes.push(stem.to_string());
        } else if let Some(stem) = name.strip_suffix(".container") {
            slug_files.containers.push(stem.to_string());
        } else if name.strip_suffix(".applied").is_some()
            || name.strip_suffix(".stop-pending").is_some()
        {
            // Host-only bookkeeping files go with their family: a
            // stop-pending token surviving its deleted project would later
            // classify a reused hostname's manually started pod as a
            // replayed failed OFF and stop it (review of PR #63).
            markers.push(reference_dir.join(name));
        }
    }

    let mut units: Vec<Unit> = Vec::new();
    for mut slug_files in per_slug.into_values() {
        slug_files.volumes.sort();
        slug_files.containers.sort();
        units.extend(
            slug_files
                .pods
                .into_iter()
                .map(|stem| crate::domain::units::model::PodUnit::new(stem).into()),
        );
        units.extend(
            slug_files
                .volumes
                .into_iter()
                .map(|stem| crate::domain::units::model::VolumeUnit::new(stem).into()),
        );
        // Removal only reads names; the image is the constructor's toll.
        units.extend(slug_files.containers.into_iter().map(|stem| {
            crate::domain::units::model::ContainerUnit::new(
                stem,
                catalog::removal_placeholder_image(),
            )
            .into()
        }));
    }
    markers.sort();
    Ok(OrphanUnits { units, markers })
}
