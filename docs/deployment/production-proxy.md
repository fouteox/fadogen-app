# First production proxy path

The production proxy is a rootless, socket-activated Caddy container owned by
`deploy`, on an already provisioned, directly reachable Debian 13 server. It
implements ADR 0021 for exposed sites with automatic HTTP-01/TLS-ALPN-01 TLS.
The first site path supports public HTTP images without application secrets,
volumes, or migrations. DNS-01 and tunneled sites remain outside this slice.

## Publish prerequisite

`Production proxy` is manual while hosted CI cost is deferred. An explicit run
without `publish` builds and checks the custom image for amd64 and arm64 without
registry write authority. After review and merge, a manual run on `main` with
`publish` selected publishes
`ghcr.io/<owner>/fadogen-caddy:sha-<full-commit-sha>`. Supply that exact reference in
the app's proxy preparation action. The package must be publicly readable for
this initial path; private registry credentials are not installed by it.
No image is published merely by opening or merging a PR.

The Containerfile pins the official Caddy 2.11.4 builder/runtime image indexes by
digest and the Cloudflare and Hetzner DNS modules by commit. This retains the
repository's Caddy release policy; it is not an automatic upgrade of the bundled
proxy. Both modules are checked during the image build and remain inactive until
a later DNS-01 feature supplies configuration and credentials.

## Runtime contract

- `~deploy/.config/fadogen/caddy/base.json` plus `sites/*.json` are authoritative.
  `~deploy/.local/bin/fadogen-caddy-render` renders the complete configuration to
  stdout; `--write` also atomically replaces `caddy.json`. Boot invokes the same
  renderer before Caddy starts. Malformed fragments never replace that file.
- `caddy.socket` owns TCP 80/443 and UDP 443. The container inherits descriptors
  3, 4, and 5 and shares the host network to reach loopback application ports.
  Rootless port forwarding does not obscure the client IP.
- The admin API listens only on the Unix socket inside the protected deployment
  home, at `.config/fadogen/caddy/admin.sock`, with mode 0600. Container root maps
  to the unprivileged deployment user. Certificate storage is a persistent
  `fadogen-caddy-data` volume, independent of application releases.
- Preparation verifies the admin API, records `/etc/fadogen/public-proxy`, then
  atomically updates only nftables' `fadogen` table. Later provisioning preserves
  80/443 for prepared exposed servers. Tunnel policy still opens no ingress.
- Preparation is repeatable with unchanged artifacts. With configured sites,
  changing the proxy image, Unit, sockets, renderer, or base configuration is
  refused before replacement: a live proxy upgrade requires a separate
  maintenance operation. Site deployments reload Caddy without restarting it.

## Evidence and limits

Python tests exercise deterministic boot/reload rendering, invalid fragment
rejection without destroying the last rendered file, duplicate hostnames, and
firewall behavior for prepared, unprepared, and tunneled servers. The playbook
is syntax checked. Caddy 2.11.4 also accepts both the empty and a rendered
one-site configuration with `caddy validate`, using disposable configuration
and data directories without starting a server. The image workflow checks both DNS modules in both target
architectures. The existing prototype's live TLS/socket-activation evidence is
recorded in ADR 0021; it is not a live qualification of this implementation.

The [local OrbStack integration scenario](../testing/deployment-orbstack.md)
exercises the actual preparation service, custom image, SSH executor, HTTP-01
issuance against a local Pebble CA, HTTPS traffic, client IP preservation and
CA-offline reboot. Public ACME and cloud-provider VPS qualification remain
separate, as does interruption at every deployment step. The scenario creates
no cloud resources and publishes no image.

Primary references checked during implementation:

- [Podman socket activation](https://github.com/podman-container-tools/podman/blob/main/docs/tutorials/socket_activation.md)
- [Caddy network addresses and Unix socket permissions](https://caddyserver.com/docs/conventions#network-addresses)
- [Caddy HTTP challenge handling](https://github.com/caddyserver/caddy/blob/v2.11.4/modules/caddyhttp/server.go)
- [Official Caddy container build](https://github.com/caddyserver/caddy-docker)
- [Cloudflare DNS module](https://github.com/caddy-dns/cloudflare/tree/a8737d095ad5a48ca031cea6ab704057dbc2d250)
- [Hetzner DNS module](https://github.com/caddy-dns/hetzner/tree/8dd9e5b6f483e37d4fb64e06727637d67147d6ed)

The builder runs on `$BUILDPLATFORM` and uses the [documented xcaddy cross-compilation variables](https://github.com/caddyserver/xcaddy#command-usage) for each target. The resulting image still executes its module checks on both target architectures; QEMU is used for those short checks, not Go compilation.
