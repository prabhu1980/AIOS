//! Serialized Cycle 1 signal ring.
//!
//! `push` and `pop` take `&mut self`, so the queue is exclusive and serialized.
//! Multi-core lock-free concurrency arrives in later cycles.
//! Slots are `Option<Signal>` so this module stays in safe Rust.

use crate::cadence::CadenceBand;
use crate::capability::{CapabilityHandle, Rights};
use crate::entity::EntityId;
use crate::flow::{Backpressure, FlowMeta};
use crate::ipc::IpcOp;
use crate::signal::{Signal, SignalKind};
use crate::stream::SignalHandle;

const FLAG_OCCUPIED: u8 = 1 << 0;
const FLAG_HAS_STREAM: u8 = 1 << 1;

const KIND_IPC: u8 = 0;
const KIND_FAULT: u8 = 1;
const KIND_HEARTBEAT: u8 = 2;
const KIND_STREAM_READY: u8 = 3;

/// Exact 64-byte cache-line-sized ring slot (zero heap, zero `Option` padding).
#[derive(Clone, Copy)]
#[repr(C)]
struct RingSlot {
    trace_id: u64,
    source_entity: u64,
    destination: u64,
    word: u64,
    stream_cap_gen: u64,
    stream_gen: u64,
    stream_cap_slot: u32,
    stream_cap_rights: u8,
    stream_slot: u8,
    cadence_band: u8,
    backpressure: u8,
    kind_tag: u8,
    ipc_op: u8,
    flags: u8,
    _reserved: [u8; 5],
}

const _: () = assert!(core::mem::size_of::<RingSlot>() == 64);

const BANDS: [Option<CadenceBand>; 4] = [
    Some(CadenceBand::Reflex),
    Some(CadenceBand::Vital),
    Some(CadenceBand::Intelligence),
    Some(CadenceBand::Background),
];

const BACKPRESSURES: [Backpressure; 4] = [
    Backpressure::Clear,
    Backpressure::Rising,
    Backpressure::Saturated,
    Backpressure::Clear,
];

const IPC_OPS: [Option<IpcOp>; 9] = [
    None,
    Some(IpcOp::Ping),
    Some(IpcOp::Pong),
    Some(IpcOp::PublishIntrospection),
    Some(IpcOp::PersistRecord),
    Some(IpcOp::InjectFault),
    Some(IpcOp::HealthCheck),
    Some(IpcOp::HealthOk),
    Some(IpcOp::Restart),
];

impl RingSlot {
    const EMPTY: Self = Self {
        trace_id: 0,
        source_entity: 0,
        destination: 0,
        word: 0,
        stream_cap_gen: 0,
        stream_gen: 0,
        stream_cap_slot: 0,
        stream_cap_rights: 0,
        stream_slot: 0,
        cadence_band: 0,
        backpressure: 0,
        kind_tag: 0,
        ipc_op: 0,
        flags: 0,
        _reserved: [0; 5],
    };

    #[inline(always)]
    const fn encode(signal: Signal) -> Self {
        let (kind_tag, ipc_op) = match signal.kind {
            SignalKind::Ipc(op) => (KIND_IPC, op as u8),
            SignalKind::Fault => (KIND_FAULT, 0),
            SignalKind::Heartbeat => (KIND_HEARTBEAT, 0),
            SignalKind::StreamReady => (KIND_STREAM_READY, 0),
        };
        let (stream_cap_slot, stream_cap_gen, stream_cap_rights, stream_slot, stream_gen, flags) =
            match signal.stream {
                Some(handle) => (
                    handle.capability.slot,
                    handle.capability.generation,
                    handle.capability.rights.bits(),
                    handle.slot,
                    handle.generation,
                    FLAG_OCCUPIED | FLAG_HAS_STREAM,
                ),
                None => (0, 0, 0, 0, 0, FLAG_OCCUPIED),
            };
        Self {
            trace_id: signal.flow.trace_id,
            source_entity: signal.flow.source_entity.0,
            destination: signal.destination.0,
            word: signal.word,
            stream_cap_gen,
            stream_gen,
            stream_cap_slot,
            stream_cap_rights,
            stream_slot,
            cadence_band: signal.flow.cadence_band as u8,
            backpressure: signal.flow.backpressure as u8,
            kind_tag,
            ipc_op,
            flags,
            _reserved: [0; 5],
        }
    }

    #[inline(always)]
    const fn decode(self) -> Option<Signal> {
        if self.flags & FLAG_OCCUPIED == 0 {
            return None;
        }
        let cadence_band = match BANDS[(self.cadence_band & 3) as usize] {
            Some(band) => band,
            None => return None,
        };
        let backpressure = BACKPRESSURES[(self.backpressure & 3) as usize];
        let kind = match self.kind_tag {
            KIND_IPC => {
                if self.ipc_op as usize >= IPC_OPS.len() {
                    return None;
                }
                match IPC_OPS[self.ipc_op as usize] {
                    Some(op) => SignalKind::Ipc(op),
                    None => return None,
                }
            }
            KIND_FAULT => SignalKind::Fault,
            KIND_HEARTBEAT => SignalKind::Heartbeat,
            KIND_STREAM_READY => SignalKind::StreamReady,
            _ => return None,
        };
        let stream = if self.flags & FLAG_HAS_STREAM != 0 {
            Some(SignalHandle::new(
                CapabilityHandle::new(
                    self.stream_cap_slot,
                    self.stream_cap_gen,
                    Rights::from_bits(self.stream_cap_rights),
                ),
                self.stream_slot,
                self.stream_gen,
            ))
        } else {
            None
        };
        let mut flow = FlowMeta::new(cadence_band, self.trace_id, EntityId(self.source_entity));
        flow.backpressure = backpressure;
        let mut signal = Signal::new(flow, EntityId(self.destination), kind, self.word);
        signal.stream = stream;
        Some(signal)
    }
}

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

/// Bounded ring queue backed by 64-byte cache-line-sized slots. `N` must be a power of two.
pub struct SignalRing<const N: usize> {
    slots: [RingSlot; N],
    head: usize,
    tail: usize,
}

impl<const N: usize> SignalRing<N> {
    /// Empty ring. `N` must be a power of two and at least 2.
    pub const fn new() -> Self {
        Self {
            slots: [RingSlot::EMPTY; N],
            head: 0,
            tail: 0,
        }
    }

    /// Capacity.
    #[inline(always)]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Occupied slots.
    #[inline(always)]
    pub fn len(&self) -> usize {
        self.tail.wrapping_sub(self.head)
    }

    /// True when no signals are queued.
    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.head == self.tail
    }

    /// Current backpressure.
    #[inline(always)]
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
    #[inline(always)]
    pub fn push(&mut self, signal: Signal) -> Result<(), RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Full);
        }
        if self.len() >= N {
            return Err(RingError::Full);
        }
        let index = self.tail & (N - 1);
        self.slots[index] = RingSlot::encode(signal);
        self.tail = self.tail.wrapping_add(1);
        Ok(())
    }

    /// Reads the next signal without removing it.
    #[inline(always)]
    pub fn peek(&self) -> Result<Signal, RingError> {
        if N < 2 || !N.is_power_of_two() {
            return Err(RingError::Empty);
        }
        if self.head == self.tail {
            return Err(RingError::Empty);
        }
        let index = self.head & (N - 1);
        self.slots[index].decode().ok_or(RingError::Empty)
    }

    /// Pops a signal. Returns `Empty` instead of waiting.
    /// Clears only the occupied flag on the steady path; full zeroing happens on mailbox reset.
    #[inline(always)]
    pub fn pop(&mut self) -> Result<Signal, RingError> {
        let signal = self.peek()?;
        let index = self.head & (N - 1);
        self.slots[index].flags = 0;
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

    #[test]
    fn compact_slot_round_trips_stream_handle_and_metadata() {
        let mut ring = SignalRing::<4>::new();
        let handle = crate::stream::SignalHandle::new(
            crate::capability::CapabilityHandle::new(
                7,
                0x1234_5678_9ABC_DEF0,
                crate::capability::Rights::READ.union(crate::capability::Rights::MAP),
            ),
            3,
            0x0FED_CBA9_8765_4321,
        );
        let mut flow = FlowMeta::new(CadenceBand::Intelligence, 999, EntityId(42));
        flow.backpressure = Backpressure::Rising;
        let original = Signal::new(flow, EntityId(84), SignalKind::StreamReady, 0xCAFE_BABE)
            .with_stream(handle);
        ring.push(original).unwrap();
        let got = ring.pop().unwrap();
        assert_eq!(got, original);
        assert_eq!(got.stream, Some(handle));
        assert_eq!(got.flow.backpressure, Backpressure::Rising);
        assert_eq!(core::mem::size_of::<super::RingSlot>(), 64);
    }
}
