use super::*;

#[test]
fn the_retired_catalog_names_the_mailpit_unit_and_its_service() {
    // What a past release deposited and this one no longer delivers.
    // The names are frozen as they were written into the Machine: the
    // removal reads them, nothing derives them again.
    let retired: Vec<(&str, &str)> = RETIRED_UNITS
        .iter()
        .map(|unit| (unit.file_name, unit.service_name))
        .collect();
    assert_eq!(retired, [("mailpit.container", "mailpit.service")]);
}

#[test]
fn no_retired_unit_is_still_delivered() {
    // A name in both lists would have the reconciliation remove what it
    // just deposited, once per launch.
    let delivered: Vec<String> = fadogen_units(&spec().host.network)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    for retired in RETIRED_UNITS {
        assert!(
            !delivered.contains(&retired.file_name.to_string()),
            "{} is retired and delivered at once",
            retired.file_name
        );
    }
}

#[test]
fn the_static_catalog_delivers_the_network_alone() {
    // Mailpit left the catalog with ADR 0025: it is native only, and
    // the pods reach it on the host gateway. Nothing else is shared
    // between projects, so the network, which isolates the pods from
    // the user's other containers, is all that is left.
    let names: Vec<String> = fadogen_units(&spec().host.network)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(names, ["fadogen.network"]);
}

#[test]
fn the_static_catalog_is_empty_where_the_pods_join_no_network_unit() {
    // On a rootless Linux host every pod carries its own pasta mapping
    // and Podman refuses a bridge beside it: `fadogen.network` would
    // have no pod to isolate, so it is not delivered (ADR 0025).
    assert!(fadogen_units(&linux_spec().host.network).is_empty());
}

#[test]
fn frankenphp_image_is_pinned_per_php_version() {
    let image = frankenphp_image("8.4").expect("PHP 8.4 has a FrankenPHP image");
    assert_eq!(image.repository, "docker.io/serversideup/php");
    assert_eq!(image.tag, "8.4.28-frankenphp-v5.2.4");
    assert_eq!(frankenphp_image("7.4"), None);
}

#[test]
fn frankenphp_tags_carry_a_php_patch_and_a_serversideup_release() {
    // Both `X.Y-frankenphp` and `X.Y.Z-frankenphp` are rewritten by
    // serversideup's weekly rebuild; only the GitHub release suffix
    // pins the image (ADR 0015).
    let releases: Vec<&str> = FRANKENPHP_IMAGE_TAGS
        .iter()
        .map(|(version, tag)| {
            let rest = tag
                .strip_prefix(version)
                .and_then(|rest| rest.strip_prefix('.'))
                .unwrap_or_else(|| panic!("{tag} does not name PHP {version}"));
            let (patch, release) = rest.split_once("-frankenphp-").unwrap_or_else(|| {
                panic!("{tag} is not a {version}.<patch>-frankenphp-<release> tag")
            });
            assert!(
                !patch.is_empty() && patch.chars().all(|c| c.is_ascii_digit()),
                "{tag} does not name a full PHP patch"
            );
            assert!(
                release.starts_with('v') && release[1..].starts_with(|c: char| c.is_ascii_digit()),
                "{tag} does not pin a serversideup release"
            );
            release
        })
        .collect();
    // One serversideup release ships every PHP line at once, so a bump
    // that leaves a line behind is a half-done bump.
    assert!(
        releases.windows(2).all(|pair| pair[0] == pair[1]),
        "the FrankenPHP table mixes serversideup releases"
    );
}

#[test]
fn frankenphp_table_covers_the_bundled_php_version() {
    // `bundled-versions.json` pins the PHP minor bundled with the app; a
    // project on that version must be runnable in container mode.
    let bundled = env!("BUNDLED_PHP_VERSION");
    assert!(
        FRANKENPHP_IMAGE_TAGS
            .iter()
            .any(|(version, _)| *version == bundled),
        "no FrankenPHP image tag for bundled PHP {bundled}"
    );
}
