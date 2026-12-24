//! One retained, single-core service. No firmware callbacks, dynamic allocation or model.
//! A serial frame is a local observation. It can only ask the two fixed workers to
//! transform a number. Operator controls are handled outside the ordinary focus queue.

use crate::workloads::{TaskOp, Workers};
use aios_contracts::{
    BootSlot, CadenceBand, EffectorKind, EntityId, EpistemicSource, IpcOp, SensoryChannel,
    SensoryEvent, SignalKind, SlotHealth,
};
use aios_kernel::{CallerContext, Kernel, VitalityAuthority};
use aios_manomaya::EffectScope;
use aios_manomaya::{EffectError, EffectOutcome, IntentProposal, ManasEngine, SamkalpaOutcome};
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

mod worker;
use worker::{invoke, TaskFailure};

pub struct Service {
    workers: Workers,
    b: Supervisor,
    staging: Option<aios_kernel::frames::StagingRight>,
    mind: ManasEngine,
    console: Console,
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
    pub fn start(k: &mut Kernel) -> Result<Self, Error> {
        use aios_vijnanamaya::console_grant::{RX_MAX, TX_MAX};
        let creator = k.mint_vitality().ok_or(Error::Admission)?;
        #[cfg(all(feature = "diagnostics", target_os = "uefi"))]
        crate::qualification::retirement(k, creator).map_err(|_| Error::Evidence)?;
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
            workers: Workers::default(),
            b,
            staging: Some(staging),
            mind: ManasEngine::new(),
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

    #[cfg(target_os = "uefi")]
    pub fn install_workers(&mut self, bank: aios_kernel::arch::DispatchBank) -> &mut Workers {
        self.workers = Workers::installed(bank);
        &mut self.workers
    }

    fn generation(&self, worker: EntityId) -> u32 {
        if worker == WORKER {
            self.generation
        } else {
            1
        }
    }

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
        let request = issued.ok_or(Error::Transport)?;
        self.seq = seq;
        self.decisions = decision;
        Ok(Pending {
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
                    Err(TaskFailure::Late)
                }
            }
            Err(reason) => Err(reason),
        };
        let (s, reply_trace) = match outcome {
            Ok(s) => s,
            Err(reason) => {
                self.failed += 1;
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
        self.completed += 1;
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
        if self.paused {
            writeln!(out, "PAUSED")?;
            return Ok(());
        }
        // Only the diagnostic profile can select a fault after *both*
        // ordinary IPC admissions. The original client sequence is retained.
        #[cfg(any(test, feature = "diagnostics"))]
        let (lane, ops) = match lane {
            b'F' | b'X' | b'T' if self.observed != 7 => {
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
        if (lane != b'P' && self.health != Health::Ready)
            || (lane != b'Q' && self.dispatch[1].fault().is_some())
        {
            writeln!(out, "UNAVAILABLE")?;
            return Ok(());
        }
        let count = if lane == b'B' { 2 } else { 1 };
        if (lane != b'P' && !self.dispatch[0].permits(&self.b, self.generation))
            || (lane != b'Q' && !self.dispatch[1].permits(&self.b, 1))
            || self.mind.focus().normal_count() != 0
            || self.mind.focus().has_override()
            || self.b.credits(CLIENT) < count
            || (lane != b'P' && self.b.credits(WORKER) == 0)
            || (lane != b'Q' && self.b.credits(PEER) == 0)
        {
            writeln!(out, "DEFERRED")?;
            return Ok(());
        }
        let first = match self.issue(k, if lane == b'P' { PEER } else { WORKER }, n) {
            Ok(first) => first,
            Err(e) => return Self::refusal(out, e),
        };
        if lane == b'B' {
            // Both real IPC requests are outstanding before either worker runs.
            let second = match self.issue(k, PEER, n) {
                Ok(second) => second,
                Err(e) => {
                    // Q already owns an accepted request even if P declines.
                    let response = first.respond(&mut self.b, k, &mut self.workers, ops[0])?;
                    self.complete(k, out, first, response)?;
                    return Self::refusal(out, e);
                }
            };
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

    pub fn bind_console(&mut self) -> Result<crate::device_registry::Console, Error> {
        crate::device_registry::Console::start(self.b.console_policy(CLIENT), &mut self.staging)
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
        let mut input = [0; aios_vijnanamaya::console_grant::RX_MAX];
        let len = port
            .read(
                self.b.console_policy(CLIENT),
                k.staging_port(),
                now,
                &mut input,
            )
            .map_err(|_| Error::Device)?;
        let mut data = input[..len].iter().copied();
        let mut out = crate::device_registry::ResponseBuffer::new();
        self.pulse(k, now, || data.next(), &mut out)?;
        if data.next().is_some() {
            return Err(Error::Transport);
        }
        port.write(
            self.b.console_policy(CLIENT),
            k.staging_port(),
            now,
            sample,
            out.bytes(),
        )
        .map_err(|_| Error::Output)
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
            Command::Stop => {
                self.paused = true;
                writeln!(out, "STOPPED")?;
            }
            Command::Resume => {
                self.paused = false;
                writeln!(out, "RESUMED")?;
            }
            Command::Status => self.status(k, out)?,
            Command::Cancel => {
                let cancelled = self.mind.cancel_pending(CLIENT);
                writeln!(
                    out,
                    "CANCELLED pending={} issued={}",
                    cancelled,
                    self.outstanding()
                )?;
            }
            Command::Request(lane, n) => self.request(k, out, lane, n)?,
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
            Command::Reject => writeln!(out, "REJECTED")?,
        }
        Ok(())
    }

    /// One sampled IRQ wake. A complete frame uses at most two sends and two replies.
    /// The caller only refreshes the watchdog after a successful foreground pulse.
    pub fn pulse(
        &mut self,
        k: &mut Kernel,
        now: u64,
        mut read: impl FnMut() -> Option<u8>,
        out: &mut impl Write,
    ) -> Result<(), Error> {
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
        let at = SampledTick(now);
        for id in [CLIENT, PEER, WORKER] {
            if (id == WORKER && self.health != Health::Ready)
                || (id == PEER && self.dispatch[1].fault().is_some())
            {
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
                self.mind.forget_entity(PEER);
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
            self.mind.forget_entity(WORKER);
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
        for _ in 0..16 {
            let Some(byte) = read() else { break };
            if let Some(cmd) = self.console.push(byte, now, self.generation) {
                return self.control(k, out, cmd);
            }
        }
        self.quiet += 1;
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
