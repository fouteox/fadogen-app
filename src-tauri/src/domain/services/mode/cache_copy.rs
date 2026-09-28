//! The logical copy of a project's cache keys at its mode switch (ADR 0025).
//!
//! A Redis or Valkey instance has no database per project: the only thing
//! that tells one project's keys from another's is the prefix its
//! configuration gives them, which the `.env` derivation reads. The copy
//! works under those prefixes and touches nothing else, so the shared
//! native instance keeps serving every other project through the gesture.
//!
//! Each direction has its own shape. Into the pod, the member declares
//! itself a replica of the native instance through the host gateway, waits
//! for the full synchronization, becomes a master again and prunes what is
//! not the project's; back out, `MIGRATE ... COPY REPLACE KEYS` carries the
//! project's keys in batches, TTLs and all, without touching the rest of
//! the instance.
//!
//! The target is saved first, like every other copy, and the backup is the
//! RDB of a reserve server the member runs for the length of the phase: a
//! reserve replicates the target, keeps only the project's prefixes and
//! saves, and a restore starts one back from that file and migrates it into
//! the target. Nothing else reads an RDB, and nothing else bounds a backup
//! of an instance two modes share.

use std::path::{Path, PathBuf};

use crate::domain::servers::provisioning::shell_quote;
use crate::domain::services::datastore::model::ServiceVersion;
use crate::domain::services::error::Result;
use crate::domain::services::mode::copy_due::CopyMember;
use crate::domain::services::mode::data_copy::{
    self, BACKUP_CHANNEL, CopyDirection, MemberCopy, Phase, Side, ready_loop,
};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::native_link;
use crate::domain::services::mode::projects::{ProjectNativeInputs, ProjectPod};
use crate::domain::units::catalog::{self, CacheEngine, CachePrefixes};
use crate::infra::podman::PodmanPort;
use crate::shared::event_emitter::EventEmitter;

/// Where the reserve server lives inside the member, for the length of one
/// phase: `/tmp` is the member's own, never the project's volume.
const RESERVE_DIR: &str = "/tmp/fadogen-cache-reserve";

/// The reserve's RDB file, under [`RESERVE_DIR`], the backup itself.
const RESERVE_RDB: &str = "reserve.rdb";

/// The socket the reserve answers on. It publishes no port at all: a member
/// listens on the one the project's `.env` names, and a second port inside
/// that same container could only collide with it.
const RESERVE_SOCKET: &str = "/tmp/fadogen-cache-reserve/reserve.sock";

/// Keys per `MIGRATE`, and per `UNLINK`: what the bench of 2026-09-15
/// measured, 201 500 keys in 1,7 s and a prune in 1,5 s.
const MIGRATE_BATCH: usize = 1000;
const PRUNE_BATCH: usize = 2000;

/// What one `MIGRATE` waits for the other side, in milliseconds.
const MIGRATE_TIMEOUT: u32 = 5000;

/// A project's cache member, as the copy addresses it on both sides.
///
/// The two sides share a port, like the database member: the project's
/// `.env` names it, the member listens on it inside its pod, and the
/// project's native instance IS the installed service listening on it
/// (ADR 0025).
#[derive(Debug, Clone, Copy)]
pub struct CacheMember<'a> {
    pub slug: &'a str,
    pub engine: CacheEngine,
    pub port: u16,
    /// The ACL user the project's `.env` names, which the member was
    /// started with; empty means the default user.
    pub username: &'a str,
    /// `REDIS_PASSWORD`; empty means no authentication, Laravel's default.
    pub password: &'a str,
    /// The key prefixes this project writes under, which bound everything
    /// the copy reads, prunes and migrates.
    pub prefixes: &'a [String],
}

/// One member's copy, everything its scripts need on both sides.
pub struct CacheCopy<'a> {
    pub direction: CopyDirection,
    pub member: CacheMember<'a>,
    /// The address the member reaches the host loopback on, an OS constant
    /// the app injects (ADR 0025).
    pub gateway: &'a str,
    /// Where the target's backup lives for the length of the gesture.
    pub backup_dir: &'a Path,
    /// How long the member may take to start, which bounds the wait of a
    /// copy into the container. `None` on the way back, where the gesture
    /// starts the member itself.
    pub member_start_timeout: Option<std::time::Duration>,
    /// The project this member belongs to, which the progress events name.
    pub project_id: &'a str,
}

impl<'a> CacheCopy<'a> {
    /// The copy a resolved pod's cache needs at its switch, `None` when
    /// nothing can cross: a project with no cache, a project whose keys
    /// carry no prefix of their own, a platform that runs no pod, or a
    /// native instance that is not the member's own engine and major on
    /// the shared port, the rule of same version is what lets a logical
    /// copy cross (ADR 0025), and the plan says so on the way back.
    pub fn of_pod(
        pod: &'a ProjectPod,
        installed: &[ServiceVersion],
        direction: CopyDirection,
        backup_dir: &'a Path,
        platform: Platform,
    ) -> Option<Self> {
        let cache = pod.cache.as_ref()?;
        let CachePrefixes::Known(prefixes) = &cache.prefixes else {
            return None;
        };
        let major = catalog::image_major(&cache.image.tag);
        data_copy::native_instance(
            installed,
            native_link::cache_service_type(cache.engine),
            major,
            cache.port,
        )?;
        Some(Self {
            direction,
            member: CacheMember {
                slug: &pod.slug,
                engine: cache.engine,
                port: cache.port,
                username: &cache.username,
                password: &cache.password,
                prefixes,
            },
            gateway: platform.host_gateway()?,
            backup_dir,
            member_start_timeout: Some(pod.member_start_timeout(CopyMember::Cache)),
            project_id: &pod.project_id,
        })
    }

    /// This cache member's copy, as the shared frame runs it.
    pub(super) fn member_copy(&self) -> MemberCopy<'_> {
        let container = catalog::project_cache_container_name(self.member.slug);
        MemberCopy {
            direction: self.direction,
            service: format!("{container}.service"),
            container,
            backup: backup_path(self),
            start_timeout: self.member_start_timeout,
            name: self.member.slug,
            project_id: self.project_id,
        }
    }
}

/// Where the target's backup file lives: one per member, keyed like its
/// volume, so two projects, or one project's two engines, never collide.
fn backup_path(copy: &CacheCopy<'_>) -> PathBuf {
    copy.backup_dir.join(format!(
        "{}.{}.rdb.gz",
        copy.member.slug,
        copy.direction.in_backup_name()
    ))
}

/// What a return to the Native mode needs of the project's cache, read on
/// the state the plan has just settled: the `.env`'s port and the
/// instances the machine now has, never what preceded them.
pub struct NativeReturnCache {
    gateway: &'static str,
    slug: String,
    engine: CacheEngine,
    port: u16,
    username: String,
    password: String,
    prefixes: Vec<String>,
    project_id: String,
}

impl NativeReturnCache {
    /// `None` when nothing can cross: a project with no cache, keys with
    /// no prefix of their own, a pod that never deposited a cache member,
    /// or a native instance that is not that member's engine and major on
    /// the port the `.env` names, the rule of same version, which the
    /// plan has already warned about (ADR 0025).
    pub fn read(inputs: &ProjectNativeInputs, platform: Platform) -> Option<Self> {
        let (Some(derived), Some(gateway)) =
            (inputs.derived.cache.as_ref(), platform.host_gateway())
        else {
            return None;
        };
        let CachePrefixes::Known(prefixes) = &derived.prefixes else {
            return None;
        };
        let (engine, major) = inputs.deposited_cache.as_ref()?;
        data_copy::native_instance(
            &inputs.installed,
            native_link::cache_service_type(*engine),
            major,
            derived.port,
        )?;
        Some(Self {
            gateway,
            slug: inputs.slug.clone(),
            engine: *engine,
            port: derived.port,
            username: derived.username.clone(),
            password: derived.password.clone(),
            prefixes: prefixes.clone(),
            project_id: inputs.project_id.clone(),
        })
    }

    /// This return as the copy takes it.
    pub fn copy<'a>(&'a self, backup_dir: &'a Path) -> CacheCopy<'a> {
        CacheCopy {
            direction: CopyDirection::ToNative,
            member: CacheMember {
                slug: &self.slug,
                engine: self.engine,
                port: self.port,
                username: &self.username,
                password: &self.password,
                prefixes: &self.prefixes,
            },
            gateway: self.gateway,
            backup_dir,
            member_start_timeout: None,
            project_id: &self.project_id,
        }
    }
}

/// Copies one project's cache keys across its switch.
pub async fn copy_cache(
    podman: &impl PodmanPort,
    copy: &CacheCopy<'_>,
    emitter: &EventEmitter,
) -> Result<()> {
    // A cache has nothing to probe before its copy: every key crosses.
    data_copy::run_member_copy(
        podman,
        &copy.member_copy(),
        emitter,
        None,
        |phase, backup| Ok(cache_script(copy, phase, backup)),
    )
    .await
}

/// Which client the member ships, which is also the one every side of this
/// copy is addressed with: both speak the same protocol, and the scripts
/// only ever run inside the member.
fn client_program(engine: CacheEngine) -> &'static str {
    match engine {
        CacheEngine::Redis => "redis-cli",
        CacheEngine::Valkey => "valkey-cli",
    }
}

fn server_program(engine: CacheEngine) -> &'static str {
    match engine {
        CacheEngine::Redis => "redis-server",
        CacheEngine::Valkey => "valkey-server",
    }
}

/// How a client addresses one side.
///
/// The member is reached on the pod's own loopback, with the identity the
/// project's `.env` names, the very one the member was started with, and
/// the password travels in the environment, never on a command line the
/// Machine's process list would show. The native instance is joined through
/// the host gateway on the port the `.env` names, where Fadogen's own
/// installation listens without any authentication at all.
fn client(copy: &CacheCopy<'_>, side: Side) -> String {
    let member = &copy.member;
    let program = client_program(member.engine);
    if side.is_the_member(copy.direction) {
        let user = if member.username.is_empty() {
            String::new()
        } else {
            format!(" --user {}", shell_quote(member.username))
        };
        let password = if member.password.is_empty() {
            String::new()
        } else {
            format!("REDISCLI_AUTH={} ", shell_quote(member.password))
        };
        format!("{password}{program} -h 127.0.0.1 -p {}{user}", member.port)
    } else {
        format!(
            "{program} -h {} -p {}",
            shell_quote(copy.gateway),
            member.port
        )
    }
}

/// The reserve's own client, on its socket. It is a fresh server this
/// gesture starts and stops, with no identity of its own.
fn reserve_client(copy: &CacheCopy<'_>) -> String {
    format!("{} -s {RESERVE_SOCKET}", client_program(copy.member.engine))
}

/// How one side is reached by a server replicating it: the host and the
/// port, as `REPLICAOF` takes them.
fn address(copy: &CacheCopy<'_>, side: Side) -> String {
    if side.is_the_member(copy.direction) {
        format!("127.0.0.1 {}", copy.member.port)
    } else {
        format!("{} {}", shell_quote(copy.gateway), copy.member.port)
    }
}

/// Whether one side answers yet, and is done loading: `PING` is refused
/// while a server loads its dataset, so the reply itself is the proof, and
/// the probe carries no credential the client does not already hold.
fn ready(copy: &CacheCopy<'_>, name: &str, side: Side) -> String {
    ready_loop(
        name,
        &format!("[ \"$({} PING 2>/dev/null)\" = PONG ]", client(copy, side)),
    )
}

/// The `AUTH2`/`AUTH` option one side's identity gives `MIGRATE`, empty
/// when the destination asks for none. The credential travels inside the
/// command, which reaches the client on standard input.
fn migrate_auth(copy: &CacheCopy<'_>, side: Side) -> String {
    let member = &copy.member;
    if !side.is_the_member(copy.direction) || member.password.is_empty() {
        return String::new();
    }
    if member.username.is_empty() {
        format!("AUTH {} ", shell_quote(member.password))
    } else {
        format!(
            "AUTH2 {} {} ",
            shell_quote(member.username),
            shell_quote(member.password)
        )
    }
}

/// A key prefix as the server's own `SCAN` pattern reads it: everything
/// the glob would otherwise take as a wildcard is escaped, so a prefix
/// carrying `*` matches itself and not every key beside it.
fn scan_pattern(prefix: &str) -> String {
    let mut pattern = String::with_capacity(prefix.len() + 1);
    for c in prefix.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            pattern.push('\\');
        }
        pattern.push(c);
    }
    pattern.push('*');
    shell_quote(&pattern)
}

/// The shell `case` pattern of the project's own keys: a quoted prefix is
/// literal inside a pattern, whatever it carries, and only the trailing
/// `*` is a wildcard.
fn case_patterns(prefixes: &[String]) -> String {
    prefixes
        .iter()
        .map(|prefix| format!("{}*", shell_quote(prefix)))
        .collect::<Vec<_>>()
        .join("|")
}

/// The shell function every scan feeds: it accumulates keys and hands each
/// full batch to `flush`, which its caller defines. `skip` is the test that
/// leaves a key where it is.
fn batch_function(skip: &str, size: usize) -> String {
    format!(
        "batch() {{\n  set --\n  n=0\n  while IFS= read -r key; do\n{skip}    set -- \"$@\" \
         \"$key\"\n    n=$((n+1))\n    if [ \"$n\" -ge {size} ]; then flush \"$@\"; set --; \
         n=0; fi\n  done\n  [ \"$n\" -eq 0 ] || flush \"$@\"\n}}\n"
    )
}

/// Walks every logical database one side holds, as `INFO keyspace` lists
/// them, with `$db` naming the one being walked.
///
/// A project's keys are bounded by their prefix, never by one database:
/// Laravel's own configuration puts its cache on database 1
/// (`REDIS_CACHE_DB`) and leaves its queues and sessions on 0, and another
/// framework numbers them as it pleases. Walking one alone would carry half
/// a project, and, on the way in, drop the other half.
fn each_database(client: &str, body: &str) -> String {
    format!(
        "for db in $({client} INFO keyspace | sed -n 's/^db\\([0-9]*\\):.*/\\1/p' | tr -d \
         '\\r'); do\n{body}done\n"
    )
}

/// One database's keys, scanned into `batch`. `--scan` never blocks the
/// server, and a scan that breaks mid-stream is caught by its own receipt:
/// a POSIX shell has no `pipefail`, and a truncated list would quietly
/// carry half a project.
fn scan_into_batches(source: &str, pattern: Option<&str>) -> String {
    let receipt = data_copy::DUMP_RECEIPT;
    let pattern = pattern.map_or(String::new(), |pattern| format!(" --pattern {pattern}"));
    format!(
        "  rm -f {receipt}\n  {{ {source} -n \"$db\" --scan{pattern} || echo failed > \
         {receipt}; }} | batch\n  [ ! -s {receipt} ] || exit 21\n"
    )
}

/// Every prefix of the project, scanned one after the other into `batch`.
fn scan_each_prefix(copy: &CacheCopy<'_>, source: &str) -> String {
    copy.member
        .prefixes
        .iter()
        .map(|prefix| scan_into_batches(source, Some(&scan_pattern(prefix))))
        .collect()
}

/// Drops every key that is NOT the project's, which is what a full
/// replication leaves behind: the whole instance crossed, and only the
/// project's prefixes belong in its pod.
fn prune(copy: &CacheCopy<'_>, client: &str) -> String {
    format!(
        "flush() {{ {client} -n \"$db\" UNLINK \"$@\" >/dev/null; }}\n{}{}",
        batch_function(
            &format!(
                "    case \"$key\" in {}) continue ;; esac\n",
                case_patterns(copy.member.prefixes)
            ),
            PRUNE_BATCH,
        ),
        each_database(client, &scan_into_batches(client, None)),
    )
}

/// Drops the project's OWN keys on the target, and nothing else: a native
/// instance every project shares is emptied of this project alone.
fn clear(copy: &CacheCopy<'_>, client: &str) -> String {
    format!(
        "flush() {{ {client} -n \"$db\" UNLINK \"$@\" >/dev/null; }}\n{}{}",
        batch_function("", PRUNE_BATCH),
        each_database(client, &scan_each_prefix(copy, client)),
    )
}

/// Copies the project's keys from one server to another, database by
/// database and in batches, TTLs carried by `MIGRATE` itself. `COPY` leaves
/// the source untouched and `REPLACE` overwrites a key the target already
/// has; a refusal, the two engines disagreeing on an RDB payload, say,
/// exits instead of passing for an empty copy.
fn migrate(copy: &CacheCopy<'_>, from: &str, to: Side) -> String {
    let command = format!(
        "{from} -n \"$db\" MIGRATE {} \"\" \"$db\" {MIGRATE_TIMEOUT} COPY REPLACE {}KEYS",
        address(copy, to),
        migrate_auth(copy, to),
    );
    format!(
        "flush() {{\n  moved=$({command} \"$@\") || exit 22\n  case \"$moved\" in OK|NOKEY) \
         ;; *) exit 22 ;; esac\n}}\n{}{}",
        batch_function("", MIGRATE_BATCH),
        each_database(from, &scan_each_prefix(copy, from)),
    )
}

/// Makes one server a replica of another until the full synchronization
/// lands, then a master again. The trap is what keeps a member out of the
/// read-only state a failure would otherwise leave it in, its project
/// would come back to a cache refusing every write.
///
/// The trap names a function instead of carrying the release itself: its
/// action is text the shell reads again when it fires, and the replica's
/// client, with the identity the `.env` gives it, is written once, at the
/// same quoting level as every other line.
fn replicate(copy: &CacheCopy<'_>, replica: &str, of: Side) -> String {
    let member = &copy.member;
    let mut script = String::new();
    // A replica authenticates against its master exactly as a client does;
    // Fadogen's own native instances ask for nothing.
    if of.is_the_member(copy.direction) && !member.password.is_empty() {
        if !member.username.is_empty() {
            script.push_str(&format!(
                "{replica} CONFIG SET masteruser {} >/dev/null\n",
                shell_quote(member.username)
            ));
        }
        script.push_str(&format!(
            "{replica} CONFIG SET masterauth {} >/dev/null\n",
            shell_quote(member.password)
        ));
    }
    script.push_str(&format!(
        "release_replica() {{ {replica} REPLICAOF NO ONE >/dev/null 2>&1 || true; }}\ntrap \
         release_replica EXIT\n{replica} REPLICAOF {} \
         >/dev/null\ni=0\nuntil {replica} INFO replication | grep -q \
         'master_link_status:up'; do i=$((i+1)); [ \"$i\" -lt 300 ] || exit 11; sleep 1; \
         done\n{replica} REPLICAOF NO ONE >/dev/null\ntrap - EXIT\n",
        address(copy, of)
    ));
    script
}

/// Starts the reserve server, on a directory of its own and no port at
/// all: `fresh` wipes what a previous gesture left, and a restore writes
/// its RDB there first so the server loads it as it starts.
fn start_reserve(copy: &CacheCopy<'_>, backup: Option<&str>) -> String {
    let reserve = reserve_client(copy);
    let mut script = format!("rm -rf {RESERVE_DIR}\nmkdir -p {RESERVE_DIR}\n");
    if let Some(backup) = backup {
        // The heredoc's delimiter cannot appear in its body: the backup
        // reached the host through `decode_base64`, which refuses anything
        // outside the base64 alphabet, and `FADOGEN_BACKUP` carries an
        // underscore.
        script.push_str(&format!(
            "base64 -d <<'FADOGEN_BACKUP' | gzip -d > {RESERVE_DIR}/{RESERVE_RDB}\n{backup}\n\
             FADOGEN_BACKUP\n"
        ));
    }
    // The log file is what keeps the reserve off the channel the backup
    // travels on: a daemonized server with none writes its own startup
    // lines on standard output, which a backup phase has already handed to
    // standard error, but this one is written before that phase ever runs
    // it, and outlives it.
    script.push_str(&format!(
        "{} --port 0 --unixsocket {RESERVE_SOCKET} --dir {RESERVE_DIR} --dbfilename {RESERVE_RDB} \
         --logfile {RESERVE_DIR}/reserve.log --save '' --appendonly no --daemonize yes\n",
        server_program(copy.member.engine)
    ));
    script.push_str(&ready_loop(
        "reserve_ready",
        &format!("[ \"$({reserve} PING 2>/dev/null)\" = PONG ]"),
    ));
    script
}

/// Stops the reserve. A server that will not stop never fails the phase:
/// the next gesture wipes its directory before starting its own.
fn stop_reserve(copy: &CacheCopy<'_>) -> String {
    format!(
        "{} SHUTDOWN NOSAVE >/dev/null 2>&1 || true\n",
        reserve_client(copy)
    )
}

/// One phase's script, as the member's `/bin/sh` runs it.
fn cache_script(copy: &CacheCopy<'_>, phase: Phase, backup: Option<&str>) -> String {
    let target = client(copy, Side::Target);
    let source = client(copy, Side::Source);
    let reserve = reserve_client(copy);
    let ready_target = ready(copy, "target_ready", Side::Target);
    match (phase, copy.direction) {
        // The target's own keys, under the project's prefixes and nothing
        // else: a reserve server replicates it whole, drops what is not the
        // project's, and saves the RDB this backup is.
        (Phase::Backup, _) => format!(
            "set -eu\n{BACKUP_CHANNEL}{ready_target}{}{}{}{reserve} SAVE >/dev/null\ngzip -c \
             {RESERVE_DIR}/{RESERVE_RDB} | base64 >&3\n{}",
            start_reserve(copy, None),
            replicate(copy, &reserve, Side::Target),
            prune(copy, &reserve),
            stop_reserve(copy),
        ),
        // The member takes the native instance whole, that is what a full
        // synchronization is, then becomes a master again and keeps only
        // the project's keys.
        (Phase::Load, CopyDirection::ToContainer) => format!(
            "set -eu\n{ready_target}{}{}{}",
            ready(copy, "source_ready", Side::Source),
            replicate(copy, &target, Side::Source),
            prune(copy, &target),
        ),
        // Nothing replicates a native instance every project shares: the
        // project's own keys are dropped there and migrated back in, one
        // batch at a time, and every other key stands.
        (Phase::Load, CopyDirection::ToNative) => format!(
            "set -eu\n{ready_target}{}{}{}",
            ready(copy, "source_ready", Side::Source),
            clear(copy, &target),
            migrate(copy, &source, Side::Target),
        ),
        // The member's volume is the project's alone, and a load that
        // failed halfway may have left the whole native instance in it:
        // nothing short of emptying it puts it back where it was.
        (Phase::Restore, CopyDirection::ToContainer) => format!(
            "set -eu\n{ready_target}{}{target} REPLICAOF NO ONE >/dev/null\n{target} FLUSHALL \
             >/dev/null\n{}{}",
            start_reserve(copy, backup),
            migrate(copy, &reserve, Side::Target),
            stop_reserve(copy),
        ),
        (Phase::Restore, CopyDirection::ToNative) => format!(
            "set -eu\n{ready_target}{}{}{}{}",
            start_reserve(copy, backup),
            clear(copy, &target),
            migrate(copy, &reserve, Side::Target),
            stop_reserve(copy),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prefixes() -> Vec<String> {
        vec!["app-database-".to_string(), "app_horizon:".to_string()]
    }

    /// The start timeout a project member's Unit writes, as a copy into the
    /// container is handed it.
    const MEMBER_START_TIMEOUT: Option<std::time::Duration> =
        Some(std::time::Duration::from_secs(90));

    fn member(prefixes: &[String]) -> CacheMember<'_> {
        CacheMember {
            slug: "app",
            engine: CacheEngine::Redis,
            port: 6379,
            username: "",
            password: "",
            prefixes,
        }
    }

    fn copy<'a>(direction: CopyDirection, prefixes: &'a [String], dir: &'a Path) -> CacheCopy<'a> {
        CacheCopy {
            direction,
            member: member(prefixes),
            gateway: "host.containers.internal",
            backup_dir: dir,
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "ab123456",
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_copy_into_the_container_waits_for_a_cache_member_still_activating() {
        // The cache member has a service of its own, which no identity
        // reconciliation ever reads: its copy is the only one to wait for
        // it (issue #204).
        use crate::infra::podman::CommandOutput;
        use crate::infra::podman::fake::{PodmanCall, ScriptedPodman};
        let answer = |code: i32, stdout: &str| CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let podman = ScriptedPodman::new()
            .ssh_output(answer(3, "activating\n"))
            .ssh_output(answer(0, "active\n"))
            .ssh_output(answer(0, "H4sIAAAAAAAAA+3BMQ==\n"))
            .ssh_output(answer(0, ""));
        let emitter: EventEmitter = std::sync::Arc::new(|_: &str, _: serde_json::Value| {});

        copy_cache(
            &podman,
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            &emitter,
        )
        .await
        .expect("the copy waits, then passes");

        let calls = podman.calls();
        // The frame is shared with the database copy, whose PostgreSQL
        // member probes its source first: a cache has nothing to probe.
        assert_eq!(
            calls.len(),
            4,
            "two reads, the save, the load, and no probe"
        );
        for read in &calls[..2] {
            assert_eq!(
                read,
                &PodmanCall::ssh(&[
                    "systemctl",
                    "--user",
                    "is-active",
                    "fadogen-app-cache.service"
                ])
            );
        }
    }

    /// The two programs a phase runs, standing in for the servers: they
    /// record every invocation and answer the least the scripts read, one
    /// logical database at a time. A phase is then run by a real
    /// `/bin/sh`, which is what these scripts are written for, nothing
    /// here reaches a network.
    fn fake_servers(dir: &Path, keys: &[(u32, &str)]) -> PathBuf {
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let listing: String = keys
            .iter()
            .map(|(db, key)| format!("{db} {key}\n"))
            .collect();
        std::fs::write(dir.join("keys"), listing).unwrap();
        let client = format!(
            r#"#!/bin/sh
printf '%s\n' "${{REDISCLI_AUTH+REDISCLI_AUTH=$REDISCLI_AUTH }}$*" >> "{log}"
case "$*" in
  *'REPLICAOF NO ONE'*) ;;
  *REPLICAOF*) [ -z "$FAKE_REFUSES_REPLICATION" ] || {{ echo ERR; exit 1; }} ;;
esac
db=0
pattern=
scan=
for arg in "$@"; do
  if [ -n "$next_is_pattern" ]; then pattern=$arg; next_is_pattern=; continue; fi
  if [ -n "$next_is_db" ]; then db=$arg; next_is_db=; continue; fi
  case "$arg" in
    -n) next_is_db=1 ;;
    --scan) scan=1 ;;
    --pattern) next_is_pattern=1 ;;
    PING) echo PONG; exit 0 ;;
    replication) echo 'master_link_status:up'; exit 0 ;;
    keyspace)
      cut -d' ' -f1 < "{keys}" | sort -u | while IFS= read -r n; do
        printf 'db%s:keys=1,expires=0\r\n' "$n"
      done
      exit 0 ;;
    MIGRATE) echo OK; exit 0 ;;
  esac
done
if [ -n "$scan" ]; then
  while IFS=' ' read -r n key; do
    [ "$n" = "$db" ] || continue
    [ -z "$pattern" ] && {{ echo "$key"; continue; }}
    case "$key" in $pattern) echo "$key" ;; esac
  done < "{keys}"
  exit 0
fi
echo OK
"#,
            log = dir.join("calls").display(),
            keys = dir.join("keys").display(),
        );
        std::fs::write(bin.join("redis-cli"), client).unwrap();
        // The reserve's server only has to leave an RDB where its client
        // says it saved one.
        std::fs::write(
            bin.join("redis-server"),
            "#!/bin/sh\nmkdir -p /tmp/fadogen-cache-reserve\n: > \
             /tmp/fadogen-cache-reserve/reserve.rdb\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for program in ["redis-cli", "redis-server"] {
                std::fs::set_permissions(bin.join(program), std::fs::Permissions::from_mode(0o755))
                    .unwrap();
            }
        }
        bin
    }

    /// Held by every phase a test runs: the reserve lives in the fixed
    /// `RESERVE_DIR` of the host running the tests, which each phase wipes
    /// and fills, and two of them at once would trip over each other.
    static RESERVE_DIR_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// One phase's script run by a real shell against the fake servers,
    /// with every command it gave them. `refuse_replication` has them turn
    /// down any `REPLICAOF` but the one that makes a master again.
    async fn run_phase(
        script: &str,
        keys: &[(u32, &str)],
        refuse_replication: bool,
    ) -> (std::process::Output, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_servers(dir.path(), keys);
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(script).env(
            "PATH",
            format!(
                "{}:{}",
                bin.display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        );
        if refuse_replication {
            command.env("FAKE_REFUSES_REPLICATION", "1");
        }
        let output = {
            let _reserve_dir = RESERVE_DIR_LOCK.lock().await;
            command.output().await.unwrap()
        };
        let calls = std::fs::read_to_string(dir.path().join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        (output, calls)
    }

    /// Every command one phase gave a server. A phase that does not run at
    /// all is a failure of its own.
    async fn calls_of(copy: &CacheCopy<'_>, phase: Phase, keys: &[(u32, &str)]) -> Vec<String> {
        let script = cache_script(copy, phase, Some(EMPTY_BACKUP));
        let (output, calls) = run_phase(&script, keys, false).await;
        assert!(
            output.status.success(),
            "{phase:?} did not run: {}\n{script}",
            String::from_utf8_lossy(&output.stderr)
        );
        calls
    }

    /// An empty gzip stream, base64-encoded: the smallest thing a restore
    /// can be handed that its own pipe reads to the end.
    const EMPTY_BACKUP: &str = "H4sIAAAAAAAAAwMAAAAAAAAAAAA=";

    /// What one project's keys and a stranger's look like in a shared
    /// instance. Laravel puts its cache on logical database 1 and leaves
    /// its queues and its Horizon keys on 0, so a project of its own lives
    /// in two of them at once.
    const KEYS: &[(u32, &str)] = &[
        (0, "app-database-queues:default"),
        (0, "app_horizon:masters"),
        (0, "other-database-cache-home"),
        (1, "app-database-laravel-cache-home"),
        (1, "other-database-cache-home"),
    ];

    #[tokio::test]
    async fn the_way_in_keeps_the_project_and_drops_every_other_key() {
        // The script is run by a real shell against servers that only
        // answer: the member replicates, comes back to a master, and
        // unlinks the keys of every other project the synchronization
        // brought over, in every logical database, since the project's
        // own live in two of them.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let calls = calls_of(
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            Phase::Load,
            KEYS,
        )
        .await;
        assert!(
            calls
                .iter()
                .any(|call| call.contains("REPLICAOF host.containers.internal 6379")),
            "{calls:?}"
        );
        assert!(calls.iter().any(|call| call.contains("REPLICAOF NO ONE")));
        let unlinked: Vec<&String> = calls
            .iter()
            .filter(|call| call.contains("UNLINK"))
            .collect();
        assert_eq!(unlinked.len(), 2, "one batch per database: {calls:?}");
        assert!(unlinked[0].ends_with("-n 0 UNLINK other-database-cache-home"));
        assert!(unlinked[1].ends_with("-n 1 UNLINK other-database-cache-home"));
        assert!(
            !calls
                .iter()
                .any(|call| call.contains("UNLINK app") || call.contains("FLUSHDB")),
            "nothing of the project's is dropped, in any database: {calls:?}"
        );
    }

    #[tokio::test]
    async fn the_way_back_migrates_the_project_and_leaves_the_rest_standing() {
        // The target is emptied of the project's own keys, one prefix and
        // one database at a time, and those keys are migrated back into the
        // same database they came from: a key belonging to another project
        // is neither dropped nor carried.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let calls = calls_of(
            &copy(CopyDirection::ToNative, &prefixes, dir.path()),
            Phase::Load,
            KEYS,
        )
        .await;
        assert!(
            !calls.iter().any(|call| call.contains("REPLICAOF")),
            "a shared instance is never made a replica: {calls:?}"
        );
        let unlinked: Vec<&String> = calls
            .iter()
            .filter(|call| call.contains("UNLINK"))
            .collect();
        assert_eq!(unlinked.len(), 3, "one batch per prefix that held keys");
        assert!(unlinked[0].ends_with("-n 0 UNLINK app-database-queues:default"));
        assert!(unlinked[1].ends_with("-n 0 UNLINK app_horizon:masters"));
        assert!(unlinked[2].ends_with("-n 1 UNLINK app-database-laravel-cache-home"));
        let migrated: Vec<&String> = calls
            .iter()
            .filter(|call| call.contains("MIGRATE"))
            .collect();
        assert_eq!(migrated.len(), 3, "{calls:?}");
        assert!(migrated[0].contains("MIGRATE host.containers.internal 6379  0 5000"));
        assert!(migrated[0].ends_with("COPY REPLACE KEYS app-database-queues:default"));
        assert!(
            migrated[2].contains("MIGRATE host.containers.internal 6379  1 5000")
                && migrated[2].ends_with("COPY REPLACE KEYS app-database-laravel-cache-home"),
            "the cache database crosses into the same one it came from: {migrated:?}"
        );
        assert!(
            !calls
                .iter()
                .any(|call| call.contains("other-database-cache-home")),
            "another project's key is never named: {calls:?}"
        );
    }

    #[tokio::test]
    async fn a_backup_saves_the_project_alone_and_a_restore_puts_it_back() {
        // The reserve replicates the target, keeps the project's keys and
        // saves; the restore starts one back from that file and migrates
        // it into the target, which the way in empties first.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let saved = calls_of(
            &copy(CopyDirection::ToNative, &prefixes, dir.path()),
            Phase::Backup,
            KEYS,
        )
        .await;
        assert!(
            saved
                .iter()
                .any(|call| call.contains("REPLICAOF host.containers.internal 6379"))
        );
        assert!(saved.iter().any(|call| call.contains("SAVE")));
        assert!(saved.iter().any(|call| call.contains("SHUTDOWN NOSAVE")));
        let unlinked: Vec<&String> = saved
            .iter()
            .filter(|call| call.contains("UNLINK"))
            .collect();
        assert_eq!(unlinked.len(), 2, "{saved:?}");
        assert!(unlinked[0].ends_with("-n 0 UNLINK other-database-cache-home"));
        assert!(unlinked[1].ends_with("-n 1 UNLINK other-database-cache-home"));

        let restored = calls_of(
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            Phase::Restore,
            KEYS,
        )
        .await;
        assert!(restored.iter().any(|call| call.contains("FLUSHALL")));
        assert_eq!(
            restored
                .iter()
                .filter(|call| call.contains("MIGRATE 127.0.0.1 6379"))
                .count(),
            3,
            "{restored:?}"
        );
    }

    #[tokio::test]
    async fn a_prefix_cannot_break_out_of_the_cache_scripts() {
        // The prefix comes from the project's `.env`, which the developer
        // does not always write themselves, and the member reaches the
        // shared native instance with every project's keys in reach.
        let dir = tempfile::tempdir().unwrap();
        let witness = dir.path().join("broke-out");
        let prefixes = vec![format!("x'; touch {}; #", witness.display())];
        for direction in [CopyDirection::ToContainer, CopyDirection::ToNative] {
            for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
                calls_of(&copy(direction, &prefixes, dir.path()), phase, KEYS).await;
                assert!(
                    !witness.exists(),
                    "{direction:?} {phase:?} let a prefix run a command of its own"
                );
            }
        }
    }

    /// A member identity carrying everything a shell would read as code:
    /// the `.env` may hold any password and any user name (issue #290).
    fn hostile_identity(witness: &Path) -> (String, String) {
        (
            "o'brien $HOME".to_string(),
            format!("it's $HOME $(touch {})", witness.display()),
        )
    }

    #[tokio::test]
    async fn a_member_identity_cannot_break_out_of_the_cache_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let witness = dir.path().join("broke-out");
        let (username, password) = hostile_identity(&witness);
        let prefixes = prefixes();
        for direction in [CopyDirection::ToContainer, CopyDirection::ToNative] {
            for phase in [Phase::Backup, Phase::Load, Phase::Restore] {
                let mut copy = copy(direction, &prefixes, dir.path());
                copy.member.username = &username;
                copy.member.password = &password;
                calls_of(&copy, phase, KEYS).await;
                assert!(
                    !witness.exists(),
                    "{direction:?} {phase:?} let the member identity run a command of its own"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_failed_replication_releases_the_member_with_its_identity_intact() {
        // The trap is what brings the member back to a master when the
        // synchronization never lands, and it reaches the member with the
        // very identity every other command carries.
        let dir = tempfile::tempdir().unwrap();
        let witness = dir.path().join("broke-out");
        let (username, password) = hostile_identity(&witness);
        let prefixes = prefixes();
        let mut copy = copy(CopyDirection::ToContainer, &prefixes, dir.path());
        copy.member.username = &username;
        copy.member.password = &password;
        let (output, calls) = run_phase(
            &cache_script(&copy, Phase::Load, Some(EMPTY_BACKUP)),
            KEYS,
            true,
        )
        .await;
        assert!(
            !output.status.success(),
            "a refused replication fails the phase"
        );
        assert!(
            calls.contains(&format!(
                "REDISCLI_AUTH={password} -h 127.0.0.1 -p 6379 --user {username} REPLICAOF NO ONE"
            )),
            "{calls:?}"
        );
        assert!(!witness.exists());
    }

    #[test]
    fn a_prefix_carrying_a_wildcard_matches_itself_alone() {
        // A `SCAN` pattern is a glob the server reads: an unescaped `*` in
        // the middle of a prefix would take in every key beside it, and on
        // the native instance those belong to other projects.
        assert_eq!(scan_pattern("a*b"), "'a\\*b*'");
        assert_eq!(scan_pattern("a[0]?"), "'a\\[0\\]\\?*'");
    }

    #[test]
    fn a_copy_into_the_pod_replicates_the_native_instance_then_prunes() {
        // The member takes the native instance whole through the host
        // gateway, waits for the full synchronization, becomes a master
        // again, and drops every key that is not the project's (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let script = cache_script(
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            Phase::Load,
            None,
        );
        assert!(script.contains("REPLICAOF 'host.containers.internal' 6379"));
        assert!(script.contains("master_link_status:up"));
        assert!(script.contains("REPLICAOF NO ONE"));
        assert!(script.contains("--scan\n") || script.contains("--scan "));
        assert!(script.contains("UNLINK"));
        assert!(
            script.contains("case \"$key\" in 'app-database-'*|'app_horizon:'*) continue ;; esac"),
            "the prune keeps the project's own keys: {script}"
        );
        assert!(
            !script.contains("MIGRATE"),
            "a full synchronization is what carries the keys this way"
        );
    }

    #[test]
    fn a_copy_back_to_the_native_instance_migrates_the_project_prefixes() {
        // Nothing replicates an instance every project shares: the
        // project's own keys are dropped there and migrated back in, in
        // batches, TTLs carried by MIGRATE itself (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let script = cache_script(
            &copy(CopyDirection::ToNative, &prefixes, dir.path()),
            Phase::Load,
            None,
        );
        assert!(script.contains(
            "MIGRATE 'host.containers.internal' 6379 \"\" \"$db\" 5000 COPY REPLACE KEYS \"$@\""
        ));
        assert!(script.contains("--scan --pattern 'app-database-*'"));
        assert!(script.contains("--scan --pattern 'app_horizon:*'"));
        assert!(script.contains("-ge 1000"), "the copy travels in batches");
        assert!(
            !script.contains("REPLICAOF"),
            "a shared instance is never made a replica"
        );
        assert!(
            !script.contains("FLUSHALL") && !script.contains("FLUSHDB"),
            "only the project's own keys are dropped there: {script}"
        );
    }

    #[test]
    fn each_backup_carries_the_target_under_the_project_prefixes_alone() {
        // The backup is the RDB of a reserve server that replicated the
        // target and kept the project's keys alone: an instance two modes
        // share cannot be saved whole, and nothing else reads an RDB back.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        for (direction, replicated) in [
            (CopyDirection::ToContainer, "REPLICAOF 127.0.0.1 6379"),
            (
                CopyDirection::ToNative,
                "REPLICAOF 'host.containers.internal' 6379",
            ),
        ] {
            let script = cache_script(&copy(direction, &prefixes, dir.path()), Phase::Backup, None);
            assert!(
                script.contains(replicated),
                "{direction:?} saves its own target: {script}"
            );
            assert!(script.contains("--port 0 --unixsocket"));
            assert!(
                script.starts_with("set -eu\nexec 3>&1 1>&2\n"),
                "standard output belongs to the backup alone: {script}"
            );
            assert!(
                script.contains("--logfile /tmp/fadogen-cache-reserve/reserve.log"),
                "the reserve's own lines stay off the channel the backup travels on"
            );
            assert!(script.contains("UNLINK"), "the reserve is pruned too");
            assert!(script.contains("SAVE"));
            assert!(script.contains("gzip -c /tmp/fadogen-cache-reserve/reserve.rdb | base64"));
            assert!(script.contains("SHUTDOWN NOSAVE"));
        }
    }

    #[test]
    fn a_restore_puts_the_backup_back_under_the_project_prefixes() {
        // The reserve is started from the backup and migrated into the
        // target. The member's volume is the project's alone, so a load
        // that left the whole native instance in it is emptied first; the
        // native instance loses the project's keys and nothing else.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let into_pod = cache_script(
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            Phase::Restore,
            Some("H4sIAAAAAAAAAwMAAAAAAAAAAAA="),
        );
        assert!(into_pod.contains("H4sIAAAAAAAAAwMAAAAAAAAAAAA="));
        assert!(into_pod.contains("| gzip -d > /tmp/fadogen-cache-reserve/reserve.rdb"));
        assert!(into_pod.contains("FLUSHALL"));
        assert!(into_pod.contains("MIGRATE 127.0.0.1 6379"));

        let to_native = cache_script(
            &copy(CopyDirection::ToNative, &prefixes, dir.path()),
            Phase::Restore,
            Some("H4sIAAAAAAAAAwMAAAAAAAAAAAA="),
        );
        assert!(!to_native.contains("FLUSHALL"));
        assert!(to_native.contains("--scan --pattern 'app-database-*'"));
        assert!(to_native.contains("MIGRATE 'host.containers.internal' 6379"));
    }
}

/// The copy against the real pinned images, one container playing the pod's
/// member and another playing the native instance. Run only on an ephemeral
/// CI host: it starts servers, and the production transport remains
/// [`PodmanPort`].
#[cfg(test)]
mod image_tests {
    use std::process::Stdio;

    use tokio::io::AsyncWriteExt;

    use super::*;
    use crate::domain::units::catalog::ProjectCache;
    use crate::infra::podman::{CommandOutput, Machine};

    /// The start timeout a project member's Unit writes, as a copy into the
    /// container is handed it.
    const MEMBER_START_TIMEOUT: Option<std::time::Duration> =
        Some(std::time::Duration::from_secs(90));

    /// The two servers and the network that joins them, removed whatever
    /// the test does.
    struct CacheBench {
        /// The cache member of the project's pod, where every client runs.
        member: String,
        /// The stand-in for the project's native instance: the same engine
        /// and major, with no authentication at all, exactly as Fadogen
        /// starts the one it installs.
        native: String,
        network: String,
    }

    impl Drop for CacheBench {
        fn drop(&mut self) {
            for name in [&self.member, &self.native] {
                let _ = std::process::Command::new("podman")
                    .args(["rm", "--force", "--volumes", name])
                    .output();
            }
            let _ = std::process::Command::new("podman")
                .args(["network", "rm", "--force", &self.network])
                .output();
        }
    }

    /// Only the member is ever executed in, which is the copy's own rule;
    /// `is-active` answers for a container that really is running.
    impl PodmanPort for CacheBench {
        fn channel(&self) -> crate::infra::podman::Channel {
            crate::infra::podman::Channel::Machine
        }
        async fn client_version(&self) -> crate::infra::podman::Result<Option<String>> {
            unreachable!()
        }
        async fn wsl_status(
            &self,
        ) -> crate::infra::podman::Result<Option<crate::infra::podman::WslStatus>> {
            unreachable!()
        }
        async fn default_machine_user_mode_networking(
            &self,
        ) -> crate::infra::podman::Result<Option<bool>> {
            unreachable!()
        }
        async fn list_machines(&self) -> crate::infra::podman::Result<Vec<Machine>> {
            unreachable!()
        }
        async fn init_default_machine(&self) -> crate::infra::podman::Result<()> {
            unreachable!()
        }
        async fn start_default_machine(&self) -> crate::infra::podman::Result<()> {
            unreachable!()
        }
        async fn ssh(
            &self,
            command: &[&str],
            _: Option<&[u8]>,
        ) -> crate::infra::podman::Result<CommandOutput> {
            assert_eq!(
                command[..3],
                ["systemctl", "--user", "is-active"],
                "the copy drives nothing else outside the member"
            );
            Ok(CommandOutput {
                code: Some(0),
                stdout: "active\n".into(),
                stderr: String::new(),
            })
        }
        async fn exec_with_input(
            &self,
            _: &str,
            command: &[&str],
            stdin: &[u8],
        ) -> crate::infra::podman::Result<CommandOutput> {
            Ok(exec_in(&self.member, command, stdin).await)
        }
    }

    async fn exec_in(container: &str, command: &[&str], stdin: &[u8]) -> CommandOutput {
        let mut child = tokio::process::Command::new("podman")
            .args(["exec", "-i", container])
            .args(command)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("podman exec");
        let mut input = child.stdin.take().expect("stdin");
        input.write_all(stdin).await.expect("write stdin");
        input.shutdown().await.expect("close stdin");
        drop(input);
        child.wait_with_output().await.expect("exec output").into()
    }

    fn silent_emitter() -> EventEmitter {
        std::sync::Arc::new(|_: &str, _: serde_json::Value| {})
    }

    /// One of the bench's two servers, addressed as a client of its own.
    struct Cli<'a> {
        container: &'a str,
        engine: CacheEngine,
        port: u16,
        /// Empty for the stand-in, which plays a Fadogen installation.
        password: &'a str,
    }

    impl Cli<'_> {
        /// One command, with its arguments already quoted for the shell.
        async fn run(&self, command: &str) -> String {
            let password = if self.password.is_empty() {
                String::new()
            } else {
                format!("REDISCLI_AUTH={} ", shell_quote(self.password))
            };
            let output = exec_in(
                self.container,
                &["sh", "-s"],
                format!(
                    "{password}{} -h 127.0.0.1 -p {} {command}\n",
                    client_program(self.engine),
                    self.port
                )
                .as_bytes(),
            )
            .await;
            assert!(
                output.success(),
                "{} in {}: {}",
                command,
                self.container,
                output.stderr
            );
            output.stdout.trim().to_string()
        }

        /// Waits for the server to answer, which a container does not the
        /// instant it is started.
        async fn wait_ready(&self) {
            for _ in 0..60 {
                if self.run("PING").await == "PONG" {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
            }
            panic!("{} never became ready", self.container);
        }
    }

    /// The project's cache as the catalog renders it for a member, and as
    /// the project's `.env` names it.
    fn bench_cache(
        engine: CacheEngine,
        major: &str,
        port: u16,
        prefixes: Vec<String>,
    ) -> ProjectCache {
        ProjectCache {
            engine,
            image: catalog::cache_image(engine, major).unwrap(),
            port,
            username: String::new(),
            password: "secret".into(),
            redis_database: None,
            options: vec![],
            prefixes: CachePrefixes::Known(prefixes),
        }
    }

    /// The member, exactly as the catalog renders it for a project.
    async fn start_member(bench: &CacheBench, slug: &str, cache: &ProjectCache) {
        let spec = catalog::ProjectPodSpec {
            slug,
            path: Path::new("/tmp"),
            webroot: Path::new("/tmp/public"),
            php_version: "8.4",
            php_config: crate::domain::services::php::model::PhpConfig::default(),
            container_port: 18080,
            enabled: true,
            octane: false,
            volume_key: "test",
            host: Platform::MACOS_ARM64.pod_host(),
            database: None,
            cache: Some(cache),
            typesense: false,
            typesense_member: None,
            s3_endpoint: None,
            garage_member: None,
            reverb: None,
        };
        let (_, unit) = catalog::project_cache(&spec).unwrap();
        let mut command = tokio::process::Command::new("podman");
        command.args([
            "run",
            "--detach",
            "--network",
            &bench.network,
            "--name",
            &bench.member,
        ]);
        command.arg(unit.image.reference());
        if let Some(exec) = unit.exec {
            command.args(exec.split_whitespace());
        }
        assert!(command.output().await.unwrap().status.success());
    }

    /// The stand-in for the project's native instance: same engine and
    /// major, started the way Fadogen starts the one it installs, no
    /// authentication, which is what its `.env` expects there.
    async fn start_native(bench: &CacheBench, engine: CacheEngine, major: &str, port: u16) {
        let mut command = tokio::process::Command::new("podman");
        command.args([
            "run",
            "--detach",
            "--network",
            &bench.network,
            "--name",
            &bench.native,
        ]);
        command.arg(catalog::cache_image(engine, major).unwrap().reference());
        command.args([server_program(engine), "--port", &port.to_string()]);
        assert!(command.output().await.unwrap().status.success());
    }

    fn start_bench(slug: &str, suffix: &str) -> CacheBench {
        let bench = CacheBench {
            member: catalog::project_cache_container_name(slug),
            native: format!("fadogen-native-{suffix}"),
            network: format!("fadogen-cache-{suffix}"),
        };
        assert!(
            std::process::Command::new("podman")
                .args(["network", "create", &bench.network])
                .output()
                .unwrap()
                .status
                .success()
        );
        bench
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_redis_project_carries_its_cache_keys_across_both_switches() {
        carries_its_keys(CacheEngine::Redis).await;
    }

    #[tokio::test]
    #[ignore = "requires an explicitly isolated Podman host; CI runs it"]
    async fn a_valkey_project_carries_its_cache_keys_across_both_switches() {
        // The other engine ships its own client and server, and its image
        // its own shell: the scripts are written for both.
        carries_its_keys(CacheEngine::Valkey).await;
    }

    async fn carries_its_keys(engine: CacheEngine) {
        assert_eq!(
            std::env::var("FADOGEN_DISPOSABLE_DATABASE_TESTS").as_deref(),
            Ok("1")
        );
        let dir = tempfile::tempdir().unwrap();
        let suffix = uuid::Uuid::new_v4().simple().to_string();
        let slug = format!("copy{}", &suffix[..8]);
        let major = catalog::highest_cache_major(engine);
        let port = 6379;
        let prefixes = vec!["app-database-".to_string(), "app_horizon:".to_string()];
        let bench = start_bench(&slug, &suffix);
        let cache = bench_cache(engine, major, port, prefixes.clone());
        start_member(&bench, &slug, &cache).await;
        start_native(&bench, engine, major, port).await;

        let member = Cli {
            container: &bench.member,
            engine,
            port,
            password: &cache.password,
        };
        let native = Cli {
            container: &bench.native,
            engine,
            port,
            password: "",
        };
        member.wait_ready().await;
        native.wait_ready().await;

        // The project's keys on the native side it is about to leave, of
        // every shape a Laravel application writes, beside another
        // project's under a prefix of its own. Laravel puts its cache on
        // logical database 1 and leaves its queues, its locks and its
        // Horizon keys on 0, so the project lives in two of them at once.
        native
            .run("-n 1 SET app-database-laravel-cache-home 'the home page'")
            .await;
        native
            .run("-n 1 SET other-database-cache-home 'not ours either'")
            .await;
        native.run("SETEX app-database-lock 600 held").await;
        native
            .run("HSET app-database-users:1 name Ada role admin")
            .await;
        native
            .run("RPUSH app-database-queues:default first second third")
            .await;
        native.run("SET app_horizon:masters supervisor-1").await;
        native.run("SET other-database-cache-home 'not ours'").await;

        let backups = dir.path().join("data-backups");
        let into_pod = CacheCopy {
            direction: CopyDirection::ToContainer,
            member: CacheMember {
                slug: &slug,
                engine,
                port,
                username: &cache.username,
                password: &cache.password,
                prefixes: &prefixes,
            },
            gateway: &bench.native,
            backup_dir: &backups,
            member_start_timeout: MEMBER_START_TIMEOUT,
            project_id: "test",
        };
        copy_cache(&bench, &into_pod, &silent_emitter())
            .await
            .expect("the keys cross into the member");

        // Every shape crossed, in both logical databases and TTLs and all,
        // and the other project's keys did not stay behind in the pod.
        assert_eq!(
            member.run("-n 1 GET app-database-laravel-cache-home").await,
            "the home page",
            "the cache database crossed too"
        );
        assert_eq!(
            member.run("-n 1 EXISTS other-database-cache-home").await,
            "0"
        );
        let ttl: i64 = member.run("TTL app-database-lock").await.parse().unwrap();
        assert!((1..=600).contains(&ttl), "the TTL crossed: {ttl}");
        assert_eq!(member.run("HGET app-database-users:1 role").await, "admin");
        assert_eq!(
            member.run("LRANGE app-database-queues:default 0 -1").await,
            "first\nsecond\nthird"
        );
        assert_eq!(member.run("GET app_horizon:masters").await, "supervisor-1");
        assert_eq!(
            member.run("EXISTS other-database-cache-home").await,
            "0",
            "another project's key does not stay in the pod"
        );
        assert!(
            !backups.join(format!("{slug}.to-container.rdb.gz")).exists(),
            "a successful copy leaves no backup behind"
        );

        // The project works in its pod, then comes back: what it wrote
        // there travels the other way, and the native instance keeps every
        // key that is not the project's.
        member.run("SET app-database-written-in-the-pod yes").await;
        member
            .run("-n 1 SET app-database-laravel-cache-home 'rebuilt in the pod'")
            .await;
        copy_cache(
            &bench,
            &CacheCopy {
                direction: CopyDirection::ToNative,
                ..into_pod
            },
            &silent_emitter(),
        )
        .await
        .expect("the keys cross back");

        assert_eq!(
            native.run("GET app-database-written-in-the-pod").await,
            "yes"
        );
        assert_eq!(
            native.run("-n 1 GET app-database-laravel-cache-home").await,
            "rebuilt in the pod",
            "the cache database came back on the one it left"
        );
        let ttl: i64 = native.run("TTL app-database-lock").await.parse().unwrap();
        assert!((1..=600).contains(&ttl), "the TTL came back: {ttl}");
        assert_eq!(native.run("HGET app-database-users:1 name").await, "Ada");
        assert_eq!(
            native.run("LRANGE app-database-queues:default 0 -1").await,
            "first\nsecond\nthird"
        );
        assert_eq!(
            native.run("GET other-database-cache-home").await,
            "not ours",
            "another project's key stands through the copy"
        );
        assert_eq!(
            native.run("-n 1 GET other-database-cache-home").await,
            "not ours either",
            "in every logical database it holds"
        );
        assert_eq!(
            member.run("GET app-database-written-in-the-pod").await,
            "yes",
            "the source side is only ever read"
        );
    }
}
