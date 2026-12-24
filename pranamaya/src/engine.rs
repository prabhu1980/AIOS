//! Living Prāṇamaya engine. Host tests and UEFI boot share `spanda_tick`.

use core::num::NonZeroU32;

use aios_contracts::{
    BootSlot, CadenceBand, CapabilityHandle, EntityId, IpcMessage, LadderOutcome, RecoveryRung,
    RingError, Signal, SlotHealth,
};

use crate::apana::{Apana, SlotSnapshot};
use crate::clock::OjasClock;
use crate::ids;
use crate::kernel_api::VitalKernel;
use crate::prana::{Prana, PranaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
use crate::samana::{DispatchDecision, Samana, SamanaError, Work};
use crate::udana::{FaultKind, Udana, VitalEntity};
use crate::upaprana::{DevadattaCue, IrritantKind, KrkaraAlert, TransitionTag, Upaprana};
use crate::vyana::{circulate, DriverKind, IsolatedDriver};

/// Failure on a guarded Prāṇa-over-Ānandamaya flow call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FlowError {
    /// Rejected by Prāṇamaya (`Ojas`, liveness, quarantine, or missing binding).
    Vital(PranaError),
    /// Rejected or empty on Ānandamaya's ring.
    Ring(RingError),
}

/// Serial console used by the vital loop.
pub trait VitalConsole {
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
    /// Restorative or stillness cue emitted by Devadatta, if any.
    pub devadatta: Option<DevadattaCue>,
    /// Count of live entities exhibiting `Ojas` hunger or heartbeat thirst alerts.
    pub deficits: u8,
}

/// Ekādaśa housekeeping cadence re-exported from [`crate::apana`].
pub use crate::apana::CYCLE_CADENCE;

/// Stateful vital engine.
pub struct VitalEngine<C: Copy, A: Copy> {
    authority: A,
    prana: Prana,
    apana: Apana,
    samana: Samana,
    udana: Udana,
    upaprana: Upaprana,
    registry: [Option<Bound<C>>; MAX_ADMITTED],
    pending_containment: [Option<EntityId>; MAX_ADMITTED],
    serial: IsolatedDriver,
    virtio: IsolatedDriver,
    sample: VitalEntity,
    fallback: VitalEntity,
    ticks_run: u32,
}

impl<C: Copy, A: Copy> VitalEngine<C, A> {
    /// Creates an engine around a boot-minted authority.
    pub fn new(authority: A) -> Self {
        Self {
            authority,
            prana: Prana::new(),
            apana: Apana::new(),
            samana: Samana::new(),
            udana: Udana::new(2, 1),
            upaprana: Upaprana::new(),
            registry: [None; MAX_ADMITTED],
            pending_containment: [None; MAX_ADMITTED],
            serial: IsolatedDriver::new(DriverKind::Serial),
            virtio: IsolatedDriver::new(DriverKind::Virtio),
            sample: VitalEntity::new(EntityId::SAMPLE),
            fallback: VitalEntity::new(ids::FALLBACK),
            ticks_run: 0,
        }
    }

    /// Read-only view of the five Upaprāṇas.
    pub const fn upaprana(&self) -> &Upaprana {
        &self.upaprana
    }

    /// Mutable access to the five Upaprāṇas.
    pub fn upaprana_mut(&mut self) -> &mut Upaprana {
        &mut self.upaprana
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
    ) -> Result<(C, CapabilityHandle), PranaError> {
        if self.apana.admission_frozen() || self.apana.is_quarantined(entity) {
            return Err(PranaError::Quarantined);
        }
        if let Some(existing) = self.caller(entity) {
            if kernel.caller_is_live(existing.0) && self.prana.is_admitted(entity) {
                return Ok(existing);
            }
            self.forget(entity);
        }
        if kernel.is_admitted(entity) {
            return Err(PranaError::Duplicate);
        }
        let Some((caller, cap)) = kernel.admit(self.authority, entity) else {
            return Err(PranaError::Full);
        };
        if let Err(error) = self.prana.admit(entity, energy) {
            let _ = kernel.revoke_entity(self.authority, entity);
            return Err(error);
        }
        if !self.remember(entity, caller, cap) {
            let _ = self
                .apana
                .release_both(kernel, self.authority, &mut self.prana, entity);
            return Err(PranaError::Full);
        }
        self.upaprana.dhananjaya.record_transition(
            TransitionTag::Admit,
            entity,
            self.prana.now(),
            kernel
                .holder_slots_in_use()
                .saturating_add(kernel.capability_slots_in_use())
                .saturating_add(kernel.stream_slots_in_use()),
        );
        Ok((caller, cap))
    }

    /// Queues work for a later pulse, feeding Samāna saturation directly to Nāga.
    pub fn submit_work(&mut self, work: Work) -> Result<(), crate::samana::SamanaError> {
        let band = work.band;
        match self.samana.enqueue(work) {
            Ok(()) => {
                if self.samana.backpressure(band) == aios_contracts::Backpressure::Clear {
                    self.upaprana.naga.observe_clear(band);
                }
                Ok(())
            }
            Err(err) => {
                if err == SamanaError::Backpressure {
                    let _ = self.upaprana.naga.observe_pressure(band, true);
                }
                Err(err)
            }
        }
    }

    /// Records a heartbeat at the trusted clock.
    pub fn record_heartbeat<T: OjasClock>(
        &mut self,
        entity: EntityId,
        clock: &T,
    ) -> Result<(), PranaError> {
        self.prana.advance_clock(clock.now())?;
        let res = self.prana.heartbeat(entity, clock.now());
        if res == Err(PranaError::InvalidTick) {
            let _ = self
                .upaprana
                .krkara
                .record_irritant(entity, IrritantKind::BadTick);
        }
        res
    }

    /// Restores Ojas budgets for the next epoch.
    pub fn refill_ojas(&mut self) {
        self.prana.refill_epoch();
    }

    /// Begins a fresh recovery cycle after `Śānta` stillness while preserving the
    /// *bīja* boot-slot ledger and folding `TransitionTag::ResetCycle` into Dhanañjaya.
    pub fn reset_recovery_cycle<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &K,
        retry_budget: u8,
        restart_budget: u8,
    ) {
        self.udana.reset_cycle(retry_budget, restart_budget);
        self.upaprana.dhananjaya.resume_from_linger();
        self.upaprana.dhananjaya.record_transition(
            TransitionTag::ResetCycle,
            EntityId(0),
            self.prana.now(),
            kernel
                .holder_slots_in_use()
                .saturating_add(kernel.capability_slots_in_use())
                .saturating_add(kernel.stream_slots_in_use()),
        );
    }

    /// Runs Udāna for `entity`/`fallback` on the unified vital clock.
    pub fn request_recovery<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: &mut VitalEntity,
        fallback: &mut VitalEntity,
    ) -> LadderOutcome {
        let entity_id = entity.id();
        let fallback_id = fallback.id();
        if !entity.is_healthy() && self.udana.is_backoff_gated(entity_id, self.prana.now()) {
            return LadderOutcome::Escalate(RecoveryRung::Retry);
        }
        let mut tick = self.prana.now();
        let mut outcome = LadderOutcome::Escalate(RecoveryRung::Retry);
        for _ in 0..5 {
            let report = self.udana.heal_report(crate::udana::HealRequest {
                kernel,
                authority: self.authority,
                prana: &mut self.prana,
                apana: &mut self.apana,
                entity,
                fallback,
                clock: &mut tick,
            });
            if matches!(
                report.outcome,
                LadderOutcome::Degraded | LadderOutcome::Santa
            ) || self.apana.is_quarantined(entity_id)
            {
                self.forget(entity_id);
            }
            if let Some((caller, cap)) = report.restarted {
                self.forget(entity_id);
                if !self.remember(entity_id, caller, cap) {
                    let _ =
                        self.apana
                            .release_both(kernel, self.authority, &mut self.prana, entity_id);
                    outcome = LadderOutcome::Escalate(RecoveryRung::Restart);
                    break;
                }
            }
            if report.outcome == LadderOutcome::Degraded {
                if let Some((caller, cap)) = report.fallback {
                    if !self.remember(fallback_id, caller, cap) {
                        let _ = self.apana.release_both(
                            kernel,
                            self.authority,
                            &mut self.prana,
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
                    let _ = self.apana.release_both(
                        kernel,
                        self.authority,
                        &mut self.prana,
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
        self.udana.record_backoff(entity_id, outcome, tick);
        let holders = kernel.holder_slots_in_use();
        let caps = kernel.capability_slots_in_use();
        let streams = kernel.stream_slots_in_use();
        let slot_sum = holders.saturating_add(caps).saturating_add(streams);
        if self.udana.last_rung() == RecoveryRung::AbRollback {
            self.upaprana.dhananjaya.record_transition(
                TransitionTag::RollbackVerdict,
                entity_id,
                tick,
                slot_sum,
            );
        }
        self.upaprana.dhananjaya.record_transition(
            TransitionTag::Recovery,
            entity_id,
            tick,
            slot_sum,
        );
        if outcome == LadderOutcome::Santa {
            let _ = self
                .upaprana
                .dhananjaya
                .begin_linger(tick, holders, caps, streams);
        }
        outcome
    }

    /// Earliest trusted tick at which the next backoff-gated recovery retry may proceed (Kāla).
    pub const fn recovery_ready_at(&self) -> u64 {
        self.udana.recovery_ready_at()
    }

    /// True once `tick` has reached the retained recovery backoff deadline.
    pub const fn recovery_ready(&self, tick: u64) -> bool {
        self.udana.recovery_ready(tick)
    }

    /// Sends IPC through Prāṇamaya's `Ojas` + Upaprāṇa gates so runaway flow never floods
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
        if self.apana.is_quarantined(sender) {
            return Err(FlowError::Vital(PranaError::Quarantined));
        }
        let band = message.flow.cadence_band;
        let calm = self.upaprana.is_calm();
        if !calm {
            // Nāga sheds saturated Background before touching L1 or charging Ojas.
            if self.upaprana.naga.should_shed_background(band) {
                return Err(FlowError::Ring(RingError::Full));
            }
            // Kūrma shutters only true fault/storm offenders (never tripped by Background spill).
            if self.upaprana.kurma.is_shuttered(sender, self.prana.now()) {
                return Err(FlowError::Vital(PranaError::Shuttered));
            }
        }
        let (caller, _) = self
            .caller(sender)
            .ok_or(FlowError::Vital(PranaError::Unknown))?;
        self.prana.charge(sender, cost).map_err(FlowError::Vital)?;
        match kernel.ipc_send(caller, message) {
            Ok(trace) => {
                if !calm {
                    self.upaprana.naga.observe_clear(band);
                    self.upaprana.krkara.clear(sender);
                }
                Ok(trace)
            }
            Err(err) => {
                self.prana.refund(sender, cost);
                match err {
                    RingError::Full => {
                        let _ = self.upaprana.naga.observe_pressure(band, true);
                        // Keep Background pressure inside Nāga so Reflex stays open.
                        if !matches!(band, CadenceBand::Background) {
                            let _ = self.upaprana.kurma.record_glitch(sender, self.prana.now());
                        }
                    }
                    RingError::Invalid => {
                        if matches!(
                            self.upaprana
                                .krkara
                                .record_irritant(sender, IrritantKind::Rejected),
                            KrkaraAlert::Eject { .. }
                        ) {
                            let _ = self.upaprana.kurma.record_glitch(sender, self.prana.now());
                        }
                    }
                    _ => {}
                }
                Err(FlowError::Ring(err))
            }
        }
    }

    /// Receives one signal from L1 using Samāna's burst-fairness policy directly over
    /// `pending_mask` + `ipc_recv_band` (zero duplicate queues).
    /// Draining a `Background` signal automatically relieves any Nāga pressure latch.
    #[inline]
    pub fn spanda_recv<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &mut K,
        entity: EntityId,
    ) -> Result<Signal, FlowError> {
        if self.apana.is_quarantined(entity) {
            return Err(FlowError::Vital(PranaError::Quarantined));
        }
        if !self.prana.is_live(entity) {
            return Err(FlowError::Vital(PranaError::Dead));
        }
        let (caller, cap) = self
            .caller(entity)
            .ok_or(FlowError::Vital(PranaError::Unknown))?;
        let mask = kernel.pending_mask(entity);
        let band = self
            .samana
            .peek_band_from_mask(mask)
            .ok_or(FlowError::Ring(RingError::Empty))?;
        let signal = kernel
            .ipc_recv_band(caller, cap, band)
            .map_err(FlowError::Ring)?;
        self.samana.note_band_dispatch(band);
        if self.upaprana.naga.pressured_mask() != 0 {
            self.upaprana.naga.observe_clear(band);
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
            .apana
            .quarantine(kernel, self.authority, &mut self.prana, entity)
        {
            Ok(()) | Err(crate::apana::ApanaError::QuarantineFull) => {
                self.clear_pending_containment(entity);
                self.forget(entity);
                self.upaprana.dhananjaya.record_transition(
                    TransitionTag::Quarantine,
                    entity,
                    self.prana.now(),
                    slot_sum,
                );
                true
            }
            Err(crate::apana::ApanaError::RevokeFailed) => {
                self.remember_pending_containment(entity);
                let _ = self.upaprana.kurma.record_glitch(entity, self.prana.now());
                self.upaprana.dhananjaya.record_transition(
                    TransitionTag::ContainmentFailed,
                    entity,
                    self.prana.now(),
                    slot_sum,
                );
                false
            }
        }
    }

    /// One living pulse: clock, liveness, scheduled dispatch with Ojas.
    pub fn spanda_tick<K: VitalKernel<Caller = C, Authority = A>, T: OjasClock>(
        &mut self,
        kernel: &mut K,
        clock: &T,
    ) -> Result<SpandaReport, PranaError> {
        let tick = clock.now();
        self.prana.advance_clock(tick)?;
        let _ = self.upaprana.kurma.poll_reopen(tick);
        let mut containment_failed = false;
        let pending = self.pending_containment;
        for entity in pending.iter().flatten() {
            if !self.contain_expired(kernel, *entity) {
                containment_failed = true;
            }
        }
        let expired = self.prana.probe();
        for entity in expired.iter().flatten() {
            if !self.contain_expired(kernel, *entity) {
                containment_failed = true;
            }
        }
        if containment_failed {
            return Err(PranaError::ContainmentFailed);
        }
        let dispatched = {
            let apana = &self.apana;
            let prana = &self.prana;
            match self.samana.dispatch_where(|work| {
                if apana.is_quarantined(work.entity)
                    || !prana.is_admitted(work.entity)
                    || !prana.is_live(work.entity)
                    || work.cost.get() > prana.energy_budget(work.entity).unwrap_or(0)
                {
                    DispatchDecision::Drop
                } else if prana.energy_remaining(work.entity).unwrap_or(0) < work.cost.get() {
                    DispatchDecision::Defer
                } else {
                    DispatchDecision::Run
                }
            }) {
                Ok(work) => {
                    self.prana.charge(work.entity, work.cost)?;
                    Some(work)
                }
                Err(SamanaError::Deferred) => return Err(PranaError::Starved),
                Err(_) => None,
            }
        };
        self.ticks_run = self.ticks_run.saturating_add(1);
        let _ = self.apana.note_pulse(self.ticks_run);
        let mut deficits = 0u8;
        let krkara = &mut self.upaprana.krkara;
        self.prana.scan_live(|entity, rem, budget, last_hb| {
            if krkara
                .check_deficit(entity, rem, budget, last_hb, tick, HEARTBEAT_TIMEOUT)
                .is_some()
            {
                deficits = deficits.saturating_add(1);
            }
        });
        let devadatta = self.upaprana.devadatta.observe_pulse(dispatched.is_some());
        Ok(SpandaReport {
            tick,
            dispatched: dispatched.map(|work| work.band),
            work: dispatched,
            devadatta,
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
    /// on Devadatta's *Ekādaśa* stretch (11 active pulses), and yields into Ānandamaya
    /// stillness (`enter_stillness`, e.g. `stillness::idle_once`) once quiet and clear.
    pub fn self_heal_cycle<K: VitalKernel<Caller = C, Authority = A>, T: OjasClock>(
        &mut self,
        kernel: &mut K,
        clock: &T,
        mut enter_stillness: impl FnMut(),
    ) -> Result<SpandaReport, PranaError> {
        let report = self.spanda_tick(kernel, clock)?;
        if report.devadatta == Some(DevadattaCue::RefreshEpoch) {
            self.refill_ojas();
        }
        if report.work.is_none()
            && !self.has_pending_signals(kernel)
            && self.upaprana.devadatta.ready_for_stillness()
        {
            enter_stillness();
        }
        Ok(report)
    }

    fn forget(&mut self, entity: EntityId) {
        self.upaprana.forget_entity(entity);
        if let Some(index) = self
            .registry
            .iter()
            .position(|bound| bound.map(|item| item.entity) == Some(entity))
        {
            self.registry[index] = None;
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
pub fn run_vital_loop<Out: VitalConsole, K: VitalKernel, T: AdvanceClock>(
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
    let mut engine = VitalEngine::new(authority);
    engine.remember(EntityId::CORE, core, core_cap);
    engine.remember(EntityId::SAMPLE, sample, sample_cap);
    if engine.prana.admit(EntityId::CORE, DEFAULT_ENERGY).is_err()
        || engine
            .prana
            .admit(EntityId::SAMPLE, DEFAULT_ENERGY)
            .is_err()
    {
        return fail(console, "pranamaya failed: prana bind");
    }

    if !prove_admission(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("prana: admission bounded");

    if engine.prana.advance_clock(clock.now()).is_err()
        || engine
            .prana
            .heartbeat(EntityId::SAMPLE, clock.now())
            .is_err()
    {
        return fail(console, "pranamaya failed: heartbeat");
    }
    if engine.spanda_tick(kernel, clock).is_err() {
        return fail(console, "pranamaya failed: first spanda");
    }
    console.writeln("prana: heartbeat live");

    if !prove_ojas(console, &mut engine) {
        return false;
    }
    console.writeln("prana: energy budget enforced");

    if !prove_samana(console, &mut engine, kernel, clock) {
        return false;
    }
    console.writeln("samana: cadence balance ok");

    if !prove_vyana(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("vyana: isolated circulation ok");

    if !prove_apana(console, &mut engine, kernel) {
        return false;
    }
    console.writeln("apana: quarantine clean");

    if !prove_udana(console, &mut engine, kernel, clock) {
        return false;
    }

    console.writeln("pranamaya: health verified");
    console.writeln("AIOS status: pranamaya vital sheath healthy");
    true
}

/// Clock that the vital loop may advance.
pub trait AdvanceClock: OjasClock {
    /// Advances one tick.
    fn advance(&mut self);
}

impl AdvanceClock for crate::clock::StepClock {
    fn advance(&mut self) {
        crate::clock::StepClock::advance(self);
    }
}

fn fail<C: VitalConsole>(console: &mut C, reason: &str) -> bool {
    console.writeln(reason);
    false
}

fn prove_admission<
    Out: VitalConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
    kernel: &mut K,
) -> bool {
    let mut next = 100u64;
    while engine.prana.admitted_count() < MAX_ADMITTED {
        if engine.prana.admit(EntityId(next), DEFAULT_ENERGY).is_err() {
            return fail(console, "pranamaya failed: prana fill");
        }
        next += 1;
    }
    if engine.prana.admit(EntityId(999), DEFAULT_ENERGY) != Err(PranaError::Full) {
        return fail(console, "pranamaya failed: admission unbounded");
    }
    for id in 100..next {
        engine.prana.release(EntityId(id));
    }
    let _ = kernel;
    true
}

fn prove_ojas<Out: VitalConsole, C: Copy, A: Copy>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
) -> bool {
    if engine.prana.admit(EntityId(50), 2).is_err() {
        return fail(console, "pranamaya failed: ojas admit");
    }
    let cost = NonZeroU32::MIN;
    if engine.prana.charge(EntityId(50), cost).is_err()
        || engine.prana.charge(EntityId(50), cost).is_err()
    {
        return fail(console, "pranamaya failed: ojas charge");
    }
    if engine.prana.charge(EntityId(50), cost) != Err(PranaError::Starved) {
        return fail(console, "pranamaya failed: monopoly allowed");
    }
    engine.prana.release(EntityId(50));
    engine.prana.refill_epoch();
    true
}

fn prove_samana<
    Out: VitalConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
    T: AdvanceClock,
>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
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
            return fail(console, "pranamaya failed: reflex enqueue");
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
        return fail(console, "pranamaya failed: lower enqueue");
    }
    let mut saw_background = false;
    let mut saw_intelligence = false;
    for _ in 0..12 {
        clock.advance();
        if engine.record_heartbeat(EntityId::SAMPLE, clock).is_err()
            || engine.record_heartbeat(EntityId::CORE, clock).is_err()
        {
            return fail(console, "pranamaya failed: samana heartbeat");
        }
        match engine.spanda_tick(kernel, clock) {
            Ok(report) => match report.work.map(|work| work.band) {
                Some(CadenceBand::Background) => saw_background = true,
                Some(CadenceBand::Intelligence) => saw_intelligence = true,
                Some(CadenceBand::Reflex) | Some(CadenceBand::Vital) | None => {}
            },
            Err(_) => return fail(console, "pranamaya failed: samana tick"),
        }
        engine.refill_ojas();
    }
    if !saw_background || !saw_intelligence {
        return fail(console, "pranamaya failed: lower band starved");
    }
    true
}

fn prove_vyana<Out: VitalConsole, C: Copy, A: Copy, K: VitalKernel<Caller = C, Authority = A>>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
    kernel: &mut K,
) -> bool {
    if engine.serial.serial_write(b"serial-ok").is_err()
        || engine.virtio.virtio_submit(b"virtio-ok").is_err()
    {
        return fail(console, "pranamaya failed: driver io");
    }
    if engine.admit(kernel, ids::VIRTIO, DEFAULT_ENERGY).is_err()
        || engine
            .admit(kernel, EntityId::AUDIT, DEFAULT_ENERGY)
            .is_err()
    {
        return fail(console, "pranamaya failed: vyana admit");
    }
    let Some((producer, _)) = engine.caller(ids::VIRTIO) else {
        return fail(console, "pranamaya failed: virtio caller");
    };
    let Some((consumer, _)) = engine.caller(EntityId::CORE) else {
        return fail(console, "pranamaya failed: core caller");
    };
    let Some((unrelated, _)) = engine.caller(EntityId::AUDIT) else {
        return fail(console, "pranamaya failed: audit caller");
    };
    let before = SlotSnapshot::capture(kernel);
    if circulate(kernel, producer, consumer, unrelated, b"vyana-circulate").is_err() {
        return fail(console, "pranamaya failed: circulation");
    }
    if SlotSnapshot::capture(kernel).streams != before.streams {
        return fail(console, "pranamaya failed: circulation leak");
    }
    // Ordinary circulation must reuse the live CORE caller.
    if engine
        .admit(kernel, EntityId::CORE, DEFAULT_ENERGY)
        .is_err()
    {
        return fail(console, "pranamaya failed: destructive readmit");
    }
    engine.virtio.quarantine();
    if engine.virtio.virtio_submit(b"late").is_ok() {
        return fail(console, "pranamaya failed: quarantined driver served");
    }
    true
}

fn prove_apana<Out: VitalConsole, C: Copy, A: Copy, K: VitalKernel<Caller = C, Authority = A>>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
    kernel: &mut K,
) -> bool {
    if engine.admit(kernel, ids::BLOCK, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: block admit");
    }
    let before = SlotSnapshot::capture(kernel);
    if engine
        .apana
        .quarantine(kernel, engine.authority, &mut engine.prana, ids::BLOCK)
        .is_err()
    {
        return fail(console, "pranamaya failed: quarantine");
    }
    engine.forget(ids::BLOCK);
    if engine.caller(ids::BLOCK).is_some() {
        return fail(console, "pranamaya failed: stale caller");
    }
    if kernel.is_admitted(ids::BLOCK) || kernel.pending_len(ids::BLOCK) != 0 {
        return fail(console, "pranamaya failed: quarantine leak");
    }
    if kernel.holder_slots_in_use() + 1 != before.holders {
        return fail(console, "pranamaya failed: holder leak");
    }
    if !matches!(
        engine.admit(kernel, ids::BLOCK, DEFAULT_ENERGY),
        Err(PranaError::Quarantined)
    ) {
        return fail(console, "pranamaya failed: quarantined readmit");
    }
    true
}

fn prove_udana<
    Out: VitalConsole,
    C: Copy,
    A: Copy,
    K: VitalKernel<Caller = C, Authority = A>,
    T: AdvanceClock,
>(
    console: &mut Out,
    engine: &mut VitalEngine<C, A>,
    kernel: &mut K,
    clock: &mut T,
) -> bool {
    console.writeln("udana: fault injected");
    let _ = clock;

    engine.sample.inject(FaultKind::Transient);
    engine.udana = Udana::new(2, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback)
        != LadderOutcome::Recovered(RecoveryRung::Retry)
    {
        return fail(console, "pranamaya failed: rung 1");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    console.writeln("udana: rung 1 retry");

    engine.sample.inject(FaultKind::Persistent);
    engine.udana = Udana::new(1, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback)
        != LadderOutcome::Recovered(RecoveryRung::Restart)
    {
        return fail(console, "pranamaya failed: rung 2");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    if engine.caller(EntityId::SAMPLE).is_none() {
        return fail(console, "pranamaya failed: restart caller");
    }
    console.writeln("udana: rung 2 restart");

    engine.sample.inject(FaultKind::Fatal);
    engine.udana = Udana::new(1, 1);
    engine.fallback = VitalEntity::new(ids::FALLBACK);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback) != LadderOutcome::Degraded {
        return fail(console, "pranamaya failed: rung 3");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    engine.forget(EntityId::SAMPLE);
    console.writeln("udana: rung 3 quarantine fallback");

    let mut serial = VitalEntity::new(ids::SERIAL);
    let mut fallback = VitalEntity::new(ids::FALLBACK);
    fallback.inject(FaultKind::Fatal);
    if engine.admit(kernel, ids::SERIAL, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: rung4 admit");
    }
    serial.inject(FaultKind::Systemic);
    let mut udana = Udana::new(1, 1);
    udana.slots_mut().record(BootSlot::A, SlotHealth::Unhealthy);
    udana.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
    let mut tick = engine.prana.now();
    if udana.heal(crate::udana::HealRequest {
        kernel,
        authority: engine.authority,
        prana: &mut engine.prana,
        apana: &mut engine.apana,
        entity: &mut serial,
        fallback: &mut fallback,
        clock: &mut tick,
    }) != LadderOutcome::Rollback(BootSlot::B)
    {
        return fail(console, "pranamaya failed: rung 4");
    }
    let _ = tick;
    engine.forget(ids::SERIAL);
    console.writeln("udana: rung 4 ab rollback verdict");

    let mut clock_entity = VitalEntity::new(ids::CLOCK);
    let mut entropy = VitalEntity::new(ids::ENTROPY);
    entropy.inject(FaultKind::Fatal);
    if engine.admit(kernel, ids::CLOCK, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: rung5 admit");
    }
    clock_entity.inject(FaultKind::Systemic);
    let mut udana = Udana::new(1, 1);
    udana.slots_mut().record(BootSlot::A, SlotHealth::Unhealthy);
    udana.slots_mut().record(BootSlot::B, SlotHealth::Unhealthy);
    let mut tick = engine.prana.now();
    if udana.heal(crate::udana::HealRequest {
        kernel,
        authority: engine.authority,
        prana: &mut engine.prana,
        apana: &mut engine.apana,
        entity: &mut clock_entity,
        fallback: &mut entropy,
        clock: &mut tick,
    }) != LadderOutcome::Santa
        || !udana.in_santa()
    {
        return fail(console, "pranamaya failed: rung 5");
    }
    let _ = tick;
    engine.forget(ids::CLOCK);
    console.writeln("udana: rung 5 santa");
    true
}

#[cfg(test)]
mod tests {
    use super::{run_vital_loop, BoundCallers, VitalConsole, VitalEngine};
    use crate::clock::StepClock;
    use aios_contracts::EntityId;
    use aios_kernel::Kernel;

    struct Log {
        text: std::string::String,
    }

    impl VitalConsole for Log {
        fn writeln(&mut self, text: &str) {
            self.text.push_str(text);
            self.text.push('\n');
        }
    }

    #[test]
    fn living_engine_reuses_callers_and_runs_spanda() {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let (core, core_cap) = raw.admit(authority, EntityId::CORE).unwrap();
        let (sample, sample_cap) = raw.admit(authority, EntityId::SAMPLE).unwrap();
        let mut kernel = raw;
        let mut engine =
            VitalEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        engine.remember(EntityId::CORE, core, core_cap);
        engine.prana.admit(EntityId::CORE, 8).unwrap();
        let reused = engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        assert_eq!(reused.0, core);
        let mut clock = StepClock::new(1);
        engine.prana.advance_clock(1).unwrap();
        engine.prana.heartbeat(EntityId::CORE, 1).unwrap();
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
            VitalEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        engine.remember(EntityId::CORE, core, core_cap);
        engine.remember(EntityId::SAMPLE, sample, sample_cap);
        engine.prana.admit(EntityId::CORE, 8).unwrap();
        engine.prana.admit(EntityId::SAMPLE, 8).unwrap();
        let cost = core::num::NonZeroU32::new(1).unwrap();
        engine
            .submit_work(crate::samana::Work {
                entity: EntityId(99),
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::samana::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::samana::Work {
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
            VitalEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        engine
            .submit_work(crate::samana::Work {
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost: core::num::NonZeroU32::new(1).unwrap(),
            })
            .unwrap();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        let first = engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert_eq!(first.work.unwrap().entity, EntityId::SAMPLE);

        engine.sample.inject(crate::udana::FaultKind::Transient);
        engine.udana = crate::udana::Udana::new(2, 1);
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
            !matches!(second, Err(crate::prana::PranaError::ClockRegression)),
            "{second:?}"
        );
        assert!(second.is_ok(), "{second:?}");
    }

    #[test]
    fn persistent_fault_restart_dispatches_with_replacement_caller() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine =
            VitalEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        let (original, _) = engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        engine
            .submit_work(crate::samana::Work {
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

        engine.sample.inject(crate::udana::FaultKind::Persistent);
        engine.udana = crate::udana::Udana::new(0, 1);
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
            .submit_work(crate::samana::Work {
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
            VitalEngine::<aios_kernel::CallerContext, aios_kernel::VitalityAuthority>::new(
                authority,
            );
        let mut clock = StepClock::new(1);
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        for id in 0..12u64 {
            engine
                .apana
                .quarantine(
                    &mut kernel,
                    engine.authority,
                    &mut engine.prana,
                    EntityId(400 + id),
                )
                .unwrap();
        }
        assert!(engine.apana.is_full());
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        for _ in 0..6 {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        }
        let expired = engine.spanda_tick(&mut kernel, &clock);
        assert!(expired.is_ok(), "{expired:?}");
        assert!(engine.apana.is_admission_frozen());
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        engine
            .submit_work(crate::samana::Work {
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
    fn vital_loop_proves_panca_pranas() {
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
            run_vital_loop(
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
        assert!(log.text.contains("udana: rung 5 santa"));
        assert!(log.text.contains("pranamaya: health verified"));
    }

    #[test]
    fn spanda_send_shields_l1_and_refunds_on_full() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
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
            Err(super::FlowError::Vital(crate::prana::PranaError::Starved))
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
        assert_eq!(engine.prana.energy_remaining(EntityId::CORE), Some(2));
    }

    #[test]
    fn spanda_recv_drives_samana_fairness_directly_over_l1() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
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
        assert_eq!(saw_bg, Some(crate::samana::REFLEX_BURST as u64));
    }

    #[test]
    fn request_recovery_retains_kala_backoff_deadline() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
        engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        let mut sample = crate::udana::VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = crate::udana::VitalEntity::new(crate::ids::FALLBACK);
        sample.inject(crate::udana::FaultKind::Transient);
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
    fn ekadasa_cycle_unfreezes_apana_on_eleventh_pulse() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
        for id in 0..12u64 {
            engine
                .apana
                .quarantine(
                    &mut kernel,
                    authority,
                    &mut engine.prana,
                    EntityId(600 + id),
                )
                .unwrap();
        }
        assert!(engine
            .apana
            .quarantine(&mut kernel, authority, &mut engine.prana, EntityId(999))
            .is_err());
        assert!(engine.apana.is_admission_frozen());
        assert!(engine.apana.lift(EntityId(600)));
        let mut clock = StepClock::new(1);
        for _ in 0..(super::CYCLE_CADENCE - 1) {
            clock.advance();
            engine.spanda_tick(&mut kernel, &clock).unwrap();
            assert!(engine.apana.is_admission_frozen());
        }
        clock.advance();
        engine.spanda_tick(&mut kernel, &clock).unwrap();
        assert!(!engine.apana.is_admission_frozen());
        assert!(engine.apana.is_quarantined(EntityId(999)));
    }

    #[test]
    fn upaprana_protects_anandamaya_under_flood_and_irritants() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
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
        // Three Full rejections trip Naga ONLY (Reflex must stay open!).
        for i in 16..19u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId::SAMPLE, i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Full))
            );
        }
        assert!(engine.upaprana().naga.vents() >= 1);
        assert!(engine
            .upaprana()
            .naga
            .should_shed_background(aios_contracts::CadenceBand::Background));
        assert!(!engine.upaprana().kurma.has_shutters());
        // Proactive Background shed does NOT charge Ojas.
        let ojas_before = engine.prana.energy_remaining(EntityId::CORE);
        assert_eq!(
            engine.spanda_send(&mut kernel, bg(EntityId::SAMPLE, 19), cost),
            Err(super::FlowError::Ring(aios_contracts::RingError::Full))
        );
        assert_eq!(engine.prana.energy_remaining(EntityId::CORE), ojas_before);
        // Reflex lifeline stays wide open despite Background saturation!
        assert!(engine
            .spanda_send(&mut kernel, reflex(EntityId::SAMPLE, 20), cost)
            .is_ok());

        // Drain Reflex then Background: draining Background automatically clears Naga.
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
            .upaprana()
            .naga
            .is_pressured(aios_contracts::CadenceBand::Background));

        // Repeated invalid rejects escalate Krkara Eject -> Kurma shutter.
        for i in 0..crate::upaprana::KRKARA_SNEEZE_THRESHOLD as u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId(999), 30 + i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Invalid))
            );
        }
        assert_eq!(
            engine.upaprana().krkara.last_irritant(EntityId::CORE),
            Some(crate::upaprana::IrritantKind::Rejected)
        );
        assert_eq!(engine.upaprana().kurma.blinks(), 0);
        // Two more ejects trip Kurma (3rd glitch).
        for i in 0..2u64 {
            assert_eq!(
                engine.spanda_send(&mut kernel, bg(EntityId(999), 40 + i), cost),
                Err(super::FlowError::Ring(aios_contracts::RingError::Invalid))
            );
        }
        assert!(engine.upaprana().kurma.has_shutters());
        assert_eq!(
            engine.spanda_send(&mut kernel, reflex(EntityId::SAMPLE, 50), cost),
            Err(super::FlowError::Vital(crate::prana::PranaError::Shuttered))
        );

        // Advance past Kurma cooldown with quiet pulses: Kurma reopens, Devadatta grants stillness.
        let mut clock = StepClock::new(0);
        for _ in 0..crate::upaprana::KURMA_COOLDOWN_TICKS {
            clock.advance();
            let _ = engine.record_heartbeat(EntityId::CORE, &clock);
            let _ = engine.record_heartbeat(EntityId::SAMPLE, &clock);
            engine.spanda_tick(&mut kernel, &clock).unwrap();
        }
        assert!(!engine.upaprana().kurma.has_shutters());
        assert!(engine.upaprana().devadatta.ready_for_stillness());
        assert!(engine.upaprana().dhananjaya.transitions() >= 2);
    }

    #[test]
    fn self_heal_cycle_renews_ojas_and_enters_stillness() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = VitalEngine::new(authority);
        engine.admit(&mut kernel, EntityId::CORE, 16).unwrap();
        let mut clock = StepClock::new(0);
        let mut slept = 0u32;

        // Drive 11 active pulses (Ekadasa): last pulse triggers RefreshEpoch -> Ojas refilled.
        for _ in 0..crate::upaprana::DEVADATTA_STRETCH_CADENCE {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            engine
                .submit_work(crate::samana::Work {
                    entity: EntityId::CORE,
                    band: aios_contracts::CadenceBand::Vital,
                    cost: core::num::NonZeroU32::MIN,
                })
                .unwrap();
            let report = engine
                .self_heal_cycle(&mut kernel, &clock, || slept += 1)
                .unwrap();
            assert_eq!(slept, 0);
            if report.devadatta == Some(crate::upaprana::DevadattaCue::RefreshEpoch) {
                assert_eq!(engine.prana.energy_remaining(EntityId::CORE), Some(16));
            }
        }
        assert_eq!(engine.upaprana().devadatta.stretches(), 1);

        // Drain Ojas <= 25% and verify spanda_tick automatically raises Krkara deficit alert.
        engine
            .prana
            .charge(EntityId::CORE, core::num::NonZeroU32::new(13).unwrap())
            .unwrap();
        clock.advance();
        engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
        let report = engine
            .self_heal_cycle(&mut kernel, &clock, || slept += 1)
            .unwrap();
        assert!(report.deficits >= 1);

        // After 3 quiet pulses with empty L1 rings, self_heal_cycle yields to Anandamaya stillness.
        for _ in 0..crate::upaprana::DEVADATTA_REST_THRESHOLD {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            let _ = engine
                .self_heal_cycle(&mut kernel, &clock, || slept += 1)
                .unwrap();
        }
        assert!(slept >= 1);

        // reset_recovery_cycle clears linger watch and folds TransitionTag::ResetCycle.
        let before = engine.upaprana().dhananjaya.transitions();
        engine.reset_recovery_cycle(&kernel, 2, 1);
        assert!(!engine.upaprana().dhananjaya.is_lingering());
        assert_eq!(engine.upaprana().dhananjaya.transitions(), before + 1);
    }
}
