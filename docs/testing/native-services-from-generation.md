# Generated `.env` against the native services

What a generated project writes has to match what the native service runs on:
Typesense refuses an API key it was not started with, and Garage refuses a
request signed with credentials it never imported. Unit tests compare the
written block to the constants, which proves the two sides agree on paper.
These two qualifications prove it against the running services.

Both are opt-in, `#[ignore]` by default, and live in
`src-tauri/src/domain/projects/generation/steps/native_services_tests.rs`.

## What they touch

Each test starts its own instance of the service, on ports taken free at that
moment, under a temporary directory erased when the test ends. It uses the
installed binary and nothing else of the installation: not its data directory,
not its configuration, not its ports. The user's own Typesense and Garage are
never contacted, started or stopped, and the test kills its instance on the way
out, including when an assertion fails.

## Reproduce

Prerequisites: the service installed from the app, so its binary exists under
the shared binary directory, plus the repository's normal Rust test setup. Both
tests run in about a second.

Typesense:

```bash
cd src-tauri && FADOGEN_DISPOSABLE_TYPESENSE_TESTS=1 cargo test --lib scout_env_indexes_and_finds_a_document_in_the_native_typesense -- --ignored --nocapture
```

Garage:

```bash
cd src-tauri && FADOGEN_DISPOSABLE_GARAGE_TESTS=1 cargo test --lib s3_env_writes_and_reads_a_file_in_the_native_garage -- --ignored --nocapture
```

Without the environment variable the test fails on its first assertion rather
than running, which is what keeps `cargo test -- --ignored` from starting
servers nobody asked for.

## What each one establishes

Typesense starts with the fixed `TYPESENSE_API_KEY` the manager passes, the way
the installed one starts. The test then reads the address and the key back out
of the block `scout_env_values` writes, creates a collection, indexes a
document and searches for it. A key or a port that disagreed with the running
service fails here. A last request with a key the server does not know must
come back `401`, so the test cannot pass against a server that accepts
anything.

Garage renders its `garage.toml` through `config::generate_config_at` and runs
`initializer::initialize_cluster_at`, the app's own initialization, which
imports the fixed key and allows it to create buckets. The test then calls
`buckets::ensure_bucket_at` twice, since a project regenerated under the same
name meets a bucket that already exists and `bucket create` refuses it like any
other failure, and reads `garage bucket info` to see the key granted on it.
Finally it writes an object and reads it back through the endpoint, region,
credentials and bucket of the block `s3_env_values` writes, signing with AWS
Signature V4. A request signed with a secret the cluster never imported must
come back `403`.

## What they do not establish

That Laravel reads these variables. Both tests address the services directly,
so they prove the values are the right ones, not that the framework picks them
up. A generated project remains the only way to see `Storage::disk('s3')` and
Scout use them, and that qualification stays manual.
