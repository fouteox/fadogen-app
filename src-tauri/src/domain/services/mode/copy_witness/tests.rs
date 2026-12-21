use super::*;
use crate::infra::podman::CommandOutput;
use crate::infra::podman::fake::ScriptedPodman;

const DATABASE: &str = "fadogen-shop-a1b2c3d4-mariadb12-data";
const CACHE: &str = "fadogen-shop-a1b2c3d4-redis8-data";
const FIRST: &str = "2026-11-15 17:02:11.120934 +0000 UTC";
const SECOND: &str = "2026-11-15 18:40:52.551003 +0000 UTC";

fn answer(stdout: &str) -> CommandOutput {
    CommandOutput {
        code: Some(0),
        stdout: stdout.to_string(),
        stderr: String::new(),
    }
}

async fn witnessed(dir: &Path) -> ScriptedPodman {
    let podman =
        ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {FIRST}\n{CACHE} {FIRST}\n")));
    record(
        &podman,
        dir,
        "shop",
        "a1b2c3d4",
        &[
            (CopyMember::Database, DATABASE.to_string()),
            (CopyMember::Cache, CACHE.to_string()),
        ],
    )
    .await
    .unwrap();
    podman
}

#[tokio::test]
async fn the_volumes_of_a_copy_are_read_in_one_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let podman = witnessed(dir.path()).await;

    let calls = podman.calls();
    assert_eq!(calls.len(), 1);
    let script = calls[0].script().unwrap();
    assert!(
        script.contains(&format!("set -- '{DATABASE}' '{CACHE}'")),
        "{script}"
    );
    assert!(script.contains("podman volume inspect --format '{{.CreatedAt}}'"));
}

#[tokio::test]
async fn the_same_volumes_owe_nothing() {
    let dir = tempfile::tempdir().unwrap();
    witnessed(dir.path()).await;
    let podman =
        ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {FIRST}\n{CACHE} {FIRST}\n")));

    assert!(
        !mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
            .await
            .unwrap()
    );
    assert_eq!(
        copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        copy_due::CopyDue::default()
    );
}

#[tokio::test]
async fn a_recreated_or_vanished_volume_owes_its_member_the_data_again() {
    // The Machine removed and recreated: the database volume exists
    // under a new date, the cache volume is not created yet.
    let dir = tempfile::tempdir().unwrap();
    witnessed(dir.path()).await;
    let podman =
        ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {SECOND}\n{CACHE} -\n")));

    assert!(
        mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
            .await
            .unwrap()
    );

    assert_eq!(
        copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        copy_due::CopyDue {
            database: true,
            cache: true
        }
    );
    // The witnesses are spent: the next check asks Podman nothing.
    let silent = ScriptedPodman::new();
    assert!(
        !mark_lost_copies(&silent, dir.path(), "shop", "a1b2c3d4")
            .await
            .unwrap()
    );
    assert!(silent.calls().is_empty());
}

#[tokio::test]
async fn an_unreadable_volume_is_an_error_and_marks_nothing() {
    let dir = tempfile::tempdir().unwrap();
    witnessed(dir.path()).await;
    let podman = ScriptedPodman::new().ssh_output(CommandOutput {
        code: Some(125),
        stdout: String::new(),
        stderr: "Error: database is locked".into(),
    });

    assert!(
        mark_lost_copies(&podman, dir.path(), "shop", "a1b2c3d4")
            .await
            .is_err()
    );
    assert_eq!(
        copy_due::of_project(dir.path(), "shop", "a1b2c3d4").unwrap(),
        copy_due::CopyDue::default()
    );

    // An answer that leaves a volume out is no better.
    let partial = ScriptedPodman::new().ssh_output(answer(&format!("{DATABASE} {FIRST}\n")));
    assert!(
        mark_lost_copies(&partial, dir.path(), "shop", "a1b2c3d4")
            .await
            .is_err()
    );
}

#[tokio::test]
async fn a_new_copy_replaces_the_witness_of_another_engine() {
    let dir = tempfile::tempdir().unwrap();
    witnessed(dir.path()).await;
    let mysql = "fadogen-shop-a1b2c3d4-mysql8-data";
    let podman = ScriptedPodman::new().ssh_output(answer(&format!("{mysql} {SECOND}\n")));
    record(
        &podman,
        dir.path(),
        "shop",
        "a1b2c3d4",
        &[(CopyMember::Database, mysql.to_string())],
    )
    .await
    .unwrap();

    let mut volumes: Vec<String> = witnesses_of(dir.path(), "shop", "a1b2c3d4")
        .unwrap()
        .into_iter()
        .map(|w| w.volume)
        .collect();
    volumes.sort();
    assert_eq!(volumes, [mysql, CACHE]);
}

#[tokio::test]
async fn forget_and_the_orphan_sweep_leave_other_projects_alone() {
    let dir = tempfile::tempdir().unwrap();
    witnessed(dir.path()).await;
    let other = "fadogen-gone-e5f6a7b8-redis8-data";
    write(
        dir.path(),
        "gone",
        "e5f6a7b8",
        CopyMember::Cache,
        other,
        FIRST,
    )
    .unwrap();
    let living = HashMap::from([("shop".to_string(), "a1b2c3d4".to_string())]);

    assert!(remove_orphans(dir.path(), &living).unwrap());
    assert!(
        witnesses_of(dir.path(), "gone", "e5f6a7b8")
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        witnesses_of(dir.path(), "shop", "a1b2c3d4").unwrap().len(),
        2
    );

    forget(dir.path(), "shop", "a1b2c3d4").unwrap();
    assert!(
        witnesses_of(dir.path(), "shop", "a1b2c3d4")
            .unwrap()
            .is_empty()
    );
}
