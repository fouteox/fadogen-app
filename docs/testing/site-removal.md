# Local qualification of HTTP site removal

The removal path is qualified locally, without hosted CI. The deterministic
deployment/key suite covers lost proxy access, uncertain reloads, unrelated
missing or unready routes, failed key persistence, interrupted colour stops,
interrupted registration cleanup, CLI idempotence and the restricted CI key
boundary. The new assertions failed before implementation. The final suite has
47 tests: all pass on Debian 13; macOS passes 46 and skips the Linux-only
queued-executor test. Two additional key-rotation tests cover atomic, idempotent
replacement and concurrent removal without resurrecting a revoked key.

On 2026-09-12, the real harness passed on isolated Debian 13 arm64 with Podman
5.4.2 and systemd 257.13: **229 requests to the retained site, zero failures**,
including both interrupted-reload and interrupted-cleanup recovery. The result
was reproduced in an isolated OrbStack VM after the concurrency corrections.
The actual Ansible key-rotation playbook also passed initial installation,
addition, purge and repetition for disposable deploy/admin identities; the
repeated run reported zero changes and both key files retained mode 0600.
These are local tests, not hosted CI runs.

```sh
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover \
  -s src-tauri/src/domain/servers/deployment -p 'test_*.py'
PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover \
  -s scripts/tests -p 'test_authorized_key_rotation.py'
```

## Real runtime harness

`scripts/qualify-site-removal.py` requires a **fresh user in a disposable Linux
VM**. It refuses root, a missing opt-in, an existing Fadogen configuration or an
existing Quadlet directory. Never run it against a developer's Fadogen runtime or
the default Podman Machine.

Prepare Debian 13 with Podman 5.4.2, uidmap, slirp4netns, dbus-user-session, curl
and iproute2. Give the disposable user subordinate UID/GID ranges, enable linger
and ensure the system's `network-online.target` is active. Copy this repository
into the VM; no host filesystem mount or SSH-agent forwarding is needed. Then,
as that user, run:

```sh
XDG_RUNTIME_DIR="/run/user/$(id -u)" \
  PYTHONDONTWRITEBYTECODE=1 FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS=1 \
  python3 scripts/qualify-site-removal.py
```

The harness runs the production executor and Caddy renderer with actual
rootless Quadlet services, two application colours and a second site receiving
HTTP traffic. It loses the response after an accepted Caddy reload, verifies
the retired site's colours remain running, and resumes removal. It then
interrupts registration cleanup and verifies that the app's list command still
exposes the retry target. Retrying completes removal; a repeated removal is a
no-op. The other site, its route and unrelated SSH key lines remain intact.

The fixture images are official Caddy 2.11.4 and whoami 1.11.0. Application
images use local SHA-tag aliases: only the executor's registry pull is replaced
with a local image-existence check. Unit templates are fixtures. The proxy uses
plain HTTP on loopback test ports and its real Unix admin socket. This does not
qualify public ACME, the custom Fadogen Caddy image, OpenSSH authentication or a
real VPS. Remove the disposable VM when finished.
