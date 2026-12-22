//! Live introspection report published by every entity.

use crate::cadence::CadenceBand;
use crate::entity::EntityId;
use crate::fixed::FixedStr;
use crate::flow::{Backpressure, FlowMeta};

/// Maximum dependency ids stored inline.
pub const MAX_DEPENDENCIES: usize = 4;

/// Life state of an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EntityState {
    /// Created, not yet running.
    Starting,
    /// Serving its purpose.
    Running,
    /// Running with reduced health.
    Degraded,
    /// Fault observed.
    Faulted,
    /// Supervisor is restoring the entity.
    Recovering,
    /// Intentionally stopped.
    Stopped,
}

/// Coarse health.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Health {
    /// Operating normally.
    Healthy,
    /// Needs attention.
    Suspect,
    /// Cannot serve its purpose.
    Failed,
}

/// Bounded recovery recipe.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecoveryRecipe {
    /// Maximum restarts before rollback.
    pub restart_budget: u8,
    /// A/B slot to restore on rollback. `0` is slot A, `1` is slot B.
    pub rollback_slot: u8,
    /// Health must be verified after recover.
    pub verify_after_recover: bool,
}

impl RecoveryRecipe {
    /// Cycle 1 sample recipe.
    pub const fn cycle1_sample() -> Self {
        Self {
            restart_budget: 2,
            rollback_slot: 0,
            verify_after_recover: true,
        }
    }
}

/// Flow snapshot attached to a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowSnapshot {
    /// Observed metadata.
    pub meta: FlowMeta,
    /// Occupancy of the observed band.
    pub ring_depth: u16,
}

impl FlowSnapshot {
    /// Empty snapshot on the Vital band.
    pub const fn idle(source: EntityId) -> Self {
        Self {
            meta: FlowMeta {
                cadence_band: CadenceBand::Vital,
                trace_id: 0,
                source_entity: source,
                backpressure: Backpressure::Clear,
            },
            ring_depth: 0,
        }
    }
}

/// Live truth published by an entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntrospectionReport {
    /// Publisher.
    pub entity: EntityId,
    /// Why the entity exists.
    pub purpose: FixedStr<32>,
    /// Life state.
    pub state: EntityState,
    /// Needed entities.
    pub dependencies: [EntityId; MAX_DEPENDENCIES],
    /// Count of valid dependency slots.
    pub dependency_count: u8,
    /// Health.
    pub health: Health,
    /// Recovery recipe.
    pub recovery_recipe: RecoveryRecipe,
    /// Latest flow snapshot.
    pub flow: FlowSnapshot,
}

impl IntrospectionReport {
    /// Builds a Cycle 1 sample report.
    pub fn sample(state: EntityState, health: Health, flow: FlowSnapshot) -> Self {
        Self {
            entity: EntityId::SAMPLE,
            purpose: FixedStr::from_text("cycle1-sample"),
            state,
            dependencies: [
                EntityId::CORE,
                EntityId::SUPERVISOR,
                EntityId::CORE,
                EntityId::CORE,
            ],
            dependency_count: 2,
            health,
            recovery_recipe: RecoveryRecipe::cycle1_sample(),
            flow,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FlowSnapshot;
    use super::{EntityState, Health, IntrospectionReport, RecoveryRecipe};
    use crate::entity::EntityId;

    #[test]
    fn sample_report_carries_purpose_recipe_and_flow() {
        let report = IntrospectionReport::sample(
            EntityState::Running,
            Health::Healthy,
            FlowSnapshot::idle(EntityId::SAMPLE),
        );
        assert_eq!(report.purpose.as_str(), "cycle1-sample");
        assert_eq!(report.recovery_recipe, RecoveryRecipe::cycle1_sample());
        assert_eq!(report.dependency_count, 2);
        assert_eq!(report.health, Health::Healthy);
        assert_eq!(report.flow.meta.source_entity, EntityId::SAMPLE);
    }
}
