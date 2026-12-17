use super::*;

/// A deposited pod reference copy recording `identity`, switched on or off:
/// the fixture every observation test starts from, kept beside the reader
/// of that format so the two cannot drift apart.
#[cfg(test)]
pub fn write_pod_copy(reference_dir: &Path, slug: &str, identity: &str, switched_on: bool) {
    let install = if switched_on {
        "\n[Install]\nWantedBy=default.target\n"
    } else {
        ""
    };
    std::fs::write(
        reference_dir.join(catalog::project_pod_file_name(slug)),
        format!("# FadogenProject={identity}\n[Pod]\n{install}"),
    )
    .expect("write the pod reference copy");
}

/// Every Unit the projects currently have deposited, as a dashboard, a
/// project panel and the log allowlist observe them: each project's pod
/// first, then the members deposited beside it, all three carrying the
/// identity that project's `.pod` copy records (ADR 0017) and the desired
/// state its `[Install]` section says.
///
/// Derived from the host reference copies alone, no database, no PHP
/// resolution, and never `podman quadlet list`, which only exists from
/// Podman 5.6 while the floor is 5.4 (issue #146), so a broken database
/// row can never hide a running pod. A deleted project's still-deposited
/// pod is observed the same way, under the dead identity its copy records:
/// no panel claims that identity any more, so the pod shows nowhere, but it
/// stays in the log allowlist and the orphan scan is what reclaims it.
///
/// A copy that cannot name its owner is ISOLATED: an unreadable `.pod`, or
/// one carrying no identity line, drops itself and its members from the
/// observation with a warning, where failing the whole read would blind the
/// dashboard to every other, healthy project, and refuse their logs, until
/// the one damaged file is repaired (review of PR #63).
///
/// A member is only ever claimed by the pod whose name it extends, and only
/// under a role this catalog emits: the living `app` project's
/// `fadogen-app-php.container` is its PHP member, never a file of a deleted
/// `app-php` project, and a member left behind with no pod copy belongs to
/// nobody (review of PR #63).
pub fn deposited_project_units(
    reference_dir: &Path,
) -> Result<Vec<crate::domain::services::mode::units::ObservableUnit>> {
    let unreadable = |e: &std::io::Error| {
        ServiceError::InitFailed(format!(
            "unreadable reference dir {}: {e}",
            reference_dir.display()
        ))
    };
    let entries = match std::fs::read_dir(reference_dir) {
        Ok(entries) => entries,
        // No reference dir: nothing was ever deposited.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unreadable(&e)),
    };
    let mut deposited = std::collections::HashSet::new();
    let mut pod_stems = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| unreadable(&e))?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        if let Some(stem) = name.strip_suffix(".pod") {
            // A foreign file's name must never reach a remote command line:
            // the derived service name travels unquoted on `systemctl`. The
            // member names extend this stem, so the one check covers them.
            if is_shell_safe_stem(stem) {
                pod_stems.push(stem.to_string());
            } else {
                log::warn!("[Mode] Ignoring reference file with an unsafe name: {name}");
            }
        }
        deposited.insert(name);
    }
    // The filesystem hands the directory back in its own order; the panels
    // below read top to bottom, so the projects come out alphabetically.
    pod_stems.sort();
    let mut observable = Vec::new();
    for stem in &pod_stems {
        let file = reference_dir.join(format!("{stem}.pod"));
        let content = match std::fs::read_to_string(&file) {
            Ok(content) => content,
            Err(e) => {
                log::warn!(
                    "[Mode] Pod reference copy {} unreadable, its pod is not observed: {e}",
                    file.display()
                );
                continue;
            }
        };
        let Some(identity) = recorded_identity(&content) else {
            log::warn!(
                "[Mode] Pod reference copy {} records no project, its pod is not observed",
                file.display()
            );
            continue;
        };
        let owner = |role| {
            Some(crate::domain::services::mode::units::ProjectUnit {
                identity: identity.to_string(),
                role,
            })
        };
        // The deposited file itself says whether THIS pod is meant to
        // run. No identity arbitration here: a ghost pod that still runs
        // is exactly what the observation must show.
        let desired_active = content.lines().any(|line| line.trim() == "[Install]");
        observable.push(crate::domain::services::mode::units::ObservableUnit {
            service: quadlet::pod_service_name(stem),
            desired_active,
            project: owner(crate::domain::services::mode::units::UnitRole::Pod),
        });
        for segment in catalog::MEMBER_CONTAINER_ROLES {
            let member = format!("{stem}-{segment}");
            if !deposited.contains(&format!("{member}.container")) {
                continue;
            }
            let Some(role) =
                crate::domain::services::mode::units::UnitRole::of_member_segment(segment)
            else {
                log::warn!("[Mode] Member {member} has no role to be named by, it is not observed");
                continue;
            };
            observable.push(crate::domain::services::mode::units::ObservableUnit {
                service: quadlet::container_service_name(&member),
                // A member carries no `[Install]` of its own: the pod's
                // service drives it through the generator's BindsTo, so a
                // pod switched off expects its members down too.
                desired_active,
                project: owner(role),
            });
        }
    }
    Ok(observable)
}

/// The pod service of every project the reference copies record, the ones
/// no project row resolves any more included: each holds the shared network
/// while it runs.
pub fn deposited_pod_services(reference_dir: &Path) -> Result<Vec<String>> {
    Ok(deposited_project_units(reference_dir)?
        .into_iter()
        .filter(|unit| {
            unit.project.as_ref().is_some_and(|owner| {
                owner.role == crate::domain::services::mode::units::UnitRole::Pod
            })
        })
        .map(|unit| unit.service)
        .collect())
}
