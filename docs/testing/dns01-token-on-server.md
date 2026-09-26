# DNS-01 token on a server

Qualifies the deposit of a dedicated DNS-01 token on a provisioned server
(#260, amendment of 2026-09-23 to ADR 0021): the token file, its reading by the
production Caddy through a `{file.*}` placeholder, and the forced reload that
makes a changed file take effect without recreating the proxy.

## Reproduce

The scenario is the ignored Rust test `dns01_token_over_real_ssh`, run last by
the deployment qualification, whose prerequisites and cleanup are described in
[deployment-tart.md](deployment-tart.md):

```sh
python3 scripts/testing/qualify-deployment-tart.py \
  --output /tmp/fadogen-deployment-qualification
```

It needs no Cloudflare account and requests no certificate. The deposit, the
forced reload and the re-provisioning run through the app's real admin runner
and playbooks.

## Scenario

1. The token is deposited through `deposit_token`, then its file and directory
   are read with `stat` as `deploy`. The proxy container's identifier is taken
   before and after.
2. A bench configuration, the current one with a TLS automation policy whose
   ACME issuer names `{file./etc/caddy/dns01/cloudflare/example.com.token}` as the
   Cloudflare `api_token`, is loaded through the admin socket. No route serves
   its subject, so no certificate is requested.
3. Only the file changes, to a value the pinned `caddy-dns/cloudflare` module
   refuses. The module quotes the value it resolved in its error, which shows
   what it read. The same configuration is loaded without, then with,
   `Cache-Control: must-revalidate`. Caddy logs `config is unchanged` for each
   load it ignores, and the test counts those lines.
4. A second valid token is deposited through `deposit_token`, whose playbook
   reloads the current configuration. The count of ignored loads must not move.
   A token for a second zone is then deposited, and must get its own file and
   leave the first one as it is. The production configuration is restored and
   the container identifier compared.
5. The server is re-provisioned through the app's `reprovision`, then the token
   file's owner, mode, modification time and digest are compared.

## Results

Measured with Tart 2.38.0 on macOS 27.0, in a Debian 13 arm64 VM with Podman
5.4.2, and the Caddy 2.11.4 image built from this tree with the pinned
`caddy-dns/cloudflare` module, on commit `a219ac69` on 2026-09-26. The DNS-01
scenario passed in 88 seconds, and the whole qualification around it passed,
reboot included, with 46,218 HTTPS requests and zero failures.

- The token file of a zone is `deploy:deploy` in mode `0600`, in
  `deploy:deploy` directories in mode `0700`, and holds exactly the deposited
  value. A second zone's token gets its own file and leaves the first one as
  it is. The proxy
  container keeps its identifier across the deposit.
- The bench policy naming the token by `{file.*}` loads with HTTP 200.
- After a change of the file alone, the identical load without
  `must-revalidate` answers HTTP 200 and Caddy logs `config is unchanged`: the
  file is not read again.
- The same load with `must-revalidate` answers HTTP 400, the module refusing
  `API token 'measured-refused-value' appears invalid`: it read the file's new
  value, not the literal placeholder. Caddy keeps its running configuration.
- The deposit's own reload adds no `config is unchanged` line: it is forced.
- Re-provisioning keeps the file's owner, mode, modification time and SHA-256.

The source reading of the ADR 0021 amendment therefore holds: the pinned module
resolves `api_token` through `caddy.NewReplacer()`, which carries `{file.*}`,
and Caddy 2.11.4 skips an identical `/load` unless it carries
`Cache-Control: must-revalidate`.

The first two runs failed on the proxy's identity after re-provisioning. The
journal
showed `caddy.service` stopped by SIGTERM together with every container of
`deploy`, and the next run's transcript named the cause: the podman role found
subordinate ranges unlike those of the hand-prepared VM and ran
`podman system migrate`. That identity is not part of the contract and is no
longer asserted; the reboot check that follows still verifies HTTPS.

## Limits

The bench policy proves that the module receives the file's value at
provisioning. It does not request a certificate from Let's Encrypt through
Cloudflare: the opt-in of a site and its TLS policy belong to #261, and the
real issuance before pointing the domain to its qualification.

The VM is prepared by hand, never by the provisioning playbooks, so its first
re-provisioning converges. The proxy's identity is compared across the deposit,
which is the contract, not across that re-provisioning.

A refused load leaves its error as the proxy's systemd `Status`, and it stayed
there after later successful loads.
