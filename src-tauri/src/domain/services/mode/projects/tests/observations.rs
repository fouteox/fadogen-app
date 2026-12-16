use super::*;

#[tokio::test]
async fn deposited_pod_services_name_every_pod_the_copies_record() {
    // A pod no project row resolves any more still holds the shared
    // network: the copies name it, members left aside.
    let (_dir, _pool, reference_dir) = setup().await;
    write_pod_copy(&reference_dir, "blog", "a1b2c3d4", true);
    write_pod_copy(&reference_dir, "ghost", "e5f6a7b8", false);
    std::fs::write(reference_dir.join("fadogen-blog-php.container"), "").unwrap();

    assert_eq!(
        deposited_pod_services(&reference_dir).unwrap(),
        ["fadogen-blog-pod.service", "fadogen-ghost-pod.service"]
    );
}

#[tokio::test]
async fn observed_units_derive_from_the_reference_copies_alone() {
    // The observation needs no database and no PHP resolution: every
    // deposited `.pod` yields its pod service, the members deposited
    // beside it follow, and a broken project row can never hide a
    // running pod. A file of neither shape is not a Unit of a project.
    let (_dir, _pool, reference_dir) = setup().await;
    write_pod_copy(&reference_dir, "deposited", "a1b2c3d4", true);
    write_pod_copy(&reference_dir, "legacy", "e5f6a7b8", true);
    std::fs::write(reference_dir.join("fadogen-deposited-php.container"), "").unwrap();
    std::fs::write(reference_dir.join("mailpit.container"), "").unwrap();
    std::fs::write(
        reference_dir.join("fadogen-deposited-a1b2c3d4-redis-data.volume"),
        "",
    )
    .unwrap();

    let units = deposited_project_units(&reference_dir).unwrap();

    assert_eq!(
        crate::domain::services::mode::units::observed(&units),
        [
            ("fadogen-deposited-pod.service", Some("a1b2c3d4"), true),
            ("fadogen-deposited-php.service", Some("a1b2c3d4"), true),
            ("fadogen-legacy-pod.service", Some("e5f6a7b8"), true),
        ]
    );
}

#[test]
fn deposited_units_of_a_missing_reference_dir_are_none() {
    let units = deposited_project_units(Path::new("/nonexistent/fadogen-tests")).unwrap();
    assert!(units.is_empty());
}

#[test]
fn a_member_is_claimed_by_the_pod_whose_name_it_extends() {
    // `fadogen-app-php.container` is the living `app` project's PHP
    // member, never a file of an `app-php` project, whose own PHP
    // member is `fadogen-app-php-php.container` (review of PR #63).
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    write_pod_copy(reference_dir, "app", "a1b2c3d4", true);
    write_pod_copy(reference_dir, "app-php", "e5f6a7b8", true);
    std::fs::write(reference_dir.join("fadogen-app-php.container"), "").unwrap();
    std::fs::write(reference_dir.join("fadogen-app-php-php.container"), "").unwrap();

    let units = deposited_project_units(reference_dir).unwrap();

    assert_eq!(
        crate::domain::services::mode::units::observed(&units),
        [
            ("fadogen-app-pod.service", Some("a1b2c3d4"), true),
            ("fadogen-app-php.service", Some("a1b2c3d4"), true),
            ("fadogen-app-php-pod.service", Some("e5f6a7b8"), true),
            ("fadogen-app-php-php.service", Some("e5f6a7b8"), true),
        ]
    );
    // Each carries the part it plays, so a panel names it and finds its
    // pod without re-deriving the generator's service suffix.
    let roles: Vec<crate::domain::services::mode::units::UnitRole> = units
        .iter()
        .map(|observable| {
            observable
                .project
                .as_ref()
                .expect("a deposited Unit belongs to a project")
                .role
        })
        .collect();
    assert_eq!(
        roles,
        [
            crate::domain::services::mode::units::UnitRole::Pod,
            crate::domain::services::mode::units::UnitRole::Php,
            crate::domain::services::mode::units::UnitRole::Pod,
            crate::domain::services::mode::units::UnitRole::Php,
        ]
    );
}

#[test]
fn a_reference_file_with_an_unsafe_name_never_reaches_the_remote_shell() {
    // Fadogen only ever writes shell-safe names, but the reference dir is a
    // plain directory: a foreign file must not put its name on a remote
    // command line (`systemctl stop <name>` travels unquoted). It is
    // ignored everywhere, by the observation and the orphan removal.
    let dir = tempfile::tempdir().unwrap();
    let reference_dir = dir.path();
    write_pod_copy(reference_dir, "evil name", "a1b2c3d4", true);
    write_pod_copy(reference_dir, "safe", "e5f6a7b8", true);

    let units = deposited_project_units(reference_dir).unwrap();
    assert_eq!(
        crate::domain::services::mode::units::observed(&units),
        [("fadogen-safe-pod.service", Some("e5f6a7b8"), true)]
    );

    let orphans = orphan_project_units(reference_dir, &std::collections::HashMap::new()).unwrap();
    let names: Vec<String> = orphans.units.iter().map(Quadlet::file_name).collect();
    assert_eq!(names, ["fadogen-safe.pod"]);
}
