# Local qualification of shared production sites

The team blob now carries production deployment targets. Each target has a
fresh UUID, a server, a production environment, the originating project's
identity/name and one immutable HTTP configuration. Checkout paths stay local.
The Sites panel reads these records even when SSH is unavailable. Deploy,
rollback, workflow generation and key installation resolve the selected shared
identity; only initial linking requires the local checkout.

Removal first persists and broadcasts its intent, then invokes the existing
remote cleanup. Failure leaves a retryable target. Completion retains a team
record with monotone removal flags and a small `.removed-<uuid>` marker on the
server. Stale team payloads cannot clear those flags; an offline client's old
configuration cannot re-register that remote identity. Reusing a name, domain
or ports after removal creates a new UUID. A server with an outstanding target
cannot be deleted through Fadogen.

## Evidence, 2026-09-12

- 808 application Rust tests passed, including two independent SQLite replicas
  exchanging the actual signed/encrypted team blob. The second replica restores
  the complete target and generates its deployment configuration/workflow with
  an empty local projects table.
- CRDT tests cover concurrent creations, atomic configuration merging and
  removal surviving concurrent edits, stale payloads and omission of records.
  Service tests cover administrator authorization, target reservations,
  server ownership, removal retries and fresh replacement identities.
- 48 deployment/key Python tests passed on Debian 13. macOS passed 47 and skipped
  the Linux-only queued-executor test. The retired-identity regression failed
  before the remote tombstone was implemented.
- In a disposable isolated OrbStack Debian 13 arm64 VM, the harness consumed the
  configuration restored by the Rust test, including its actual emitted Units
  and UUID. Real Podman 5.4.2, systemd 257.13 and Caddy 2.11.4 passed deployment,
  another release, interrupted reload/cleanup retries and stale-client refusal:
  **234 requests to the retained site, zero failures**.
- Strict Clippy, Rust formatting, 61 Bun tests, four TypeScript projects, frontend
  lint/formatting and i18n checks passed. Existing lint warnings remain.

No hosted CI, app development server or app build was run. The encrypted blob
exchange test is in-process; it does not exercise live iroh transport or the
Tauri UI. The VM uses fixture Caddy/whoami images and loopback HTTP. It verifies
Rust-generated application Units, but not the custom Fadogen proxy image, public
ACME, OpenSSH authentication, secrets or a production VPS.

## Reproduce the VM input

From `src-tauri/`, export a restored configuration using the focused test:

```sh
FADOGEN_SHARED_SITE_FIXTURE=/tmp/fadogen-shared-site.json \
  cargo test shared_site_is_usable_on_a_second_device_without_the_local_checkout
```

Prepare a **fresh disposable Linux user** using the prerequisites and opt-in
in [the removal harness instructions](site-removal.md). Copy the fixture into
that VM, then run the harness from the repository as that user:

```sh
XDG_RUNTIME_DIR="/run/user/$(id -u)" \
  FADOGEN_SHARED_SITE_FIXTURE=/path/in/vm/fadogen-shared-site.json \
  FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS=1 PYTHONDONTWRITEBYTECODE=1 \
  python3 scripts/qualify-site-removal.py
```

The default harness remains usable without a shared fixture. Both forms refuse
an existing Fadogen configuration or Quadlet directory. Delete the disposable VM
after qualification; never use the developer's Fadogen runtime or default Podman
Machine.
