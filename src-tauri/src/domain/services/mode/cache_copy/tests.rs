mod isolation;
mod phases;
mod quoting;
use super::*;
use crate::infra::podman::fake::script_var;

fn prefixes() -> Vec<String> {
    vec!["app-database-".to_string(), "app_horizon:".to_string()]
}

/// The start timeout a project member's Unit writes, as a copy into the
/// container is handed it.
const MEMBER_START_TIMEOUT: Option<std::time::Duration> = Some(std::time::Duration::from_secs(90));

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
      echo '# Keyspace'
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
        crate::shared::test_exec::write_executable(&bin.join(program), body, 0o755);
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
