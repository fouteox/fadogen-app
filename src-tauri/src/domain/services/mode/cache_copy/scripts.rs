use super::*;
mod operations;
use operations::CACHE_OPERATIONS;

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
pub(super) fn client_program(engine: CacheEngine) -> &'static str {
    match engine {
        CacheEngine::Redis => "redis-cli",
        CacheEngine::Valkey => "valkey-cli",
    }
}

pub(super) fn server_program(engine: CacheEngine) -> &'static str {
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
pub(in crate::domain::services::mode) fn member_client(
    cache: &catalog::ProjectCache,
) -> Result<Script> {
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
pub(super) fn scan_pattern(prefix: &str) -> String {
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
pub(super) fn cache_script(
    copy: &CacheCopy<'_>,
    phase: Phase,
    backup: Option<&str>,
) -> Result<Script> {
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
