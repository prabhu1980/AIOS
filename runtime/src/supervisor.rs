//! Thin Prāṇamaya supervisor for Cycle 1.

use aios_contracts::{Health, RecoveryEvent, RecoveryMachine, RecoveryState};

use crate::sample::SampleEntity;

/// Detects faults and applies a bounded restart.
pub struct Supervisor {
    machine: RecoveryMachine,
}

impl Supervisor {
    /// Supervisor with the sample restart budget.
    pub const fn new() -> Self {
        Self {
            machine: RecoveryMachine::new(2),
        }
    }

    /// Current recovery state.
    pub const fn state(&self) -> RecoveryState {
        self.machine.state()
    }

    /// Heals a faulted sample entity. Returns true when health is verified.
    pub fn heal(&mut self, entity: &mut SampleEntity) -> bool {
        if entity.report().health != Health::Failed {
            return entity.is_healthy();
        }
        match self.machine.state() {
            RecoveryState::Healthy => {
                if self.machine.apply(RecoveryEvent::FaultDetected).is_err() {
                    return false;
                }
            }
            RecoveryState::Fault => {}
            _ => return false,
        }
        if self.machine.apply(RecoveryEvent::Diagnosed).is_err() {
            return false;
        }
        if self.machine.apply(RecoveryEvent::Recovered).is_err() {
            return false;
        }
        if self.machine.state() != RecoveryState::Recover {
            return false;
        }
        entity.restart();
        if self.machine.apply(RecoveryEvent::Recovered).is_err() {
            return false;
        }
        if entity.report().health == Health::Healthy {
            self.machine.apply(RecoveryEvent::VerifyPassed).is_ok()
        } else {
            let _ = self.machine.apply(RecoveryEvent::VerifyFailed);
            false
        }
    }
}

impl Default for Supervisor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::Supervisor;
    use crate::sample::SampleEntity;
    use aios_contracts::RecoveryState;

    #[test]
    fn supervisor_restarts_and_verifies() {
        let mut entity = SampleEntity::new();
        let mut supervisor = Supervisor::new();
        entity.inject_fault();
        assert!(supervisor.heal(&mut entity));
        assert_eq!(supervisor.state(), RecoveryState::Healthy);
        assert!(entity.is_healthy());
    }

    #[test]
    fn exhausted_budget_does_not_restart_again() {
        let mut entity = SampleEntity::new();
        let mut supervisor = Supervisor::new();
        entity.inject_fault();
        assert!(supervisor.heal(&mut entity));
        entity.inject_fault();
        assert!(supervisor.heal(&mut entity));
        entity.inject_fault();
        let generation = entity.generation();
        assert!(!supervisor.heal(&mut entity));
        assert_eq!(entity.generation(), generation);
        assert!(!entity.is_healthy());
        assert_eq!(supervisor.state(), RecoveryState::Rollback);
    }

    #[test]
    fn failed_verify_retries_within_budget() {
        let mut entity = SampleEntity::new();
        let mut supervisor = Supervisor::new();
        entity.inject_fault();
        entity.fail_next_restart();
        assert!(!supervisor.heal(&mut entity));
        assert_eq!(supervisor.state(), RecoveryState::Fault);
        assert!(!entity.is_healthy());
        assert!(supervisor.heal(&mut entity));
        assert_eq!(supervisor.state(), RecoveryState::Healthy);
        assert!(entity.is_healthy());
    }
}
