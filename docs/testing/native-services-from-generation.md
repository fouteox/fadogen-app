# Generated `.env` against the native services

What a generated project writes has to match what the native service runs on:
Typesense refuses an API key it was not started with, and Garage refuses a
request signed with credentials it never imported. Unit tests compare the
written block to the constants, which proves the two sides agree on paper.
These two qualifications prove it against the running services.

Both are opt-in, `#[ignore]` by default, and live in
`src-tauri/src/domain/projects/generation/steps/native_services_tests.rs`.

## What they need, and what they touch

Nothing installed. Each test fetches the service's own binary from the metadata
endpoint the app uses, checks the published SHA-256 and caches the result under
`src-tauri/.fixtures`, keyed by version, so only the first run downloads
anything: about 36 MiB for Typesense and 15 MiB for Garage. The binaries exist
for macOS and Linux, on both architectures, which is what lets a hosted runner
execute these.

Each test then starts its own instance, on ports taken free at that moment,
under a temporary directory erased when the test ends. An existing installation
is never read or contacted: not its binaries, not its data directories, not its
configuration, not its ports. The instance is killed on the way out, including
when an assertion fails.

## Reproduce

Both run from `make test`, which is the normal way in. On a warm cache the pair
takes about three and a half seconds.

To fill the cache without starting anything, which is also what makes a later
`make test` work offline:

```bash
make fixtures
```

That target fails if a published archive stops matching the checksum its
metadata carries, so it doubles as a check on the distribution itself. On a
cold cache it takes about seven seconds.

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

Without its environment variable a test fails on its first assertion rather
than running, which is what keeps a bare `cargo test -- --ignored` from
downloading binaries and starting servers nobody asked for. CI sets both in the
`rust` job, right after `cargo test`, and caches `src-tauri/.fixtures` under a
key made of the digest of the metadata files: a newly published version misses
the cache rather than being served a stale binary, and a rerun downloads
nothing.

## One at a time

`make test-services` passes `--test-threads=1`. Each test starts a server and
takes ports, and the first parallel run showed the cost: a Garage starting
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

## What they do not establish

That Laravel reads these variables. Both tests address the services directly,
so they prove the values are the right ones, not that the framework picks them
up. A generated project remains the only way to see `Storage::disk('s3')` and
Scout use them, and that qualification stays manual.
