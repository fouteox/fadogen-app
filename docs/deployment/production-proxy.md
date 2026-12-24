# First production proxy path

The production proxy is a rootless, socket-activated Caddy container owned by
`deploy`, on an already provisioned Debian 13 server. It implements ADR 0021
for exposed sites with automatic HTTP-01/TLS-ALPN-01 TLS, or, for a site linked
with the DNS-01 opt-in, a DNS-01 challenge that issues its certificate before
its domain points to the server. On a server reached through a Cloudflare
tunnel, its sites are tunneled: Caddy serves them in plain HTTP, and
Cloudflare's edge ends their TLS. The first site path supports public HTTP
images without application secrets, volumes, or migrations. Wildcard names
remain outside this slice.

## Publish prerequisite

`Production proxy` checks the custom image for amd64 and arm64 on pull requests
that change the bundled versions, the Containerfile or the workflow. A manual
run without `publish` performs the same checks without registry write authority.
After review and merge, a manual run on `main` with
`publish` selected publishes
`ghcr.io/<owner>/fadogen-caddy:sha-<full-commit-sha>`. Supply that exact reference in
the app's proxy preparation action. The package must be publicly readable for
this initial path; private registry credentials are not installed by it.
No image is published merely by opening or merging a PR.

The Containerfile pins the official Caddy builder and runtime image indexes by
digest and the Cloudflare and Hetzner DNS modules by commit. The image build
checks the executable version and both DNS modules. The modules remain inactive
until a site's DNS-01 policy names one with a token. Only Cloudflare serves
DNS-01 today, a Hetzner token covering a whole project, as ADR 0021 records.

## Review bundled updates

[Bundled binaries](../../.github/workflows/bundled-binaries.yml) runs on
`main` every Monday at 06:23 UTC and on manual dispatch. It opens or updates
one pull request on `automation/bundled-binaries`. Keep that branch for the
workflow. Run `node scripts/update-bundled-binaries.ts` with Node 24 to preview
the proposal locally. Pass `--write` to apply it to the working tree.

The updater waits 72 hours after publication and checks the release assets for
all desktop targets. Caddy and Mailpit stay within their major versions.
Cloudflared follows calendar versions. Its Linux amd64 download and SHA256
in the deployment workflow move together. The server tunnel connector remains
a separate provisioning decision. Caddy's desktop release and both production
image tags move together. A rebuild of either image can also change just its
digest. Both image indexes must be at least 72 hours old and cover Linux amd64
and arm64.

The repository allows GitHub Actions to create pull requests. Only the proposal
job in this workflow receives write permissions. Review the diff and approve
the CI runs on the bot's pull request. The workflow never approves or merges it.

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
  80/443 for prepared exposed servers. Preparation passes the server's tunnel
  state to that firewall, so a tunneled server still opens no ingress.
- Preparation is repeatable, and it is also how a server takes a new proxy
  image, Unit, sockets, renderer or base configuration, published sites
  included. The role stages the artifacts in `.config/fadogen/caddy-staged`,
  then `fadogen-caddy-apply` compares them with those in place and changes
  nothing when they match. Otherwise it fetches the image before taking any
  lock. Under the deployment lock, the new image must then accept the
  configuration this server renders, before anything is replaced. A deployment
  or a removal cut before its reload leaves the proxy serving other routes than
  those deposited, and must be run again first.
- The artifacts change as one set, the previous one kept aside in
  `.config/fadogen/caddy-previous` until the new proxy runs the rendered
  configuration and every site that answered before answers again, within 120
  seconds. Otherwise the previous set comes back and the preparation fails with
  the reason. A run cut in the middle leaves that set aside, and the next one
  still falls back to it. The replaced image leaves the server at the end.
- Replacing the image restarts Caddy. systemd keeps ports 80 and 443 open
  meanwhile, so new connections wait, and a request in flight at that instant
  can be cut. The tunnel listener belongs to Caddy itself: a tunneled site
  refuses connections until the new process listens. A socket change closes the
  public ports for that moment too. Site deployments reload Caddy without
  restarting it.
- A DNS-01 token is limited to the DNS of one zone, so each zone has its own
  file, `.config/fadogen/caddy/dns01/<module>/<zone>.token`, owned by `deploy`
  in mode 0600 inside 0700 directories. It reaches Caddy as
  `/etc/caddy/dns01/<module>/<zone>.token`, which a TLS policy names by
  `{file.*}`. It is deposited by `configure-dns01-token.yml` from a private run
  file, never argv or a plain extra-var, and nothing else in the bundle touches
  that directory. The proxy is never recreated for it: the deposit loads the
  current configuration again under the deployment lock, with
  `Cache-Control: must-revalidate`, since Caddy ignores an identical `/load`
  otherwise and a changed token file leaves the configuration identical. A token the pinned
  module would refuse is refused by the app first, the module quoting a refused
  value in its error.
- A site linked with the DNS-01 opt-in carries its binding in its immutable
  configuration: the provider derived from the NS records of its zone, that
  zone, whose token the server must hold, and the ACME email of the linking
  device, frozen there so every device and the CI render the same
  registration. Its registration, `.config/fadogen/sites/<id>.json`, then holds
  a `tls` automation policy for its hostname only: an ACME issuer with that
  email, and the provider's module naming the zone's token file by `{file.*}`.
  The renderer loads it with the site's published route only, ahead of any
  policy of the base configuration, and refuses a policy whose subjects are not
  its route's hostnames. A site without the opt-in renders byte for byte as
  before. Changing the opt-in means removing the site and linking it again.
- Deployments reach the admin API over its socket and never quote a refused
  answer, whose body carries any token a DNS module rejects.

## Tunneled sites

A site linked to a server that has a Cloudflare tunnel is tunneled, and its
registration says so with `"tunneled": true`. Nothing else chooses it: a
tunneled server opens no public port, and a server without a tunnel has none
to route through.

- The renderer moves a tunneled site's route from the HTTPS server to a
  `tunnel` server listening in plain HTTP on port 10080, added only while a
  tunneled site is published. The firewall never opens that port. The
  connector reaches it as `http://host.containers.internal:10080`, the host
  address pasta gives the container, like its SSH rule reaches sshd. The
  listener trusts the forwarded headers of whatever reaches it, so the
  application sees the visitor's scheme and address.
- A tunneled site takes no certificate and no HTTP redirect. The renderer
  refuses a tunneled registration carrying a TLS policy, and the app refuses
  the DNS-01 opt-in on a tunneled server. A hostname stays unique across
  exposed and tunneled sites.
- Linking routes the hostname before it records the site: one ingress rule to
  that listener, then one proxied CNAME to `<tunnel-id>.cfargotunnel.com` in
  the account zone that holds the hostname. The ingress of a remotely managed
  tunnel is replaced as a whole, so every change reads it, merges, and writes
  it back with the SSH rule first and the `http_status:404` catch-all last,
  whatever Cloudflare returned. The site rules written are those of the
  server's live tunneled sites in the team blob, not a merge of one hostname:
  a write lost to a concurrent change from another device is restored by the
  next site operation from any device, and a device links under the server's
  guard so it never races itself. A record of that name pointing elsewhere is
  refused, and a site never takes the tunnel's SSH hostname, whose rule and
  record no site change touches. Both steps repeat safely, so a link refused afterwards leaves a
  route the next attempt reuses. Removal withdraws the rule and the record
  once the server has stopped serving the site.
- A tunnel rotation creates the replacement tunnel with the same site rules,
  and its DNS cutover repoints every site's CNAME along with the SSH
  hostname's.
- Secret publication still requires an exposed server.

## Evidence and limits

Python tests exercise deterministic boot/reload rendering, invalid fragment
rejection without destroying the last rendered file, duplicate hostnames, and
firewall behavior for prepared, unprepared, and tunneled servers. Others run the
replacement of the proxy against a simulated host: a refused configuration, a
proxy that does not start, a site that no longer answers and an interrupted run.
The playbook is syntax checked. Caddy 2.11.4 also accepts both the empty and a rendered
one-site configuration with `caddy validate`, using disposable configuration
and data directories without starting a server. The image workflow checks both DNS modules in both target
architectures. The existing prototype's live TLS/socket-activation evidence is
recorded in ADR 0021; it is not a live qualification of this implementation.

The [disposable VM integration scenario](../testing/deployment-vm.md)
exercises the actual preparation service, custom image, SSH executor, HTTP-01
issuance against a local Pebble CA, DNS-01 issuance for a name that does not
point to the server, described in [its note](../testing/dns01-issuance.md), HTTPS traffic, client IP preservation, a
proxy replaced under a live site and CA-offline reboot. Public ACME and cloud-provider VPS qualification remain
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
