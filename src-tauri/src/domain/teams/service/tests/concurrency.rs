use super::*;

use crate::domain::teams::blob_lock;
use std::time::Duration;

/// Two admins of the same team mutate different fields concurrently. Without
/// per-team serialization of the read-modify-write, both read version N, both
/// mint N+1, and the second write silently reverts the first (lost update),
/// even though both commands return `Ok`.
///
/// The `blob_lock` test seam parks task A right after its read so the
/// interleaving is deterministic, the final-state assertion, not timing,
/// decides pass/fail. RED before the per-team lock, GREEN after.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_mutate_as_admin_does_not_lose_an_update() {
    let (_dir, pool, team_id, secret) = team_on_disk().await;

    // Arm the after-read pause: the FIRST mutator to read parks until resumed.
    let (reached, resume) = blob_lock::test_pause_arm(&team_id);

    // Task A sets the description; its rebuild base is version 1.
    let svc_a = TeamService::with_key(pool.clone(), secret.clone());
    let id_a = team_id.clone();
    let a = tokio::spawn(async move {
        svc_a
            .mutate_as_admin(&id_a, |p, _| {
                p.description = Some("from_A".to_string());
                Ok(())
            })
            .await
    });

    // A has decrypted v1 and is parked (holding the lock once the fix is in).
    reached.notified().await;

    // Task B renames. Pre-fix it runs to completion now (writes v2); post-fix
    // it blocks at lock-acquire behind A.
    let svc_b = TeamService::with_key(pool.clone(), secret.clone());
    let id_b = team_id.clone();
    let mut b = tokio::spawn(async move {
        svc_b
            .mutate_as_admin(&id_b, |p, _| {
                p.name = "from_B".to_string();
                Ok(())
            })
            .await
    });

    // Liveness valve, NOT a correctness gate: pre-fix B finishes in
    // microseconds; post-fix B is blocked on the lock so this elapses.
    let b_blocked = tokio::time::timeout(Duration::from_millis(500), &mut b)
        .await
        .is_err();

    resume.notify_one();
    a.await.unwrap().expect("A mutation succeeds");
    if b_blocked {
        b.await.unwrap().expect("B mutation succeeds");
    }

    let svc = TeamService::with_key(pool.clone(), secret);
    let payload = svc.get_team_payload(&team_id).await.unwrap().payload;

    assert_eq!(
        payload.description.as_deref(),
        Some("from_A"),
        "A's description was lost to a concurrent write"
    );
    assert_eq!(
        payload.name, "from_B",
        "B's rename was lost to a concurrent write (lost update)"
    );

    pool.close().await;
}
