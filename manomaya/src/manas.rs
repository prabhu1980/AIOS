//! Lean L3 `Manomaya` conductor (`ManasEngine`).
//!
//! Coordinates Tri-Guṇa poise, 5+5 *Indriyas*, `11 + 1` *Ekāgratā* focus,
//! *Saṁkalpa–Vikalpa* over live L2 [`DiscernmentGate`], and 4-class *Smṛti*
//! memory — with zero heap, zero `unsafe`, zero panics, and zero `prove_*` bloat.

use aios_contracts::{CadenceBand, DiscernmentGate, EntityId, Guna, SensoryEvent, Vritti};

use crate::approval::{Approvals, EffectScope, Reservation};
use crate::focus::{FocusEntry, FocusError, FocusTable, NORMAL_FOCUS_SLOTS};
use crate::guna::{GunaGovernor, GunaInputs};
use crate::indriya::{perceive, Percept};
use crate::memory::SmrtiStore;
use crate::samkalpa::{submit_to_gate, IntentProposal, SamkalpaOutcome};

/// Consecutive `Viparyaya` strikes before an entity is suppressed at L3 (*Vairāgya*).
pub const VIPARYAYA_STRIKE_LIMIT: u8 = 3;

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
    current: Option<Percept>,
    approvals: Approvals,
    memory: SmrtiStore,
    strikes: [Option<(EntityId, u8)>; NORMAL_FOCUS_SLOTS],
    viparyaya_drops: u32,
}

impl ManasEngine {
    /// Poised `Sattva` mind with empty focus and four-class *Smṛti* store.
    pub const fn new() -> Self {
        Self {
            guna: GunaGovernor::new(),
            focus: FocusTable::new(),
            current: None,
            approvals: Approvals::new(),
            memory: SmrtiStore::new(),
            strikes: [None; NORMAL_FOCUS_SLOTS],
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

    /// Number of recorded `Viparyaya` strikes for `entity` (`0..=VIPARYAYA_STRIKE_LIMIT`).
    pub fn viparyaya_strikes(&self, entity: EntityId) -> u8 {
        for (e, count) in self.strikes.iter().flatten() {
            if *e == entity {
                return *count;
            }
        }
        0
    }

    /// True once `entity` reaches [`VIPARYAYA_STRIKE_LIMIT`], suppressing its
    /// non-override focus and proposals until L2 clears it via [`Self::forget_entity`].
    pub fn is_afflicted(&self, entity: EntityId) -> bool {
        self.viparyaya_strikes(entity) >= VIPARYAYA_STRIKE_LIMIT
    }

    /// Records one `Viparyaya` strike for `entity`. Returns `true` when afflicted
    /// (and immediately purges any stale queued focus items owned by `entity`).
    pub fn record_viparyaya(&mut self, entity: EntityId) -> bool {
        self.viparyaya_drops = self.viparyaya_drops.saturating_add(1);
        for (e, count) in self.strikes.iter_mut().flatten() {
            if *e == entity {
                *count = count.saturating_add(1).min(VIPARYAYA_STRIKE_LIMIT);
                if *count >= VIPARYAYA_STRIKE_LIMIT {
                    self.approvals.cancel_subject(entity);
                    self.focus.clear_entity(entity);
                    return true;
                }
                return false;
            }
        }
        if let Some(slot) = self.strikes.iter().position(Option::is_none) {
            self.strikes[slot] = Some((entity, 1));
            return false;
        }
        // Evict the lowest non-afflicted slot so active containment is never lost.
        let mut evict: Option<(usize, u8)> = None;
        for (idx, entry) in self.strikes.iter().enumerate() {
            if let Some((_, count)) = entry {
                if *count < VIPARYAYA_STRIKE_LIMIT && evict.is_none_or(|(_, best)| *count < best) {
                    evict = Some((idx, *count));
                }
            }
        }
        if let Some((idx, _)) = evict {
            self.strikes[idx] = Some((entity, 1));
        }
        false
    }

    /// True when the mind has relaxed into `Tamas` (*Nidrā*) with no pending focus.
    pub fn ready_for_stillness(&self) -> bool {
        self.guna.state() == Guna::Tamas
            && self.focus.normal_count() == 0
            && !self.focus.has_override()
    }

    /// Receives an external stimulus through its *Jñānendriya*, rejects `Viparyaya`
    /// with per-entity strike containment, and registers valid percepts inside
    /// the `11 + 1` focus table.
    pub fn perceive_event(&mut self, event: &SensoryEvent) -> Result<Percept, FocusError> {
        self.perceive_event_at(event, event.tick)
    }

    /// Single-generation inputs. The trusted runtime provides the sample time.
    pub fn perceive_event_at(
        &mut self,
        event: &SensoryEvent,
        now: u64,
    ) -> Result<Percept, FocusError> {
        self.perceive_witnessed(event, 1, 1, now)
    }

    /// The runtime supplies the observed and currently admitted source generations.
    /// Reject retired and expired events before they can supersede a human override.
    pub fn perceive_witnessed(
        &mut self,
        event: &SensoryEvent,
        observed_generation: u64,
        live_generation: u64,
        now: u64,
    ) -> Result<Percept, FocusError> {
        if observed_generation == 0
            || live_generation != observed_generation
            || event.tick > now
            || now - event.tick > crate::MAX_SMRTI_AGE_TICKS
        {
            return Err(FocusError::Stale);
        }
        let mut percept = perceive(event);
        percept.generation = observed_generation;
        if percept.vritti == Vritti::Viparyaya {
            let _ = self.record_viparyaya(event.source_entity);
            return Ok(percept);
        }
        // Afflicted entities cannot flood focus until cleared by L2 forget_entity.
        // Direct Tvak human override always bypasses suppression.
        if !percept.human_override && self.is_afflicted(percept.source_entity) {
            return Err(FocusError::Afflicted);
        }
        self.focus.acquire(FocusEntry {
            evidence: Some(percept),
            entity: percept.source_entity,
            band: percept.band,
            trace_id: percept.trace_id,
            tick: percept.tick,
            human_override: percept.human_override,
        })?;
        if percept.human_override {
            self.current = None;
            self.guna.wake();
        }
        Ok(percept)
    }

    /// Bind one external effect to selected evidence, endpoint generations and exact bytes.
    pub fn propose_scoped_from<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        percept: &Percept,
        now: u64,
        proposal: IntentProposal,
        scope: EffectScope,
        payload: &[u8],
    ) -> SamkalpaOutcome {
        self.decide(gate, Some(percept), now, proposal, scope, payload)
    }

    /// Trusted internal proposal. External stimuli require `propose_scoped_from`.
    pub fn propose_scoped<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        now: u64,
        proposal: IntentProposal,
        scope: EffectScope,
        payload: &[u8],
    ) -> SamkalpaOutcome {
        self.decide(gate, None, now, proposal, scope, payload)
    }

    fn decide<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        evidence: Option<&Percept>,
        now: u64,
        proposal: IntentProposal,
        scope: EffectScope,
        payload: &[u8],
    ) -> SamkalpaOutcome {
        let slot = match self.approvals.prepare(&proposal, scope, now, payload) {
            Reservation::Ready(slot) => slot,
            Reservation::Defer => return SamkalpaOutcome::Deferred,
            Reservation::Veto => return SamkalpaOutcome::Vetoed,
        };
        let mut decision = match evidence {
            Some(percept) => {
                self.propose_from(gate, percept, scope.subject_generation, now, proposal)
            }
            None => self.propose_and_discern(gate, proposal),
        };
        if let SamkalpaOutcome::Cleared(approval) = &mut decision {
            if !self.approvals.bind(slot, approval, scope, now, payload) {
                return SamkalpaOutcome::Vetoed;
            }
        }
        decision
    }

    /// Cancel exactly one outstanding decision. New generations have independent traces.
    pub fn cancel_approval(&mut self, entity: EntityId, generation: u64, trace_id: u64) -> bool {
        self.approvals.cancel(entity, generation, trace_id)
    }

    /// Release abandoned approvals on a trusted elapsed tick.
    pub fn expire_approvals(&mut self, now: u64) -> usize {
        self.approvals.expire(now)
    }

    /// Deliberation only. An unscoped decision is never executable.
    /// Submit one decision tied to the selected event. Check the live generation
    /// and age again because the focus queue may have waited for many pulses.
    pub fn propose_from<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        percept: &Percept,
        live_generation: u64,
        now: u64,
        proposal: IntentProposal,
    ) -> SamkalpaOutcome {
        if self.current.as_ref() != Some(percept)
            || percept.generation != live_generation
            || now < percept.tick
            || now - percept.tick > crate::MAX_SMRTI_AGE_TICKS
            || proposal.entity != percept.source_entity
            || proposal.band != percept.band
            || proposal.source != percept.epistemic
            || proposal.vritti != percept.vritti
            || proposal.trace_id != percept.trace_id
            || proposal.word != percept.word
        {
            return SamkalpaOutcome::Vetoed;
        }
        match self.propose_and_discern(gate, proposal) {
            SamkalpaOutcome::Cleared(mut approved) => {
                self.current = None;
                approved.bind_evidence(percept);
                SamkalpaOutcome::Cleared(approved)
            }
            other => other,
        }
    }

    /// Internal deliberation only. Use a scoped proposal for executable effects.
    pub fn propose_and_discern<G: DiscernmentGate>(
        &mut self,
        gate: &G,
        proposal: IntentProposal,
    ) -> SamkalpaOutcome {
        let is_human_agama = proposal.vritti == Vritti::Pramana
            && proposal.source == aios_contracts::EpistemicSource::Agama
            && self.current.is_some_and(|p| {
                p.human_override
                    && p.source_entity == proposal.entity
                    && p.trace_id == proposal.trace_id
                    && p.word == proposal.word
            });
        if !is_human_agama && self.is_afflicted(proposal.entity) {
            return SamkalpaOutcome::Vetoed;
        }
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
            self.focus.pop_allowed(|band| self.guna.allows_band(band))
        } else {
            None
        };
        self.current = focused.and_then(|entry| entry.evidence);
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
        self.approvals
            .consume(&approved, generation, tick, payload)?;
        if !self.guna.allows_band(approved.proposal().band) {
            return Err(crate::EffectError::Deferred);
        }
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

    /// Cancel queued items and unissued decisions for one source.
    /// The current selection is no longer pending. Memory and strikes survive.
    pub fn cancel_pending(&mut self, entity: EntityId) -> usize {
        self.focus.cancel_pending(entity) + self.approvals.cancel_subject(entity)
    }

    /// Purges focus, scratch, `service-state`, and *Viparyaya* strikes for a
    /// quarantined/exited entity.
    pub fn forget_entity(&mut self, entity: EntityId) {
        if self.current.is_some_and(|p| p.source_entity == entity) {
            self.current = None;
        }
        self.approvals.forget(entity);
        self.focus.clear_entity(entity);
        self.memory.purge_entity(entity);
        for slot in self.strikes.iter_mut() {
            if slot.is_some_and(|(e, _)| e == entity) {
                *slot = None;
            }
        }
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
    fn cancellation_removes_only_owned_waiters_and_keeps_history_and_storage() {
        let mut mind = ManasEngine::new();
        let owner = EntityId::SAMPLE;
        mind.record_viparyaya(owner);
        mind.memory_mut()
            .write_service_state(1, owner, 1, 1, b"keep")
            .unwrap();
        let mut ev = SensoryEvent {
            channel: SensoryChannel::Srotra,
            source_entity: owner,
            band: CadenceBand::Vital,
            trace_id: 1,
            word: 1,
            tick: 1,
            epistemic: EpistemicSource::Pratyaksha,
            well_formed: true,
        };
        mind.perceive_event(&ev).unwrap();
        ev.source_entity = EntityId::CORE;
        ev.trace_id = 2;
        mind.perceive_event(&ev).unwrap();
        ev.source_entity = owner;
        ev.channel = SensoryChannel::Tvak;
        ev.epistemic = EpistemicSource::Agama;
        for trace in [3, 4] {
            ev.trace_id = trace;
            mind.perceive_event(&ev).unwrap();
        }
        assert_eq!(mind.cancel_pending(owner), 2);
        assert_eq!(mind.cancel_pending(owner), 0);
        assert_eq!(mind.focus().last_superseded().unwrap().trace_id, 3);
        assert_eq!(
            mind.step(false, false).focused.unwrap().entity,
            EntityId::CORE
        );
        assert_eq!(mind.viparyaya_strikes(owner), 1);
        assert_eq!(
            mind.memory().read_service_state(1, 1, 1).unwrap().0,
            b"keep"
        );
    }

    #[test]
    fn evidence_keeps_source_generation_and_time_for_each_channel() {
        let mut kernel = Kernel::new();
        let mut gate = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        gate.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        let mut mind = ManasEngine::new();
        for channel in [
            SensoryChannel::Srotra,
            SensoryChannel::Tvak,
            SensoryChannel::Caksus,
            SensoryChannel::Rasana,
            SensoryChannel::Ghrana,
        ] {
            let event = SensoryEvent {
                channel,
                source_entity: EntityId::SAMPLE,
                band: CadenceBand::Vital,
                trace_id: 1 + channel as u64,
                word: 42,
                tick: 10,
                epistemic: EpistemicSource::Pratyaksha,
                well_formed: true,
            };
            for (generation, now) in [
                (0, 10),
                (1, 10),
                (2, 9),
                (2, 11 + crate::MAX_SMRTI_AGE_TICKS),
            ] {
                assert_eq!(
                    mind.perceive_witnessed(&event, generation, 2, now),
                    Err(crate::FocusError::Stale)
                );
            }
            let percept = mind.perceive_witnessed(&event, 2, 2, 10).unwrap();
            assert_eq!(percept.evidence(), crate::Evidence::Direct);
            let step = mind.step(false, false);
            assert_eq!(step.focused.unwrap().evidence, Some(percept));
            let proposal = IntentProposal {
                entity: percept.source_entity,
                effector: EffectorKind::Vak,
                band: percept.band,
                source: percept.epistemic,
                vritti: percept.vritti,
                risk_override: None,
                cost: 1,
                trace_id: percept.trace_id,
                word: percept.word,
            };
            let wrong = IntentProposal {
                word: 43,
                ..proposal
            };
            assert_eq!(
                mind.propose_from(&gate, &percept, 2, 10, wrong),
                SamkalpaOutcome::Vetoed
            );
            assert_eq!(
                mind.propose_from(&gate, &percept, 3, 10, proposal),
                SamkalpaOutcome::Vetoed
            );
            assert_eq!(
                mind.propose_from(
                    &gate,
                    &percept,
                    2,
                    11 + crate::MAX_SMRTI_AGE_TICKS,
                    proposal
                ),
                SamkalpaOutcome::Vetoed
            );
            let SamkalpaOutcome::Cleared(approved) =
                mind.propose_from(&gate, &percept, 2, 10, proposal)
            else {
                panic!("fresh evidence refused")
            };
            assert_eq!(approved.evidence(), Some(&percept));
            assert_eq!(
                mind.propose_from(&gate, &percept, 2, 10, proposal),
                SamkalpaOutcome::Vetoed
            );
        }
    }

    #[test]
    fn pressure_keeps_ineligible_evidence_queued_until_recovery() {
        let mut mind = ManasEngine::new();
        let ev = SensoryEvent {
            channel: SensoryChannel::Rasana,
            source_entity: EntityId::CORE,
            band: CadenceBand::Intelligence,
            trace_id: 1,
            word: 1,
            tick: 1,
            epistemic: EpistemicSource::Anumana,
            well_formed: true,
        };
        let percept = mind.perceive_event_at(&ev, 1).unwrap();
        assert_eq!(percept.evidence(), crate::Evidence::Inferred);
        assert!(mind.step(true, false).focused.is_none());
        assert!(mind.step(false, false).focused.is_none());
        assert_eq!(
            mind.step(false, false).focused.unwrap().evidence,
            Some(percept)
        );
    }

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

    #[test]
    fn viparyaya_strike_containment_purges_focus_and_vetoes_until_forgotten() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut buddhi = BuddhiEngine::new(authority);
        let _ = buddhi.admit(&mut kernel, EntityId::SAMPLE, 16).unwrap();

        let mut manas = ManasEngine::new();
        let valid = SensoryEvent {
            channel: SensoryChannel::Caksus,
            source_entity: EntityId::SAMPLE,
            band: CadenceBand::Intelligence,
            trace_id: 1,
            word: 1,
            tick: 1,
            epistemic: EpistemicSource::Pratyaksha,
            well_formed: true,
        };
        assert!(manas.perceive_event(&valid).is_ok());
        assert_eq!(manas.focus().normal_count(), 1);

        let bad = SensoryEvent {
            channel: SensoryChannel::Srotra,
            source_entity: EntityId::SAMPLE,
            band: CadenceBand::Vital,
            trace_id: 2,
            word: 0,
            tick: 2,
            epistemic: EpistemicSource::Agama,
            well_formed: true,
        };
        for i in 0..super::VIPARYAYA_STRIKE_LIMIT {
            assert_eq!(
                manas.perceive_event(&bad).unwrap().vritti,
                Vritti::Viparyaya
            );
            assert_eq!(manas.viparyaya_strikes(EntityId::SAMPLE), i + 1);
        }
        assert!(manas.is_afflicted(EntityId::SAMPLE));
        assert_eq!(manas.focus().normal_count(), 0);
        assert_eq!(
            manas.perceive_event(&valid),
            Err(crate::focus::FocusError::Afflicted)
        );
        let prop = IntentProposal {
            entity: EntityId::SAMPLE,
            effector: EffectorKind::Vak,
            band: CadenceBand::Vital,
            vritti: Vritti::Pramana,
            source: EpistemicSource::Pratyaksha,
            risk_override: Some(RiskLevel::ReadOnly),
            cost: 1,
            trace_id: 3,
            word: 1,
        };
        assert_eq!(
            manas.propose_and_discern(&buddhi, prop),
            SamkalpaOutcome::Vetoed
        );

        manas.forget_entity(EntityId::SAMPLE);
        assert!(!manas.is_afflicted(EntityId::SAMPLE));
        assert!(manas.perceive_event(&valid).is_ok());
    }
}
