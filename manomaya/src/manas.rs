//! Lean L3 `Manomaya` conductor (`ManasEngine`).
//!
//! Coordinates Tri-Guṇa poise, 5+5 *Indriyas*, `11 + 1` *Ekāgratā* focus,
//! *Saṁkalpa–Vikalpa* over live L2 [`DiscernmentGate`], and 4-class *Smṛti*
//! memory — with zero heap, zero `unsafe`, zero panics, and zero `prove_*` bloat.

use aios_contracts::{CadenceBand, DiscernmentGate, EntityId, Guna, SensoryEvent, Vritti};

use crate::focus::{FocusEntry, FocusError, FocusTable};
use crate::guna::{GunaGovernor, GunaInputs};
use crate::indriya::{perceive, Percept};
use crate::memory::SmrtiStore;
use crate::samkalpa::{submit_to_gate, IntentProposal, SamkalpaOutcome};

/// Observation returned by one bounded [`ManasEngine::step`] pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ManasStepReport {
    /// Current operating *Guṇa* after this pulse.
    pub guna: Guna,
    /// Active focus item selected on this pulse, if any.
    pub focused: Option<FocusEntry>,
    /// Scratch slots zero-scrubbed when entering `Tamas` (*Nidrā*).
    pub scrubbed: usize,
}

/// Coordinating mind engine for L3 `Manomaya`.
pub struct ManasEngine {
    guna: GunaGovernor,
    focus: FocusTable,
    memory: SmrtiStore,
    viparyaya_drops: u32,
}

impl ManasEngine {
    /// Poised `Sattva` mind with empty focus and four-class *Smṛti* store.
    pub const fn new() -> Self {
        Self {
            guna: GunaGovernor::new(),
            focus: FocusTable::new(),
            memory: SmrtiStore::new(),
            viparyaya_drops: 0,
        }
    }

    /// Read-only view of the Tri-Guṇa governor.
    pub const fn guna(&self) -> &GunaGovernor {
        &self.guna
    }

    /// Read-only view of the `11 + 1` *Ekāgratā* focus table.
    pub const fn focus(&self) -> &FocusTable {
        &self.focus
    }

    /// Read-only view of the four-class *Smṛti* store.
    pub const fn memory(&self) -> &SmrtiStore {
        &self.memory
    }

    /// Mutable access to the four-class *Smṛti* store.
    pub fn memory_mut(&mut self) -> &mut SmrtiStore {
        &mut self.memory
    }

    /// Number of malformed/spoofed `Viparyaya` percepts dropped at ingress.
    pub const fn viparyaya_drops(&self) -> u32 {
        self.viparyaya_drops
    }

    /// True when the mind has relaxed into `Tamas` (*Nidrā*) with no pending focus.
    pub fn ready_for_stillness(&self) -> bool {
        self.guna.state() == Guna::Tamas
            && self.focus.normal_count() == 0
            && !self.focus.has_override()
    }

    /// Receives an external stimulus through its *Jñānendriya*, rejects `Viparyaya`,
    /// and registers valid percepts inside the `11 + 1` focus table.
    pub fn perceive_event(&mut self, event: &SensoryEvent) -> Result<Percept, FocusError> {
        let percept = perceive(event);
        if percept.vritti == Vritti::Viparyaya {
            self.viparyaya_drops = self.viparyaya_drops.saturating_add(1);
            return Ok(percept);
        }
        self.focus.acquire(FocusEntry {
            entity: percept.source_entity,
            band: percept.band,
            trace_id: percept.trace_id,
            tick: percept.tick,
            human_override: percept.human_override,
        })?;
        if percept.human_override {
            let _ = self.guna.observe(GunaInputs {
                active: true,
                under_pressure: false,
                human_override: true,
                reflex_fault: false,
            });
        }
        Ok(percept)
    }

    /// Submits a *Saṁkalpa* [`IntentProposal`] to live L2 `gate` (*Buddhi*).
    pub fn propose_and_discern<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        proposal: IntentProposal,
    ) -> SamkalpaOutcome {
        if self.focus.take_step().is_err() {
            // Bounded Rajas: step cap exhausted for this pulse.
            return SamkalpaOutcome::Deferred;
        }
        if !self.guna.allows_band(proposal.band) {
            return SamkalpaOutcome::Deferred;
        }
        submit_to_gate(gate, proposal)
    }

    /// Advances one bounded cycle pulse, updating Tri-Guṇa and scrubbing
    /// `ephemeral-scratch` cleanly whenever entering `Tamas` (*Nidrā*).
    pub fn step(&mut self, under_pressure: bool, reflex_fault: bool) -> ManasStepReport {
        self.focus.begin_pulse();
        let human_override = self.focus.has_override();
        let active = human_override || self.focus.normal_count() > 0;
        let prev = self.guna.state();
        let guna = self.guna.observe(GunaInputs {
            active,
            under_pressure,
            human_override,
            reflex_fault,
        });
        let focused = if active || reflex_fault {
            self.focus.pop_next()
        } else {
            None
        };
        let scrubbed = if guna == Guna::Tamas && (prev != Guna::Tamas || under_pressure) {
            self.memory.scrub_all_scratch()
        } else {
            0
        };
        ManasStepReport {
            guna,
            focused,
            scrubbed,
        }
    }

    /// Executes an L2-cleared [`crate::samkalpa::ApprovedIntent`] through the
    /// five *Karmendriyas* against this engine's internal *Smṛti* store.
    pub fn execute_approved<P: crate::effector::KarmendriyaPort>(
        &mut self,
        approved: crate::samkalpa::ApprovedIntent,
        port: &mut P,
        generation: u64,
        tick: u64,
        payload: &[u8],
        journal: Option<&mut dyn crate::memory::MemoryJournal>,
    ) -> Result<crate::effector::EffectOutcome, crate::effector::EffectError> {
        crate::effector::dispatch_approved(
            approved,
            &mut self.memory,
            port,
            generation,
            tick,
            payload,
            journal,
        )
    }

    /// Explicitly enters `Nidrā` (*Tamas*), zero-scrubbing all `ephemeral-scratch`.
    pub fn enter_nidra(&mut self) -> usize {
        self.memory.scrub_all_scratch()
    }

    /// Purges focus, scratch, and `service-state` for a quarantined/exited entity.
    pub fn forget_entity(&mut self, entity: EntityId) {
        self.focus.clear_entity(entity);
        self.memory.purge_entity(entity);
    }

    /// Convenience helper confirming `band` is allowed under current *Guṇa*.
    pub const fn allows_band(&self, band: CadenceBand) -> bool {
        self.guna.allows_band(band)
    }
}

impl Default for ManasEngine {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::ManasEngine;
    use crate::samkalpa::{IntentProposal, SamkalpaOutcome};
    use aios_contracts::{
        CadenceBand, EffectorKind, EntityId, EpistemicSource, Guna, RiskLevel, SensoryChannel,
        SensoryEvent, Vritti,
    };
    use aios_kernel::Kernel;
    use aios_vijnanamaya::kala::StepClock;
    use aios_vijnanamaya::BuddhiEngine;

    #[test]
    fn full_l1_l2_l3_union_perceives_discerns_executes_and_rests() {
        // L1 Anandamaya (Hiranyagarbha)
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();

        // L2 Vijnanamaya (Buddhi / DiscernmentGate + Pratibha + Ojas)
        let mut buddhi = BuddhiEngine::new(authority);
        let (_, cap_core) = buddhi.admit(&mut kernel, EntityId::CORE, 16).unwrap();
        let _ = buddhi.admit(&mut kernel, EntityId::SAMPLE, 16).unwrap();

        // L3 Manomaya (Manas: Tri-Guna + Indriyas + Vritti + Focus + 4-class Smrti)
        let mut manas = ManasEngine::new();
        manas
            .memory_mut()
            .write_scratch(1, EntityId::CORE, 1, 1, Vritti::Vikalpa, b"working")
            .unwrap();

        // 1. Spoofed Agama on Srotra is rejected as Viparyaya.
        let spoof = SensoryEvent {
            channel: SensoryChannel::Srotra,
            source_entity: EntityId::SAMPLE,
            band: CadenceBand::Vital,
            trace_id: 1,
            word: 9,
            tick: 1,
            epistemic: EpistemicSource::Agama,
            well_formed: true,
        };
        assert_eq!(
            manas.perceive_event(&spoof).unwrap().vritti,
            Vritti::Viparyaya
        );
        assert_eq!(manas.viparyaya_drops(), 1);

        // 2. Trusted Tvak human override wakes and clears through LIVE L2 BuddhiEngine::discern.
        let human = SensoryEvent {
            channel: SensoryChannel::Tvak,
            source_entity: EntityId::CORE,
            band: CadenceBand::Background,
            trace_id: 2,
            word: 42,
            tick: 2,
            epistemic: EpistemicSource::Agama,
            well_formed: true,
        };
        let percept = manas.perceive_event(&human).unwrap();
        assert!(percept.human_override);
        assert_eq!(percept.band, CadenceBand::Reflex);
        let step = manas.step(false, false);
        assert_eq!(step.focused.unwrap().trace_id, 2);

        let proposal = IntentProposal {
            entity: EntityId::CORE,
            effector: EffectorKind::Vak,
            band: percept.band,
            vritti: percept.vritti,
            source: percept.epistemic,
            risk_override: Some(RiskLevel::ReadOnly),
            cost: 1,
            trace_id: percept.trace_id,
            word: percept.word,
        };
        let cleared = match manas.propose_and_discern(&buddhi, proposal) {
            SamkalpaOutcome::Cleared(approved) => approved,
            other => panic!("expected cleared intent, got {:?}", other),
        };

        // 3. Approved intent executes via L2 Ojas-gated send over L1 isolated rings.
        buddhi
            .spanda_send(
                &mut kernel,
                aios_contracts::IpcMessage {
                    capability: cap_core,
                    from: cleared.proposal().entity,
                    to: EntityId::SAMPLE,
                    op: aios_contracts::IpcOp::Ping,
                    flow: aios_contracts::FlowMeta::new(
                        cleared.proposal().band,
                        cleared.proposal().trace_id,
                        cleared.proposal().entity,
                    ),
                    stream: None,
                    word: cleared.proposal().word,
                },
                core::num::NonZeroU32::MIN,
            )
            .unwrap();
        let sig = buddhi.spanda_recv(&mut kernel, EntityId::SAMPLE).unwrap();
        assert_eq!(sig.word, 42);

        // 4. Unverified mutation is deferred by LIVE L2 BuddhiEngine.
        let unverified = IntentProposal {
            entity: EntityId::CORE,
            effector: EffectorKind::Pani,
            band: CadenceBand::Intelligence,
            vritti: Vritti::Vikalpa,
            source: EpistemicSource::Unverified,
            risk_override: Some(RiskLevel::BoundedWrite),
            cost: 1,
            trace_id: 3,
            word: 99,
        };
        assert_eq!(
            manas.propose_and_discern(&buddhi, unverified),
            SamkalpaOutcome::Deferred
        );

        // 5. Quiet pulses relax L3 into Tamas (zero-scrubbing scratch) and L2 into stillness.
        let mut clock = StepClock::new(2);
        let mut l2_slept = 0u32;
        let mut scrubbed_total = 0usize;
        for _ in 0..crate::guna::TAMAS_QUIET_THRESHOLD {
            clock.advance();
            let _ = buddhi.record_heartbeat(EntityId::CORE, &clock);
            let _ = buddhi.record_heartbeat(EntityId::SAMPLE, &clock);
            let r3 = manas.step(false, false);
            scrubbed_total += r3.scrubbed;
            let _ = buddhi
                .self_heal_cycle(&mut kernel, &clock, || l2_slept += 1)
                .unwrap();
        }
        assert_eq!(manas.guna().state(), Guna::Tamas);
        assert!(manas.ready_for_stillness());
        assert_eq!(scrubbed_total, 1);
        assert_eq!(manas.memory().counts().3, 0);
        assert!(buddhi.is_still_and_clear());
        assert!(l2_slept >= 1);
    }
}
