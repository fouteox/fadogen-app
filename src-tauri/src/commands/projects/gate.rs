use super::*;

/// Ends the generation and emits the state event when dropped, so the gate
/// never stays held if the generation future is cancelled or panics mid-run.
/// The ticket is released before the event goes out, so a gesture the event
/// unlocks finds the gate open.
struct GenerationGuard<'a> {
    ticket: Option<GenerationTicket<'a>>,
    emitter: &'a EventEmitter,
}

impl Drop for GenerationGuard<'_> {
    fn drop(&mut self) {
        drop(self.ticket.take());
        self.emitter.emit_serialized(
            events::PROJECT_GENERATION_STATE,
            &typed_events::ProjectGenerationState { generating: false },
        );
    }
}

/// Runs `work` as the one generation, or refuses before running it while
/// another generation or a service change is in progress: a native
/// generation relies on the databases it resolved, from before its pipeline
/// to its last migration.
pub(crate) async fn generate<T>(
    state: &AppState,
    work: impl AsyncFnOnce() -> Result<T>,
) -> Result<T> {
    let ticket = state
        .generation_gate
        .try_begin_generation()
        .map_err(|refusal| match refusal {
            GenerationRefusal::AlreadyGenerating => {
                ProjectError::InvalidInput("A project is already being generated".into())
            }
            GenerationRefusal::ServiceChangeInProgress => ProjectError::ServiceChangeInProgress,
        })?;
    state.emitter.emit_serialized(
        events::PROJECT_GENERATION_STATE,
        &typed_events::ProjectGenerationState { generating: true },
    );
    let _guard = GenerationGuard {
        ticket: Some(ticket),
        emitter: &state.emitter,
    };

    work().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::projects::generation::gate::GenerationGate;

    #[test]
    fn the_guard_opens_the_gate_before_announcing_the_end() {
        let gate = std::sync::Arc::new(GenerationGate::default());
        let open_when_announced = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let emitter: EventEmitter = {
            let gate = gate.clone();
            let open_when_announced = open_when_announced.clone();
            std::sync::Arc::new(move |_: &str, _: serde_json::Value| {
                *open_when_announced.lock() = Some(gate.try_begin_service_change().is_ok());
            })
        };
        {
            let _guard = GenerationGuard {
                ticket: Some(gate.try_begin_generation().expect("start a generation")),
                emitter: &emitter,
            };
            assert!(
                gate.try_begin_service_change().is_err(),
                "the gate is held during the generation"
            );
        }
        assert_eq!(
            *open_when_announced.lock(),
            Some(true),
            "the end must be announced once the gate is open again"
        );
    }
}
