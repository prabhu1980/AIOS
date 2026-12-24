//! Trusted monotonic clock used by Ojas and heartbeat probes.

/// Trusted monotonic time source.
pub trait KalaClock {
    /// Current tick. Must never move backwards.
    fn now(&self) -> u64;
}

/// One immutable hardware observation shared by the entire wake cycle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SampledTick(pub u64);

impl KalaClock for SampledTick {
    fn now(&self) -> u64 {
        self.0
    }
}

/// Deterministic step clock for host tests and the UEFI vital loop.
pub struct StepClock {
    ticks: u64,
}

impl StepClock {
    /// Clock starting at `ticks`.
    pub const fn new(ticks: u64) -> Self {
        Self { ticks }
    }

    /// Advances one tick.
    pub fn advance(&mut self) {
        self.ticks = self.ticks.saturating_add(1);
    }

    /// Sets the clock when the new value does not regress.
    pub fn set(&mut self, ticks: u64) -> bool {
        if ticks < self.ticks {
            return false;
        }
        self.ticks = ticks;
        true
    }
}

impl KalaClock for StepClock {
    fn now(&self) -> u64 {
        self.ticks
    }
}
