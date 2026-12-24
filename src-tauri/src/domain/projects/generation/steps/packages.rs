use crate::domain::projects::error::ProjectError;
use crate::domain::projects::generation::env_editor::update_env_file;
use crate::domain::projects::generation::model::{CreateLaravelProjectRequest, QueueService};
use crate::domain::projects::generation::pipeline::EnvServicePorts;
use crate::domain::projects::generation::process::{CommandRunner, GenerationTooling};
use crate::domain::projects::generation::steps::{echo, env_config};
use crate::domain::services::caddy::shared_service_host;
use crate::domain::services::garage::bucket_name::dot_reserved_affixes;
use crate::domain::services::garage::buckets;
use crate::domain::services::garage::model::{
    GARAGE_ACCESS_KEY_ID, GARAGE_DEFAULT_S3_PORT, GARAGE_REGION, GARAGE_SECRET_ACCESS_KEY,
};
use crate::domain::services::reverb::model::{
    REVERB_APP_ID, REVERB_APP_KEY, REVERB_APP_SECRET, REVERB_PROXY_SUBDOMAIN,
};
use crate::domain::services::typesense::model::{TYPESENSE_API_KEY, TYPESENSE_DEFAULT_PORT};
use crate::shared::event_emitter::EventEmitter;
use std::path::Path;

type Result<T> = crate::domain::projects::error::Result<T>;

/// The client Scout's Typesense engine needs, which Scout only suggests, and
/// the HTTP client that one discovers.
pub(crate) const TYPESENSE_CLIENT: [&str; 2] = ["typesense/typesense-php", "php-http/curl-client"];

/// Updates the project .env file, wrapping IO errors into GenerationFailed.
pub(crate) async fn update_project_env(
    project_path: &Path,
    values: &[(&'static str, String)],
    step: &str,
) -> Result<()> {
    let refs: Vec<(&str, &str)> = values.iter().map(|(k, v)| (*k, v.as_str())).collect();
    update_env_file(&project_path.join(".env"), &refs)
        .await
        .map_err(|e| ProjectError::GenerationFailed {
            step: step.into(),
            detail: e.to_string(),
        })
}

pub async fn install_packages(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
    emitter: &EventEmitter,
) -> Result<()> {
    if request.queue_service == QueueService::Horizon {
        install_horizon(runner, tooling, project_path, emitter).await?;
    }

    if request.reverb {
        install_reverb(runner, tooling, request, project_path, emitter).await?;
    }

    if request.octane {
        install_octane(runner, tooling, project_path, emitter).await?;
    }

    if request.scout {
        install_scout(
            runner,
            tooling,
            request,
            ports,
            project_path,
            app_url,
            emitter,
        )
        .await?;
    }

    if request.s3_storage {
        install_s3_storage(runner, tooling, ports, project_path, app_url, emitter).await?;
    }

    Ok(())
}

pub(crate) async fn install_horizon(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = tooling.composer_command(
        project_path,
        &["require", "laravel/horizon", "--no-interaction"],
    );
    runner.run(cmd, "packages:horizon", Some(emitter)).await?;

    let cmd = tooling.artisan_command(project_path, &["horizon:install", "--no-interaction"]);
    runner
        .run(cmd, "packages:horizon-install", Some(emitter))
        .await?;
    Ok(())
}

/// Runs Laravel's broadcasting installer for Reverb and declares the packages
/// its front end code imports. Returns whether the project has a
/// `package.json`, whose packages are then still to install.
///
/// The command starts Composer by itself, and announces a success when it
/// finds none: it is handed the app's own.
pub(crate) async fn install_broadcasting(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<bool> {
    let composer = format!("--composer={}", tooling.composer_phar.display());
    let cmd = tooling.artisan_command(
        project_path,
        &[
            "install:broadcasting",
            "--reverb",
            "--without-node",
            &composer,
            "--no-interaction",
        ],
    );
    runner.run(cmd, "packages:reverb", Some(emitter)).await?;
    echo::declare_packages(project_path)
}

async fn install_reverb(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    request: &CreateLaravelProjectRequest,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let javascript = install_broadcasting(runner, tooling, project_path, emitter).await?;
    update_project_env(project_path, &reverb_env_values(), "packages:reverb-env").await?;
    if javascript {
        let cmd = tooling.js_command(request.js_package_manager, project_path, &["install"]);
        runner.run(cmd, "packages:reverb-js", Some(emitter)).await?;
    }
    Ok(())
}

pub(crate) async fn install_octane(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    project_path: &Path,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = tooling.composer_command(
        project_path,
        &["require", "laravel/octane", "--no-interaction"],
    );
    runner.run(cmd, "packages:octane", Some(emitter)).await?;

    let cmd = tooling.artisan_command(
        project_path,
        &["octane:install", "--server=frankenphp", "--no-interaction"],
    );
    runner
        .run(cmd, "packages:octane-install", Some(emitter))
        .await?;
    Ok(())
}

/// The project's Garage bucket, derived from the same slug as its database.
///
/// S3 bucket names are 3 to 63 characters. The slug is already bounded to 63,
/// and a one- or two-character slug is completed by `.0`. A slug carrying an
/// affix the naming rules reserve has hyphens turned into dots by
/// [`dot_reserved_affixes`], which keeps its length but for two slugs of
/// under 25 characters that it closes with `.0`.
///
/// No slug carries a dot, so no other project's bucket can ever be the same:
/// turning the dots of a dotted bucket back into hyphens gives its own slug.
/// The `.0` forms are the only ones this does not undo, and the slugs it
/// would give, `a-0` or `sthree-s3alias-0`, keep a bucket without that end.
pub(super) fn bucket_name(app_url: &str) -> String {
    let slug = env_config::project_slug(app_url);
    if slug.len() < 3 {
        return format!("{slug}.0");
    }
    dot_reserved_affixes(&slug)
}

/// The S3 block written to the project's `.env`: the keys that address the
/// native Garage, and the project's choice of it as its default disk.
pub(super) fn s3_env_values(s3_port: u16, bucket: &str) -> Vec<(&'static str, String)> {
    let mut values = vec![("FILESYSTEM_DISK", "s3".into())];
    values.extend(garage_env_values(s3_port, bucket));
    values
}

/// The keys that address the native Garage, the same for every project but
/// its bucket: what the Garage page offers to copy, and what
/// [`s3_env_values`] writes for a new project.
///
/// The endpoint is the native Garage on loopback rather than its
/// `s3.dev.localhost` proxy: the address holds without the Proxy local and
/// without its internal CA. Garage declares no `root_domain`, so buckets are
/// only addressable path-style.
pub fn garage_env_values(s3_port: u16, bucket: &str) -> Vec<(&'static str, String)> {
    vec![
        ("AWS_ACCESS_KEY_ID", GARAGE_ACCESS_KEY_ID.into()),
        ("AWS_SECRET_ACCESS_KEY", GARAGE_SECRET_ACCESS_KEY.into()),
        ("AWS_DEFAULT_REGION", GARAGE_REGION.into()),
        ("AWS_BUCKET", bucket.into()),
        ("AWS_ENDPOINT", format!("http://127.0.0.1:{s3_port}")),
        ("AWS_USE_PATH_STYLE_ENDPOINT", "true".into()),
    ]
}

/// The Reverb block written to the project's `.env`.
///
/// The shared native Reverb serves a single application: the credentials are
/// the ones it was published with, not credentials of the project's own, which
/// would name an application the server does not have.
///
/// The address is the Proxy local's, unlike the Garage and Typesense blocks
/// which reach loopback directly: the client here is the browser, which opens
/// the WebSocket from a page served over HTTPS, and only this name carries a
/// certificate from the local CA. It is composed by the same function the
/// Caddyfile mounts its block with, so the two cannot name different hosts.
/// Vite runs on the host and reads this `.env`, so `VITE_REVERB_*` follow it
/// by interpolation (ADR 0018).
pub(crate) fn reverb_env_values() -> Vec<(&'static str, String)> {
    vec![
        ("REVERB_APP_ID", REVERB_APP_ID.into()),
        ("REVERB_APP_KEY", REVERB_APP_KEY.into()),
        ("REVERB_APP_SECRET", REVERB_APP_SECRET.into()),
        ("REVERB_HOST", shared_service_host(REVERB_PROXY_SUBDOMAIN)),
        ("REVERB_PORT", "443".into()),
        ("REVERB_SCHEME", "https".into()),
    ]
}

/// The Scout block written to the project's `.env`: the keys that address
/// the native Typesense, the project's choice of indexing through its queue,
/// and the prefix of its collections. Every project shares the server, and a
/// collection is named after its model: the slug keeps two projects' apart.
pub(super) fn scout_env_values(
    queue_enabled: bool,
    typesense_port: u16,
    app_url: &str,
) -> Vec<(&'static str, String)> {
    let mut values = typesense_env_values(typesense_port);
    values.push(("SCOUT_QUEUE", queue_enabled.to_string()));
    values.push((
        "SCOUT_PREFIX",
        format!("{}_", env_config::project_slug(app_url)),
    ));
    values
}

/// The keys that address the native Typesense through Scout, the same for
/// every project: what the Typesense page offers to copy, and what
/// [`scout_env_values`] writes for a new project.
///
/// The API key is the one the native Typesense process is started with, and
/// the port is the installed service's, so the project addresses the server
/// that actually listens.
pub fn typesense_env_values(typesense_port: u16) -> Vec<(&'static str, String)> {
    vec![
        ("SCOUT_DRIVER", "typesense".into()),
        ("TYPESENSE_API_KEY", TYPESENSE_API_KEY.into()),
        ("TYPESENSE_HOST", "127.0.0.1".into()),
        ("TYPESENSE_PORT", typesense_port.to_string()),
        ("TYPESENSE_PROTOCOL", "http".into()),
    ]
}

async fn install_scout(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    request: &CreateLaravelProjectRequest,
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
    emitter: &EventEmitter,
) -> Result<()> {
    let mut args = vec!["require", "laravel/scout"];
    args.extend(TYPESENSE_CLIENT);
    args.push("--no-interaction");
    let cmd = tooling.composer_command(project_path, &args);
    runner.run(cmd, "packages:scout", Some(emitter)).await?;

    let cmd = tooling.artisan_command(
        project_path,
        &[
            "vendor:publish",
            "--provider=Laravel\\Scout\\ScoutServiceProvider",
        ],
    );
    runner
        .run(cmd, "packages:scout-publish", Some(emitter))
        .await?;

    let values = scout_env_values(
        request.queue_service != QueueService::None,
        ports.typesense_port.unwrap_or(TYPESENSE_DEFAULT_PORT),
        app_url,
    );
    update_project_env(project_path, &values, "packages:scout-env").await?;

    Ok(())
}

async fn install_s3_storage(
    runner: &impl CommandRunner,
    tooling: &GenerationTooling,
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
    emitter: &EventEmitter,
) -> Result<()> {
    let cmd = tooling.composer_command(
        project_path,
        &[
            "require",
            "league/flysystem-aws-s3-v3",
            "^3.0",
            "--with-all-dependencies",
            "--no-interaction",
        ],
    );
    runner.run(cmd, "packages:s3", Some(emitter)).await?;

    configure_garage(ports, project_path, app_url).await
}

pub(crate) async fn configure_garage(
    ports: &EnvServicePorts,
    project_path: &Path,
    app_url: &str,
) -> Result<()> {
    // The project's storage exists before its .env points at it. The native
    // Garage is installed and started by the pre-pipeline plan, and the key
    // it imports is allowed to create buckets.
    let bucket = bucket_name(app_url);
    // Where the pod will carry Garage itself there is no native one to ask:
    // the member's initialization creates the bucket this `.env` names.
    if !ports.garage_in_pod {
        buckets::ensure_project_bucket(&bucket).await.map_err(|e| {
            ProjectError::GenerationFailed {
                step: "packages:s3-bucket".into(),
                detail: e.to_string(),
            }
        })?;
    }

    let values = s3_env_values(
        ports.garage_s3_port.unwrap_or(GARAGE_DEFAULT_S3_PORT),
        &bucket,
    );
    update_project_env(project_path, &values, "packages:s3-env").await?;

    Ok(())
}

/// Reads one key back out of a generated block. Test-only: production writes
/// the whole block and never reads a single key from it.
#[cfg(test)]
pub(super) fn env_value<'a>(values: &'a [(&'static str, String)], key: &str) -> &'a str {
    values
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, v)| v.as_str())
        .unwrap_or_else(|| panic!("missing key {key}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::services::garage::bucket_name::validate_bucket_name;

    #[test]
    fn bucket_name_follows_the_project_hostname() {
        assert_eq!(bucket_name("https://myapp.dev.localhost"), "myapp");
        assert_eq!(bucket_name("https://my-app-2.dev.localhost"), "my-app-2");
    }

    #[test]
    fn a_short_slug_gets_a_dotted_bucket_no_other_slug_can_reach() {
        // S3 bucket names are 3 to 63 characters. No slug carries a dot, so
        // `a.0` can never be the bucket of another project, the project
        // `a-app` included.
        for (slug, bucket) in [("a", "a.0"), ("ab", "ab.0"), ("a-app", "a-app")] {
            let name = bucket_name(&format!("https://{slug}.dev.localhost"));
            assert_eq!(name, bucket);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
        }
    }

    fn bucket_of(slug: &str) -> String {
        bucket_name(&format!("https://{slug}.dev.localhost"))
    }

    #[test]
    fn a_reserved_affix_turns_its_last_hyphen_into_a_dot() {
        for (slug, bucket) in [
            ("xn--abc", "xn-.abc"),
            ("sthree-shop", "sthree.shop"),
            ("amzn-s3-demo-shop", "amzn-s3-demo.shop"),
            ("photos-s3alias", "photos.s3alias"),
            ("shop--ol-s3", "shop--ol.s3"),
            ("shop--x-s3", "shop--x.s3"),
            ("shop--table-s3", "shop--table.s3"),
            ("sthree-photos-s3alias", "sthree.photos.s3alias"),
        ] {
            let name = bucket_of(slug);
            assert_eq!(name, bucket);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
        }
    }

    #[test]
    fn the_label_a_dot_opens_is_dotted_in_turn_when_it_starts_with_xn() {
        // A dot opens a new label, and no label may start with `xn--`.
        for (slug, bucket) in [
            ("sthree-xn--abc", "sthree.xn-.abc"),
            ("amzn-s3-demo-xn--abc", "amzn-s3-demo.xn-.abc"),
            ("xn--xn--abc", "xn-.xn-.abc"),
            ("sthree-xn--abc-s3alias", "sthree.xn-.abc.s3alias"),
            ("xn--xn--x-s3", "xn-.xn-.x.s3"),
            ("sthree-xn---s3alias", "sthree.xn.-.s3alias"),
        ] {
            let name = bucket_of(slug);
            assert_eq!(name, bucket);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
        }
    }

    #[test]
    fn a_prefix_and_a_suffix_that_touch_close_the_bucket_with_a_zero() {
        // The prefix's dot and the suffix's dot would be adjacent, which no
        // bucket name allows: the suffix's hyphen goes and `.0` closes the
        // name, a form only a short slug otherwise gets.
        for (slug, bucket) in [
            ("sthree--s3alias", "sthree.s3alias.0"),
            ("amzn-s3-demo--s3alias", "amzn-s3-demo.s3alias.0"),
        ] {
            let name = bucket_of(slug);
            assert_eq!(name, bucket);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
        }
    }

    #[test]
    fn an_xn_prefix_touching_a_suffix_gives_its_dot_to_its_other_hyphen() {
        for (slug, bucket) in [
            ("xn---s3alias", "xn.-.s3alias"),
            ("xn--xn---s3alias", "xn-.xn.-.s3alias"),
        ] {
            let name = bucket_of(slug);
            assert_eq!(name, bucket);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
        }
    }

    #[test]
    fn a_full_length_slug_of_chained_prefixes_touching_a_suffix_keeps_its_length() {
        let slug = format!("sthree-{}-s3alias", "xn--".repeat(12));
        assert_eq!(slug.len(), 63);
        assert_eq!(
            env_config::project_slug(&format!("https://{slug}.dev.localhost")),
            slug
        );

        let name = bucket_of(&slug);
        assert_eq!(name.len(), 63);
        assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
    }

    #[test]
    fn a_valid_or_short_slug_keeps_its_bucket() {
        for (slug, bucket) in [
            ("myapp", "myapp"),
            ("my-app-2", "my-app-2"),
            ("my-xn--app", "my-xn--app"),
            ("s3alias", "s3alias"),
            ("a", "a.0"),
            ("ab", "ab.0"),
        ] {
            assert_eq!(bucket_of(slug), bucket);
        }
    }

    #[test]
    fn a_full_length_slug_with_a_reserved_suffix_keeps_its_length() {
        let slug = format!("{}--table-s3", "a".repeat(63 - "--table-s3".len()));
        assert_eq!(
            env_config::project_slug(&format!("https://{slug}.dev.localhost")),
            slug
        );

        let name = bucket_of(&slug);
        assert_eq!(name.len(), 63);
        assert_eq!(validate_bucket_name(&name), Ok(()), "{name}");
    }

    #[test]
    fn distinct_slugs_never_share_a_bucket() {
        let slugs = [
            "a",
            "ab",
            "a-0",
            "ab-0",
            "a-app",
            "abc",
            "xn--abc",
            "xn-abc",
            "xn---s3alias",
            "xn--s3alias",
            "sthree-shop",
            "sthree-shop-2",
            "sthree--s3alias",
            "sthree-s3alias",
            "sthree-s3alias-0",
            "amzn-s3-demo-shop",
            "amzn-s3-demo--s3alias",
            "photos-s3alias",
            "photos-s3alias-2",
            "s3alias",
            "shop--ol-s3",
            "shop--x-s3",
            "shop--table-s3",
            "sthree-photos-s3alias",
            "xn--x-s3",
            "sthree-xn--abc",
            "sthree-xn--s3alias",
            "sthree-xn---s3alias",
            "xn--xn--abc",
            "xn--xn--x-s3",
            "xn--xn---s3alias",
        ];
        let buckets: std::collections::HashSet<String> =
            slugs.iter().map(|slug| bucket_of(slug)).collect();
        assert_eq!(buckets.len(), slugs.len(), "{buckets:?}");
        for name in &buckets {
            assert_eq!(validate_bucket_name(name), Ok(()), "{name}");
        }
    }

    #[test]
    fn every_slug_made_of_affixes_gets_its_own_valid_bucket() {
        let tokens = [
            "xn--",
            "sthree-",
            "amzn-s3-demo-",
            "-s3alias",
            "--ol-s3",
            "--x-s3",
            "--table-s3",
            "s3alias",
            "-",
            "a",
            "0",
        ];
        let mut words = vec![String::new()];
        for _ in 0..4 {
            let longer: Vec<String> = words
                .iter()
                .flat_map(|word| tokens.iter().map(move |token| format!("{word}{token}")))
                .collect();
            words.extend(longer);
        }

        let mut owners = std::collections::HashMap::new();
        for word in words {
            let slug = env_config::project_slug(&format!("https://{word}.dev.localhost"));
            let name = bucket_of(&slug);
            assert_eq!(validate_bucket_name(&name), Ok(()), "{slug} gives {name}");
            if let Some(other) = owners.insert(name.clone(), slug.clone()) {
                assert_eq!(other, slug, "both give {name}");
            }
        }
    }

    #[test]
    fn s3_env_points_at_the_native_garage_on_loopback() {
        // The port is the installed service's, not the 3900 default.
        let values = s3_env_values(3910, "myapp");

        assert_eq!(env_value(&values, "AWS_ENDPOINT"), "http://127.0.0.1:3910");
        assert_eq!(env_value(&values, "AWS_DEFAULT_REGION"), GARAGE_REGION);
        assert_eq!(
            env_value(&values, "AWS_ACCESS_KEY_ID"),
            GARAGE_ACCESS_KEY_ID
        );
        assert_eq!(
            env_value(&values, "AWS_SECRET_ACCESS_KEY"),
            GARAGE_SECRET_ACCESS_KEY
        );
        assert_eq!(env_value(&values, "AWS_BUCKET"), "myapp");
        assert_eq!(env_value(&values, "AWS_USE_PATH_STYLE_ENDPOINT"), "true");
        assert_eq!(env_value(&values, "FILESYSTEM_DISK"), "s3");
    }

    #[test]
    fn reverb_env_carries_the_shared_server_credentials_and_its_proxy_host() {
        let values = reverb_env_values();

        // The native Reverb serves exactly one application, the one its own
        // `.env` declares: a project announcing anything else is refused.
        assert_eq!(env_value(&values, "REVERB_APP_ID"), REVERB_APP_ID);
        assert_eq!(env_value(&values, "REVERB_APP_KEY"), REVERB_APP_KEY);
        assert_eq!(env_value(&values, "REVERB_APP_SECRET"), REVERB_APP_SECRET);

        // The name the Proxy local serves Reverb on, and the only one its
        // internal CA issues a certificate for.
        assert_eq!(env_value(&values, "REVERB_HOST"), "reverb.dev.localhost");
        assert_eq!(env_value(&values, "REVERB_PORT"), "443");
        assert_eq!(env_value(&values, "REVERB_SCHEME"), "https");
    }

    #[test]
    fn scout_env_carries_the_native_typesense_key_and_port() {
        // The port is the installed service's, not the 8108 default.
        let values = scout_env_values(false, 8109, "https://myapp.dev.localhost");

        assert_eq!(env_value(&values, "TYPESENSE_API_KEY"), TYPESENSE_API_KEY);
        assert_eq!(env_value(&values, "TYPESENSE_PORT"), "8109");
    }

    #[test]
    fn scout_prefixes_the_project_collections_with_its_slug() {
        // Two projects indexing a model of the same name would otherwise
        // share one Typesense collection.
        let values = scout_env_values(false, 8108, "https://my-app-2.dev.localhost");
        assert_eq!(env_value(&values, "SCOUT_PREFIX"), "my-app-2_");

        // What the Typesense page offers any project to copy names none.
        assert!(
            !typesense_env_values(8108)
                .iter()
                .any(|(key, _)| *key == "SCOUT_PREFIX")
        );
    }
}
