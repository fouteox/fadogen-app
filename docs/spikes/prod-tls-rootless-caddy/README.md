# Spike — Caddy de prod rootless socket-activé, ACME HTTP-01 et DNS-01 (#71)

Preuve locale des arbitrages du ticket #71, gravés dans l'ADR 0021. Banc : VM OrbStack
Debian trixie (`spin-tls`), Podman 5.4.2 rootless sous `deploy` (linger), Caddy 2.11.4,
Pebble comme CA ACME de test, 2026-08-29.

## Ce qui est prouvé

1. **Ports bas rootless.** `net.ipv4.ip_unprivileged_port_start=80` posé dans
   `/etc/sysctl.d/`, l'Unit Quadlet `caddy.container` binde 80/443 sans privilège.
   Appliqué avant les user units au boot (systemd-sysctl est early boot), vérifié
   par deux reboots.
2. **Socket activation obligatoire pour l'IP source.** En `PublishPort=` (rootlessport),
   toute requête arrive avec l'IP interne du bridge (`10.89.0.3`) : logs et rate
   limiting aveugles. Avec `caddy.socket` (user unit, `[::]:80`, `[::]:443` TCP,
   `443` UDP, `BindIPv6Only=both`) et les listeners `fd/3`, `fd/4`, `fdgram/5`
   (`listen_protocols` en JSON), Caddy voit l'IP réelle du client. h1/h2 vérifiés.
3. **Émission HTTP-01 réelle.** Issuer ACME pointé sur Pebble (`httpPort: 80`),
   challenge résolu à travers le listener socket-activé `fd/3`, certificat émis et
   servi (« Pebble Intermediate CA »).
4. **Image custom = la voie des modules DNS.** `caddy:2.11.4-builder` + xcaddy
   `--with caddy-dns/cloudflare --with caddy-dns/acmeproxy`, multi-stage vers
   `caddy:2.11.4-alpine`. `caddy list-modules` expose `dns.providers.*` ; les modules
   sont inertes sans credentials.
5. **Émission DNS-01 réelle à travers un module caddy-dns.** Provider `acmeproxy`
   → shim (`shim.py`) → `pebble-challtestsrv` (TXT), Pebble validant via challtestsrv
   (`-dnsserver`). Present et cleanup observés, certificat émis et servi.
6. **Certificats stateful.** Volume `caddy-data` ; après reboot avec la CA éteinte,
   le certificat persisté est servi immédiatement, aucune réémission au boot.

## Pièges relevés

- Le repérage de zone de certmagic (DNS-01) exige un résolveur qui répond aux SOA :
  challtestsrv répond NOTIMP, d'où le CoreDNS autoritaire du banc (`resolvers` du
  challenge). Bench-only : le DNS public répond SOA.
- Après recréation de Pebble, purger le volume de données de Caddy : le compte ACME
  mémorisé ne correspond plus (`accountDoesNotExist` puis émission en échec).
- `github.com/caddy-dns/httpreq` n'existe pas ; le provider webhook générique de
  l'org est `acmeproxy` (protocole lego httpreq : POST `/present` et `/cleanup`
  avec `{fqdn, value}`).

## Rejouer

```bash
orb create debian:trixie spin-tls
orb -m spin-tls -u root bash provision.sh <ce_dossier>
orb -m spin-tls -u deploy bash -c 'export XDG_RUNTIME_DIR=/run/user/$(id -u); systemctl --user daemon-reload && systemctl --user enable --now caddy.socket && systemctl --user start caddy.service'
orb -m spin-tls -u deploy bash phase2-pebble.sh <ce_dossier>   # Pebble + challtestsrv + shim + CoreDNS
```

`caddy.json` est l'état final du banc : `plain.test` (vhost HTTP « tunnel »),
`site.acme.test` (HTTP-01), `dns.acme.test` (DNS-01 via acmeproxy).
