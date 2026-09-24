//! Arbitration between a project generation and the service changes that
//! can stop a database under it: the update, the reconfiguration, the stop
//! and the removal of a service.
//!
//! Both sides decide under the same lock, so no interleaving lets a
//! generation and a service change run together. Several service changes
//! may run at once, a single generation may.

/// The one arbitration of generations and service changes, held in
/// `AppState`.
///
/// Guarded by a `parking_lot::Mutex`: it is only locked for the brief,
/// synchronous check-and-set of a start or an end, never across an
/// `.await`, which lets the tickets release on drop.
#[derive(Default)]
pub struct GenerationGate {
    state: parking_lot::Mutex<GateState>,
}

#[derive(Default)]
struct GateState {
    generating: bool,
    service_changes: u32,
}

/// Why a generation may not start.
#[derive(Debug, PartialEq, Eq)]
pub enum GenerationRefusal {
    AlreadyGenerating,
    ServiceChangeInProgress,
}

/// Why a service change may not start: a project is being generated.
#[derive(Debug, PartialEq, Eq)]
pub struct GenerationInProgress;

impl GenerationGate {
    /// Starts a generation unless one runs or a service change is in
    /// progress. The generation lasts as long as the returned ticket.
    pub fn try_begin_generation(&self) -> Result<GenerationTicket<'_>, GenerationRefusal> {
        let mut state = self.state.lock();
        if state.generating {
            return Err(GenerationRefusal::AlreadyGenerating);
        }
        if state.service_changes > 0 {
            return Err(GenerationRefusal::ServiceChangeInProgress);
        }
        state.generating = true;
        Ok(GenerationTicket { gate: self })
    }

    /// Starts a service change unless a generation runs. The change lasts
    /// as long as the returned ticket.
    pub fn try_begin_service_change(
        &self,
    ) -> Result<ServiceChangeTicket<'_>, GenerationInProgress> {
        let mut state = self.state.lock();
        if state.generating {
            return Err(GenerationInProgress);
        }
        state.service_changes += 1;
        Ok(ServiceChangeTicket { gate: self })
    }
}

/// A running generation, ended on drop on every exit path, cancellation
/// and panic included.
pub struct GenerationTicket<'a> {
    gate: &'a GenerationGate,
}

impl Drop for GenerationTicket<'_> {
    fn drop(&mut self) {
        self.gate.state.lock().generating = false;
    }
}

/// A running service change, ended on drop on every exit path, error,
/// cancellation and panic included.
pub struct ServiceChangeTicket<'a> {
    gate: &'a GenerationGate,
}

impl Drop for ServiceChangeTicket<'_> {
    fn drop(&mut self) {
        self.gate.state.lock().service_changes -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_change_refuses_a_generation_until_it_ends() {
        let gate = GenerationGate::default();
        let change = gate.try_begin_service_change().expect("start a change");

        assert_eq!(
            gate.try_begin_generation().err(),
            Some(GenerationRefusal::ServiceChangeInProgress)
        );
        drop(change);
        assert!(gate.try_begin_generation().is_ok());
    }

    #[test]
    fn a_generation_refuses_a_service_change_and_another_generation_until_it_ends() {
        let gate = GenerationGate::default();
        let generation = gate.try_begin_generation().expect("start a generation");

        assert_eq!(
            gate.try_begin_service_change().err(),
            Some(GenerationInProgress)
        );
        assert_eq!(
            gate.try_begin_generation().err(),
            Some(GenerationRefusal::AlreadyGenerating)
        );
        drop(generation);
        assert!(gate.try_begin_service_change().is_ok());
    }

    #[test]
    fn service_changes_run_together_and_a_generation_waits_for_the_last() {
        let gate = GenerationGate::default();
        let first = gate.try_begin_service_change().expect("start a change");
        let second = gate
            .try_begin_service_change()
            .expect("start another change");

        drop(first);
        assert_eq!(
            gate.try_begin_generation().err(),
            Some(GenerationRefusal::ServiceChangeInProgress)
        );
        drop(second);
        assert!(gate.try_begin_generation().is_ok());
    }
}
