use super::*;

#[test]
fn stateful_members_reference_exactly_the_pod_unit_they_belong_to() {
    let mut spec = spec();
    let database = mariadb();
    let cache = redis();
    spec.database = Some(&database);
    spec.cache = Some(&cache);
    let pod = project_pod(&spec);
    let (_, db) = project_database(&spec).expect("database requested");
    let (_, cache) = project_cache(&spec).expect("cache requested");
    assert_eq!(db.pod.as_deref(), Some(pod.name.as_str()));
    assert_eq!(cache.pod.as_deref(), Some(pod.name.as_str()));
}

#[test]
#[should_panic(expected = "shell-safe")]
fn hostile_project_slug_is_rejected_by_the_stateful_constructors() {
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    spec.slug = "my app; rm -rf /";
    project_database(&spec);
}

#[test]
fn a_slug_reuse_never_reaches_the_previous_project_volumes() {
    // ADR 0017 retains a deleted project's volumes; the hostname
    // deduplication only sees live rows, so a later project can reuse
    // the slug. The persistent identity in the volume name keeps the
    // retained data orphaned instead of silently mounted by the new
    // project.
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    let (volume, _) = project_database(&spec).expect("database requested");

    let mut successor = self::spec();
    successor.database = Some(&database);
    successor.volume_key = "9f8e7d6c";
    let (successor_volume, _) = project_database(&successor).expect("database requested");

    assert_ne!(volume.file_name(), successor_volume.file_name());
}

#[test]
#[should_panic(expected = "shell-safe")]
fn hostile_volume_key_is_rejected_by_the_stateful_constructors() {
    // The key lands in Unit names that reach remote shell command
    // lines, exactly like the slug.
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    spec.volume_key = "id; rm -rf /";
    project_database(&spec);
}

#[test]
fn an_engine_change_gets_a_fresh_volume() {
    // Volumes are engine-keyed: a DB_CONNECTION change between
    // incompatible engines must never mount the previous engine's
    // datadir (the image init would refuse it, or worse). The previous
    // engine's volume survives untouched under its own name, the purge
    // stays an explicit gesture (ADR 0017).
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    let (mariadb_volume, _) = project_database(&spec).expect("database requested");

    let mut postgres = mariadb();
    postgres.engine = DatabaseEngine::PostgreSql;
    spec.database = Some(&postgres);
    let (postgres_volume, _) = project_database(&spec).expect("database requested");

    assert_ne!(mariadb_volume.file_name(), postgres_volume.file_name());
}

#[test]
fn stale_member_units_are_the_complement_of_the_emitted_members() {
    // A .env can stop asking for a service (MySQL to SQLite, Redis
    // dropped) or change engines, and a project with no deposit yet
    // takes the major its native instance runs: the redeposit must know
    // every file a member may have been deposited under before, minus
    // what the current spec emits, so nothing stale can restart with
    // the pod. One candidate per engine
    // AND major, since the volume is keyed by both (ADR 0025).
    // Dependency order (volumes first): removal stops in reverse.
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);

    let stale: Vec<String> = project_stale_member_units(&spec)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(
        stale,
        [
            // Every major but the 11 the spec emits.
            "fadogen-myapp-a1b2c3d4-mariadb10-data.volume",
            "fadogen-myapp-a1b2c3d4-mariadb12-data.volume",
            "fadogen-myapp-a1b2c3d4-mysql8-data.volume",
            "fadogen-myapp-a1b2c3d4-mysql9-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql15-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql16-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql17-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql18-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql19-data.volume",
            "fadogen-myapp-a1b2c3d4-redis8-data.volume",
            "fadogen-myapp-a1b2c3d4-valkey9-data.volume",
            "fadogen-myapp-a1b2c3d4-build-data.volume",
            // The volumes of the two shared members, which a pod only
            // carries where the platform has no native build of them.
            "fadogen-myapp-a1b2c3d4-typesense-data.volume",
            "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
            "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
            "fadogen-myapp-a1b2c3d4-garage-data.volume",
            "fadogen-myapp-rust.container",
            "fadogen-myapp-go.container",
            "fadogen-myapp-cache.container",
            "fadogen-myapp-typesense.container",
            "fadogen-myapp-garage.container",
        ]
    );

    // No stateful service at all: every member file is a candidate.
    spec.database = None;
    let stale: Vec<String> = project_stale_member_units(&spec)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(
        stale,
        [
            "fadogen-myapp-a1b2c3d4-mariadb10-data.volume",
            "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
            "fadogen-myapp-a1b2c3d4-mariadb12-data.volume",
            "fadogen-myapp-a1b2c3d4-mysql8-data.volume",
            "fadogen-myapp-a1b2c3d4-mysql9-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql15-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql16-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql17-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql18-data.volume",
            "fadogen-myapp-a1b2c3d4-postgresql19-data.volume",
            "fadogen-myapp-a1b2c3d4-redis8-data.volume",
            "fadogen-myapp-a1b2c3d4-valkey9-data.volume",
            "fadogen-myapp-a1b2c3d4-build-data.volume",
            "fadogen-myapp-a1b2c3d4-typesense-data.volume",
            "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
            "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
            "fadogen-myapp-a1b2c3d4-garage-data.volume",
            "fadogen-myapp-rust.container",
            "fadogen-myapp-go.container",
            "fadogen-myapp-db.container",
            "fadogen-myapp-cache.container",
            "fadogen-myapp-typesense.container",
            "fadogen-myapp-garage.container",
        ]
    );
}

#[test]
fn full_project_units_list_resources_before_their_consumers() {
    // Pod first so members can reference it, then each stateful pair
    // volume before container; the emitter stays total on db/cache (the
    // resolution refused an unpinned major before the spec existed, so
    // only PHP can be missing here).
    let mut spec = spec();
    let database = mariadb();
    let cache = redis();
    spec.database = Some(&database);
    spec.cache = Some(&cache);
    let units = project_units(&spec);
    let names: Vec<String> = units.iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        [
            "fadogen-myapp.pod",
            "fadogen-myapp-php.container",
            "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
            "fadogen-myapp-db.container",
            "fadogen-myapp-a1b2c3d4-redis8-data.volume",
            "fadogen-myapp-cache.container",
        ]
    );
}
