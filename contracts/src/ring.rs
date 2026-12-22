//! Serialized Cycle 1 signal ring.
//!
//! `push` and `pop` take `&mut self`, so the queue is exclusive and serialized.
//! Multi-core lock-free concurrency arrives in later cycles.
//! Slots are `Option<Signal>` so this module stays in safe Rust.

use crate::flow::Backpressure;
use crate::signal::Signal;

/// Ring push/pop failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingError {
    /// No spare slot.
    Full,
    /// No signal available.
    Empty,
    /// Caller or capability is not authorized.
    Denied,
    /// Destination is not a live holder.
    Invalid,
}

/// Bounded Cycle 1 ring queue. `N` must be a power of two.
pub struct SignalRing<const N: usize> {
    slots: [Option<Signal>; N],
    head: usize,
    tail: usize,
}

impl<const N: usize> SignalRing<N> {
    /// Empty ring. `N` must be a power of two and at least 2.
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            head: 0,
            tail: 0,
        }
    }

    /// Capacity.
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Occupied slots.
    pub fn len(&self) -> usize {
        self.tail.wrapping_sub(self.head)
    }

    /// True when no signals are queued.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Current backpressure.
    pub fn backpressure(&self) -> Backpressure {
        let len = self.len();
        if len >= N {
            Backpressure::Saturated
        } else if len * 4 >= N * 3 {
            Backpressure::Rising
        } else {
            Backpressure::Clear
        }
    }

    /// Pushes a signal. Returns `Full` instead of waiting.
    pub fn push(&mut self, signal: Signal) -> Result<(), RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Full);
        }
        if self.len() >= N {
            return Err(RingError::Full);
        }
        let index = self.tail & (N - 1);
        self.slots[index] = Some(signal);
        self.tail = self.tail.wrapping_add(1);
        Ok(())
    }

    /// Reads the next signal without removing it.
    pub fn peek(&self) -> Result<Signal, RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Empty);
        }
        if self.head == self.tail {
            return Err(RingError::Empty);
        }
        let index = self.head & (N - 1);
        self.slots[index].ok_or(RingError::Empty)
    }

    /// Pops a signal. Returns `Empty` instead of waiting.
    pub fn pop(&mut self) -> Result<Signal, RingError> {
        let signal = self.peek()?;
        let index = self.head & (N - 1);
        self.slots[index] = None;
        self.head = self.head.wrapping_add(1);
        Ok(signal)
    }
}

impl<const N: usize> Default for SignalRing<N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{RingError, SignalRing};
    use crate::cadence::CadenceBand;
    use crate::entity::EntityId;
    use crate::flow::{Backpressure, FlowMeta};
    use crate::ipc::IpcOp;
    use crate::signal::{Signal, SignalKind};

    fn ping(word: u64) -> Signal {
        Signal::new(
            FlowMeta::new(CadenceBand::Vital, word, EntityId::CORE),
            EntityId::SAMPLE,
            SignalKind::Ipc(IpcOp::Ping),
            word,
        )
    }

    #[test]
    fn push_pop_round_trip() {
        let mut ring = SignalRing::<8>::new();
        ring.push(ping(1)).unwrap();
        let got = ring.pop().unwrap();
        assert_eq!(got.word, 1);
        assert_eq!(ring.pop(), Err(RingError::Empty));
    }

    #[test]
    fn full_ring_reports_saturated_and_does_not_overwrite() {
        let mut ring = SignalRing::<4>::new();
        for i in 0..4 {
            ring.push(ping(i)).unwrap();
        }
        assert_eq!(ring.backpressure(), Backpressure::Saturated);
        assert_eq!(ring.push(ping(99)), Err(RingError::Full));
        assert_eq!(ring.pop().unwrap().word, 0);
    }

    #[test]
    fn high_volume_round_trip() {
        let mut ring = SignalRing::<16>::new();
        for i in 0..10_000u64 {
            ring.push(ping(i)).unwrap();
            assert_eq!(ring.pop().unwrap().word, i);
        }
        assert!(ring.is_empty());
    }
}
