//! Observation cannot grant, retry, refresh a lease or clear a failure.
//! A record's trace is the L1 request identity, never a command or payload.
use super::{Health, Pending, Service, CLIENT, WORKER};
use aios_kernel::{time, Kernel};
use aios_vijnanamaya::d5::{Losses, Observer, Outcome, Reason, Recovery, Report, Source};

pub(super) struct History {
    pub(super) queue: Observer,
    sequences: [u64; 4],
    pub(super) line: aios_pranamaya::activity::LineActivity,
    failed_trace: u64,
    // Last failed request, failing generation, verified new generation.
    incident: (u64, u32, u32),
    recoveries: u64,
}

impl History {
    pub(super) const fn new() -> Self {
        Self {
            queue: Observer::new(),
            sequences: [0; 4],
            line: aios_pranamaya::activity::LineActivity::new(),
            failed_trace: 0,
            incident: (0, 0, 0),
            recoveries: 0,
        }
    }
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
        trace: u64,
        generation: u32,
        reason: Reason,
        outcome: Outcome,
    ) {
        let queue = k.counts().pending();
        let pressure = self.under_pressure();
        let id = &mut self.history.sequences[source as usize];
        *id = id.saturating_add(1);
        let recovery = match self.health {
            Health::Ready if self.generation > 1 => Recovery::Recovered,
            Health::Ready => Recovery::None,
            Health::Contained => Recovery::Contained,
            _ => Recovery::Waiting,
        };
        // Credits are client admission units remaining. A single grant is
        // charged once at issue. Zero deadline means no counter lease here.
        let _ = self.history.queue.record(Report {
            source,
            sequence: *id,
            tick: self.tick,
            counter: time::ticks(),
            trace,
            generation,
            queue: u16::try_from(queue).unwrap_or(u16::MAX),
            pressure,
            budget: u64::from(self.b.credits(CLIENT)),
            cost: u64::from(reason == Reason::Authorized),
            deadline: 0,
            reason,
            recovery,
            outcome,
        });
    }

    pub(super) fn issued(&mut self, k: &Kernel, p: &Pending) {
        // An input receives a logical identity only after L1 admission.
        // A paired command supplies two distinct logical inputs.
        self.report(
            k,
            Source::Device,
            p.request.trace(),
            p.generation,
            Reason::Input,
            Outcome::Pending,
        );
        self.report(
            k,
            Source::Supervisor,
            p.request.trace(),
            p.generation,
            Reason::Authorized,
            Outcome::Pending,
        );
    }

    pub(super) fn settled(&mut self, k: &Kernel, p: &Pending, ok: bool) {
        if !ok && p.request.destination() == WORKER {
            self.history.failed_trace = p.request.trace();
            self.history.incident = (p.request.trace(), p.generation, 0);
        }
        let (reason, outcome) = if ok {
            (Reason::Sample, Outcome::Completed)
        } else {
            (Reason::Fault, Outcome::Failed)
        };
        self.report(
            k,
            Source::Worker,
            p.request.trace(),
            p.generation,
            reason,
            outcome,
        );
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
            trace,
            self.generation,
            Reason::Probe,
            Outcome::ProbePassed,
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
                0,
                self.generation,
                Reason::Sample,
                Outcome::Quiet,
            );
        }
    }
}
