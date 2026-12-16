//! Wait for every independent startup task, even when a sibling fails.

use tokio::task::{JoinError, JoinHandle};

pub(super) async fn join_startup_tasks<N>(
    tasks: impl IntoIterator<Item = (N, JoinHandle<()>)>,
    mut report: impl FnMut(N, JoinError),
) {
    for (name, task) in tasks {
        if let Err(error) = task.await {
            report(name, error);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_panicking_service_does_not_hide_a_cancelled_task_or_detach_a_sibling() {
        let failed = tokio::spawn(async { panic!("startup failed") });
        let cancelled = tokio::spawn(std::future::pending::<()>());
        cancelled.abort();
        let (done, mut completed) = tokio::sync::oneshot::channel();
        let finished = tokio::spawn(async move {
            tokio::task::yield_now().await;
            done.send(()).unwrap();
        });
        let mut failures = Vec::new();
        join_startup_tasks(
            [
                ("failed", failed),
                ("cancelled", cancelled),
                ("healthy", finished),
            ],
            |name, error| failures.push((name, error.is_panic(), error.is_cancelled())),
        )
        .await;
        completed.try_recv().expect("healthy startup completed");
        assert_eq!(
            failures,
            [("failed", true, false), ("cancelled", false, true)]
        );
    }
}
