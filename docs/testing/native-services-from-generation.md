# Generated `.env` against the native services

What a generated project writes has to match what the native service runs on:
Typesense refuses an API key it was not started with, Garage refuses a request
signed with credentials it never imported, and the shared Reverb refuses a
client announcing an application it does not serve. Unit tests compare the
written block to the constants, which proves the two sides agree on paper.
These three qualifications prove it against what the services actually carry.

All three are opt-in, `#[ignore]` by default, and live in
`src-tauri/src/domain/projects/generation/steps/native_services_tests.rs`,
the Typesense and Garage ones in its `native_binaries.rs` submodule.

## What they need, and what they touch

Nothing installed. Each test fetches the service's own build from the metadata
endpoint the app uses, checks the published SHA-256 and caches the result under
`src-tauri/.fixtures`, keyed by version, so only the first run downloads
anything: about 36 MiB for Typesense, 15 MiB for Garage and 5 MiB for Reverb.
The Typesense and Garage binaries exist for macOS and Linux, on both
architectures, which is what lets a hosted runner execute these. None exists
for Windows, where a container mode pod carries both services as members, so
`native_binaries.rs` builds on macOS and Linux only and the Windows job of
`cross-target.yml` runs the Reverb test alone. Reverb is a Laravel application
rather than a binary, so it publishes one build for every platform and its
metadata carries no platform pair.

The Typesense and Garage tests then start their own instance, on ports taken
free at that moment, under a temporary directory erased when the test ends. The
Reverb one starts nothing at all: it reads the `.env` out of the published
archive. An existing installation is never read or contacted: not its binaries,
not its data directories, not its configuration, not its ports. Each instance is
killed on the way out, including when an assertion fails.

## Reproduce

All three run from `make test`, which is the normal way in. On a warm cache they
take about six seconds, measured on 2026-09-16.

To fill the cache without starting anything, which is also what makes a later
`make test` work offline:

```bash
make fixtures
```

That target fails if a published archive stops matching the checksum its
metadata carries, so it doubles as a check on the distribution itself. On a
cold cache it takes about five seconds, the three archives measured together on
2026-09-16.

```bash
make test-services
```

One at a time, from `src-tauri`:

```bash
FADOGEN_DISPOSABLE_TYPESENSE_TESTS=1 cargo test --lib scout_env_indexes_and_finds_a_document_in_the_native_typesense -- --ignored --nocapture
```

```bash
FADOGEN_DISPOSABLE_GARAGE_TESTS=1 cargo test --lib s3_env_writes_and_reads_a_file_in_the_native_garage -- --ignored --nocapture
```

```bash
FADOGEN_SERVICE_FIXTURES=1 cargo test --lib reverb_env_matches_the_published_application -- --ignored --nocapture
```

Without its environment variable a test fails on its first assertion rather
than running, which is what keeps a bare `cargo test -- --ignored` from
downloading builds and starting servers nobody asked for. The Reverb one, which
starts nothing, is gated on `FADOGEN_SERVICE_FIXTURES` alone. CI sets all three
in the `rust` jobs of `ci.yml` and `cross-target.yml`, right after `cargo test`.
The Linux one also restores `src-tauri/.fixtures` from a cache keyed on the
digest of the metadata files: a newly published version starts from an empty
directory rather than being served a stale build, and a rerun downloads
nothing.

## One at a time

`make test-services` passes `--test-threads=1`. Two of the tests start a server
and take ports, and the first parallel run showed the cost: a Garage starting
beside a Typesense exceeded the ten seconds `wait_for_ready` allows and failed
the initialization, intermittently. Serialising removes that class of failure
rather than papering over it with a longer wait, and costs about a second.

A machine loaded by something else can still cross that threshold. The bound
belongs to the app's own startup path, not to the test, so the benches live
with it instead of tuning production for their own comfort.

## What each one establishes

Typesense starts with the fixed `TYPESENSE_API_KEY` the manager passes, the way
the installed one is started. The test then reads the address and the key back out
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

Reverb is the one service whose credentials this repository does not choose. It
is a shared Laravel application serving a single app, and the `app_id`, key and
secret of that app come from the `.env` its published archive carries; the
manager starts it with `reverb:start` and passes none of them. The constants in
`reverb::model` are therefore a copy, and the test reads the published `.env`
and holds `reverb_env_values` to it, key by key. An archive that changes its
application makes this red instead of leaving generated projects unable to
connect.

## What they do not establish

That Laravel reads these variables. The tests address the services directly, so
they prove the values are the right ones, not that the framework picks them up.
A generated project remains the only way to see `Storage::disk('s3')` and Scout
use them, and that qualification stays manual.

For Reverb, neither that a client connects nor that the Proxy local passes the
WebSocket through. The test compares credentials on disk; it speaks no Pusher
protocol and starts no server, which would cost a PHP runtime and a WebSocket
client for a second copy of the same fact. That a generated project broadcasts
an event its browser receives stays a manual qualification. The host side has
its own guard: `the_reverb_block_serves_the_host_a_generated_project_addresses`,
in `caddy::caddyfile`, checks that a block is mounted on that name and reaches
the port Reverb runs on. The two sides cannot name different hosts in the first
place: both compose it through `shared_service_host` from the subdomain
constant.
