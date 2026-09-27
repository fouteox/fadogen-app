# WebSockets across a blue-green switch

The deployment qualification on Tart holds two WebSockets through the production
proxy while one site switches colour: one on the switching site,
`shared.example.com`, and one on another site of the same server,
`retained.example.com`. [ADR 0020](../adr/0020-mecanique-de-bascule-blue-green-sous-caddy.md)
writes the residue this measures, and #263 tracks it.

## Method

`scripts/testing/websocket-probe.py` runs inside the VM, so its timestamps share
the proxy's clock. It opens a WebSocket to whoami's `/echo` endpoint through the
proxy's real HTTPS listener, verifies the hostname against the bench's issuing
root, and sends one numbered frame every quarter second. It logs when the stream
opened, its last echo and when it closed.

The scenario `deployment_over_real_ssh_and_acme` opens both probes before the
green release of the switching site. It takes the reload instant from the
proxy's own log, the `received request` entry for `/load` in the deployment's
window, and the stop of the old colour from its Unit's `InactiveEnterTimestamp`.
It then requires:

- the other site's WebSocket is not closed at the reload, and closes, if it
  does, no earlier than the close delay its route carries;
- the switching site's WebSocket keeps echoing until the close delay, then
  closes no later than the drain stops the old colour.

## Before the change, 2026-09-27

Measured on commit `e2845ca4`, whose executor still renders each site route
without `stream_close_delay`. Tart 2.38.0 on macOS 27.0, a Debian 13 arm64 VM,
the Caddy 2.11.4 image built from this tree.

| Measure                                    | Result                   |
| ------------------------------------------ | ------------------------ |
| Switch reload after the deployment started | 0.72 s                   |
| WebSocket of the switching site closed     | 0.02 s after the reload  |
| WebSocket of the other site closed         | 0.05 s after the reload  |
| Old colour stopped                         | 60.39 s after the reload |
| Deployment returned                        | 60.55 s after the reload |

Both streams closed at the reload instant, the other site's included, and the
scenario failed its first stream assertion. The old colour stopped only at the
drain's 60-second deadline although no stream remained. The drain counts idle
keep-alive connections as established, which this run did not isolate.

## After the change, 2026-09-27

Measured on commit `7fb088ed`, whose executor sets `stream_close_delay` to the
drain's 60 seconds on each site route, on the same Tart, macOS and VM image. The
whole deployment qualification passed on that commit, reboot included.

| Measure                                    | Result                   |
| ------------------------------------------ | ------------------------ |
| Switch reload after the deployment started | 0.72 s                   |
| WebSocket of the switching site, last echo | 59.95 s after the reload |
| WebSocket of the switching site closed     | 60.20 s after the reload |
| WebSocket of the other site, last echo     | 60.00 s after the reload |
| WebSocket of the other site closed         | 60.25 s after the reload |
| Old colour stopped                         | 60.43 s after the reload |
| Deployment returned                        | 60.60 s after the reload |

Neither stream closed at the reload. Both kept echoing, 245 and 244 frames, and
closed once the 60-second delay expired. The switching site's WebSocket was the
connection it opened before the switch, so the old colour served it until the
drain stopped that colour, 0.23 s after the stream closed. An earlier run on the
same executor, before the bench's assertions were tightened, measured the same
figures within 0.05 s.
