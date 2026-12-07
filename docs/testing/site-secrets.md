# Site secret publication

This first backend slice prepares and publishes **APP_SECRET** for an existing
production site on a provisioned, directly reachable server. It does not mount
secrets in ordinary deployments: `deploy_http_site` still requires an HTTP image
without secrets, persistent volumes or migrations. There is no secret-management
screen yet.

## Application boundary

The registered Tauri commands are:

- `generate_site_app_secret(server_id, site_id)`: generate 32 random bytes encoded
  as 64 hexadecimal characters, persist the immutable emission in the signed,
  encrypted team blob, broadcast that update and return only the emission UUID.
- `get_site_app_secret_status(server_id, site_id)`: return `missing`, `ready`,
  `concurrentIssuances` or `recoveryRequired`. `ready` identifies an emission that
  can be published; it does not assert that a container consumes it.
- `publish_site_app_secret(server_id, site_id)`: re-read the persisted emission,
  publish it over pinned SSH as `deploy`, and return only its Podman name. It holds
  the team's publication lease until the remote call ends, and incident declarations
  and member removals on this device wait for that lease. The app reads the server's
  boot id and uptime before the upload. On the server, a supervisor starts the
  publication only on that boot while fewer than 400 seconds of uptime have passed
  since the reading, kills its process group once the publication exits or that time
  runs out, and exits with a status the app trusts only when no process of that
  group remains. After any other outcome the call keeps the lease until 415 seconds
  after the reading arrived. Connection, preparation and cleanup have their own
  bounds, so the whole call still ends within eight minutes.
- `declare_site_secret_incident(scope, kind)`: append an incident. Disclosure and
  process compromise incidents cover the named site. A deployment channel incident
  names a site and covers every site deploying from its image repository. A host
  compromise names a server that a record or a site still names, including one whose
  record was deleted once its sites were removed, and covers every site of the team,
  since the machine controls its SSH host key and may answer behind any other server
  record. A provider credential names the VPS provider integration holding it,
  including one the team deleted, and covers every site of the team, since ADR 0023
  turns its theft into a host compromise: a machine its holder controls or clones
  gives away the tokens and values it holds, and the team cannot tell which account
  or project another integration holds a token of, nor where a server added by hand
  runs. The incident blocks subsequent issuance and publication for the affected
  scope. On this device it first waits for publications already in flight, and
  publications starting meanwhile re-read the state after it. When the team blob
  exceeds the 256 MiB peers fetch, the incident is still recorded here and the
  command reports that other devices will not receive it. It does not freeze a
  running workload, revoke credentials or settle a recovery.

All four require a team administrator. No raw value crosses this IPC boundary;
`Team` remains redacted and debug formatting of a secret value is redacted too.
Members still cryptographically hold the encrypted team payload as specified by
ADR 0008; the command permissions are not a cryptographic exclusion of members.

## Persistence and publication

Each emission stores its UUID, site, value, observed team generation, incident
IDs and its direct parents, the site's head emissions when it was issued, in one
atomic CRDT leaf. The publisher receives the complete ancestry derived from those
parents. Emissions and incidents accumulate under separate UUIDs; a stale update
cannot delete them or rewrite an existing record. Concurrent emissions remain
visible and block publication until an administrator emits a new value after
observing both branches. All older values remain available for future recovery
and retirement. Issuance refuses a new emission once the site already has 4,096
earlier ones, the most ancestors the publisher accepts in one request, rather
than persisting a value that could never be published.

Emissions accumulate in the team blob. Since ADR 0024, peers fetch that blob
point to point after a gossip announcement and refuse it beyond 256 MiB, 32 times
the 8 MiB growth budget. Issuance refuses an emission once the blob would pass
that budget, like every write that adds records, and leaves the rest of the cap to
incident declarations, member removals and the union of branches kept offline,
which are never refused. An emission adds about 650 bytes with direct parents, so
a site reaches its ancestry limit first.

Compaction can leave two devices with histories that no longer merge. The sync
listener then keeps one side's bytes, yet neither side loses emissions or
incidents. The winning device adds the loser's records, and a losing device
holding records the winner lacks re-signs them onto the winner's snapshot
instead of adopting it verbatim.

The remote name includes the site UUID and the emission UUID. The publisher
sends the value through SSH stdin and then Podman stdin. It neither interpolates
values in argv nor stages them in a remote file. Code uploads are unique to an
invocation and removed afterwards. Podman owns the durable secret object.

The publisher holds the same deployment lock as deployment, key installation
and site removal. It rejects missing or removing registrations and stale or
concurrent attempts to advance the current emission. Every replay inspects the
actual secret, including its exact name and value; an existing object with a
different value fails. There is no `--replace` and no automatic deletion of old
names. A crash between object creation and the atomic metadata commit can be
retried. Server metadata contains only identifiers and causal/exposure data.

See the Podman 5.4.2 manuals for
[stdin creation](https://docs.podman.io/en/v5.4.2/markdown/podman-secret-create.1.html)
and [exact-value inspection](https://docs.podman.io/en/v5.4.2/markdown/podman-secret-inspect.1.html).

## Deliberate recovery boundary

Initial publication and replacement are refused once the team generation is
nonzero or a relevant incident exists. Rotating SSH keys cannot settle that
condition. This conservative first slice has no recovery acknowledgement or
trusted-host reset; even a previously exposed team without an existing site
secret cannot generate one through this path. Team administrators see the
affected sites holding emissions in a separate site secret notice, which tells
them to treat those secrets as exposed and stays until the recovery protocol
exists, and which lists apart the sites whose concurrent issuances a new secret
would settle, although the app cannot issue one yet. Sites whose removal was
requested are left out. The credential rotation notice follows exposed
credentials only, and clears once every server key rotation has settled and the
rotation is marked complete.

These checks act on the locally known team state. They do not provide the
cross-device recovery lease, workload/traffic freeze, deployment-channel
reconciliation, trusted-image restoration or persistent-state audit of ADR 0023.
A disconnected client cannot know a newly declared remote incident. Consequently,
normal deployment mounts remain disabled until that protocol is implemented.

APP_KEY migration, database credentials, third-party credentials, preview
secret sets, authenticated rotation probes and retirement/garbage collection
remain separate work. No existing secret is deleted by this implementation.

## Local verification

The [VM controller](deployment-vm.md) additionally executes
`site_secrets_over_real_ssh` in its disposable Debian 13 VM. It sends 8 MiB of
stdin while the SSH server emits 4 MiB before reading, verifying concurrent
channel drainage and EOF. It then exercises the real publisher and Podman:

- replay, conflicting values and stale emissions;
- non-root file mounts, old/new consumer isolation and container recreation;
- absence of values from process environment, OCI metadata and publication files;
- refusal after site removal begins.

Only fixture consumers are removed, followed by their unreferenced secret
objects. The controller deletes the VM and its ephemeral SSH keys. The ordinary
SSH/HTTPS deployment and CA-offline VM reboot remain part of the same run.

Rust tests cover encrypted persistence, IPC/debug redaction, concurrent CRDT
issuance and incidents, immutable history, administrator permissions and recovery
blocking. They also cover provider incidents covering the whole team, including
after an integration's deletion, deployment channel incidents across sites sharing a
repository, the ancestry limit and the team blob growth budget on issuance,
direct parents with the derived ancestry, site-secret records crossing an
unmergeable reconciliation, incident declarations and member removals waiting for
a publication in flight, a host compromise blocking every site of the team, and
incidents recorded locally when they cannot reach peers. Real gossip tests also
carry team blobs larger than one gossip message to the other device, including an
incident declared past that size and the merged history of two devices that
issued secrets while offline. They also deliver a removal tombstone to a member
removed while offline, once it reconnects, and show that neither a stalled provider,
a forged or oversized announcement nor a flood of unknown signers holds up a
member's change, and that concurrent blobs from two devices of one member both
arrive.
Python tests inject the object/metadata crash boundary and exercise input
validation, the predecessor limit against the request bound, collision handling
and redacted command diagnostics.

## Results, 2026-09-12

The full local controller passed in a disposable Debian 13 arm64 VM. The real
SSH/HTTPS deployment scenario served **17,576 requests with zero failures** and
completed in 485.10 seconds. The separate secret scenario passed in 24.27 seconds,
including full-duplex SSH, exact-value replay, conflicting/stale publications,
non-root mounts and consumer recreation. The VM then rebooted successfully with
the ACME and DNS fixtures stopped. Its VM and ephemeral keys were deleted.

| Local check                                                | Result                                                                  |
| ---------------------------------------------------------- | ----------------------------------------------------------------------- |
| Rust application suite                                     | 814 passed; 4 opt-in tests ignored                                      |
| Rust shim suite                                            | 9 passed                                                                |
| Strict workspace/all-targets Clippy                        | Passed with `-D warnings`                                               |
| Python deployment/key/secret tests                         | 57 passed; 1 Linux-only flock test skipped                              |
| Four TypeScript projects                                   | Passed                                                                  |
| Review-rule coverage                                       | 14 passed                                                               |
| Frontend lint                                              | No errors; 2 existing warnings in `scripts/error-kind-coverage.test.ts` |
| Rust and changed documentation formatting                  | Passed                                                                  |
| Real SSH/Podman secret test and full deployment controller | Passed                                                                  |

The Linux deployment scenario exercises native `flock`. Logs for this run are
in `/tmp/spin-site-secrets-qualification`. No hosted workflow, cloud deployment,
application build or image publication was run.

## Re-verification on 2026-09-13

This change was rebased onto the project rename. The rebase applied cleanly, and
a follow-up commit renamed what the publisher, its remote runner and their tests
still called `spin`: the server directory, the runtime module, the Podman secret
name and labels, the uploaded script and the qualification variables. Three later
commits fixed nine review findings across three review passes: incident coverage
for provider integrations, deleted integrations and shared deployment channels;
issuance bounded by the publisher's ancestry limit and by the team blob size, with
direct parents only; site-secret records carried across an unmergeable
reconciliation; incident declarations and member removals waiting for
publications in flight; and incidents recorded locally when they cannot reach
peers.

A fourth review pass showed that two devices issuing secrets while offline could
each stay within one gossip message and still exceed it once their histories
merged, after which no later incident reached the other device. ADR 0024 answers
it for every team change: gossip now only announces a blob, which peers fetch
point to point. The same pass asked revocations received from peers to wait for
publications in flight; the lease documentation explains why they apply at once.

A fifth pass found three more gaps. A change whose team blob exceeded what peers
fetch still reported a successful broadcast: commands now fail with an error saying
that the change stays on this device, while background credential rotations log it
rather than stop. A digest missing from the serving device's cache made it read and
hash every stored team blob: a digest column and its index now answer that lookup.
A loser blob that revoked a removal only its branch carried left the rotation
generation unchanged: it now advances the generation as the winner does.

A sixth pass bounded what could still stall. A device serving a team blob drops a
request that does not complete within 30 seconds. A whole secret publication,
connection and cleanup included, stops after eight minutes, since the lease it
holds keeps incident declarations and member removals waiting. A key rotation that
finds the server busy with a provisioning run, a deployment or a secret publication
starts again once that run ends.

A seventh pass found two more gaps. A rotation could wait behind its own run, so a
failed or cancelled rotation restarted forever: a rotation now waits only behind
another kind of run. A host compromise covered only the server record it named,
although the same machine can be registered twice: it then covered every record
reaching the machine's address.

An eighth pass found three more gaps. A removal persisted after a rotation settled
but before it released the server was left unrotated: a finished rotation now reads
the team generation once the server is released and rotates again when a removal
advanced it. A device answered anyone holding a digest with the full blob, without
limit: it now serves at most 64 MiB of team blobs a minute. A status check also
recomputed the relevant incidents for every emission; it now computes them once.

A ninth pass found three more gaps. The same machine registered under a host name
and an address escaped a host compromise declared on the other record: an incident
then recorded the SSH host key the declaring device pinned, a device whose pin
matched reported recovery, and no publication proceeded to a server presenting
that key. One peer could spend the whole response budget: it then got a quarter of
it. The personal blob still travels whole over gossip: it is refused before sending
when it does not fit one frame.

A tenth pass raised four findings. A compromised machine controls its SSH host key,
so an alias this device had never pinned escaped the incident once the attacker
replaced the key: a host compromise now blocks every site of the team, as a member
removal already does, without matching addresses or host keys. The response budget
was charged per endpoint id, which anyone can mint: a request now carries a
member's signature bound to the requesting endpoint, a device serves a team blob
only to a current member of that team, and it charges each response to that
member's signing identity. A removal tombstone fell out of the cache of recent blobs
after 16 publications, although it is never persisted: it now lives apart and is
served only to the removed member, on any of its devices. The device that removed
the member announces it again whenever a neighbor connects, until the 14 days of
eviction grace end or that device restarts. The pass also read the publisher's UUID
check as refusing site labels, but a secret names its site by the UUID the site was
linked under, never by the label of the site request: tests now pin that contract
on both sides.

An eleventh pass raised three findings in the transport. The listener awaited each
announced fetch in the team's single event loop, on unsigned announcements, so any
subscriber, a removed member included, could hold it indefinitely with a provider
that stalls. A member now signs each announcement for its team, and the listener
verifies it before any network I/O. Fetches run beside the loop in lanes, one per
identity the stored copy lists and one bounded lane shared by the others, so that a
stale device still hears from an admin added while it was away. A device runs one
fetch at a time per identity, keeps one of its four places for the shared lanes of
all its teams, and compares versions per providing device, since each device counts
its own. A failed fetch was only retried when a neighbor connected, which let a
removed member that stayed connected keep a stale team. It is now retried with a
capped exponential backoff, for a day for a team blob and for as long as a tombstone
is kept, and a fetch counts as done only once its blob authenticates. Finally, the union
of offline branches could outgrow what peers fetch. Record-adding writes still stop
at the 8 MiB growth budget, but peers now fetch team blobs up to 256 MiB, a response
larger than a share of the budget is still served once per window, a slow transfer gets
the time its size needs while a silent provider is dropped after 30 seconds, and a
device reads a persisted blob only for a current member with budget left.

A twelfth pass found that a device's blob version can go back. A device that lost a
fork adopts the survivors' branch verbatim, and peers that had fetched its higher
version then ignored its later announcements, removals and incidents included. Each
announcement now carries a signed sequence that only grows for its device, across
restarts, and floors and replacements compare that sequence instead of the blob
version. A device draws that sequence only for the team blob it still stores, so an
older blob never takes a later sequence than the blob that replaced it. Reviewing the
fix also showed that when two branches could not merge, a removal or a role change
held by only one of them could be lost: the device on either side now re-signs every
member change the combined control log decides, and keeps the higher rotation
generation.

A thirteenth pass raised three findings. Concurrent requests of one member for a
persisted team blob all passed the budget check before the first response was
charged, so each read up to 256 MiB from the database: a request now reserves the
read for its signer until its response is charged, and concurrent requests from any
key read a changed team copy for its members once. Removal tombstones lived only in
memory under a cap of 64, so a burst of removals or a restart could leave a removed
member unable to authenticate its eviction: a removal now writes its tombstone in
the same transaction as the team blob, and sync loads the unexpired ones when it
starts and again just before it becomes available. A fetched blob that settled
without a floor was downloaded again at each re-announcement: the lanes now turn its
digest away as that kind until its horizon, waiting announcements included, bound
the records of unknown identities apart, and forget them once the stored copy
changes. Reviewing these fixes showed that a misversioned announcement turned the
genuine blob away for everyone, so a blob ignored only for its announced version
keeps the version it signs, and announcements under that version still pass. It also
showed that an announcement understating a genuine blob's size made its holder
stream the blob at every retry, so a request now names the size and a holder answers
only when its blob has exactly that length.

A fourteenth pass raised two findings. A provider credential incident covered only
the servers of the integration it named, although another integration may hold a
token of the same account or project, which the team cannot tell apart, and a server
added by hand may run there too: as ADR 0023 escalates such a theft into a host
incident, it now covers every site of the team. A device also announced its pending
tombstones again in hash map order, so that when a member was removed, added back
and removed again within the retention, the older tombstone could take the higher
sequence and hide the newer one until the next round: tombstones now go out in the
order their removals recorded them, kept across restarts whatever the clock, and a
new tombstone never takes its sequence in the middle of such a round. Reviewing
these fixes also showed that site secret recovery kept the credential rotation
notice open under a member removal message that marking the rotation complete never
cleared: blocked site secrets now have their own notice, which tells an exposure
apart from concurrent issuances.

A fifteenth pass raised three findings. A host compromise could not be declared on a
server whose record was deleted once its sites were removed, although deleting a
record proves nothing about the machine and the incident covers every site anyway:
it now accepts any server that a record or a site still names, and nothing else,
since an incident stays in the team blob forever. Deleting a team dropped the
tombstones this device still owed its removed members and left the topic that
announces them: the deletion is now refused until their retention ends, in one
statement under the lease and the lock a removal takes, and the device leaves the
topic only once the team is gone. And a failed read of the team generation around a
key rotation dropped the only trigger that rotates again for a removal landing
meanwhile: both reads now retry with a backoff capped at five minutes, for a day at
most, until they succeed or the team is gone.

A sixteenth pass found that a publication past its local deadline, or cut off by a
lost connection, only dropped the client side of the SSH command: the uploaded
publisher could still take the deployment lock and create a secret after the command
had released the lease that held a member removal or an incident back. The uploaded
script now supervises its own publication on the server, against a deadline 400
seconds of server uptime after a reading of the boot id and uptime that the app
takes before the upload. The supervisor reads the uptime once more to refuse a start
past that deadline or on another boot, and counts the rest on the boot clock, which
never blocks. It runs the publication in its own process group and kills that group
when the publication exits, however it exits, or when the deadline comes, since a
Podman client killed on its 30-second timeout, or a publication killed from outside,
could otherwise leave a child that still creates the secret. A publication whose
Podman call times out kills its whole group itself, so that the Podman child dies
with the process holding the deployment lock. The supervisor exits with a status the
app trusts only once no process of that group remains, and the publication kills its
own group if the supervisor dies first. After a transport failure or any other exit,
the call keeps the lease until 415 seconds after the reading arrived, ten seconds
past the time the supervisor gives killed processes to exit. A channel that fails to
open releases the lease at once, since the command was never sent, a preparation cut
off by its deadline still removes the uploaded script, and a publication waits at
most 240 seconds for the deployment lock. Killing the supervisor and the publication
together from outside still lets a Podman call they started finish on its own. The
lease lives in memory, so quitting the app releases it at once. A declaration made
after a restart then applies without waiting, as one received from a peer does, and
a publication still running stops at its deadline on the server.

A seventeenth pass found that members racing for a persisted team blob that had left
the recent cache each loaded their own copy, up to 256 MiB, since a response was
charged to the budget only once its read had completed, and the budget then refused
the copies loaded after the window was spent. A persisted read now spends its length
from the window and from its signer's share before it loads, so that a request
arriving meanwhile finds those bytes spent. A read that ends without an answer keeps
them spent, so that cancelled reads cannot hold the window at no cost.

An eighteenth pass raised three findings. A device whose two loads of the recorded
tombstones failed at startup still reported sync ready, and nothing loaded them
before a restart, since neighbor and lag events only announce the tombstones held in
memory: a failed load is now tried again in the background, with a delay doubling up
to five minutes and without the sync lock commands wait for, until it succeeds or
sync stops. A load also restores the order of removals under one lock, so that no
announcement round sees it half restored: every recorded tombstone, held already or
not, takes its place again in the order the removals recorded them, and one
published after the records were read goes after them. A joiner read an invitation
answer up to the 256 MiB peers fetch before parsing it, although an accepted answer
carries the team blob its invitation has just grown within the 8 MiB growth budget,
JSON around one base64 string that escaping grows by a few bytes: it now reads at
most that budget plus 4 KiB of framing. And a provider credential incident was
refused once its integration had been deleted along with the servers it created:
deleting a VPS provider integration now records its identifier and provider in the
team blob, append-only like incidents and carried with them across an unmergeable
divergence, and the incident accepts it.

A nineteenth pass raised two findings. The listener of a team awaited a whole
tombstone round on each neighbor or lag event, drawing a sequence and broadcasting
every retained tombstone, so that announcements and completed fetches waited behind
the round: rounds now run in a task beside the listener, which only asks for them,
one round at a time and at least a second after the previous one, the requests made
meanwhile coalescing into one more, and recording a sequence never lowers the one
recorded, which a round stopped during its draw could otherwise do. And a device
kept a refused blob request's connection open for its ten-second linger, although
the request cost its peer no response budget: a refused request now gets its empty
answer and is closed with a code the fetching device reads as the blob not being
held, as soon as the peer acknowledges that answer or after two seconds.

The disposable VM controller passed again on commit `9bec679`, whose supervisor
starts, kills and reaps the publication on the server. The SSH/HTTPS deployment
scenario served **13,184 HTTPS requests with zero failures** in 706.77 seconds, the
secret scenario passed in 25.38 seconds through the supervisor, the real QUIC gossip
convergence passed, and after a VM reboot with the ACME and DNS fixtures stopped,
HTTPS and both proxy Units recovered. The controller deleted its VM. Earlier runs on
`744801b`, `d03f076` and `7d8b412` had passed with 21,424, 13,158 and 13,474
requests.

The local checks ran on macOS arm64 with every fix:

| Local check                         | Result                       |
| ----------------------------------- | ---------------------------- |
| Rust workspace tests                | 1002 passed; 6 ignored       |
| Strict workspace/all-targets Clippy | Passed with `-D warnings`    |
| Rust formatting                     | Passed                       |
| Python deployment/secret tests      | 69 passed; 1 skipped         |
| Authorized key rotation tests       | 2 passed                     |
| Four TypeScript projects            | Passed                       |
| Bun tests                           | 70 passed across 8 files     |
| Frontend lint and i18n extraction   | Passed                       |
| `src/bindings.ts`                   | Unchanged by the export test |

`vp run format:check` reports only `src-tauri/tauri.conf.json`, which this change
does not touch and which `main` has since reformatted.

The controller then ran in a disposable Tart VM, since replaced by the [Incus VM](deployment-vm.md). On commit
`2dff399`, which carries the seventeenth to nineteenth passes, the SSH/HTTPS
deployment scenario served **44,780 HTTPS requests with zero failures** in 668.60
seconds, the secret scenario passed in 25.95 seconds, the real QUIC gossip
convergence passed, and after a guest poweroff and a new boot with the ACME and DNS
fixtures stopped, HTTPS and both proxy Units recovered. The controller deleted its
VM.
