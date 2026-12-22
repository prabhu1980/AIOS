//! Kernel pool of capability-scoped stream buffers.

use aios_contracts::{EntityId, Rights, SignalHandle, StreamBuffer, StreamError, STREAM_SLOTS};

use crate::capability::CapabilityTable;

/// Fixed stream pool.
pub struct StreamPool {
    buffers: [StreamBuffer; STREAM_SLOTS],
    owners: [EntityId; STREAM_SLOTS],
    cap_slots: [u32; STREAM_SLOTS],
    cap_generations: [u32; STREAM_SLOTS],
    live: [bool; STREAM_SLOTS],
}

impl StreamPool {
    /// Empty pool.
    pub const fn new() -> Self {
        Self {
            buffers: [StreamBuffer::new(); STREAM_SLOTS],
            owners: [EntityId::CORE; STREAM_SLOTS],
            cap_slots: [0; STREAM_SLOTS],
            cap_generations: [0; STREAM_SLOTS],
            live: [false; STREAM_SLOTS],
        }
    }

    /// Allocates a stream and grants a handle to `owner`.
    pub fn allocate(
        &mut self,
        caps: &mut CapabilityTable,
        owner: EntityId,
    ) -> Option<SignalHandle> {
        for slot in 0..STREAM_SLOTS {
            if !self.live[slot] {
                let rights = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
                let capability = caps.grant(owner, rights)?;
                self.live[slot] = true;
                self.owners[slot] = owner;
                self.cap_slots[slot] = capability.slot;
                self.cap_generations[slot] = capability.generation;
                self.buffers[slot] = StreamBuffer::new();
                return Some(SignalHandle::new(capability, slot as u8));
            }
        }
        None
    }

    /// Writes bytes through a checked handle.
    pub fn write(
        &mut self,
        caps: &CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        self.check(caps, holder, handle, Rights::WRITE)?;
        self.buffers[handle.slot as usize].write(handle, data)
    }

    /// Reads bytes through a checked handle. The caller receives a view, not a copy
    /// of a ring payload.
    pub fn read<'a>(
        &'a self,
        caps: &CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
    ) -> Result<&'a [u8], StreamError> {
        self.check(caps, holder, handle, Rights::READ)?;
        self.buffers[handle.slot as usize].read(handle)
    }

    fn check(
        &self,
        caps: &CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
        needed: Rights,
    ) -> Result<(), StreamError> {
        let slot = handle.slot as usize;
        if slot >= STREAM_SLOTS || !self.live[slot] {
            return Err(StreamError::Missing);
        }
        if !caps.check(holder, handle.capability, needed) {
            return Err(StreamError::Denied);
        }
        if self.owners[slot] != holder
            || self.cap_slots[slot] != handle.capability.slot
            || self.cap_generations[slot] != handle.capability.generation
        {
            return Err(StreamError::Denied);
        }
        Ok(())
    }
}

impl Default for StreamPool {
    fn default() -> Self {
        Self::new()
    }
}
