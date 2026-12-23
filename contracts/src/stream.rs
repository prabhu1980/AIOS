//! Capability-scoped shared buffers for zero-copy bulk flow.

use crate::capability::{CapabilityHandle, Rights};

/// Maximum bytes in one Cycle 1 stream buffer.
pub const STREAM_CAPACITY: usize = 4096;
/// Number of kernel stream slots. Cycle 2 circulation needs a wider pool.
pub const STREAM_SLOTS: usize = 8;

/// Handle that names a shared stream. The bytes stay in the buffer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignalHandle {
    /// Capability that authorizes the stream.
    pub capability: CapabilityHandle,
    /// Slot in the stream table.
    pub slot: u8,
    /// Stream-slot generation. Stale handles from a reclaimed slot fail this check.
    /// Zero is reserved for permanently retired slots.
    pub generation: u64,
}

impl SignalHandle {
    /// Builds a stream handle.
    pub const fn new(capability: CapabilityHandle, slot: u8, generation: u64) -> Self {
        Self {
            capability,
            slot,
            generation,
        }
    }
}

/// Stream operation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamError {
    /// Handle lacks the required right.
    Denied,
    /// Offset or length is outside the buffer.
    OutOfRange,
    /// Slot is not live.
    Missing,
}

/// Inline shared buffer. Cycle 1 keeps a small fixed pool of these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamBuffer {
    bytes: [u8; STREAM_CAPACITY],
    len: usize,
    generation: u64,
}

impl StreamBuffer {
    /// Empty buffer.
    pub const fn new() -> Self {
        Self::with_generation(1)
    }

    /// Empty buffer at `generation`.
    pub const fn with_generation(generation: u64) -> Self {
        Self {
            bytes: [0; STREAM_CAPACITY],
            len: 0,
            generation,
        }
    }

    /// Clears the payload and advances the generation so stale handles fail.
    /// Retires the slot permanently (generation = 0) if the counter is exhausted.
    pub fn reclaim(&mut self) {
        self.bytes = [0; STREAM_CAPACITY];
        self.len = 0;
        self.generation = if self.generation == 0 || self.generation == u64::MAX {
            0
        } else {
            self.generation + 1
        };
    }

    /// True when the slot generation counter is exhausted and the slot may not be reused.
    pub const fn is_retired(&self) -> bool {
        self.generation == 0
    }

    /// Live generation used by capability handles.
    pub const fn generation(&self) -> u64 {
        self.generation
    }

    /// Current payload length.
    pub const fn len(&self) -> usize {
        self.len
    }

    /// True when no bytes are published.
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Writes `data` into the buffer when the handle allows `WRITE`.
    pub fn write(&mut self, handle: SignalHandle, data: &[u8]) -> Result<(), StreamError> {
        if !handle.capability.allows(Rights::WRITE) {
            return Err(StreamError::Denied);
        }
        if self.generation == 0 || handle.generation != self.generation {
            return Err(StreamError::Missing);
        }
        if data.len() > STREAM_CAPACITY {
            return Err(StreamError::OutOfRange);
        }
        self.bytes[..data.len()].copy_from_slice(data);
        self.len = data.len();
        Ok(())
    }

    /// Grants direct mutable access to the buffer so a boundary-less producer
    /// can build payload bytes in-place with zero intermediate copy.
    /// Clamps validation so published length never exceeds `STREAM_CAPACITY`.
    pub fn with_mut<R>(
        &mut self,
        handle: SignalHandle,
        f: impl FnOnce(&mut [u8; STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        if !handle.capability.allows(Rights::WRITE) {
            return Err(StreamError::Denied);
        }
        if self.generation == 0 || handle.generation != self.generation {
            return Err(StreamError::Missing);
        }
        let mut next_len = self.len;
        let result = f(&mut self.bytes, &mut next_len);
        if next_len > STREAM_CAPACITY {
            self.bytes[self.len..].fill(0);
            return Err(StreamError::OutOfRange);
        }
        self.len = next_len;
        Ok(result)
    }

    /// Reads the published bytes when the handle allows `READ` or `MAP`.
    pub fn read(&self, handle: SignalHandle) -> Result<&[u8], StreamError> {
        if !(handle.capability.allows(Rights::READ) || handle.capability.allows(Rights::MAP)) {
            return Err(StreamError::Denied);
        }
        if self.generation == 0 || handle.generation != self.generation {
            return Err(StreamError::Missing);
        }
        Ok(&self.bytes[..self.len])
    }
}

impl Default for StreamBuffer {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{SignalHandle, StreamBuffer, StreamError};
    use crate::capability::{CapabilityHandle, Rights};

    fn writer() -> SignalHandle {
        SignalHandle::new(
            CapabilityHandle::new(0, 1, Rights::WRITE.union(Rights::READ).union(Rights::MAP)),
            0,
            1,
        )
    }

    #[test]
    fn write_then_read_shares_bytes_without_a_second_copy_in_the_handle() {
        let mut buffer = StreamBuffer::new();
        let handle = writer();
        buffer.write(handle, b"tensor-seed").unwrap();
        assert_eq!(buffer.read(handle).unwrap(), b"tensor-seed");
        assert_eq!(handle.slot, 0);
    }

    #[test]
    fn read_without_right_is_denied() {
        let mut buffer = StreamBuffer::new();
        let write_only = SignalHandle::new(CapabilityHandle::new(0, 1, Rights::WRITE), 0, 1);
        buffer.write(write_only, b"secret").unwrap();
        assert_eq!(buffer.read(write_only), Err(StreamError::Denied));
    }

    #[test]
    fn reclaimed_generation_rejects_stale_handle() {
        let mut buffer = StreamBuffer::new();
        let handle = writer();
        buffer.write(handle, b"live").unwrap();
        buffer.reclaim();
        assert_eq!(buffer.write(handle, b"stale"), Err(StreamError::Missing));
        assert_eq!(buffer.read(handle), Err(StreamError::Missing));
        let next = SignalHandle::new(handle.capability, handle.slot, buffer.generation());
        buffer.write(next, b"fresh").unwrap();
        assert_eq!(buffer.read(next).unwrap(), b"fresh");
    }

    #[test]
    fn retired_stream_slot_cannot_alias_after_max_generation() {
        let mut buffer = StreamBuffer::with_generation(u64::MAX);
        let stale = SignalHandle::new(
            CapabilityHandle::new(0, 1, Rights::WRITE.union(Rights::READ).union(Rights::MAP)),
            0,
            u64::MAX,
        );
        buffer.write(stale, b"final").unwrap();
        buffer.reclaim();
        assert!(buffer.is_retired());
        assert_eq!(buffer.generation(), 0);
        assert_eq!(buffer.write(stale, b"again"), Err(StreamError::Missing));
        let zero_handle = SignalHandle::new(stale.capability, 0, 0);
        assert_eq!(
            buffer.write(zero_handle, b"forged"),
            Err(StreamError::Missing)
        );
        assert_eq!(buffer.read(zero_handle), Err(StreamError::Missing));
    }
}
