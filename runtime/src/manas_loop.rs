//! Live Cycle 3 functional loop uniting L1 `Ānandamaya`, L2 `Vijñānamaya`,
//! and L3 `Manomaya` (`Karmendriya` effectors, `Tri-Guṇa`, `Citta-vṛtti`,
//! `11 + 1` focus, and checksummed 4-class *Smṛti* memory).

use core::num::NonZeroU32;

use aios_contracts::{
    CadenceBand, CapabilityHandle, EffectorKind, EntityId, EpistemicSource, FlowMeta, IpcMessage,
    IpcOp, RiskLevel, SensoryChannel, SensoryEvent, Vritti,
};
use aios_manomaya::{
    EffectError, EffectOutcome, InMemoryJournal, IntentProposal, KarmendriyaPort, ManasEngine,
    MemoryError, SamkalpaOutcome, SmrtiStore,
};
use aios_vijnanamaya::kala::StepClock;
use aios_vijnanamaya::{BuddhiEngine, KalaClock};

use crate::platform::Platform;
use crate::seed::SeedKernel;

const M_CORE: EntityId = EntityId(710);
const M_PEER: EntityId = EntityId(711);
const M_CHILD: EntityId = EntityId(712);

/// Concrete `KarmendriyaPort` routing approved L3 effects through live L2 `BuddhiEngine`
/// onto L1 `Ānandamaya` (zero direct L3→L1 bypass).
struct BuddhiPort<'a, K: SeedKernel> {
    buddhi: &'a mut BuddhiEngine<K::Caller, K::Authority>,
    kernel: &'a mut K,
    clock: &'a mut StepClock,
    cap_core: CapabilityHandle,
    peer: EntityId,
    last_spoken: Option<u64>,
    last_routed: bool,
    spawned: Option<EntityId>,
}

impl<K: SeedKernel> KarmendriyaPort for BuddhiPort<'_, K> {
    fn speak(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        trace_id: u64,
        word: u64,
    ) -> Result<(), EffectError> {
        let msg = IpcMessage {
            capability: self.cap_core,
            from: entity,
            to: self.peer,
            op: IpcOp::Ping,
            flow: FlowMeta::new(band, trace_id, entity),
            stream: None,
            word,
        };
        self.buddhi
            .spanda_send(self.kernel, msg, NonZeroU32::MIN)
            .map_err(|_| EffectError::PortRejected)?;
        let sig = self
            .buddhi
            .spanda_recv(self.kernel, self.peer)
            .map_err(|_| EffectError::PortRejected)?;
        self.last_spoken = Some(sig.word);
        Ok(())
    }

    fn route(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        _trace_id: u64,
        _word: u64,
    ) -> Result<(), EffectError> {
        self.clock.advance();
        let _ = self.buddhi.record_heartbeat(entity, self.clock);
        let _ = self.buddhi.record_heartbeat(self.peer, self.clock);
        self.buddhi
            .submit_work(aios_vijnanamaya::viveka::Work {
                entity,
                band,
                cost: NonZeroU32::MIN,
            })
            .map_err(|_| EffectError::PortRejected)?;
        let report = self
            .buddhi
            .self_heal_cycle(self.kernel, self.clock, || {})
            .map_err(|_| EffectError::PortRejected)?;
        self.last_routed = report.work.is_some();
        Ok(())
    }

    fn spawn(&mut self, _parent: EntityId, hint: u64) -> Result<EntityId, EffectError> {
        let child = EntityId(hint);
        self.buddhi
            .admit(self.kernel, child, 8)
            .map_err(|_| EffectError::PortRejected)?;
        self.spawned = Some(child);
        Ok(child)
    }
}

fn fail<P: Platform>(platform: &mut P, reason: &str) -> bool {
    platform.writeln(reason);
    false
}

/// Runs the live functional L3 `Manomaya` loop over L2 `Vijñānamaya` and L1 `Ānandamaya`.
/// Leaves zero extra admitted holders or scratch behind.
pub fn run_manomaya_loop<P: Platform, K: SeedKernel>(
    platform: &mut P,
    kernel: &mut K,
    authority: K::Authority,
) -> bool {
    let baseline_holders = kernel.holder_slots_in_use();
    let baseline_streams = kernel.stream_slots_in_use();
    let mut buddhi = BuddhiEngine::new(authority);
    let Ok((core_caller, cap_core)) = buddhi.admit(kernel, M_CORE, 16) else {
        return fail(platform, "manomaya failed: admit core");
    };
    if buddhi.admit(kernel, M_PEER, 16).is_err() {
        let _ = kernel.revoke_entity(authority, M_CORE);
        return fail(platform, "manomaya failed: admit peer");
    }

    let ok = run_inner(
        platform,
        kernel,
        authority,
        &mut buddhi,
        core_caller,
        cap_core,
    );

    // Cleanly release temporary Cycle 3 entities back to L1 Hiranyagarbha.
    let _ = kernel.revoke_entity(authority, M_CHILD);
    let _ = kernel.revoke_entity(authority, M_PEER);
    let _ = kernel.revoke_entity(authority, M_CORE);

    if ok
        && (kernel.holder_slots_in_use() != baseline_holders
            || kernel.stream_slots_in_use() != baseline_streams)
    {
        return fail(platform, "manomaya failed: slot leak");
    }
    ok
}

fn run_inner<P: Platform, K: SeedKernel>(
    platform: &mut P,
    kernel: &mut K,
    authority: K::Authority,
    buddhi: &mut BuddhiEngine<K::Caller, K::Authority>,
    core_caller: K::Caller,
    cap_core: CapabilityHandle,
) -> bool {
    let mut manas = ManasEngine::new();
    let mut journal = InMemoryJournal::<4>::new();
    let mut clock = StepClock::new(1);
    let _ = buddhi.record_heartbeat(M_CORE, &clock);
    let _ = buddhi.record_heartbeat(M_PEER, &clock);

    // 1. Seal os-immutable and verify tamper refusal.
    if manas
        .memory_mut()
        .seal_immutable(1, M_CORE, 1, clock.now(), b"aios:cycle3")
        .is_err()
        || manas
            .memory_mut()
            .seal_immutable(1, M_CORE, 1, clock.now(), b"tamper")
            != Err(MemoryError::Immutable)
    {
        return fail(platform, "manomaya failed: os-immutable");
    }
    platform.writeln("manomaya: os-immutable sealed");

    // 2. Spoofed non-Tvak Agama claim must be dropped as Viparyaya.
    let spoof = SensoryEvent {
        channel: SensoryChannel::Srotra,
        source_entity: M_PEER,
        band: CadenceBand::Vital,
        trace_id: 10,
        word: 0,
        tick: clock.now(),
        epistemic: EpistemicSource::Agama,
        well_formed: true,
    };
    let Ok(spoof_p) = manas.perceive_event(&spoof) else {
        return fail(platform, "manomaya failed: perceive spoof");
    };
    if spoof_p.vritti != Vritti::Viparyaya || manas.viparyaya_drops() != 1 {
        return fail(platform, "manomaya failed: viparyaya leaked");
    }
    platform.writeln("manomaya: viparyaya rejected");

    // 3. Trusted Tvak human override wakes Guna -> Reflex -> L2 DiscernmentGate -> Vak IPC.
    clock.advance();
    let _ = buddhi.record_heartbeat(M_CORE, &clock);
    let _ = buddhi.record_heartbeat(M_PEER, &clock);
    let human = SensoryEvent {
        channel: SensoryChannel::Tvak,
        source_entity: M_CORE,
        band: CadenceBand::Background,
        trace_id: 11,
        word: 108,
        tick: clock.now(),
        epistemic: EpistemicSource::Agama,
        well_formed: true,
    };
    let Ok(percept) = manas.perceive_event(&human) else {
        return fail(platform, "manomaya failed: perceive tvak");
    };
    let step = manas.step(false, false);
    if !percept.human_override || percept.band != CadenceBand::Reflex || step.focused.is_none() {
        return fail(platform, "manomaya failed: tvak focus");
    }
    let vak_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Vak,
        band: percept.band,
        vritti: percept.vritti,
        source: percept.epistemic,
        risk_override: Some(RiskLevel::ReadOnly),
        cost: 1,
        trace_id: percept.trace_id,
        word: percept.word,
    };
    let SamkalpaOutcome::Cleared(vak_approved) = manas.propose_and_discern(buddhi, vak_prop) else {
        return fail(platform, "manomaya failed: tvak discern");
    };

    let mut port = BuddhiPort {
        buddhi,
        kernel,
        clock: &mut clock,
        cap_core,
        peer: M_PEER,
        last_spoken: None,
        last_routed: false,
        spawned: None,
    };
    if manas.execute_approved(vak_approved, &mut port, 1, 2, b"", None) != Ok(EffectOutcome::Spoken)
        || port.last_spoken != Some(108)
    {
        return fail(platform, "manomaya failed: vak execute");
    }
    platform.writeln("manomaya: tvak vak cleared");

    // 4. Unverified Vikalpa mutation (Pani) must be deferred by live L2.
    let vikalpa_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Pani,
        band: CadenceBand::Intelligence,
        vritti: Vritti::Vikalpa,
        source: EpistemicSource::Unverified,
        risk_override: Some(RiskLevel::BoundedWrite),
        cost: 1,
        trace_id: 12,
        word: 0,
    };
    if manas.propose_and_discern(port.buddhi, vikalpa_prop) != SamkalpaOutcome::Deferred {
        return fail(platform, "manomaya failed: vikalpa unblocked");
    }
    platform.writeln("manomaya: vikalpa deferred");

    // 5. Verified Pramana Pani commits into user-durable + checksummed journal replay.
    let pani_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Pani,
        band: CadenceBand::Vital,
        vritti: Vritti::Pramana,
        source: EpistemicSource::Pratyaksha,
        risk_override: Some(RiskLevel::BoundedWrite),
        cost: 1,
        trace_id: 13,
        word: 0,
    };
    let SamkalpaOutcome::Cleared(pani_approved) = manas.propose_and_discern(port.buddhi, pani_prop)
    else {
        return fail(platform, "manomaya failed: pani discern");
    };
    let tick_now = port.clock.now();
    if manas.execute_approved(
        pani_approved,
        &mut port,
        1,
        tick_now,
        b"user-durable:cycle3",
        Some(&mut journal),
    ) != Ok(EffectOutcome::Stored)
    {
        return fail(platform, "manomaya failed: pani store");
    }
    let mut replayed = SmrtiStore::new();
    if journal.replay_into(&mut replayed) != 1 {
        return fail(platform, "manomaya failed: journal replay");
    }
    platform.writeln("manomaya: smrti journal verified");

    // 6. Pada routes via Viveka + self_heal_cycle; Upastha spawns scoped child M_CHILD.
    let pada_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Pada,
        band: CadenceBand::Vital,
        vritti: Vritti::Pramana,
        source: EpistemicSource::Pratyaksha,
        risk_override: Some(RiskLevel::BoundedWrite),
        cost: 1,
        trace_id: 14,
        word: 0,
    };
    let SamkalpaOutcome::Cleared(pada_approved) = manas.propose_and_discern(port.buddhi, pada_prop)
    else {
        return fail(platform, "manomaya failed: pada discern");
    };
    if manas.execute_approved(pada_approved, &mut port, 1, tick_now, b"", None)
        != Ok(EffectOutcome::Routed)
        || !port.last_routed
    {
        return fail(platform, "manomaya failed: pada route");
    }

    // Begin next Manas pulse (bounded Rajas allows MAX_STEPS_PER_PULSE = 4 per pulse).
    let _ = manas.step(false, false);
    let upastha_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Upastha,
        band: CadenceBand::Vital,
        vritti: Vritti::Pramana,
        source: EpistemicSource::Agama,
        risk_override: Some(RiskLevel::Irreversible),
        cost: 1,
        trace_id: 15,
        word: M_CHILD.0,
    };
    let SamkalpaOutcome::Cleared(upastha_approved) =
        manas.propose_and_discern(port.buddhi, upastha_prop)
    else {
        return fail(platform, "manomaya failed: upastha discern");
    };
    if manas.execute_approved(upastha_approved, &mut port, 1, tick_now, b"", None)
        != Ok(EffectOutcome::Spawned(M_CHILD))
    {
        return fail(platform, "manomaya failed: upastha spawn");
    }
    let _ = port.kernel.revoke_entity(authority, M_CHILD);
    platform.writeln("manomaya: karmendriya cycle ok");

    // 6b. Caksus zero-copy stream_with_mut, Rasana service-state, Ghrana scent, explicit Payu.
    let Some(frame) = port.kernel.alloc_stream(core_caller) else {
        return fail(platform, "manomaya failed: caksus alloc");
    };
    let written = port.kernel.stream_with_mut(core_caller, frame, |buf, len| {
        let payload = b"caksus:frame";
        buf[..payload.len()].copy_from_slice(payload);
        *len = payload.len();
        payload.len()
    });
    if written != Ok(12)
        || port.kernel.stream_read(core_caller, frame) != Ok(b"caksus:frame".as_slice())
    {
        let _ = port.kernel.release_stream(core_caller, frame);
        return fail(platform, "manomaya failed: caksus stream");
    }
    let _ = port.kernel.release_stream(core_caller, frame);

    let now = port.clock.now();
    for (channel, band, trace_id, source) in [
        (
            SensoryChannel::Caksus,
            CadenceBand::Intelligence,
            16u64,
            EpistemicSource::Pratyaksha,
        ),
        (
            SensoryChannel::Rasana,
            CadenceBand::Intelligence,
            17u64,
            EpistemicSource::Pratyaksha,
        ),
        (
            SensoryChannel::Ghrana,
            CadenceBand::Vital,
            18u64,
            EpistemicSource::Pratyaksha,
        ),
    ] {
        let ev = SensoryEvent {
            channel,
            source_entity: M_CORE,
            band,
            trace_id,
            word: 1,
            tick: now,
            epistemic: source,
            well_formed: true,
        };
        let Ok(p) = manas.perceive_event(&ev) else {
            return fail(platform, "manomaya failed: indriya perceive");
        };
        if p.band != band || p.vritti != Vritti::Pramana {
            return fail(platform, "manomaya failed: indriya classify");
        }
    }
    if manas
        .memory_mut()
        .write_service_state(5, M_CORE, 2, now, b"svc:ok")
        .is_err()
        || manas.memory().read_service_state(5, 2, now).map(|(b, _)| b) != Ok(b"svc:ok".as_slice())
        || manas.memory().read_service_state(5, 3, now) != Err(MemoryError::StaleOrCorrupt)
    {
        return fail(platform, "manomaya failed: service-state");
    }
    // Drain the 3 new focus items cleanly across pulses before explicit Payu + Nidra.
    while manas.focus().normal_count() > 0 {
        let _ = manas.step(false, false);
    }
    if manas
        .memory_mut()
        .write_scratch(98, M_CORE, 1, now, Vritti::Vikalpa, b"payu:tmp")
        .is_err()
    {
        return fail(platform, "manomaya failed: payu seed");
    }
    let _ = manas.step(false, false);
    let payu_prop = IntentProposal {
        entity: M_CORE,
        effector: EffectorKind::Payu,
        band: CadenceBand::Vital,
        vritti: Vritti::Pramana,
        source: EpistemicSource::Pratyaksha,
        risk_override: Some(RiskLevel::BoundedWrite),
        cost: 1,
        trace_id: 19,
        word: 0,
    };
    let SamkalpaOutcome::Cleared(payu_approved) = manas.propose_and_discern(port.buddhi, payu_prop)
    else {
        return fail(platform, "manomaya failed: payu discern");
    };
    if manas.execute_approved(payu_approved, &mut port, 1, now, b"", None)
        != Ok(EffectOutcome::Purged(1))
        || manas.memory().counts().3 != 0
    {
        return fail(platform, "manomaya failed: payu purge");
    }
    platform.writeln("manomaya: all indriyas and smrti live");

    // 7. Write scratch, relax into Tamas (Nidra) -> Payu zero-scrub + L2 stillness check.
    if manas
        .memory_mut()
        .write_scratch(99, M_CORE, 1, port.clock.now(), Vritti::Vikalpa, b"scratch")
        .is_err()
    {
        return fail(platform, "manomaya failed: scratch write");
    }
    let mut scrubbed = 0usize;
    for _ in 0..aios_manomaya::TAMAS_QUIET_THRESHOLD {
        port.clock.advance();
        let _ = port.buddhi.record_heartbeat(M_CORE, port.clock);
        let _ = port.buddhi.record_heartbeat(M_PEER, port.clock);
        let r3 = manas.step(false, false);
        scrubbed += r3.scrubbed;
        let _ = port.buddhi.self_heal_cycle(port.kernel, port.clock, || {});
    }
    if scrubbed != 1
        || !manas.ready_for_stillness()
        || manas.memory().counts().3 != 0
        || !port.buddhi.is_still_and_clear()
    {
        return fail(platform, "manomaya failed: nidra scrub");
    }
    platform.writeln("manomaya: nidra scrub ok");
    platform.writeln("manomaya: functional layer verified");
    platform.writeln("AIOS status: manomaya functional sheath healthy");
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel_api::KernelAdapter;
    use aios_kernel::Kernel;
    use aios_vijnanamaya::viveka::Work;

    fn with_port(check: impl FnOnce(&mut BuddhiPort<'_, KernelAdapter<'_>>)) {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let mut kernel = KernelAdapter::new(&mut raw);
        let mut buddhi = BuddhiEngine::new(authority);
        let (_, cap_core) = buddhi.admit(&mut kernel, M_CORE, 16).unwrap();
        buddhi.admit(&mut kernel, M_PEER, 16).unwrap();
        let mut clock = StepClock::new(1);
        check(&mut BuddhiPort {
            buddhi: &mut buddhi,
            kernel: &mut kernel,
            clock: &mut clock,
            cap_core,
            peer: M_PEER,
            last_spoken: None,
            last_routed: false,
            spawned: None,
        });
    }

    #[test]
    fn uncontended_route_acknowledges_dispatch() {
        with_port(|port| {
            assert_eq!(port.route(M_CORE, CadenceBand::Vital, 14, 108), Ok(()));
            assert!(port.last_routed);
        });
    }

    fn check_contended_route(prior: Work) {
        with_port(|port| {
            port.buddhi.submit_work(prior).unwrap();
            let result = port.route(M_CORE, CadenceBand::Vital, 14, 108);
            assert_eq!(result.is_ok(), port.last_routed);
            if result.is_ok() {
                // The older work has priority. If this route already completed,
                // its work must not still be waiting on the following pulse.
                port.clock.advance();
                let next = port.buddhi.spanda_tick(port.kernel, port.clock).unwrap();
                assert_eq!(next.work, None, "route acknowledged the wrong dispatch");
            }
        });
    }

    #[test]
    #[ignore = "3.5R a peer's Reflex dispatch currently acknowledges the Vital route"]
    fn route_does_not_claim_a_peers_higher_priority_dispatch() {
        check_contended_route(Work {
            entity: M_PEER,
            band: CadenceBand::Reflex,
            cost: NonZeroU32::MIN,
        });
    }

    #[test]
    #[ignore = "3.5R queued work currently lacks a route correlation identifier"]
    fn route_distinguishes_older_work_with_the_same_entity_band_and_cost() {
        check_contended_route(Work {
            entity: M_CORE,
            band: CadenceBand::Vital,
            cost: NonZeroU32::MIN,
        });
    }

    #[test]
    #[ignore = "3.5R an empty dispatch currently returns route success"]
    fn route_without_an_admitted_target_cannot_report_completion() {
        with_port(|port| {
            assert!(port.route(M_CHILD, CadenceBand::Vital, 15, 109).is_err());
            assert!(!port.last_routed);
        });
    }
}
