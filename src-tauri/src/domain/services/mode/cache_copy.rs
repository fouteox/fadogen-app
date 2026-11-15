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

use crate::domain::services::datastore::model::ServiceVersion;
use crate::domain::services::error::Result;
use crate::domain::services::mode::copy_due::CopyMember;
use crate::domain::services::mode::data_copy::{
    self, BACKUP_CHANNEL, CopyDirection, MemberCopy, Phase, Side, WAIT_FOR,
};
use crate::domain::services::mode::engine::Platform;
use crate::domain::services::mode::native_link;
use crate::domain::services::mode::projects::{ProjectNativeInputs, ProjectPod};
use crate::domain::units::catalog::{self, CacheEngine, CachePrefixes};
use crate::infra::podman::PodmanPort;
use crate::shared::event_emitter::EventEmitter;
use crate::shared::shell::Script;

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
        |phase, backup| cache_script(copy, phase, backup),
    )
    .await
}

/// Everything a cache copy's scripts read, as variables, and the project's
/// prefixes as their positional parameters, each followed by the `SCAN`
/// pattern that matches it: `"$@"` is what bounds every scan, prune and
/// migration.
///
/// `CLI` and `SERVER` name the member's programs, `PORT` the port both
/// sides share, `GATEWAY` the host gateway. `REDIS_USERNAME` and
/// `REDIS_PASSWORD` are the member's identity, the one the `.env` names.
/// `MASTER_USERNAME` and `MASTER_PASSWORD` are what a replica authenticates
/// with when it replicates the member, `MIGRATE_USERNAME` and
/// `MIGRATE_PASSWORD` what `MIGRATE` presents when the target is the
/// member: empty when that side asks for nothing, Fadogen's own native
/// instances asking for no authentication at all.
fn cache_variables(copy: &CacheCopy<'_>, replicated: Option<Side>) -> Result<Script> {
    let member = &copy.member;
    let identity = |side: Option<Side>| {
        if side.is_some_and(|side| side.is_the_member(copy.direction)) {
            (member.username, member.password)
        } else {
            ("", "")
        }
    };
    let (master_username, master_password) = identity(replicated);
    let (migrate_username, migrate_password) = identity(Some(Side::Target));
    let mut script = Script::new();
    script
        .var("CLI", client_program(member.engine))?
        .var("SERVER", server_program(member.engine))?
        .var("PORT", member.port.to_string())?
        .var("GATEWAY", copy.gateway)?
        .var("REDIS_USERNAME", member.username)?
        .var("REDIS_PASSWORD", member.password)?
        .var("MASTER_USERNAME", master_username)?
        .var("MASTER_PASSWORD", master_password)?
        .var("MIGRATE_USERNAME", migrate_username)?
        .var("MIGRATE_PASSWORD", migrate_password)?
        .var("RECEIPT", data_copy::DUMP_RECEIPT)?
        .var("RESERVE_DIR", RESERVE_DIR)?
        .var("RESERVE_RDB", RESERVE_RDB)?
        .var("RESERVE_SOCKET", RESERVE_SOCKET)?
        .var("MIGRATE_BATCH", MIGRATE_BATCH.to_string())?
        .var("PRUNE_BATCH", PRUNE_BATCH.to_string())?
        .var("MIGRATE_TIMEOUT", MIGRATE_TIMEOUT.to_string())?;
    for prefix in member.prefixes {
        script.arg(prefix)?.arg(scan_pattern(prefix))?;
    }
    Ok(script)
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

/// How a client addresses each side, `<side>_side <command…>`, how each
/// side is probed, and the host a server replicating or migrating into it
/// names, `target_host` and `source_host`.
///
/// The member is reached on the pod's own loopback, with the identity the
/// project's `.env` names, the very one the member was started with, and
/// the password travels in the environment, never on a command line the
/// Machine's process list would show. The native instance is joined through
/// the host gateway on the port the `.env` names, where Fadogen's own
/// installation listens without any authentication at all. The reserve is
/// a fresh server this gesture starts and stops, on its socket, with no
/// identity of its own.
///
/// A side is ready once `PING` answers `PONG`: it is refused while a server
/// loads its dataset, so the reply itself is the proof, and the probe
/// carries no credential the client does not already hold.
const CACHE_SIDES: &str = r#"member_side() {
  if [ -n "$REDIS_USERNAME" ]; then set -- --user "$REDIS_USERNAME" "$@"; fi
  if [ -n "$REDIS_PASSWORD" ]; then
    REDISCLI_AUTH=$REDIS_PASSWORD "$CLI" -h 127.0.0.1 -p "$PORT" "$@"
  else
    "$CLI" -h 127.0.0.1 -p "$PORT" "$@"
  fi
}
native_side() { "$CLI" -h "$GATEWAY" -p "$PORT" "$@"; }
reserve() { "$CLI" -s "$RESERVE_SOCKET" "$@"; }
member_ready() { [ "$(member_side PING 2>/dev/null)" = PONG ]; }
native_ready() { [ "$(native_side PING 2>/dev/null)" = PONG ]; }
reserve_ready() { [ "$(reserve PING 2>/dev/null)" = PONG ]; }"#;

/// `ready`, which says whether the cache member answers `PING` on the
/// pod's loopback with the identity the `.env` names, over the same
/// `member_side` a copy addresses it with.
pub(super) fn member_client(cache: &catalog::ProjectCache) -> Result<Script> {
    let mut script = Script::new();
    script
        .var("CLI", client_program(cache.engine))?
        .var("PORT", cache.port.to_string())?
        .var("REDIS_USERNAME", &cache.username)?
        .var("REDIS_PASSWORD", &cache.password)?;
    script.line(CACHE_SIDES).line("ready() { member_ready; }");
    Ok(script)
}

/// The hosts of each side by direction, as `REPLICAOF` and `MIGRATE` take
/// them, the port being `PORT` on both.
fn hosts(direction: CopyDirection) -> &'static str {
    match direction {
        CopyDirection::ToContainer => "target_host=127.0.0.1\nsource_host=$GATEWAY",
        CopyDirection::ToNative => "target_host=$GATEWAY\nsource_host=127.0.0.1",
    }
}

/// The operations every phase is made of, each a shell function that takes
/// the client to work with, then the project's prefixes and their patterns.
///
/// `batch <size>` accumulates the keys it reads and hands each full batch
/// to `flush`, which its caller defines. `databases <client>` lists the
/// logical databases a side holds, as `INFO keyspace` lists them: a
/// project's keys are bounded by their prefix, never by one database.
/// Laravel's own configuration puts its cache on database 1
/// (`REDIS_CACHE_DB`) and leaves its queues and sessions on 0, and another
/// framework numbers them as it pleases. Walking one alone would carry half
/// a project, and, on the way in, drop the other half.
///
/// Every scan is `--scan`, which never blocks the server, and one that
/// breaks mid-stream is caught by its own receipt: a POSIX shell has no
/// `pipefail`, and a truncated list would quietly carry half a project.
///
/// `prune` drops every key that is NOT the project's, which is what a full
/// replication leaves behind: the whole instance crossed, and only the
/// project's prefixes belong in its pod. A prefix is literal in a `case`
/// pattern once quoted, whatever it carries, and only the trailing `*` is a
/// wildcard.
///
/// `clear_project` drops the project's OWN keys, and nothing else: a native
/// instance every project shares is emptied of this project alone.
///
/// `migrate_project` copies the project's keys from one server into the
/// target, database by database and in batches, TTLs carried by `MIGRATE`
/// itself. `COPY` leaves the source untouched and `REPLACE` overwrites a
/// key the target already has; a refusal, the two engines disagreeing on an
/// RDB payload, say, exits instead of passing for an empty copy.
const CACHE_OPERATIONS: &str = r#"batch() {
  size=$1
  set --
  n=0
  while IFS= read -r key; do
    set -- "$@" "$key"
    n=$((n+1))
    if [ "$n" -ge "$size" ]; then flush "$@"; set --; n=0; fi
  done
  [ "$n" -eq 0 ] || flush "$@"
}
databases() { "$1" INFO keyspace | sed -n 's/^db\([0-9]*\):.*/\1/p' | tr -d '\r'; }
is_project_key() {
  key=$1
  shift
  while [ "$#" -gt 0 ]; do
    case "$key" in "$1"*) return 0 ;; esac
    shift 2
  done
  return 1
}
foreign() {
  while IFS= read -r key; do
    is_project_key "$key" "$@" || printf '%s\n' "$key"
  done
}
scan_project() {
  size=$1
  shift
  while [ "$#" -gt 0 ]; do
    rm -f "$RECEIPT"
    { "$client" -n "$db" --scan --pattern "$2" || echo failed > "$RECEIPT"; } | batch "$size"
    [ ! -s "$RECEIPT" ] || exit 21
    shift 2
  done
}
prune() {
  client=$1
  shift
  flush() { "$client" -n "$db" UNLINK "$@" >/dev/null; }
  for db in $(databases "$client"); do
    rm -f "$RECEIPT"
    { "$client" -n "$db" --scan || echo failed > "$RECEIPT"; } | foreign "$@" | batch "$PRUNE_BATCH"
    [ ! -s "$RECEIPT" ] || exit 21
  done
}
clear_project() {
  client=$1
  shift
  flush() { "$client" -n "$db" UNLINK "$@" >/dev/null; }
  for db in $(databases "$client"); do scan_project "$PRUNE_BATCH" "$@"; done
}
migrate_project() {
  client=$1
  shift
  flush() {
    if [ -z "$MIGRATE_PASSWORD" ]; then
      moved=$("$client" -n "$db" MIGRATE "$target_host" "$PORT" "" "$db" "$MIGRATE_TIMEOUT" COPY REPLACE KEYS "$@") || exit 22
    elif [ -z "$MIGRATE_USERNAME" ]; then
      moved=$("$client" -n "$db" MIGRATE "$target_host" "$PORT" "" "$db" "$MIGRATE_TIMEOUT" COPY REPLACE AUTH "$MIGRATE_PASSWORD" KEYS "$@") || exit 22
    else
      moved=$("$client" -n "$db" MIGRATE "$target_host" "$PORT" "" "$db" "$MIGRATE_TIMEOUT" COPY REPLACE AUTH2 "$MIGRATE_USERNAME" "$MIGRATE_PASSWORD" KEYS "$@") || exit 22
    fi
    case "$moved" in OK|NOKEY) ;; *) exit 22 ;; esac
  }
  for db in $(databases "$client"); do scan_project "$MIGRATE_BATCH" "$@"; done
}"#;

/// `replicate <client> <host>` makes one server a replica of another until
/// the full synchronization lands, then a master again. A replica
/// authenticates against its master exactly as a client does, with
/// `MASTER_USERNAME` and `MASTER_PASSWORD`.
///
/// The trap is what keeps a member out of the read-only state a failure
/// would otherwise leave it in, its project would come back to a cache
/// refusing every write. It names a function, and the function reads the
/// replica's client from a variable when it fires: nothing of the identity
/// the `.env` gives that client is ever written into the trap's text.
const REPLICATE: &str = r#"release_replica() { "$replica" REPLICAOF NO ONE >/dev/null 2>&1 || true; }
replicate() {
  replica=$1
  if [ -n "$MASTER_PASSWORD" ]; then
    if [ -n "$MASTER_USERNAME" ]; then "$replica" CONFIG SET masteruser "$MASTER_USERNAME" >/dev/null; fi
    "$replica" CONFIG SET masterauth "$MASTER_PASSWORD" >/dev/null
  fi
  trap release_replica EXIT
  "$replica" REPLICAOF "$2" "$PORT" >/dev/null
  i=0
  until "$replica" INFO replication | grep -q 'master_link_status:up'; do i=$((i+1)); [ "$i" -lt 300 ] || exit 11; sleep 1; done
  "$replica" REPLICAOF NO ONE >/dev/null
  trap - EXIT
}"#;

/// The reserve server, on a directory of its own and no port at all:
/// `fresh_reserve` wipes what a previous gesture left, and a restore writes
/// its RDB there before `start_reserve`, so the server loads it as it
/// starts. A reserve that will not stop never fails the phase: the next
/// gesture wipes its directory before starting its own.
///
/// The log file is what keeps the reserve off the channel the backup
/// travels on: a daemonized server with none writes its own startup lines
/// on standard output, which a backup phase has already handed to standard
/// error, but this one is written before that phase ever runs it, and
/// outlives it.
const RESERVE: &str = r#"fresh_reserve() { rm -rf "$RESERVE_DIR"; mkdir -p "$RESERVE_DIR"; }
start_reserve() {
  "$SERVER" --port 0 --unixsocket "$RESERVE_SOCKET" --dir "$RESERVE_DIR" --dbfilename "$RESERVE_RDB" --logfile "$RESERVE_DIR/reserve.log" --save '' --appendonly no --daemonize yes
  wait_for reserve_ready
}
stop_reserve() { reserve SHUTDOWN NOSAVE >/dev/null 2>&1 || true; }"#;

/// The backup a restore puts back, `BACKUP`, decoded where the reserve
/// loads it. The host already refused anything outside the base64 alphabet.
const RESTORE_RESERVE: &str =
    "printf '%s\\n' \"$BACKUP\" | base64 -d | gzip -d > \"$RESERVE_DIR/$RESERVE_RDB\"";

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
    pattern
}

/// One phase's script, as the member's `/bin/sh` runs it.
fn cache_script(copy: &CacheCopy<'_>, phase: Phase, backup: Option<&str>) -> Result<Script> {
    let replicated = match (phase, copy.direction) {
        (Phase::Backup, _) => Some(Side::Target),
        (Phase::Load, CopyDirection::ToContainer) => Some(Side::Source),
        _ => None,
    };
    let mut script = cache_variables(copy, replicated)?;
    script
        .line("set -eu")
        .line(WAIT_FOR)
        .line(CACHE_SIDES)
        .line(data_copy::sides(copy.direction))
        .line(hosts(copy.direction))
        .line(CACHE_OPERATIONS)
        .line(REPLICATE)
        .line(RESERVE);
    match (phase, copy.direction) {
        // The target's own keys, under the project's prefixes and nothing
        // else: a reserve server replicates it whole, drops what is not the
        // project's, and saves the RDB this backup is.
        (Phase::Backup, _) => {
            script
                .line(BACKUP_CHANNEL)
                .line("wait_for target_ready")
                .line("fresh_reserve")
                .line("start_reserve")
                .line("replicate reserve \"$target_host\"")
                .line("prune reserve \"$@\"")
                .line("reserve SAVE >/dev/null")
                .line("gzip -c \"$RESERVE_DIR/$RESERVE_RDB\" | base64 >&3")
                .line("stop_reserve");
        }
        // The member takes the native instance whole, that is what a full
        // synchronization is, then becomes a master again and keeps only
        // the project's keys.
        (Phase::Load, CopyDirection::ToContainer) => {
            script
                .line("wait_for target_ready")
                .line("wait_for source_ready")
                .line("replicate target_side \"$source_host\"")
                .line("prune target_side \"$@\"");
        }
        // Nothing replicates a native instance every project shares: the
        // project's own keys are dropped there and migrated back in, one
        // batch at a time, and every other key stands.
        (Phase::Load, CopyDirection::ToNative) => {
            script
                .line("wait_for target_ready")
                .line("wait_for source_ready")
                .line("clear_project target_side \"$@\"")
                .line("migrate_project source_side \"$@\"");
        }
        // The member's volume is the project's alone, and a load that
        // failed halfway may have left the whole native instance in it:
        // nothing short of emptying it puts it back where it was.
        (Phase::Restore, direction) => {
            if let Some(backup) = backup {
                script.var("BACKUP", backup)?;
            }
            script.line("wait_for target_ready").line("fresh_reserve");
            if backup.is_some() {
                script.line(RESTORE_RESERVE);
            }
            script.line("start_reserve");
            if direction == CopyDirection::ToContainer {
                script
                    .line("target_side REPLICAOF NO ONE >/dev/null")
                    .line("target_side FLUSHALL >/dev/null");
            } else {
                script.line("clear_project target_side \"$@\"");
            }
            script
                .line("migrate_project reserve \"$@\"")
                .line("stop_reserve");
        }
    }
    Ok(script)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infra::podman::fake::script_var;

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
        // The reserve's server only has to leave an RDB where its client
        // says it saved one.
        let server = "#!/bin/sh\nmkdir -p /tmp/fadogen-cache-reserve\n: > \
             /tmp/fadogen-cache-reserve/reserve.rdb\n";
        for (program, body) in [("redis-cli", client.as_str()), ("redis-server", server)] {
            #[cfg(unix)]
            crate::shared::test_exec::write_executable(&bin.join(program), body, 0o755);
            #[cfg(not(unix))]
            std::fs::write(bin.join(program), body).unwrap();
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
        script: &Script,
        keys: &[(u32, &str)],
        refuse_replication: bool,
    ) -> (std::process::Output, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let bin = fake_servers(dir.path(), keys);
        let mut command = tokio::process::Command::new("sh");
        command.arg("-c").arg(text(script)).env(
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
        let script = cache_script(copy, phase, Some(EMPTY_BACKUP)).unwrap();
        let (output, calls) = run_phase(&script, keys, false).await;
        assert!(
            output.status.success(),
            "{phase:?} did not run: {}\n{}",
            String::from_utf8_lossy(&output.stderr),
            text(&script)
        );
        calls
    }

    /// A script as the member's shell reads it.
    fn text(script: &Script) -> String {
        String::from_utf8(script.render()).expect("the script is text")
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
            &cache_script(&copy, Phase::Load, Some(EMPTY_BACKUP)).unwrap(),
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
        assert_eq!(scan_pattern("a*b"), "a\\*b*");
        assert_eq!(scan_pattern("a[0]?"), "a\\[0\\]\\?*");
    }

    #[tokio::test]
    async fn a_copy_into_the_pod_replicates_the_native_instance_then_prunes() {
        // The member takes the native instance whole through the host
        // gateway, waits for the full synchronization, becomes a master
        // again, and drops every key that is not the project's (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let calls = calls_of(
            &copy(CopyDirection::ToContainer, &prefixes, dir.path()),
            Phase::Load,
            KEYS,
        )
        .await;
        let position = |needle: &str| {
            calls
                .iter()
                .position(|call| call.contains(needle))
                .unwrap_or_else(|| panic!("no {needle}: {calls:?}"))
        };
        let replicated = position("REPLICAOF host.containers.internal 6379");
        let synchronized = position("INFO replication");
        let released = position("REPLICAOF NO ONE");
        let scanned = position("--scan");
        let pruned = position("UNLINK");
        assert!(replicated < synchronized && synchronized < released);
        assert!(released < scanned && scanned < pruned, "{calls:?}");
        assert!(
            !calls.iter().any(|call| call.contains("--pattern")),
            "the prune walks every key, and keeps the project's: {calls:?}"
        );
        assert!(
            !calls.iter().any(|call| call.contains("MIGRATE")),
            "a full synchronization is what carries the keys this way"
        );
    }

    #[tokio::test]
    async fn a_copy_back_to_the_native_instance_migrates_the_project_prefixes() {
        // Nothing replicates an instance every project shares: the
        // project's own keys are dropped there and migrated back in, in
        // batches, TTLs carried by MIGRATE itself (ADR 0025).
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let copy = copy(CopyDirection::ToNative, &prefixes, dir.path());
        let calls = calls_of(&copy, Phase::Load, KEYS).await;
        assert!(calls.iter().any(|call| call.contains(
            "MIGRATE host.containers.internal 6379  0 5000 COPY REPLACE KEYS app-database-queues:default"
        )));
        for pattern in ["app-database-*", "app_horizon:*"] {
            assert!(
                calls
                    .iter()
                    .any(|call| call.ends_with(&format!("--scan --pattern {pattern}"))),
                "{pattern}: {calls:?}"
            );
        }
        let script = text(&cache_script(&copy, Phase::Load, None).unwrap());
        assert_eq!(
            script_var(&script, "MIGRATE_BATCH").as_deref(),
            Some("1000"),
            "the copy travels in batches"
        );
        assert!(
            !calls.iter().any(|call| call.contains("REPLICAOF")),
            "a shared instance is never made a replica"
        );
        assert!(
            !calls
                .iter()
                .any(|call| call.contains("FLUSHALL") || call.contains("FLUSHDB")),
            "only the project's own keys are dropped there: {calls:?}"
        );
    }

    #[tokio::test]
    async fn each_backup_carries_the_target_under_the_project_prefixes_alone() {
        // The backup is the RDB of a reserve server that replicated the
        // target and kept the project's keys alone: an instance two modes
        // share cannot be saved whole, and nothing else reads an RDB back.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        for (direction, replicated) in [
            (CopyDirection::ToContainer, "REPLICAOF 127.0.0.1 6379"),
            (
                CopyDirection::ToNative,
                "REPLICAOF host.containers.internal 6379",
            ),
        ] {
            let copy = copy(direction, &prefixes, dir.path());
            let calls = calls_of(&copy, Phase::Backup, KEYS).await;
            assert!(
                calls.iter().any(|call| call
                    .starts_with("-s /tmp/fadogen-cache-reserve/reserve.sock")
                    && call.contains(replicated)),
                "{direction:?} saves its own target: {calls:?}"
            );
            for command in ["UNLINK", "SAVE", "SHUTDOWN NOSAVE"] {
                assert!(
                    calls.iter().any(|call| call.contains(command)),
                    "{direction:?} {command}: {calls:?}"
                );
            }
            let script = text(&cache_script(&copy, Phase::Backup, None).unwrap());
            let channel = script.find("\nexec 3>&1 1>&2\n").expect("a backup channel");
            assert!(
                channel < script.find("\nwait_for target_ready").unwrap(),
                "standard output belongs to the backup alone: {script}"
            );
            assert!(script.contains("--port 0 --unixsocket"));
            assert!(
                script.contains("--logfile \"$RESERVE_DIR/reserve.log\""),
                "the reserve's own lines stay off the channel the backup travels on"
            );
            assert!(script.contains("gzip -c \"$RESERVE_DIR/$RESERVE_RDB\" | base64 >&3"));
        }
    }

    #[tokio::test]
    async fn a_restore_puts_the_backup_back_under_the_project_prefixes() {
        // The reserve is started from the backup and migrated into the
        // target. The member's volume is the project's alone, so a load
        // that left the whole native instance in it is emptied first; the
        // native instance loses the project's keys and nothing else.
        let dir = tempfile::tempdir().unwrap();
        let prefixes = prefixes();
        let into_pod = copy(CopyDirection::ToContainer, &prefixes, dir.path());
        let script = text(&cache_script(&into_pod, Phase::Restore, Some(EMPTY_BACKUP)).unwrap());
        assert_eq!(script_var(&script, "BACKUP").as_deref(), Some(EMPTY_BACKUP));
        assert!(script.contains("| gzip -d > \"$RESERVE_DIR/$RESERVE_RDB\""));
        let calls = calls_of(&into_pod, Phase::Restore, KEYS).await;
        assert!(calls.iter().any(|call| call.contains("FLUSHALL")));
        assert!(
            calls
                .iter()
                .any(|call| call.contains("MIGRATE 127.0.0.1 6379"))
        );

        let to_native = calls_of(
            &copy(CopyDirection::ToNative, &prefixes, dir.path()),
            Phase::Restore,
            KEYS,
        )
        .await;
        assert!(!to_native.iter().any(|call| call.contains("FLUSHALL")));
        assert!(
            to_native
                .iter()
                .any(|call| call.ends_with("--scan --pattern app-database-*"))
        );
        assert!(
            to_native
                .iter()
                .any(|call| call.contains("MIGRATE host.containers.internal 6379"))
        );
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
        async fn stop_default_machine(&self) -> crate::infra::podman::Result<()> {
            unreachable!()
        }
        async fn ssh(
            &self,
            command: &[&str],
            _: Option<&Script>,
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
        async fn exec_script(
            &self,
            _: &str,
            script: &Script,
        ) -> crate::infra::podman::Result<CommandOutput> {
            Ok(exec_in(&self.member, script).await)
        }
    }

    async fn exec_in(container: &str, script: &Script) -> CommandOutput {
        let mut child = tokio::process::Command::new("podman")
            .args(["exec", "-i", container, "sh", "-s"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("podman exec");
        let mut input = child.stdin.take().expect("stdin");
        input
            .write_all(&script.render())
            .await
            .expect("write stdin");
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
        /// One command, each of its words a positional parameter.
        async fn run(&self, words: &[&str]) -> String {
            let mut script = Script::new();
            script
                .var("CLI", client_program(self.engine))
                .unwrap()
                .var("PORT", self.port.to_string())
                .unwrap()
                .var("REDIS_PASSWORD", self.password)
                .unwrap();
            for word in words {
                script.arg(word).unwrap();
            }
            script.line(
                "if [ -n \"$REDIS_PASSWORD\" ]; then REDISCLI_AUTH=$REDIS_PASSWORD \"$CLI\" -h \
                 127.0.0.1 -p \"$PORT\" \"$@\"; else \"$CLI\" -h 127.0.0.1 -p \"$PORT\" \"$@\"; fi",
            );
            let output = exec_in(self.container, &script).await;
            assert!(
                output.success(),
                "{words:?} in {}: {}",
                self.container,
                output.stderr
            );
            output.stdout.trim().to_string()
        }

        /// Waits for the server to answer, which a container does not the
        /// instant it is started.
        async fn wait_ready(&self) {
            for _ in 0..60 {
                if self.run(&["PING"]).await == "PONG" {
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
            .run(&[
                "-n",
                "1",
                "SET",
                "app-database-laravel-cache-home",
                "the home page",
            ])
            .await;
        native
            .run(&[
                "-n",
                "1",
                "SET",
                "other-database-cache-home",
                "not ours either",
            ])
            .await;
        native
            .run(&["SETEX", "app-database-lock", "600", "held"])
            .await;
        native
            .run(&[
                "HSET",
                "app-database-users:1",
                "name",
                "Ada",
                "role",
                "admin",
            ])
            .await;
        native
            .run(&[
                "RPUSH",
                "app-database-queues:default",
                "first",
                "second",
                "third",
            ])
            .await;
        native
            .run(&["SET", "app_horizon:masters", "supervisor-1"])
            .await;
        native
            .run(&["SET", "other-database-cache-home", "not ours"])
            .await;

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
            member
                .run(&["-n", "1", "GET", "app-database-laravel-cache-home"])
                .await,
            "the home page",
            "the cache database crossed too"
        );
        assert_eq!(
            member
                .run(&["-n", "1", "EXISTS", "other-database-cache-home"])
                .await,
            "0"
        );
        let ttl: i64 = member
            .run(&["TTL", "app-database-lock"])
            .await
            .parse()
            .unwrap();
        assert!((1..=600).contains(&ttl), "the TTL crossed: {ttl}");
        assert_eq!(
            member.run(&["HGET", "app-database-users:1", "role"]).await,
            "admin"
        );
        assert_eq!(
            member
                .run(&["LRANGE", "app-database-queues:default", "0", "-1"])
                .await,
            "first\nsecond\nthird"
        );
        assert_eq!(
            member.run(&["GET", "app_horizon:masters"]).await,
            "supervisor-1"
        );
        assert_eq!(
            member.run(&["EXISTS", "other-database-cache-home"]).await,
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
        member
            .run(&["SET", "app-database-written-in-the-pod", "yes"])
            .await;
        member
            .run(&[
                "-n",
                "1",
                "SET",
                "app-database-laravel-cache-home",
                "rebuilt in the pod",
            ])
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
            native
                .run(&["GET", "app-database-written-in-the-pod"])
                .await,
            "yes"
        );
        assert_eq!(
            native
                .run(&["-n", "1", "GET", "app-database-laravel-cache-home"])
                .await,
            "rebuilt in the pod",
            "the cache database came back on the one it left"
        );
        let ttl: i64 = native
            .run(&["TTL", "app-database-lock"])
            .await
            .parse()
            .unwrap();
        assert!((1..=600).contains(&ttl), "the TTL came back: {ttl}");
        assert_eq!(
            native.run(&["HGET", "app-database-users:1", "name"]).await,
            "Ada"
        );
        assert_eq!(
            native
                .run(&["LRANGE", "app-database-queues:default", "0", "-1"])
                .await,
            "first\nsecond\nthird"
        );
        assert_eq!(
            native.run(&["GET", "other-database-cache-home"]).await,
            "not ours",
            "another project's key stands through the copy"
        );
        assert_eq!(
            native
                .run(&["-n", "1", "GET", "other-database-cache-home"])
                .await,
            "not ours either",
            "in every logical database it holds"
        );
        assert_eq!(
            member
                .run(&["GET", "app-database-written-in-the-pod"])
                .await,
            "yes",
            "the source side is only ever read"
        );
    }
}
