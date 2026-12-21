use super::*;

/// SOFT-EVICTION lifecycle (#1): marking a team evicted hides it from the listing
/// and the current-team resolution WITHOUT deleting the row, keeps its recovery
/// timestamp monotone (a re-sent forged eviction can't push the purge deadline),
/// `clear_evicted` reinstates it, and `evicted_before` selects only teams past a
/// given cutoff, the purge sweep's input.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn soft_eviction_hides_recovers_and_purges_by_grace() {
    use crate::domain::teams::repository::TeamRepository;

    let (_dir, pool, team_id, secret) = team_on_disk().await;

    let svc = TeamService::with_key(pool.clone(), secret);
    let repo = TeamRepository::new(pool.clone());

    // Active: the team is listed and is the resolvable current team.
    assert_eq!(svc.list_teams().await.unwrap().len(), 1);
    assert!(!repo.is_evicted(&team_id).await.unwrap());
    assert!(svc.resolve_current_team().await.unwrap().is_some());

    // Soft-evict: hidden from the listing, current-team resolution drops it, but the
    // row (and its still-decryptable blob) is retained.
    repo.mark_evicted(&team_id, "2026-01-01T00:00:00+00:00")
        .await
        .unwrap();
    assert!(repo.is_evicted(&team_id).await.unwrap());
    assert!(
        svc.list_teams().await.unwrap().is_empty(),
        "a soft-evicted team is hidden from the listing"
    );
    assert!(
        svc.resolve_current_team().await.unwrap().is_none(),
        "the evicted team is no longer the current team"
    );
    assert!(
        repo.get_by_id(&team_id).await.is_ok(),
        "the row is retained"
    );

    // Monotone: a second (later) eviction does NOT overwrite the original timestamp.
    repo.mark_evicted(&team_id, "2026-06-01T00:00:00+00:00")
        .await
        .unwrap();
    assert_eq!(
        repo.get_by_id(&team_id)
            .await
            .unwrap()
            .evicted_at
            .as_deref(),
        Some("2026-01-01T00:00:00+00:00"),
        "the eviction timestamp stays at its first value"
    );

    // Purge selection: past the grace cutoff it is listed; before it, it is not.
    assert_eq!(
        repo.evicted_before("2026-02-01T00:00:00+00:00")
            .await
            .unwrap(),
        vec![team_id.clone()],
        "an eviction older than the cutoff is purge-eligible"
    );
    assert!(
        repo.evicted_before("2025-12-01T00:00:00+00:00")
            .await
            .unwrap()
            .is_empty(),
        "an eviction newer than the cutoff is still in grace"
    );

    // Recovery: clearing the marker reinstates the team.
    repo.clear_evicted(&team_id).await.unwrap();
    assert!(!repo.is_evicted(&team_id).await.unwrap());
    assert_eq!(
        svc.list_teams().await.unwrap().len(),
        1,
        "clearing the eviction restores the team to the listing"
    );

    pool.close().await;
}
