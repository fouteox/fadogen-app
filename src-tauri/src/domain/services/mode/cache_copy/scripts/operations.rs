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
pub(super) const CACHE_OPERATIONS: &str = r#"batch() {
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
databases() {
  keyspace=$("$1" INFO keyspace) || exit 21
  case "$keyspace" in '# Keyspace'*) ;; *) exit 21 ;; esac
  dbs=$(printf '%s\n' "$keyspace" | sed -n 's/^db\([0-9][0-9]*\):.*/\1/p')
}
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
  databases "$client"
  for db in $dbs; do
    rm -f "$RECEIPT"
    { "$client" -n "$db" --scan || echo failed > "$RECEIPT"; } | foreign "$@" | batch "$PRUNE_BATCH"
    [ ! -s "$RECEIPT" ] || exit 21
  done
}
clear_project() {
  client=$1
  shift
  flush() { "$client" -n "$db" UNLINK "$@" >/dev/null; }
  databases "$client"
  for db in $dbs; do scan_project "$PRUNE_BATCH" "$@"; done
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
  databases "$client"
  for db in $dbs; do scan_project "$MIGRATE_BATCH" "$@"; done
}"#;

#[cfg(test)]
mod inventory_tests {
    use super::CACHE_OPERATIONS;
    use std::process::Command;

    #[test]
    fn inventory_failure_is_distinct_from_an_empty_cache() {
        for operation in ["prune", "clear_project", "migrate_project"] {
            for (reply, expected) in [
                ("return 1", 21),
                ("echo NOAUTH", 21),
                ("echo '# Keyspace'", 0),
            ] {
                let script = format!(
                    "set -eu\n{CACHE_OPERATIONS}\nclient_stub() {{ {reply}; }}\n{operation} client_stub app 'app*'"
                );
                let output = Command::new("sh").arg("-c").arg(script).output().unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(expected),
                    "{operation} {reply}: {output:?}"
                );
            }
        }
    }
}
