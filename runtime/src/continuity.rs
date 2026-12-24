//! One retained, single-core service. No firmware callbacks, dynamic allocation or model.
//! A serial frame is a local observation. It can only ask the two fixed workers to
//! transform a number. Operator controls are handled outside the ordinary focus queue.

use aios_contracts::{
    BootSlot, CadenceBand, EffectorKind, EntityId, EpistemicSource, FlowMeta, IpcMessage, IpcOp,
    LadderOutcome, SensoryChannel, SensoryEvent, Signal, SignalKind, SlotHealth,
};
use aios_contracts::{DiscernmentGate, DiscernmentVerdict};
use aios_kernel::{
    arch::{self, TaskExit, TaskOp},
    CallerContext, Kernel, VitalityAuthority,
};
use aios_manomaya::EffectScope;
use aios_manomaya::{
    EffectError, EffectOutcome, IntentProposal, KarmendriyaPort, ManasEngine, SamkalpaOutcome,
};
use aios_vijnanamaya::execution::{Dispatch, FaultRecord};
use aios_vijnanamaya::{
    kala::SampledTick,
    niscaya::{DiscernedEntity, FaultKind},
    BuddhiEngine,
};
use core::{fmt::Write, num::NonZeroU32};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Request(u8, u32),
    Stop,
    Cancel,
    Resume,
    Status,
    Reject,
    #[cfg(any(test, feature = "diagnostics"))]
    Stall(bool),
}

#[derive(Default)]
struct Console {
    data: [u8; 9],
    len: usize,
    discard: bool,
    after_stop: bool,
    started: u64,
    generation: u32,
}

impl Console {
    fn push(&mut self, byte: u8, now: u64, generation: u32) -> Option<Command> {
        if byte == b'!' {
            self.len = 0;
            self.discard = false;
            self.after_stop = true;
            return Some(Command::Stop);
        }
        if self.after_stop {
            self.after_stop = !matches!(byte, b'\n' | b'\r');
            return None;
        }
        if self.len == 0 {
            self.started = now;
            self.generation = generation;
        } else if now.saturating_sub(self.started) > aios_manomaya::MAX_SMRTI_AGE_TICKS
            || self.generation != generation
        {
            self.discard = true;
        }
        if byte != b'\n' && byte != b'\r' {
            if self.len == self.data.len() {
                self.discard = true;
            } else {
                self.data[self.len] = byte;
                self.len += 1;
            }
            return None;
        }
        let frame = &self.data[..self.len];
        self.len = 0;
        if core::mem::take(&mut self.discard) {
            return Some(Command::Reject);
        }
        Some(match frame {
            b"" => return None,
            b"?" => Command::Status,
            b"C" => Command::Cancel,
            b"R" => Command::Resume,
            #[cfg(any(test, feature = "diagnostics"))]
            b"F" | b"X" => Command::Stall(frame == b"X"),
            [lane, digits @ ..]
                if (matches!(lane, b'Q' | b'P' | b'B')
                    || cfg!(any(test, feature = "diagnostics"))
                        && matches!(lane, b'F' | b'X' | b'T'))
                    && digits.len() == 8
                    && digits.iter().all(u8::is_ascii_hexdigit) =>
            {
                let n = digits
                    .iter()
                    .fold(0, |n, b| (n << 4) | (*b as char).to_digit(16).unwrap_or(0));
                Command::Request(*lane, n)
            }
            _ => Command::Reject,
        })
    }
}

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

#[derive(Clone, Copy)]
struct Transfer {
    from: EntityId,
    to: EntityId,
    op: IpcOp,
    word: u64,
    trace: u64,
}

impl Transfer {
    fn issue(
        b: &mut Supervisor,
        k: &mut Kernel,
        from: EntityId,
        to: EntityId,
        op: IpcOp,
        word: u64,
        seq: u64,
    ) -> Result<Self, Error> {
        let (_, capability) = b.caller(from).ok_or(Error::Admission)?;
        let msg = IpcMessage {
            capability,
            from,
            to,
            op,
            flow: FlowMeta::new(BAND, seq, from),
            stream: None,
            word,
        };
        // L1 assigns the actual mailbox trace independently of the decision number.
        let trace = b
            .spanda_send(k, msg, NonZeroU32::MIN)
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            from,
            to,
            op,
            word,
            trace,
        })
    }
    fn verify(self, s: Signal) -> Result<Signal, Error> {
        if s.flow.source_entity != self.from
            || s.destination != self.to
            || s.kind != SignalKind::Ipc(self.op)
            || s.flow.trace_id != self.trace
            || s.flow.cadence_band != BAND
            || s.word != self.word
            || s.stream.is_some()
        {
            return Err(Error::Correlation);
        }
        Ok(s)
    }
    fn receive(self, b: &mut Supervisor, k: &mut Kernel) -> Result<Signal, Error> {
        self.verify(b.spanda_recv(k, self.to).map_err(|_| Error::Transport)?)
    }
}

struct Port<'a> {
    b: &'a mut Supervisor,
    k: &'a mut Kernel,
    target: EntityId,
    recipient: CallerContext,
    generation: u64,
    issued: Option<Transfer>,
}

fn can_exchange(b: &Supervisor, k: &Kernel, id: EntityId) -> bool {
    b.caller(id).is_some_and(|(caller, cap)| {
        k.check_capability(
            caller,
            cap,
            aios_contracts::Rights::SEND.union(aios_contracts::Rights::RECV),
        )
    })
}

impl KarmendriyaPort for Port<'_> {
    fn recheck(&self, p: &IntentProposal, scope: &EffectScope) -> DiscernmentVerdict {
        if p.entity != CLIENT
            || p.effector != EffectorKind::Vak
            || p.cost != 1
            || p.band != BAND
            || self.issued.is_some()
            || scope.subject_generation != 1
            || scope.target != self.target
            || scope.target_generation != self.generation
            || self.b.caller(self.target).map(|v| v.0) != Some(self.recipient)
            || !can_exchange(self.b, self.k, self.target)
            || !can_exchange(self.b, self.k, CLIENT)
            || self.b.is_quarantined(self.target)
            || self.b.awaiting_probe(self.target)
        {
            return DiscernmentVerdict::Veto;
        }
        self.b.discern(&p.as_request())
    }
    fn speak(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        seq: u64,
        word: u64,
    ) -> Result<(), EffectError> {
        if entity != CLIENT || band != BAND || self.issued.is_some() {
            return Err(EffectError::PortRejected);
        }
        self.issued = Some(
            Transfer::issue(self.b, self.k, entity, self.target, IpcOp::Ping, word, seq)
                .map_err(|_| EffectError::PortRejected)?,
        );
        Ok(())
    }
    fn route(&mut self, _: EntityId, _: CadenceBand, _: u64, _: u64) -> Result<(), EffectError> {
        Err(EffectError::PortRejected)
    }
    fn spawn(&mut self, _: EntityId, _: u64) -> Result<EntityId, EffectError> {
        Err(EffectError::PortRejected)
    }
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TaskFailure {
    Fault(u64, u64),
    Preempted,
    Unavailable,
    Late,
    Invalid,
}

impl TaskFailure {
    fn reason(self) -> &'static str {
        match self {
            Self::Fault(..) => "fault",
            Self::Preempted => "preempted",
            Self::Unavailable => "unavailable",
            Self::Late => "late",
            Self::Invalid => "invalid",
        }
    }
}

// A returned number is eligible for a Pong only inside the live heartbeat
// window. A late computation cannot turn a timed-out request into a success.
fn invoke(slot: usize, op: TaskOp, input: u64, issued: u64) -> Result<u64, TaskFailure> {
    let expired = || {
        cfg!(target_os = "uefi")
            && aios_kernel::time::irq_ticks().saturating_sub(issued)
                > aios_vijnanamaya::pramana::HEARTBEAT_TIMEOUT
    };
    if expired() {
        return Err(TaskFailure::Late);
    }
    match arch::task_call(slot, op, input) {
        TaskExit::Fault { code, address } => Err(TaskFailure::Fault(code, address)),
        TaskExit::Preempted => Err(TaskFailure::Preempted),
        TaskExit::Unavailable => Err(TaskFailure::Unavailable),
        TaskExit::Returned(_) if expired() => Err(TaskFailure::Late),
        TaskExit::Returned(n)
            if op == TaskOp::Run && input.checked_add(1 + slot as u64) == Some(n) =>
        {
            Ok(n)
        }
        TaskExit::Returned(_) => Err(TaskFailure::Invalid),
    }
}

impl Pending {
    // A worker can only act on a request actually received from L1.
    fn respond(&self, b: &mut Supervisor, k: &mut Kernel, op: TaskOp) -> Result<Response, Error> {
        if !k.caller_is_live(self.caller) {
            return Err(Error::Correlation);
        }
        let received = self.request.receive(b, k)?;
        let slot = match received.destination {
            WORKER => 0,
            PEER => 1,
            _ => return Err(Error::Correlation),
        };
        let outcome = match invoke(slot, op, received.word, self.issued_at) {
            Ok(result) => Ok(Transfer::issue(
                b,
                k,
                received.destination,
                CLIENT,
                IpcOp::Pong,
                result,
                self.seq,
            )?),
            Err(reason) => Err(reason),
        };
        Ok(Response {
            request_trace: received.flow.trace_id,
            outcome,
        })
    }
}

pub struct Service {
    b: Supervisor,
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
        let mut b = Supervisor::new(k.mint_vitality().ok_or(Error::Admission)?);
        for id in [CLIENT, WORKER, PEER] {
            b.admit(k, id, 64).map_err(|_| Error::Admission)?;
        }
        Ok(Self {
            b,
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
        let mut port = Port {
            b: &mut self.b,
            k,
            target,
            recipient: caller,
            generation,
            issued: None,
        };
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
        if action == EffectOutcome::ConstrainedPreview && port.issued.is_none() {
            return Err(Error::Preview);
        }
        if action != EffectOutcome::Spoken {
            return Err(Error::Transport);
        }
        let request = port.issued.ok_or(Error::Transport)?;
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

    // Refrain from renewing only the faulting identity. L2 reclaims its
    // capability and holder at expiry. P has no independent replacement.
    fn stop_task(
        &mut self,
        out: &mut impl Write,
        entity: EntityId,
        failure: TaskFailure,
        fatal: bool,
    ) -> Result<(), Error> {
        let generation = self.generation(entity);
        let (code, address) = match failure {
            TaskFailure::Fault(code, address) => (code, address),
            _ => (0, 0),
        };
        let slot = usize::from(entity == PEER);
        if !self.dispatch[slot].report(FaultRecord {
            entity,
            generation,
            code,
            location: address,
            tick: self.tick,
        }) {
            return Err(Error::Correlation);
        }
        if entity == WORKER {
            self.health = Health::Withheld {
                fatal,
                earliest: self.tick.saturating_add(30),
            };
            writeln!(
                out,
                "STALLED tick={} gen={} code={} address={}",
                self.tick, generation, code, address
            )?;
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
        if reply.request_trace != p.request.trace
            || !k.caller_is_live(p.caller)
            || self.generation(p.request.to) != p.generation
        {
            return Err(Error::Correlation);
        }
        let target = p.request.to;
        let lane = if target == WORKER { 'Q' } else { 'P' };
        // A correctly correlated Pong must be drained even when its
        // original foreground pulse has elapsed. Never drain a foreign reply.
        let outcome = match reply.outcome {
            Ok(t) => {
                let s = t.receive(&mut self.b, k)?;
                if self.tick == p.issued_at {
                    Ok((s, t.trace))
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
                    p.request.word,
                    p.seq,
                    p.decision,
                    p.generation,
                    p.request.trace,
                    self.tick,
                    reason.reason()
                )?;
                return self.stop_task(out, target, reason, false);
            }
        };
        if s.flow.source_entity != target
            || s.destination != CLIENT
            || s.word != p.request.word + if target == WORKER { 1 } else { 2 }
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
            p.request.word,
            s.word,
            p.seq,
            p.decision,
            p.generation,
            p.request.trace,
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
                    let response = first.respond(&mut self.b, k, ops[0])?;
                    self.complete(k, out, first, response)?;
                    return Self::refusal(out, e);
                }
            };
            let r2 = second.respond(&mut self.b, k, ops[1])?;
            let r1 = first.respond(&mut self.b, k, ops[0])?;
            #[cfg(any(test, feature = "diagnostics"))]
            if ops[0] == TaskOp::Probe {
                // This diagnostic also exercises a real failed restart probe.
                self.probe_op = TaskOp::Overrun;
            }
            self.complete(k, out, second, r2)?;
            self.complete(k, out, first, r1)?;
        } else {
            let r = first.respond(&mut self.b, k, TaskOp::Run)?;
            self.complete(k, out, first, r)?;
        }
        Ok(())
    }

    fn recover(&mut self, k: &mut Kernel, out: &mut impl Write) -> Result<(), Error> {
        if self.dispatch[1].fault().is_some() || !can_exchange(&self.b, k, PEER) {
            // The old Q identity was already retired. Without an independent
            // witness we cannot certify a replacement.
            self.health = Health::Contained;
            writeln!(out, "CONTAINED gen={} tick={}", self.generation, self.tick)?;
            return Ok(());
        }
        if self.b.credits(PEER) == 0 {
            return Ok(());
        }
        match self
            .b
            .request_recovery(k, &mut self.worker, &mut self.fallback)
        {
            LadderOutcome::Waiting { .. } => (),
            LadderOutcome::AwaitingProbe => {
                if !arch::reset_task(0) {
                    return self.retire_probe(out, TaskFailure::Unavailable);
                }
                let challenge = self.tick;
                let ping = Transfer::issue(
                    &mut self.b,
                    k,
                    PEER,
                    WORKER,
                    IpcOp::Ping,
                    challenge,
                    self.tick,
                )?;
                let input = ping.receive(&mut self.b, k)?;
                #[cfg(any(test, feature = "diagnostics"))]
                let op = core::mem::replace(&mut self.probe_op, TaskOp::Run);
                #[cfg(not(any(test, feature = "diagnostics")))]
                let op = TaskOp::Run;
                let value = match invoke(0, op, input.word, challenge) {
                    Ok(value) => value,
                    Err(reason) => return self.retire_probe(out, reason),
                };
                let pong =
                    Transfer::issue(&mut self.b, k, WORKER, PEER, IpcOp::Pong, value, self.tick)?;
                let reply = pong.receive(&mut self.b, k)?;
                if !self
                    .b
                    .confirm_restart(k, &mut self.worker, reply, pong.trace, challenge + 1)
                    || self.worker.generation() <= self.generation
                {
                    return self.retire_probe(out, TaskFailure::Invalid);
                }
                self.generation = self.worker.generation();
                if !self.dispatch[0].resume(self.generation) {
                    return Err(Error::Recovery);
                }
                self.health = Health::Ready;
                writeln!(out, "RECOVERED gen={} tick={}", self.generation, self.tick)?;
            }
            LadderOutcome::Contained => {
                self.health = Health::Contained;
                writeln!(out, "CONTAINED gen={} tick={}", self.generation, self.tick)?;
            }
            _ => return Err(Error::Recovery),
        }
        Ok(())
    }

    pub fn bind_console(&mut self) -> Result<crate::device_registry::Console, Error> {
        let (client, _) = self.b.caller(CLIENT).ok_or(Error::Admission)?;
        crate::device_registry::Console::start(&mut self.b, client).map_err(|_| Error::Device)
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
            .read(&self.b, k, now, &mut input)
            .map_err(|_| Error::Device)?;
        let mut data = input[..len].iter().copied();
        let mut out = crate::device_registry::ResponseBuffer::new();
        self.pulse(k, now, || data.next(), &mut out)?;
        if data.next().is_some() {
            return Err(Error::Transport);
        }
        port.write(&self.b, k, now, sample, out.bytes())
            .map_err(|_| Error::Output)
    }

    fn retire_probe(&mut self, out: &mut impl Write, reason: TaskFailure) -> Result<(), Error> {
        // Never advertise the provisional generation. L2 will revoke it at
        // heartbeat expiry while the independent lane remains available.
        self.health = Health::Retiring;
        writeln!(
            out,
            "PROBE_FAILED gen={} reason={} tick={}",
            self.worker.generation(),
            reason.reason(),
            self.tick
        )?;
        Ok(())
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

    fn status(&self, k: &Kernel, out: &mut impl Write) -> Result<(), Error> {
        let samples = self.samples.unwrap_or_default();
        let queued: usize = [CLIENT, WORKER, PEER, BACKUP]
            .into_iter()
            .map(|id| k.pending_len(id))
            .sum();
        let reason = match self.health {
            Health::Ready if self.generation == 1 => "ok",
            Health::Ready => "restarted",
            Health::Withheld { .. } => "stalled",
            Health::Recovering { .. } | Health::Retiring => "recovering",
            Health::Contained => "contained",
        };
        writeln!(
            out,
            concat!(
                "STATUS tick={} paused={} holders={} caps={} streams={} queued={} outstanding={} ",
                "credits={} completed={} quiet={} wakes={} gen={} reason={} missed={} focus={} ",
                "origin={} captured={} late={} max_batch={} lost={} clock={} failed={} frames={} pinned={}"
            ),
            self.tick,
            u8::from(self.paused),
            k.holder_slots_in_use(),
            k.capability_slots_in_use(),
            k.stream_slots_in_use(),
            queued,
            self.outstanding(),
            self.b.credits(CLIENT),
            self.completed,
            self.quiet,
            self.wakes,
            self.generation,
            reason,
            self.missed,
            self.mind.focus().normal_count() + usize::from(self.mind.focus().has_override()),
            samples.start,
            samples.captured,
            samples.late,
            samples.max_batch,
            if self.samples.is_some() {
                self.tick - samples.start - samples.captured
            } else {
                0
            },
            if self.samples.is_some() {
                "irq"
            } else {
                "fixture"
            },
            self.failed,
            k.frames_in_use(),
            k.pinned(),
        )?;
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
                let reason = invoke(0, op, 0, self.tick).err().ok_or(Error::Recovery)?;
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
mod tests {
    use super::*;

    fn step(service: &mut Service, k: &mut Kernel, input: &str) -> String {
        let now = service.tick + 1;
        let mut bytes = input.bytes();
        let mut out = String::new();
        service
            .pulse(k, now, || bytes.next(), &mut out)
            .unwrap_or_else(|e| panic!("tick {now}, {input:?}: {e:?}"));
        out
    }

    #[test]
    fn revoked_reply_right_rejects_only_that_attempt_and_settles_its_sibling() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let (caller, cap) = s.b.caller(PEER).unwrap();
        assert!(k.revoke_capability(caller, cap));
        let log = step(&mut s, &mut k, "B00000007\n");
        assert!(log.starts_with("REPLY lane=Q input=7 output=8 seq=1 decision=1"));
        assert!(log.ends_with("REJECTED\n"));
        assert_eq!(step(&mut s, &mut k, "P00000007\n"), "REJECTED\n");
        assert_eq!(
            (s.attempt, s.seq, s.outstanding(), k.pending_len(PEER)),
            (3, 1, 0, 0)
        );
        assert!(step(&mut s, &mut k, "Q00000007\n").contains("output=8 seq=2 decision=2"));
        assert!(step(&mut s, &mut k, "?\n").contains("frames=0 pinned=0"));
    }

    #[test]
    fn revoked_witness_cannot_certify_a_replacement_or_halt_control() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        step(&mut s, &mut k, "B00000007\n");
        let (caller, cap) = s.b.caller(PEER).unwrap();
        assert!(k.revoke_capability(caller, cap));
        assert!(step(&mut s, &mut k, "F\n").starts_with("STALLED"));
        let mut log = String::new();
        for _ in 0..45 {
            log.push_str(&step(&mut s, &mut k, ""));
        }
        assert!(log.contains("CONTAINED gen=1") && !log.contains("RECOVERED"));
        assert!(s.b.caller(WORKER).is_none() && !k.is_admitted(WORKER));
        assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
        assert!(step(&mut s, &mut k, "\n?\n").contains("paused=1"));
    }

    #[test]
    fn withheld_perception_creates_no_send_or_debt_and_preserves_override() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        for _ in 0..3 {
            s.mind.record_viparyaya(CLIENT);
        }
        assert_eq!(step(&mut s, &mut k, "Q00000008\n"), "REJECTED\n");
        assert_eq!(
            (s.seq, s.decisions, s.outstanding(), k.pending_len(WORKER)),
            (0, 0, 0, 0)
        );
        assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
    }

    #[test]
    fn actual_irq_log_to_live_service_consumes_each_sample_without_inventing_work() {
        use aios_kernel::watchdog::{irq_ticks, on_timer_irq};
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let first = irq_ticks();
        s.bind_timer(first).unwrap();
        for _ in 0..3 {
            assert!(on_timer_irq())
        }
        let mut report = String::new();
        let mut input = "?\n".bytes();
        s.pulse(&mut k, first + 3, || input.next(), &mut report)
            .unwrap();
        assert!(report.contains("wakes=1"));
        assert!(report.contains("captured=3 late=2 max_batch=3 lost=0 clock=irq"));
        assert_eq!(
            s.pulse(&mut k, first + 3, || None, &mut report),
            Err(Error::Time)
        );
        assert!(matches!(
            s.pulse(&mut k, first + 4, || None, &mut report),
            Err(Error::Capture {
                reason: aios_kernel::samples::CaptureError::NotRecorded,
                ..
            })
        ));
        assert_eq!((s.tick, s.wakes, s.completed), (first + 3, 1, 0));
    }

    #[test]
    fn j4_real_l1_assigns_both_legs_before_reverse_completion() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let out = step(&mut s, &mut k, "Bffffffff\n");
        assert_eq!(out,"REPLY lane=P input=4294967295 output=4294967297 seq=2 decision=2 gen=1 sent=2 recv=3 tick=1\nREPLY lane=Q input=4294967295 output=4294967296 seq=1 decision=1 gen=1 sent=1 recv=4 tick=1\n");
        for _ in 0..700 {
            assert!(step(&mut s, &mut k, "").is_empty());
        }
        assert!(step(&mut s, &mut k, "Q00000007\n").contains("input=7 output=8 seq=3"));
        assert!(step(&mut s, &mut k, "?\n")
            .contains("holders=3 caps=3 streams=0 queued=0 outstanding=0"));
    }

    #[test]
    fn j4_two_distinct_worker_failures_leave_the_peer_live() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let (original, _) = s.b.caller(WORKER).unwrap();
        step(&mut s, &mut k, "B00000008\n");
        for (fault, notice) in [("F\n", "RECOVERED gen=2"), ("X\n", "CONTAINED gen=2")] {
            assert!(step(&mut s, &mut k, fault).starts_with("STALLED tick="));
            assert!(step(&mut s, &mut k, "P0000000a\n").contains("lane=P input=10 output=12"));
            let mut log = String::new();
            for _ in 0..65 {
                log.push_str(&step(&mut s, &mut k, ""));
            }
            assert!(
                log.starts_with("EXPIRED tick=") && log.contains(notice),
                "{log}"
            );
            assert!(!k.caller_is_live(original));
            let q = step(&mut s, &mut k, "Q00000011\n");
            if fault == "F\n" {
                assert!(q.contains("gen=2"));
                assert_eq!(k.holder_slots_in_use(), 3);
            } else {
                assert_eq!(q, "UNAVAILABLE\n");
                assert_eq!(k.holder_slots_in_use(), 2);
            }
            assert!(step(&mut s, &mut k, "P00000003\n").contains("output=5"));
        }
    }

    #[test]
    fn stop_and_status_bypass_a_full_mind_even_during_a_partial_frame() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        assert!(step(&mut s, &mut k, "Q0000").is_empty());
        for i in 0..11 {
            s.mind
                .perceive_event(&SensoryEvent {
                    channel: SensoryChannel::Rasana,
                    source_entity: CLIENT,
                    band: BAND,
                    trace_id: i + 1,
                    word: i,
                    tick: s.tick,
                    epistemic: EpistemicSource::Pratyaksha,
                    well_formed: true,
                })
                .unwrap();
        }
        assert_eq!(s.mind.focus().normal_count(), 11);
        assert_eq!(step(&mut s, &mut k, "!"), "STOPPED\n");
        assert_eq!(step(&mut s, &mut k, "R\n"), "");
        assert_eq!(step(&mut s, &mut k, "Q0000000a\n"), "PAUSED\n");
        assert!(step(&mut s, &mut k, "?\n").contains("paused=1"));
        assert_eq!(s.completed, 0);
        assert_eq!(s.mind.focus().normal_count(), 11);
        assert_eq!(step(&mut s, &mut k, "R\n"), "RESUMED\n");
        assert_eq!(step(&mut s, &mut k, "Q0000000a\n"), "DEFERRED\n");
        assert_eq!(
            step(&mut s, &mut k, "C\n"),
            "CANCELLED pending=11 issued=0\n"
        );
        assert!(step(&mut s, &mut k, "Q0000000a\n").contains("output=11"));
    }

    #[test]
    fn uart_failure_does_not_retry_an_already_completed_effect() {
        struct Disconnected;
        impl Write for Disconnected {
            fn write_str(&mut self, _: &str) -> core::fmt::Result {
                Err(core::fmt::Error)
            }
        }
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut bytes = "Q00000008\n".bytes();
        assert_eq!(
            s.pulse(&mut k, 1, || bytes.next(), &mut Disconnected),
            Err(Error::Output)
        );
        let mut log = String::new();
        let mut status = "?\n".bytes();
        s.pulse(&mut k, 8, || status.next(), &mut log).unwrap();
        assert!(log.contains("completed=1"));
        assert!(log.contains("missed=6"));
        assert_eq!(s.seq, s.completed);
        assert_eq!(k.pending_len(CLIENT), 0);
    }

    #[test]
    fn old_partial_frames_cannot_regain_freshness_or_cross_restart() {
        let mut s = Console::default();
        for (time, generation) in [(66, 1), (2, 2)] {
            for byte in b"Q0000" {
                assert_eq!(s.push(*byte, 1, 1), None);
            }
            for byte in b"0000" {
                assert_eq!(s.push(*byte, time, generation), None);
            }
            assert_eq!(s.push(b'\n', time, generation), Some(Command::Reject));
        }
    }

    #[test]
    fn partial_malformed_and_overlong_commands_cannot_issue_work() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        for input in ["Q12\n", "Q0000000g\n", "B000000000\n", "X\n"] {
            assert_eq!(step(&mut s, &mut k, input), "REJECTED\n");
        }
        assert_eq!(s.seq, 0);
        assert!(step(&mut s, &mut k, "Q000").is_empty());
        assert!(step(&mut s, &mut k, "0000A\n").contains("input=10 output=11"));
        assert_eq!(
            s.pulse(&mut k, s.tick, || None, &mut String::new()),
            Err(Error::Time)
        );
    }

    #[test]
    fn identical_replies_cannot_be_substituted_and_expired_results_do_not_commit() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        step(&mut s, &mut k, "");
        let first = s.issue(&mut k, WORKER, 99).unwrap();
        let second = s.issue(&mut k, WORKER, 99).unwrap();
        let r1 = first.respond(&mut s.b, &mut k, TaskOp::Run).unwrap();
        let r2 = second.respond(&mut s.b, &mut k, TaskOp::Run).unwrap();
        let mut out = String::new();
        assert_eq!(
            s.complete(&mut k, &mut out, second, r1),
            Err(Error::Correlation)
        );
        assert_eq!(k.pending_len(CLIENT), 2);
        s.tick += 1;
        assert_eq!(
            s.complete(&mut k, &mut out, first, r2),
            Err(Error::Correlation)
        );
        assert_eq!(s.completed, 0);
        assert!(out.is_empty());
    }

    #[test]
    fn an_expired_reply_from_the_correct_worker_cannot_complete() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        step(&mut s, &mut k, "");
        let pending = s.issue(&mut k, PEER, 99).unwrap();
        let response = pending.respond(&mut s.b, &mut k, TaskOp::Run).unwrap();
        s.tick += 1;
        let mut log = String::new();
        s.complete(&mut k, &mut log, pending, response).unwrap();
        assert!(log.starts_with("FAILED lane=P ") && log.contains("reason=late"));
        assert_eq!(
            (s.failed, s.outstanding(), k.pending_len(CLIENT)),
            (1, 0, 0)
        );
        assert_eq!(s.completed, 0);
        assert!(step(&mut s, &mut k, "Q00000005\n").contains("output=6 seq=2"));
    }

    #[test]
    fn admitted_fault_and_failed_restart_settle_once_without_stranding_peer() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        step(&mut s, &mut k, "B00000004\n");
        for (command, outcome) in [("F00000005\n", "RECOVERED"), ("X00000006\n", "CONTAINED")] {
            let log = step(&mut s, &mut k, command);
            assert!(log.starts_with("REPLY lane=P ") && log.contains("\nFAILED lane=Q "));
            assert!(log.contains("reason=fault\nSTALLED") && !log.contains("REPLY lane=Q"));
            assert_eq!(
                (
                    s.outstanding(),
                    k.pending_len(CLIENT),
                    k.pending_len(WORKER),
                    k.pending_len(PEER)
                ),
                (0, 0, 0, 0)
            );
            let mut recovery = String::new();
            for _ in 0..50 {
                recovery.push_str(&step(&mut s, &mut k, ""));
            }
            assert!(recovery.contains(outcome), "{recovery}");
            if command.starts_with('X') {
                assert!(recovery.contains("PROBE_FAILED gen=3 reason=preempted"));
                assert!(!recovery.contains("RECOVERED"));
                assert!(s.b.is_quarantined(WORKER));
                assert_eq!(k.holder_slots_in_use(), 2);
                assert_eq!(s.generation, 2);
            }
            assert!(step(&mut s, &mut k, "P00000006\n").contains("output=8"));
        }
        assert_eq!((s.failed, s.completed, s.seq), (2, 6, 8));
    }

    #[test]
    fn peer_preemption_preserves_main_reply_sequence_and_control() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        step(&mut s, &mut k, "B00000004\n");
        step(&mut s, &mut k, "!");
        assert_eq!(step(&mut s, &mut k, "\nT00000005\n"), "PAUSED\n");
        step(&mut s, &mut k, "R\n");
        let log = step(&mut s, &mut k, "T00000005\n");
        assert!(log.starts_with("FAILED lane=P input=5 seq=4") && log.contains("reason=preempted"));
        assert!(log.contains("REPLY lane=Q input=5 output=6 seq=3"));
        assert_eq!(step(&mut s, &mut k, "P00000006\n"), "UNAVAILABLE\n");
        for _ in 0..6 {
            step(&mut s, &mut k, "");
        }
        assert!(s.b.is_quarantined(PEER));
        assert_eq!(k.holder_slots_in_use(), 2);
        assert_eq!((s.outstanding(), s.failed, s.completed), (0, 1, 3));
        assert!(step(&mut s, &mut k, "Q00000007\n").contains("output=8 seq=5"));
        assert_eq!(
            step(&mut s, &mut k, "C\n"),
            "CANCELLED pending=0 issued=0\n"
        );
    }

    #[test]
    fn same_payload_with_a_different_l1_trace_never_completes() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let a = Transfer::issue(&mut s.b, &mut k, CLIENT, PEER, IpcOp::Ping, 1, 5).unwrap();
        let b = Transfer::issue(&mut s.b, &mut k, CLIENT, PEER, IpcOp::Ping, 1, 6).unwrap();
        let first = a.receive(&mut s.b, &mut k).unwrap();
        assert_eq!(b.verify(first), Err(Error::Correlation));
        b.receive(&mut s.b, &mut k).unwrap();
        assert_eq!(s.completed, 0);
    }
}
