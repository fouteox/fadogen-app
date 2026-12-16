use super::super::scripts::scan_pattern;
use super::*;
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
