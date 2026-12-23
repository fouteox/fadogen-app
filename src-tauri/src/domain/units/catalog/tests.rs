use super::*;

mod cache;
mod compiled;
mod database;
mod directives;
mod gateways;
mod images;
mod membership;
mod mounts;
mod ordering;
mod php;
mod platforms;
mod pod;
mod shared_members;

/// A project as the emitter tests see it: slug `myapp`, code in a path
/// with a space (the realistic macOS case), PHP 8.4, port 20001 published,
/// switched on, no stateful services.
fn spec() -> ProjectPodSpec<'static> {
    ProjectPodSpec {
        slug: "myapp",
        path: "/Users/dev/My Projects/myapp",
        webroot: "/Users/dev/My Projects/myapp/public",
        server: crate::domain::projects::server::ProjectServer::Php,
        application_image: frankenphp_image("8.4").unwrap(),
        php_config: PhpConfig::default(),
        container_port: 20001,
        enabled: true,
        octane: false,
        volume_key: "a1b2c3d4",
        host: PodHost {
            gateway: Some("host.containers.internal"),
            network: PodNetwork::Unit("fadogen".into()),
            php_user: None,
            project_relabel: None,
        },
        database: None,
        cache: None,
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: None,
        reverb: None,
    }
}

/// The same project on a rootless Linux host, where the pod carries its
/// own pasta mapping to the host loopback (ADR 0025), and the PHP member
/// runs as root of the container and mounts the project tree with the
/// shared relabel (ADR 0014).
fn linux_spec() -> ProjectPodSpec<'static> {
    ProjectPodSpec {
        host: PodHost {
            gateway: Some("169.254.1.3"),
            network: PodNetwork::Verbatim("pasta:--map-host-loopback,169.254.1.3".into()),
            php_user: Some(ContainerUser::ROOT),
            project_relabel: Some(MountRelabel::Shared),
        },
        ..spec()
    }
}

/// The same project in the Windows Machine, created with user-mode
/// networking: the pod joins the shared network as on macOS, and the
/// member is handed the address that reaches the host loopback,
/// `host.containers.internal` leading nowhere there (ADR 0025).
fn windows_spec() -> ProjectPodSpec<'static> {
    ProjectPodSpec {
        host: PodHost {
            gateway: Some("192.168.127.254"),
            ..spec().host
        },
        ..spec()
    }
}

/// The database of the Fadogen-generated Laravel `.env`: MariaDB reached as
/// root with an empty password, on a non-default port (the native
/// instance had a port conflict) so the port plumbing shows.
fn mariadb() -> ProjectDatabase {
    ProjectDatabase {
        administrator_password: "managed-secret".into(),
        engine: DatabaseEngine::MariaDb,
        image: database_image(DatabaseEngine::MariaDb, "11").unwrap(),
        port: 3307,
        database: "myapp".into(),
        username: "root".into(),
        password: String::new(),
        options: Vec::new(),
        url_scheme: None,
        foreign_url: false,
    }
}

fn redis() -> ProjectCache {
    ProjectCache {
        engine: CacheEngine::Redis,
        image: cache_image(CacheEngine::Redis, "8").unwrap(),
        port: 6379,
        username: String::new(),
        password: String::new(),
        redis_database: None,
        options: Vec::new(),
        prefixes: CachePrefixes::Known(vec!["app-database-".into()]),
    }
}
