use super::*;

/// Registers an in-flight provisioning run and frees the slot when dropped.
///
/// Holding one of these is what makes a server's provisioning single-flight:
/// [`ProvisioningGuard::register`] rejects a second run for the same server while
/// one is in flight, and the `Drop` impl removes the registration on every exit
/// path (success, error, cancellation, or panic) so the slot never stays stuck.
/// A rotation deferred through [`ProvisioningGuard::register_rotation`] starts once
/// the slot is released.
pub(in crate::commands) struct ProvisioningGuard {
    runs: ProvisioningRuns,
    server_id: String,
}

impl ProvisioningGuard {
    /// Reserves the run slot for `server_id`, returning the guard and the
    /// cancellation token to hand to the runner. Errors if a run is already in
    /// flight for that server, leaving the existing run (and its token) intact.
    pub(in crate::commands) fn register(
        runs: &ProvisioningRuns,
        server_id: &str,
    ) -> Result<(Self, CancellationToken)> {
        let token = CancellationToken::new();
        {
            let mut guard = runs.lock();
            if guard.contains_key(server_id) {
                return Err(ServerError::InvalidInput(
                    "A provisioning run is already in progress for this server".to_string(),
                )
                .into());
            }
            guard.insert(
                server_id.to_string(),
                ProvisioningRun {
                    cancel: token.clone(),
                    rotation: false,
                    deferred: None,
                },
            );
        }
        Ok((
            Self {
                runs: runs.clone(),
                server_id: server_id.to_string(),
            },
            token,
        ))
    }

    /// Reserves the slot for a key rotation. When another kind of run holds it, keeps
    /// `restart` to start once that run releases the slot and returns `None`; a later
    /// rotation waiting behind the same run is dropped, since one restart covers it.
    /// Behind a rotation already in flight nothing waits: that rotation covers the
    /// server and runs again when a removal lands meanwhile, while a copy queued behind
    /// it would restart a failed or cancelled rotation forever.
    pub(in crate::commands) fn register_rotation(
        runs: &ProvisioningRuns,
        server_id: &str,
        restart: impl FnOnce() + Send + 'static,
    ) -> Option<(Self, CancellationToken)> {
        let token = CancellationToken::new();
        {
            let mut guard = runs.lock();
            if let Some(run) = guard.get_mut(server_id) {
                if !run.rotation && run.deferred.is_none() {
                    run.deferred = Some(Box::new(restart));
                }
                return None;
            }
            guard.insert(
                server_id.to_string(),
                ProvisioningRun {
                    cancel: token.clone(),
                    rotation: true,
                    deferred: None,
                },
            );
        }
        Some((
            Self {
                runs: runs.clone(),
                server_id: server_id.to_string(),
            },
            token,
        ))
    }
}

impl Drop for ProvisioningGuard {
    fn drop(&mut self) {
        let deferred = self
            .runs
            .lock()
            .remove(&self.server_id)
            .and_then(|run| run.deferred);
        // Started once the lock is released, so the waiting rotation can take the slot.
        if let Some(start) = deferred {
            start();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_runs() -> ProvisioningRuns {
        ProvisioningRuns::default()
    }

    #[test]
    fn register_rejects_concurrent_run_for_same_server() {
        let runs = empty_runs();

        // First run registers and occupies the slot.
        let (guard, _token) =
            ProvisioningGuard::register(&runs, "server-1").expect("first run should register");
        assert!(runs.lock().contains_key("server-1"));

        // A second run for the same server while the first is in flight is rejected.
        let second = ProvisioningGuard::register(&runs, "server-1");
        assert!(
            second.is_err(),
            "re-entry for the same server must be rejected"
        );

        // A different server is unaffected.
        let (_guard2, _token2) =
            ProvisioningGuard::register(&runs, "server-2").expect("other server should register");

        // Dropping the first guard frees its slot, allowing a later run.
        drop(guard);
        assert!(!runs.lock().contains_key("server-1"));
        let (_guard3, _token3) = ProvisioningGuard::register(&runs, "server-1")
            .expect("slot should be free after the first guard drops");
    }

    #[test]
    fn register_token_shares_cancellation_with_stored_token() {
        let runs = empty_runs();
        let (_guard, token) =
            ProvisioningGuard::register(&runs, "server-1").expect("run should register");

        // Cancelling via the stored token (as `cancel_provisioning` does) cancels
        // the token handed to the runner, they share one cancellation source.
        runs.lock()
            .get("server-1")
            .expect("token stored")
            .cancel
            .cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn a_rotation_waits_behind_another_run_but_never_behind_a_rotation() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let runs = empty_runs();
        let started = Arc::new(AtomicUsize::new(0));
        let restart = || {
            let started = started.clone();
            move || {
                started.fetch_add(1, Ordering::SeqCst);
            }
        };

        // Behind a rotation already in flight, nothing waits: that rotation covers the
        // server, and a failed or cancelled one must not restart itself.
        let (rotating, _token) = ProvisioningGuard::register_rotation(&runs, "server-1", restart())
            .expect("a free slot registers the rotation");
        assert!(ProvisioningGuard::register_rotation(&runs, "server-1", restart()).is_none());
        drop(rotating);
        assert_eq!(started.load(Ordering::SeqCst), 0);

        // Behind another kind of run, one restart waits and starts once it is released.
        let (held, _token) =
            ProvisioningGuard::register(&runs, "server-1").expect("first run should register");
        for _ in 0..2 {
            assert!(ProvisioningGuard::register_rotation(&runs, "server-1", restart()).is_none());
        }
        assert_eq!(
            started.load(Ordering::SeqCst),
            0,
            "nothing starts while the slot is held"
        );
        drop(held);
        assert_eq!(
            started.load(Ordering::SeqCst),
            1,
            "releasing the slot starts one waiting rotation"
        );
        assert!(!runs.lock().contains_key("server-1"));
    }
}
