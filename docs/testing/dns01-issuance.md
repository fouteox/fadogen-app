# DNS-01 issuance before the domain points to the server

Qualifies the DNS-01 opt-in of a site (#261, amendments of 2026-09-23 and
2026-09-27 to ADR 0021): a site linked with the opt-in obtains its certificate
through the TLS policy the app rendered for it, for a name that does not point
to the server.

## Reproduce

The scenario is the ignored Rust test `dns01_issuance_over_real_ssh`, run by
the deployment qualification before the DNS-01 token scenario, whose
prerequisites and cleanup are described in
[deployment-tart.md](deployment-tart.md):

```sh
python3 scripts/testing/qualify-deployment-tart.py \
  --output /tmp/fadogen-deployment-qualification
```

It needs no Cloudflare account and contacts no public CA.

## Bench

The authority is the local Pebble of the deployment qualification, which
validates challenges through `pebble-challtestsrv`. The bench adds three pieces,
none of which the production path carries:

- The bench's proxy image is built from the repository's Containerfile with one
  more module, `caddy-dns/acmeproxy` pinned by commit. The Cloudflare and
  Hetzner modules are kept.
- A shim, `scripts/testing/dns01-bench/acmeproxy-shim.py`, answers the acmeproxy
  protocol, `POST /present` and `/cleanup`, by setting and clearing the TXT
  record on the challenge server's management API. It logs each request.
- A CoreDNS server authoritative for `example.net` answers the SOA queries by
  which certmagic finds the zone of the challenge name. The challenge server
  answers no SOA, as the spike of #71 found.

## Scenario

1. Pebble and its challenge server, stopped by the HTTP-01 scenario for its
   CA-offline check, are started again. Pebble generates a new root each time it
   starts, so HTTPS is verified against the root it serves then.
2. A Cloudflare token for `example.net` is deposited through `deposit_token`,
   then recorded on the server in the team blob, as the app does.
3. `early.example.net` is linked through `DeploymentSiteService::link` with the
   opt-in. The bench's zone has no public NS records, so the derivation's answer,
   Cloudflare for `example.net`, is supplied. The linked site carries its
   binding, and its configuration's policy equals `tls_policy`, naming the token
   by `{file./etc/caddy/dns01/cloudflare/example.net.token}`.
4. Only the policy's issuer is retargeted: Pebble as the CA and its trust root,
   the acmeproxy module toward the shim instead of the Cloudflare module,
   CoreDNS as the resolver, and no propagation check, CoreDNS holding no TXT
   record. The subjects, the email and the challenge type stay those the app
   rendered.
5. The challenge server answers `192.0.2.1`, a documentation address, for
   `early.example.net`: the name does not point to the VM.
6. The configuration is deployed through `deploy_configuration`, the path of
   `deploy` after its rendering. The registration, the route, the renderer, the
   reload and the certificate storage are the production ones.
7. HTTPS is requested with the name resolved to the VM, then the shim's
   transcript, Caddy's log and the configuration the admin API serves are read.
8. The site is removed through `remove`, and the authority stopped again.

## Results

Measured with Tart 2.38.0 on macOS 27.0, in a Debian 13 arm64 VM with Podman
5.4.2 and Caddy 2.11.4, on 2026-09-27, on the tree committed as `ff26160a`,
whose runner then only changed its final summary line. The scenario passed in 73.82 seconds, and the whole
qualification around it passed, reboot with the authority stopped included,
with 45,468 HTTPS requests and zero failures.

- `early.example.net` answered over HTTPS with a certificate from the local
  authority.
- The shim received `/present _acme-challenge.early.example.net.`, then
  `/cleanup` for the same name.
- Caddy logged `trying to solve challenge` for `early.example.net` with
  `"challenge_type":"dns-01"` and the local CA.
- The token appears neither in Caddy's log nor in the configuration its admin
  API serves.
- The site's policy is the first of the served configuration, ahead of the
  bench base's catch-all policy.
- Once the site is removed, no route or policy of the served configuration
  names it.

## Limits

The issuer's CA, its trust root, its DNS module and its resolvers are those of
the bench. The Cloudflare module's resolution of the token file is qualified by
[dns01-token-on-server.md](dns01-token-on-server.md), and a real issuance at
Let's Encrypt through Cloudflare belongs to the qualification of #244.

The derivation of the provider from real NS records is covered offline by the
tests of `domain/dns01/derivation.rs`. The bench's zone has no public
delegation.

A refused reload is not replayed on the VM. The Python test
`test_runtime_admin.py` answers a refused load quoting a token through a fake
admin socket, and proves the deployment's error names the status only.
