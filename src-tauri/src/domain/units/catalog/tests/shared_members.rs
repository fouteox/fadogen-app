use super::*;

fn typesense_member() -> ProjectTypesense {
    ProjectTypesense {
        image: typesense_image(),
        port: 8108,
    }
}

fn garage_member() -> ProjectGarage {
    ProjectGarage {
        image: garage_image(),
        bucket: Some("myapp".into()),
    }
}

#[test]
fn the_shared_member_images_are_pinned_to_a_release() {
    // One tag each, checked on Docker Hub when it was written, arm64
    // variant included, which no test here can hold (ADR 0012). Garage
    // prefixes its releases with `v`.
    for (image, repository) in [
        (typesense_image(), "docker.io/typesense/typesense"),
        (garage_image(), "docker.io/dxflrs/garage"),
    ] {
        assert_eq!(image.repository, repository);
        let tag = image.tag.as_str();
        let version = tag.trim_prefix('v');
        assert!(
            version.contains('.')
                && version
                    .split('.')
                    .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit())),
            "{repository}:{tag} is not a plain numeric release tag"
        );
    }
}

#[test]
fn the_ports_a_garage_member_binds_are_those_its_configuration_derives() {
    let (rpc, admin) =
        crate::domain::services::garage::model::GarageConfig::derived_ports(GARAGE_MEMBER_S3_PORT)
            .unwrap();
    assert_eq!(GARAGE_MEMBER_PORTS, [GARAGE_MEMBER_S3_PORT, rpc, admin]);
}

#[test]
fn a_typesense_member_listens_on_the_env_port_over_its_own_volume() {
    let typesense = typesense_member();
    let spec = ProjectPodSpec {
        typesense: true,
        typesense_member: Some(&typesense),
        ..windows_spec()
    };
    let (volume, unit) = project_typesense(&spec).expect("a member");
    assert_eq!(
        volume.file_name(),
        "fadogen-myapp-a1b2c3d4-typesense-data.volume"
    );
    assert_eq!(
        unit.render(),
        format!(
            "[Unit]\n\
         Description=Fadogen project myapp Typesense\n\
         \n\
         [Container]\n\
         Image={}\n\
         ContainerName=fadogen-myapp-typesense\n\
         Pod=fadogen-myapp.pod\n\
         Exec=--data-dir=/data --api-key=fadogen-typesense-key --api-port=8108 --enable-cors\n\
         Volume=fadogen-myapp-a1b2c3d4-typesense-data.volume:/data\n\
         \n\
         [Service]\n\
         Restart=always\n\
         TimeoutStartSec=90\n",
            typesense.image.reference()
        )
    );
    // No member without the fact that asks for one.
    assert!(project_typesense(&windows_spec()).is_none());
}

#[test]
fn a_garage_member_mounts_its_configuration_its_metadata_and_its_data() {
    let garage = garage_member();
    let spec = ProjectPodSpec {
        garage_member: Some(&garage),
        ..windows_spec()
    };
    let (volumes, unit) = project_garage(&spec).expect("a member");
    let names: Vec<String> = volumes.iter().map(Quadlet::file_name).collect();
    assert_eq!(
        names,
        [
            "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
            "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
            "fadogen-myapp-a1b2c3d4-garage-data.volume",
        ]
    );
    assert_eq!(
        unit.render(),
        format!(
            "[Unit]\n\
         Description=Fadogen project myapp Garage\n\
         \n\
         [Container]\n\
         Image={}\n\
         ContainerName=fadogen-myapp-garage\n\
         Pod=fadogen-myapp.pod\n\
         Exec=/garage -c /etc/garage/garage.toml server\n\
         Volume=fadogen-myapp-a1b2c3d4-garageconfig-data.volume:/etc/garage\n\
         Volume=fadogen-myapp-a1b2c3d4-garagemeta-data.volume:/var/lib/garage/meta\n\
         Volume=fadogen-myapp-a1b2c3d4-garage-data.volume:/var/lib/garage/data\n\
         \n\
         [Service]\n\
         Restart=always\n\
         TimeoutStartSec=90\n",
            garage.image.reference()
        )
    );
    assert_eq!(
        project_garage_config_volume_name("myapp", "a1b2c3d4"),
        "fadogen-myapp-a1b2c3d4-garageconfig-data"
    );
}

#[test]
fn the_shared_members_are_deposited_after_the_database_and_the_cache() {
    let (database, cache, typesense, garage) =
        (mariadb(), redis(), typesense_member(), garage_member());
    let spec = ProjectPodSpec {
        database: Some(&database),
        cache: Some(&cache),
        typesense: true,
        typesense_member: Some(&typesense),
        garage_member: Some(&garage),
        ..windows_spec()
    };
    let names: Vec<String> = project_units(&spec)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert_eq!(
        names,
        [
            "fadogen-myapp.pod",
            "fadogen-myapp-php.container",
            "fadogen-myapp-a1b2c3d4-mariadb11-data.volume",
            "fadogen-myapp-db.container",
            "fadogen-myapp-a1b2c3d4-redis8-data.volume",
            "fadogen-myapp-cache.container",
            "fadogen-myapp-a1b2c3d4-typesense-data.volume",
            "fadogen-myapp-typesense.container",
            "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
            "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
            "fadogen-myapp-a1b2c3d4-garage-data.volume",
            "fadogen-myapp-garage.container",
        ]
    );
    // Every one of them is a file the sweeps attribute to the project,
    // by both of the shapes they read, and the blind removal knows it.
    let blind = project_unit_file_names("myapp", "a1b2c3d4");
    for name in &names {
        assert!(file_belongs_to_project("myapp", name), "{name}");
        assert_eq!(project_slug_of_file(name), Some("myapp"), "{name}");
        assert!(blind.contains(name), "{name} escapes the blind removal");
    }
}

#[test]
fn the_php_member_joins_a_shared_member_on_the_pod_loopback() {
    // Where the pod carries the service, the gateway leads to nothing:
    // the member is another container of the same network namespace.
    // Typesense keeps the `.env` port, Garage answers on its own.
    let (typesense, garage) = (typesense_member(), garage_member());
    let endpoint = SharedEndpoint {
        scheme: "http".into(),
        port: Some(3911),
        path: String::new(),
    };
    let spec = ProjectPodSpec {
        typesense: true,
        typesense_member: Some(&typesense),
        s3_endpoint: Some(&endpoint),
        garage_member: Some(&garage),
        ..windows_spec()
    };
    let unit = project_php(&spec);
    let value = |key: &str| {
        unit.environment
            .iter()
            .find(|env| env.key == key)
            .map(|env| env.value.as_str())
    };
    assert_eq!(value("TYPESENSE_HOST"), Some("127.0.0.1"));
    assert_eq!(value("AWS_ENDPOINT"), Some("http://127.0.0.1:3900"));
    // Mailpit stays native, on the gateway.
    assert_eq!(value("MAIL_HOST"), Some("192.168.127.254"));

    // Without a gateway at all the members are still joined.
    let no_gateway = ProjectPodSpec {
        host: PodHost {
            gateway: None,
            ..spec.host.clone()
        },
        ..spec
    };
    let unit = project_php(&no_gateway);
    assert!(
        unit.environment
            .iter()
            .any(|env| env.key == "TYPESENSE_HOST" && env.value == "127.0.0.1")
    );
}

#[test]
fn a_shared_member_the_env_dropped_is_a_stale_member() {
    let stale: Vec<String> = project_stale_member_units(&spec())
        .iter()
        .map(Quadlet::file_name)
        .collect();
    for name in [
        "fadogen-myapp-typesense.container",
        "fadogen-myapp-garage.container",
        "fadogen-myapp-a1b2c3d4-typesense-data.volume",
        "fadogen-myapp-a1b2c3d4-garageconfig-data.volume",
        "fadogen-myapp-a1b2c3d4-garagemeta-data.volume",
        "fadogen-myapp-a1b2c3d4-garage-data.volume",
    ] {
        assert!(stale.contains(&name.to_string()), "{name} not removed");
    }
    // And none of them while the pod carries the members.
    let (typesense, garage) = (typesense_member(), garage_member());
    let carrying = ProjectPodSpec {
        typesense: true,
        typesense_member: Some(&typesense),
        garage_member: Some(&garage),
        ..spec()
    };
    let stale: Vec<String> = project_stale_member_units(&carrying)
        .iter()
        .map(Quadlet::file_name)
        .collect();
    assert!(
        !stale
            .iter()
            .any(|name| name.contains("typesense") || name.contains("garage")),
        "{stale:?}"
    );
}
