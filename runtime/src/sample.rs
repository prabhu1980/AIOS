//! Cycle 1 sample entity.

use aios_contracts::{EntityState, FlowSnapshot, Health, IntrospectionReport};

/// Sample entity life.
pub struct SampleEntity {
    faulted: bool,
    generation: u32,
    fail_next_restart: bool,
}

impl SampleEntity {
    /// Starts healthy.
    pub const fn new() -> Self {
        Self {
            faulted: false,
            generation: 1,
            fail_next_restart: false,
        }
    }

    /// Makes the next restart leave the entity faulted.
    pub fn fail_next_restart(&mut self) {
        self.fail_next_restart = true;
    }

    /// Injects a controlled fault.
    pub fn inject_fault(&mut self) {
        self.faulted = true;
    }

    /// Bounded restart.
    pub fn restart(&mut self) {
        self.generation = self.generation.saturating_add(1);
        if self.fail_next_restart {
            self.fail_next_restart = false;
            self.faulted = true;
            return;
        }
        self.faulted = false;
    }

    /// True when the entity can serve.
    pub const fn is_healthy(&self) -> bool {
        !self.faulted
    }

    /// Restart generation.
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Publishes the live report.
    pub fn report(&self) -> IntrospectionReport {
        if self.faulted {
            IntrospectionReport::sample(
                EntityState::Faulted,
                Health::Failed,
                FlowSnapshot::idle(aios_contracts::EntityId::SAMPLE),
            )
        } else {
            IntrospectionReport::sample(
                EntityState::Running,
                Health::Healthy,
                FlowSnapshot::idle(aios_contracts::EntityId::SAMPLE),
            )
        }
    }
}

impl Default for SampleEntity {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::SampleEntity;
    use aios_contracts::Health;

    #[test]
    fn fault_then_restart_restores_health() {
        let mut entity = SampleEntity::new();
        entity.inject_fault();
        assert_eq!(entity.report().health, Health::Failed);
        entity.restart();
        assert!(entity.is_healthy());
        assert_eq!(entity.generation(), 2);
    }
}
