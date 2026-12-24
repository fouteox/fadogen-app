# Deployment integration qualification

Run the current deployment implementation through real SSH, rootless Podman,
Quadlet, the repository's custom Caddy image, HTTP-01 and HTTPS in a disposable
Debian 13 VM run by Incus. It needs no maintainer machine: the VM benches
workflow runs it on a GitHub-hosted x64 runner.

## Reproduce

On GitHub, dispatch `.github/workflows/vm-benches.yml` on the branch to
qualify, or open a pull request that touches the crate under `src-tauri/`. Its
`deployment` job prepares the runner with `scripts/testing/setup-incus-host.sh`,
runs the controller below and uploads its logs as an artifact.

Anywhere else, the host is an x64 or arm64 Linux machine with KVM, Python 3,
OpenSSH, `curl`, and the repository's normal Rust test dependencies and resource
setup, prepared once by `sudo scripts/testing/setup-incus-host.sh`. From the
repository root, choose a new log directory:

```sh
python3 scripts/testing/qualify-deployment-vm.py \
  --output /tmp/fadogen-deployment-qualification
```

The image is `images:debian/13/cloud` from the Linux Containers image server.
The VM downloads Debian packages, container images, Go modules and the pinned
Ansible dependencies. Allow roughly twenty minutes and 6 GiB of VM memory.

`CARGO_TARGET_DIR` can point to an existing test cache. The controller creates a
new randomly named VM, with no host mounts or forwarded SSH agent. It never
selects an existing VM. Its `finally` block deletes that VM and temporary SSH
credentials on success, failure or SIGTERM; logs remain in `--output`. A forced
kill or host crash can bypass cleanup: the printed VM name identifies exactly which
disposable resource to remove with `incus delete --force`. It starts no app
development server and performs no Tauri or frontend build. The container build
is only the proxy under test and a deliberately unready fixture application.

The VM sits on the NAT bridge of Incus, `incusbr0`: the host reaches it by its
address, and it reaches the internet through the host.

`scripts/testing/disposable_vm.py` brings the image to a fresh server: it waits
for cloud-init, creates an `admin` account with no password and password-less
sudo, and starts SSH. Since issue #477 it also has Podman retry a failed image
download ten times, ten seconds apart, through a drop-in under
`/etc/containers/containers.conf.d/`: Docker Hub's CDN resets a download from
the runners now and then for longer than Podman's own three retries last. The
bootstrap then stops the unattended-upgrade timers that would take the APT lock
mid-run.

The Linux fixture script refuses to run outside the `deploy` account in a VM
marked by the runner and requires `FADOGEN_DISPOSABLE_DEPLOYMENT_TESTS=1` plus a
fresh Fadogen configuration. The Rust SSH test is ignored by default and separately
requires that opt-in and `FADOGEN_DEPLOYMENT_FIXTURE`. Host keys are obtained through
the Incus guest agent before SSH and pinned in both OpenSSH and the real
application SSH client; no SSH or HTTPS verification is disabled. The controller
runs its guest commands as `admin`, whose password-less sudo reaches `root` and
`deploy`.

The bootstrap also turns password logins on, in the `sshd_config.d` file where
cloud-init does it. Once the re-provisioning tests are over, the runner reads the
methods sshd still offers and fails unless `publickey` is the only one.

## Scenarios

- Real loopback QUIC/gossip replicates encrypted, signed team blobs between two
  independent SQLite stores. Creating a shared site on one replica and removing
  it on the other converges through the production subscriber and listener, with
  the interface's update events emitted. No relay or public discovery is used.
- The actual Rust proxy preparation service uploads and runs its admin Ansible
  bundle. A second preparation must keep the existing proxy container identity.
  The image is built from the repository's pinned Containerfile, including both
  DNS modules, for the VM's native architecture. The bench adds one module to
  its build, the pinned `caddy-dns/acmeproxy`, which only the DNS-01 issuance
  scenario names.
- The actual Rust deployment service uploads and invokes its Python executor over
  native OpenSSH. Its real image pulls resolve only `ghcr.io/qualification` to a
  loopback fixture registry. Two immutable full-SHA tags alias the whoami image;
  a third image listens on the wrong port to exercise the real 180-second
  readiness timeout. The executor is not patched or mocked.
- Caddy uses the actual sockets, renderer, Units, admin API and certificate volume.
  Only its fixture ACME issuer and trust root change to local Pebble. TLS-ALPN is
  disabled in that fixture, so certificate issuance must complete HTTP-01 on
  port 80. HTTPS checks verify hostname and the issuing root, and assert the
  original client address reaches the application.
- Both sites receive HTTPS traffic through green deployment, failed readiness,
  rollback and a deployment using the restricted CI key. Shell commands, rollback
  and removal are refused for that key. Retirement retains the production drain
  deadline. During the green release, a WebSocket on each site must outlive the
  switch reload by the routes' close delay, and the switching site's must stay on
  its old colour until the drain stops it. [Its note](blue-green-websockets.md)
  details it.
- A site linked with the DNS-01 opt-in obtains its certificate for a name that
  points elsewhere, through the policy the app rendered with only its issuer
  retargeted to the local authority. [Its note](dns01-issuance.md) details it.
- Removing one site revokes new CI authentication, rejects the already
  authenticated CI session, and prevents a stale app from recreating that UUID.
  The other site continues serving. A deliberately wrong SSH pin is rejected.
- The proxy is replaced under the remaining site by the script preparation runs.
  An image that validates but never starts gives way to the previous proxy, then
  the same build under another tag takes over, and a repeat changes nothing. The
  site answers over HTTPS as soon as each run ends.
- The server is re-provisioned twice through the app's real admin runner. The
  first pass converges the hand-prepared VM. The second may change no task of
  the `podman`, `rootless_network`, `firewall` and `sshd` roles, nor the task that
  protects deploy's home, which must end `deploy:deploy` in mode `0700`. Every
  task either pass changed is logged. The server has no tunnel, so the
  connector's own second pass is not covered.
- With Pebble and its DNS fixture stopped, restarting Caddy must reuse the stored
  certificate. Then the controller powers the VM off from inside the guest, boots
  it again, checks that the kernel boot identity changed, and verifies HTTPS and
  active proxy Units while the CA and DNS containers remain stopped.

- The separate [APP_SECRET publication scenario](site-secrets.md) uses real
  Podman objects and disposable non-root consumers to check file mounts,
  collision/replay behavior, version isolation and absence from environment
  metadata. It does not enable secrets in the ordinary deployment contract.

## Limits

This verifies a VM of the host architecture with a local ACME authority.
It does not qualify public Let's Encrypt issuance, external DNS, cloud-provider
firewalls, NAT traversal, iroh relays, an interactive Tauri UI, another image
architecture, or interruption at every deployment step. Deterministic Python
recovery tests cover the injected crash states. Secrets, stateful services,
migrations and the complete ADR 0023 recovery protocol remain outside the
stateless deployment contract.

Fixture references: [Pebble](https://github.com/letsencrypt/pebble),
[its challenge server](https://github.com/letsencrypt/pebble/tree/main/cmd/pebble-challtestsrv)
and [Caddy's ACME issuer configuration](https://caddyserver.com/docs/json/apps/tls/automation/policies/issuers/acme/).

## Boot regression found during qualification

The first full VM restart left Quadlets waiting for the inactive system-level
`network-online.target` until Podman's 90-second wait timed out. Starting that
target once during fixture preparation had hidden the missing boot dependency.
The controller's 60-second recovery deadline detects this regression.

The shared `rootless_network` Ansible role now adds `Wants` and `After` for that
target to the managed deployment user's system service (`user@<uid>.service`).
Both Podman provisioning and proxy preparation apply it. The role reloads the
system manager and starts the target for the first preparation; it never
restarts the live user manager or its containers. The VM bootstrap no longer
activates the target on the application's behalf. The distribution's network
manager continues to define what “online” means.

References: [Quadlet's implicit network dependencies](https://docs.podman.io/en/v5.4.2/markdown/podman-systemd.unit.5.html#implicit-network-dependencies),
[systemd network synchronization](https://systemd.io/NETWORK_ONLINE/).

## Re-provisioning convergence, 2026-09-27

Measured with Tart 2.38.0 on macOS 27.0, in a Debian 13 arm64 VM, on the tree of
#286 over `3e6a30e2`. The whole qualification passed, reboot included.

- The DNS-01 token scenario's re-provisioning, the first over the hand-prepared
  VM, changed fourteen tasks, among them the podman role's subordinate ranges
  and its `podman system migrate`, plus Galaxy security, pip and NTP tasks.
- The two re-provisionings that follow changed no task at all, in 33 seconds
  for both. Deploy's home ended `deploy:deploy` in mode `0700`.
- The task that protects deploy's home reported no change on any pass: the
  bootstrap's `useradd -m` had already left the home in `0700` on this image.
  The bench therefore proves that the task is idempotent, not that it corrects
  a home in `0755`, which the bundle's unit tests guard by declaration.

## Results on Tart, 2026-09-15

The controller passed on commit `2dff399` with Tart 2.37.0 on macOS 27.0, in a
Debian 13 arm64 VM with Podman 5.4.2 and systemd 257.13, and the actual Caddy
2.11.4 image built from this tree. The SSH/ACME scenario completed in 668.60
seconds and served **44,780 HTTPS requests with zero failures**. The site secrets
scenario passed in 25.95 seconds and the real QUIC gossip scenario passed. After a
guest poweroff and a new boot, HTTPS recovered with the ACME and DNS containers
stopped and both proxy Units active. The controller deleted its VM, and Tart
listed no local VM afterwards.

The first attempt failed at its first `ghcr.io` pull, because vmnet's DNS
forwarder answered SERVFAIL to the A query. The Tart bootstrap then pointed the VM
at the Mac's default resolvers.

## Results on OrbStack, 2026-09-12

The full controller passed on Debian 13 arm64, Podman 5.4.2 and systemd 257.13,
with the actual Caddy 2.11.4 image built from this tree. The corrected SSH/ACME
scenario completed in 535.76 seconds and served **16,008 HTTPS requests with
zero failures**. Both proxy preparations passed, including the container-identity
check. The full VM reboot then passed the controller's recovery check with the
ACME and DNS containers stopped and both proxy Units active. The controller
removed its VM and ephemeral keys; the final OrbStack machine inventory was empty.

The same controller failed its reboot recovery check before the network role was
added. Its SSH/HTTPS scenarios had passed with 17,364 requests and no failures:
the regression was specifically the missing system network dependency at boot.

| Local check                                    | Result                                         |
| ---------------------------------------------- | ---------------------------------------------- |
| Rust application suite                         | 809 passed, 3 opt-in tests ignored             |
| Rust shim suite                                | 9 passed                                       |
| Actual QUIC/gossip convergence                 | Passed; also included in the application suite |
| Opt-in SSH/OCI/HTTP-01/HTTPS test              | Passed on the disposable VM                    |
| Full VM reboot with the CA offline             | Passed after the network role correction       |
| Strict workspace/all-targets Clippy            | Passed with `-D warnings`                      |
| Rust and changed documentation/YAML formatting | Passed                                         |
| Review-rule coverage                           | 14 passed                                      |
| Python deployment/key tests on macOS           | 47 passed, 1 Linux-only flock test skipped     |
| Python proxy/firewall/key-rotation tests       | 9 passed with ansible-core 2.21.0              |
| Production-proxy playbook syntax               | Passed with ansible-core 2.21.0                |

The Linux restricted-SSH scenario executes the real native `flock` path. No
hosted workflow, cloud resource, application build or image publication was
requested for these checks.
