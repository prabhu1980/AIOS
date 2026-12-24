//! Live Cycle 3 functional loop uniting L1 `Ānandamaya`, L2 `Vijñānamaya`,
//! and L3 `Manomaya` (`Karmendriya` effectors, `Tri-Guṇa`, `Citta-vṛtti`,
//! `11 + 1` focus, and checksummed 4-class *Smṛti* memory).

use core::num::NonZeroU32;

use aios_contracts::{
    CadenceBand, CapabilityHandle, DiscernmentGate, DiscernmentVerdict, EffectorKind, EntityId,
    EpistemicSource, FlowMeta, IpcMessage, IpcOp, Rights, RiskLevel, SensoryChannel, SensoryEvent,
    Signal, SignalKind, Vritti,
};
use aios_manomaya::{
    ApprovedIntent, EffectError, EffectOutcome, EffectScope, InMemoryJournal, IntentProposal,
    KarmendriyaPort, ManasEngine, MemoryError, SamkalpaOutcome, SmrtiStore,
};
use aios_vijnanamaya::kala::StepClock;
use aios_vijnanamaya::viveka::Work;
use aios_vijnanamaya::{BuddhiEngine, KalaClock};

use crate::platform::Platform;
use crate::seed::SeedKernel;

const M_CORE: EntityId = EntityId(710);
const M_PEER: EntityId = EntityId(711);
const M_CHILD: EntityId = EntityId(712);

fn scope(
    subject_generation: u64,
    target: EntityId,
    target_generation: u64,
    tick: u64,
) -> EffectScope {
    EffectScope {
        subject_generation,
        target,
        target_generation,
        expires_at: tick.saturating_add(aios_manomaya::MAX_SMRTI_AGE_TICKS + 1),
    }
}

/// Completion is a transport observation. Only a verified, still-live delivery
/// can be reconciled with its original intent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Requested,
    Approved,
    Issued,
    Completed,
    Verified,
    Reconciled,
    Failed,
}

/// Both endpoints and the L1 transport trace are independent of L3's trace.
#[derive(Debug)]
struct Delivery {
    request: IntentProposal,
    peer: EntityId,
    endpoints: (CapabilityHandle, CapabilityHandle),
    start: u64,
    trace: Option<u64>,
    phase: Phase,
}

impl Delivery {
    fn requested(
        request: IntentProposal,
        peer: EntityId,
        endpoints: (CapabilityHandle, CapabilityHandle),
        start: u64,
    ) -> Self {
        Self {
            request,
            peer,
            endpoints,
            start,
            trace: None,
            phase: Phase::Requested,
        }
    }

    fn approve(&mut self, token: &ApprovedIntent) -> Result<(), EffectError> {
        if self.phase != Phase::Requested
            || token.is_constrained()
            || *token.proposal() != self.request
            || token.scope()
                != Some(&scope(
                    self.endpoints.0.generation,
                    self.peer,
                    self.endpoints.1.generation,
                    self.start,
                ))
            || self.request.effector != EffectorKind::Vak
        {
            self.phase = Phase::Failed;
            return Err(EffectError::PortRejected);
        }
        self.phase = Phase::Approved;
        Ok(())
    }

    fn fresh(&self, now: u64) -> bool {
        now >= self.start && now - self.start <= aios_manomaya::MAX_SMRTI_AGE_TICKS
    }

    fn complete(&mut self, received: Signal) -> Result<(), EffectError> {
        if self.phase != Phase::Issued {
            return Err(EffectError::PortRejected);
        }
        self.phase = Phase::Completed;
        if Some(received.flow.trace_id) != self.trace
            || received.flow.source_entity != self.request.entity
            || received.destination != self.peer
            || received.band() != self.request.band
            || received.kind != SignalKind::Ipc(IpcOp::Ping)
            || received.stream.is_some()
            || received.word != self.request.word
        {
            self.phase = Phase::Failed;
            return Err(EffectError::PortRejected);
        }
        self.phase = Phase::Verified;
        Ok(())
    }
}

/// Concrete `KarmendriyaPort` routing approved L3 effects through live L2 `BuddhiEngine`
/// onto L1 `Ānandamaya` (zero direct L3→L1 bypass).
struct BuddhiPort<'a, K: SeedKernel> {
    buddhi: &'a mut BuddhiEngine<K::Caller, K::Authority>,
    kernel: &'a mut K,
    clock: &'a mut StepClock,
    cap_core: CapabilityHandle,
    peer: EntityId,
    delivery: Option<Delivery>,
    last_routed: bool,
    spawned: Option<EntityId>,
}

impl<K: SeedKernel> BuddhiPort<'_, K> {
    fn is_live(&self, entity: EntityId) -> bool {
        self.buddhi.caller(entity).is_some_and(|(caller, _)| {
            K::caller_entity(caller) == entity && self.kernel.caller_is_live(caller)
        })
    }

    fn endpoints_match(&self, d: &Delivery) -> bool {
        d.peer == self.peer
            && self.is_live(d.request.entity)
            && self.is_live(d.peer)
            && self.buddhi.caller(d.request.entity).map(|c| c.1) == Some(d.endpoints.0)
            && self.buddhi.caller(d.peer).map(|c| c.1) == Some(d.endpoints.1)
    }

    fn issue(&mut self, d: &mut Delivery) -> Result<(), EffectError> {
        let p = d.request;
        if d.phase != Phase::Approved || !self.endpoints_match(d) || d.endpoints.0 != self.cap_core
        {
            return Err(EffectError::PortRejected);
        }
        if !d.fresh(self.clock.now()) {
            d.phase = Phase::Failed;
            return Err(EffectError::Expired);
        }
        if p.cost != 1 {
            return Err(EffectError::PortRejected);
        }
        let msg = IpcMessage {
            capability: self.cap_core,
            from: p.entity,
            to: self.peer,
            op: IpcOp::Ping,
            flow: FlowMeta::new(p.band, p.trace_id, p.entity),
            stream: None,
            word: p.word,
        };
        let trace = self
            .buddhi
            .spanda_send(self.kernel, msg, NonZeroU32::MIN)
            .map_err(|_| EffectError::PortRejected)?;
        d.trace = Some(trace);
        d.phase = Phase::Issued;
        Ok(())
    }

    fn reconcile(&self, d: &mut Delivery) -> Result<(), EffectError> {
        if d.phase != Phase::Verified || !self.endpoints_match(d) {
            d.phase = Phase::Failed;
            return Err(EffectError::PortRejected);
        }
        if !d.fresh(self.clock.now()) {
            d.phase = Phase::Failed;
            return Err(EffectError::Expired);
        }
        d.phase = Phase::Reconciled;
        Ok(())
    }
}

impl<K: SeedKernel> KarmendriyaPort for BuddhiPort<'_, K> {
    fn recheck(&self, p: &IntentProposal, s: &EffectScope) -> DiscernmentVerdict {
        let Some((subject, cap)) = self.buddhi.caller(p.entity) else {
            return DiscernmentVerdict::Veto;
        };
        if p.entity != M_CORE
            || cap != self.cap_core
            || p.cost != 1
            || self.clock.now() >= s.expires_at
            || !self.is_live(p.entity)
            || cap.generation != s.subject_generation
            || !self.kernel.check_capability(subject, cap, Rights::SEND)
        {
            return DiscernmentVerdict::Veto;
        }
        let target_ok = match p.effector {
            EffectorKind::Vak => {
                s.target == self.peer
                    && self.is_live(self.peer)
                    && self.buddhi.caller(self.peer).is_some_and(|(peer, cap)| {
                        cap.generation == s.target_generation
                            && self.kernel.check_capability(peer, cap, Rights::RECV)
                    })
            }
            // The fixture reserves one new child during its entire lifetime.
            EffectorKind::Upastha => {
                s.target == M_CHILD
                    && s.target_generation == 1
                    && self.spawned.is_none()
                    && !self.kernel.is_admitted(M_CHILD)
            }
            _ => s.target == M_CORE && s.target_generation == cap.generation,
        };
        if !target_ok {
            return DiscernmentVerdict::Veto;
        }
        self.buddhi.discern(&p.as_request())
    }

    fn speak(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        trace_id: u64,
        word: u64,
    ) -> Result<(), EffectError> {
        let mut pending = self.delivery.take().ok_or(EffectError::PortRejected)?;
        let p = pending.request;
        if (entity, band, trace_id, word) != (p.entity, p.band, p.trace_id, p.word) {
            return Err(EffectError::PortRejected);
        }
        // The seed port is synchronous. Leave any older peer traffic untouched.
        if self.kernel.pending_len(self.peer) != 0 {
            return Err(EffectError::PortRejected);
        }
        self.issue(&mut pending)?;
        let sig = self
            .buddhi
            .spanda_recv(self.kernel, self.peer)
            .map_err(|_| EffectError::PortRejected)?;
        pending.complete(sig)?;
        self.reconcile(&mut pending)?;
        self.delivery = Some(pending);
        Ok(())
    }

    fn route(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        trace_id: u64,
        word: u64,
    ) -> Result<(), EffectError> {
        self.last_routed = false;
        if !self.is_live(entity) || !self.is_live(self.peer) {
            return Err(EffectError::PortRejected);
        }
        self.clock.advance();
        self.buddhi
            .record_heartbeat(entity, self.clock)
            .map_err(|_| EffectError::PortRejected)?;
        self.buddhi
            .record_heartbeat(self.peer, self.clock)
            .map_err(|_| EffectError::PortRejected)?;
        let requested = Work {
            entity,
            band,
            trace_id,
            word,
            cost: NonZeroU32::MIN,
        };
        self.buddhi
            .submit_work(requested)
            .map_err(|_| EffectError::PortRejected)?;
        let result = self.buddhi.self_heal_cycle(self.kernel, self.clock, || {});
        if !result.is_ok_and(|report| report.work == Some(requested)) {
            // Only a successful submit established ownership of this queue item.
            self.buddhi.cancel_work(entity, trace_id);
            return Err(EffectError::PortRejected);
        }
        self.last_routed = true;
        Ok(())
    }

    fn spawn(&mut self, parent: EntityId, hint: u64) -> Result<EntityId, EffectError> {
        self.spawned = None;
        let child = EntityId(hint);
        if !self.is_live(parent) || self.kernel.is_admitted(child) {
            return Err(EffectError::PortRejected);
        }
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
    let baseline_caps = kernel.capability_slots_in_use();
    if [M_CORE, M_PEER, M_CHILD]
        .iter()
        .any(|&id| kernel.is_admitted(id))
    {
        return fail(platform, "manomaya failed: occupied test identity");
    }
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

    if kernel.holder_slots_in_use() != baseline_holders
        || kernel.stream_slots_in_use() != baseline_streams
        || kernel.capability_slots_in_use() != baseline_caps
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
    let generation = cap_core.generation;
    let Ok(percept) = manas.perceive_witnessed(&human, generation, generation, clock.now()) else {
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
    let Some((_, cap_peer)) = buddhi.caller(M_PEER) else {
        return fail(platform, "manomaya failed: tvak peer");
    };
    let mut delivery = Delivery::requested(vak_prop, M_PEER, (cap_core, cap_peer), human.tick);
    let SamkalpaOutcome::Cleared(vak_approved) = manas.propose_scoped_from(
        buddhi,
        &percept,
        clock.now(),
        vak_prop,
        scope(generation, M_PEER, cap_peer.generation, human.tick),
        &[],
    ) else {
        return fail(platform, "manomaya failed: tvak discern");
    };

    if delivery.approve(&vak_approved).is_err() {
        return fail(platform, "manomaya failed: tvak approval");
    }
    let mut port = BuddhiPort {
        buddhi,
        kernel,
        clock: &mut clock,
        cap_core,
        peer: M_PEER,
        delivery: Some(delivery),
        last_routed: false,
        spawned: None,
    };
    if manas.execute_approved(vak_approved, &mut port, generation, human.tick, b"", None)
        != Ok(EffectOutcome::Spoken)
        || port.delivery.as_ref().map(|d| d.phase) != Some(Phase::Reconciled)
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
    if manas.propose_scoped(
        port.buddhi,
        port.clock.now(),
        vikalpa_prop,
        scope(generation, M_CORE, generation, port.clock.now()),
        &[],
    ) != SamkalpaOutcome::Deferred
    {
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
    let SamkalpaOutcome::Cleared(pani_approved) = manas.propose_scoped(
        port.buddhi,
        port.clock.now(),
        pani_prop,
        scope(generation, M_CORE, generation, port.clock.now()),
        b"user-durable:cycle3",
    ) else {
        return fail(platform, "manomaya failed: pani discern");
    };
    let tick_now = port.clock.now();
    if manas.execute_approved(
        pani_approved,
        &mut port,
        generation,
        tick_now,
        b"user-durable:cycle3",
        Some(&mut journal),
    ) != Ok(EffectOutcome::Stored)
    {
        return fail(platform, "manomaya failed: pani store");
    }
    let mut replayed = SmrtiStore::new();
    let replay = journal.replay_checked(&mut replayed);
    if replay.applied != 1
        || replay.error.is_some()
        || replayed.read_user_durable(pani_prop.trace_id).map(|r| r.0)
            != Ok(b"user-durable:cycle3".as_slice())
    {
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
    let SamkalpaOutcome::Cleared(pada_approved) = manas.propose_scoped(
        port.buddhi,
        tick_now,
        pada_prop,
        scope(generation, M_CORE, generation, tick_now),
        &[],
    ) else {
        return fail(platform, "manomaya failed: pada discern");
    };
    if manas.execute_approved(pada_approved, &mut port, generation, tick_now, b"", None)
        != Ok(EffectOutcome::Routed)
        || !port.last_routed
    {
        return fail(platform, "manomaya failed: pada route");
    }

    // Begin next Manas pulse (bounded Rajas allows MAX_STEPS_PER_PULSE = 4 per pulse).
    let _ = manas.step(false, false);
    let tick_now = port.clock.now();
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
    let SamkalpaOutcome::Cleared(upastha_approved) = manas.propose_scoped(
        port.buddhi,
        tick_now,
        upastha_prop,
        scope(generation, M_CHILD, 1, tick_now),
        &[],
    ) else {
        return fail(platform, "manomaya failed: upastha discern");
    };
    if manas.execute_approved(upastha_approved, &mut port, generation, tick_now, b"", None)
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
        .write_scratch(98, M_CORE, generation, now, Vritti::Vikalpa, b"payu:tmp")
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
    let SamkalpaOutcome::Cleared(payu_approved) = manas.propose_scoped(
        port.buddhi,
        now,
        payu_prop,
        scope(generation, M_CORE, generation, now),
        &[],
    ) else {
        return fail(platform, "manomaya failed: payu discern");
    };
    if manas.execute_approved(payu_approved, &mut port, generation, now, b"", None)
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

    fn with_port(check: impl FnOnce(&mut BuddhiPort<'_, KernelAdapter<'_>>)) {
        with_creation(|port, _| check(port))
    }

    fn with_creation(
        check: impl FnOnce(&mut BuddhiPort<'_, KernelAdapter<'_>>, aios_kernel::VitalityAuthority),
    ) {
        let mut raw = Kernel::new();
        let authority = raw.mint_vitality().unwrap();
        let mut kernel = KernelAdapter::new(&mut raw);
        let mut buddhi = BuddhiEngine::new(authority);
        let (_, cap_core) = buddhi.admit(&mut kernel, M_CORE, 16).unwrap();
        buddhi.admit(&mut kernel, M_PEER, 16).unwrap();
        let mut clock = StepClock::new(1);
        check(
            &mut BuddhiPort {
                buddhi: &mut buddhi,
                kernel: &mut kernel,
                clock: &mut clock,
                cap_core,
                peer: M_PEER,
                delivery: None,
                last_routed: false,
                spawned: None,
            },
            authority,
        );
    }

    #[test]
    fn issued_write_rechecks_live_l1_binding_and_l2_budget_before_journaling() {
        for revoke in [true, false] {
            with_creation(|port, authority| {
                let mut manas = ManasEngine::new();
                let mut journal = InMemoryJournal::<1>::new();
                let now = port.clock.now();
                let generation = port.cap_core.generation;
                let proposal = IntentProposal {
                    entity: M_CORE,
                    effector: EffectorKind::Pani,
                    band: CadenceBand::Vital,
                    vritti: Vritti::Pramana,
                    source: EpistemicSource::Pratyaksha,
                    risk_override: None,
                    cost: 1,
                    trace_id: 17,
                    word: 0,
                };
                let SamkalpaOutcome::Cleared(token) = manas.propose_scoped(
                    port.buddhi,
                    now,
                    proposal,
                    scope(generation, M_CORE, generation, now),
                    b"state",
                ) else {
                    panic!("initial grant")
                };
                let expected = if revoke {
                    assert!(port.kernel.revoke_entity(authority, M_CORE));
                    EffectError::Vetoed
                } else {
                    let drain = IpcMessage {
                        capability: port.cap_core,
                        from: M_CORE,
                        to: M_PEER,
                        op: IpcOp::Ping,
                        flow: FlowMeta::new(CadenceBand::Vital, 87, M_CORE),
                        stream: None,
                        word: 0,
                    };
                    let credits = port.buddhi.credits(M_CORE);
                    port.buddhi
                        .spanda_send(port.kernel, drain, NonZeroU32::new(credits).unwrap())
                        .unwrap();
                    assert_eq!(port.buddhi.credits(M_CORE), 0);
                    EffectError::Deferred
                };
                assert_eq!(
                    manas.execute_approved(
                        token,
                        port,
                        generation,
                        now,
                        b"state",
                        Some(&mut journal)
                    ),
                    Err(expected)
                );
                assert_eq!(journal.len(), 0);
                assert_eq!(manas.memory().counts().1, 0);
            });
        }
    }

    #[test]
    fn duplicate_route_rejection_leaves_the_older_attempt_queued() {
        with_port(|port| {
            let prior = Work {
                entity: M_CORE,
                band: CadenceBand::Vital,
                trace_id: 14,
                word: 77,
                cost: NonZeroU32::MIN,
            };
            port.buddhi.submit_work(prior).unwrap();
            assert!(port.route(M_CORE, CadenceBand::Vital, 14, 108).is_err());
            assert!(!port.last_routed);
            let report = port.buddhi.spanda_tick(port.kernel, port.clock).unwrap();
            assert_eq!(report.work, Some(prior));
        });
    }

    fn approved(
        port: &BuddhiPort<'_, KernelAdapter<'_>>,
        trace_id: u64,
        band: CadenceBand,
    ) -> Delivery {
        let p = IntentProposal {
            entity: M_CORE,
            effector: EffectorKind::Vak,
            band,
            vritti: Vritti::Pramana,
            source: EpistemicSource::Pratyaksha,
            risk_override: None,
            cost: 1,
            trace_id,
            word: 108,
        };
        let (_, peer) = port.buddhi.caller(M_PEER).unwrap();
        let mut d = Delivery::requested(p, M_PEER, (port.cap_core, peer), port.clock.now());
        let SamkalpaOutcome::Cleared(intent) = ManasEngine::new().propose_scoped(
            port.buddhi,
            d.start,
            p,
            scope(port.cap_core.generation, M_PEER, peer.generation, d.start),
            &[],
        ) else {
            panic!("test gate refused delivery")
        };
        d.approve(&intent).unwrap();
        d
    }

    #[test]
    fn real_reordered_peer_deliveries_reconcile_by_transport_trace() {
        with_port(|port| {
            let mut slow = approved(port, 91, CadenceBand::Vital);
            let mut fast = approved(port, 92, CadenceBand::Reflex);
            port.issue(&mut slow).unwrap();
            port.issue(&mut fast).unwrap();
            assert_ne!(slow.trace, fast.trace);
            assert_eq!(slow.phase, Phase::Issued);
            for pending in [&mut fast, &mut slow] {
                let signal = port.buddhi.spanda_recv(port.kernel, M_PEER).unwrap();
                assert_eq!(Some(signal.flow.trace_id), pending.trace);
                pending.complete(signal).unwrap();
                assert_eq!(pending.phase, Phase::Verified);
                port.reconcile(pending).unwrap();
                assert_eq!(pending.phase, Phase::Reconciled);
                assert!(pending.complete(signal).is_err());
            }
        });
    }

    #[test]
    fn equal_payload_and_endpoints_do_not_hide_a_wrong_receipt() {
        with_port(|port| {
            let mut older = approved(port, 21, CadenceBand::Vital);
            let mut newer = approved(port, 22, CadenceBand::Vital);
            port.issue(&mut older).unwrap();
            port.issue(&mut newer).unwrap();
            let first = port.buddhi.spanda_recv(port.kernel, M_PEER).unwrap();
            assert_eq!(newer.complete(first), Err(EffectError::PortRejected));
            assert_eq!(newer.phase, Phase::Failed);
            older.complete(first).unwrap();
            port.reconcile(&mut older).unwrap();
            let second = port.buddhi.spanda_recv(port.kernel, M_PEER).unwrap();
            assert!(newer.complete(second).is_err());
        });
    }

    #[test]
    fn busy_synchronous_peer_preserves_unrelated_traffic_and_credits() {
        with_port(|port| {
            let mut old = approved(port, 20, CadenceBand::Vital);
            port.issue(&mut old).unwrap();
            port.delivery = Some(approved(port, 21, CadenceBand::Vital));
            let balance = port.buddhi.credits(M_CORE);
            assert_eq!(
                port.speak(M_CORE, CadenceBand::Vital, 21, 108),
                Err(EffectError::PortRejected)
            );
            assert_eq!(port.buddhi.credits(M_CORE), balance);
            assert_eq!(port.kernel.pending_len(M_PEER), 1);
            old.complete(port.buddhi.spanda_recv(port.kernel, M_PEER).unwrap())
                .unwrap();
            port.reconcile(&mut old).unwrap();
        });
    }

    #[test]
    fn stale_or_retired_endpoint_cannot_reconcile_a_verified_delivery() {
        for retire in [false, true] {
            with_creation(|port, authority| {
                let mut d = approved(port, 93, CadenceBand::Vital);
                port.issue(&mut d).unwrap();
                d.complete(port.buddhi.spanda_recv(port.kernel, M_PEER).unwrap())
                    .unwrap();
                if retire {
                    assert!(port.kernel.revoke_entity(authority, M_PEER));
                    port.buddhi.admit(port.kernel, M_PEER, 16).unwrap();
                    assert_eq!(port.reconcile(&mut d), Err(EffectError::PortRejected));
                } else {
                    port.clock
                        .set(d.start + aios_manomaya::MAX_SMRTI_AGE_TICKS + 1);
                    assert_eq!(port.reconcile(&mut d), Err(EffectError::Expired));
                }
                assert_eq!(d.phase, Phase::Failed);
            });
        }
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
            assert_eq!(result, Err(EffectError::PortRejected));
            port.clock.advance();
            let next = port.buddhi.spanda_tick(port.kernel, port.clock).unwrap();
            assert_eq!(next.work, None, "unacknowledged route remained queued");
        });
    }

    #[test]
    fn route_does_not_claim_a_peers_higher_priority_dispatch() {
        check_contended_route(Work {
            trace_id: 14,
            word: 108,
            entity: M_PEER,
            band: CadenceBand::Reflex,
            cost: NonZeroU32::MIN,
        });
    }

    #[test]
    fn route_distinguishes_older_work_with_the_same_entity_band_and_cost() {
        check_contended_route(Work {
            trace_id: 13,
            word: 108,
            entity: M_CORE,
            band: CadenceBand::Vital,
            cost: NonZeroU32::MIN,
        });
    }

    #[test]
    fn route_without_an_admitted_target_cannot_report_completion() {
        with_port(|port| {
            assert!(port.route(M_CHILD, CadenceBand::Vital, 15, 109).is_err());
            assert!(!port.last_routed);
        });
    }
}
