use super::*;

#[test]
fn database_image_is_pinned_per_major() {
    // The member carries the image of the major the project uses
    // natively (ADR 0025), so the catalog pins one image per major the
    // native side offers.
    let image = database_image(DatabaseEngine::PostgreSql, "18")
        .expect("PostgreSQL 18 is a major the native side offers");
    assert_eq!(image.repository, "docker.io/library/postgres");
    assert_eq!(image_major(&image.tag), "18");
    let image = database_image(DatabaseEngine::MariaDb, "10")
        .expect("MariaDB 10 is a major the native side offers");
    assert_eq!(image.repository, "docker.io/library/mariadb");
    assert_eq!(image_major(&image.tag), "10");
    assert_eq!(database_image(DatabaseEngine::PostgreSql, "13"), None);
}

#[test]
fn stateful_image_tags_are_full_patch_pins_of_the_majors_the_native_side_offers() {
    // A `latest` or `X.Y` tag floats to whatever the registry serves the
    // day it is pulled; only a full patch tag pins the image (ADR 0015).
    // Redis, Valkey, MariaDB and MySQL number their patch releases
    // X.Y.Z, PostgreSQL X.Y. The majors are those the service metadata
    // Fadogen downloads offers natively, so a project's member can carry
    // the major that project uses natively (ADR 0025); each tag was
    // checked on its registry when it was written, arm64 variant
    // included (ADR 0012). Ascending order is what makes the last entry
    // the highest major.
    for (repository, tags, dots, majors) in [
        (
            MARIADB_IMAGE_REPOSITORY,
            MARIADB_IMAGE_TAGS,
            2,
            &["10", "11", "12"][..],
        ),
        (MYSQL_IMAGE_REPOSITORY, MYSQL_IMAGE_TAGS, 2, &["8", "9"]),
        (
            POSTGRESQL_IMAGE_REPOSITORY,
            POSTGRESQL_IMAGE_TAGS,
            1,
            &["15", "16", "17", "18", "19"],
        ),
        (REDIS_IMAGE_REPOSITORY, REDIS_IMAGE_TAGS, 2, &["8"]),
        (VALKEY_IMAGE_REPOSITORY, VALKEY_IMAGE_TAGS, 2, &["9"]),
    ] {
        assert!(
            repository.starts_with("docker.io/"),
            "{repository} is not fully qualified"
        );
        let pinned: Vec<&str> = tags.iter().map(|(major, _)| *major).collect();
        assert_eq!(
            pinned, majors,
            "{repository} does not pin the majors the native side offers, in ascending order"
        );
        for (major, tag) in tags {
            let parts: Vec<&str> = tag.split('.').collect();
            assert_eq!(
                parts.len(),
                dots + 1,
                "{repository}:{tag} does not pin a full patch release"
            );
            assert!(
                parts
                    .iter()
                    .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())),
                "{repository}:{tag} is not a plain numeric version tag"
            );
            // The member's volume name and data mount read the major
            // back off the resolved image, so a tag must name its own.
            assert_eq!(
                image_major(tag),
                *major,
                "{repository}:{tag} does not name major {major}"
            );
        }
    }
}

#[test]
fn the_deposited_database_member_reads_its_engine_and_major_back() {
    // The reference copy IS the state (ADR 0017), and what the member
    // actually runs is what decides whether a copy can cross at the
    // switch: the rule is the same version on both sides (ADR 0025).
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    assert_eq!(
        database_member_of_deposit(&unit.render()),
        Some((DatabaseEngine::MariaDb, "11".to_string()))
    );
    // A rendering naming no image this catalog pins says nothing.
    assert_eq!(
        database_member_of_deposit("[Container]\nImage=docker.io/library/cockroach:25\n"),
        None
    );
    assert_eq!(database_member_of_deposit(""), None);
}

#[test]
fn project_database_volume_renders_as_expected() {
    // Data lives in a named volume of the Machine, never a bind mount
    // (ADR 0016), and the explicit VolumeName is what survives the
    // project's deletion (ADR 0017).
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    let (volume, _) = project_database(&spec).expect("database requested");
    assert_eq!(
        volume.file_name(),
        "fadogen-myapp-a1b2c3d4-mariadb11-data.volume"
    );
    let expected = "\
[Unit]
Description=Fadogen project myapp database data

[Volume]
VolumeName=fadogen-myapp-a1b2c3d4-mariadb11-data
";
    assert_eq!(volume.render(), expected);
}

#[test]
fn mariadb_container_renders_as_expected() {
    // The member listens on the .env's DB_PORT inside the pod's shared
    // network namespace (mariadbd honours MYSQL_TCP_PORT), so the
    // project's .env stays identical between the two modes. The socket
    // administrator stays independent of the application's root login.
    // As a pod member it publishes no port and joins no network.
    let mut spec = spec();
    let database = mariadb();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    assert_eq!(unit.file_name(), "fadogen-myapp-db.container");
    let expected = format!(
        "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Exec=mariadbd --skip-name-resolve
Environment=MYSQL_TCP_PORT=3307
Environment=MARIADB_ROOT_PASSWORD=managed-secret
Environment=MARIADB_ROOT_HOST=localhost
Volume=fadogen-myapp-a1b2c3d4-mariadb11-data.volume:/var/lib/mysql

[Service]
Restart=always
TimeoutStartSec=90
",
        image = database.image.reference()
    );
    assert_eq!(unit.render(), expected);
}

#[test]
fn mysql_root_is_recoverable_after_a_volume_restart() {
    let mut spec = spec();
    let mut database = mariadb();
    database.engine = DatabaseEngine::MySql;
    database.username = "app".into();
    database.password = "app-password".into();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).unwrap();
    assert!(
        unit.environment
            .iter()
            .any(|env| env.key == "MYSQL_ROOT_PASSWORD")
    );
    assert!(!unit.render().contains("RANDOM_ROOT_PASSWORD"));
}

#[test]
fn mysql_container_renders_as_expected() {
    // Application credentials never replace the managed socket root:
    // image bootstrap is independent of later application rotations.
    let mut spec = spec();
    let database = ProjectDatabase {
        administrator_password: "managed-secret".into(),
        engine: DatabaseEngine::MySql,
        image: database_image(DatabaseEngine::MySql, "8").unwrap(),
        port: 3306,
        database: "myapp".into(),
        username: "app".into(),
        password: "s3cret".into(),
        options: Vec::new(),
        url_scheme: None,
        foreign_url: false,
    };
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    let expected = format!(
        "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Exec=mysqld --skip-name-resolve
Environment=MYSQL_TCP_PORT=3306
Environment=MYSQL_ROOT_PASSWORD=managed-secret
Environment=MYSQL_ROOT_HOST=localhost
Volume=fadogen-myapp-a1b2c3d4-mysql8-data.volume:/var/lib/mysql

[Service]
Restart=always
TimeoutStartSec=90
",
        image = database.image.reference()
    );
    assert_eq!(unit.render(), expected);
}

#[test]
fn postgresql_container_renders_as_expected() {
    // Postgres reads PGPORT (the official entrypoint itself relies on
    // it). The stable superuser bootstraps with host SCRAM and local
    // trust; the 17-line image keeps its data under
    // /var/lib/postgresql/data.
    let mut spec = spec();
    let database = ProjectDatabase {
        administrator_password: "managed-secret".into(),
        engine: DatabaseEngine::PostgreSql,
        image: database_image(DatabaseEngine::PostgreSql, "17").unwrap(),
        port: 5432,
        database: "myapp".into(),
        username: "root".into(),
        password: String::new(),
        options: Vec::new(),
        url_scheme: None,
        foreign_url: false,
    };
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    let expected = format!(
        "\
[Unit]
Description=Fadogen project myapp database

[Container]
Image={image}
ContainerName=fadogen-myapp-db
Pod=fadogen-myapp.pod
Environment=PGPORT=5432
Environment=POSTGRES_DB=postgres
Environment=POSTGRES_USER=_fadogen_admin
Environment=POSTGRES_PASSWORD=managed-secret
Environment=\"POSTGRES_INITDB_ARGS=--auth-host=scram-sha-256 --auth-local=trust\"
Volume=fadogen-myapp-a1b2c3d4-postgresql17-data.volume:/var/lib/postgresql/data

[Service]
Restart=always
TimeoutStartSec=90
",
        image = database.image.reference()
    );
    assert_eq!(unit.render(), expected);
}

#[test]
fn passwordless_app_root_keeps_a_managed_socket_administrator() {
    let mut spec = spec();
    let mut database = mariadb();
    database.engine = DatabaseEngine::MySql;
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    let rendered = unit.render();
    assert!(rendered.contains("Environment=MYSQL_ROOT_PASSWORD=managed-secret\n"));
    assert!(!rendered.contains("MYSQL_ALLOW_EMPTY_ROOT_PASSWORD"));
}

#[test]
fn app_root_password_does_not_replace_the_administrator() {
    let mut spec = spec();
    let mut database = mariadb();
    database.password = "hunter2".into();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    let rendered = unit.render();
    assert!(rendered.contains("Environment=MARIADB_ROOT_PASSWORD=managed-secret\n"));
    assert!(!rendered.contains("ALLOW_EMPTY_ROOT_PASSWORD"));

    let mut postgres = mariadb();
    postgres.engine = DatabaseEngine::PostgreSql;
    postgres.password = "hunter2".into();
    spec.database = Some(&postgres);
    let (_, unit) = project_database(&spec).expect("database requested");
    let rendered = unit.render();
    assert!(rendered.contains("Environment=POSTGRES_PASSWORD=managed-secret\n"));
    assert!(!rendered.contains("POSTGRES_HOST_AUTH_METHOD"));
}

#[test]
fn app_user_is_created_by_reconciliation_instead_of_image_bootstrap() {
    let mut spec = spec();
    let mut database = mariadb();
    database.username = "app".into();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    let rendered = unit.render();
    assert!(!rendered.contains("RANDOM_ROOT_PASSWORD"));
    assert!(!rendered.contains("MARIADB_USER"));
    assert!(rendered.contains("Environment=MARIADB_ROOT_PASSWORD=managed-secret\n"));
}

#[test]
fn a_percent_in_the_password_travels_as_a_specifier_escape() {
    // systemd expands %-specifiers in unit file values: the renderer
    // must double a literal percent coming from the .env.
    let mut spec = spec();
    let mut database = mariadb();
    database.administrator_password = "50%off".into();
    spec.database = Some(&database);
    let (_, unit) = project_database(&spec).expect("database requested");
    assert!(
        unit.render()
            .contains("Environment=MARIADB_ROOT_PASSWORD=50%%off\n")
    );
}
