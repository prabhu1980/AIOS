//! Living Prāṇamaya engine. Host tests and UEFI boot share `spanda_tick`.

use core::num::NonZeroU32;

use aios_contracts::{
    BootSlot, CadenceBand, CallerContext, CapabilityHandle, EntityId, LadderOutcome, RecoveryRung,
    SlotHealth, VitalityAuthority,
};

use crate::apana::{Apana, SlotSnapshot};
use crate::clock::OjasClock;
use crate::ids;
use crate::kernel_api::VitalKernel;
use crate::prana::{Prana, PranaError, DEFAULT_ENERGY, MAX_ADMITTED};
use crate::samana::{Samana, Work};
use crate::udana::{FaultKind, Udana, VitalEntity};
use crate::vyana::{circulate, DriverKind, IsolatedDriver};

/// Serial console used by the vital loop.
pub trait VitalConsole {
    /// Writes one line.
    fn writeln(&mut self, text: &str);
}

#[derive(Clone, Copy)]
struct Bound {
    entity: EntityId,
    caller: CallerContext,
    capability: CapabilityHandle,
}

/// One Spanda observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpandaReport {
    /// Trusted tick observed on this pulse.
    pub tick: u64,
    /// Work dispatched, if any.
    pub dispatched: Option<CadenceBand>,
}

/// Stateful vital engine.
pub struct VitalEngine {
    authority: VitalityAuthority,
    prana: Prana,
    apana: Apana,
    samana: Samana,
    udana: Udana,
    registry: [Option<Bound>; MAX_ADMITTED],
    serial: IsolatedDriver,
    virtio: IsolatedDriver,
    sample: VitalEntity,
    fallback: VitalEntity,
    ticks_run: u32,
}

impl VitalEngine {
    /// Creates an engine around a boot-minted authority.
    pub fn new(authority: VitalityAuthority) -> Self {
        Self {
            authority,
            prana: Prana::new(),
            apana: Apana::new(),
            samana: Samana::new(),
            udana: Udana::new(2, 1),
            registry: [None; MAX_ADMITTED],
            serial: IsolatedDriver::new(DriverKind::Serial),
            virtio: IsolatedDriver::new(DriverKind::Virtio),
            sample: VitalEntity::new(EntityId::SAMPLE),
            fallback: VitalEntity::new(ids::FALLBACK),
            ticks_run: 0,
        }
    }

    /// Authority held by this supervisor.
    pub const fn authority(&self) -> VitalityAuthority {
        self.authority
    }

    /// Records a live caller. Ordinary circulation reuses this token.
    pub fn remember(
        &mut self,
        entity: EntityId,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> bool {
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
    pub fn caller(&self, entity: EntityId) -> Option<(CallerContext, CapabilityHandle)> {
        self.registry
            .iter()
            .flatten()
            .find(|bound| bound.entity == entity)
            .map(|bound| (bound.caller, bound.capability))
    }

    /// Centralized admission. Quarantined or already-live entities are not re-admitted.
    pub fn admit<K: VitalKernel>(
        &mut self,
        kernel: &mut K,
        entity: EntityId,
        energy: u32,
    ) -> Result<(CallerContext, CapabilityHandle), PranaError> {
        if self.apana.is_quarantined(entity) {
            return Err(PranaError::Quarantined);
        }
        if let Some(existing) = self.caller(entity) {
            if kernel.is_admitted(entity) && self.prana.is_admitted(entity) {
                return Ok(existing);
            }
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
        Ok((caller, cap))
    }

    /// One living pulse: clock, liveness, scheduled dispatch with Ojas.
    pub fn spanda_tick<K: VitalKernel, C: OjasClock>(
        &mut self,
        kernel: &mut K,
        clock: &C,
    ) -> Result<SpandaReport, PranaError> {
        let tick = clock.now();
        self.prana.advance_clock(tick)?;
        let expired = self.prana.probe();
        for entity in expired.iter().flatten() {
            let _ = self
                .apana
                .quarantine(kernel, self.authority, &mut self.prana, *entity);
            self.forget(*entity);
        }
        let dispatched = match self.samana.dispatch() {
            Ok(work) => {
                if self.apana.is_quarantined(work.entity)
                    || !self.prana.is_admitted(work.entity)
                    || !self.prana.is_live(work.entity)
                {
                    return Err(PranaError::Dead);
                }
                self.prana.charge(work.entity, work.cost)?;
                Some(work.band)
            }
            Err(_) => None,
        };
        self.ticks_run = self.ticks_run.saturating_add(1);
        Ok(SpandaReport { tick, dispatched })
    }

    fn forget(&mut self, entity: EntityId) {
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
pub struct BoundCallers {
    /// Boot-minted lifecycle authority.
    pub authority: VitalityAuthority,
    /// CORE caller.
    pub core: CallerContext,
    /// CORE endpoint.
    pub core_cap: CapabilityHandle,
    /// SAMPLE caller.
    pub sample: CallerContext,
    /// SAMPLE endpoint.
    pub sample_cap: CapabilityHandle,
}

/// Runs Cycle 2 on one living engine. Returns true when every invariant holds.
pub fn run_vital_loop<C: VitalConsole, K: VitalKernel, T: AdvanceClock>(
    console: &mut C,
    kernel: &mut K,
    clock: &mut T,
    bound: BoundCallers,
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

fn prove_admission<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    engine: &mut VitalEngine,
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

fn prove_ojas<C: VitalConsole>(console: &mut C, engine: &mut VitalEngine) -> bool {
    if engine.prana.admit(EntityId(50), 2).is_err() {
        return fail(console, "pranamaya failed: ojas admit");
    }
    let cost = NonZeroU32::new(1).unwrap();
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

fn prove_samana<C: VitalConsole, K: VitalKernel, T: AdvanceClock>(
    console: &mut C,
    engine: &mut VitalEngine,
    kernel: &mut K,
    clock: &mut T,
) -> bool {
    let cost = NonZeroU32::new(1).unwrap();
    for i in 0..8u64 {
        if engine
            .samana
            .enqueue(Work {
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
        .samana
        .enqueue(Work {
            entity: EntityId::CORE,
            band: CadenceBand::Background,
            cost,
        })
        .is_err()
        || engine
            .samana
            .enqueue(Work {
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
        if engine.prana.advance_clock(clock.now()).is_err()
            || engine
                .prana
                .heartbeat(EntityId::SAMPLE, clock.now())
                .is_err()
            || engine.prana.heartbeat(EntityId::CORE, clock.now()).is_err()
        {
            return fail(console, "pranamaya failed: samana heartbeat");
        }
        match engine.spanda_tick(kernel, clock) {
            Ok(report) => match report.dispatched {
                Some(CadenceBand::Background) => saw_background = true,
                Some(CadenceBand::Intelligence) => saw_intelligence = true,
                Some(CadenceBand::Reflex) | Some(CadenceBand::Vital) | None => {}
            },
            Err(_) => return fail(console, "pranamaya failed: samana tick"),
        }
        engine.prana.refill_epoch();
    }
    if !saw_background || !saw_intelligence {
        return fail(console, "pranamaya failed: lower band starved");
    }
    true
}

fn prove_vyana<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    engine: &mut VitalEngine,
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

fn prove_apana<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    engine: &mut VitalEngine,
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
    if kernel.is_admitted(ids::BLOCK) || kernel.pending_len(ids::BLOCK) != 0 {
        return fail(console, "pranamaya failed: quarantine leak");
    }
    if kernel.holder_slots_in_use() + 1 != before.holders {
        return fail(console, "pranamaya failed: holder leak");
    }
    if engine.admit(kernel, ids::BLOCK, DEFAULT_ENERGY) != Err(PranaError::Quarantined) {
        return fail(console, "pranamaya failed: quarantined readmit");
    }
    true
}

fn prove_udana<C: VitalConsole, K: VitalKernel, T: AdvanceClock>(
    console: &mut C,
    engine: &mut VitalEngine,
    kernel: &mut K,
    clock: &mut T,
) -> bool {
    console.writeln("udana: fault injected");
    let mut tick = clock.now();

    engine.sample.inject(FaultKind::Transient);
    engine.udana = Udana::new(2, 1);
    if engine.udana.heal(crate::udana::HealRequest {
        kernel,
        authority: engine.authority,
        prana: &mut engine.prana,
        apana: &mut engine.apana,
        entity: &mut engine.sample,
        fallback: &mut engine.fallback,
        clock: &mut tick,
    }) != LadderOutcome::Recovered(RecoveryRung::Retry)
    {
        return fail(console, "pranamaya failed: rung 1");
    }
    console.writeln("udana: rung 1 retry");

    engine.sample.inject(FaultKind::Persistent);
    engine.udana = Udana::new(1, 1);
    if engine.udana.heal(crate::udana::HealRequest {
        kernel,
        authority: engine.authority,
        prana: &mut engine.prana,
        apana: &mut engine.apana,
        entity: &mut engine.sample,
        fallback: &mut engine.fallback,
        clock: &mut tick,
    }) != LadderOutcome::Recovered(RecoveryRung::Restart)
    {
        return fail(console, "pranamaya failed: rung 2");
    }
    if let Some((caller, cap)) = kernel.admit(engine.authority, EntityId::SAMPLE) {
        engine.remember(EntityId::SAMPLE, caller, cap);
    }
    console.writeln("udana: rung 2 restart");

    engine.sample.inject(FaultKind::Fatal);
    engine.udana = Udana::new(1, 1);
    engine.fallback = VitalEntity::new(ids::FALLBACK);
    if engine.udana.heal(crate::udana::HealRequest {
        kernel,
        authority: engine.authority,
        prana: &mut engine.prana,
        apana: &mut engine.apana,
        entity: &mut engine.sample,
        fallback: &mut engine.fallback,
        clock: &mut tick,
    }) != LadderOutcome::Degraded
    {
        return fail(console, "pranamaya failed: rung 3");
    }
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
    console.writeln("udana: rung 5 santa");
    true
}

#[cfg(test)]
mod tests {
    use super::{run_vital_loop, BoundCallers, VitalConsole, VitalEngine};
    use crate::clock::StepClock;
    use crate::kernel_api::VitalKernel;
    use aios_contracts::{
        CallerContext, CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle,
        StreamError, VitalityAuthority,
    };
    use aios_kernel::Kernel;

    struct KernelL1<'a> {
        kernel: &'a mut Kernel,
    }

    impl VitalKernel for KernelL1<'_> {
        fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
            self.kernel.mint_vitality()
        }
        fn admit(
            &mut self,
            authority: VitalityAuthority,
            entity: EntityId,
        ) -> Option<(CallerContext, CapabilityHandle)> {
            self.kernel.admit(authority, entity)
        }
        fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool {
            self.kernel.revoke_entity(authority, entity)
        }
        fn ipc_send(
            &mut self,
            caller: CallerContext,
            message: IpcMessage,
        ) -> Result<u64, RingError> {
            self.kernel.ipc_send(caller, message)
        }
        fn ipc_recv(
            &mut self,
            caller: CallerContext,
            capability: CapabilityHandle,
        ) -> Result<Signal, RingError> {
            self.kernel.ipc_recv(caller, capability)
        }
        fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
            self.kernel.alloc_stream(caller)
        }
        fn grant_stream_read(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            receiver: EntityId,
        ) -> Option<SignalHandle> {
            self.kernel.grant_stream_read(caller, handle, receiver)
        }
        fn stream_write(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            data: &[u8],
        ) -> Result<(), StreamError> {
            self.kernel.stream_write(caller, handle, data)
        }
        fn stream_read(
            &self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<&[u8], StreamError> {
            self.kernel.stream_read(caller, handle)
        }
        fn release_stream(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<(), StreamError> {
            self.kernel.release_stream(caller, handle)
        }
        fn capability_slots_in_use(&self) -> usize {
            self.kernel.capability_slots_in_use()
        }
        fn stream_slots_in_use(&self) -> usize {
            self.kernel.stream_slots_in_use()
        }
        fn holder_slots_in_use(&self) -> usize {
            self.kernel.holder_slots_in_use()
        }
        fn is_admitted(&self, entity: EntityId) -> bool {
            self.kernel.is_admitted(entity)
        }
        fn pending_len(&self, entity: EntityId) -> usize {
            self.kernel.pending_len(entity)
        }
    }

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
        let mut kernel = KernelL1 { kernel: &mut raw };
        let mut engine = VitalEngine::new(authority);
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
    fn vital_loop_proves_panca_pranas() {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let (core, core_cap) = raw.admit(authority, EntityId::CORE).unwrap();
        let (sample, sample_cap) = raw.admit(authority, EntityId::SAMPLE).unwrap();
        let mut kernel = KernelL1 { kernel: &mut raw };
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
}
