//! Functional *Karmendriya* effector dispatcher for L3 `Manomaya`.
//!
//! Only a type-sealed [`ApprovedIntent`] (minted by live L2 `DiscernmentGate`)
//! can enter the private dispatcher. L3 never holds `Kernel` or `CallerContext`
//! directly; outward effects cross the pure [`KarmendriyaPort`] seam implemented
//! by `runtime` over L2 `Vijñānamaya`.

use crate::{EffectScope, IntentProposal};
use aios_contracts::{CadenceBand, DiscernmentVerdict, EffectorKind, EntityId};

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
    /// Deliberation without an executable scoped grant.
    Unscoped,
    /// Already settled, retired or cancelled before issue.
    Cancelled,
    /// The exact approved input differs in length or content.
    PayloadMismatch,
    /// The current gate requires a fresh decision later.
    Deferred,
    /// Live permission or target incarnation no longer matches.
    Vetoed,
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
    /// Verify the exact target, both live generations and permissions, then
    /// rerun L2 discernment for the immutable request. Legacy ports fail closed.
    fn recheck(&self, _proposal: &IntentProposal, _scope: &EffectScope) -> DiscernmentVerdict {
        DiscernmentVerdict::Veto
    }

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
/// - `Pāyu` purges only the specified incarnation. A zero word means own scratch.
pub(crate) fn dispatch_approved<P: KarmendriyaPort>(
    approved: ApprovedIntent,
    memory: &mut SmrtiStore,
    port: &mut P,
    generation: u64,
    tick: u64,
    payload: &[u8],
    journal: Option<&mut dyn MemoryJournal>,
) -> Result<EffectOutcome, EffectError> {
    let p = approved.proposal();
    let scope = approved.scope().ok_or(EffectError::Unscoped)?;
    // The second decision can tighten the first, never relax it.
    let constrained = match port.recheck(p, scope) {
        DiscernmentVerdict::Veto => return Err(EffectError::Vetoed),
        DiscernmentVerdict::Defer => return Err(EffectError::Deferred),
        DiscernmentVerdict::Constrain => true,
        DiscernmentVerdict::Approve => approved.is_constrained(),
    };
    if constrained {
        return if p.effector == EffectorKind::Vak {
            Ok(EffectOutcome::ConstrainedPreview)
        } else {
            Err(EffectError::Constrained)
        };
    }
    match p.effector {
        EffectorKind::Vak => {
            port.speak(p.entity, p.band, p.trace_id, p.word)?;
            Ok(EffectOutcome::Spoken)
        }
        EffectorKind::Pani => {
            memory
                .write_user_durable(
                    p.trace_id, p.entity, generation, tick, p.vritti, payload, journal,
                )
                .map_err(EffectError::Memory)?;
            Ok(EffectOutcome::Stored)
        }
        EffectorKind::Pada => {
            port.route(p.entity, p.band, p.trace_id, p.word)?;
            Ok(EffectOutcome::Routed)
        }
        EffectorKind::Payu => Ok(EffectOutcome::Purged(memory.purge_scoped(
            scope.target,
            scope.target_generation,
            p.word != 0,
        ))),
        EffectorKind::Upastha => {
            let child = port.spawn(p.entity, p.word)?;
            Ok(EffectOutcome::Spawned(child))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EffectError, EffectOutcome, KarmendriyaPort};
    use crate::memory::InMemoryJournal;
    use crate::samkalpa::{submit_to_gate, IntentProposal, SamkalpaOutcome};
    use crate::{ApprovedIntent, EffectScope, ManasEngine};
    use aios_contracts::{
        CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EffectorKind,
        EntityId, EpistemicSource, RiskLevel, Vritti,
    };

    #[derive(Default)]
    struct MockPort {
        live: Option<EffectScope>,
        verdict: Option<DiscernmentVerdict>,
        spoken: u32,
        routed: u32,
        spawned: u32,
    }

    impl KarmendriyaPort for MockPort {
        fn recheck(&self, _: &IntentProposal, scope: &EffectScope) -> DiscernmentVerdict {
            if self.live.is_some_and(|live| live != *scope) {
                return DiscernmentVerdict::Veto;
            }
            self.verdict.unwrap_or(DiscernmentVerdict::Approve)
        }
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

    const LOCAL: EffectScope = EffectScope {
        subject_generation: 1,
        target: EntityId::CORE,
        target_generation: 1,
        expires_at: 10,
    };

    fn cleared(decision: SamkalpaOutcome) -> ApprovedIntent {
        let SamkalpaOutcome::Cleared(approved) = decision else {
            panic!("expected clearance");
        };
        approved
    }

    #[test]
    fn dispatcher_runs_all_five_karmendriyas_and_blocks_constrained_mutations() {
        use DiscernmentVerdict::{Approve, Constrain};
        let mut mind = ManasEngine::new();
        let mut journal = InMemoryJournal::<4>::new();
        let mut port = MockPort::default();
        let mut trace_id = 73;
        let mut run = |mind: &mut ManasEngine, verdict, kind, word, bytes: &[u8]| {
            trace_id += 1;
            let p = IntentProposal {
                trace_id,
                ..prop(kind, word)
            };
            let scope = match kind {
                EffectorKind::Upastha => EffectScope {
                    target: EntityId(word),
                    ..LOCAL
                },
                _ => LOCAL,
            };
            let token = cleared(mind.propose_scoped(&FixedGate(verdict), 1, p, scope, bytes));
            mind.execute_approved(token, &mut port, 1, 1, bytes, Some(&mut journal))
        };
        assert_eq!(
            run(&mut mind, Approve, EffectorKind::Vak, 1, &[]),
            Ok(EffectOutcome::Spoken)
        );
        assert_eq!(
            run(&mut mind, Constrain, EffectorKind::Vak, 1, &[]),
            Ok(EffectOutcome::ConstrainedPreview)
        );
        assert_eq!(
            run(&mut mind, Constrain, EffectorKind::Pani, 1, b"nope"),
            Err(EffectError::Constrained)
        );
        assert_eq!(
            run(&mut mind, Approve, EffectorKind::Pani, 1, b"saved"),
            Ok(EffectOutcome::Stored)
        );
        assert_eq!(mind.memory().read_user_durable(77).unwrap().0, b"saved");
        mind.step(false, false);
        assert_eq!(
            run(&mut mind, Approve, EffectorKind::Pada, 1, &[]),
            Ok(EffectOutcome::Routed)
        );
        for (key, owner, generation) in [
            (10, EntityId::CORE, 1),
            (11, EntityId::SAMPLE, 1),
            (12, EntityId::CORE, 2),
        ] {
            mind.memory_mut()
                .write_scratch(key, owner, generation, 1, Vritti::Vikalpa, b"tmp")
                .unwrap();
        }
        assert_eq!(
            run(&mut mind, Approve, EffectorKind::Payu, 0, &[]),
            Ok(EffectOutcome::Purged(1))
        );
        assert_eq!(mind.memory().counts().3, 2);
        assert_eq!(
            run(&mut mind, Approve, EffectorKind::Upastha, 500, &[]),
            Ok(EffectOutcome::Spawned(EntityId(500)))
        );
        assert_eq!(journal.len(), 1);
        assert_eq!((port.spoken, port.routed, port.spawned), (1, 1, 1));
    }

    #[test]
    fn all_effects_recheck_live_verdict_and_cannot_upgrade_preview() {
        use DiscernmentVerdict::{Approve, Constrain, Defer, Veto};
        for kind in [
            EffectorKind::Vak,
            EffectorKind::Pani,
            EffectorKind::Pada,
            EffectorKind::Payu,
            EffectorKind::Upastha,
        ] {
            for (initial, current) in [
                (Approve, Veto),
                (Approve, Defer),
                (Approve, Constrain),
                (Constrain, Approve),
            ] {
                let mut mind = ManasEngine::new();
                mind.memory_mut()
                    .write_scratch(1, EntityId::CORE, 1, 1, Vritti::Pramana, b"kept")
                    .unwrap();
                let before = mind.memory().counts();
                let mut journal = InMemoryJournal::<2>::new();
                let mut port = MockPort {
                    verdict: Some(current),
                    ..Default::default()
                };
                let mut scope = LOCAL;
                if kind == EffectorKind::Upastha {
                    scope.target = EntityId(500);
                }
                let p = prop(kind, scope.target.0);
                let token = cleared(mind.propose_scoped(&FixedGate(initial), 1, p, scope, &[]));
                let expected = match current {
                    Veto => Err(EffectError::Vetoed),
                    Defer => Err(EffectError::Deferred),
                    _ if kind == EffectorKind::Vak => Ok(EffectOutcome::ConstrainedPreview),
                    _ => Err(EffectError::Constrained),
                };
                assert_eq!(
                    mind.execute_approved(token, &mut port, 1, 2, &[], Some(&mut journal)),
                    expected
                );
                assert_eq!(mind.memory().counts(), before);
                assert_eq!(journal.len(), 0);
                assert_eq!((port.spoken, port.routed, port.spawned), (0, 0, 0));
                assert_eq!(
                    mind.propose_scoped(&FixedGate(Approve), 2, p, scope, &[]),
                    SamkalpaOutcome::Vetoed
                );
            }
        }
    }

    #[test]
    fn word_only_speech_rejects_an_unused_attachment() {
        let mut mind = ManasEngine::new();
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let p = prop(EffectorKind::Vak, 5);
        assert_eq!(
            mind.propose_scoped(&gate, 1, p, LOCAL, b"ignored"),
            SamkalpaOutcome::Vetoed
        );
        let _approved = cleared(mind.propose_scoped(&gate, 1, p, LOCAL, &[]));
    }

    #[test]
    fn mutation_requires_exact_input_and_current_subject_and_target() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let p = prop(EffectorKind::Pani, 0);
        for changed in [&b"saveD"[..], b"save", b"saved!"] {
            let mut mind = ManasEngine::new();
            let mut port = MockPort::default();
            let token = cleared(mind.propose_scoped(&gate, 1, p, LOCAL, b"saved"));
            assert_eq!(
                mind.execute_approved(token, &mut port, 1, 2, changed, None),
                Err(EffectError::PayloadMismatch)
            );
            assert_eq!(mind.memory().counts().1, 0);
            assert_eq!(
                mind.propose_scoped(&gate, 2, p, LOCAL, changed),
                SamkalpaOutcome::Vetoed
            );
        }
        for live in [
            EffectScope {
                target: EntityId::SAMPLE,
                ..LOCAL
            },
            EffectScope {
                target_generation: 2,
                ..LOCAL
            },
            EffectScope {
                subject_generation: 2,
                ..LOCAL
            },
        ] {
            let mut mind = ManasEngine::new();
            let mut port = MockPort {
                live: Some(live),
                ..Default::default()
            };
            let token =
                cleared(mind.propose_scoped(&gate, 1, prop(EffectorKind::Vak, 0), LOCAL, &[]));
            assert_eq!(
                mind.execute_approved(token, &mut port, 1, 2, &[], None),
                Err(EffectError::Vetoed)
            );
            assert_eq!(port.spoken, 0);
        }
    }

    #[test]
    fn cancelled_expired_or_duplicate_work_settles_without_an_effect() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let mut port = MockPort::default();
        let p = prop(EffectorKind::Vak, 1);
        for cancel in [false, true] {
            let mut mind = ManasEngine::new();
            let token = cleared(mind.propose_scoped(&gate, 1, p, LOCAL, &[]));
            for duplicate in [
                p,
                IntentProposal { cost: 2, ..p },
                IntentProposal {
                    effector: EffectorKind::Pada,
                    ..p
                },
                IntentProposal { word: 7, ..p },
            ] {
                assert_eq!(
                    mind.propose_scoped(&gate, 1, duplicate, LOCAL, &[]),
                    SamkalpaOutcome::Vetoed
                );
            }
            let next = IntentProposal { trace_id: 78, ..p };
            assert_eq!(
                mind.propose_scoped(&gate, 2, next, LOCAL, &[]),
                SamkalpaOutcome::Deferred
            );
            let (tick, expected) = if cancel {
                assert!(!mind.cancel_approval(p.entity, 2, p.trace_id));
                assert!(mind.cancel_approval(p.entity, 1, p.trace_id));
                assert!(!mind.cancel_approval(p.entity, 1, p.trace_id));
                (2, EffectError::Cancelled)
            } else {
                assert_eq!(mind.expire_approvals(9), 0);
                assert_eq!(mind.expire_approvals(10), 1);
                assert_eq!(mind.expire_approvals(11), 0);
                (10, EffectError::Expired)
            };
            assert_eq!(
                mind.execute_approved(token, &mut port, 1, tick, &[], None),
                Err(expected)
            );
            let extended = EffectScope {
                expires_at: 20,
                ..LOCAL
            };
            assert_eq!(
                mind.propose_scoped(&gate, tick, p, extended, &[]),
                SamkalpaOutcome::Vetoed
            );
            let fresh = cleared(mind.propose_scoped(&gate, tick, next, extended, &[]));
            assert_eq!(mind.cancel_pending(p.entity), 1);
            assert_eq!(
                mind.execute_approved(fresh, &mut port, 1, tick, &[], None),
                Err(EffectError::Cancelled)
            );
        }
        assert_eq!(port.spoken, 0);
    }

    #[test]
    fn identical_first_approvals_are_owned_by_their_issuing_engines() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let p = prop(EffectorKind::Vak, 0);
        let mut first = ManasEngine::new();
        let mut second = ManasEngine::new();
        let mut port = MockPort::default();
        let foreign = cleared(first.propose_scoped(&gate, 1, p, LOCAL, &[]));
        let own = cleared(second.propose_scoped(&gate, 1, p, LOCAL, &[]));
        assert_eq!(
            second.execute_approved(foreign, &mut port, 1, 1, &[], None),
            Err(EffectError::Cancelled)
        );
        assert_eq!(port.spoken, 0);
        assert!(first.cancel_approval(p.entity, 1, p.trace_id));
        assert_eq!(
            second.execute_approved(own, &mut port, 1, 1, &[], None),
            Ok(EffectOutcome::Spoken)
        );
        assert_eq!(port.spoken, 1);
        assert!(!second.cancel_approval(p.entity, 1, p.trace_id));
        assert_eq!(
            second.propose_scoped(&gate, 1, p, LOCAL, &[]),
            SamkalpaOutcome::Vetoed
        );
    }

    #[test]
    fn retired_ticket_cannot_consume_identical_work_after_recreation() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let p = prop(EffectorKind::Vak, 0);
        let mut port = MockPort::default();
        let retired = {
            let mut previous = ManasEngine::new();
            cleared(previous.propose_scoped(&gate, 1, p, LOCAL, &[]))
        };
        let mut current = ManasEngine::new();
        let own = cleared(current.propose_scoped(&gate, 1, p, LOCAL, &[]));
        assert_eq!(
            current.execute_approved(retired, &mut port, 1, 1, &[], None),
            Err(EffectError::Cancelled)
        );
        assert_eq!(port.spoken, 0);
        assert_eq!(
            current.execute_approved(own, &mut port, 1, 1, &[], None),
            Ok(EffectOutcome::Spoken)
        );
        assert_eq!(port.spoken, 1);
    }

    #[test]
    fn recycled_subject_or_distinct_engine_cannot_redeem_or_cancel_another_approval() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let p = prop(EffectorKind::Vak, 0);
        let mut mind = ManasEngine::new();
        let mut port = MockPort::default();
        let old = cleared(mind.propose_scoped(&gate, 1, p, LOCAL, &[]));
        mind.forget_entity(p.entity);
        let fresh = EffectScope {
            subject_generation: 2,
            target_generation: 2,
            ..LOCAL
        };
        let replacement = cleared(mind.propose_scoped(&gate, 2, p, fresh, &[]));
        let other = cleared(ManasEngine::new().propose_scoped(&gate, 2, p, fresh, &[]));
        assert!(!mind.cancel_approval(p.entity, 1, p.trace_id));
        assert_eq!(
            mind.execute_approved(old, &mut port, 1, 2, &[], None),
            Err(EffectError::Cancelled)
        );
        assert_eq!(
            mind.execute_approved(other, &mut port, 2, 2, &[], None),
            Err(EffectError::Cancelled)
        );
        assert_eq!(
            mind.execute_approved(replacement, &mut port, 2, 2, &[], None),
            Ok(EffectOutcome::Spoken)
        );
        assert_eq!(
            mind.propose_scoped(&gate, 2, p, fresh, &[]),
            SamkalpaOutcome::Vetoed
        );
        assert_eq!(
            mind.propose_scoped(&gate, 2, p, LOCAL, &[]),
            SamkalpaOutcome::Vetoed
        );
        assert_eq!(port.spoken, 1);
    }

    #[test]
    fn missing_scope_and_invalid_metadata_cannot_issue() {
        let gate = FixedGate(DiscernmentVerdict::Approve);
        let mut port = MockPort::default();
        let mut mind = ManasEngine::new();
        let p = prop(EffectorKind::Pani, 1);
        let unscoped = cleared(submit_to_gate(&gate, p));
        assert_eq!(
            mind.execute_approved(unscoped, &mut port, 1, 1, &[], None),
            Err(EffectError::Unscoped)
        );
        for s in [
            EffectScope {
                target: EntityId::SAMPLE,
                ..LOCAL
            },
            EffectScope {
                expires_at: 1,
                ..LOCAL
            },
            EffectScope {
                subject_generation: 0,
                ..LOCAL
            },
            EffectScope {
                target_generation: 0,
                ..LOCAL
            },
        ] {
            assert_eq!(
                mind.propose_scoped(&gate, 1, p, s, &[]),
                SamkalpaOutcome::Vetoed
            );
        }
        assert_eq!(
            mind.propose_scoped(&gate, 1, IntentProposal { cost: 0, ..p }, LOCAL, &[]),
            SamkalpaOutcome::Vetoed
        );
        assert_eq!(
            mind.propose_scoped(&gate, 1, p, LOCAL, &[0; 257]),
            SamkalpaOutcome::Vetoed
        );
        assert_eq!(p.as_request().risk, RiskLevel::Structural);
    }
}
