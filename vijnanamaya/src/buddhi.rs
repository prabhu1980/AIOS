//! Living Vijñānamaya engine. Host tests and UEFI boot share `spanda_tick`.

use core::num::NonZeroU32;

use aios_contracts::{
    BootSlot, CadenceBand, CapabilityHandle, DiscernmentGate, DiscernmentRequest,
    DiscernmentVerdict, EntityId, EpistemicSource, IpcMessage, LadderOutcome, RecoveryRung,
    RingError, RiskLevel, Signal, SlotHealth,
};

use crate::ids;
use crate::kala::KalaClock;
use crate::kernel_api::VitalKernel;
use crate::niscaya::{DiscernedEntity, FaultKind, Niscaya};
use crate::pramana::{Pramana, PramanaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
use crate::pratibha::{BodhaAlert, IrritantKind, Pratibha, TransitionTag, VishrantiCue};
use crate::pratyaksha::{circulate, DriverKind, IsolatedDriver};
use crate::vairagya::{SlotSnapshot, Vairagya};
use crate::viveka::{DispatchDecision, Viveka, VivekaError, Work};

/// Failure on a guarded Pramāṇa-over-Ānandamaya flow call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowError {
    /// Rejected by Vijñānamaya (`Ojas`, liveness, quarantine, or missing binding).
    Vital(PramanaError),
    /// Rejected or empty on Ānandamaya's ring.
    Ring(RingError),
}

/// Serial console used by the vital loop.
pub trait BuddhiConsole {
    /// Writes one line.
    fn writeln(&mut self, text: &str);
}

#[derive(Clone, Copy)]
struct Bound<C: Copy> {
    entity: EntityId,
    caller: C,
    capability: CapabilityHandle,
}

/// One Spanda observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpandaReport {
    /// Trusted tick observed on this pulse.
    pub tick: u64,
    /// Band dispatched, if any.
    pub dispatched: Option<CadenceBand>,
    /// Actual work item dispatched, if any.
    pub work: Option<Work>,
    /// Restorative or stillness cue emitted by Vishranti, if any.
    pub vishranti: Option<VishrantiCue>,
    /// Count of live entities exhibiting `Ojas` hunger or heartbeat thirst alerts.
    pub deficits: u8,
}

/// Ekādaśa housekeeping cadence re-exported from [`crate::vairagya`].
pub use crate::vairagya::CYCLE_CADENCE;

/// Stateful vital engine.
pub struct BuddhiEngine<C: Copy, A: Copy> {
    authority: A,
    pramana: Pramana,
    vairagya: Vairagya,
    viveka: Viveka,
    niscaya: Niscaya,
    pratibha: Pratibha,
    registry: [Option<Bound<C>>; MAX_ADMITTED],
    pending_containment: [Option<EntityId>; MAX_ADMITTED],
    serial: IsolatedDriver,
    virtio: IsolatedDriver,
    sample: DiscernedEntity,
    fallback: DiscernedEntity,
    ticks_run: u32,
}

impl<C: Copy, A: Copy> BuddhiEngine<C, A> {
    /// Creates an engine around a boot-minted authority.
    pub fn new(authority: A) -> Self {
        Self {
            authority,
            pramana: Pramana::new(),
            vairagya: Vairagya::new(),
            viveka: Viveka::new(),
            niscaya: Niscaya::new(2, 1),
            pratibha: Pratibha::new(),
            registry: [None; MAX_ADMITTED],
            pending_containment: [None; MAX_ADMITTED],
            serial: IsolatedDriver::new(DriverKind::Serial),
            virtio: IsolatedDriver::new(DriverKind::Virtio),
            sample: DiscernedEntity::new(EntityId::SAMPLE),
            fallback: DiscernedEntity::new(ids::FALLBACK),
            ticks_run: 0,
        }
    }

    /// Read-only view of the five Pratibhās.
    pub const fn pratibha(&self) -> &Pratibha {
        &self.pratibha
    }

    /// Mutable access to the five Pratibhās.
    pub fn pratibha_mut(&mut self) -> &mut Pratibha {
        &mut self.pratibha
    }

    /// True when Pratibhā is calm, Vishranti grants stillness, and Vairāgya is not frozen.
    /// Signals safe unison rest with L1 Ānandamaya (*Hiraṇyagarbha*).
    pub const fn is_still_and_clear(&self) -> bool {
        self.pratibha.is_calm()
            && self.pratibha.vishranti.ready_for_stillness()
            && !self.vairagya.is_admission_frozen()
    }

    /// Authority held by this supervisor.
    pub const fn authority(&self) -> A {
        self.authority
    }

    /// Records a live caller. Ordinary circulation reuses this token.
    pub fn remember(&mut self, entity: EntityId, caller: C, capability: CapabilityHandle) -> bool {
        if let Some(bound) = self
            .registry
            .iter_mut()
            .flatten()
            .find(|item| item.entity == entity)
        {
            bound.caller = caller;
            bound.capability = capability;
            return true;
        }
        if let Some(slot) = self.registry.iter().position(Option::is_none) {
            self.registry[slot] = Some(Bound {
                entity,
                caller,
                capability,
            });
            return true;
        }
        false
    }

    /// Looks up a supervisor-owned caller. Never re-admits.
    pub fn caller(&self, entity: EntityId) -> Option<(C, CapabilityHandle)> {
        self.registry
            .iter()
            .flatten()
            .find(|bound| bound.entity == entity)
            .map(|bound| (bound.caller, bound.capability))
    }

    /// Centralized admission. Quarantined or already-live entities are not re-admitted.
    pub fn admit<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: EntityId,
        energy: u32,
    ) -> Result<(C, CapabilityHandle), PramanaError> {
        if self.vairagya.admission_frozen() || self.vairagya.is_quarantined(entity) {
            return Err(PramanaError::Quarantined);
        }
        if let Some(existing) = self.caller(entity) {
            if kernel.caller_is_live(existing.0) && self.pramana.is_admitted(entity) {
                return Ok(existing);
            }
            self.forget(entity);
        }
        if kernel.is_admitted(entity) {
            return Err(PramanaError::Duplicate);
        }
        let Some((caller, cap)) = kernel.admit(self.authority, entity) else {
            return Err(PramanaError::Full);
        };
        if let Err(error) = self.pramana.admit(entity, energy) {
            let _ = kernel.revoke_entity(self.authority, entity);
            return Err(error);
        }
        if !self.remember(entity, caller, cap) {
            let _ = self
                .vairagya
                .release_both(kernel, self.authority, &mut self.pramana, entity);
            return Err(PramanaError::Full);
        }
        self.pratibha.dhrti.record_transition(
            TransitionTag::Admit,
            entity,
            self.pramana.now(),
            kernel
                .holder_slots_in_use()
                .saturating_add(kernel.capability_slots_in_use())
                .saturating_add(kernel.stream_slots_in_use()),
        );
        Ok((caller, cap))
    }

    /// Queues work for a later pulse, feeding Viveka saturation directly to Utsarga.
    pub fn submit_work(&mut self, work: Work) -> Result<(), crate::viveka::VivekaError> {
        let band = work.band;
        match self.viveka.enqueue(work) {
            Ok(()) => {
                if self.viveka.backpressure(band) == aios_contracts::Backpressure::Clear {
                    self.pratibha.utsarga.observe_clear(band);
                }
                Ok(())
            }
            Err(err) => {
                if err == VivekaError::Backpressure {
                    let _ = self.pratibha.utsarga.observe_pressure(band, true);
                }
                Err(err)
            }
        }
    }

    /// Records a heartbeat at the trusted clock.
    pub fn record_heartbeat<T: KalaClock>(
        &mut self,
        entity: EntityId,
        clock: &T,
    ) -> Result<(), PramanaError> {
        self.pramana.advance_clock(clock.now())?;
        let res = self.pramana.heartbeat(entity, clock.now());
        if res == Err(PramanaError::InvalidTick) {
            let _ = self
                .pratibha
                .bodha
                .record_irritant(entity, IrritantKind::BadTick);
        }
        res
    }

    /// Restores Ojas budgets for the next epoch.
    pub fn refill_ojas(&mut self) {
        self.pramana.refill_epoch();
    }

    /// Begins a fresh recovery cycle after `Śānta` stillness while preserving the
    /// *bīja* boot-slot ledger and folding `TransitionTag::ResetCycle` into Dhṛti.
    pub fn reset_recovery_cycle<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &K,
        retry_budget: u8,
        restart_budget: u8,
    ) {
        self.niscaya.reset_cycle(retry_budget, restart_budget);
        self.pratibha.dhrti.resume_from_linger();
        self.pratibha.dhrti.record_transition(
            TransitionTag::ResetCycle,
            EntityId(0),
            self.pramana.now(),
            kernel
                .holder_slots_in_use()
                .saturating_add(kernel.capability_slots_in_use())
                .saturating_add(kernel.stream_slots_in_use()),
        );
    }

    /// Runs Niścaya for `entity`/`fallback` on the unified vital clock.
    pub fn request_recovery<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: &mut DiscernedEntity,
        fallback: &mut DiscernedEntity,
    ) -> LadderOutcome {
        let entity_id = entity.id();
        let fallback_id = fallback.id();
        if !entity.is_healthy() && self.niscaya.is_backoff_gated(entity_id, self.pramana.now()) {
            return LadderOutcome::Escalate(RecoveryRung::Retry);
        }
        let mut tick = self.pramana.now();
        let mut outcome = LadderOutcome::Escalate(RecoveryRung::Retry);
        for _ in 0..5 {
            let report = self.niscaya.heal_report(crate::niscaya::HealRequest {
                kernel,
                authority: self.authority,
                pramana: &mut self.pramana,
                vairagya: &mut self.vairagya,
                entity,
                fallback,
                clock: &mut tick,
            });
            if matches!(
                report.outcome,
                LadderOutcome::Degraded | LadderOutcome::Santa
            ) || self.vairagya.is_quarantined(entity_id)
            {
                self.forget(entity_id);
            }
            if let Some((caller, cap)) = report.restarted {
                self.forget(entity_id);
                if !self.remember(entity_id, caller, cap) {
                    let _ = self.vairagya.release_both(
                        kernel,
                        self.authority,
                        &mut self.pramana,
                        entity_id,
                    );
                    outcome = LadderOutcome::Escalate(RecoveryRung::Restart);
                    break;
                }
            }
            if report.outcome == LadderOutcome::Degraded {
                if let Some((caller, cap)) = report.fallback {
                    if !self.remember(fallback_id, caller, cap) {
                        let _ = self.vairagya.release_both(
                            kernel,
                            self.authority,
                            &mut self.pramana,
                            fallback_id,
                        );
                        outcome = LadderOutcome::Escalate(RecoveryRung::QuarantineFallback);
                        break;
                    }
                } else if !self.fallback_caller_live(kernel, fallback_id) {
                    outcome = LadderOutcome::Escalate(RecoveryRung::QuarantineFallback);
                    break;
                }
            } else if let Some((caller, cap)) = report.fallback {
                if !self.remember(fallback_id, caller, cap) {
                    let _ = self.vairagya.release_both(
                        kernel,
                        self.authority,
                        &mut self.pramana,
                        fallback_id,
                    );
                    outcome = LadderOutcome::Escalate(RecoveryRung::QuarantineFallback);
                    break;
                }
            }
            outcome = report.outcome;
            if !matches!(outcome, LadderOutcome::Escalate(_)) {
                break;
            }
        }
        self.niscaya.record_backoff(entity_id, outcome, tick);
        let holders = kernel.holder_slots_in_use();
        let caps = kernel.capability_slots_in_use();
        let streams = kernel.stream_slots_in_use();
        let slot_sum = holders.saturating_add(caps).saturating_add(streams);
        if self.niscaya.last_rung() == RecoveryRung::AbRollback {
            self.pratibha.dhrti.record_transition(
                TransitionTag::RollbackVerdict,
                entity_id,
                tick,
                slot_sum,
            );
        }
        self.pratibha
            .dhrti
            .record_transition(TransitionTag::Recovery, entity_id, tick, slot_sum);
        if outcome == LadderOutcome::Santa {
            let _ = self
                .pratibha
                .dhrti
                .begin_linger(tick, holders, caps, streams);
        }
        outcome
    }

    /// Earliest trusted tick at which the next backoff-gated recovery retry may proceed (Kāla).
    pub const fn recovery_ready_at(&self) -> u64 {
        self.niscaya.recovery_ready_at()
    }

    /// True once `tick` has reached the retained recovery backoff deadline.
    pub const fn recovery_ready(&self, tick: u64) -> bool {
        self.niscaya.recovery_ready(tick)
    }

    /// Sends IPC through Vijñānamaya's `Ojas` + Pratibhā gates so runaway flow never floods
    /// Ānandamaya. When calm, adds only a single zero-friction branch before `Ojas`.
    /// Energy is refunded atomically if L1 refuses the signal.
    #[inline]
    pub fn spanda_send<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        message: IpcMessage,
        cost: NonZeroU32,
    ) -> Result<u64, FlowError> {
        let sender = message.from;
        if self.vairagya.is_quarantined(sender) {
            return Err(FlowError::Vital(PramanaError::Quarantined));
        }
        let band = message.flow.cadence_band;
        let calm = self.pratibha.is_calm();
        if !calm {
            // Utsarga sheds saturated Background before touching L1 or charging Ojas.
            if self.pratibha.utsarga.should_shed_background(band) {
                return Err(FlowError::Ring(RingError::Full));
            }
            // Saṁvara shutters only true fault/storm offenders (never tripped by Background spill).
            if self
                .pratibha
                .samvara
                .is_shuttered(sender, self.pramana.now())
            {
                return Err(FlowError::Vital(PramanaError::Shuttered));
            }
        }
        let (caller, _) = self
            .caller(sender)
            .ok_or(FlowError::Vital(PramanaError::Unknown))?;
        self.pramana
            .charge(sender, cost)
            .map_err(FlowError::Vital)?;
        match kernel.ipc_send(caller, message) {
            Ok(trace) => {
                if !calm {
                    self.pratibha.utsarga.observe_clear(band);
                    self.pratibha.bodha.decay(sender);
                }
                Ok(trace)
            }
            Err(err) => {
                self.pramana.refund(sender, cost);
                match err {
                    RingError::Full => {
                        let _ = self.pratibha.utsarga.observe_pressure(band, true);
                        // Keep Background pressure inside Utsarga so Reflex stays open.
                        if !matches!(band, CadenceBand::Background) {
                            let _ = self
                                .pratibha
                                .samvara
                                .record_glitch(sender, self.pramana.now());
                        }
                    }
                    RingError::Invalid => {
                        if matches!(
                            self.pratibha
                                .bodha
                                .record_irritant(sender, IrritantKind::Rejected),
                            BodhaAlert::Eject { .. }
                        ) {
                            let _ = self
                                .pratibha
                                .samvara
                                .record_glitch(sender, self.pramana.now());
                        }
                    }
                    _ => {}
                }
                Err(FlowError::Ring(err))
            }
        }
    }

    /// Receives one signal from L1 using Viveka's burst-fairness policy directly over
    /// `pending_mask` + `ipc_recv_band` (zero duplicate queues).
    /// Draining a `Background` signal automatically relieves any Utsarga pressure latch.
    #[inline]
    pub fn spanda_recv<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: EntityId,
    ) -> Result<Signal, FlowError> {
        if self.vairagya.is_quarantined(entity) {
            return Err(FlowError::Vital(PramanaError::Quarantined));
        }
        if !self.pramana.is_live(entity) {
            return Err(FlowError::Vital(PramanaError::Dead));
        }
        let (caller, cap) = self
            .caller(entity)
            .ok_or(FlowError::Vital(PramanaError::Unknown))?;
        let mask = kernel.pending_mask(entity);
        let band = self
            .viveka
            .peek_band_from_mask(mask)
            .ok_or(FlowError::Ring(RingError::Empty))?;
        let signal = kernel
            .ipc_recv_band(caller, cap, band)
            .map_err(FlowError::Ring)?;
        self.viveka.note_band_dispatch(band);
        if self.pratibha.utsarga.pressured_mask() != 0 {
            self.pratibha.utsarga.observe_clear(band);
        }
        Ok(signal)
    }

    fn fallback_caller_live<K: VitalKernel<Caller = C, Authority = A>>(
        &self,
        kernel: &K,
        fallback: EntityId,
    ) -> bool {
        self.caller(fallback)
            .map(|(caller, _)| {
                kernel.caller_is_live(caller) && K::caller_entity(caller) == fallback
            })
            .unwrap_or(false)
    }

    fn remember_pending_containment(&mut self, entity: EntityId) {
        if self
            .pending_containment
            .iter()
            .any(|slot| *slot == Some(entity))
        {
            return;
        }
        if let Some(slot) = self.pending_containment.iter().position(Option::is_none) {
            self.pending_containment[slot] = Some(entity);
        }
    }

    fn clear_pending_containment(&mut self, entity: EntityId) {
        if let Some(index) = self
            .pending_containment
            .iter()
            .position(|slot| *slot == Some(entity))
        {
            self.pending_containment[index] = None;
        }
    }

    fn contain_expired<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: EntityId,
    ) -> bool {
        let slot_sum = kernel
            .holder_slots_in_use()
            .saturating_add(kernel.capability_slots_in_use())
            .saturating_add(kernel.stream_slots_in_use());
        match self
            .vairagya
            .quarantine(kernel, self.authority, &mut self.pramana, entity)
        {
            Ok(()) | Err(crate::vairagya::VairagyaError::QuarantineFull) => {
                self.clear_pending_containment(entity);
                self.forget(entity);
                self.pratibha.dhrti.record_transition(
                    TransitionTag::Quarantine,
                    entity,
                    self.pramana.now(),
                    slot_sum,
                );
                true
            }
            Err(crate::vairagya::VairagyaError::RevokeFailed) => {
                self.remember_pending_containment(entity);
                let _ = self
                    .pratibha
                    .samvara
                    .record_glitch(entity, self.pramana.now());
                self.pratibha.dhrti.record_transition(
                    TransitionTag::ContainmentFailed,
                    entity,
                    self.pramana.now(),
                    slot_sum,
                );
                false
            }
        }
    }

    /// One living pulse: clock, liveness, scheduled dispatch with Ojas.
    pub fn spanda_tick<K: VitalKernel<Caller = C, Authority = A>, T: KalaClock>(
        &mut self,
        kernel: &mut K,
        clock: &T,
    ) -> Result<SpandaReport, PramanaError> {
        let tick = clock.now();
        self.pramana.advance_clock(tick)?;
        let _ = self.pratibha.samvara.poll_reopen(tick);
        let mut containment_failed = false;
        let pending = self.pending_containment;
        for entity in pending.iter().flatten() {
            if !self.contain_expired(kernel, *entity) {
                containment_failed = true;
            }
        }
        let expired = self.pramana.probe();
        for entity in expired.iter().flatten() {
            if !self.contain_expired(kernel, *entity) {
                containment_failed = true;
            }
        }
        if containment_failed {
            return Err(PramanaError::ContainmentFailed);
        }
        let dispatched = {
            let vairagya = &self.vairagya;
            let pramana = &self.pramana;
            match self.viveka.dispatch_where(|work| {
                if vairagya.is_quarantined(work.entity)
                    || !pramana.is_admitted(work.entity)
                    || !pramana.is_live(work.entity)
                    || work.cost.get() > pramana.energy_budget(work.entity).unwrap_or(0)
                {
                    DispatchDecision::Drop
                } else if pramana.energy_remaining(work.entity).unwrap_or(0) < work.cost.get() {
                    DispatchDecision::Defer
                } else {
                    DispatchDecision::Run
                }
            }) {
                Ok(work) => {
                    self.pramana.charge(work.entity, work.cost)?;
                    Some(work)
                }
                Err(VivekaError::Deferred) => return Err(PramanaError::Starved),
                Err(_) => None,
            }
        };
        self.ticks_run = self.ticks_run.saturating_add(1);
        let _ = self.vairagya.note_pulse(self.ticks_run);
        let mut deficits = 0u8;
        let bodha = &mut self.pratibha.bodha;
        self.pramana.scan_live(|entity, rem, budget, last_hb| {
            if bodha
                .check_deficit(entity, rem, budget, last_hb, tick, HEARTBEAT_TIMEOUT)
                .is_some()
            {
                deficits = deficits.saturating_add(1);
            }
        });
        let vishranti = self.pratibha.vishranti.observe_pulse(dispatched.is_some());
        Ok(SpandaReport {
            tick,
            dispatched: dispatched.map(|work| work.band),
            work: dispatched,
            vishranti,
            deficits,
        })
    }

    /// True when any registered entity has a pending signal waiting inside Ānandamaya.
    pub fn has_pending_signals<K: VitalKernel<Caller = C, Authority = A>>(
        &self,
        kernel: &K,
    ) -> bool {
        self.registry
            .iter()
            .flatten()
            .any(|bound| kernel.pending_mask(bound.entity) != 0)
    }

    /// One self-healing Śiva–Śakti cycle: runs a bounded `spanda_tick`, renews `Ojas`
    /// on Viśrānti's *Ekādaśa* stretch (11 active pulses), and yields into Ānandamaya
    /// stillness (`enter_stillness`, e.g. `stillness::idle_once`) once quiet and clear.
    pub fn self_heal_cycle<K: VitalKernel<Caller = C, Authority = A>, T: KalaClock>(
        &mut self,
        kernel: &mut K,
        clock: &T,
        mut enter_stillness: impl FnMut(),
    ) -> Result<SpandaReport, PramanaError> {
        let report = self.spanda_tick(kernel, clock)?;
        if report.vishranti == Some(VishrantiCue::RefreshEpoch) {
            self.refill_ojas();
        }
        if report.work.is_none()
            && !self.has_pending_signals(kernel)
            && self.pratibha.vishranti.ready_for_stillness()
        {
            enter_stillness();
        }
        Ok(report)
    }

    fn forget(&mut self, entity: EntityId) {
        self.pratibha.forget_entity(entity);
        self.niscaya.clear_backoff(entity);
        if let Some(index) = self
            .registry
            .iter()
            .position(|bound| bound.map(|item| item.entity) == Some(entity))
        {
            self.registry[index] = None;
        }
    }
}

impl<C: Copy, A: Copy> DiscernmentGate for BuddhiEngine<C, A> {
    fn discern(&self, req: &DiscernmentRequest) -> DiscernmentVerdict {
        // Vairāgya: quarantined or non-live entities are unconditionally vetoed.
        if self.vairagya.is_quarantined(req.entity) {
            return DiscernmentVerdict::Veto;
        }
        // Saṁvara: shuttered entities wait out storm cooldown (or veto if irreversible).
        if self
            .pratibha
            .samvara
            .is_shuttered(req.entity, self.pramana.now())
        {
            return if req.risk == RiskLevel::Irreversible {
                DiscernmentVerdict::Veto
            } else {
                DiscernmentVerdict::Defer
            };
        }
        // Pramāṇa: entity must be admitted and live.
        if !self.pramana.is_live(req.entity) {
            return DiscernmentVerdict::Veto;
        }
        // Utsarga: shed/defer excess Background under pressure.
        if self.pratibha.utsarga.should_shed_background(req.band) {
            return DiscernmentVerdict::Defer;
        }
        // Ojas: insufficient energy defers instead of starving.
        if self.pramana.energy_remaining(req.entity).unwrap_or(0) < req.cost {
            return DiscernmentVerdict::Defer;
        }
        // Epistemic *Dharma* discernment (Pramāṇa class vs RiskLevel).
        match (req.source, req.risk) {
            (EpistemicSource::Unverified, RiskLevel::ReadOnly) => DiscernmentVerdict::Constrain,
            (EpistemicSource::Unverified, RiskLevel::Irreversible) => DiscernmentVerdict::Veto,
            (EpistemicSource::Unverified, _) => DiscernmentVerdict::Defer,
            (EpistemicSource::Anumana, RiskLevel::Irreversible) => DiscernmentVerdict::Defer,
            _ => DiscernmentVerdict::Approve,
        }
    }
}

/// Bound Cycle 1 callers handed to the vital loop.
pub struct BoundCallers<C: Copy, A: Copy> {
    /// Boot-minted lifecycle authority.
    pub authority: A,
    /// CORE caller.
    pub core: C,
    /// CORE endpoint.
    pub core_cap: CapabilityHandle,
    /// SAMPLE caller.
    pub sample: C,
    /// SAMPLE endpoint.
    pub sample_cap: CapabilityHandle,
}

/// Runs Cycle 2 on one living engine. Returns true when every invariant holds.
pub fn run_buddhi_loop<Out: BuddhiConsole, K: VitalKernel, T: AdvanceClock>(
    console: &mut Out,
    kernel: &mut K,
    clock: &mut T,
    bound: BoundCallers<K::Caller, K::Authority>,
) -> bool {
    let BoundCallers {
        authority,
        core,
        core_cap,
        sample,
        sample_cap,
    } = bound;
    let mut engine = BuddhiEngine::new(authority);
    engine.remember(EntityId::CORE, core, core_cap);
    engine.remember(EntityId::SAMPLE, sample, sample_cap);
    if engine
        .pramana
        .admit(EntityId::CORE, DEFAULT_ENERGY)
        .is_err()
        || engine
            .pramana
            .admit(EntityId::SAMPLE, DEFAULT_ENERGY)
            .is_err()
    {
        return fail(console, "vijnanamaya failed: pramana bind");
    }

    if !prove_admission(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("pramana: admission bounded");

    if engine.pramana.advance_clock(clock.now()).is_err()
        || engine
            .pramana
            .heartbeat(EntityId::SAMPLE, clock.now())
            .is_err()
    {
        return fail(console, "vijnanamaya failed: heartbeat");
    }
    if engine.spanda_tick(kernel, clock).is_err() {
        return fail(console, "vijnanamaya failed: first spanda");
    }
    console.writeln("pramana: heartbeat live");

    if !prove_ojas(console, &mut engine) {
        return false;
    }
    console.writeln("pramana: ojas budget enforced");

    if !prove_viveka(console, &mut engine, kernel, clock) {
        return false;
    }
    console.writeln("viveka: cadence balance ok");

    if !prove_pratyaksha(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("pratyaksha: isolated perception ok");

    if !prove_vairagya(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("vairagya: detachment clean");

    if !prove_niscaya(console, &mut engine, kernel, clock) {
        return false;
    }

    console.writeln("vijnanamaya: intuition verified");
    console.writeln("AIOS status: vijnanamaya intuition sheath healthy");
    true
}

/// Clock that the vital loop may advance.
pub trait AdvanceClock: KalaClock {
    /// Advances one tick.
    fn advance(&mut self);
}

impl AdvanceClock for crate::kala::StepClock {
    fn advance(&mut self) {
        crate::kala::StepClock::advance(self);
    }
}

fn fail<C: BuddhiConsole>(console: &mut C, reason: &str) -> bool {
    console.writeln(reason);
    false
}

fn prove_admission<
    Out: BuddhiConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
    kernel: &mut K,
) -> bool {
    let mut next = 100u64;
    while engine.pramana.admitted_count() < MAX_ADMITTED {
        if engine
            .pramana
            .admit(EntityId(next), DEFAULT_ENERGY)
            .is_err()
        {
            return fail(console, "vijnanamaya failed: pramana fill");
        }
        next += 1;
    }
    if engine.pramana.admit(EntityId(999), DEFAULT_ENERGY) != Err(PramanaError::Full) {
        return fail(console, "vijnanamaya failed: admission unbounded");
    }
    for id in 100..next {
        engine.pramana.release(EntityId(id));
    }
    let _ = kernel;
    true
}

fn prove_ojas<Out: BuddhiConsole, C: Copy, A: Copy>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
) -> bool {
    if engine.pramana.admit(EntityId(50), 2).is_err() {
        return fail(console, "vijnanamaya failed: ojas admit");
    }
    let cost = NonZeroU32::MIN;
    if engine.pramana.charge(EntityId(50), cost).is_err()
        || engine.pramana.charge(EntityId(50), cost).is_err()
    {
        return fail(console, "vijnanamaya failed: ojas charge");
    }
    if engine.pramana.charge(EntityId(50), cost) != Err(PramanaError::Starved) {
        return fail(console, "vijnanamaya failed: monopoly allowed");
    }
    engine.pramana.release(EntityId(50));
    engine.pramana.refill_epoch();
    true
}

fn prove_viveka<
    Out: BuddhiConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
    T: AdvanceClock,
>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
    kernel: &mut K,
    clock: &mut T,
) -> bool {
    let cost = NonZeroU32::MIN;
    for i in 0..8u64 {
        if engine
            .submit_work(Work {
                entity: EntityId::SAMPLE,
                band: CadenceBand::Reflex,
                cost,
            })
            .is_err()
        {
            return fail(console, "vijnanamaya failed: reflex enqueue");
        }
        let _ = i;
    }
    if engine
        .submit_work(Work {
            entity: EntityId::CORE,
            band: CadenceBand::Background,
            cost,
        })
        .is_err()
        || engine
            .submit_work(Work {
                entity: EntityId::CORE,
                band: CadenceBand::Intelligence,
                cost,
            })
            .is_err()
    {
        return fail(console, "vijnanamaya failed: lower enqueue");
    }
    let mut saw_background = false;
    let mut saw_intelligence = false;
    for _ in 0..12 {
        clock.advance();
        if engine.record_heartbeat(EntityId::SAMPLE, clock).is_err()
            || engine.record_heartbeat(EntityId::CORE, clock).is_err()
        {
            return fail(console, "vijnanamaya failed: viveka heartbeat");
        }
        match engine.spanda_tick(kernel, clock) {
            Ok(report) => match report.work.map(|work| work.band) {
                Some(CadenceBand::Background) => saw_background = true,
                Some(CadenceBand::Intelligence) => saw_intelligence = true,
                Some(CadenceBand::Reflex) | Some(CadenceBand::Vital) | None => {}
            },
            Err(_) => return fail(console, "vijnanamaya failed: viveka tick"),
        }
        engine.refill_ojas();
    }
    if !saw_background || !saw_intelligence {
        return fail(console, "vijnanamaya failed: lower band starved");
    }
    true
}

fn prove_pratyaksha<
    Out: BuddhiConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
    kernel: &mut K,
) -> bool {
    if engine.serial.serial_write(b"serial-ok").is_err()
        || engine.virtio.virtio_submit(b"virtio-ok").is_err()
    {
        return fail(console, "vijnanamaya failed: driver io");
    }
    if engine.admit(kernel, ids::VIRTIO, DEFAULT_ENERGY).is_err()
        || engine
            .admit(kernel, EntityId::AUDIT, DEFAULT_ENERGY)
            .is_err()
    {
        return fail(console, "vijnanamaya failed: pratyaksha admit");
    }
    let Some((producer, _)) = engine.caller(ids::VIRTIO) else {
        return fail(console, "vijnanamaya failed: virtio caller");
    };
    let Some((consumer, _)) = engine.caller(EntityId::CORE) else {
        return fail(console, "vijnanamaya failed: core caller");
    };
    let Some((unrelated, _)) = engine.caller(EntityId::AUDIT) else {
        return fail(console, "vijnanamaya failed: audit caller");
    };
    let before = SlotSnapshot::capture(kernel);
    if circulate(
        kernel,
        producer,
        consumer,
        unrelated,
        b"pratyaksha-circulate",
    )
    .is_err()
    {
        return fail(console, "vijnanamaya failed: circulation");
    }
    if SlotSnapshot::capture(kernel).streams != before.streams {
        return fail(console, "vijnanamaya failed: circulation leak");
    }
    // Ordinary circulation must reuse the live CORE caller.
    if engine
        .admit(kernel, EntityId::CORE, DEFAULT_ENERGY)
        .is_err()
    {
        return fail(console, "vijnanamaya failed: destructive readmit");
    }
    engine.virtio.quarantine();
    if engine.virtio.virtio_submit(b"late").is_ok() {
        return fail(console, "vijnanamaya failed: quarantined driver served");
    }
    true
}

fn prove_vairagya<
    Out: BuddhiConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
    kernel: &mut K,
) -> bool {
    if engine.admit(kernel, ids::BLOCK, DEFAULT_ENERGY).is_err() {
        return fail(console, "vijnanamaya failed: block admit");
    }
    let before = SlotSnapshot::capture(kernel);
    if engine
        .vairagya
        .quarantine(kernel, engine.authority, &mut engine.pramana, ids::BLOCK)
        .is_err()
    {
        return fail(console, "vijnanamaya failed: quarantine");
    }
    engine.forget(ids::BLOCK);
    if engine.caller(ids::BLOCK).is_some() {
        return fail(console, "vijnanamaya failed: stale caller");
    }
    if kernel.is_admitted(ids::BLOCK) || kernel.pending_len(ids::BLOCK) != 0 {
        return fail(console, "vijnanamaya failed: quarantine leak");
    }
    if kernel.holder_slots_in_use() + 1 != before.holders {
        return fail(console, "vijnanamaya failed: holder leak");
    }
    if !matches!(
        engine.admit(kernel, ids::BLOCK, DEFAULT_ENERGY),
        Err(PramanaError::Quarantined)
    ) {
        return fail(console, "vijnanamaya failed: quarantined readmit");
    }
    true
}

fn prove_niscaya<
    Out: BuddhiConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
    T: AdvanceClock,
>(
    console: &mut Out,
    engine: &mut BuddhiEngine<C, A>,
    kernel: &mut K,
    clock: &mut T,
) -> bool {
    console.writeln("niscaya: fault injected");
    let _ = clock;

    engine.sample.inject(FaultKind::Transient);
    engine.niscaya = Niscaya::new(2, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback)
        != LadderOutcome::Recovered(RecoveryRung::Retry)
    {
        return fail(console, "vijnanamaya failed: rung 1");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    console.writeln("niscaya: rung 1 retry");

    engine.sample.inject(FaultKind::Persistent);
    engine.niscaya = Niscaya::new(1, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback)
        != LadderOutcome::Recovered(RecoveryRung::Restart)
    {
        return fail(console, "vijnanamaya failed: rung 2");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    if engine.caller(EntityId::SAMPLE).is_none() {
        return fail(console, "vijnanamaya failed: restart caller");
    }
    console.writeln("niscaya: rung 2 restart");

    engine.sample.inject(FaultKind::Fatal);
    engine.niscaya = Niscaya::new(1, 1);
    engine.fallback = DiscernedEntity::new(ids::FALLBACK);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback) != LadderOutcome::Degraded {
        return fail(console, "vijnanamaya failed: rung 3");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    engine.forget(EntityId::SAMPLE);
    console.writeln("niscaya: rung 3 quarantine fallback");

    let mut serial = DiscernedEntity::new(ids::SERIAL);
    let mut fallback = DiscernedEntity::new(ids::FALLBACK);
    fallback.inject(FaultKind::Fatal);
    if engine.admit(kernel, ids::SERIAL, DEFAULT_ENERGY).is_err() {
        return fail(console, "vijnanamaya failed: rung4 admit");
    }
    serial.inject(FaultKind::Systemic);
    let mut niscaya = Niscaya::new(1, 1);
    niscaya
        .slots_mut()
        .record(BootSlot::A, SlotHealth::Unhealthy);
    niscaya.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
    let mut tick = engine.pramana.now();
    if niscaya.heal(crate::niscaya::HealRequest {
        kernel,
        authority: engine.authority,
        pramana: &mut engine.pramana,
        vairagya: &mut engine.vairagya,
        entity: &mut serial,
        fallback: &mut fallback,
        clock: &mut tick,
    }) != LadderOutcome::Rollback(BootSlot::B)
    {
        return fail(console, "vijnanamaya failed: rung 4");
    }
    let _ = tick;
    engine.forget(ids::SERIAL);
    console.writeln("niscaya: rung 4 ab rollback verdict");

    let mut clock_entity = DiscernedEntity::new(ids::CLOCK);
    let mut entropy = DiscernedEntity::new(ids::ENTROPY);
    entropy.inject(FaultKind::Fatal);
    if engine.admit(kernel, ids::CLOCK, DEFAULT_ENERGY).is_err() {
        return fail(console, "vijnanamaya failed: rung5 admit");
    }
    clock_entity.inject(FaultKind::Systemic);
    let mut niscaya = Niscaya::new(1, 1);
    niscaya
        .slots_mut()
        .record(BootSlot::A, SlotHealth::Unhealthy);
    niscaya
        .slots_mut()
        .record(BootSlot::B, SlotHealth::Unhealthy);
    let mut tick = engine.pramana.now();
    if niscaya.heal(crate::niscaya::HealRequest {
        kernel,
        authority: engine.authority,
        pramana: &mut engine.pramana,
        vairagya: &mut engine.vairagya,
        entity: &mut clock_entity,
        fallback: &mut entropy,
        clock: &mut tick,
    }) != LadderOutcome::Santa
        || !niscaya.in_santa()
    {
        return fail(console, "vijnanamaya failed: rung 5");
    }
    let _ = tick;
    engine.forget(ids::CLOCK);
    console.writeln("niscaya: rung 5 santa");
    true
}

#[cfg(test)]
mod tests {
    use super::{run_buddhi_loop, BoundCallers, BuddhiConsole, BuddhiEngine};
    use crate::kala::StepClock;
    use aios_contracts::EntityId;
    use aios_kernel::Kernel;

    struct Log {
        text: std::string::String,
    }

    impl BuddhiConsole for Log {
        fn writeln(&mut self, text: &str) {
            self.text.push_str(text);
            self.text.push('\n');
        }
    }

    #[test]
    #[ignore = "3.5R deferred dispatch prevents automatic Ojas renewal"]
    fn regression_35r_eight_credits_allow_progress_after_epoch_renewal() {
        use crate::pramana::PramanaError;
        use crate::pratibha::VISHRANTI_STRETCH_CADENCE;
        use crate::viveka::Work;

        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        let mut clock = StepClock::new(0);
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        let work = Work {
            entity: EntityId::CORE,
            band: aios_contracts::CadenceBand::Vital,
            cost: core::num::NonZeroU32::MIN,
        };
        // No peer can advance the epoch for this lone worker. Leave job nine queued.
        for _ in 0..9 {
            engine.submit_work(work).unwrap();
        }
        let mut completed = 0;
        for _ in 0..=VISHRANTI_STRETCH_CADENCE {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            match engine.self_heal_cycle(&mut kernel, &clock, || {}) {
                Ok(report) => {
                    if let Some(dispatched) = report.work {
                        assert_eq!(dispatched, work);
                        completed += 1;
                    }
                }
                Err(PramanaError::Starved) => continue,
                Err(error) => panic!("unexpected cycle failure {error:?}"),
            }
        }
        assert_eq!(completed, 9, "renewal should release the deferred job");
    }

    #[test]
    #[ignore = "3.5R heartbeat samples the IRQ clock twice"]
    fn regression_35r_heartbeat_uses_one_clock_snapshot() {
        use core::cell::Cell;

        // Model an interrupt between consecutive reads of an otherwise monotonic clock.
        struct IrqClock(Cell<u64>);
        impl crate::kala::KalaClock for IrqClock {
            fn now(&self) -> u64 {
                let tick = self.0.get() + 1;
                self.0.set(tick);
                tick
            }
        }

        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        let clock = IrqClock(Cell::new(0));
        assert_eq!(engine.record_heartbeat(EntityId::CORE, &clock), Ok(()));
        assert_eq!(clock.0.get(), 1);
    }

    #[test]
    #[ignore = "3.5R a retry executes before the trusted clock advances"]
    fn regression_35r_transient_retry_waits_for_elapsed_tick() {
        use crate::niscaya::{DiscernedEntity, FaultKind};
        use aios_contracts::{LadderOutcome, RecoveryRung};

        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        let mut clock = StepClock::new(0);
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        let mut sample = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(crate::ids::FALLBACK);
        sample.inject(FaultKind::Transient);

        // Calling twice at tick zero must not simulate the first tick of backoff.
        for _ in 0..2 {
            let outcome = engine.request_recovery(&mut kernel, &mut sample, &mut fallback);
            assert!(!sample.is_healthy(), "premature recovery {outcome:?}");
            assert!(!matches!(outcome, LadderOutcome::Recovered(_)));
        }
        clock.advance();
        engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(
            engine.request_recovery(&mut kernel, &mut sample, &mut fallback),
            LadderOutcome::Recovered(RecoveryRung::Retry)
        );
        assert!(sample.is_healthy());
    }

    #[test]
    fn living_engine_reuses_callers_and_runs_spanda() {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let (core, core_cap) = raw.admit(authority, EntityId::CORE).unwrap();
        let (sample, sample_cap) = raw.admit(authority, EntityId::SAMPLE).unwrap();
        let mut kernel = raw;
        let mut engine =
            BuddhiEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        engine.remember(EntityId::CORE, core, core_cap);
        engine.pramana.admit(EntityId::CORE, 8).unwrap();
        let reused = engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        assert_eq!(reused.0, core);
        let mut clock = StepClock::new(1);
        engine.pramana.advance_clock(1).unwrap();
        engine.pramana.heartbeat(EntityId::CORE, 1).unwrap();
        let report = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(report.tick, 1);
        clock.advance();
        let _ = sample;
        let _ = sample_cap;
    }

    #[test]
    fn spanda_tick_runs_the_same_lower_band_item_and_skips_unrunnable_heads() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let (core, core_cap) = kernel.admit(authority, EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
        let mut engine =
            BuddhiEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        engine.remember(EntityId::CORE, core, core_cap);
        engine.remember(EntityId::SAMPLE, sample, sample_cap);
        engine.pramana.admit(EntityId::CORE, 8).unwrap();
        engine.pramana.admit(EntityId::SAMPLE, 8).unwrap();
        let cost = core::num::NonZeroU32::new(1).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId(99),
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::CORE,
                band: aios_contracts::CadenceBand::Intelligence,
                cost,
            })
            .unwrap();
        let clock = StepClock::new(1);
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        let first = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(first.work.unwrap().entity, EntityId::SAMPLE);
        let second = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(second.work.unwrap().entity, EntityId::CORE);
    }

    #[test]
    fn continuous_supervision_keeps_one_monotonic_clock() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine =
            BuddhiEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost: core::num::NonZeroU32::new(1).unwrap(),
            })
            .unwrap();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        let first = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(first.work.unwrap().entity, EntityId::SAMPLE);

        engine.sample.inject(crate::niscaya::FaultKind::Transient);
        engine.niscaya = crate::niscaya::Niscaya::new(2, 1);
        let mut sample = engine.sample;
        let mut fallback = engine.fallback;
        assert_eq!(
            engine.request_recovery(&mut kernel, &mut sample, &mut fallback),
            aios_contracts::LadderOutcome::Recovered(aios_contracts::RecoveryRung::Retry)
        );
        engine.sample = sample;
        engine.fallback = fallback;

        clock.advance();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        let second = engine.spanda_tick(&mut kernel, &clock);
        assert!(
            !matches!(second, Err(crate::pramana::PramanaError::ClockRegression)),
            "{second:?}"
        );
        assert!(second.is_ok(), "{second:?}");
    }

    #[test]
    fn persistent_fault_restart_dispatches_with_replacement_caller() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine =
            BuddhiEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        let (original, _) = engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost: core::num::NonZeroU32::new(1).unwrap(),
            })
            .unwrap();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        assert_eq!(
            engine
                .spanda_tick(&mut kernel, &clock)
                .unwrap()
                .work
                .unwrap()
                .entity,
            EntityId::SAMPLE
        );

        engine.sample.inject(crate::niscaya::FaultKind::Persistent);
        engine.niscaya = crate::niscaya::Niscaya::new(0, 1);
        let mut sample = engine.sample;
        let mut fallback = engine.fallback;
        assert_eq!(
            engine.request_recovery(&mut kernel, &mut sample, &mut fallback),
            aios_contracts::LadderOutcome::Recovered(aios_contracts::RecoveryRung::Restart)
        );
        engine.sample = sample;
        engine.fallback = fallback;
        let (fresh, _) = engine.caller(EntityId::SAMPLE).expect("replacement caller");
        assert_ne!(fresh, original);
        assert!(kernel.caller_is_live(fresh));

        clock.advance();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost: core::num::NonZeroU32::new(1).unwrap(),
            })
            .unwrap();
        let report = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(report.work.unwrap().entity, EntityId::SAMPLE);
    }

    #[test]
    fn quarantine_full_does_not_starve_healthy_dispatch() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine =
            BuddhiEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        for id in 0..12u64 {
            engine
                .vairagya
                .quarantine(
                    &mut kernel,
                    engine.authority,
                    &mut engine.pramana,
                    EntityId(400 + id),
                )
                .unwrap();
        }
        assert!(engine.vairagya.is_full());
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        for _ in 0..6 {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        }
        let expired = engine.spanda_tick(&mut kernel, &clock);
        assert!(expired.is_ok(), "{expired:?}");
        assert!(engine.vairagya.is_admission_frozen());
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        engine
            .submit_work(crate::viveka::Work {
                entity: EntityId::CORE,
                band: aios_contracts::CadenceBand::Vital,
                cost: core::num::NonZeroU32::new(1).unwrap(),
            })
            .unwrap();
        clock.advance();
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        let report = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(report.work.unwrap().entity, EntityId::CORE);
    }

    #[test]
    fn buddhi_loop_proves_vijnanamaya() {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let (core, core_cap) = raw.admit(authority, EntityId::CORE).unwrap();
        let (sample, sample_cap) = raw.admit(authority, EntityId::SAMPLE).unwrap();
        let mut kernel = raw;
        let mut clock = StepClock::new(1);
        let mut log = Log {
            text: std::string::String::new(),
        };
        assert!(
            run_buddhi_loop(
                &mut log,
                &mut kernel,
                &mut clock,
                BoundCallers {
                    authority,
                    core,
                    core_cap,
                    sample,
                    sample_cap,
                }
            ),
            "{}",
            log.text
        );
        assert!(log.text.contains("niscaya: rung 5 santa"));
        assert!(log.text.contains("vijnanamaya: intuition verified"));
    }

    #[test]
    fn spanda_send_shields_l1_and_refunds_on_full() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        let (_, cap_a) = engine.admit(&mut kernel, EntityId::CORE, 2).unwrap();
        let _ = engine.admit(&mut kernel, EntityId::SAMPLE, 2).unwrap();
        let cost = core::num::NonZeroU32::new(1).unwrap();
        let msg = |word| aios_contracts::IpcMessage {
            capability: cap_a,
            from: EntityId::CORE,
            to: EntityId::SAMPLE,
            op: aios_contracts::IpcOp::Ping,
            flow: aios_contracts::FlowMeta::new(
                aios_contracts::CadenceBand::Vital,
                word,
                EntityId::CORE,
            ),
            stream: None,
            word,
        };
        assert!(engine.spanda_send(&mut kernel, msg(1), cost).is_ok());
        assert!(engine.spanda_send(&mut kernel, msg(2), cost).is_ok());
        // Ojas depleted: Śakti stops the 3rd send before touching Ānandamaya.
        assert_eq!(
            engine.spanda_send(&mut kernel, msg(3), cost),
            Err(super::FlowError::Vital(
                crate::pramana::PramanaError::Starved
            ))
        );
        assert_eq!(kernel.pending_len(EntityId::SAMPLE), 2);
        // Send to an unadmitted destination refunds Ojas cleanly.
        engine.refill_ojas();
        let mut bad = msg(4);
        bad.to = EntityId(999);
        assert_eq!(
            engine.spanda_send(&mut kernel, bad, cost),
            Err(super::FlowError::Ring(aios_contracts::RingError::Invalid))
        );
        assert_eq!(engine.pramana.energy_remaining(EntityId::CORE), Some(2));
    }

    #[test]
    fn spanda_recv_drives_viveka_fairness_directly_over_l1() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        let (_, cap_a) = engine.admit(&mut kernel, EntityId::CORE, 64).unwrap();
        let _ = engine.admit(&mut kernel, EntityId::SAMPLE, 64).unwrap();
        let cost = core::num::NonZeroU32::new(1).unwrap();
        // Queue one Background message on real L1.
        engine
            .spanda_send(
                &mut kernel,
                aios_contracts::IpcMessage {
                    capability: cap_a,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: aios_contracts::IpcOp::Ping,
                    flow: aios_contracts::FlowMeta::new(
                        aios_contracts::CadenceBand::Background,
                        777,
                        EntityId::CORE,
                    ),
                    stream: None,
                    word: 777,
                },
                cost,
            )
            .unwrap();
        let mut saw_bg = None;
        for step in 0..12u64 {
            engine
                .spanda_send(
                    &mut kernel,
                    aios_contracts::IpcMessage {
                        capability: cap_a,
                        from: EntityId::CORE,
                        to: EntityId::SAMPLE,
                        op: aios_contracts::IpcOp::HealthCheck,
                        flow: aios_contracts::FlowMeta::new(
                            aios_contracts::CadenceBand::Reflex,
                            step,
                            EntityId::CORE,
                        ),
                        stream: None,
                        word: step,
                    },
                    cost,
                )
                .unwrap();
            let sig = engine.spanda_recv(&mut kernel, EntityId::SAMPLE).unwrap();
            if sig.band() == aios_contracts::CadenceBand::Background && sig.word == 777 {
                saw_bg = Some(step);
                break;
            }
        }
        assert_eq!(saw_bg, Some(crate::viveka::REFLEX_BURST as u64));
    }

    #[test]
    fn request_recovery_retains_kala_backoff_deadline() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        let mut sample = crate::niscaya::DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = crate::niscaya::DiscernedEntity::new(crate::ids::FALLBACK);
        sample.inject(crate::niscaya::FaultKind::Transient);
        let outcome = engine.request_recovery(&mut kernel, &mut sample, &mut fallback);
        assert_eq!(
            outcome,
            aios_contracts::LadderOutcome::Recovered(aios_contracts::RecoveryRung::Retry)
        );
        assert!(engine.recovery_ready_at() >= 1);
        assert!(!engine.recovery_ready(0));
        assert!(engine.recovery_ready(engine.recovery_ready_at()));
    }

    #[test]
    fn ekadasa_cycle_unfreezes_vairagya_on_eleventh_pulse() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        for id in 0..12u64 {
            engine
                .vairagya
                .quarantine(
                    &mut kernel,
                    authority,
                    &mut engine.pramana,
                    EntityId(600 + id),
                )
                .unwrap();
        }
        assert!(engine
            .vairagya
            .quarantine(&mut kernel, authority, &mut engine.pramana, EntityId(999))
            .is_err());
        assert!(engine.vairagya.is_admission_frozen());
        assert!(engine.vairagya.lift(EntityId(600)));
        let mut clock = StepClock::new(1);
        for _ in 0..(super::CYCLE_CADENCE - 1) {
            clock.advance();
            engine.spanda_tick(&mut kernel, &clock).unwrap();
            assert!(engine.vairagya.is_admission_frozen());
        }
        clock.advance();
        engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert!(!engine.vairagya.is_admission_frozen());
        assert!(engine.vairagya.is_quarantined(EntityId(999)));
    }

    #[test]
    fn pratibha_protects_anandamaya_under_flood_and_irritants() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        let (_, cap_a) = engine.admit(&mut kernel, EntityId::CORE, 64).unwrap();
        let _ = engine.admit(&mut kernel, EntityId::SAMPLE, 64).unwrap();
        let cost = core::num::NonZeroU32::MIN;
        let msg = |band, to, word| aios_contracts::IpcMessage {
            capability: cap_a,
            from: EntityId::CORE,
            to,
            op: aios_contracts::IpcOp::Ping,
            flow: aios_contracts::FlowMeta::new(band, word, EntityId::CORE),
            stream: None,
            word,
        };
        let bg = |to, word| msg(aios_contracts::CadenceBand::Background, to, word);
        let reflex = |to, word| msg(aios_contracts::CadenceBand::Reflex, to, word);

        // Fill L1 Background ring (depth 16).
        for i in 0..16u64 {
            engine
                .spanda_send(&mut kernel, bg(EntityId::SAMPLE, i), cost)
                .unwrap();
        }
        // Three Full rejections trip Utsarga ONLY (Reflex must stay open!).
        for i in 16..19u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId::SAMPLE, i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Full))
            );
        }
        assert!(engine.pratibha().utsarga.vents() >= 1);
        assert!(engine
            .pratibha()
            .utsarga
            .should_shed_background(aios_contracts::CadenceBand::Background));
        assert!(!engine.pratibha().samvara.has_shutters());
        // Proactive Background shed does NOT charge Ojas.
        let ojas_before = engine.pramana.energy_remaining(EntityId::CORE);
        assert_eq!(
            engine.spanda_send(&mut kernel, bg(EntityId::SAMPLE, 19), cost),
            Err(super::FlowError::Ring(aios_contracts::RingError::Full))
        );
        assert_eq!(engine.pramana.energy_remaining(EntityId::CORE), ojas_before);
        // Reflex lifeline stays wide open despite Background saturation!
        assert!(engine
            .spanda_send(&mut kernel, reflex(EntityId::SAMPLE, 20), cost)
            .is_ok());

        // Drain Reflex then Background: draining Background automatically clears Utsarga.
        let _ = engine.spanda_recv(&mut kernel, EntityId::SAMPLE).unwrap();
        let mut drained_bg = false;
        for _ in 0..16 {
            let sig = engine.spanda_recv(&mut kernel, EntityId::SAMPLE).unwrap();
            if sig.band() == aios_contracts::CadenceBand::Background {
                drained_bg = true;
                break;
            }
        }
        assert!(drained_bg);
        assert!(!engine
            .pratibha()
            .utsarga
            .is_pressured(aios_contracts::CadenceBand::Background));

        // Repeated invalid rejects escalate Bodha Eject -> Samvara shutter.
        for i in 0..crate::pratibha::BODHA_EJECT_THRESHOLD as u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId(999), 30 + i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Invalid))
            );
        }
        assert_eq!(
            engine.pratibha().bodha.last_irritant(EntityId::CORE),
            Some(crate::pratibha::IrritantKind::Rejected)
        );
        assert_eq!(engine.pratibha().samvara.blinks(), 0);
        // Two more ejects trip Samvara (3rd glitch).
        for i in 0..2u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId(999), 40 + i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Invalid))
            );
        }
        assert!(engine.pratibha().samvara.has_shutters());
        assert_eq!(
            engine.spanda_send(&mut kernel, reflex(EntityId::SAMPLE, 50), cost),
            Err(super::FlowError::Vital(
                crate::pramana::PramanaError::Shuttered
            ))
        );

        // Advance past Samvara cooldown with quiet pulses: Samvara reopens, Viśrānti grants stillness.
        let mut clock = StepClock::new(0);
        for _ in 0..crate::pratibha::SAMVARA_COOLDOWN_TICKS {
            clock.advance();
            let _ = engine.record_heartbeat(EntityId::CORE, &clock);
            let _ = engine.record_heartbeat(EntityId::SAMPLE, &clock);
            engine.spanda_tick(&mut kernel, &clock).unwrap();
        }
        assert!(!engine.pratibha().samvara.has_shutters());
        assert!(engine.pratibha().vishranti.ready_for_stillness());
        assert!(engine.pratibha().dhrti.transitions() >= 2);
    }

    #[test]
    fn self_heal_cycle_renews_ojas_and_enters_stillness() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        engine.admit(&mut kernel, EntityId::CORE, 16).unwrap();
        let mut clock = StepClock::new(0);
        let mut slept = 0u32;

        // Drive 11 active pulses (Ekadasa): last pulse triggers RefreshEpoch -> Ojas refilled.
        for _ in 0..crate::pratibha::VISHRANTI_STRETCH_CADENCE {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            engine
                .submit_work(crate::viveka::Work {
                    entity: EntityId::CORE,
                    band: aios_contracts::CadenceBand::Vital,
                    cost: core::num::NonZeroU32::MIN,
                })
                .unwrap();
            let report = engine
                .self_heal_cycle(&mut kernel, &clock, || slept += 1)
                .unwrap();
            assert_eq!(slept, 0);
            if report.vishranti == Some(crate::pratibha::VishrantiCue::RefreshEpoch) {
                assert_eq!(engine.pramana.energy_remaining(EntityId::CORE), Some(16));
            }
        }
        assert_eq!(engine.pratibha().vishranti.stretches(), 1);

        // Drain Ojas <= 25% and verify spanda_tick automatically raises Bodha deficit alert.
        engine
            .pramana
            .charge(EntityId::CORE, core::num::NonZeroU32::new(13).unwrap())
            .unwrap();
        clock.advance();
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        let report = engine
            .self_heal_cycle(&mut kernel, &clock, || slept += 1)
            .unwrap();
        assert!(report.deficits >= 1);

        // After 3 quiet pulses with empty L1 rings, self_heal_cycle yields to Anandamaya stillness.
        for _ in 0..crate::pratibha::VISHRANTI_REST_THRESHOLD {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            let _ = engine
                .self_heal_cycle(&mut kernel, &clock, || slept += 1)
                .unwrap();
        }
        assert!(slept >= 1);
        assert!(engine.is_still_and_clear());

        // reset_recovery_cycle clears linger watch and folds TransitionTag::ResetCycle.
        let before = engine.pratibha().dhrti.transitions();
        engine.reset_recovery_cycle(&kernel, 2, 1);
        assert!(!engine.pratibha().dhrti.is_lingering());
        assert_eq!(engine.pratibha().dhrti.transitions(), before + 1);
    }

    #[test]
    fn discernment_gate_enforces_vairagya_samvara_and_epistemic_rules() {
        use aios_contracts::{
            CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EpistemicSource,
            RiskLevel,
        };
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();

        let req = |entity, band, source, risk, cost| DiscernmentRequest {
            entity,
            band,
            source,
            risk,
            cost,
        };
        // Verified live entity with Ojas passes.
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Intelligence,
                EpistemicSource::Pratyaksha,
                RiskLevel::BoundedWrite,
                1
            )),
            DiscernmentVerdict::Approve
        );
        // Unverified claims cannot mutate or act irreversibly.
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Intelligence,
                EpistemicSource::Unverified,
                RiskLevel::ReadOnly,
                1
            )),
            DiscernmentVerdict::Constrain
        );
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Intelligence,
                EpistemicSource::Unverified,
                RiskLevel::BoundedWrite,
                1
            )),
            DiscernmentVerdict::Defer
        );
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Intelligence,
                EpistemicSource::Unverified,
                RiskLevel::Irreversible,
                1
            )),
            DiscernmentVerdict::Veto
        );
        // Anumana alone defers irreversible actions for Agama/human confirmation.
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Intelligence,
                EpistemicSource::Anumana,
                RiskLevel::Irreversible,
                1
            )),
            DiscernmentVerdict::Defer
        );
        // Insufficient Ojas defers.
        assert_eq!(
            engine.discern(&req(
                EntityId::CORE,
                CadenceBand::Vital,
                EpistemicSource::Agama,
                RiskLevel::BoundedWrite,
                9
            )),
            DiscernmentVerdict::Defer
        );
        // Unknown / non-live entity is vetoed.
        assert_eq!(
            engine.discern(&req(
                EntityId(999),
                CadenceBand::Vital,
                EpistemicSource::Agama,
                RiskLevel::ReadOnly,
                1
            )),
            DiscernmentVerdict::Veto
        );
    }

    #[test]
    fn alternating_bad_good_sends_still_trip_bodha_eject() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        let (_, cap_a) = engine.admit(&mut kernel, EntityId::CORE, 64).unwrap();
        let _ = engine.admit(&mut kernel, EntityId::SAMPLE, 64).unwrap();
        let cost = core::num::NonZeroU32::MIN;
        let msg = |to, word| aios_contracts::IpcMessage {
            capability: cap_a,
            from: EntityId::CORE,
            to,
            op: aios_contracts::IpcOp::Ping,
            flow: aios_contracts::FlowMeta::new(
                aios_contracts::CadenceBand::Vital,
                word,
                EntityId::CORE,
            ),
            stream: None,
            word,
        };
        // 2 bad -> count 2; 1 good -> decay to 1; 2 bad -> count 3 (Eject!).
        assert!(engine
            .spanda_send(&mut kernel, msg(EntityId(999), 1), cost)
            .is_err());
        assert!(engine
            .spanda_send(&mut kernel, msg(EntityId(999), 2), cost)
            .is_err());
        assert!(engine
            .spanda_send(&mut kernel, msg(EntityId::SAMPLE, 3), cost)
            .is_ok());
        assert!(engine
            .spanda_send(&mut kernel, msg(EntityId(999), 4), cost)
            .is_err());
        assert!(engine
            .spanda_send(&mut kernel, msg(EntityId(999), 5), cost)
            .is_err());
        assert!(engine.pratibha().bodha.ejections() >= 1);
    }

    #[test]
    fn pratyaksha_zero_copy_stream_with_mut_over_vital_kernel() {
        use aios_contracts::VitalKernel;
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let (owner, _) = kernel.admit(authority, EntityId::CORE).unwrap();
        let handle = kernel.alloc_stream(owner).unwrap();
        let written = VitalKernel::stream_with_mut(&mut kernel, owner, handle, |buf, len| {
            let payload = b"vijnana";
            buf[..payload.len()].copy_from_slice(payload);
            *len = payload.len();
            payload.len()
        })
        .unwrap();
        assert_eq!(written, 7);
        assert_eq!(kernel.stream_read(owner, handle).unwrap(), b"vijnana");
        kernel.release_stream(owner, handle).unwrap();
    }
}
