//! Bounded user dispatch policy. Only a live, credited task may run.
//! Fault evidence survives until the matching incarnation is retired.

use aios_contracts::{
    CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EntityId,
    EpistemicSource, RiskLevel,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FaultRecord {
    pub entity: EntityId,
    pub generation: u32,
    pub code: u64,
    pub location: u64,
    pub tick: u64,
}

#[derive(Debug)]
pub struct Dispatch {
    owner: EntityId,
    generation: u32,
    last_fault: Option<FaultRecord>,
}

impl Dispatch {
    pub const fn new(owner: EntityId) -> Self {
        Self {
            owner,
            generation: 1,
            last_fault: None,
        }
    }
    pub fn report(&mut self, r: FaultRecord) -> bool {
        if r.entity != self.owner || r.generation != self.generation || self.last_fault.is_some() {
            return false;
        }
        self.last_fault = Some(r);
        true
    }
    pub fn fault(&self) -> Option<FaultRecord> {
        self.last_fault
    }
    pub fn resume(&mut self, generation: u32) -> bool {
        if self.last_fault.is_none() || self.generation.checked_add(1) != Some(generation) {
            return false;
        }
        self.generation = generation;
        self.last_fault = None;
        true
    }
    pub fn permits(&self, gate: &impl DiscernmentGate, generation: u32) -> bool {
        self.last_fault.is_none()
            && generation == self.generation
            && gate.discern(&DiscernmentRequest {
                entity: self.owner,
                band: CadenceBand::Reflex,
                source: EpistemicSource::Pratyaksha,
                risk: RiskLevel::ReadOnly,
                cost: 1,
            }) == DiscernmentVerdict::Approve
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    struct Gate(DiscernmentVerdict);
    impl DiscernmentGate for Gate {
        fn discern(&self, _: &DiscernmentRequest) -> DiscernmentVerdict {
            self.0
        }
    }
    #[test]
    fn task_fault_blocks_only_its_generation_until_verified_replacement() {
        let allow = Gate(DiscernmentVerdict::Approve);
        let mut a = Dispatch::new(EntityId(80));
        let b = Dispatch::new(EntityId(81));
        for verdict in [
            DiscernmentVerdict::Defer,
            DiscernmentVerdict::Constrain,
            DiscernmentVerdict::Veto,
        ] {
            assert!(!a.permits(&Gate(verdict), 1));
        }
        let r = FaultRecord {
            entity: EntityId(80),
            generation: 1,
            code: 14,
            location: 4096,
            tick: 81,
        };
        assert!(a.permits(&allow, 1));
        assert!(a.report(r));
        assert!(!a.report(r));
        assert_eq!(a.fault(), Some(r));
        assert!(!a.permits(&allow, 1));
        assert!(b.permits(&allow, 1));
        assert!(!a.resume(3));
        assert!(a.resume(2));
        assert!(!a.report(r));
        assert!(!a.permits(&allow, 1));
        assert!(a.permits(&allow, 2));
    }
}
