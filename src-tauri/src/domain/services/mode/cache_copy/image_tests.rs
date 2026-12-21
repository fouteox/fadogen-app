use super::super::copy_bench::{CopyBench, MEMBER_START_TIMEOUT, exec_in, silent_emitter};
use super::scripts::{client_program, server_program};
use super::*;
use crate::domain::units::catalog::ProjectCache;
use crate::infra::podman::CommandOutput;

/// One of the bench's two servers, addressed as a client of its own.
struct Cli<'a> {
    container: &'a str,
    engine: CacheEngine,
    port: u16,
    /// Empty for the stand-in, which plays a Fadogen installation.
    password: &'a str,
}

impl Cli<'_> {
    /// One command, each of its words a positional parameter.
    async fn execute(&self, words: &[&str]) -> CommandOutput {
        let mut script = Script::new();
        script
            .var("CLI", client_program(self.engine))
            .unwrap()
            .var("PORT", self.port.to_string())
            .unwrap()
            .var("REDIS_PASSWORD", self.password)
            .unwrap();
        for word in words {
            script.arg(word).unwrap();
        }
        script.line(
            "if [ -n \"$REDIS_PASSWORD\" ]; then REDISCLI_AUTH=$REDIS_PASSWORD \"$CLI\" -h \
                 127.0.0.1 -p \"$PORT\" \"$@\"; else \"$CLI\" -h 127.0.0.1 -p \"$PORT\" \"$@\"; fi",
        );
        exec_in(self.container, &script).await
    }

    async fn run(&self, words: &[&str]) -> String {
        let output = self.execute(words).await;
        assert!(
            output.success(),
            "{words:?} in {}: {}",
            self.container,
            output.stderr
        );
        output.stdout.trim().to_string()
    }

    /// Waits for the server to answer, which a container does not the
    /// instant it is started.
    async fn wait_ready(&self) {
        super::readiness::wait_for_pong(async || self.execute(&["PING"]).await)
            .await
            .unwrap_or_else(|last| panic!("{} never became ready: {last:?}", self.container));
    }
}

/// The project's cache as the catalog renders it for a member, and as
/// the project's `.env` names it.
fn bench_cache(engine: CacheEngine, major: &str, port: u16, prefixes: Vec<String>) -> ProjectCache {
    ProjectCache {
        engine,
        image: catalog::cache_image(engine, major).unwrap(),
        port,
        username: String::new(),
        password: "secret".into(),
        redis_database: None,
        options: vec![],
        prefixes: CachePrefixes::Known(prefixes),
    }
}

/// The member, exactly as the catalog renders it for a project.
async fn start_member(bench: &CopyBench, slug: &str, cache: &ProjectCache) {
    let spec = catalog::ProjectPodSpec {
        slug,
        path: "/tmp",
        webroot: "/tmp/public",
        server: crate::domain::projects::server::ProjectServer::Php,
        application_image: catalog::frankenphp_image("8.4").unwrap(),
        php_config: crate::domain::services::php::model::PhpConfig::default(),
        container_port: 18080,
        enabled: true,
        octane: false,
        volume_key: "test",
        host: Platform::MACOS_ARM64.pod_host(),
        database: None,
        cache: Some(cache),
        typesense: false,
        typesense_member: None,
        s3_endpoint: None,
        garage_member: None,
        reverb: None,
    };
    let (_, unit) = catalog::project_cache(&spec).unwrap();
    let mut command = tokio::process::Command::new("podman");
    command.args([
        "run",
        "--detach",
        "--network",
        &bench.network,
        "--name",
        &bench.member,
    ]);
    command.arg(unit.image.reference());
    if let Some(exec) = unit.exec {
        command.args(exec.split_whitespace());
    }
    assert!(command.output().await.unwrap().status.success());
}

/// The stand-in for the project's native instance: same engine and
/// major, started the way Fadogen starts the one it installs, no
/// authentication, which is what its `.env` expects there.
async fn start_native(bench: &CopyBench, engine: CacheEngine, major: &str, port: u16) {
    let mut command = tokio::process::Command::new("podman");
    command.args([
        "run",
        "--detach",
        "--network",
        &bench.network,
        "--name",
        &bench.native,
    ]);
    command.arg(catalog::cache_image(engine, major).unwrap().reference());
    command.args([server_program(engine), "--port", &port.to_string()]);
    assert!(command.output().await.unwrap().status.success());
}

fn start_bench(slug: &str, suffix: &str) -> CopyBench {
    CopyBench::start(
        catalog::project_cache_container_name(slug),
        suffix,
        format!("fadogen-cache-{suffix}"),
    )
}

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_redis_project_carries_its_cache_keys_across_both_switches() {
    carries_its_keys(CacheEngine::Redis).await;
}

#[tokio::test]
#[ignore = "requires an explicitly isolated Podman host; CI runs it"]
async fn a_valkey_project_carries_its_cache_keys_across_both_switches() {
    // The other engine ships its own client and server, and its image
    // its own shell: the scripts are written for both.
    carries_its_keys(CacheEngine::Valkey).await;
}

async fn carries_its_keys(engine: CacheEngine) {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
        Ok("1")
    );
    let dir = tempfile::tempdir().unwrap();
    let suffix = uuid::Uuid::new_v4().simple().to_string();
    let slug = format!("copy{}", &suffix[..8]);
    let major = catalog::highest_cache_major(engine);
    let port = 6379;
    let prefixes = vec!["app-database-".to_string(), "app_horizon:".to_string()];
    let bench = start_bench(&slug, &suffix);
    let cache = bench_cache(engine, major, port, prefixes.clone());
    start_member(&bench, &slug, &cache).await;
    start_native(&bench, engine, major, port).await;

    let member = Cli {
        container: &bench.member,
        engine,
        port,
        password: &cache.password,
    };
    let native = Cli {
        container: &bench.native,
        engine,
        port,
        password: "",
    };
    member.wait_ready().await;
    native.wait_ready().await;

    // The project's keys on the native side it is about to leave, of
    // every shape a Laravel application writes, beside another
    // project's under a prefix of its own. Laravel puts its cache on
    // logical database 1 and leaves its queues, its locks and its
    // Horizon keys on 0, so the project lives in two of them at once.
    native
        .run(&[
            "-n",
            "1",
            "SET",
            "app-database-laravel-cache-home",
            "the home page",
        ])
        .await;
    native
        .run(&[
            "-n",
            "1",
            "SET",
            "other-database-cache-home",
            "not ours either",
        ])
        .await;
    native
        .run(&["SETEX", "app-database-lock", "600", "held"])
        .await;
    native
        .run(&[
            "HSET",
            "app-database-users:1",
            "name",
            "Ada",
            "role",
            "admin",
        ])
        .await;
    native
        .run(&[
            "RPUSH",
            "app-database-queues:default",
            "first",
            "second",
            "third",
        ])
        .await;
    native
        .run(&["SET", "app_horizon:masters", "supervisor-1"])
        .await;
    native
        .run(&["SET", "other-database-cache-home", "not ours"])
        .await;

    let backups = dir.path().join("data-backups");
    let into_pod = CacheCopy {
        direction: CopyDirection::ToContainer,
        member: CacheMember {
            slug: &slug,
            engine,
            port,
            username: &cache.username,
            password: &cache.password,
            prefixes: &prefixes,
        },
        gateway: &bench.native,
        backup_dir: &backups,
        member_start_timeout: MEMBER_START_TIMEOUT,
        project_id: "test",
    };
    copy_cache(&bench, &into_pod, &silent_emitter())
        .await
        .expect("the keys cross into the member");

    // Every shape crossed, in both logical databases and TTLs and all,
    // and the other project's keys did not stay behind in the pod.
    assert_eq!(
        member
            .run(&["-n", "1", "GET", "app-database-laravel-cache-home"])
            .await,
        "the home page",
        "the cache database crossed too"
    );
    assert_eq!(
        member
            .run(&["-n", "1", "EXISTS", "other-database-cache-home"])
            .await,
        "0"
    );
    let ttl: i64 = member
        .run(&["TTL", "app-database-lock"])
        .await
        .parse()
        .unwrap();
    assert!((1..=600).contains(&ttl), "the TTL crossed: {ttl}");
    assert_eq!(
        member.run(&["HGET", "app-database-users:1", "role"]).await,
        "admin"
    );
    assert_eq!(
        member
            .run(&["LRANGE", "app-database-queues:default", "0", "-1"])
            .await,
        "first\nsecond\nthird"
    );
    assert_eq!(
        member.run(&["GET", "app_horizon:masters"]).await,
        "supervisor-1"
    );
    assert_eq!(
        member.run(&["EXISTS", "other-database-cache-home"]).await,
        "0",
        "another project's key does not stay in the pod"
    );
    assert!(
        !backups.join(format!("{slug}.to-container.rdb.gz")).exists(),
        "a successful copy leaves no backup behind"
    );

    // The project works in its pod, then comes back: what it wrote
    // there travels the other way, and the native instance keeps every
    // key that is not the project's.
    member
        .run(&["SET", "app-database-written-in-the-pod", "yes"])
        .await;
    member
        .run(&[
            "-n",
            "1",
            "SET",
            "app-database-laravel-cache-home",
            "rebuilt in the pod",
        ])
        .await;
    copy_cache(
        &bench,
        &CacheCopy {
            direction: CopyDirection::ToNative,
            ..into_pod
        },
        &silent_emitter(),
    )
    .await
    .expect("the keys cross back");

    assert_eq!(
        native
            .run(&["GET", "app-database-written-in-the-pod"])
            .await,
        "yes"
    );
    assert_eq!(
        native
            .run(&["-n", "1", "GET", "app-database-laravel-cache-home"])
            .await,
        "rebuilt in the pod",
        "the cache database came back on the one it left"
    );
    let ttl: i64 = native
        .run(&["TTL", "app-database-lock"])
        .await
        .parse()
        .unwrap();
    assert!((1..=600).contains(&ttl), "the TTL came back: {ttl}");
    assert_eq!(
        native.run(&["HGET", "app-database-users:1", "name"]).await,
        "Ada"
    );
    assert_eq!(
        native
            .run(&["LRANGE", "app-database-queues:default", "0", "-1"])
            .await,
        "first\nsecond\nthird"
    );
    assert_eq!(
        native.run(&["GET", "other-database-cache-home"]).await,
        "not ours",
        "another project's key stands through the copy"
    );
    assert_eq!(
        native
            .run(&["-n", "1", "GET", "other-database-cache-home"])
            .await,
        "not ours either",
        "in every logical database it holds"
    );
    assert_eq!(
        member
            .run(&["GET", "app-database-written-in-the-pod"])
            .await,
        "yes",
        "the source side is only ever read"
    );
}
