# First HTTP deployment path

This slice connects the server Sites panel to production proxy preparation, a
team-shared production targets, a project-linked GitHub Actions workflow
artifact, rootless blue/green deployment and rollback. It contributes to #21 and #22; neither issue is complete.

## Supported contract

- Already provisioned Debian 13 server, reached by direct SSH or through its
  Cloudflare tunnel, `deploy` rootless execution and `admin` used only to
  prepare the production proxy.
- An existing project with its own reviewed production Dockerfile; the image
  serves HTTP and a readiness endpoint returning exactly HTTP 200 without a
  redirect. It needs no secrets, databases, persistent volumes or migrations.
- A public `ghcr.io/owner/repository` image with a full commit SHA tag. The
  executor also preserves SHA256 digest references without converting them to
  tags; accepting a digest does not implement incident recovery or authenticate it.
- On an exposed server, a concrete hostname whose DNS already points to the
  server, or, with the DNS-01 opt-in, whose zone token the server holds. Caddy
  obtains its certificate.
- On a tunneled server, a concrete hostname in a zone of the tunnel's
  Cloudflare account. Linking the site creates its tunnel route and its proxied
  DNS record, and Cloudflare serves it in HTTPS; see the tunneled sites of
  `docs/deployment/production-proxy.md`. Wildcard names remain outside this
  path.

The UI and command require explicit acknowledgement of the stateless contract.
They never infer that an arbitrary Laravel/Symfony image is safe to deploy.
No secrets are collected, generated, mounted or rotated by this implementation.

## Activation

1. Review and merge the Fadogen Caddy build recipe, then explicitly run its manual
   publish workflow as described in `docs/deployment/production-proxy.md`.
   This PR does not publish an image. Enter the resulting pinned
   `ghcr.io/owner/fadogen-caddy:sha-<40-hex>` reference in the server's Sites panel
   and prepare the proxy. This invokes the existing admin Ansible runner and
   opens HTTP/HTTPS through the managed firewall, except on a tunneled server,
   which keeps every port closed.
2. Fill the site form: existing project, site name, public GHCR repository,
   hostname, application port, two unused host ports and readiness path. Use
   **Link production site** to persist the target in the encrypted team blob
   before any SSH operation. Its configuration is immutable; remove the target
   and link a new one to change it. Names, hostnames and ports cannot overlap
   another outstanding target on this server. Concurrent offline creations are
   retained separately; the remote executor also refuses overlapping routes or
   ports before starting an application.
3. Select the shared target, then generate and download the workflow for review in the project repository.
   Commit it as `.github/workflows/fadogen-deploy.yml` yourself. A production
   Dockerfile is a prerequisite; Fadogen does not manufacture one for an arbitrary
   framework. Ensure that the GHCR package is public: publishing a new package
   does not automatically make it public.
4. Build and publish the first image, and use **Deploy image** with its full SHA
   reference. The app uploads Unit templates and runs the same bounded executor
   used by CI. No build runs on the server.
5. Generate a dedicated Ed25519 SSH key. Install only its public half in the
   panel after the first successful deployment, and configure the generated workflow's
   `FADOGEN_DEPLOY_KEY`, verified `FADOGEN_SSH_KNOWN_HOSTS`, `FADOGEN_HOST` and `FADOGEN_PORT`
   settings as documented in the workflow. For a tunneled server, `FADOGEN_HOST`
   is its SSH hostname, and the deploy job reaches it through a cloudflared
   release pinned by version and SHA256. Do not reuse Fadogen's admin or deploy
   identity. The installed public key has `restrict,command=` bound to that
   site; the sole accepted original command is its image reference.
6. Verify the public HTTPS site. The **Rollback** button redeploys the previous
   successful image through the same readiness and proxy switch gates.

The generated workflow's build job does not receive SSH credentials. Its deploy
job does not check out project code. Only the default branch can deploy. SSH
host keys must be supplied from a trusted verification; there is no insecure
`ssh-keyscan` acceptance step. The app produces a reviewable artifact and does
not write workflows or secrets into external project repositories.

## Preview environments

A preview environment serves each labeled pull request of the repository at
`pr-<number>.<domain>`, on an exposed server only; ADR 0031 records the
decision.

1. Point a wildcard record `*.<domain>` to the server. Caddy obtains each
   preview's certificate through HTTP-01 when its route loads, so each preview
   counts against Let's Encrypt's weekly limit of certificates per registered
   domain.
2. Choose **Pull request previews** in the site form. The two host ports become
   a range: each preview takes two of its ports, and a range holds at most 50
   previews. The range and every name under the domain belong to the
   environment, so no other site of the server may take them. DNS-01 does not
   apply.
3. Select the environment and install a dedicated Ed25519 public key. This
   registers the environment's template on the server, then installs the key
   with a forced command bound to that environment: its workflow can deploy
   or remove the preview of a pull request by its number, and reach no other
   site. Any branch of the repository can read the key, which is why it is
   not the production key.
4. Generate the workflow, commit it as `.github/workflows/fadogen-preview.yml`
   and save the key as `FADOGEN_PREVIEW_KEY`, with the same known hosts and
   host variables as the production workflow.
5. Add the `fadogen-preview` label to a pull request. Each push redeploys its
   preview; removing the label or closing the pull request removes it, and a
   reopened, labeled pull request gets it back. Pull requests from forks are
   never previewed. When the range is full, a new preview fails until another
   closes.

The app neither deploys nor rolls back a preview: the workflow is the only
path. Removing the environment in the panel revokes its key first, then
removes every preview and the template.

## Recovery and limitations

The shared target carries its own UUID and explicit production environment.
The originating project id/name is a reference, never a remote device's local
checkout requirement. Another team administrator can select the site, generate
its workflow, deploy, roll back or resume removal without that checkout. The
panel retains configuration when the server is unreachable; runtime status is
observed separately over SSH. Preview environments are described below.

Administrators can use **Remove site** to withdraw a site after
confirmation. The app persists and broadcasts the removal request first. The
executor records a durable removal intent, revokes that
site's restricted deployment key, removes its Caddy route, then positively
observes that the proxy no longer serves it before draining and stopping both
colours. It deletes their Units, the image history and the site registration,
releasing the hostname and host ports for another site. Completion retains a
team tombstone and a remote `.removed-<uuid>` marker: a stale client cannot
recreate that identity. Reusing the target creates a fresh UUID. A tunneled
site's ingress rule and DNS record are withdrawn once the server has stopped
serving it. The shared proxy, certificate storage, an exposed site's DNS
records and other sites are outside this operation.

An interrupted removal stays visible with **Retry removal**, including an
interruption after registration cleanup. Until it finishes, deployment,
rollback, relinking and deployment-key installation are rejected. A failed or
uncertain proxy reload leaves the colours running; removal never publishes an
unready divergent route or silently drops another site's missing fragment.
Already authenticated SSH sessions are not terminated by rewriting
`authorized_keys`; a queued deployment still checks the site's removal state
under the server lock. The installed restricted command takes that lock with
native `flock` before Python loads the executor, so queued commands use the
current code. App-key rotation reads and atomically replaces `authorized_keys`
under the same remote lock, including rotations from another device. This operation is not the incident-recovery protocol of
ADR 0023. See [the local removal qualification](testing/site-removal.md).

Proxy preparation shares the existing local provisioning guard. Post-provision
admin operations stage private per-run bundles and execute the complete bootstrap,
role installation and playbook sequence under one bounded remote lock. A transient
systemd service owns the whole process group, so an SSH disconnect cannot release
the lock while mutating descendants continue. Cancellation marks a pending run
and stops a registered service before cleanup.

The deposited Caddy fragment identifies the active colour. Before reusing the
passive colour, every execution reads the actual Caddy configuration. Matching
disk/runtime routes permit deploying a repair even when the current application
is unhealthy. Every divergent intended upstream, including another site, is
readiness-gated before a global reload; unknown runtime state or an unrelated
missing fragment fails closed. An explicit rollback can restore a healthy
positively observed previous colour when a failed candidate was deposited but
never loaded. Both colours retain `[Install]` across switching and
drain. A repeated current image finishes interrupted cleanup without rebuilding
or losing the previous successful image reference.

Failed readiness leaves the active colour untouched. A rejected or timed-out
proxy load restores the deposited fragment and requires a successful restoration
reload before stopping anything. If restoration is uncertain, both colours keep
running and remain bootable. All sites serialize on one server deployment lock,
including key updates, because a proxy reload composes every site's fragment.
Competing deployments wait up to five minutes for that lock. Ordinary app
site-list/deploy/rollback/removal operations atomically refresh the persistent CI executor under
the same lock, so runtime updates do not require reinstalling a deployment key.

The drain waits for established connections on the old published port, bounded
at 60 seconds; idle keep-alives can make it conservative. At that deadline,
remaining connections close. This does not promise uninterrupted arbitrary
long-lived streams. Retirement uses systemd stop, never a stateful service
restart. A separate atomic history preserves the successful rollback reference
when a failed candidate overwrites the passive Unit.

The [disposable VM integration scenario](testing/deployment-vm.md) runs
actual SSH, Podman, systemd, the custom proxy image, HTTP-01 against a local CA,
HTTPS traffic and CA-offline reboot. Public ACME and cloud-provider VPS
qualification remain required before claiming production readiness. Full
credential/incident recovery under ADR 0023 is not implemented: a digest alone is
not a recovery protocol. Automated key generation/publication, preview
environments and secrets remain future integration work. Shared production
metadata is covered by [the local shared-site qualification](testing/shared-sites.md).

## Validation sources

Current primary-source checks: [Podman Quadlet](https://docs.podman.io/en/v5.4.2/markdown/podman-systemd.unit.5.html),
[Podman socket activation](https://github.com/containers/podman/blob/main/docs/tutorials/socket_activation.md),
[Caddy reverse proxy](https://caddyserver.com/docs/caddyfile/directives/reverse_proxy)
and [Caddy configuration API](https://caddyserver.com/docs/api).
The retained crash-consistency decisions follow ADR 0019-0023 and the repository's
measured blue/green and rootless TLS prototypes; those historic measurements are
not a live validation of this implementation.
