//! Living Vijñānamaya engine. Host tests and UEFI boot share `spanda_tick`.

use core::num::NonZeroU32;

use aios_contracts::device::{Backend, DeviceError, DeviceKind, EndpointRef};
use aios_contracts::{
    BootSlot, CadenceBand, CapabilityHandle, DiscernmentGate, DiscernmentRequest,
    DiscernmentVerdict, EntityId, EpistemicSource, IpcMessage, IpcOp, LadderOutcome, RecoveryRung,
    RingError, RiskLevel, Signal, SignalKind, SlotHealth,
};

use crate::ids;
use crate::kala::KalaClock;
use crate::kernel_api::VitalKernel;
use crate::niscaya::{DiscernedEntity, FaultKind, Niscaya};
use crate::pramana::{Pramana, PramanaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
use crate::pratibha::{BodhaAlert, IrritantKind, Pratibha, TransitionTag, VishrantiCue};
use crate::pratyaksha::circulate;
#[cfg(any(test, feature = "simulation"))]
use crate::pratyaksha::{DriverKind, IsolatedDriver};
use crate::vairagya::{SlotSnapshot, Vairagya};
use crate::viveka::{DispatchDecision, Rotation, Viveka, VivekaError, Work};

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
    probe: Option<Probe>,
    rotation: Rotation,
}

#[derive(Clone, Copy)]
struct Probe {
    generation: u32,
    peer: Option<EntityId>,
    pong: Option<(u64, u64)>,
}

/// One Spanda observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpandaReport {
    /// Trusted tick observed on this pulse.
    pub tick: u64,
    /// Newly expired entities contained during this pulse.
    pub expired: [Option<EntityId>; MAX_ADMITTED],
    /// Time in queue, distinct from CPU time running the selected item.
    pub wait_ticks: Option<u64>,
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

fn endpoint_slot(kind: DeviceKind) -> (usize, EntityId) {
    match kind {
        DeviceKind::Serial => (0, ids::SERIAL),
        DeviceKind::Block => (1, ids::BLOCK),
        DeviceKind::Clock => (2, ids::CLOCK),
        DeviceKind::Entropy => (3, ids::ENTROPY),
        DeviceKind::Virtio => (4, ids::VIRTIO),
    }
}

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
    // L2 keeps references and retirement epochs only. The runtime owns ports.
    endpoints: [Option<EndpointRef>; 5],
    retired: [u64; 5],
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
            endpoints: [None; 5],
            retired: [0; 5],
            sample: DiscernedEntity::new(EntityId::SAMPLE),
            fallback: DiscernedEntity::new(ids::FALLBACK),
            ticks_run: 0,
        }
    }

    /// Mirror the runtime's endpoint identity without taking ownership of I/O.
    pub fn bind_endpoint(&mut self, endpoint: EndpointRef) -> Result<(), DeviceError> {
        let (slot, id) = endpoint_slot(endpoint.kind);
        if endpoint.id != id {
            return Err(DeviceError::Invalid);
        }
        if endpoint.backend == Backend::Simulation && !cfg!(any(test, feature = "simulation")) {
            return Err(DeviceError::Unavailable);
        }
        if endpoint.generation <= self.retired[slot]
            || self.endpoints[slot]
                .is_some_and(|old| old != endpoint && old.generation >= endpoint.generation)
        {
            return Err(DeviceError::Stale);
        }
        self.endpoints[slot] = Some(endpoint);
        Ok(())
    }

    /// Snapshot only. The issuing port must still revalidate the current live grant.
    pub fn endpoint(&self, kind: DeviceKind) -> Option<EndpointRef> {
        self.endpoints[endpoint_slot(kind).0]
    }

    /// Retire only the named incarnation, ignoring delayed removal of a replaced port.
    pub fn unbind_endpoint(&mut self, endpoint: EndpointRef) -> bool {
        let slot = endpoint_slot(endpoint.kind).0;
        if self.endpoints[slot] != Some(endpoint) {
            return false;
        }
        self.endpoints[slot] = None;
        self.retired[slot] = endpoint.generation;
        true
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
                probe: None,
                rotation: Rotation::new(),
            });
            return true;
        }
        false
    }

    /// Looks up a supervisor-owned caller. Never re-admits.
    pub fn caller(&self, entity: EntityId) -> Option<(C, CapabilityHandle)> {
        self.binding(entity)
            .map(|bound| (bound.caller, bound.capability))
    }

    /// Current allowance; unknown or expired entities cannot spend.
    pub fn credits(&self, entity: EntityId) -> u32 {
        self.pramana.energy_remaining(entity).unwrap_or(0)
    }

    pub fn is_quarantined(&self, entity: EntityId) -> bool {
        self.vairagya.is_quarantined(entity)
    }

    /// Independent health evidence, separate from any individual service fault.
    pub fn record_slot_health(&mut self, slot: BootSlot, health: SlotHealth) {
        self.niscaya.slots_mut().record(slot, health);
    }

    pub fn awaiting_probe(&self, entity: EntityId) -> bool {
        self.binding(entity).is_some_and(|b| b.probe.is_some())
    }

    // remember updates an existing entity in place, so there is only one
    // binding per entity. Never cache a reference across a registry change.
    fn binding(&self, entity: EntityId) -> Option<&Bound<C>> {
        self.registry.iter().flatten().find(|b| b.entity == entity)
    }

    fn binding_mut(&mut self, entity: EntityId) -> Option<&mut Bound<C>> {
        self.registry
            .iter_mut()
            .flatten()
            .find(|b| b.entity == entity)
    }

    /// Only accept a fresh Pong actually received through the replacement binding.
    pub fn confirm_restart<K: VitalKernel<Caller = C, Authority = A>>(
        &mut self,
        kernel: &K,
        worker: &mut DiscernedEntity,
        reply: Signal,
        expected_trace: u64,
        expected_word: u64,
    ) -> bool {
        let now = self.pramana.now();
        let Some(bound) = self.binding_mut(worker.id()) else {
            return false;
        };
        let Some(probe) = bound.probe else {
            return false;
        };
        if probe.generation != worker.generation()
            || !kernel.caller_is_live(bound.caller)
            || reply.kind != SignalKind::Ipc(IpcOp::Pong)
            || reply.flow.source_entity != worker.id()
            || probe.peer != Some(reply.destination)
            || probe.pong != Some((expected_trace, expected_word))
            || reply.flow.trace_id != expected_trace
            || reply.word != expected_word
            || !worker.confirm_probe(now)
        {
            return false;
        }
        bound.probe = None;
        true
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
        // L1 can retire a caller before the supervisor observes the handoff.
        // Remove its energy record before minting the next generation.
        self.pramana.release(entity);
        self.clear_pending_containment(entity);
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
        match self.viveka.enqueue_at(work, self.pramana.now()) {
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

    /// Cancellation has a reserved direct path, including under queue pressure.
    pub fn cancel_work(&mut self, entity: EntityId, trace_id: u64) -> bool {
        self.viveka.cancel(entity, trace_id)
    }

    /// Records a heartbeat at the trusted clock.
    pub fn record_heartbeat<T: KalaClock>(
        &mut self,
        entity: EntityId,
        clock: &T,
    ) -> Result<(), PramanaError> {
        let tick = clock.now();
        self.pramana.advance_clock(tick)?;
        let res = self.pramana.heartbeat(entity, tick);
        if res == Err(PramanaError::InvalidTick) {
            let _ = self
                .pratibha
                .bodha
                .record_irritant(entity, IrritantKind::BadTick);
        }
        res
    }

    /// Explicit refill for the exhausted-budget test fixture only.
    #[cfg(test)]
    fn refill_ojas(&mut self) {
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
            if matches!(report.outcome, LadderOutcome::Waiting { .. }) {
                return report.outcome;
            }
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
                if let Some(bound) = self.binding_mut(entity_id) {
                    bound.probe = Some(Probe {
                        generation: entity.generation(),
                        peer: None,
                        pong: None,
                    });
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
        self.niscaya.clear_backoff(entity_id);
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
        let binding = self.binding(sender);
        if (message.op != IpcOp::Pong && binding.is_some_and(|b| b.probe.is_some()))
            || (message.op != IpcOp::Ping && self.awaiting_probe(message.to))
        {
            return Err(FlowError::Vital(PramanaError::Shuttered));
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
        let caller = binding
            .map(|b| b.caller)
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
        let bound = self
            .binding_mut(entity)
            .ok_or(FlowError::Vital(PramanaError::Unknown))?;
        let band = bound
            .rotation
            .peek(kernel.pending_mask(entity))
            .ok_or(FlowError::Ring(RingError::Empty))?;
        let signal = kernel
            .ipc_recv_band(bound.caller, bound.capability, band)
            .map_err(FlowError::Ring)?;
        bound.rotation.commit(band);
        // Track the actual delivered signals, not a caller-supplied trace or a queue position.
        match signal.kind {
            SignalKind::Ipc(IpcOp::Ping) => {
                if let Some(probe) = self.binding_mut(entity).and_then(|b| b.probe.as_mut()) {
                    probe.peer = Some(signal.flow.source_entity);
                    probe.pong = None;
                }
            }
            SignalKind::Ipc(IpcOp::Pong) => {
                if let Some(probe) = self
                    .binding_mut(signal.flow.source_entity)
                    .and_then(|b| b.probe.as_mut())
                {
                    if probe.peer == Some(entity) {
                        probe.pong = Some((signal.flow.trace_id, signal.word));
                    }
                }
            }
            _ => {}
        }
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
            let registry = &self.registry;
            match self.viveka.dispatch_where_at(tick, |work| {
                if vairagya.is_quarantined(work.entity)
                    || !pramana.is_admitted(work.entity)
                    || !pramana.is_live(work.entity)
                    || work.cost.get() > pramana.energy_budget(work.entity).unwrap_or(0)
                {
                    DispatchDecision::Drop
                } else if pramana.energy_remaining(work.entity).unwrap_or(0) < work.cost.get()
                    || registry
                        .iter()
                        .flatten()
                        .any(|b| b.entity == work.entity && b.probe.is_some())
                {
                    DispatchDecision::Defer
                } else {
                    DispatchDecision::Run
                }
            }) {
                Ok(work) => {
                    self.pramana.charge(work.entity, work.cost)?;
                    Some(work)
                }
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
            expired,
            wait_ticks: dispatched.map(|_| self.viveka.last_wait_ticks()),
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

    /// One self-healing cycle: elapsed time renews Ojas independently of active pulses.
    /// A bounded dispatch yields into Ānandamaya
    /// stillness (`enter_stillness`, e.g. `stillness::idle_once`) once quiet and clear.
    pub fn self_heal_cycle<K: VitalKernel<Caller = C, Authority = A>, T: KalaClock>(
        &mut self,
        kernel: &mut K,
        clock: &T,
        mut enter_stillness: impl FnMut(),
    ) -> Result<SpandaReport, PramanaError> {
        let report = self.spanda_tick(kernel, clock)?;
        if report.work.is_none()
            && self.viveka.peek().is_err()
            && !self.has_pending_signals(kernel)
            && self.pratibha.vishranti.ready_for_stillness()
        {
            enter_stillness();
        }
        Ok(report)
    }

    fn forget(&mut self, entity: EntityId) {
        if let Some(endpoint) = self
            .endpoints
            .iter()
            .flatten()
            .find(|e| e.id == entity)
            .copied()
        {
            self.unbind_endpoint(endpoint);
        }
        self.viveka.purge(entity);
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
        if self.awaiting_probe(req.entity) {
            return DiscernmentVerdict::Defer;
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
                trace_id: i + 1,
                word: 0,
                entity: EntityId::SAMPLE,
                band: CadenceBand::Reflex,
                cost,
            })
            .is_err()
        {
            return fail(console, "vijnanamaya failed: reflex enqueue");
        }
    }
    if engine
        .submit_work(Work {
            trace_id: 102,
            word: 0,
            entity: EntityId::CORE,
            band: CadenceBand::Background,
            cost,
        })
        .is_err()
        || engine
            .submit_work(Work {
                trace_id: 103,
                word: 0,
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
    #[cfg(any(test, feature = "simulation"))]
    {
        use aios_contracts::device::{submit_authorized, DeviceOp, DevicePortV1, DeviceRequest};
        for kind in [DriverKind::Serial, DriverKind::Virtio] {
            let mut port = IsolatedDriver::new(kind);
            let endpoint = port.endpoint();
            let request = DeviceRequest {
                endpoint,
                subject: EntityId::CORE,
                subject_generation: 1,
                intent_id: 1,
                request_id: endpoint.id.0,
                attempt: 1,
                operation: DeviceOp::Write,
                len: 9,
                cost: 1,
                deadline: 2,
            };
            let mut bytes = *b"driver-ok";
            if engine.bind_endpoint(endpoint).is_err()
                || submit_authorized(&mut port, &request, &mut bytes, 1, b"driver-ok").is_err()
            {
                return fail(console, "vijnanamaya failed: driver io");
            }
            port.quarantine();
            let late = DeviceRequest {
                request_id: request.request_id + 10,
                ..request
            };
            if submit_authorized(&mut port, &late, &mut bytes, 1, b"driver-ok").is_ok()
                || !engine.unbind_endpoint(endpoint)
            {
                return fail(console, "vijnanamaya failed: quarantined driver served");
            }
        }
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

/// Exercise a distinct challenge and reply over the actual L1 mailbox.
fn prove_replacement<K: VitalKernel>(
    engine: &mut BuddhiEngine<K::Caller, K::Authority>,
    kernel: &mut K,
    worker: &mut DiscernedEntity,
) -> bool {
    let peer = EntityId::CORE;
    let Some((_, peer_cap)) = engine.caller(peer) else {
        return false;
    };
    let Some((_, worker_cap)) = engine.caller(worker.id()) else {
        return false;
    };
    let challenge = 0x35_0000 + u64::from(worker.generation());
    let ping = IpcMessage {
        capability: peer_cap,
        from: peer,
        to: worker.id(),
        op: IpcOp::Ping,
        flow: aios_contracts::FlowMeta::new(CadenceBand::Vital, 0, peer),
        stream: None,
        word: challenge,
    };
    let Ok(sent) = engine.spanda_send(kernel, ping, NonZeroU32::MIN) else {
        return false;
    };
    let Ok(received) = engine.spanda_recv(kernel, worker.id()) else {
        return false;
    };
    if received.flow.trace_id != sent || received.word != challenge {
        return false;
    }
    let pong = IpcMessage {
        capability: worker_cap,
        from: worker.id(),
        to: peer,
        op: IpcOp::Pong,
        flow: aios_contracts::FlowMeta::new(CadenceBand::Vital, 0, worker.id()),
        word: received.word,
        stream: None,
    };
    let Ok(reply_id) = engine.spanda_send(kernel, pong, NonZeroU32::MIN) else {
        return false;
    };
    let Ok(reply) = engine.spanda_recv(kernel, peer) else {
        return false;
    };
    engine.confirm_restart(kernel, worker, reply, reply_id, challenge)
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
    engine.sample.inject(FaultKind::Transient);
    engine.niscaya = Niscaya::new(2, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if !matches!(
        engine.request_recovery(kernel, &mut sample, &mut fallback),
        LadderOutcome::Waiting { .. }
    ) {
        return fail(console, "vijnanamaya failed: missing retry deadline");
    }
    clock.advance();
    if engine.record_heartbeat(EntityId::CORE, clock).is_err()
        || engine.spanda_tick(kernel, clock).is_err()
        || engine.request_recovery(kernel, &mut sample, &mut fallback)
            != LadderOutcome::Recovered(RecoveryRung::Retry)
    {
        return fail(console, "vijnanamaya failed: rung 1");
    }
    engine.sample = sample;
    engine.fallback = fallback;
    console.writeln("niscaya: rung 1 retry");

    engine.sample.inject(FaultKind::Persistent);
    engine.niscaya = Niscaya::new(0, 1);
    let mut sample = engine.sample;
    let mut fallback = engine.fallback;
    if engine.request_recovery(kernel, &mut sample, &mut fallback) != LadderOutcome::AwaitingProbe
        || !prove_replacement(engine, kernel, &mut sample)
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
    engine.niscaya = Niscaya::new(0, 1);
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
    let mut niscaya = Niscaya::new(0, 1);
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
    let mut niscaya = Niscaya::new(0, 1);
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
    fn device_refs_preserve_reserved_identity_and_retire_by_generation() {
        use aios_contracts::device::{Backend, DeviceError, DeviceKind, EndpointRef};
        let mut b = BuddhiEngine::<(), ()>::new(());
        for (i, kind) in [
            DeviceKind::Serial,
            DeviceKind::Block,
            DeviceKind::Clock,
            DeviceKind::Entropy,
            DeviceKind::Virtio,
        ]
        .into_iter()
        .enumerate()
        {
            let ep = EndpointRef {
                kind,
                id: EntityId(5 + i as u64),
                generation: 1,
                backend: Backend::Emulated,
            };
            assert_eq!(b.endpoint(kind), None);
            assert_eq!(
                b.bind_endpoint(EndpointRef {
                    id: EntityId::CORE,
                    ..ep
                }),
                Err(DeviceError::Invalid)
            );
            assert_eq!(
                b.bind_endpoint(EndpointRef {
                    generation: 0,
                    ..ep
                }),
                Err(DeviceError::Stale)
            );
            b.bind_endpoint(ep).unwrap();
            b.bind_endpoint(ep).unwrap();
            assert_eq!(
                b.bind_endpoint(EndpointRef {
                    backend: Backend::Physical,
                    ..ep
                }),
                Err(DeviceError::Stale)
            );
            let new = EndpointRef {
                generation: 2,
                backend: Backend::Physical,
                ..ep
            };
            b.bind_endpoint(new).unwrap();
            assert!(!b.unbind_endpoint(ep));
            assert_eq!(b.endpoint(kind), Some(new));
            assert!(b.unbind_endpoint(new));
            assert_eq!(b.bind_endpoint(new), Err(DeviceError::Stale));
            assert_eq!(b.bind_endpoint(ep), Err(DeviceError::Stale));
            assert_eq!(b.endpoint(kind), None);
        }
    }

    #[test]
    fn regression_35r_eight_credits_allow_progress_after_epoch_renewal() {
        use crate::pramana::PramanaError;
        use crate::pratibha::VISHRANTI_STRETCH_CADENCE;
        use crate::viveka::Work;

        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        let mut clock = StepClock::new(0);
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        let work = Work {
            trace_id: 104,
            word: 0,
            entity: EntityId::CORE,
            band: aios_contracts::CadenceBand::Vital,
            cost: core::num::NonZeroU32::MIN,
        };
        // No peer can advance the epoch for this lone worker. Leave job nine queued.
        for trace_id in 1..=9 {
            engine.submit_work(Work { trace_id, ..work }).unwrap();
        }
        let mut completed = 0;
        for _ in 0..=VISHRANTI_STRETCH_CADENCE {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            match engine.self_heal_cycle(&mut kernel, &clock, || {}) {
                Ok(report) => {
                    if let Some(dispatched) = report.work {
                        completed += 1;
                        assert_eq!(
                            dispatched,
                            Work {
                                trace_id: completed,
                                ..work
                            }
                        );
                    }
                }
                Err(PramanaError::Starved) => continue,
                Err(error) => panic!("unexpected cycle failure {error:?}"),
            }
        }
        assert_eq!(completed, 9, "renewal should release the deferred job");
    }

    #[test]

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
    fn ten_thousand_jobs_progress_with_automatic_elapsed_renewal() {
        use crate::kala::SampledTick;
        use crate::viveka::Work;
        use core::num::NonZeroU32;
        for budget in [1, 8, 11, 64] {
            let mut kernel = Kernel::new();
            let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
            engine.admit(&mut kernel, EntityId::CORE, budget).unwrap();
            let mut completed = 0;
            let mut pending = None;
            // Even a one-credit entity must finish before 10,001 epochs.
            for now in 1..=110_011 {
                let at = SampledTick(now);
                engine.record_heartbeat(EntityId::CORE, &at).unwrap();
                if pending.is_none() {
                    let job = Work {
                        entity: EntityId::CORE,
                        band: aios_contracts::CadenceBand::Vital,
                        cost: NonZeroU32::MIN,
                        trace_id: completed + 1,
                        word: completed * 5,
                    };
                    engine.submit_work(job).unwrap();
                    pending = Some(job);
                }
                let before = engine.credits(EntityId::CORE);
                assert!(before <= budget);
                let report = engine.self_heal_cycle(&mut kernel, &at, || {}).unwrap();
                if report.work.is_some() {
                    assert_eq!(report.work, pending.take());
                    assert!(report.wait_ticks.unwrap() <= 11);
                    assert_eq!(engine.credits(EntityId::CORE) + 1, before);
                    completed += 1;
                    if completed == 10_000 {
                        break;
                    }
                } else {
                    assert_eq!(before, 0);
                }
            }
            assert_eq!(completed, 10_000, "budget {budget}");
        }
    }

    #[test]
    fn ipc_only_variable_cost_renews_once_across_skipped_epochs() {
        use crate::kala::SampledTick;
        use aios_contracts::{CadenceBand, FlowMeta, IpcMessage, IpcOp};
        use core::num::NonZeroU32;
        for budget in [1, 8, 11, 64] {
            let mut kernel = Kernel::new();
            let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
            let (from, to) = (EntityId::CORE, EntityId::SAMPLE);
            let (_, capability) = engine.admit(&mut kernel, from, budget).unwrap();
            engine.admit(&mut kernel, to, 1).unwrap();
            let msg = IpcMessage {
                capability,
                from,
                to,
                op: IpcOp::Ping,
                stream: None,
                flow: FlowMeta::new(CadenceBand::Vital, 0, from),
                word: 17,
            };
            for tick in [0, 11, 22, 99, 110] {
                let at = SampledTick(tick);
                engine.record_heartbeat(from, &at).unwrap();
                engine.record_heartbeat(to, &at).unwrap();
                assert_eq!(engine.credits(from), budget);
                let mut left = budget;
                while left > 0 {
                    let fee = left.min(3);
                    let trace = engine
                        .spanda_send(&mut kernel, msg, NonZeroU32::new(fee).unwrap())
                        .unwrap();
                    assert_eq!(
                        engine.spanda_recv(&mut kernel, to).unwrap().flow.trace_id,
                        trace
                    );
                    left -= fee;
                    assert_eq!(engine.credits(from), left);
                }
                engine.record_heartbeat(from, &at).unwrap();
                assert!(engine
                    .spanda_send(&mut kernel, msg, NonZeroU32::MIN)
                    .is_err());
                assert_eq!(engine.credits(from), 0);
            }
        }
    }

    #[test]
    fn independent_late_deadlines_and_healthy_peer_survive_worker_failures() {
        use crate::kala::SampledTick;
        use crate::niscaya::{DiscernedEntity, FaultKind, Niscaya};
        use aios_contracts::{BootSlot, LadderOutcome, RecoveryRung, SlotHealth};
        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        engine.niscaya = Niscaya::new(3, 1);
        engine.record_slot_health(BootSlot::A, SlotHealth::Healthy);
        let peer = EntityId::CORE;
        let mut worker = DiscernedEntity::new(EntityId::SAMPLE);
        let mut helper = DiscernedEntity::new(EntityId(77));
        let mut fallback = DiscernedEntity::new(crate::ids::FALLBACK);
        let (peer_token, _) = engine.admit(&mut kernel, peer, 8).unwrap();
        let (old, _) = engine.admit(&mut kernel, worker.id(), 8).unwrap();
        engine.admit(&mut kernel, helper.id(), 8).unwrap();
        engine
            .record_heartbeat(worker.id(), &SampledTick(15))
            .unwrap();
        for now in [20, 20, 21, 22, 24, 27, 28] {
            let at = SampledTick(now);
            engine.record_heartbeat(peer, &at).unwrap();
            engine.record_heartbeat(helper.id(), &at).unwrap();
            let report = engine.spanda_tick(&mut kernel, &at).unwrap();
            if report.expired.contains(&Some(worker.id())) {
                assert_eq!(now, 20);
                assert!(!kernel.caller_is_live(old));
                assert!(engine.is_quarantined(worker.id()));
                worker.inject(FaultKind::Persistent);
            }
            if now == 21 {
                helper.inject(FaultKind::Transient);
                assert_eq!(
                    engine.request_recovery(&mut kernel, &mut helper, &mut fallback),
                    LadderOutcome::Waiting { ready_at: 22 }
                );
            } else if now == 22 {
                assert_eq!(
                    engine.request_recovery(&mut kernel, &mut helper, &mut fallback),
                    LadderOutcome::Recovered(RecoveryRung::Retry)
                );
            }
            let expected = match now {
                20 => LadderOutcome::Waiting { ready_at: 21 },
                21 | 22 => LadderOutcome::Waiting { ready_at: 23 },
                // Wake one beat late. Never shorten the next four-beat interval.
                24 | 27 => LadderOutcome::Waiting { ready_at: 28 },
                _ => LadderOutcome::AwaitingProbe,
            };
            assert_eq!(
                engine.request_recovery(&mut kernel, &mut worker, &mut fallback),
                expected
            );
            assert!(kernel.caller_is_live(peer_token));
        }
        assert!(!worker.is_healthy());
        assert!(super::prove_replacement(
            &mut engine,
            &mut kernel,
            &mut worker
        ));
        assert!(worker.is_healthy());
        worker.inject(FaultKind::Fatal);
        fallback.inject(FaultKind::Fatal);
        for now in [28, 29, 31, 35] {
            let at = SampledTick(now);
            engine.record_heartbeat(peer, &at).unwrap();
            engine.record_heartbeat(worker.id(), &at).unwrap();
            engine.spanda_tick(&mut kernel, &at).unwrap();
            let outcome = engine.request_recovery(&mut kernel, &mut worker, &mut fallback);
            if now < 35 {
                assert!(matches!(outcome, LadderOutcome::Waiting { .. }));
            } else {
                assert_eq!(outcome, LadderOutcome::Contained);
                assert!(engine.is_quarantined(worker.id()));
                assert!(!kernel.is_admitted(worker.id()));
                assert!(!engine.niscaya.in_santa());
            }
            assert!(kernel.caller_is_live(peer_token));
        }
    }

    #[test]
    fn interleaved_peer_receives_do_not_steal_another_mailboxs_lower_turn() {
        use aios_contracts::{CadenceBand, FlowMeta, IpcMessage, IpcOp};
        use core::num::NonZeroU32;
        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        let first = EntityId::SAMPLE;
        let second = EntityId(77);
        let (_, capability) = engine.admit(&mut kernel, EntityId::CORE, 64).unwrap();
        engine.admit(&mut kernel, first, 8).unwrap();
        engine.admit(&mut kernel, second, 8).unwrap();
        let msg = |to, band, word| IpcMessage {
            capability,
            from: EntityId::CORE,
            to,
            op: IpcOp::Ping,
            flow: FlowMeta::new(band, 0, EntityId::CORE),
            stream: None,
            word,
        };
        engine
            .spanda_send(
                &mut kernel,
                msg(first, CadenceBand::Background, 99),
                NonZeroU32::MIN,
            )
            .unwrap();
        for n in 0..=crate::viveka::REFLEX_BURST {
            for (to, band) in [(first, CadenceBand::Reflex), (second, CadenceBand::Vital)] {
                engine
                    .spanda_send(&mut kernel, msg(to, band, n as u64), NonZeroU32::MIN)
                    .unwrap();
            }
            let received = engine.spanda_recv(&mut kernel, first).unwrap();
            assert_eq!(received.word == 99, n == crate::viveka::REFLEX_BURST);
            assert_eq!(
                engine.spanda_recv(&mut kernel, second).unwrap().word,
                n as u64
            );
        }
        // Fill a real L1 Vital ring. One refused issue must refund precisely its fee.
        for n in 0..16 {
            engine
                .spanda_send(
                    &mut kernel,
                    msg(second, CadenceBand::Vital, n),
                    NonZeroU32::MIN,
                )
                .unwrap();
        }
        let before = engine.credits(EntityId::CORE);
        let denied = engine.spanda_send(
            &mut kernel,
            msg(second, CadenceBand::Vital, 16),
            NonZeroU32::new(2).unwrap(),
        );
        assert_eq!(
            denied,
            Err(super::FlowError::Ring(aios_contracts::RingError::Full))
        );
        assert_eq!(engine.credits(EntityId::CORE), before);
        assert_eq!(kernel.pending_len(second), 16);
    }

    #[test]
    fn missing_replacement_probe_falls_back_while_peer_continues() {
        use crate::kala::SampledTick;
        use crate::niscaya::{DiscernedEntity, FaultKind, Niscaya};
        use aios_contracts::LadderOutcome;
        let mut kernel = Kernel::new();
        let mut engine = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        engine.niscaya = Niscaya::new(0, 1);
        let mut worker = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(crate::ids::FALLBACK);
        let (peer, _) = engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        engine.admit(&mut kernel, worker.id(), 8).unwrap();
        worker.inject(FaultKind::Persistent);
        assert_eq!(
            engine.request_recovery(&mut kernel, &mut worker, &mut fallback),
            LadderOutcome::AwaitingProbe
        );
        let late = SampledTick(crate::pramana::HEARTBEAT_TIMEOUT + 1);
        engine.record_heartbeat(EntityId::CORE, &late).unwrap();
        let report = engine.spanda_tick(&mut kernel, &late).unwrap();
        assert!(report.expired.contains(&Some(worker.id())));
        assert_eq!(
            engine.request_recovery(&mut kernel, &mut worker, &mut fallback),
            LadderOutcome::Degraded
        );
        assert!(!worker.is_healthy());
        assert!(engine.caller(fallback.id()).is_some());
        assert!(kernel.caller_is_live(peer));
    }

    #[test]
    fn readmission_after_l1_retirement_discards_stale_credit_and_work() {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        let mut engine = BuddhiEngine::new(authority);
        let id = EntityId::SAMPLE;
        let (old, _) = engine.admit(&mut kernel, id, 16).unwrap();
        let job = crate::viveka::Work {
            entity: id,
            trace_id: 1,
            word: 88,
            band: aios_contracts::CadenceBand::Reflex,
            cost: core::num::NonZeroU32::MIN,
        };
        engine.submit_work(job).unwrap();
        assert!(kernel.revoke_entity(authority, id));
        let (new, _) = engine.admit(&mut kernel, id, 8).unwrap();
        assert_ne!(new, old);
        assert_eq!(engine.credits(id), 8);
        assert!(!engine.cancel_work(id, 1));
        engine.submit_work(job).unwrap();
        assert!(engine.cancel_work(id, 1));
        assert!(!engine.cancel_work(id, 1));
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
                trace_id: 105,
                word: 0,
                entity: EntityId(99),
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::viveka::Work {
                trace_id: 106,
                word: 0,
                entity: EntityId::SAMPLE,
                band: aios_contracts::CadenceBand::Vital,
                cost,
            })
            .unwrap();
        engine
            .submit_work(crate::viveka::Work {
                trace_id: 107,
                word: 0,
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
                trace_id: 108,
                word: 0,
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
            aios_contracts::LadderOutcome::Waiting { ready_at: 2 }
        );
        clock.advance();
        engine.spanda_tick(&mut kernel, &clock).unwrap();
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
        engine.admit(&mut kernel, EntityId::CORE, 8).unwrap();
        let (original, _) = engine.admit(&mut kernel, EntityId::SAMPLE, 8).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                trace_id: 109,
                word: 0,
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
            aios_contracts::LadderOutcome::AwaitingProbe
        );
        assert!(!sample.is_healthy());
        assert!(engine.awaiting_probe(sample.id()));
        assert!(super::prove_replacement(
            &mut engine,
            &mut kernel,
            &mut sample
        ));
        assert!(sample.is_healthy());
        assert!(!engine.awaiting_probe(sample.id()));
        engine.sample = sample;
        engine.fallback = fallback;
        let (fresh, _) = engine.caller(EntityId::SAMPLE).expect("replacement caller");
        assert_ne!(fresh, original);
        assert!(kernel.caller_is_live(fresh));

        clock.advance();
        engine.record_heartbeat(EntityId::SAMPLE, &clock).unwrap();
        engine
            .submit_work(crate::viveka::Work {
                trace_id: 110,
                word: 0,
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
                trace_id: 111,
                word: 0,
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
    fn sender_and_target_probe_checks_follow_only_the_current_binding() {
        use super::{FlowError, PramanaError, Probe};
        use aios_contracts::{CadenceBand, FlowMeta, IpcMessage, IpcOp};
        let mut kernel = Kernel::new();
        let mut b = BuddhiEngine::new(kernel.mint_vitality().unwrap());
        let (a, z) = (EntityId::CORE, EntityId::SAMPLE);
        let (caller, cap) = b.admit(&mut kernel, a, 2).unwrap();
        b.admit(&mut kernel, z, 2).unwrap();
        let msg = |op| IpcMessage {
            capability: cap,
            from: a,
            to: z,
            op,
            flow: FlowMeta::new(CadenceBand::Vital, 1, a),
            stream: None,
            word: 1,
        };
        let cost = core::num::NonZeroU32::MIN;
        let probe = Some(Probe {
            generation: 2,
            peer: None,
            pong: None,
        });
        let denied = Err(FlowError::Vital(PramanaError::Shuttered));
        b.binding_mut(a).unwrap().probe = probe;
        assert!(b.remember(a, caller, cap));
        assert_eq!(b.spanda_send(&mut kernel, msg(IpcOp::Ping), cost), denied);
        b.binding_mut(a).unwrap().probe = None;
        b.binding_mut(z).unwrap().probe = probe;
        assert_eq!(b.spanda_send(&mut kernel, msg(IpcOp::Pong), cost), denied);
        assert_eq!(b.credits(a), 2);
        assert_eq!(kernel.pending_len(z), 0);
        assert!(b.spanda_send(&mut kernel, msg(IpcOp::Ping), cost).is_ok());
        b.forget(z);
        assert!(!b.awaiting_probe(z));
        assert_eq!(b.credits(a), 1);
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
            aios_contracts::LadderOutcome::Waiting { ready_at: 1 }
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

        // Tick eleven refills first, then charges this pulse's work exactly once.
        for _ in 0..crate::pratibha::VISHRANTI_STRETCH_CADENCE {
            clock.advance();
            engine.record_heartbeat(EntityId::CORE, &clock).unwrap();
            engine
                .submit_work(crate::viveka::Work {
                    trace_id: 112,
                    word: 0,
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
                assert_eq!(engine.pramana.energy_remaining(EntityId::CORE), Some(15));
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
