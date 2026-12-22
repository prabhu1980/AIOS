//! Cycle 2 vital loop: prove the Pañca Prāṇas, then return to stillness.

use aios_contracts::{BootSlot, CadenceBand, EntityId, LadderOutcome, RecoveryRung, SlotHealth};

use crate::apana::{Apana, SlotSnapshot};
use crate::kernel_api::VitalKernel;
use crate::prana::{Prana, PranaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
use crate::samana::{Samana, Work};
use crate::udana::{FaultKind, Udana, VitalEntity};
use crate::vyana::{circulate, DriverKind, IsolatedDriver};

/// Serial console used by the vital loop.
pub trait VitalConsole {
    /// Writes one line.
    fn writeln(&mut self, text: &str);
}

/// Runs Cycle 2 Prāṇamaya proofs against L1. Returns true when every invariant holds.
pub fn run_vital_loop<C: VitalConsole, K: VitalKernel>(console: &mut C, kernel: &mut K) -> bool {
    let mut prana = Prana::new();
    let mut apana = Apana::new();
    let mut samana = Samana::new();

    if !prove_prana(console, kernel, &mut prana) {
        return false;
    }
    if !prove_samana(console, &mut samana) {
        return false;
    }
    if !prove_vyana(console, kernel) {
        return false;
    }
    if !prove_apana(console, kernel, &mut prana, &mut apana) {
        return false;
    }
    if !prove_udana(console, kernel, &mut prana, &mut apana) {
        return false;
    }

    console.writeln("pranamaya: health verified");
    console.writeln("AIOS status: pranamaya vital sheath healthy");
    true
}

fn fail<C: VitalConsole>(console: &mut C, reason: &str) -> bool {
    console.writeln(reason);
    false
}

fn prove_prana<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    kernel: &mut K,
    prana: &mut Prana,
) -> bool {
    let mut next = 100u64;
    while prana.admitted_count() < MAX_ADMITTED {
        if prana.admit(EntityId(next), DEFAULT_ENERGY).is_err() {
            return fail(console, "pranamaya failed: prana fill");
        }
        next += 1;
    }
    if prana.admit(EntityId(999), DEFAULT_ENERGY) != Err(PranaError::Full) {
        return fail(console, "pranamaya failed: admission unbounded");
    }
    for id in 100..next {
        prana.release(EntityId(id));
    }
    console.writeln("prana: admission bounded");

    if prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: sample admit");
    }
    if !kernel.is_admitted(EntityId::SAMPLE) && kernel.admit(EntityId::SAMPLE).is_none() {
        return fail(console, "pranamaya failed: l1 sample admit");
    }
    if prana.heartbeat(EntityId::SAMPLE, 1).is_err() {
        return fail(console, "pranamaya failed: heartbeat");
    }
    let expired = prana.probe(1 + HEARTBEAT_TIMEOUT);
    if expired.iter().any(Option::is_some) || !prana.is_live(EntityId::SAMPLE) {
        return fail(console, "pranamaya failed: premature death");
    }
    console.writeln("prana: heartbeat live");

    if prana.admit(EntityId::CORE, 2).is_err() {
        return fail(console, "pranamaya failed: core energy admit");
    }
    if prana.charge(EntityId::CORE, 1).is_err() || prana.charge(EntityId::CORE, 1).is_err() {
        return fail(console, "pranamaya failed: core charge");
    }
    if prana.charge(EntityId::CORE, 1) != Err(PranaError::Starved) {
        return fail(console, "pranamaya failed: monopoly allowed");
    }
    prana.refill_epoch();
    if prana.charge(EntityId::CORE, 1).is_err() {
        return fail(console, "pranamaya failed: starvation after refill");
    }
    console.writeln("prana: energy budget enforced");
    true
}

fn prove_samana<C: VitalConsole>(console: &mut C, samana: &mut Samana) -> bool {
    for i in 0..8u64 {
        if samana
            .enqueue(Work {
                entity: EntityId(i),
                band: CadenceBand::Reflex,
                cost: 1,
            })
            .is_err()
        {
            return fail(console, "pranamaya failed: reflex enqueue");
        }
    }
    if samana
        .enqueue(Work {
            entity: EntityId::SAMPLE,
            band: CadenceBand::Background,
            cost: 1,
        })
        .is_err()
    {
        return fail(console, "pranamaya failed: background enqueue");
    }
    match samana.dispatch() {
        Ok(work) if work.band == CadenceBand::Reflex => {}
        _ => return fail(console, "pranamaya failed: reflex priority"),
    }
    let mut saw_background = false;
    for _ in 0..8 {
        match samana.dispatch() {
            Ok(work) if work.band == CadenceBand::Background => {
                saw_background = true;
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    if !saw_background {
        return fail(console, "pranamaya failed: background starved");
    }
    console.writeln("samana: cadence balance ok");
    true
}

fn prove_vyana<C: VitalConsole, K: VitalKernel>(console: &mut C, kernel: &mut K) -> bool {
    let mut serial = IsolatedDriver::new(DriverKind::Serial);
    let mut block = IsolatedDriver::new(DriverKind::Block);
    let mut clock = IsolatedDriver::new(DriverKind::Clock);
    let mut entropy = IsolatedDriver::new(DriverKind::Entropy);
    let mut virtio = IsolatedDriver::new(DriverKind::Virtio);
    if serial.serial_write(b"serial-ok").is_err()
        || block.block_write(b"block-ok").is_err()
        || clock.clock_ticks().is_err()
        || entropy.entropy_word().is_err()
        || virtio.virtio_submit(b"virtio-ok").is_err()
    {
        return fail(console, "pranamaya failed: driver io");
    }
    if serial.block_write(b"cross").is_ok() {
        return fail(console, "pranamaya failed: driver isolation");
    }

    let Some(producer) = admit_caller(kernel, EntityId::VIRTIO) else {
        return fail(console, "pranamaya failed: virtio admit");
    };
    let Some(consumer) = admit_caller(kernel, EntityId::CORE) else {
        return fail(console, "pranamaya failed: core admit");
    };
    let Some(unrelated) = admit_caller(kernel, EntityId::AUDIT) else {
        return fail(console, "pranamaya failed: audit admit");
    };
    if circulate(kernel, producer, consumer, unrelated, b"vyana-circulate").is_err() {
        return fail(console, "pranamaya failed: circulation");
    }
    virtio.quarantine();
    if virtio.virtio_submit(b"late").is_ok() {
        return fail(console, "pranamaya failed: quarantined driver served");
    }
    console.writeln("vyana: isolated circulation ok");
    true
}

fn prove_apana<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    kernel: &mut K,
    prana: &mut Prana,
    apana: &mut Apana,
) -> bool {
    if admit_caller(kernel, EntityId::BLOCK).is_none() {
        return fail(console, "pranamaya failed: block admit");
    }
    if prana.admit(EntityId::BLOCK, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: block prana");
    }
    let before = SlotSnapshot::capture(kernel);
    if !apana.quarantine(kernel, prana, EntityId::BLOCK) {
        return fail(console, "pranamaya failed: quarantine");
    }
    if kernel.is_admitted(EntityId::BLOCK) || kernel.pending_len(EntityId::BLOCK) != 0 {
        return fail(console, "pranamaya failed: quarantine leak");
    }
    if kernel.holder_slots_in_use() + 1 != before.holders {
        return fail(console, "pranamaya failed: holder leak");
    }
    console.writeln("apana: quarantine clean");
    true
}

fn prove_udana<C: VitalConsole, K: VitalKernel>(
    console: &mut C,
    kernel: &mut K,
    prana: &mut Prana,
    apana: &mut Apana,
) -> bool {
    console.writeln("udana: fault injected");
    let mut clock = 0u64;

    let mut entity = VitalEntity::new(EntityId::SAMPLE);
    let mut fallback = VitalEntity::new(EntityId::FALLBACK);
    if admit_caller(kernel, EntityId::SAMPLE).is_none() {
        return fail(console, "pranamaya failed: rung1 admit");
    }
    if !prana.is_live(EntityId::SAMPLE) && prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).is_err() {
        return fail(console, "pranamaya failed: rung1 prana");
    }
    entity.inject(FaultKind::Transient);
    let mut udana = Udana::new(2, 1);
    if udana.heal(kernel, prana, apana, &mut entity, &mut fallback, &mut clock)
        != LadderOutcome::Recovered(RecoveryRung::Retry)
    {
        return fail(console, "pranamaya failed: rung 1");
    }
    console.writeln("udana: rung 1 retry");

    entity.inject(FaultKind::Persistent);
    let mut udana = Udana::new(1, 1);
    if udana.heal(kernel, prana, apana, &mut entity, &mut fallback, &mut clock)
        != LadderOutcome::Recovered(RecoveryRung::Restart)
    {
        return fail(console, "pranamaya failed: rung 2");
    }
    console.writeln("udana: rung 2 restart");

    entity.inject(FaultKind::Fatal);
    let mut udana = Udana::new(1, 1);
    fallback = VitalEntity::new(EntityId::FALLBACK);
    if udana.heal(kernel, prana, apana, &mut entity, &mut fallback, &mut clock)
        != LadderOutcome::Degraded
    {
        return fail(console, "pranamaya failed: rung 3");
    }
    console.writeln("udana: rung 3 quarantine fallback");

    let mut entity = VitalEntity::new(EntityId::SERIAL);
    let mut fallback = VitalEntity::new(EntityId::FALLBACK);
    fallback.inject(FaultKind::Fatal);
    if admit_caller(kernel, EntityId::SERIAL).is_none() {
        return fail(console, "pranamaya failed: rung4 admit");
    }
    let _ = prana.admit(EntityId::SERIAL, DEFAULT_ENERGY);
    entity.inject(FaultKind::Systemic);
    let mut udana = Udana::new(1, 1);
    udana.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
    if udana.heal(kernel, prana, apana, &mut entity, &mut fallback, &mut clock)
        != LadderOutcome::Rollback(BootSlot::B)
    {
        return fail(console, "pranamaya failed: rung 4");
    }
    console.writeln("udana: rung 4 ab rollback verdict");

    let mut entity = VitalEntity::new(EntityId::CLOCK);
    let mut fallback = VitalEntity::new(EntityId::ENTROPY);
    fallback.inject(FaultKind::Fatal);
    if admit_caller(kernel, EntityId::CLOCK).is_none() {
        return fail(console, "pranamaya failed: rung5 admit");
    }
    let _ = prana.admit(EntityId::CLOCK, DEFAULT_ENERGY);
    entity.inject(FaultKind::Systemic);
    let mut udana = Udana::new(1, 1);
    udana.slots_mut().record(BootSlot::B, SlotHealth::Unhealthy);
    if udana.heal(kernel, prana, apana, &mut entity, &mut fallback, &mut clock)
        != LadderOutcome::Santa
        || !udana.in_santa()
    {
        return fail(console, "pranamaya failed: rung 5");
    }
    console.writeln("udana: rung 5 santa");
    true
}

fn admit_caller<K: VitalKernel>(
    kernel: &mut K,
    entity: EntityId,
) -> Option<aios_kernel::CallerContext> {
    kernel.admit(entity).map(|(caller, _)| caller)
}

#[cfg(test)]
mod tests {
    use super::{run_vital_loop, VitalConsole};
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
    fn vital_loop_proves_panca_pranas() {
        let mut kernel = Kernel::new();
        let mut log = Log {
            text: std::string::String::new(),
        };
        assert!(run_vital_loop(&mut log, &mut kernel), "{}", log.text);
        assert!(log.text.contains("prana: admission bounded"));
        assert!(log.text.contains("prana: heartbeat live"));
        assert!(log.text.contains("prana: energy budget enforced"));
        assert!(log.text.contains("apana: quarantine clean"));
        assert!(log.text.contains("samana: cadence balance ok"));
        assert!(log.text.contains("vyana: isolated circulation ok"));
        assert!(log.text.contains("udana: rung 1 retry"));
        assert!(log.text.contains("udana: rung 2 restart"));
        assert!(log.text.contains("udana: rung 3 quarantine fallback"));
        assert!(log.text.contains("udana: rung 4 ab rollback verdict"));
        assert!(log.text.contains("udana: rung 5 santa"));
        assert!(log.text.contains("pranamaya: health verified"));
        assert!(log
            .text
            .contains("AIOS status: pranamaya vital sheath healthy"));
    }
}
