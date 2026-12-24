//! Single-core process state and fixed-period execution accounting.
//! Only the installed architecture bank may touch its own table.
//! Time is measured in native counter units. No wall-clock conversion in dispatch.
#![forbid(unsafe_code)]

pub const CAPACITY: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessStop {
    Preempted,
    Blocked(u64),
    Exited(u64),
    Fault { code: u64, address: u64 },
    Unavailable,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Free,
    Ready,
    Running,
    Preempted,
    Blocked,
    Exited,
    Faulted,
    Revoked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Clock,
    Bounds,
    Capacity,
    Stale,
    State,
    Budget,
    Platform,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Id {
    bank: u64,
    slot: usize,
    generation: u64,
}

impl Id {
    pub fn slot(self) -> usize {
        self.slot
    }
    pub fn generation(self) -> u64 {
        self.generation
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limit {
    quantum: u64,
    period: u64,
    irq: u64,
}

impl Limit {
    pub fn new(irq: u64, quantum: u32, period: u32) -> Result<Self, Error> {
        if irq == 0 || quantum == 0 || quantum > period {
            return Err(Error::Bounds);
        }
        Ok(Self {
            quantum: irq.checked_mul(quantum.into()).ok_or(Error::Bounds)?,
            period: irq.checked_mul(period.into()).ok_or(Error::Bounds)?,
            irq,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reading {
    pub phase: Phase,
    pub charged: u64,
    pub remaining: u64,
    pub period_start: u64,
}

#[derive(Debug, Clone, Copy)]
struct Slot {
    phase: Phase,
    generation: u64,
    start: Option<(u64, u64)>,
    // Credit belongs to the physical slot, even across revocation and reuse.
    period_start: u64,
    remaining: u64,
    charged: u64,
}

impl Slot {
    fn advance(&mut self, now: u64, limit: Limit) {
        let delta = now - self.period_start;
        if delta >= limit.period {
            self.period_start = now - (delta % limit.period);
            self.remaining = limit.quantum;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt {
    pub stop: ProcessStop,
    pub elapsed: u64,
    pub allowance: u64,
    pub overshoot: u64,
    pub remaining: u64,
}

/// The table represents a single installed bank. A user never submits its own
/// elapsed time, register values or resume address.
pub struct Table {
    bank: u64,
    slots: [Slot; CAPACITY],
    limit: Limit,
    last: u64,
    valid: bool,
}

impl Table {
    /// Ownership transfers only when all contexts have been scrubbed.
    pub fn is_drained(&self) -> bool {
        self.valid && self.slots.iter().all(|s| s.phase == Phase::Free)
    }

    pub fn new(origin: u64, limit: Limit) -> Result<Self, Error> {
        Ok(Self {
            bank: crate::vitality::fresh_seal().ok_or(Error::Capacity)?,
            slots: [Slot {
                phase: Phase::Free,
                generation: 0,
                start: None,
                period_start: origin,
                remaining: limit.quantum,
                charged: 0,
            }; CAPACITY],
            limit,
            last: origin,
            valid: true,
        })
    }

    fn time(&mut self, now: u64) -> Result<(), Error> {
        if !self.valid || now < self.last {
            self.valid = false;
            return Err(Error::Clock);
        }
        self.last = now;
        Ok(())
    }

    fn live(&mut self, id: Id) -> Result<&mut Slot, Error> {
        if id.bank != self.bank {
            return Err(Error::Stale);
        }
        self.slots
            .get_mut(id.slot)
            .filter(|s| s.generation == id.generation && s.phase != Phase::Free)
            .ok_or(Error::Stale)
    }

    /// Bind the checked immutable entry before publishing a live handle.
    pub fn create(
        &mut self,
        entry: usize,
        blocks: usize,
        input: u64,
        load: impl FnOnce(usize) -> bool,
    ) -> Result<Id, Error> {
        if !self.valid {
            return Err(Error::Clock);
        }
        if !(1..=256).contains(&blocks) || entry >= blocks {
            return Err(Error::Bounds);
        }
        let (slot, s) = self
            .slots
            .iter_mut()
            .enumerate()
            .find(|(_, s)| s.phase == Phase::Free && s.generation < u64::MAX)
            .ok_or(Error::Capacity)?;
        if !load(slot) {
            return Err(Error::Platform);
        }
        s.generation += 1;
        s.start = Some(((entry * 16) as u64, input));
        s.charged = 0;
        s.phase = Phase::Ready;
        Ok(Id {
            bank: self.bank,
            slot,
            generation: s.generation,
        })
    }

    pub fn inspect(&mut self, id: Id) -> Result<Reading, Error> {
        let s = self.live(id)?;
        Ok(Reading {
            phase: s.phase,
            charged: s.charged,
            remaining: s.remaining,
            period_start: s.period_start,
        })
    }

    /// Only this transition makes a blocked context eligible again.
    pub fn wake(&mut self, id: Id) -> Result<(), Error> {
        let s = self.live(id)?;
        if s.phase != Phase::Blocked {
            return Err(Error::State);
        }
        s.phase = Phase::Ready;
        Ok(())
    }

    pub fn revoke(&mut self, id: Id) -> Result<(), Error> {
        let s = self.live(id)?;
        if !matches!(s.phase, Phase::Ready | Phase::Blocked | Phase::Preempted) {
            return Err(Error::State);
        }
        s.phase = Phase::Revoked;
        s.start = None;
        Ok(())
    }

    pub fn reclaim(&mut self, id: Id, scrub: impl FnOnce(usize) -> bool) -> Result<(), Error> {
        let s = self.live(id)?;
        if !matches!(s.phase, Phase::Exited | Phase::Faulted | Phase::Revoked) {
            return Err(Error::State);
        }
        if !scrub(id.slot) {
            return Err(Error::Platform);
        }
        s.phase = Phase::Free;
        s.start = None;
        Ok(())
    }

    /// On a single CPU there is no second dispatch until the first has been
    /// charged. The timer cuts off work at an IRQ boundary, at most three IRQs
    /// per invocation. A smaller credit or earlier period boundary shortens it.
    pub fn run(
        &mut self,
        id: Id,
        mut clock: impl FnMut() -> u64,
        enter: impl FnOnce(usize, Option<(u64, u64)>, u8) -> ProcessStop,
    ) -> Result<Receipt, Error> {
        if !matches!(self.live(id)?.phase, Phase::Ready | Phase::Preempted) {
            return Err(Error::State);
        }
        let begin = clock();
        self.time(begin)?;
        let lim = self.limit;
        let s = self.live(id)?;
        s.advance(begin, lim);
        let until_boundary = lim.period - (begin - s.period_start);
        let allowance = s.remaining.min(until_boundary);
        if allowance == 0 {
            return Err(Error::Budget);
        }
        let slice = allowance.div_ceil(lim.irq).min(3) as u8;
        s.phase = Phase::Running;
        let stop = enter(id.slot, s.start.take(), slice);
        let end = clock();
        if end <= begin || self.time(end).is_err() {
            self.valid = false;
            self.slots[id.slot].phase = Phase::Faulted;
            self.slots[id.slot].remaining = 0;
            return Err(Error::Clock);
        }
        let elapsed = end - begin;
        let s = self.live(id)?;
        s.charged = s.charged.saturating_add(elapsed);
        if elapsed >= until_boundary {
            // Time past the boundary consumes the new period. No carry of old credit.
            s.advance(end, lim);
            s.remaining = lim.quantum.saturating_sub(end - s.period_start);
        } else {
            s.remaining = s.remaining.saturating_sub(elapsed);
        }
        s.phase = match stop {
            ProcessStop::Blocked(_) => Phase::Blocked,
            ProcessStop::Preempted => Phase::Preempted,
            ProcessStop::Exited(_) => Phase::Exited,
            ProcessStop::Fault { .. } | ProcessStop::Unavailable => Phase::Faulted,
        };
        Ok(Receipt {
            stop,
            elapsed,
            allowance,
            overshoot: elapsed.saturating_sub(allowance),
            remaining: s.remaining,
        })
    }
}

#[cfg(test)]
mod tests;
