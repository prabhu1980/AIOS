//! Lock-free single-producer single-consumer signal ring.
//!
//! Head and tail are atomic. The ring never takes a lock and never busy-waits.
//! `unsafe` in this module only publishes initialized `Signal` slots.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use core::sync::atomic::{AtomicUsize, Ordering};

use crate::flow::Backpressure;
use crate::signal::Signal;

/// Ring push/pop failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RingError {
    /// No spare slot.
    Full,
    /// No signal available.
    Empty,
}

/// Bounded lock-free ring. `N` must be a power of two.
pub struct SignalRing<const N: usize> {
    slots: [UnsafeCell<MaybeUninit<Signal>>; N],
    head: AtomicUsize,
    tail: AtomicUsize,
}

// SAFETY: Signal is Copy and the ring is SPSC: one producer owns tail, one
// consumer owns head. Atomic indices publish initialized slots.
unsafe impl<const N: usize> Sync for SignalRing<N> {}

impl<const N: usize> SignalRing<N> {
    /// Empty ring. `N` must be a power of two and at least 2.
    pub const fn new() -> Self {
        Self {
            slots: [const { UnsafeCell::new(MaybeUninit::uninit()) }; N],
            head: AtomicUsize::new(0),
            tail: AtomicUsize::new(0),
        }
    }

    /// Capacity.
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Occupied slots.
    pub fn len(&self) -> usize {
        let tail = self.tail.load(Ordering::Acquire);
        let head = self.head.load(Ordering::Acquire);
        tail.wrapping_sub(head)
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
    pub fn push(&self, signal: Signal) -> Result<(), RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Full);
        }
        let tail = self.tail.load(Ordering::Relaxed);
        let head = self.head.load(Ordering::Acquire);
        if tail.wrapping_sub(head) >= N {
            return Err(RingError::Full);
        }
        let index = tail & (N - 1);
        // SAFETY: SPSC producer owns this slot until the release store of tail.
        unsafe {
            (*self.slots[index].get()).write(signal);
        }
        self.tail.store(tail.wrapping_add(1), Ordering::Release);
        Ok(())
    }

    /// Pops a signal. Returns `Empty` instead of waiting.
    pub fn pop(&self) -> Result<Signal, RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Empty);
        }
        let head = self.head.load(Ordering::Relaxed);
        let tail = self.tail.load(Ordering::Acquire);
        if head == tail {
            return Err(RingError::Empty);
        }
        let index = head & (N - 1);
        // SAFETY: SPSC consumer owns this slot after the acquire load of tail.
        let signal = unsafe { (*self.slots[index].get()).assume_init() };
        self.head.store(head.wrapping_add(1), Ordering::Release);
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
        let ring = SignalRing::<8>::new();
        ring.push(ping(1)).unwrap();
        let got = ring.pop().unwrap();
        assert_eq!(got.word, 1);
        assert_eq!(ring.pop(), Err(RingError::Empty));
    }

    #[test]
    fn full_ring_reports_saturated_and_does_not_overwrite() {
        let ring = SignalRing::<4>::new();
        for i in 0..4 {
            ring.push(ping(i)).unwrap();
        }
        assert_eq!(ring.backpressure(), Backpressure::Saturated);
        assert_eq!(ring.push(ping(99)), Err(RingError::Full));
        assert_eq!(ring.pop().unwrap().word, 0);
    }

    #[test]
    fn high_volume_round_trip() {
        let ring = SignalRing::<16>::new();
        for i in 0..10_000u64 {
            ring.push(ping(i)).unwrap();
            assert_eq!(ring.pop().unwrap().word, i);
        }
        assert!(ring.is_empty());
    }
}
