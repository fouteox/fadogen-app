use super::*;

use crate::domain::servers::deployment::shared_tests;
use crate::domain::teams::repository::TeamRepository;

/// Deleting a team would drop the tombstones this device owes its removed members and
/// leave the topic that announces them, so the team stays until their retention ends.
#[tokio::test]
async fn a_team_is_not_deleted_while_this_device_owes_a_tombstone() {
    let (pool, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(pool.clone(), secret);
    let member_key = add_test_member(&teams, &team, TeamRole::Member).await;
    teams.remove_member(&team, &member_key).await.unwrap();
    let repository = TeamRepository::new(pool.clone());
    assert!(matches!(
        teams.delete_team(&team).await,
        Err(TeamError::InvalidInput(_))
    ));
    assert!(repository.get_by_id(&team).await.is_ok());
    // Once the retention ends, nothing is owed any more.
    sqlx::query("UPDATE team_tombstones SET expires_at = ?")
        .bind((chrono::Utc::now() - chrono::Duration::seconds(1)).to_rfc3339())
        .execute(&pool)
        .await
        .unwrap();
    teams.delete_team(&team).await.unwrap();
    assert!(
        matches!(repository.get_by_id(&team).await, Err(TeamError::NotFound(id)) if id == team)
    );
}

/// A removal writes its blob and its tombstone together. When the tombstone cannot be
/// recorded, the removal fails and leaves the stored blob as it was, so that no removal
/// persists without the tombstone that lets the removed member authenticate it.
#[tokio::test]
async fn a_removal_whose_tombstone_cannot_be_recorded_leaves_the_team_unchanged() {
    let (pool, secret, team, _) = shared_tests::setup().await;
    let teams = TeamService::with_key(pool.clone(), secret);
    let member_key = add_test_member(&teams, &team, TeamRole::Member).await;
    let repository = TeamRepository::new(pool.clone());
    let before = repository.get_blob(&team).await.unwrap();
    sqlx::query(
            "CREATE TRIGGER refuse_tombstones BEFORE INSERT ON team_tombstones BEGIN SELECT RAISE(FAIL, 'tombstone refused'); END",
        )
        .execute(&pool)
        .await
        .unwrap();

    let Err(error) = teams.remove_member(&team, &member_key).await else {
        panic!("removal persisted without its tombstone")
    };
    assert!(error.to_string().contains("tombstone refused"), "{error}");
    assert_eq!(repository.get_blob(&team).await.unwrap(), before);
}
