//! Opt-in qualification of the generation against the real Composer and the
//! real Laravel.
//!
//! The orchestration tests replay scripted answers, so they say which commands
//! leave and in what order, never whether Composer accepts them or whether
//! Laravel reads what the generation wrote. This bench fetches PHP and Composer
//! the way the app does, runs the app's own [`LaravelPipeline`] in a temporary
//! directory, then reads the project back through the values it wrote.
//!
//! Nothing has to be installed for this to run, and nothing of an existing
//! installation is read or touched: every process the pipeline starts gets a
//! home under the temporary directory, and the bench leaves nothing behind but
//! the fixture cache.

use super::published_fixtures::{
    cached_archive, fixture_cache, published_frankenphp, published_php_cli,
};
use super::scaffold::build_scaffold_args;
use crate::domain::projects::DevMode;
use crate::domain::projects::generation::model::{
    Authentication, CreateLaravelProjectRequest, Database, JsPackageManager,
    OutdatedDatastoreChoices, QueueBackend, QueueService, StarterKit, TestingFramework,
};
use crate::domain::projects::generation::pipeline::{EnvServicePorts, LaravelPipeline};
use crate::domain::projects::generation::process::{
    CommandRunner, GenerationTooling, SpawningCommands,
};
use crate::domain::projects::generation::scripted_commands::silent_emitter;
use crate::domain::services::mode::env_services::{Dialect, lookup};
use crate::domain::services::singleton::ServiceMetadata;
use crate::shared::event_emitter::EventEmitter;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

type Result<T> = crate::domain::projects::error::Result<T>;

const PHP_VERSION: &str = "8.4";
const PROJECT_NAME: &str = "qualification";
const APP_URL: &str = "https://qualification.dev.localhost";
/// Handed to the pipeline as a value, the way the command resolves it ahead of
/// the generation: nothing here asks the network which Bun is the latest.
const BUN_VERSION: &str = "1.4.2";

/// The search path of every child: the system directories, where `git` and
/// `unzip` live on macOS and on the CI runner alike. The inherited one names
/// the user's own tools, which Composer walks when it looks for an executable.
const SYSTEM_PATH: &str = "/usr/bin:/bin:/usr/sbin:/sbin";

/// The step name [`super::js_deps::install_js_deps`] runs its command under.
const JS_DEPS_STEP: &str = "js-deps";
/// The step name the packages of Echo are installed under, once declared.
const REVERB_JS_STEP: &str = "packages:reverb-js";
/// The step names of [`super::post_install::post_install`], in its order.
const POST_ROOT_PACKAGE_INSTALL_STEP: &str = "post-root-package-install";
const KEY_GENERATE_STEP: &str = "key:generate";

/// Lockfiles planted in the scaffolded project before the post-install, the
/// way a starter kit ships its own: `laravel/laravel` carries none, and the
/// removal would otherwise have nothing to remove.
const STRAY_LOCKFILES: [&str; 2] = ["package-lock.json", "yarn.lock"];

/// Inherited variables no child may see: they would hand Composer the
/// machine's credentials and git the machine's configuration.
const WITHHELD_PREFIXES: [&str; 2] = ["COMPOSER_", "GIT_"];

/// One command the pipeline handed to the runner, as it was about to leave.
struct Launched {
    step: String,
    args: Vec<String>,
    cwd: Option<PathBuf>,
}

/// The real process runner, with every child confined to the bench.
///
/// It hands each command to [`SpawningCommands`] after narrowing the search
/// path of a child the tooling gives none to the system, and pointing its home,
/// Composer's home and the temporary files at the bench's own directory,
/// and Composer's download cache at the fixture cache, so a second run pays no
/// network for the packages. It also keeps what it launched, so the bench can
/// hold the scaffold to the arguments the app builds.
///
/// The JavaScript installs are the commands it answers instead of starting:
/// `vp` comes from no published fixture and writes to its own directories, so
/// those steps are left to a bench of its own. A starter kit's own hook is told
/// to skip its JavaScript side for the same reason, through the variable the
/// Laravel installer sets under `--no-node`.
struct ConfinedCommands {
    home: PathBuf,
    composer_cache: PathBuf,
    launched: Mutex<Vec<Launched>>,
}

impl ConfinedCommands {
    fn confine(&self, cmd: &mut Command) {
        for (name, _) in std::env::vars_os() {
            if WITHHELD_PREFIXES
                .iter()
                .any(|prefix| name.to_string_lossy().starts_with(prefix))
            {
                cmd.env_remove(&name);
            }
        }
        if !cmd.get_envs().any(|(name, _)| name == "PATH") {
            cmd.env("PATH", SYSTEM_PATH);
        }
        cmd.env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("TMPDIR", self.home.join("tmp"))
            .env("COMPOSER_HOME", self.home.join("composer"))
            .env("COMPOSER_CACHE_DIR", &self.composer_cache)
            // A cloud session runs as root, where Composer started by a kit's
            // hook refuses to go on without this.
            .env("COMPOSER_ALLOW_SUPERUSER", "1")
            .env("LARAVEL_INSTALLER_NO_NODE", "1");
    }

    /// The step names, in the order their commands were handed over.
    fn steps(&self) -> Vec<String> {
        self.launched
            .lock()
            .expect("the launch record")
            .iter()
            .map(|launched| launched.step.clone())
            .collect()
    }

    /// The directory each command was to run in, with the step it belongs to.
    fn working_dirs(&self) -> Vec<(String, Option<PathBuf>)> {
        self.launched
            .lock()
            .expect("the launch record")
            .iter()
            .map(|launched| (launched.step.clone(), launched.cwd.clone()))
            .collect()
    }

    /// The arguments of every command handed over under `step`.
    fn args_of(&self, step: &str) -> Vec<Vec<String>> {
        self.launched
            .lock()
            .expect("the launch record")
            .iter()
            .filter(|launched| launched.step == step)
            .map(|launched| launched.args.clone())
            .collect()
    }
}

impl CommandRunner for ConfinedCommands {
    async fn run(
        &self,
        mut cmd: Command,
        step_name: &str,
        emitter: Option<&EventEmitter>,
    ) -> Result<String> {
        self.launched
            .lock()
            .expect("the launch record")
            .push(Launched {
                step: step_name.to_string(),
                args: cmd
                    .get_args()
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect(),
                cwd: cmd.get_current_dir().map(Path::to_path_buf),
            });
        if step_name == POST_ROOT_PACKAGE_INSTALL_STEP {
            let project = cmd.get_current_dir().expect("the project directory");
            for lockfile in STRAY_LOCKFILES {
                std::fs::write(project.join(lockfile), "{}").expect("a stray lockfile");
            }
        }
        if [JS_DEPS_STEP, REVERB_JS_STEP].contains(&step_name) {
            return Ok(String::new());
        }
        self.confine(&mut cmd);
        SpawningCommands.run(cmd, step_name, emitter).await
    }
}

/// The published Composer. Its archive carries a single file named `composer`.
async fn published_composer() -> PathBuf {
    crate::infra::paths::init_fixture_app_data_dir();
    let published = crate::domain::services::composer::download::fetch_metadata()
        .await
        .expect("the Composer metadata must be reachable");
    let metadata = ServiceMetadata {
        latest: published.latest,
        sha256: published.sha256,
        filename: published.filename,
    };
    cached_archive("composer", metadata, "composer")
        .await
        .join("composer")
}

/// The tooling of a generation, laid out under `root` the way the app lays it
/// out under its data directory. The PHP CLI stays in the fixture cache, and
/// Composer is copied under the name the app installs it as.
async fn disposable_tooling(root: &Path) -> GenerationTooling {
    let php_cli = published_php_cli(PHP_VERSION).await;
    let composer = published_composer().await;

    let bin = root.join("bin");
    let php_config_dir =
        crate::infra::paths::php_config_dir_in(&root.join("config").join("php"), PHP_VERSION);
    std::fs::create_dir_all(&bin).expect("the bin directory");
    std::fs::create_dir_all(&php_config_dir).expect("the PHP config directory");
    let composer_phar = bin.join("composer.phar");
    std::fs::copy(&composer, &composer_phar).expect("composer.phar");

    // What the app's shims answer inside a project, for the programs that look
    // these commands up themselves.
    let shims = root.join("shims");
    std::fs::create_dir_all(&shims).expect("the shims directory");
    let php = format!("'{}'", php_cli.display());
    for (name, command) in [
        ("php", php.clone()),
        ("composer", format!("{php} '{}'", composer_phar.display())),
    ] {
        let shim = shims.join(name);
        std::fs::write(&shim, format!("#!/bin/sh\nexec {command} \"$@\"\n")).expect("a shim");
        crate::infra::set_executable(&shim).expect("an executable shim");
    }

    GenerationTooling {
        path: search_path([shims]),
        php_version: PHP_VERSION.into(),
        php_cli,
        php_config_dir,
        composer_phar,
        vp: None,
        server_cert: root.join("certs").join("server.pem"),
        server_key: root.join("certs").join("server-key.pem"),
    }
}

/// `dirs` ahead of [`SYSTEM_PATH`].
fn search_path(dirs: impl IntoIterator<Item = PathBuf>) -> OsString {
    std::env::join_paths(dirs.into_iter().chain(std::env::split_paths(SYSTEM_PATH)))
        .expect("a search path")
}

/// A plain Laravel on SQLite, Bun and PHPUnit. Generation pins Bun in
/// `packageManager`, and SQLite migrates without any service.
fn qualification_request(parent_dir: &Path) -> CreateLaravelProjectRequest {
    CreateLaravelProjectRequest {
        directory: parent_dir.to_string_lossy().into_owned(),
        project_name: PROJECT_NAME.into(),
        php_version: PHP_VERSION.into(),
        mode: DevMode::Native,
        database: Database::Sqlite,
        starter_kit: StarterKit::None,
        custom_starter_kit_repo: String::new(),
        authentication: Authentication::Native,
        volt: false,
        testing_framework: TestingFramework::Phpunit,
        js_package_manager: JsPackageManager::Bun,
        queue_service: QueueService::None,
        queue_backend: QueueBackend::Redis,
        task_scheduler: false,
        reverb: false,
        octane: false,
        scout: false,
        s3_storage: false,
        outdated_datastore_choices: OutdatedDatastoreChoices::default(),
    }
}

const NO_SERVICE_PORTS: EnvServicePorts = EnvServicePorts {
    db_port: None,
    db_server_version: None,
    redis_port: None,
    typesense_port: None,
    garage_s3_port: None,
    garage_in_pod: false,
};

/// A pipeline ready to run in a temporary directory, which goes with `dir`.
struct Bench {
    dir: tempfile::TempDir,
    parent_dir: PathBuf,
    pipeline: LaravelPipeline<ConfinedCommands>,
}

impl Bench {
    /// `request` is moved to the directory of the bench, wherever it named.
    async fn new(mut request: CreateLaravelProjectRequest, service_ports: EnvServicePorts) -> Self {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let parent_dir = dir.path().join("projects");
        let home = dir.path().join("home");
        for path in [&parent_dir, &home.join("tmp")] {
            std::fs::create_dir_all(path).expect("the bench directories");
        }
        request.directory = parent_dir.to_string_lossy().into_owned();
        let pipeline = LaravelPipeline {
            runner: ConfinedCommands {
                home,
                composer_cache: fixture_cache().join("composer-cache"),
                launched: Mutex::new(Vec::new()),
            },
            tooling: disposable_tooling(&dir.path().join("app-data")).await,
            request,
            emitter: silent_emitter(),
            service_ports,
            step_offset: 0,
            app_url: APP_URL.into(),
            skip_service_migrations: false,
            native_database: None,
            bun_version: Some(BUN_VERSION.into()),
        };
        Self {
            dir,
            parent_dir,
            pipeline,
        }
    }
}

#[tokio::test]
#[ignore = "downloads PHP, Composer and a Laravel project; needs the network"]
async fn a_laravel_project_generated_by_the_real_toolchain_migrates_on_what_was_written() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_GENERATION_TESTS").as_deref(),
        Ok("1")
    );

    let request = qualification_request(Path::new(""));
    let (package, dev) = request.resolve_composer_package();
    let expected_scaffold: Vec<String> = build_scaffold_args(package, PROJECT_NAME, dev)
        .into_iter()
        .map(str::to_string)
        .collect();
    let Bench {
        dir,
        parent_dir,
        pipeline,
    } = Bench::new(request, NO_SERVICE_PORTS).await;

    // A refused scaffold or a failed migration stops the pipeline, which then
    // removes the project: reaching the assertions below already says the real
    // Composer took the arguments and the real Laravel migrated.
    let project = pipeline
        .run(&parent_dir)
        .await
        .expect("the generation must complete against the real toolchain");
    assert_eq!(project, parent_dir.join(PROJECT_NAME));

    // The scaffold left with the arguments the app builds, after the phar.
    let scaffolds = pipeline.runner.args_of("scaffold");
    let [scaffold] = scaffolds.as_slice() else {
        panic!("exactly one scaffold must leave: {scaffolds:?}");
    };
    assert_eq!(
        scaffold[1..],
        expected_scaffold,
        "the scaffold must carry build_scaffold_args"
    );

    // The .env is read through the app's own dotenv parser, which follows
    // phpdotenv: the way the Laravel that starts on this file reads it.
    let env = std::fs::read_to_string(project.join(".env")).expect("the generated .env");
    let value = |key: &str| {
        lookup(&env, key, Dialect::Laravel)
            .unwrap_or_else(|| panic!("the generated .env must declare {key}"))
    };
    assert_eq!(value("APP_URL"), APP_URL);
    assert_eq!(value("DB_CONNECTION"), "sqlite");
    assert_eq!(
        value("VITE_DEV_SERVER_CERT"),
        pipeline.tooling.server_cert.to_string_lossy()
    );

    // `post-root-package-install` copies the .env and `key:generate` fills it,
    // in that order: reversed, there is no file to write the key into.
    let steps = pipeline.runner.steps();
    let position = |step: &str| {
        steps
            .iter()
            .position(|launched| launched == step)
            .unwrap_or_else(|| panic!("{step} must have been launched: {steps:?}"))
    };
    assert!(
        position(POST_ROOT_PACKAGE_INSTALL_STEP) < position(KEY_GENERATE_STEP),
        "the .env must be copied before the key is generated: {steps:?}"
    );
    let app_key = value("APP_KEY");
    assert!(
        app_key
            .strip_prefix("base64:")
            .is_some_and(|key| !key.is_empty()),
        "the application key must be set: {app_key:?}"
    );

    // Laravel itself reports the migrations, from nothing but that .env.
    let status = pipeline
        .runner
        .run(
            pipeline
                .tooling
                .artisan_command(&project, &["migrate:status", "--no-ansi"]),
            "migrate:status",
            None,
        )
        .await
        .expect("Laravel must read the migrations table back");
    assert!(
        status.contains("create_users_table") && status.contains("Ran"),
        "the migrations must have run: {status}"
    );
    assert!(
        !status.contains("Pending"),
        "no migration may be left pending: {status}"
    );
    assert!(
        project.join("database").join("database.sqlite").exists(),
        "the SQLite database must sit where the .env default points"
    );

    // The lockfiles planted before the post-install are gone with every other
    // one, and the manager the request names is the one package.json pins.
    for lockfile in [
        "package-lock.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
    ] {
        assert!(
            !project.join(lockfile).exists(),
            "{lockfile} must be gone before the JavaScript install"
        );
    }
    let package: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(project.join("package.json")).expect("the package.json"),
    )
    .expect("a JSON package.json");
    assert_eq!(package["packageManager"], format!("bun@{BUN_VERSION}"));
    assert_eq!(
        pipeline.runner.args_of(JS_DEPS_STEP),
        [["install"]],
        "the JavaScript install must be asked for exactly once"
    );

    // Every command ran inside the bench, and Composer kept its home there.
    for (step, cwd) in pipeline.runner.working_dirs() {
        let cwd = cwd.expect("every command sets its directory");
        assert!(
            cwd.starts_with(dir.path()),
            "{step} ran outside the bench, in {cwd:?}"
        );
    }
    assert!(
        pipeline.runner.home.join("composer").is_dir(),
        "Composer must have used the home the bench gave it"
    );
    assert!(
        pipeline.runner.composer_cache.join("files").is_dir(),
        "Composer must have cached its downloads under the fixture cache"
    );
}

/// The React kit with every package whose install starts a program of its own:
/// `install:broadcasting` starts Composer, `octane:install` looks FrankenPHP up
/// on the search path and downloads one when it finds none, and Scout's engine
/// needs a client Scout does not require.
#[tokio::test]
#[ignore = "downloads PHP, FrankenPHP, Composer and a starter kit; needs the network"]
async fn a_react_kit_generated_with_reverb_octane_and_scout_is_finished_and_boots() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_GENERATION_TESTS").as_deref(),
        Ok("1")
    );

    let request = CreateLaravelProjectRequest {
        starter_kit: StarterKit::React,
        reverb: true,
        octane: true,
        scout: true,
        ..qualification_request(Path::new(""))
    };
    let ports = EnvServicePorts {
        typesense_port: Some(8108),
        ..NO_SERVICE_PORTS
    };
    let Bench {
        dir: _dir,
        parent_dir,
        mut pipeline,
    } = Bench::new(request, ports).await;
    let frankenphp = published_frankenphp(PHP_VERSION).await;
    let shims = pipeline.tooling.path.clone();
    pipeline.tooling.path =
        search_path(std::iter::once(frankenphp).chain(std::env::split_paths(&shims)));

    let project = pipeline
        .run(&parent_dir)
        .await
        .expect("the generation must complete against the real toolchain");
    let json = |name: &str| -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(project.join(name)).expect(name)).expect(name)
    };
    let composer = json("composer.json");

    // The kit declares a hook, which ran: it leaves none behind, and removes
    // the script that asked which features to keep. The end state alone would
    // not tell, `composer require` replaying the same command later on.
    assert_eq!(pipeline.runner.args_of("kit-hook").len(), 1);
    assert_eq!(
        composer["extra"]["laravel"]["installer"]["post-create-project"],
        serde_json::json!([]),
        "the hook of the kit must have finished it"
    );
    assert!(!project.join("chisel.php").exists());

    // `install:broadcasting` reached a Composer, and the front end code it
    // wrote imports a package that is declared.
    assert!(composer["require"]["laravel/reverb"].is_string());
    let entry = std::fs::read_to_string(project.join("resources/js/app.tsx")).expect("app.tsx");
    assert!(entry.contains("from '@laravel/echo-react'"), "{entry}");
    assert!(json("package.json")["devDependencies"]["@laravel/echo-react"].is_string());
    assert_eq!(pipeline.runner.args_of(REVERB_JS_STEP), [["install"]]);

    // Octane found the FrankenPHP of the search path instead of downloading
    // one into the project.
    let env = std::fs::read_to_string(project.join(".env")).expect("the generated .env");
    assert_eq!(
        lookup(&env, "OCTANE_SERVER", Dialect::Laravel).as_deref(),
        Some("frankenphp")
    );
    assert!(!project.join("frankenphp").exists());

    // Laravel boots on the result and builds both clients it was asked for.
    let resolved = pipeline
        .runner
        .run(
            pipeline.tooling.artisan_command(
                &project,
                &[
                    "tinker",
                    "--execute=echo app(Laravel\\Scout\\EngineManager::class)->engine()::class, ' ', \
                     Illuminate\\Support\\Facades\\Broadcast::connection()::class;",
                ],
            ),
            "tinker",
            None,
        )
        .await
        .expect("Laravel must build the Scout engine and the broadcaster");
    assert!(resolved.contains("TypesenseEngine"), "{resolved}");
    assert!(resolved.contains("PusherBroadcaster"), "{resolved}");
}
