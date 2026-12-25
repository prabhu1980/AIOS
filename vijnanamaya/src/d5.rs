//! D5 reads observations, never authorizes work. Keep one observer in the
//! supervisor across worker replacements. A full queue loses metadata only.
//! All time and identity come from the caller. There is no clock or device I/O.

pub const CAPACITY: usize = 8;

/// Each source owns one monotone sequence for the lifetime of this observer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Source {
    Kernel,
    Supervisor,
    Worker,
    Device,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Reason {
    Sample,
    Input,
    Authorized,
    Preempted,
    Unavailable,
    Invalid,
    Output,
    Transmit,
    Refused,
    Deadline,
    Pressure,
    Fault,
    Stop,
    Probe,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Recovery {
    None,
    Waiting,
    Recovered,
    Contained,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Quiet,
    Pending,
    Completed,
    /// The local endpoint accepted the complete write. No remote acknowledgement.
    Transmitted,
    Expired,
    Refused,
    ProbePassed,
    Failed,
    Stopped,
}

/// Exclusive bound in the domain where it was actually enforced. A raw
/// architecture counter and the supervisor's IRQ tick are not interchangeable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Deadline {
    None,
    Counter(u64),
    Tick(u64),
}

/// Use an opaque event ID for trace, never input, output, addresses or hashes
/// of message contents. Keep that ID through a change of entity generation.
/// Tick and counter are nondecreasing per source. Express budget and cost in
/// the same unit. Zero trace means no issued request was identified.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub source: Source,
    pub sequence: u64,
    pub tick: u64,
    pub counter: u64,
    pub trace: u64,
    /// A second reply covered by the same console write, otherwise zero.
    /// The generation field belongs to the primary trace only.
    pub secondary_trace: u64,
    pub generation: u32,
    pub queue: u16,
    pub pressure: bool,
    pub budget: u64,
    pub cost: u64,
    pub deadline: Deadline,
    pub reason: Reason,
    pub recovery: Recovery,
    pub outcome: Outcome,
}

/// Saturating counters survive queue drains.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Losses {
    /// Unseen sequence numbers, including any gap before the first report.
    pub missing: u64,
    /// Rejected zero, duplicate or stale sequence, tick or counter rollback.
    pub regressed: u64,
    /// Valid reports discarded because the observer was full.
    pub overflow: u64,
}

#[derive(Clone, Copy)]
struct Cursor {
    sequence: u64,
    tick: u64,
    counter: u64,
}

pub struct Observer {
    queue: [Option<Report>; CAPACITY],
    cursors: [Cursor; 4],
    losses: Losses,
    head: usize,
    len: usize,
}

impl Default for Observer {
    fn default() -> Self {
        Self::new()
    }
}

impl Observer {
    pub const fn new() -> Self {
        Self {
            queue: [None; CAPACITY],
            cursors: [Cursor {
                sequence: 0,
                tick: 0,
                counter: 0,
            }; 4],
            losses: Losses {
                missing: 0,
                regressed: 0,
                overflow: 0,
            },
            head: 0,
            len: 0,
        }
    }

    /// Start each sequence at 1. A fresh number is consumed exactly once,
    /// even on clock rejection or overflow. A caller need never retry.
    /// Returns true only if retained. Never wait for a reader or evict a
    /// previously retained report. A wrap is a regression.
    pub fn record(&mut self, report: Report) -> bool {
        let cursor = &mut self.cursors[report.source as usize];
        if report.sequence <= cursor.sequence {
            self.losses.regressed = self.losses.regressed.saturating_add(1);
            return false;
        }
        let skipped = report.sequence - cursor.sequence - 1;
        self.losses.missing = self.losses.missing.saturating_add(skipped);
        cursor.sequence = report.sequence;
        if report.tick < cursor.tick || report.counter < cursor.counter {
            self.losses.regressed = self.losses.regressed.saturating_add(1);
            return false;
        }
        cursor.tick = report.tick;
        cursor.counter = report.counter;
        if self.len == CAPACITY {
            self.losses.overflow = self.losses.overflow.saturating_add(1);
            return false;
        }
        self.queue[(self.head + self.len) % CAPACITY] = Some(report);
        self.len += 1;
        true
    }

    /// A decoded input precedes admission. Attach its assigned L1 identity
    /// once, only to the exact unconsumed tail. Never rewrite a prior trace,
    /// event time, budget or outcome. Loss of this annotation cannot issue work.
    pub fn bind_input(&mut self, sequence: u64, trace: u64) -> bool {
        if sequence == 0 || trace == 0 || self.is_empty() {
            return false;
        }
        let tail = (self.head + self.len - 1) % CAPACITY;
        let Some(input) = &mut self.queue[tail] else {
            return false;
        };
        if input.source != Source::Device
            || input.sequence != sequence
            || input.reason != Reason::Input
            || input.outcome != Outcome::Pending
            || input.trace != 0
            || input.secondary_trace != 0
        {
            return false;
        }
        input.trace = trace;
        true
    }

    pub fn pop(&mut self) -> Option<Report> {
        if self.is_empty() {
            return None;
        }
        let report = self.queue[self.head].take();
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        report
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn losses(&self) -> Losses {
        self.losses
    }

    /// Includes explicit losses. Zero means no positive sequence observed.
    pub fn last_sequence(&self, source: Source) -> u64 {
        self.cursors[source as usize].sequence
    }

    /// Test for a silent source even if no later report reveals a gap.
    /// Includes validated samples lost to overflow. Receipt alone is not
    /// proof of work, timer advancement or demonstrated quiet.
    pub fn last_counter(&self, source: Source) -> Option<u64> {
        let cursor = &self.cursors[source as usize];
        (cursor.sequence != 0).then_some(cursor.counter)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Health {
    Unknown,
    TimerStalled,
    SupervisorStalled,
    WorkerStalled,
    Quiet,
    Active,
}

/// Observation times from one independent monotone clock, not heartbeat
/// counts. An unavailable witness is None. Do not refresh on repeated reads.
/// This classifies evidence. It cannot detect loss of its own timebase.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Progress {
    pub now: u64,
    /// Last observed timer advance.
    pub timer: Option<u64>,
    /// Last verified supervisor step.
    pub supervisor: Option<u64>,
    /// Last verified work progress or the start of continuous pending work.
    /// A heartbeat or generation change alone must never restart this age.
    pub worker: Option<u64>,
    /// Includes queued, in-flight and unsettled work.
    pub pending: bool,
    /// Positive empty/ready check with no pressure. Invalidate on new work.
    pub quiet: Option<u64>,
}

impl Progress {
    /// Age exactly at the limit is fresh. Attribute a stall to the first
    /// stale upstream witness, and withhold downstream conclusions if a
    /// required witness is absent or the clock ran backwards.
    pub fn health(&self, max_age: u64) -> Health {
        let (Some(timer), Some(supervisor)) = (self.timer, self.supervisor) else {
            return Health::Unknown;
        };
        if timer > self.now
            || supervisor > self.now
            || self.worker.is_some_and(|t| t > self.now)
            || self.quiet.is_some_and(|t| t > self.now)
        {
            return Health::Unknown;
        }
        if self.now - timer > max_age {
            return Health::TimerStalled;
        }
        if self.now - supervisor > max_age {
            return Health::SupervisorStalled;
        }
        if self.pending {
            return match self.worker {
                None => Health::Unknown,
                Some(t) if self.now - t > max_age => Health::WorkerStalled,
                Some(_) => Health::Active,
            };
        }
        match self.quiet {
            Some(t) if self.now - t <= max_age && self.worker.is_none_or(|w| w <= t) => {
                Health::Quiet
            }
            _ => Health::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(source: Source, sequence: u64) -> Report {
        Report {
            source,
            sequence,
            tick: 17,
            counter: 30,
            trace: 41,
            secondary_trace: 0,
            generation: 2,
            queue: 1,
            pressure: false,
            budget: 5,
            cost: 1,
            deadline: Deadline::Counter(70),
            reason: Reason::Sample,
            recovery: Recovery::None,
            outcome: Outcome::Pending,
        }
    }

    #[test]
    fn input_identity_can_only_be_attached_to_its_unconsumed_tail_once() {
        let mut observer = Observer::new();
        let input = Report {
            reason: Reason::Input,
            trace: 0,
            deadline: Deadline::None,
            ..sample(Source::Device, 1)
        };
        assert!(observer.record(input));
        assert!(!observer.bind_input(1, 0));
        assert!(!observer.bind_input(2, 51));
        assert!(observer.bind_input(1, 51));
        assert!(!observer.bind_input(1, 52));
        assert_eq!(observer.pop(), Some(Report { trace: 51, ..input }));
        assert!(!observer.bind_input(1, 52));
        let refused = Report {
            sequence: 2,
            ..input
        };
        assert!(observer.record(refused));
        assert!(observer.record(sample(Source::Supervisor, 1)));
        assert!(!observer.bind_input(2, 53));
        assert_eq!(observer.pop(), Some(refused));
        assert_eq!(observer.losses(), Losses::default());
    }

    #[test]
    fn restart_keeps_the_evidence_in_input_order() {
        let mut observer = Observer::new();
        let input = Report {
            reason: Reason::Input,
            ..sample(Source::Device, 1)
        };
        let admission = Report {
            reason: Reason::Authorized,
            ..sample(Source::Supervisor, 1)
        };
        let charge = Report {
            cost: 2,
            ..sample(Source::Kernel, 1)
        };
        let fault = Report {
            outcome: Outcome::Failed,
            reason: Reason::Fault,
            pressure: true,
            recovery: Recovery::Waiting,
            counter: 33,
            ..sample(Source::Worker, 1)
        };
        let ready = Report {
            counter: 40,
            tick: 19,
            generation: 3,
            reason: Reason::Probe,
            recovery: Recovery::Recovered,
            ..sample(Source::Worker, 2)
        };
        let completion = Report {
            generation: 3,
            queue: 0,
            counter: 46,
            tick: 20,
            outcome: Outcome::Completed,
            recovery: Recovery::Recovered,
            ..sample(Source::Device, 2)
        };
        let expected = [input, admission, charge, fault, ready, completion];
        for event in expected {
            assert!(observer.record(event));
        }
        for event in expected {
            let received = observer.pop().unwrap();
            assert_eq!(received.trace, input.trace);
            assert_eq!(received, event);
        }
        assert_eq!(observer.pop(), None);
        assert_eq!(observer.losses(), Losses::default());
    }

    #[test]
    fn separate_sources_reveal_missing_reports_and_reject_rollbacks() {
        let mut observer = Observer::default();
        let device = Source::Device;
        assert_eq!(observer.last_counter(device), None);
        assert!(!observer.record(sample(device, 0)));
        assert!(observer.record(sample(device, 3)));
        assert!(!observer.record(sample(device, 3)));
        assert!(!observer.record(sample(device, 2)));
        assert!(!observer.record(Report {
            counter: 29,
            ..sample(device, 5)
        }));
        assert!(!observer.record(Report {
            counter: 31,
            tick: 16,
            ..sample(device, 6)
        }));
        assert_eq!(observer.last_sequence(device), 6);
        assert_eq!(observer.last_counter(device), Some(30));
        assert!(observer.record(sample(device, 7)));
        assert!(observer.record(Report {
            tick: 0,
            counter: 0,
            ..sample(Source::Worker, 1)
        }));
        assert_eq!(observer.last_counter(Source::Worker), Some(0));
        assert_eq!(observer.last_counter(Source::Kernel), None);
        assert_eq!(observer.len(), 3);
        assert_eq!(
            observer.losses(),
            Losses {
                missing: 3,
                regressed: 5,
                overflow: 0
            }
        );
    }

    #[test]
    fn bounded_full_observer_never_overwrites_or_double_counts() {
        assert!(core::mem::size_of::<Observer>() < 1024);
        let mut observer = Observer::new();
        for seq in 1..=10_000 {
            let stored = observer.record(Report {
                counter: seq,
                ..sample(Source::Kernel, seq)
            });
            assert_eq!(stored, seq <= CAPACITY as u64);
        }
        assert_eq!(observer.len(), CAPACITY);
        assert_eq!(observer.last_counter(Source::Kernel), Some(10_000));
        assert_eq!(observer.pop().unwrap().sequence, 1);
        let next = Report {
            counter: 10_001,
            ..sample(Source::Kernel, 10_001)
        };
        assert!(observer.record(next));
        for seq in 2..=CAPACITY as u64 {
            assert_eq!(observer.pop().unwrap().sequence, seq);
        }
        assert_eq!(observer.pop(), Some(next));
        assert!(observer.is_empty());
        assert_eq!(
            observer.losses(),
            Losses {
                overflow: 10_000 - CAPACITY as u64,
                ..Losses::default()
            }
        );
    }

    #[test]
    fn losses_saturate_instead_of_wrapping() {
        let mut observer = Observer::new();
        assert!(observer.record(sample(Source::Device, u64::MAX)));
        assert_eq!(observer.losses().missing, u64::MAX - 1);
        assert!(observer.record(sample(Source::Worker, 3)));
        assert_eq!(observer.losses().missing, u64::MAX);
        observer.losses.regressed = u64::MAX;
        assert!(!observer.record(sample(Source::Device, 1)));
        assert_eq!(observer.losses().regressed, u64::MAX);
        for seq in 1..=CAPACITY as u64 - 2 {
            assert!(observer.record(sample(Source::Supervisor, seq)));
        }
        observer.losses.overflow = u64::MAX;
        assert!(!observer.record(sample(Source::Kernel, 1)));
        assert_eq!(observer.losses().overflow, u64::MAX);
    }

    #[test]
    fn quiet_requires_a_positive_current_witness() {
        let mut progress = Progress {
            now: 100,
            timer: Some(99),
            supervisor: Some(98),
            worker: None,
            pending: false,
            quiet: None,
        };
        assert_eq!(progress.health(5), Health::Unknown);
        progress.quiet = Some(94);
        assert_eq!(progress.health(5), Health::Unknown);
        progress.quiet = Some(95);
        assert_eq!(progress.health(5), Health::Quiet);
        progress.worker = Some(96);
        assert_eq!(progress.health(5), Health::Unknown);
        progress.worker = Some(0);
        assert_eq!(progress.health(5), Health::Quiet);
        progress.supervisor = None;
        assert_eq!(progress.health(5), Health::Unknown);
        progress.supervisor = Some(99);
        progress.timer = None;
        assert_eq!(progress.health(5), Health::Unknown);
    }

    #[test]
    fn no_progress_attribution_uses_independent_time_and_pending_work() {
        let mut progress = Progress {
            now: 100,
            timer: Some(99),
            supervisor: Some(98),
            worker: None,
            pending: true,
            quiet: Some(100),
        };
        assert_eq!(progress.health(5), Health::Unknown);
        progress.worker = Some(95);
        assert_eq!(progress.health(5), Health::Active);
        progress.now = 101;
        assert_eq!(progress.health(5), Health::WorkerStalled);
        progress.now = 104;
        assert_eq!(progress.health(5), Health::SupervisorStalled);
        progress.now = 105;
        assert_eq!(progress.health(5), Health::TimerStalled);
        progress.now = 97;
        assert_eq!(progress.health(5), Health::Unknown);
        progress.now = u64::MAX;
        assert_eq!(progress.health(5), Health::TimerStalled);
    }
}
