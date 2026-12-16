use super::*;

/// What a read that decides whether a rotation runs found.
#[derive(Debug, PartialEq)]
pub(super) enum Read<T> {
    Found(T),
    /// The team is gone, so that no rotation is owed any more.
    Gone,
    Failed,
}

/// How long [`read_until_found`] retries a failing read. A restart resumes the pending
/// rotations past it.
const READ_RETRY_HORIZON: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Runs `read` until it finds a value or the team is gone, waiting after each failure from
/// one second, doubling up to five minutes, and gives up after [`READ_RETRY_HORIZON`]. A
/// read that decides whether a rotation runs retries a transient failure, since the member
/// removal it would show has no other trigger.
pub(super) async fn read_until_found<T, F, Fut>(mut read: F) -> Option<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Read<T>>,
{
    let started = tokio::time::Instant::now();
    let mut delay = std::time::Duration::from_secs(1);
    loop {
        match read().await {
            Read::Found(value) => return Some(value),
            Read::Gone => return None,
            Read::Failed if started.elapsed() >= READ_RETRY_HORIZON => {
                log::error!(
                    "[Rotation] A read failed for a day; the next restart resumes the pending rotations"
                );
                return None;
            }
            Read::Failed => {
                tokio::time::sleep(delay.min(READ_RETRY_HORIZON.saturating_sub(started.elapsed())))
                    .await;
                delay = (delay * 2).min(std::time::Duration::from_secs(5 * 60));
            }
        }
    }
}

/// Reads the rotation generation of `team_id`, telling a team that is gone from a failure.
pub(super) async fn read_generation(app: &AppHandle, team_id: &str, secret_key: &str) -> Read<u64> {
    let state = app.state::<AppState>();
    let service = ServerService::new(TeamService::with_key(
        state.db.clone(),
        secret_key.to_string(),
    ));
    let result = service.rotation_generation(team_id).await;
    let read = generation_read(&result);
    if let (Read::Failed, Err(e)) = (&read, &result) {
        log::warn!("[Rotation] Team {team_id} generation read failed, retrying: {e}");
    }
    read
}

/// What the rotation generation read as `result` found: a missing team is gone, and any
/// other error a failure worth retrying.
fn generation_read(result: &std::result::Result<u64, ServerError>) -> Read<u64> {
    match result {
        Ok(generation) => Read::Found(*generation),
        Err(ServerError::Team(crate::domain::teams::error::TeamError::NotFound(_))) => Read::Gone,
        Err(_) => Read::Failed,
    }
}

/// Whether a rotation that targeted `target_generation` runs again, given the generation
/// read once its slot was released, or `None` when the team is gone.
pub(super) fn runs_again(generation: Option<u64>, target_generation: u64) -> bool {
    generation.is_some_and(|generation| generation > target_generation)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn a_failing_generation_read_is_retried_until_it_succeeds() {
        let attempts = std::cell::Cell::new(0);
        let generation = read_until_found(|| {
            attempts.set(attempts.get() + 1);
            let failed = attempts.get() < 3;
            async move { if failed { Read::Failed } else { Read::Found(4) } }
        })
        .await;
        // Two failures in a row still end with the generation that decides the next run.
        assert_eq!(generation, Some(4));
        assert_eq!(attempts.get(), 3);
    }

    #[tokio::test(start_paused = true)]
    async fn a_generation_read_stops_at_once_when_the_team_is_gone() {
        let attempts = std::cell::Cell::new(0);
        let started = tokio::time::Instant::now();
        let generation = read_until_found(|| {
            attempts.set(attempts.get() + 1);
            async { Read::<u64>::Gone }
        })
        .await;
        assert_eq!(generation, None);
        assert_eq!(attempts.get(), 1);
        assert_eq!(started.elapsed(), std::time::Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failing_generation_read_gives_up_after_its_horizon() {
        let started = tokio::time::Instant::now();
        assert_eq!(
            read_until_found(|| async { Read::<u64>::Failed }).await,
            None
        );
        assert_eq!(started.elapsed(), READ_RETRY_HORIZON);
    }

    #[test]
    fn a_missing_team_reads_as_gone_and_any_other_error_as_a_failure() {
        use crate::domain::teams::error::TeamError;
        assert_eq!(generation_read(&Ok(5)), Read::Found(5));
        assert_eq!(
            generation_read(&Err(ServerError::Team(TeamError::NotFound("team".into())))),
            Read::Gone
        );
        assert_eq!(
            generation_read(&Err(ServerError::InvalidInput("unreadable".into()))),
            Read::Failed
        );
    }

    #[test]
    fn a_rotation_runs_again_only_past_its_target_generation() {
        assert!(runs_again(Some(4), 3));
        assert!(!runs_again(Some(3), 3));
        assert!(!runs_again(None, 3));
    }
}
