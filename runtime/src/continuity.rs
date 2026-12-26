//! One retained, single-core service. No firmware callbacks, dynamic allocation or model.
//! A serial frame is a local observation. It can only ask the two fixed workers to
//! transform a number. Operator controls are handled outside the ordinary focus queue.

use crate::workloads::{TaskOp, Workers};
use aios_contracts::{
    BootSlot, CadenceBand, EffectorKind, EntityId, EpistemicSource, IpcOp, SignalKind, SlotHealth,
};
#[cfg(not(target_os = "uefi"))]
use aios_contracts::{SensoryChannel, SensoryEvent};
use aios_kernel::{CallerContext, Kernel, VitalityAuthority};
use aios_manomaya::EffectScope;
use aios_manomaya::IntentProposal;
#[cfg(not(target_os = "uefi"))]
use aios_manomaya::{EffectError, EffectOutcome, ManasEngine, SamkalpaOutcome};
#[cfg(target_os = "uefi")]
mod mind;
#[cfg(target_os = "uefi")]
mod protected;
use aios_vijnanamaya::execution::Dispatch;
use aios_vijnanamaya::{
    kala::SampledTick,
    niscaya::{DiscernedEntity, FaultKind},
    BuddhiEngine,
};
use core::fmt::Write;

type Supervisor = BuddhiEngine<CallerContext, VitalityAuthority>;
const CLIENT: EntityId = EntityId(800);
const WORKER: EntityId = EntityId(801);
const PEER: EntityId = EntityId(802);
const BACKUP: EntityId = EntityId(803);
const BAND: CadenceBand = CadenceBand::Reflex;

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Admission,
    Time,
    Capture {
        after: u64,
        through: u64,
        reason: aios_kernel::samples::CaptureError,
    },
    Supervisor,
    Deferred,
    Rejected,
    Preview,
    Evidence,
    Transport,
    Correlation,
    Recovery,
    Output,
    Device,
}

impl From<core::fmt::Error> for Error {
    fn from(_: core::fmt::Error) -> Self {
        Self::Output
    }
}

mod framing;
mod policy;
#[cfg(any(test, feature = "diagnostics"))]
mod pressure;
mod turn;
use aios_vijnanamaya::domain as msg;
mod recovery;
mod report;
use framing::{Command, Console};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Health {
    Ready,
    #[cfg_attr(not(any(test, feature = "diagnostics")), allow(dead_code))]
    Withheld {
        fatal: bool,
        earliest: u64,
    },
    Recovering {
        earliest: u64,
    },
    Retiring,
    Contained,
}

mod transport;
use transport::{Port, Transfer};

struct Pending {
    #[cfg(target_os = "uefi")]
    key: mind::Key,
    receipt: aios_kernel::interlock::Receipt,
    seq: u64,
    decision: u64,
    generation: u32,
    caller: CallerContext,
    issued_at: u64,
    request: Transfer,
}

struct Response {
    request_trace: u64,
    outcome: Result<Transfer, TaskFailure>,
}

mod delivery;
pub use delivery::{Delivery, Settlement};
mod progress;
mod worker;
use worker::{invoke, TaskFailure};

pub struct Service {
    // Only a completed read or an unapproved decoded request may
    // survive a return to the operator. Never a grant or a receipt.
    held_command: Option<turn::Request>,
    held_input: Option<([u8; aios_vijnanamaya::console_grant::RX_MAX], usize, u32)>,
    history: progress::History,
    #[cfg(any(test, feature = "diagnostics"))]
    allocation: aios_kernel::frames::Allocation,
    #[cfg(any(test, feature = "diagnostics"))]
    pressure: Option<pressure::Pressure>,
    #[cfg(any(test, feature = "diagnostics"))]
    pressure_active: bool,
    workers: Workers,
    policy: policy::Policy,
    b: Supervisor,
    staging: Option<aios_kernel::frames::StagingRight>,
    #[cfg(not(target_os = "uefi"))]
    mind: ManasEngine,
    #[cfg(target_os = "uefi")]
    mind: mind::Mind,
    #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
    old: Option<mind::Key>,
    console: Console,
    #[cfg(target_os = "uefi")]
    clear_pending: bool,
    worker: DiscernedEntity,
    dispatch: [Dispatch; 2],
    fallback: DiscernedEntity,
    health: Health,
    generation: u32,
    paused: bool,
    tick: u64,
    attempt: u64,
    seq: u64,
    decisions: u64,
    completed: u64,
    failed: u64,
    #[cfg(any(test, feature = "diagnostics"))]
    probe_op: TaskOp,
    quiet: u64,
    wakes: u64,
    missed: u64,
    samples: Option<aios_kernel::samples::Cursor>,
    observed: u8,
}

impl Service {
    pub fn prepare(k: &mut Kernel) -> Result<VitalityAuthority, Error> {
        let creator = k.mint_vitality().ok_or(Error::Admission)?;
        #[cfg(all(feature = "diagnostics", target_os = "uefi"))]
        crate::qualification::retirement(k, creator).map_err(|_| Error::Evidence)?;
        Ok(creator)
    }
    #[cfg(not(target_os = "uefi"))]
    pub fn start(k: &mut Kernel) -> Result<Self, Error> {
        let seed = Self::prepare(k)?;
        Self::activate(k, seed, Workers::default())
    }
    pub fn activate(
        k: &mut Kernel,
        creator: VitalityAuthority,
        workers: Workers,
        #[cfg(target_os = "uefi")] slot: aios_kernel::arch::Domain,
        #[cfg(target_os = "uefi")] mental: aios_kernel::arch::Domain,
        #[cfg(target_os = "uefi")] rt: aios_kernel::arch::Domain,
    ) -> Result<Self, Error> {
        use aios_vijnanamaya::console_grant::{RX_MAX, TX_MAX};
        let policy = policy::Policy::new(
            #[cfg(target_os = "uefi")]
            slot,
        )?;
        let mut b = Supervisor::new(creator.lifecycle_only());
        for id in [CLIENT, WORKER, PEER] {
            b.admit(k, id, 64).map_err(|_| Error::Admission)?;
        }
        // Delegation reserves a slot. Only a bounded transfer uses its bytes.
        let (client, cap) = b.caller(CLIENT).ok_or(Error::Admission)?;
        let staging = k
            .delegate_staging(creator, client, cap, RX_MAX, TX_MAX)
            .map_err(|_| Error::Device)?;
        Ok(Self {
            #[cfg(any(test, feature = "diagnostics"))]
            allocation: k
                .delegate_allocation(creator, client, 3)
                .map_err(|_| Error::Admission)?,
            #[cfg(any(test, feature = "diagnostics"))]
            pressure: None,
            #[cfg(any(test, feature = "diagnostics"))]
            pressure_active: false,
            history: progress::History::new(),
            held_input: None,
            held_command: None,
            workers,
            policy,
            b,
            staging: Some(staging),
            #[cfg(not(target_os = "uefi"))]
            mind: ManasEngine::new(),
            #[cfg(target_os = "uefi")]
            mind: mind::Mind::new(mental)?,
            #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
            old: None,
            #[cfg(target_os = "uefi")]
            console: Console::new(rt)?,
            #[cfg(target_os = "uefi")]
            clear_pending: false,
            #[cfg(not(target_os = "uefi"))]
            console: Console::default(),
            worker: DiscernedEntity::new(WORKER),
            dispatch: [Dispatch::new(WORKER), Dispatch::new(PEER)],
            fallback: DiscernedEntity::new(BACKUP),
            health: Health::Ready,
            generation: 1,
            paused: false,
            tick: 0,
            attempt: 0,
            seq: 0,
            decisions: 0,
            completed: 0,
            failed: 0,
            #[cfg(any(test, feature = "diagnostics"))]
            probe_op: TaskOp::Run,
            quiet: 0,
            wakes: 0,
            missed: 0,
            samples: None,
            observed: 0,
        })
    }

    fn generation(&self, worker: EntityId) -> u32 {
        if worker == WORKER {
            self.generation
        } else {
            1
        }
    }

    #[cfg(not(target_os = "uefi"))]
    fn issue(&mut self, k: &mut Kernel, target: EntityId, n: u32) -> Result<Pending, Error> {
        let (caller, _) = self.b.caller(target).ok_or(Error::Admission)?;
        // A declined attempt must never reuse evidence or count as accepted work.
        let trace = self.attempt.checked_add(1).ok_or(Error::Evidence)?;
        self.attempt = trace;
        let seq = self.seq.checked_add(1).ok_or(Error::Evidence)?;
        let decision = self.decisions.checked_add(1).ok_or(Error::Evidence)?;
        let event = SensoryEvent {
            channel: SensoryChannel::Tvak,
            source_entity: CLIENT,
            band: BAND,
            trace_id: trace,
            word: u64::from(n),
            tick: self.tick,
            epistemic: EpistemicSource::Pratyaksha,
            well_formed: true,
        };
        // The retained ingress entity is generation one. A restarted destination has
        // its own generation which is checked again at completion.
        let p = self
            .mind
            .perceive_witnessed(&event, 1, 1, self.tick)
            .map_err(|e| match e {
                aios_manomaya::FocusError::Stale | aios_manomaya::FocusError::Afflicted => {
                    Error::Rejected
                }
                _ => Error::Deferred,
            })?;
        let focus = self
            .mind
            .step(false, false)
            .focused
            .ok_or(Error::Evidence)?;
        if focus.trace_id != trace || focus.entity != CLIENT {
            return Err(Error::Evidence);
        }
        let proposal = IntentProposal {
            entity: p.source_entity,
            effector: EffectorKind::Vak,
            band: p.band,
            vritti: p.vritti,
            source: p.epistemic,
            risk_override: None,
            cost: 1,
            trace_id: p.trace_id,
            word: p.word,
        };
        let generation = u64::from(self.generation(target));
        let scope = EffectScope {
            subject_generation: 1,
            target,
            target_generation: generation,
            expires_at: self.tick.checked_add(1).ok_or(Error::Time)?,
        };
        let approved =
            match self
                .mind
                .propose_scoped_from(&self.b, &p, self.tick, proposal, scope, &[])
            {
                SamkalpaOutcome::Cleared(approved) => approved,
                SamkalpaOutcome::Vetoed => return Err(Error::Rejected),
                SamkalpaOutcome::Deferred => return Err(Error::Deferred),
            };
        if *approved.proposal() != proposal {
            self.mind.cancel_approval(CLIENT, 1, trace);
            return Err(Error::Evidence);
        }
        let mut port = Port::new(&mut self.b, k, target, caller, generation);
        let action = self
            .mind
            .execute_approved(approved, &mut port, 1, self.tick, &[], None)
            .map_err(|e| match e {
                EffectError::Deferred => Error::Deferred,
                EffectError::Expired | EffectError::Vetoed | EffectError::Cancelled => {
                    Error::Rejected
                }
                EffectError::Constrained => Error::Preview,
                _ => Error::Transport,
            })?;
        let issued = port.into_transfer();
        if action == EffectOutcome::ConstrainedPreview && issued.is_none() {
            return Err(Error::Preview);
        }
        if action != EffectOutcome::Spoken {
            return Err(Error::Transport);
        }
        let (request, receipt) = issued.ok_or(Error::Transport)?;
        self.seq = seq;
        self.decisions = decision;
        Ok(Pending {
            receipt,
            seq,
            caller,
            issued_at: self.tick,
            decision: self.decisions,
            generation: self.generation(target),
            request,
        })
    }

    fn outstanding(&self) -> u64 {
        self.seq - self.completed - self.failed
    }

    fn refusal(out: &mut impl Write, error: Error) -> Result<(), Error> {
        match error {
            Error::Rejected => writeln!(out, "REJECTED")?,
            Error::Deferred => writeln!(out, "DEFERRED")?,
            Error::Preview => writeln!(out, "PREVIEW")?,
            other => return Err(other),
        }
        Ok(())
    }

    fn complete(
        &mut self,
        k: &mut Kernel,
        out: &mut impl Write,
        p: Pending,
        reply: Response,
    ) -> Result<(), Error> {
        // Keep a wrong or expired completion out of the success path even if the
        // two calls have identical destinations and payloads. Only same-pulse
        // responses are supported by this cooperative console.
        if reply.request_trace != p.request.trace()
            || !k.caller_is_live(p.caller)
            || self.generation(p.request.destination()) != p.generation
        {
            return Err(Error::Correlation);
        }
        let target = p.request.destination();
        let lane = if target == WORKER { 'Q' } else { 'P' };
        // A correctly correlated Pong must be drained even when its
        // original foreground pulse has elapsed. Never drain a foreign reply.
        let outcome = match reply.outcome {
            Ok(t) => {
                let s = t.receive(&mut self.b, k)?;
                if self.tick == p.issued_at {
                    Ok((s, t.trace()))
                } else {
                    Err(TaskFailure::ExpiredPulse)
                }
            }
            Err(reason) => Err(reason),
        };
        let (s, reply_trace) = match outcome {
            Ok(s) => s,
            Err(reason) => {
                if !k.finish(p.receipt, false) {
                    return Err(Error::Correlation);
                }
                self.failed += 1;
                self.settled(k, &p, Some(reason));
                #[cfg(target_os = "uefi")]
                self.remember(p.key, false);
                writeln!(
                    out,
                    "FAILED lane={} input={} seq={} decision={} gen={} sent={} tick={} reason={}",
                    lane,
                    p.request.word(),
                    p.seq,
                    p.decision,
                    p.generation,
                    p.request.trace(),
                    self.tick,
                    reason.reason()
                )?;
                return self.stop_task(out, target, reason, false);
            }
        };
        if s.flow.source_entity != target
            || s.destination != CLIENT
            || s.word != p.request.word() + if target == WORKER { 1 } else { 2 }
            || s.kind != SignalKind::Ipc(IpcOp::Pong)
        {
            return Err(Error::Correlation);
        }
        if !k.finish(p.receipt, true) {
            return Err(Error::Correlation);
        }
        self.completed += 1;
        self.settled(k, &p, None);
        #[cfg(target_os = "uefi")]
        self.remember(p.key, true);
        self.observed |= if target == WORKER { 1 } else { 2 };
        if self.observed == 3 {
            // Independent evidence of both services before any diagnostic fault.
            self.b.record_slot_health(BootSlot::A, SlotHealth::Healthy);
            self.observed |= 4;
        }
        writeln!(
            out,
            "REPLY lane={} input={} output={} seq={} decision={} gen={} sent={} recv={} tick={}",
            lane,
            p.request.word(),
            s.word,
            p.seq,
            p.decision,
            p.generation,
            p.request.trace(),
            reply_trace,
            self.tick
        )?;
        Ok(())
    }

    fn request(
        &mut self,
        k: &mut Kernel,
        out: &mut impl Write,
        lane: u8,
        n: u32,
    ) -> Result<(), Error> {
        let target = if lane == b'P' { PEER } else { WORKER };
        let generation = self.generation(target);
        let input = self.input(k, generation);
        // Only the diagnostic profile can select a fault after *both*
        // ordinary IPC admissions. The original client sequence is retained.
        #[cfg(any(test, feature = "diagnostics"))]
        let (lane, ops) = match lane {
            b'F' | b'X' | b'T' if !self.paused && self.observed != 7 => {
                self.refused(k, generation);
                writeln!(out, "REJECTED")?;
                return Ok(());
            }
            b'F' => (b'B', [TaskOp::Fault, TaskOp::Run]),
            b'X' => (b'B', [TaskOp::Probe, TaskOp::Run]),
            b'T' => (b'B', [TaskOp::Run, TaskOp::Overrun]),
            _ => (lane, [TaskOp::Run; 2]),
        };
        #[cfg(not(any(test, feature = "diagnostics")))]
        let ops = [TaskOp::Run; 2];
        let lane = match self
            .select(lane)
            .inspect_err(|_| self.refused(k, generation))?
        {
            msg::PAUSED => {
                self.refused(k, generation);
                writeln!(out, "PAUSED")?;
                return Ok(());
            }
            msg::UNAVAILABLE => {
                self.refused(k, generation);
                writeln!(out, "UNAVAILABLE")?;
                return Ok(());
            }
            msg::DEFER => {
                self.refused(k, generation);
                writeln!(out, "DEFERRED")?;
                return Ok(());
            }
            choice @ (msg::Q | msg::P | msg::B) if !self.paused && choice == u64::from(lane) => {
                choice as u8
            }
            _ => {
                self.refused(k, generation);
                return Err(self.policy.refuse());
            }
        };
        let first = match self.issue(k, target, n) {
            Ok(first) => first,
            Err(e) => {
                self.refused(k, generation);
                return Self::refusal(out, e);
            }
        };
        self.issued(k, &first, input);
        if lane == b'B' {
            // Both real IPC requests are outstanding before either worker runs.
            let peer = self.generation(PEER);
            let input = self.input(k, peer);
            let second = match self.issue(k, PEER, n) {
                Ok(second) => second,
                Err(e) => {
                    self.refused(k, peer);
                    // Q already owns an accepted request even if P declines.
                    let response = first.respond(&mut self.b, k, &mut self.workers, ops[0])?;
                    self.complete(k, out, first, response)?;
                    let result = Self::refusal(out, e);
                    self.history.outputs.interrupted = result.is_err();
                    return result;
                }
            };
            self.issued(k, &second, input);
            let r2 = second.respond(&mut self.b, k, &mut self.workers, ops[1])?;
            let r1 = first.respond(&mut self.b, k, &mut self.workers, ops[0])?;
            #[cfg(any(test, feature = "diagnostics"))]
            if ops[0] == TaskOp::Probe {
                // This diagnostic also exercises a real failed restart probe.
                self.probe_op = TaskOp::Overrun;
            }
            self.complete(k, out, second, r2)?;
            self.complete(k, out, first, r1)?;
        } else {
            let r = first.respond(&mut self.b, k, &mut self.workers, TaskOp::Run)?;
            self.complete(k, out, first, r)?;
        }
        Ok(())
    }

    pub fn bind_console(
        &mut self,
        #[cfg(target_os = "uefi")] driver: aios_kernel::arch::Domain,
    ) -> Result<crate::device_registry::Console, Error> {
        crate::device_registry::Console::start(
            self.b.console_policy(CLIENT),
            &mut self.staging,
            #[cfg(target_os = "uefi")]
            driver,
        )
        .map_err(|_| Error::Device)
    }

    /// A single bounded grant in each direction. The transport has no
    /// entitlement to poll another endpoint or retain a page between calls.
    pub fn pulse_console(
        &mut self,
        k: &mut Kernel,
        now: u64,
        port: &mut crate::device_registry::Console,
        sample: impl FnOnce() -> u64,
    ) -> Result<u64, Error> {
        if now <= self.tick {
            return Err(Error::Time);
        }
        #[cfg(target_os = "uefi")]
        if !self.ready_for_turn(port) {
            // The clock may advance while waiting for an existing window.
            // No polling of the FIFO, no grants, no change to held input.
            self.advance_sample(now)?;
            return Ok(now);
        }
        #[cfg(target_os = "uefi")]
        if self.clear_pending {
            self.console.clear()?;
            self.clear_pending = false;
        }
        let prior_quiet = self.quiet;
        let (input, len) = if self.held_command.is_some() {
            ([0; aios_vijnanamaya::console_grant::RX_MAX], 0)
        } else if let Some((bytes, len, epoch)) = self.held_input.take() {
            let state = k.counts();
            if state.stopped || state.epoch != epoch {
                self.withheld(now)?;
                return Ok(now);
            }
            (bytes, len)
        } else {
            let mut bytes = [0; aios_vijnanamaya::console_grant::RX_MAX];
            let len = port
                .read(
                    self.b.console_policy(CLIENT),
                    k.staging_port(),
                    now,
                    &mut bytes,
                )
                .map_err(|_| Error::Device)?;
            #[cfg(target_os = "uefi")]
            if port.read_paused() {
                // A periodic IRQ occurred. Return with the original tick so
                // the foreground polls the operator before any new decision.
                self.advance_sample(now)?;
                self.held_input = Some((bytes, len, k.counts().epoch));
                return Ok(now);
            }
            (bytes, len)
        };
        #[cfg(target_os = "uefi")]
        let _raw = self.console.stage(&input[..len])?;
        self.history.line.receive(&input[..len]);
        #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
        if let Some(raw @ b'j'..=b'v') = _raw {
            self.withheld(now)?;
            match raw {
                b'j'..=b'l' => self.interrupt_policy(raw)?,
                b'm'..=b't' => self.interrupt_mind(k, raw)?,
                b'u' if self.console.interrupt(b'j') => {
                    aios_kernel::serial::writeln("DOMAIN runtime offline")
                }
                b'v' if port.interrupt(b'j') => {
                    aios_kernel::serial::writeln("DOMAIN driver offline")
                }
                _ => return Err(Error::Evidence),
            }
            return Ok(now);
        }
        #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
        if _raw == Some(b'~') {
            self.withheld(now)?;
            if self.select(b'B')? != msg::B
                || !self.begin_pressure(k, port)
                || !self.pressure_step()
            {
                return Err(Error::Evidence);
            }
            self.policy.suspend();
            self.mind.slot.suspend();
            self.pressure_active = true;
            aios_kernel::serial::writeln("PRESSURE");
            return Ok(now);
        }
        #[cfg(not(target_os = "uefi"))]
        let mut data = input[..len].iter().copied();
        let mut out = crate::device_registry::ResponseBuffer::new();
        #[cfg(target_os = "uefi")]
        let pulse = self.pulse(k, now, &mut out);
        #[cfg(not(target_os = "uefi"))]
        let pulse = self.pulse(k, now, || data.next(), &mut out).and_then(|()| {
            if data.next().is_some() {
                Err(Error::Transport)
            } else {
                Ok(())
            }
        });
        let sent = self.finish_console(k, port, sample, out.bytes(), pulse)?;
        if len == 0 && out.bytes().is_empty() && self.quiet > prior_quiet {
            self.idle_observation(k);
        }
        Ok(sent)
    }

    /// Begin at the post-handoff boundary. Only IRQ-backed service may use
    /// this path. Ordinary host fixtures advance the simulated clock directly.
    pub fn bind_timer(&mut self, start: u64) -> Result<(), Error> {
        if self.samples.is_some() || self.tick != 0 {
            return Err(Error::Time);
        }
        self.samples = Some(aios_kernel::samples::Cursor::after(start));
        self.tick = start;
        Ok(())
    }

    fn control(&mut self, k: &mut Kernel, out: &mut impl Write, cmd: Command) -> Result<(), Error> {
        match cmd {
            #[cfg(target_os = "uefi")]
            Command::Paused => {
                self.input(k, 0);
                self.refused(k, 0);
                writeln!(out, "PAUSED")?;
            }
            Command::Stop => {
                #[cfg(not(target_os = "uefi"))]
                {
                    self.paused = true;
                }
                writeln!(out, "STOPPED")?;
            }
            Command::Resume => {
                #[cfg(not(target_os = "uefi"))]
                {
                    self.paused = false;
                }
                writeln!(out, "RESUMED")?;
            }
            Command::Status => self.status(k, out)?,
            Command::Cancel => {
                #[cfg(not(target_os = "uefi"))]
                let cancelled = self.mind.cancel_pending(CLIENT);
                #[cfg(target_os = "uefi")]
                let cancelled = self.mind.cancel_pending()?;
                writeln!(
                    out,
                    "CANCELLED pending={} issued={}",
                    cancelled,
                    self.outstanding()
                )?;
            }
            Command::Request(lane, n) => {
                let mut render = delivery::Render {
                    writer: out,
                    failed: false,
                };
                let result = self.request(k, &mut render, lane, n);
                if render.failed {
                    self.output_failure(k);
                    return result.and(Err(Error::Output));
                }
                result?;
            }
            #[cfg(any(test, feature = "diagnostics"))]
            Command::Stall(fatal)
                if !self.paused && self.health == Health::Ready && self.observed == 7 =>
            {
                // Only the diagnostic profile selects the fixed exception entry.
                // The CPU must actually deliver the fault before L2 records it.
                let op = if fatal { TaskOp::Probe } else { TaskOp::Fault };
                let reason = invoke(&mut self.workers, 0, op, 0, self.tick)
                    .err()
                    .ok_or(Error::Recovery)?;
                self.stop_task(out, WORKER, reason, fatal)?;
            }
            #[cfg(any(test, feature = "diagnostics"))]
            Command::Stall(_) => writeln!(out, "REJECTED")?,
            Command::Reject => {
                self.input(k, 0);
                self.refused(k, 0);
                writeln!(out, "REJECTED")?;
            }
        }
        Ok(())
    }

    fn advance_sample(&mut self, now: u64) -> Result<(), Error> {
        if now <= self.tick {
            return Err(Error::Time);
        }
        if let Some(s) = &mut self.samples {
            s.drain(now).map_err(|reason| Error::Capture {
                after: self.tick,
                through: now,
                reason,
            })?;
            if s.captured != now - s.start {
                return Err(Error::Time);
            }
        }
        if self.tick != 0 || self.samples.is_some() {
            self.missed += now - self.tick - 1;
        }
        self.tick = now;
        self.wakes += 1;
        Ok(())
    }

    /// Drain clock samples without executing ordinary scheduling or device grants.
    pub fn withheld(&mut self, now: u64) -> Result<(), Error> {
        self.held_input = None;
        self.held_command = None;
        #[cfg(not(target_os = "uefi"))]
        {
            self.console = Console::default();
        }
        #[cfg(target_os = "uefi")]
        {
            self.clear_pending = true;
        }
        self.advance_sample(now)
    }

    #[cfg(all(feature = "diagnostics", target_os = "uefi"))]
    pub fn clear_pressure(&mut self) {
        self.pressure_active = false;
    }

    pub fn under_pressure(&self) -> bool {
        #[cfg(any(test, feature = "diagnostics"))]
        {
            self.pressure.is_some() && self.pressure_active
        }
        #[cfg(not(any(test, feature = "diagnostics")))]
        {
            false
        }
    }

    /// One sampled IRQ wake. A complete frame uses at most two sends and two replies.
    /// The caller only refreshes the watchdog after a successful foreground pulse.
    pub fn pulse(
        &mut self,
        k: &mut Kernel,
        now: u64,
        #[cfg(not(target_os = "uefi"))] mut read: impl FnMut() -> Option<u8>,
        out: &mut impl Write,
    ) -> Result<(), Error> {
        self.history.begin_pulse();
        self.advance_sample(now)?;
        let at = SampledTick(now);
        let mask = self.policy.ask(msg::heartbeat(
            self.policy.generation(),
            self.health == Health::Ready,
            self.dispatch[1].fault().is_none(),
        ))?;
        if mask & msg::HB_CLIENT == 0
            || mask & !7 != 0
            || (mask & msg::HB_Q != 0 && self.health != Health::Ready)
            || (mask & msg::HB_P != 0 && self.dispatch[1].fault().is_some())
        {
            return Err(self.policy.refuse());
        }
        for (id, bit) in [
            (CLIENT, msg::HB_CLIENT),
            (PEER, msg::HB_P),
            (WORKER, msg::HB_Q),
        ] {
            if mask & bit == 0 {
                continue;
            }
            // Idle tasks have no pending call. A recorded fault withholds
            // the heartbeat until a new generation proves it can answer.
            let (caller, _) = self.b.caller(id).ok_or(Error::Admission)?;
            if !k.caller_is_live(caller) || k.pending_len(id) != 0 {
                return Err(Error::Transport);
            }
            self.b
                .record_heartbeat(id, &at)
                .map_err(|_| Error::Supervisor)?;
        }
        let state = self
            .b
            .self_heal_cycle(k, &at, || {})
            .map_err(|_| Error::Supervisor)?;
        for id in state.expired.into_iter().flatten() {
            if id == PEER && self.dispatch[1].fault().is_some() {
                #[cfg(not(target_os = "uefi"))]
                self.mind.forget_entity(PEER);
                #[cfg(target_os = "uefi")]
                self.mind.forget(PEER, 1)?;
                writeln!(out, "PEER_CONTAINED tick={}", now)?;
                continue;
            }
            if id != WORKER {
                return Err(Error::Supervisor);
            }
            if self.health == Health::Retiring {
                if self.b.caller(WORKER).is_some() || !self.b.is_quarantined(WORKER) {
                    return Err(Error::Recovery);
                }
                self.health = Health::Contained;
                writeln!(out, "CONTAINED gen={} tick={}", self.generation, now)?;
                continue;
            }
            let Health::Withheld { fatal, earliest } = self.health else {
                return Err(Error::Supervisor);
            };
            #[cfg(not(target_os = "uefi"))]
            self.mind.forget_entity(WORKER);
            #[cfg(target_os = "uefi")]
            self.mind.forget(WORKER, self.generation)?;
            if self.dispatch[0]
                .fault()
                .is_none_or(|f| f.generation != self.generation || f.tick >= now)
            {
                return Err(Error::Recovery);
            }
            writeln!(out, "EXPIRED tick={}", now)?;
            self.worker.inject(if fatal {
                FaultKind::Fatal
            } else {
                FaultKind::Persistent
            });
            if fatal {
                self.fallback.inject(FaultKind::Fatal)
            }
            self.health = Health::Recovering { earliest };
        }
        if matches!(self.health,Health::Recovering{earliest} if now>=earliest) {
            self.recover(k, out)?;
        }
        if let Some(request) = self.held_command.take() {
            let cmd = request.resume(k, self.generation, now);
            #[cfg(target_os = "uefi")]
            if self.policy.waited() && matches!(cmd, Command::Request(..)) {
                // Retain the original age, never renew it on a second wait.
                self.held_command = Some(request);
                return Ok(());
            }
            return self.control(k, out, cmd);
        }
        #[cfg(target_os = "uefi")]
        {
            let (cmd, paused) = self.console.decode(now, self.generation)?;
            self.paused = paused;
            if let Some(cmd) = cmd {
                // Finish COMMIT/TIME together. An intervening CLEAR would
                // otherwise be taken as a scalar. Poll before new authority.
                if let Command::Request(lane, word) = cmd {
                    if self.console.waited() || self.policy.waited() {
                        self.held_command =
                            Some(turn::Request::new(k, self.generation, now, lane, word));
                        return Ok(());
                    }
                }
                return self.control(k, out, cmd);
            }
        }
        #[cfg(not(target_os = "uefi"))]
        for _ in 0..16 {
            let Some(byte) = read() else { break };
            if let Some(cmd) = self.console.push(byte, now, self.generation) {
                return self.control(k, out, cmd);
            }
        }
        self.quiet += 1;
        #[cfg(not(target_os = "uefi"))]
        if !self.paused
            && self.mind.focus().normal_count() == 0
            && !self.mind.focus().has_override()
        {
            self.mind.step(false, false);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
