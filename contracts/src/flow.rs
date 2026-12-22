//! Flow metadata carried on every signal.

use crate::cadence::CadenceBand;
use crate::entity::EntityId;

/// Backpressure observed on a cadence ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Backpressure {
    /// Ring has spare capacity.
    Clear = 0,
    /// Ring occupancy is high.
    Rising = 1,
    /// Ring cannot accept another signal.
    Saturated = 2,
}

/// Structured metadata so Vijñānamaya can observe live flow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlowMeta {
    /// Band that carried the signal.
    pub cadence_band: CadenceBand,
    /// Correlation id for one flow.
    pub trace_id: u64,
    /// Publisher of the signal.
    pub source_entity: EntityId,
    /// Backpressure at publish time.
    pub backpressure: Backpressure,
}

impl FlowMeta {
    /// Builds metadata with clear backpressure.
    pub const fn new(cadence_band: CadenceBand, trace_id: u64, source_entity: EntityId) -> Self {
        Self {
            cadence_band,
            trace_id,
            source_entity,
            backpressure: Backpressure::Clear,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Backpressure, FlowMeta};
    use crate::cadence::CadenceBand;
    use crate::entity::EntityId;

    #[test]
    fn metadata_records_band_trace_and_source() {
        let meta = FlowMeta::new(CadenceBand::Vital, 9, EntityId::SAMPLE);
        assert_eq!(meta.cadence_band, CadenceBand::Vital);
        assert_eq!(meta.trace_id, 9);
        assert_eq!(meta.source_entity, EntityId::SAMPLE);
        assert_eq!(meta.backpressure, Backpressure::Clear);
    }
}
