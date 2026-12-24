//! Functional *Karmendriya* effector dispatcher for L3 `Manomaya`.
//!
//! Only a type-sealed [`ApprovedIntent`] (minted by live L2 `DiscernmentGate`)
//! can enter [`dispatch_approved`]. L3 never holds `Kernel` or `CallerContext`
//! directly; outward effects cross the pure [`KarmendriyaPort`] seam implemented
//! by `runtime` over L2 `Vijñānamaya`.

use aios_contracts::{CadenceBand, EffectorKind, EntityId};

use crate::memory::{MemoryError, MemoryJournal, SmrtiStore};
use crate::samkalpa::ApprovedIntent;

/// Result of executing one L2-cleared *Karmendriya* action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectOutcome {
    /// `Vāk`: spoke / sent message on the cleared cadence band.
    Spoken,
    /// `Vāk` constrained: produced read-only preview without side effects.
    ConstrainedPreview,
    /// `Pāṇi`: committed checksummed durable record into *Smṛti* (+ journal).
    Stored,
    /// `Pāda`: routed work into the outer scheduler.
    Routed,
    /// `Pāyu`: zero-scrubbed `n` ephemeral or entity-owned slots.
    Purged(usize),
    /// `Upastha`: admitted a scoped child entity.
    Spawned(EntityId),
}

/// Failure when executing an approved effector action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectError {
    /// The observed source generation or freshness window expired before issue.
    Expired,
    /// Outward action denied because L2 only granted read-only `Constrain`.
    Constrained,
    /// Durable *Smṛti* write or journal append failed.
    Memory(MemoryError),
    /// Outer port rejected the transport, route, or spawn request.
    PortRejected,
}

/// Pure effector seam implemented by the trusted outer runtime over L2/L1.
pub trait KarmendriyaPort {
    /// `Vāk`: sends one approved signal/speech word.
    fn speak(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        trace_id: u64,
        word: u64,
    ) -> Result<(), EffectError>;

    /// `Pāda`: routes one approved work unit into the scheduler.
    fn route(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        trace_id: u64,
        word: u64,
    ) -> Result<(), EffectError>;

    /// `Upastha`: spawns/admits one scoped child entity identified by `hint`.
    fn spawn(&mut self, parent: EntityId, hint: u64) -> Result<EntityId, EffectError>;
}

/// Executes one L2-cleared [`ApprovedIntent`] across the five *Karmendriyas*.
///
/// - `Pāṇi` (`Write`) and `Upastha` (`Spawn`) refuse `Constrain`-only verdicts.
/// - `Pāyu` (`Eliminate`) scrubs `ephemeral-scratch` (when `word == 0`) or purges
///   the target entity's scratch + `service-state`.
pub fn dispatch_approved<P: KarmendriyaPort>(
    approved: ApprovedIntent,
    memory: &mut SmrtiStore,
    port: &mut P,
    generation: u64,
    tick: u64,
    payload: &[u8],
    journal: Option<&mut dyn MemoryJournal>,
) -> Result<EffectOutcome, EffectError> {
    if !approved.valid_at(generation, tick) {
        return Err(EffectError::Expired);
    }
    let p = approved.proposal();
    let constrained = approved.is_constrained();
    match p.effector {
        EffectorKind::Vak => {
            if constrained {
                Ok(EffectOutcome::ConstrainedPreview)
            } else {
                port.speak(p.entity, p.band, p.trace_id, p.word)?;
                Ok(EffectOutcome::Spoken)
            }
        }
        EffectorKind::Pani => {
            if constrained {
                return Err(EffectError::Constrained);
            }
            memory
                .write_user_durable(
                    p.trace_id, p.entity, generation, tick, p.vritti, payload, journal,
                )
                .map_err(EffectError::Memory)?;
            Ok(EffectOutcome::Stored)
        }
        EffectorKind::Pada => {
            if constrained {
                return Err(EffectError::Constrained);
            }
            port.route(p.entity, p.band, p.trace_id, p.word)?;
            Ok(EffectOutcome::Routed)
        }
        EffectorKind::Payu => {
            if constrained {
                return Err(EffectError::Constrained);
            }
            if p.word == 0 {
                let n = memory.scrub_all_scratch();
                Ok(EffectOutcome::Purged(n))
            } else {
                let (_, _, service, scratch) = memory.counts();
                memory.purge_entity(EntityId(p.word));
                let (_, _, after_service, after_scratch) = memory.counts();
                Ok(EffectOutcome::Purged(
                    service + scratch - after_service - after_scratch,
                ))
            }
        }
        EffectorKind::Upastha => {
            if constrained {
                return Err(EffectError::Constrained);
            }
            let child = port.spawn(p.entity, p.word)?;
            Ok(EffectOutcome::Spawned(child))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{dispatch_approved, EffectError, EffectOutcome, KarmendriyaPort};
    use crate::memory::{InMemoryJournal, SmrtiStore};
    use crate::samkalpa::{submit_to_gate, IntentProposal, SamkalpaOutcome};
    use aios_contracts::{
        CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EffectorKind,
        EntityId, EpistemicSource, RiskLevel, Vritti,
    };

    struct MockPort {
        spoken: u32,
        routed: u32,
        spawned: u32,
    }

    impl KarmendriyaPort for MockPort {
        fn speak(
            &mut self,
            _: EntityId,
            _: CadenceBand,
            _: u64,
            _: u64,
        ) -> Result<(), EffectError> {
            self.spoken += 1;
            Ok(())
        }
        fn route(
            &mut self,
            _: EntityId,
            _: CadenceBand,
            _: u64,
            _: u64,
        ) -> Result<(), EffectError> {
            self.routed += 1;
            Ok(())
        }
        fn spawn(&mut self, _: EntityId, hint: u64) -> Result<EntityId, EffectError> {
            self.spawned += 1;
            Ok(EntityId(hint))
        }
    }

    struct FixedGate(DiscernmentVerdict);
    impl DiscernmentGate for FixedGate {
        fn discern(&self, _req: &DiscernmentRequest) -> DiscernmentVerdict {
            self.0
        }
    }

    fn prop(effector: EffectorKind, word: u64) -> IntentProposal {
        IntentProposal {
            entity: EntityId::CORE,
            effector,
            band: CadenceBand::Intelligence,
            vritti: Vritti::Pramana,
            source: EpistemicSource::Pratyaksha,
            risk_override: Some(RiskLevel::BoundedWrite),
            cost: 1,
            trace_id: 77,
            word,
        }
    }

    #[test]
    fn dispatcher_runs_all_five_karmendriyas_and_blocks_constrained_mutations() {
        let mut mem = SmrtiStore::new();
        let mut journal = InMemoryJournal::<4>::new();
        let mut port = MockPort {
            spoken: 0,
            routed: 0,
            spawned: 0,
        };
        let approve = FixedGate(DiscernmentVerdict::Approve);
        let constrain = FixedGate(DiscernmentVerdict::Constrain);

        let cleared = |gate: &FixedGate, p| match submit_to_gate(gate, p) {
            SamkalpaOutcome::Cleared(a) => a,
            _ => panic!("expected cleared"),
        };

        assert_eq!(
            dispatch_approved(
                cleared(&approve, prop(EffectorKind::Vak, 1)),
                &mut mem,
                &mut port,
                1,
                1,
                b"",
                None
            ),
            Ok(EffectOutcome::Spoken)
        );
        assert_eq!(
            dispatch_approved(
                cleared(&constrain, prop(EffectorKind::Vak, 1)),
                &mut mem,
                &mut port,
                1,
                1,
                b"",
                None
            ),
            Ok(EffectOutcome::ConstrainedPreview)
        );
        assert_eq!(
            dispatch_approved(
                cleared(&constrain, prop(EffectorKind::Pani, 1)),
                &mut mem,
                &mut port,
                1,
                1,
                b"nope",
                None
            ),
            Err(EffectError::Constrained)
        );
        assert_eq!(
            dispatch_approved(
                cleared(&approve, prop(EffectorKind::Pani, 1)),
                &mut mem,
                &mut port,
                1,
                2,
                b"saved",
                Some(&mut journal)
            ),
            Ok(EffectOutcome::Stored)
        );
        assert_eq!(mem.read_user_durable(77).unwrap().0, b"saved");
        assert_eq!(journal.len(), 1);
        assert_eq!(
            dispatch_approved(
                cleared(&approve, prop(EffectorKind::Pada, 1)),
                &mut mem,
                &mut port,
                1,
                3,
                b"",
                None
            ),
            Ok(EffectOutcome::Routed)
        );
        mem.write_scratch(10, EntityId::CORE, 1, 3, Vritti::Vikalpa, b"tmp")
            .unwrap();
        assert_eq!(
            dispatch_approved(
                cleared(&approve, prop(EffectorKind::Payu, 0)),
                &mut mem,
                &mut port,
                1,
                4,
                b"",
                None
            ),
            Ok(EffectOutcome::Purged(1))
        );
        assert_eq!(
            dispatch_approved(
                cleared(&approve, prop(EffectorKind::Upastha, 500)),
                &mut mem,
                &mut port,
                1,
                5,
                b"",
                None
            ),
            Ok(EffectOutcome::Spawned(EntityId(500)))
        );
        assert_eq!((port.spoken, port.routed, port.spawned), (1, 1, 1));
    }
}
