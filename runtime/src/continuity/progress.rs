//! Observation cannot grant, retry, refresh a lease or clear a failure.
//! A record's trace is the L1 request identity, never a command or payload.
use super::delivery::{Delivery, Outputs};
use super::{Error, Health, Pending, Service, TaskFailure, CLIENT, PEER, WORKER};
use aios_contracts::device::DeviceError;
use aios_kernel::{time, Kernel};
use aios_vijnanamaya::d5::{Deadline, Losses, Observer, Outcome, Reason, Recovery, Report, Source};

pub(super) struct History {
    pub(super) queue: Observer,
    sequences: [u64; 4],
    pub(super) line: aios_pranamaya::activity::LineActivity,
    // Up to two settled logical replies share one synchronous UART write.
    pub(super) outputs: Outputs,
    pub(super) last_delivery: Delivery,
    failed_trace: u64,
    // Last failed request, failing generation, verified new generation.
    incident: (u64, u32, u32),
    recoveries: u64,
}

impl History {
    pub(super) fn begin_pulse(&mut self) {
        self.outputs = Outputs::default();
    }

    pub(super) fn new() -> Self {
        Self {
            queue: Observer::new(),
            sequences: [0; 4],
            line: aios_pranamaya::activity::LineActivity::new(),
            outputs: Outputs::default(),
            last_delivery: Delivery::default(),
            failed_trace: 0,
            incident: (0, 0, 0),
            recoveries: 0,
        }
    }
}

fn expires_after(tick: u64, inclusive_age: u64) -> Deadline {
    tick.checked_add(inclusive_age)
        .and_then(|t| t.checked_add(1))
        .map_or(Deadline::None, Deadline::Tick)
}

impl Service {
    /// Read once. Full queues drop telemetry, never the work being observed.
    pub fn next_report(&mut self) -> Option<Report> {
        self.history.queue.pop()
    }

    /// All zeroes before any failed worker request. No payload or action.
    pub fn last_incident(&self) -> (u64, u32, u32) {
        self.history.incident
    }

    pub fn observer_counts(&self) -> (Losses, u32, u64) {
        (
            self.history.queue.losses(),
            self.generation,
            self.history.recoveries,
        )
    }

    fn report(
        &mut self,
        k: &Kernel,
        source: Source,
        (trace, generation): (u64, u32),
        reason: Reason,
        outcome: Outcome,
        deadline: Deadline,
    ) -> u64 {
        let queue = k.counts().pending();
        let pressure = self.under_pressure();
        let id = &mut self.history.sequences[source as usize];
        *id = id.saturating_add(1);
        let recovery = match self.health {
            Health::Ready if outcome == Outcome::ProbePassed => Recovery::Recovered,
            Health::Ready => Recovery::None,
            Health::Contained => Recovery::Contained,
            _ => Recovery::Waiting,
        };
        // Remaining client admission units. Each actual issue costs one.
        let stored = self.history.queue.record(Report {
            source,
            sequence: *id,
            tick: self.tick,
            counter: time::ticks(),
            trace,
            secondary_trace: if matches!(reason, Reason::Output | Reason::Transmit) {
                self.history.outputs.secondary()
            } else {
                0
            },
            generation,
            queue: u16::try_from(queue).unwrap_or(u16::MAX),
            pressure,
            budget: u64::from(self.b.credits(CLIENT)),
            cost: u64::from(reason == Reason::Authorized),
            deadline,
            reason,
            recovery,
            outcome,
        });
        if stored {
            *id
        } else {
            0
        }
    }

    /// Capture the actual pre-admission budget, queue and timestamps. There
    /// is no L1 trace yet. Never guess a future identity for a refused input.
    pub(super) fn input(&mut self, k: &Kernel, generation: u32) -> u64 {
        self.report(
            k,
            Source::Device,
            (0, generation),
            Reason::Input,
            Outcome::Pending,
            Deadline::None,
        )
    }

    pub(super) fn refused(&mut self, k: &Kernel, generation: u32) {
        self.report(
            k,
            Source::Supervisor,
            (0, generation),
            Reason::Refused,
            Outcome::Refused,
            Deadline::None,
        );
    }

    pub(super) fn issued(&mut self, k: &Kernel, p: &Pending, input: u64) {
        self.history.queue.bind_input(input, p.request.trace());
        // The cooperative completion check accepts only this service pulse.
        self.report(
            k,
            Source::Supervisor,
            (p.request.trace(), p.generation),
            Reason::Authorized,
            Outcome::Pending,
            expires_after(p.issued_at, 0),
        );
    }

    pub(super) fn settled(&mut self, k: &Kernel, p: &Pending, failed: Option<TaskFailure>) {
        if failed.is_some() && p.request.destination() == WORKER {
            self.history.failed_trace = p.request.trace();
            self.history.incident = (p.request.trace(), p.generation, 0);
        }
        let (reason, deadline) = match failed {
            None => (Reason::Sample, expires_after(p.issued_at, 0)),
            Some(TaskFailure::ExpiredPulse) => (Reason::Deadline, expires_after(p.issued_at, 0)),
            Some(TaskFailure::Late) => (
                Reason::Deadline,
                expires_after(p.issued_at, aios_vijnanamaya::pramana::HEARTBEAT_TIMEOUT),
            ),
            Some(TaskFailure::Preempted) => (Reason::Preempted, Deadline::None),
            Some(TaskFailure::Fault(..)) => (Reason::Fault, Deadline::None),
            Some(TaskFailure::Invalid) => (Reason::Invalid, Deadline::None),
            Some(TaskFailure::Unavailable) => (Reason::Unavailable, Deadline::None),
        };
        let id = (p.request.trace(), p.generation);
        let (source, outcome) = match failed {
            Some(TaskFailure::ExpiredPulse) => (Source::Supervisor, Outcome::Expired),
            Some(TaskFailure::Late) => (Source::Worker, Outcome::Expired),
            Some(_) => (Source::Worker, Outcome::Failed),
            None => (Source::Worker, Outcome::Completed),
        };
        self.report(k, source, id, reason, outcome, deadline);
        self.history.outputs.settle(
            k.counts().epoch,
            p.request.destination() == PEER,
            id,
            failed.is_some(),
        );
    }

    /// One physical submission can cover two logical replies, including an
    /// error line. A failed submission cannot undo or retry a worker effect.
    fn output(&mut self, k: &Kernel, reason: Reason, outcome: Outcome, deadline: Deadline) {
        // A control or refusal line has no issued worker trace.
        let first = self.history.outputs.first();
        self.report(
            k,
            Source::Device,
            (first.trace, first.generation),
            reason,
            outcome,
            deadline,
        );
        self.history
            .outputs
            .finish(&mut self.history.last_delivery, reason, outcome);
    }

    pub(super) fn output_failure(&mut self, k: &Kernel) {
        self.output(k, Reason::Output, Outcome::Failed, Deadline::None);
    }

    pub(super) fn send_output(
        &mut self,
        k: &mut Kernel,
        port: &mut crate::device_registry::Console,
        sample: impl FnOnce() -> u64,
        text: &[u8],
    ) -> Result<u64, Error> {
        if text.is_empty() {
            return Ok(self.tick);
        }
        let sent = port.write(
            self.b.console_policy(CLIENT),
            k.staging_port(),
            self.tick,
            sample,
            text,
        );
        let (outcome, deadline) = match sent {
            // ConsoleGrants issues and consumes the permit at this fresh
            // sample. Its exclusive expiry is not an end-to-end UART bound.
            Ok(at) => (Outcome::Transmitted, expires_after(at, 0)),
            Err(DeviceError::Expired) => (Outcome::Expired, Deadline::None),
            Err(DeviceError::Busy | DeviceError::Denied | DeviceError::Stale) => {
                (Outcome::Refused, Deadline::None)
            }
            Err(_) => (Outcome::Failed, Deadline::None),
        };
        self.output(k, Reason::Transmit, outcome, deadline);
        sent.map_err(|_| Error::Output)
    }

    pub(super) fn replaced(&mut self, k: &Kernel) {
        self.history.recoveries = self.history.recoveries.saturating_add(1);
        let trace = core::mem::take(&mut self.history.failed_trace);
        if trace != 0 {
            self.history.incident.2 = self.generation;
        }
        self.report(
            k,
            Source::Supervisor,
            (trace, self.generation),
            Reason::Probe,
            Outcome::ProbePassed,
            Deadline::None,
        );
    }

    /// Called after a successful protected device turn. Lack of modeled work
    /// alone cannot establish quiet. Require actual service and an empty queue.
    pub(super) fn idle_observation(&mut self, k: &Kernel) {
        if self.history.line.settled()
            && self.health == Health::Ready
            && self.outstanding() == 0
            && k.counts().pending() == 0
            && !self.under_pressure()
            && !self.paused
            && !k.counts().stopped
        {
            self.report(
                k,
                Source::Kernel,
                (0, self.generation),
                Reason::Sample,
                Outcome::Quiet,
                Deadline::None,
            );
        }
    }
}
