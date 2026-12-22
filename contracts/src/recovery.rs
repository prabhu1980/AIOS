//! Deterministic recovery state machine.

/// Recovery states.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryState {
    /// Last verify passed.
    Healthy,
    /// Fault observed.
    Fault,
    /// Supervisor is reading the recipe.
    Diagnose,
    /// Bounded recover action is running.
    Recover,
    /// Health is being checked.
    Verify,
    /// Retry budget exhausted.
    Rollback,
}

/// Events that advance the machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryEvent {
    /// Reflex fault arrived.
    FaultDetected,
    /// Recipe loaded.
    Diagnosed,
    /// Restart or recipe action finished.
    Recovered,
    /// Health check passed.
    VerifyPassed,
    /// Health check failed.
    VerifyFailed,
}

/// Transition error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecoveryError {
    /// Event is not valid in the current state.
    InvalidTransition,
}

/// Bounded recovery machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryMachine {
    state: RecoveryState,
    budget_remaining: u8,
}

impl RecoveryMachine {
    /// Starts healthy with the given restart budget.
    pub const fn new(restart_budget: u8) -> Self {
        Self {
            state: RecoveryState::Healthy,
            budget_remaining: restart_budget,
        }
    }

    /// Current state.
    pub const fn state(&self) -> RecoveryState {
        self.state
    }

    /// Remaining restart budget.
    pub const fn budget_remaining(&self) -> u8 {
        self.budget_remaining
    }

    /// Applies an event.
    pub fn apply(&mut self, event: RecoveryEvent) -> Result<RecoveryState, RecoveryError> {
        self.state = match (self.state, event) {
            (RecoveryState::Healthy, RecoveryEvent::FaultDetected) => RecoveryState::Fault,
            (RecoveryState::Fault, RecoveryEvent::Diagnosed) => RecoveryState::Diagnose,
            (RecoveryState::Diagnose, RecoveryEvent::Recovered) => {
                if self.budget_remaining == 0 {
                    RecoveryState::Rollback
                } else {
                    self.budget_remaining -= 1;
                    RecoveryState::Recover
                }
            }
            (RecoveryState::Recover, RecoveryEvent::Recovered) => RecoveryState::Verify,
            (RecoveryState::Verify, RecoveryEvent::VerifyPassed) => RecoveryState::Healthy,
            (RecoveryState::Verify, RecoveryEvent::VerifyFailed) => {
                if self.budget_remaining == 0 {
                    RecoveryState::Rollback
                } else {
                    RecoveryState::Fault
                }
            }
            (RecoveryState::Fault, RecoveryEvent::FaultDetected) => RecoveryState::Fault,
            (RecoveryState::Diagnose, RecoveryEvent::FaultDetected) => RecoveryState::Fault,
            _ => return Err(RecoveryError::InvalidTransition),
        };
        Ok(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::{RecoveryEvent, RecoveryMachine, RecoveryState};

    #[test]
    fn happy_path_returns_to_healthy() {
        let mut machine = RecoveryMachine::new(2);
        assert_eq!(
            machine.apply(RecoveryEvent::FaultDetected).unwrap(),
            RecoveryState::Fault
        );
        assert_eq!(
            machine.apply(RecoveryEvent::Diagnosed).unwrap(),
            RecoveryState::Diagnose
        );
        assert_eq!(
            machine.apply(RecoveryEvent::Recovered).unwrap(),
            RecoveryState::Recover
        );
        assert_eq!(
            machine.apply(RecoveryEvent::Recovered).unwrap(),
            RecoveryState::Verify
        );
        assert_eq!(
            machine.apply(RecoveryEvent::VerifyPassed).unwrap(),
            RecoveryState::Healthy
        );
        assert_eq!(machine.budget_remaining(), 1);
    }

    #[test]
    fn exhausted_budget_rolls_back() {
        let mut machine = RecoveryMachine::new(1);
        machine.apply(RecoveryEvent::FaultDetected).unwrap();
        machine.apply(RecoveryEvent::Diagnosed).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        assert_eq!(
            machine.apply(RecoveryEvent::VerifyFailed).unwrap(),
            RecoveryState::Rollback
        );
    }

    #[test]
    fn failed_verify_with_budget_can_retry() {
        let mut machine = RecoveryMachine::new(2);
        machine.apply(RecoveryEvent::FaultDetected).unwrap();
        machine.apply(RecoveryEvent::Diagnosed).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        assert_eq!(
            machine.apply(RecoveryEvent::VerifyFailed).unwrap(),
            RecoveryState::Fault
        );
        assert_eq!(machine.budget_remaining(), 1);
        machine.apply(RecoveryEvent::Diagnosed).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        machine.apply(RecoveryEvent::Recovered).unwrap();
        assert_eq!(
            machine.apply(RecoveryEvent::VerifyPassed).unwrap(),
            RecoveryState::Healthy
        );
    }

    #[test]
    fn rejects_out_of_order_events() {
        let mut machine = RecoveryMachine::new(2);
        assert!(machine.apply(RecoveryEvent::VerifyPassed).is_err());
        assert_eq!(machine.state(), RecoveryState::Healthy);
    }
}
