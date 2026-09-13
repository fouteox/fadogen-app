# Site secret publication

This first backend slice prepares and publishes **APP_SECRET** for an existing
production site on a provisioned, directly reachable server. It does not mount
secrets in ordinary deployments: `deploy_http_site` still requires an HTTP image
without secrets, persistent volumes or migrations. There is no secret-management
screen yet.

## Application boundary

The registered Tauri commands are:

- `generate_site_app_secret(server_id, site_id)`: generate 32 random bytes encoded
  as 64 hexadecimal characters, persist the immutable emission in the signed,
  encrypted team blob, broadcast that update and return only the emission UUID.
- `get_site_app_secret_status(server_id, site_id)`: return `missing`, `ready`,
  `concurrentIssuances` or `recoveryRequired`. `ready` identifies an emission that
  can be published; it does not assert that a container consumes it.
- `publish_site_app_secret(server_id, site_id)`: re-read the persisted emission,
  publish it over pinned SSH as `deploy`, and return only its Podman name.
- `declare_site_secret_incident(scope, kind)`: append an incident. Disclosure,
  process compromise and deployment channel incidents name a site, a host
  compromise names its server, and a provider credential names the VPS provider
  integration holding it. A provider incident covers every server linked to that
  integration, including servers detached after the declaration. The incident
  blocks subsequent issuance and publication for the affected scope. It does not
  freeze a running workload, revoke credentials or settle a recovery.

All four require a team administrator. No raw value crosses this IPC boundary;
`Team` remains redacted and debug formatting of a secret value is redacted too.
Members still cryptographically hold the encrypted team payload as specified by
ADR 0008; the command permissions are not a cryptographic exclusion of members.

## Persistence and publication

Each emission stores its UUID, site, value, observed team generation, incident
IDs and all observed predecessor emissions in one atomic CRDT leaf. Emissions
and incidents accumulate under separate UUIDs; a stale update cannot delete them
or rewrite an existing record. Concurrent emissions remain visible and block
publication until an administrator emits a new value after observing both
branches. All older values remain available for future recovery and retirement.
Issuance refuses a new emission once the site already has 4,096 earlier ones,
the most predecessors the publisher accepts in one request, rather than
persisting a value that could never be published.

Compaction can leave two devices with histories that no longer merge. The sync
listener then keeps one side's bytes, yet neither side loses emissions or
incidents. The winning device adds the loser's records, and a losing device
holding records the winner lacks re-signs them onto the winner's snapshot
instead of adopting it verbatim.

The remote name includes the site UUID and the emission UUID. The publisher
sends the value through SSH stdin and then Podman stdin. It neither interpolates
values in argv nor stages them in a remote file. Code uploads are unique to an
invocation and removed afterwards. Podman owns the durable secret object.

The publisher holds the same deployment lock as deployment, key installation
and site removal. It rejects missing or removing registrations and stale or
concurrent attempts to advance the current emission. Every replay inspects the
actual secret, including its exact name and value; an existing object with a
different value fails. There is no `--replace` and no automatic deletion of old
names. A crash between object creation and the atomic metadata commit can be
retried. Server metadata contains only identifiers and causal/exposure data.

See the Podman 5.4.2 manuals for
[stdin creation](https://docs.podman.io/en/v5.4.2/markdown/podman-secret-create.1.html)
and [exact-value inspection](https://docs.podman.io/en/v5.4.2/markdown/podman-secret-inspect.1.html).

## Deliberate recovery boundary

Initial publication and replacement are refused once the team generation is
nonzero or a relevant incident exists. Rotating SSH keys cannot settle that
condition. This conservative first slice has no recovery acknowledgement or
trusted-host reset; even a previously exposed team without an existing site
secret cannot generate one through this path. Affected sites with existing
emissions keep the team's `rotation_required` flag set.

These checks act on the locally known team state. They do not provide the
cross-device recovery lease, workload/traffic freeze, deployment-channel
reconciliation, trusted-image restoration or persistent-state audit of ADR 0023.
A disconnected client cannot know a newly declared remote incident. Consequently,
normal deployment mounts remain disabled until that protocol is implemented.

APP_KEY migration, database credentials, third-party credentials, preview
secret sets, authenticated rotation probes and retirement/garbage collection
remain separate work. No existing secret is deleted by this implementation.

## Local verification

The [OrbStack controller](deployment-orbstack.md) additionally executes
`site_secrets_over_real_ssh` in its disposable Debian 13 VM. It sends 8 MiB of
stdin while the SSH server emits 4 MiB before reading, verifying concurrent
channel drainage and EOF. It then exercises the real publisher and Podman:

- replay, conflicting values and stale emissions;
- non-root file mounts, old/new consumer isolation and container recreation;
- absence of values from process environment, OCI metadata and publication files;
- refusal after site removal begins.

Only fixture consumers are removed, followed by their unreferenced secret
objects. The controller deletes the VM and its ephemeral SSH keys. The ordinary
SSH/HTTPS deployment and CA-offline VM reboot remain part of the same run.

Rust tests cover encrypted persistence, IPC/debug redaction, concurrent CRDT
issuance and incidents, immutable history, administrator permissions and recovery
blocking. They also cover provider incidents across an integration's servers, the
issuance limit and site-secret records crossing an unmergeable reconciliation.
Python tests inject the object/metadata crash boundary and exercise input
validation, the predecessor limit against the request bound, collision handling
and redacted command diagnostics.

## Results — 2026-09-12

The full local controller passed in a disposable Debian 13 arm64 VM. The real
SSH/HTTPS deployment scenario served **17,576 requests with zero failures** and
completed in 485.10 seconds. The separate secret scenario passed in 24.27 seconds,
including full-duplex SSH, exact-value replay, conflicting/stale publications,
non-root mounts and consumer recreation. The VM then rebooted successfully with
the ACME and DNS fixtures stopped. Its VM and ephemeral keys were deleted.

| Local check                                                | Result                                                                  |
| ---------------------------------------------------------- | ----------------------------------------------------------------------- |
| Rust application suite                                     | 814 passed; 4 opt-in tests ignored                                      |
| Rust shim suite                                            | 9 passed                                                                |
| Strict workspace/all-targets Clippy                        | Passed with `-D warnings`                                               |
| Python deployment/key/secret tests                         | 57 passed; 1 Linux-only flock test skipped                              |
| Four TypeScript projects                                   | Passed                                                                  |
| Review-rule coverage                                       | 14 passed                                                               |
| Frontend lint                                              | No errors; 2 existing warnings in `scripts/error-kind-coverage.test.ts` |
| Rust and changed documentation formatting                  | Passed                                                                  |
| Real SSH/Podman secret test and full deployment controller | Passed                                                                  |

The Linux deployment scenario exercises native `flock`. Logs for this run are
in `/tmp/spin-site-secrets-qualification`. No hosted workflow, cloud deployment,
application build or image publication was run.

## Re-verification on 2026-09-13

This change was rebased onto the project rename. The rebase applied cleanly, and
a follow-up commit renamed what the publisher, its remote runner and their tests
still called `spin`: the server directory, the runtime module, the Podman secret
name and labels, the uploaded script and the qualification variables. A later
commit fixed three review findings. Provider incidents now cover their whole
integration, issuance stops at the publisher's predecessor limit, and site-secret
records survive an unmergeable reconciliation.

The local checks then ran again on macOS arm64:

| Local check                         | Result                         |
| ----------------------------------- | ------------------------------ |
| Rust workspace tests                | 852 passed; 6 ignored          |
| Strict workspace/all-targets Clippy | Passed with `-D warnings`      |
| Rust formatting                     | Passed                         |
| Python deployment/secret tests      | 58 passed; 1 skipped           |
| Authorized key rotation tests       | 2 passed                       |
| Four TypeScript projects            | Passed                         |
| Bun tests                           | 70 passed across 8 files       |
| Frontend lint and i18n extraction   | Passed                         |
| `src/bindings.ts`                   | Regenerated by the export test |

`vp run format:check` reports only `src-tauri/tauri.conf.json`, which this change
does not touch and which already fails on `main`.

The disposable VM controller did not run again, so the real SSH/Podman secret
scenario has not yet exercised the renamed server paths or the review fixes.
