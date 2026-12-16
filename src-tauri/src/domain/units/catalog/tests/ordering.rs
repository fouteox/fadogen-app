use super::*;

#[test]
fn the_pod_and_each_member_bound_their_start_explicitly() {
    // The default start timeout is the distribution's, 45 s on Fedora 42
    // and 90 s on Debian 13: written out, the same file behaves the same
    // everywhere. The volumes are oneshot services, where systemd has no
    // `TimeoutStartSec=`.
    let database = mariadb();
    let cache = redis();
    for base in [spec(), linux_spec()] {
        let spec = ProjectPodSpec {
            database: Some(&database),
            cache: Some(&cache),
            ..base
        };
        let units = project_units(&spec);
        assert_eq!(units.len(), 6);
        for unit in &units {
            let rendered = unit.render();
            let bounded = rendered
                .split("\n\n")
                .find(|section| section.starts_with("[Service]\n"))
                .is_some_and(|section| section.lines().any(|l| l == "TimeoutStartSec=90"));
            let owes_a_bound = matches!(unit, Unit::Pod(_) | Unit::Container(_));
            assert_eq!(bounded, owes_a_bound, "{}", unit.file_name());
        }
    }
}

#[test]
fn project_units_list_the_pod_before_its_members() {
    let units = project_units(&spec());
    let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
    assert_eq!(names, ["fadogen-myapp.pod", "fadogen-myapp-php.container"]);
}

#[test]
fn unpinned_php_cannot_supply_a_project_image() {
    assert!(frankenphp_image("8.2").is_none());
}

#[test]
fn fadogen_network_unit_renders_as_expected() {
    let unit = fadogen_network();
    assert_eq!(unit.file_name(), "fadogen.network");
    assert_eq!(
        unit.render(),
        "[Unit]\nDescription=Fadogen network\n\n[Network]\nNetworkName=fadogen\nOptions=isolate=strict\n"
    );
}
