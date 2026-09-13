# Local qualification — 2026-09-12

The user explicitly accepted qualification without hosted CI for this work.
The checks below ran locally before publication on `codex/local-validation`.
No GitHub Actions run was dispatched for this qualification.

## Qualification policy

At the user's request, hosted CI, review-rule coverage and production-proxy
qualification require an explicit `workflow_dispatch`. The main-branch ruleset
does not require their statuses for a merge. Local checks and their limitations
must be recorded with each change. Re-enabling automatic qualification later
requires restoring the pull-request triggers and the `frontend`, `rust` and
`coverage` required statuses together.

## Combined changes

The branch starts at `origin/main` (`91a4cde8`) and combines:

- PR #104 at `3c4b5f3`: PHP document-root resolution.
- PR #107 at `1bbf9a9`: Octane save-burst coalescing.
- PR #105 at `67f3d52`: persistent database identity reconciliation.
- PR #106 at `1894f46`: first stateless deployment path and remote admin locking.

The Cargo manifest merge retains `tempfile` as a runtime dependency for private
atomic persistence and Tokio's `test-util` feature as a test dependency.

Additional corrections configure Symfony Mailpit in both modes, restrict the
server Sites panel to administrators, and configure generated Laravel projects
through Laravel Vite's native HTTPS environment support. The four new Mailpit,
Vite and template-privacy regression assertions failed before implementation.

## Results

| Check                                                     | Result                                                              |
| --------------------------------------------------------- | ------------------------------------------------------------------- |
| Rust workspace tests on macOS arm64                       | 802 application tests and 9 shim tests passed                       |
| Strict workspace/all-targets Clippy                       | Passed with `-D warnings`                                           |
| Rust formatting                                           | Passed                                                              |
| Bun tests, including error-kind and review-rule coverage  | 61 passed                                                           |
| TypeScript app, scripts, tests and Vite configuration     | All four projects passed                                            |
| Frontend lint, formatting and i18n extraction             | Passed; two existing lint warnings in `error-kind-coverage.test.ts` |
| Python proxy/firewall tests on disposable Debian 13       | 7 passed                                                            |
| Python deployment/key tests on macOS and Debian 13        | 32 passed on each                                                   |
| Production-proxy playbook syntax with ansible-core 2.21.0 | Passed                                                              |
| CI and production-image workflow actionlint               | Passed locally                                                      |
| Installed Laravel Vite plugin integration                 | Passed with versions 3.1.3 and 3.2.0                                |

The optional Laravel Vite test reads the actual Rust-generated environment. It
checks certificate paths containing spaces and a dollar sign, the resolved
hostname, HMR and CORS for React/Vue/Livewire entry-point forms, and production
configuration without the local certificate files. It starts no development
server and performs no application build.

## Real container tests

A new isolated OrbStack Debian 13 arm64 machine was created specifically for this
qualification, using Podman 5.4.2 rootless and systemd 257.13. It had no shared
host filesystem, no forwarded SSH agent, and isolated networking. The user's Fadogen
runtime and its default Podman Machine were not operated.

The existing ignored Rust image test passed against the exact catalog images:
MariaDB 11.8.9, MySQL 8.4.11 and PostgreSQL 17.11. A command-scoped `podman`
adapter forwarded only that test's commands and bootstrap environment to the
disposable VM. The test exercised real restarts, preservation of existing data
and accounts, migration ownership after login changes, database/password
changes, passwordless identities and deliberately wrong TCP passwords. Its
containers published no ports and were removed by the test.

The production Python deployment executor also ran against actual rootless
Quadlet services and Caddy 2.11.4 in the VM: first blue release, green release,
rollback to blue, and idempotent redeployment. Traffic continued through the
proxy for **20,760 requests with zero failures**. The active colour retained
`[Install]`; the retired colour was stopped and lost its boot target. Idle
upstream keep-alives reached the executor's documented 60-second drain limit.

The smoke harness used fixture Unit templates and two local aliases of the
official whoami image. Only the registry pull was replaced by verification that
the fixture image existed locally. Caddy served plain HTTP on isolated test
ports with its real Unix admin socket; no public ACME request was attempted.
The VM initially lacked an active system-level `network-online.target`; starting
that target corrected the test-host precondition without changing Fadogen code.

## Limits

This evidence covers the listed local paths. It does not certify public DNS or
ACME issuance, the custom Fadogen Caddy image and its DNS modules, amd64 images,
Windows, actual macOS Podman Machine behavior, a Safari/HMR browser session,
reboot/interruption recovery under live traffic, or a real cloud-provider VPS.
The existing deterministic recovery tests remain the evidence for interrupted
deployment cases. No image or application release was published.

PR #106 retains its stateless contract: secrets, stateful services, migrations,
tunneled sites, DNS-01 and full ADR 0023 incident recovery remain outside it.
The four source PRs and the additional corrections are integrated together so
that the merged application code matches the locally qualified tree.
