//! Opt-in qualification of the generated `.env` against the native services
//! it addresses.
//!
//! Each test fetches the service's own binary the way the app does, starts a
//! throwaway instance on free loopback ports under a temporary directory with
//! the arguments the service's manager passes, then reaches it using nothing
//! but the values the generation writes. A key or a port that disagreed with
//! the running service fails here instead of in a user's project.
//!
//! Nothing has to be installed for this to run, and nothing of an existing
//! installation is read or touched: not its binaries, not its data
//! directories, not its configuration, not its ports.

use super::packages::{bucket_name, env_value, reverb_env_values, s3_env_values, scout_env_values};
use crate::domain::services::garage::model::{GARAGE_KEY_NAME, GarageConfig};
use crate::domain::services::garage::{buckets, config, initializer};
use crate::domain::services::mode::env_services::{Dialect, lookup};
use crate::domain::services::singleton::ServiceMetadata;
use crate::domain::services::typesense::model::TYPESENSE_API_KEY;
use crate::infra::http::reqwest;
use crate::infra::paths;
use crate::infra::{
    BINARIES_BASE_URL, DOWNLOAD_TIMEOUT, binary_download_url, create_download_client,
    extract_archive, fetch_json, set_executable,
};
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

type HmacSha256 = Hmac<Sha256>;

/// Puts a published build on disk without anyone installing anything: the
/// archive and the checksum are the app's own, so the qualification runs the
/// build a user would get. `expected_entry` is a file the archive must carry
/// at its root, and doubles as the cache hit.
///
/// The result is cached under `src-tauri/.fixtures`, keyed by version, so a
/// second run and a CI with a warm cache pay no download. Extraction stages
/// under a process-specific name and is renamed into place, so two tests
/// fetching at once cannot publish half a directory.
async fn cached_archive(service: &str, metadata: ServiceMetadata, expected_entry: &str) -> PathBuf {
    let cache = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".fixtures");
    let install = cache.join(format!("{service}-{}", metadata.latest));
    let entry = install.join(expected_entry);
    if entry.exists() {
        return install;
    }

    std::fs::create_dir_all(&cache).expect("the fixture cache directory");
    let archive_url = binary_download_url(&metadata.filename);
    let client = create_download_client(DOWNLOAD_TIMEOUT).expect("a download client");
    let bytes = client
        .get(&archive_url)
        .send()
        .await
        .unwrap_or_else(|e| panic!("{archive_url} must be reachable: {e}"))
        .error_for_status()
        .unwrap_or_else(|e| panic!("{archive_url} must be served: {e}"))
        .bytes()
        .await
        .expect("the archive body");
    assert_eq!(
        hex::encode(Sha256::digest(&bytes)),
        metadata.sha256,
        "the {service} archive must match the checksum its metadata publishes"
    );

    let staging = format!("{service}-{}-{}", metadata.latest, std::process::id());
    let archive = cache.join(format!("{staging}.tar.gz"));
    std::fs::write(&archive, &bytes).expect("the downloaded archive");
    extract_archive(&archive, &cache, &staging, false).expect("the archive must extract");
    let _ = std::fs::remove_file(&archive);
    if std::fs::rename(cache.join(&staging), &install).is_err() {
        // Another process published the same version first.
        let _ = std::fs::remove_dir_all(cache.join(&staging));
    }
    assert!(
        entry.exists(),
        "the {service} archive must carry {expected_entry} at its root"
    );
    install
}

/// The binary of a service published per platform, ready to run.
async fn service_binary(service: &str, binary_name: &str) -> PathBuf {
    let metadata_url = format!(
        "{BINARIES_BASE_URL}/metadata-{service}-{}-{}.json",
        paths::platform_name(),
        paths::arch_name()
    );
    let metadata: ServiceMetadata = fetch_json(&metadata_url, DOWNLOAD_TIMEOUT)
        .await
        .unwrap_or_else(|e| {
            panic!("the {service} metadata must be reachable at {metadata_url}: {e}")
        });

    let binary = cached_archive(service, metadata, binary_name)
        .await
        .join(binary_name);
    set_executable(&binary).expect("the binary must be executable");
    binary
}

/// The published Reverb application. It is a Laravel project rather than a
/// binary, so its archive is one build for every platform and its metadata
/// comes from the service's own fetch, `v` prefix stripped like the app does.
async fn published_reverb_application() -> PathBuf {
    let metadata = crate::domain::services::reverb::download::fetch_metadata()
        .await
        .expect("the Reverb metadata must be reachable");
    cached_archive("reverb", metadata, ".env").await
}

/// Fills the fixture cache without starting anything, and reports a published
/// build whose archive no longer matches the checksum its metadata carries.
///
/// A warm cache short-circuits the download, so this is a fetch on a cold one
/// and a no-op afterwards. `make fixtures` runs it, and CI relies on the same
/// cache being restored before the benches below.
#[tokio::test]
#[ignore = "downloads the published service builds"]
async fn published_service_builds_land_in_the_fixture_cache() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    for (service, binary_name) in [("typesense", "typesense-server"), ("garage", "garage")] {
        let binary = service_binary(service, binary_name).await;
        assert!(binary.exists(), "{service} must be cached at {binary:?}");
    }

    let reverb = published_reverb_application().await;
    assert!(reverb.exists(), "Reverb must be cached at {reverb:?}");
}

/// The credentials a generated project announces have to be the ones the shared
/// Reverb serves, and nothing in this repository starts that server with them:
/// they travel with the published archive, in the `.env` its own Laravel
/// application reads. Typesense and Garage need no equivalent — the app passes
/// their key on the command line, so the repository is already the authority.
///
/// This reads that file out of the published build and holds the constants to
/// it, so an archive that changes its application makes a test red rather than
/// a generated project silently unable to connect.
#[tokio::test]
#[ignore = "downloads the published Reverb application"]
async fn reverb_env_matches_the_published_application() {
    assert_eq!(
        std::env::var("FADOGEN_SERVICE_FIXTURES").as_deref(),
        Ok("1")
    );

    let application = published_reverb_application().await;
    let published = std::fs::read_to_string(application.join(".env"))
        .expect("the published Reverb must carry the .env it is started with");
    let generated = reverb_env_values();

    for key in ["REVERB_APP_ID", "REVERB_APP_KEY", "REVERB_APP_SECRET"] {
        // Read through the app's own dotenv parser, which follows phpdotenv:
        // the published file is one Laravel loads, so it is read here the way
        // the server that starts on it reads it.
        let served = lookup(&published, key, Dialect::Laravel)
            .unwrap_or_else(|| panic!("the published .env must declare {key}"));
        assert_eq!(
            env_value(&generated, key),
            served,
            "the generated {key} must be the one the published Reverb serves"
        );
    }
}

/// A loopback port free at the moment of the call. The listener closes before
/// the service binds it, so this is a hint rather than a reservation, which
/// is enough for a test that owns the only instance asking for it.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("a loopback port must be bindable")
        .local_addr()
        .expect("a bound listener must have an address")
        .port()
}

/// Asserts a response succeeded and returns its body, keeping the status and
/// the body together in the failure message.
async fn succeeds(response: reqwest::Response, what: &str) -> String {
    let status = response.status();
    let body = response.text().await.unwrap_or_default();
    assert!(status.is_success(), "{what} failed: HTTP {status} {body}");
    body
}

/// A Typesense started for a single test, killed and erased when it ends.
struct DisposableTypesense {
    child: Child,
    dir: tempfile::TempDir,
    api_port: u16,
}

impl Drop for DisposableTypesense {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl DisposableTypesense {
    /// Starts the fixture binary the way [`crate::domain::services::typesense::manager`]
    /// starts the installed one, fixed API key included, and returns once its
    /// health endpoint answers.
    async fn start() -> Self {
        let binary = service_binary("typesense", "typesense-server").await;

        let dir = tempfile::tempdir().expect("a temporary directory");
        let data_dir = dir.path().join("data");
        std::fs::create_dir_all(&data_dir).expect("the data directory");
        let log = std::fs::File::create(dir.path().join("server.log")).expect("the log file");
        let api_port = free_port();

        let child = Command::new(&binary)
            .args([
                format!("--data-dir={}", data_dir.display()),
                format!("--api-key={TYPESENSE_API_KEY}"),
                format!("--api-port={api_port}"),
                format!("--peering-port={}", free_port()),
                "--api-address=127.0.0.1".to_string(),
                "--peering-address=127.0.0.1".to_string(),
            ])
            .stdout(Stdio::from(log.try_clone().expect("the log file handle")))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("Typesense must spawn");

        let server = Self {
            child,
            dir,
            api_port,
        };
        server.wait_healthy().await;
        server
    }

    async fn wait_healthy(&self) {
        let client = reqwest::Client::new();
        let health = format!("http://127.0.0.1:{}/health", self.api_port);
        for _ in 0..100 {
            if let Ok(response) = client.get(&health).send().await
                && response.status().is_success()
            {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "Typesense never answered on {health}. Server log:\n{}",
            self.log()
        );
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("server.log")).unwrap_or_default()
    }
}

#[tokio::test]
#[ignore = "requires an installed Typesense; starts a throwaway instance"]
async fn scout_env_indexes_and_finds_a_document_in_the_native_typesense() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_TYPESENSE_TESTS").as_deref(),
        Ok("1")
    );

    let server = DisposableTypesense::start().await;

    // The address and the key below come from the generated block alone.
    let values = scout_env_values(false, server.api_port);
    let base = format!(
        "{}://{}:{}",
        env_value(&values, "TYPESENSE_PROTOCOL"),
        env_value(&values, "TYPESENSE_HOST"),
        env_value(&values, "TYPESENSE_PORT"),
    );
    let key = env_value(&values, "TYPESENSE_API_KEY");
    let client = reqwest::Client::new();

    succeeds(
        client
            .post(format!("{base}/collections"))
            .header("X-TYPESENSE-API-KEY", key)
            .json(&serde_json::json!({
                "name": "qualification",
                "fields": [{ "name": "title", "type": "string" }],
            }))
            .send()
            .await
            .expect("the collection request must reach the server"),
        "creating the collection",
    )
    .await;

    succeeds(
        client
            .post(format!("{base}/collections/qualification/documents"))
            .header("X-TYPESENSE-API-KEY", key)
            .json(&serde_json::json!({ "id": "1", "title": "fadogen" }))
            .send()
            .await
            .expect("the indexing request must reach the server"),
        "indexing the document",
    )
    .await;

    let search =
        format!("{base}/collections/qualification/documents/search?q=fadogen&query_by=title");
    let found = succeeds(
        client
            .get(&search)
            .header("X-TYPESENSE-API-KEY", key)
            .send()
            .await
            .expect("the search request must reach the server"),
        "searching the collection",
    )
    .await;

    let hits: serde_json::Value = serde_json::from_str(&found).expect("a JSON search response");
    let ids: Vec<&str> = hits["hits"]
        .as_array()
        .expect("the response carries a hits array")
        .iter()
        .filter_map(|hit| hit["document"]["id"].as_str())
        .collect();
    assert_eq!(ids, ["1"], "the indexed document must come back: {found}");

    // A key the server does not know is refused, so the assertions above
    // cannot pass against a server that accepts anything.
    let refused = client
        .get(&search)
        .header("X-TYPESENSE-API-KEY", "not-the-native-key")
        .send()
        .await
        .expect("the refused request must reach the server");
    assert_eq!(refused.status().as_u16(), 401);
}

/// An S3 port whose derived RPC and admin neighbours are free too: Garage
/// binds the trio, and [`GarageConfig::derived_ports`] fixes their spacing.
fn free_s3_port() -> u16 {
    for _ in 0..50 {
        let candidate = free_port();
        let Ok((rpc, admin)) = GarageConfig::derived_ports(candidate) else {
            continue;
        };
        if [rpc, admin]
            .iter()
            .all(|port| std::net::TcpListener::bind(("127.0.0.1", *port)).is_ok())
        {
            return candidate;
        }
    }
    panic!("no free adjacent port trio for Garage");
}

/// A Garage cluster started for a single test, killed and erased when it ends.
struct DisposableGarage {
    child: Child,
    dir: tempfile::TempDir,
    binary: PathBuf,
    config_path: PathBuf,
    s3_port: u16,
}

impl Drop for DisposableGarage {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl DisposableGarage {
    /// Renders a `garage.toml` under a temporary directory, starts the fixture
    /// binary on it and runs the app's own cluster initialization,
    /// which imports the fixed key and allows it to create buckets.
    async fn start() -> Self {
        let binary = service_binary("garage", "garage").await;

        let dir = tempfile::tempdir().expect("a temporary directory");
        let config_path = dir.path().join("garage.toml");
        let s3_port = free_s3_port();
        let rpc_secret = config::generate_rpc_secret().expect("an RPC secret");
        config::generate_config_at(&config_path, &dir.path().join("data"), s3_port, &rpc_secret)
            .expect("the throwaway garage.toml");

        let log = std::fs::File::create(dir.path().join("server.log")).expect("the log file");
        let child = Command::new(&binary)
            .args([
                "-c",
                config_path.to_str().expect("a UTF-8 config path"),
                "server",
            ])
            .stdout(Stdio::from(log.try_clone().expect("the log file handle")))
            .stderr(Stdio::from(log))
            .spawn()
            .expect("Garage must spawn");

        let server = Self {
            child,
            dir,
            binary,
            config_path,
            s3_port,
        };
        // The initialization waits for the node to answer, so nothing else here
        // polls for readiness.
        if let Err(e) =
            initializer::initialize_cluster_at(&server.binary, &server.config_path).await
        {
            panic!(
                "the throwaway cluster must initialize: {e}. Server log:\n{}",
                server.log()
            );
        }
        server
    }

    /// Runs a Garage CLI command against this cluster and returns its stdout.
    fn cli(&self, args: &[&str]) -> String {
        let output = Command::new(&self.binary)
            .args([
                "-c",
                self.config_path.to_str().expect("a UTF-8 config path"),
            ])
            .args(args)
            .output()
            .expect("the Garage CLI must run");
        assert!(
            output.status.success(),
            "garage {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).to_string()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.path().join("server.log")).unwrap_or_default()
    }
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC takes a key of any size");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

fn signing_key(secret_key: &str, date_stamp: &str, region: &str) -> Vec<u8> {
    let date = hmac_sha256(
        format!("AWS4{secret_key}").as_bytes(),
        date_stamp.as_bytes(),
    );
    let regional = hmac_sha256(&date, region.as_bytes());
    let service = hmac_sha256(&regional, b"s3");
    hmac_sha256(&service, b"aws4_request")
}

/// An S3 client built from nothing but a generated `.env` block: endpoint,
/// region, credentials and bucket are read back out of it, so a wrong value
/// fails the request instead of passing unnoticed.
///
/// It signs with AWS Signature V4, like
/// [`crate::domain::integrations::providers::scaleway`] does for its own
/// credential check. The mechanism is not shared with it: that path signs a
/// different request and serves a production credential validation this
/// qualification does not exercise.
struct GeneratedS3 {
    client: reqwest::Client,
    endpoint: String,
    region: String,
    access_key: String,
    secret_key: String,
    bucket: String,
}

impl GeneratedS3 {
    fn from_env_block(values: &[(&'static str, String)]) -> Self {
        assert_eq!(
            env_value(values, "AWS_USE_PATH_STYLE_ENDPOINT"),
            "true",
            "the block must ask for path-style addressing: Garage declares no root_domain"
        );
        Self {
            client: reqwest::Client::new(),
            endpoint: env_value(values, "AWS_ENDPOINT").to_string(),
            region: env_value(values, "AWS_DEFAULT_REGION").to_string(),
            access_key: env_value(values, "AWS_ACCESS_KEY_ID").to_string(),
            secret_key: env_value(values, "AWS_SECRET_ACCESS_KEY").to_string(),
            bucket: env_value(values, "AWS_BUCKET").to_string(),
        }
    }

    /// The same client with a secret the cluster never imported, to prove the
    /// requests below are actually authenticated.
    fn with_wrong_secret(&self) -> Self {
        Self {
            client: self.client.clone(),
            endpoint: self.endpoint.clone(),
            region: self.region.clone(),
            access_key: self.access_key.clone(),
            secret_key: "0".repeat(self.secret_key.len()),
            bucket: self.bucket.clone(),
        }
    }

    fn request(
        &self,
        method: reqwest::Method,
        object: &str,
        body: &[u8],
    ) -> reqwest::RequestBuilder {
        let host = self
            .endpoint
            .split_once("://")
            .expect("the endpoint carries a scheme")
            .1;
        let path = format!("/{}/{object}", self.bucket);
        let now = chrono::Utc::now();
        let date_stamp = now.format("%Y%m%d").to_string();
        let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
        let payload_hash = hex::encode(Sha256::digest(body));

        let canonical_headers =
            format!("host:{host}\nx-amz-content-sha256:{payload_hash}\nx-amz-date:{amz_date}\n");
        let signed_headers = "host;x-amz-content-sha256;x-amz-date";
        let canonical_request = format!(
            "{method}\n{path}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}",
            method = method.as_str()
        );
        let scope = format!("{date_stamp}/{}/s3/aws4_request", self.region);
        let string_to_sign = format!(
            "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
            hex::encode(Sha256::digest(canonical_request.as_bytes()))
        );
        let signature = hex::encode(hmac_sha256(
            &signing_key(&self.secret_key, &date_stamp, &self.region),
            string_to_sign.as_bytes(),
        ));

        self.client
            .request(method, format!("{}{path}", self.endpoint))
            .header("x-amz-content-sha256", payload_hash)
            .header("x-amz-date", amz_date)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
                    self.access_key
                ),
            )
            .body(body.to_vec())
    }
}

#[tokio::test]
#[ignore = "requires an installed Garage; starts a throwaway cluster"]
async fn s3_env_writes_and_reads_a_file_in_the_native_garage() {
    assert_eq!(
        std::env::var("FADOGEN_DISPOSABLE_GARAGE_TESTS").as_deref(),
        Ok("1")
    );

    let server = DisposableGarage::start().await;
    let bucket = bucket_name("https://qualification.dev.localhost");

    buckets::ensure_bucket_at(&server.binary, &server.config_path, &bucket)
        .await
        .expect("the bucket must be provisioned");
    // Twice: a project regenerated under the same name meets an existing
    // bucket, which `bucket create` refuses like any other failure.
    buckets::ensure_bucket_at(&server.binary, &server.config_path, &bucket)
        .await
        .expect("provisioning an existing bucket must succeed");

    let info = server.cli(&["bucket", "info", &bucket]);
    assert!(
        info.contains(GARAGE_KEY_NAME),
        "the imported key must be granted on the bucket: {info}"
    );

    let s3 = GeneratedS3::from_env_block(&s3_env_values(server.s3_port, &bucket));
    let written = succeeds(
        s3.request(reqwest::Method::PUT, "qualification.txt", b"fadogen")
            .send()
            .await
            .expect("the upload must reach the cluster"),
        "writing the object",
    )
    .await;
    assert!(written.is_empty(), "a successful PUT returns no body");

    let read = succeeds(
        s3.request(reqwest::Method::GET, "qualification.txt", b"")
            .send()
            .await
            .expect("the download must reach the cluster"),
        "reading the object back",
    )
    .await;
    assert_eq!(read, "fadogen");

    // A secret the cluster never imported is refused, so the two calls above
    // cannot pass against a cluster that accepts anything.
    let refused = s3
        .with_wrong_secret()
        .request(reqwest::Method::GET, "qualification.txt", b"")
        .send()
        .await
        .expect("the refused request must reach the cluster");
    assert_eq!(refused.status().as_u16(), 403);
}
