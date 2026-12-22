//! Kernel pool of capability-scoped stream buffers.

use aios_contracts::{EntityId, Rights, SignalHandle, StreamBuffer, StreamError, STREAM_SLOTS};

use crate::capability::CapabilityTable;

const MAX_GRANTS: usize = 4;

#[derive(Clone, Copy)]
struct Grant {
    live: bool,
    holder: EntityId,
    cap_slot: u32,
    cap_generation: u32,
    rights: Rights,
}

/// Fixed stream pool.
pub struct StreamPool {
    buffers: [StreamBuffer; STREAM_SLOTS],
    owners: [EntityId; STREAM_SLOTS],
    grants: [[Grant; MAX_GRANTS]; STREAM_SLOTS],
    live: [bool; STREAM_SLOTS],
}

impl StreamPool {
    /// Empty pool.
    pub const fn new() -> Self {
        Self {
            buffers: [StreamBuffer::new(); STREAM_SLOTS],
            owners: [EntityId::CORE; STREAM_SLOTS],
            grants: [[Grant {
                live: false,
                holder: EntityId::CORE,
                cap_slot: 0,
                cap_generation: 0,
                rights: Rights::NONE,
            }; MAX_GRANTS]; STREAM_SLOTS],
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
                self.grants[slot] = [Grant {
                    live: false,
                    holder: EntityId::CORE,
                    cap_slot: 0,
                    cap_generation: 0,
                    rights: Rights::NONE,
                }; MAX_GRANTS];
                self.grants[slot][0] = Grant {
                    live: true,
                    holder: owner,
                    cap_slot: capability.slot,
                    cap_generation: capability.generation,
                    rights,
                };
                self.buffers[slot] = StreamBuffer::new();
                return Some(SignalHandle::new(capability, slot as u8));
            }
        }
        None
    }

    /// Grants a receiver read authority on an existing buffer.
    pub fn grant_read(
        &mut self,
        caps: &mut CapabilityTable,
        owner: EntityId,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        self.check(caps, owner, handle, Rights::WRITE).ok()?;
        let slot = handle.slot as usize;
        let rights = Rights::READ.union(Rights::MAP);
        let capability = caps.grant(receiver, rights)?;
        for grant in &mut self.grants[slot] {
            if !grant.live {
                *grant = Grant {
                    live: true,
                    holder: receiver,
                    cap_slot: capability.slot,
                    cap_generation: capability.generation,
                    rights,
                };
                return Some(SignalHandle::new(capability, handle.slot));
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
    pub fn read(
        &self,
        caps: &CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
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
        let matched = self.grants[slot].iter().any(|grant| {
            grant.live
                && grant.holder == holder
                && grant.cap_slot == handle.capability.slot
                && grant.cap_generation == handle.capability.generation
                && grant.rights.contains(needed)
        });
        if !matched {
            return Err(StreamError::Denied);
        }
        if needed.contains(Rights::WRITE) && self.owners[slot] != holder {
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
