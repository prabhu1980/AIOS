//! Kernel pool of capability-scoped stream buffers.

#![forbid(unsafe_code)]

use aios_contracts::{
    CapabilityHandle, EntityId, Rights, SignalHandle, StreamBuffer, StreamError, STREAM_CAPACITY,
    STREAM_SLOTS,
};

use crate::capability::CapabilityTable;

const MAX_GRANTS: usize = 4;
const VACANT: EntityId = EntityId(u64::MAX);

#[derive(Clone, Copy)]
struct Grant {
    live: bool,
    holder: EntityId,
    cap_slot: u32,
    cap_generation: u64,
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
            owners: [VACANT; STREAM_SLOTS],
            grants: [[Grant {
                live: false,
                holder: VACANT,
                cap_slot: 0,
                cap_generation: 0,
                rights: Rights::NONE,
            }; MAX_GRANTS]; STREAM_SLOTS],
            live: [false; STREAM_SLOTS],
        }
    }

    /// Number of live stream slots.
    pub fn live_count(&self) -> usize {
        self.live.iter().filter(|live| **live).count()
    }

    /// Allocates a stream and grants a handle to `owner`.
    /// Skips permanently retired slots whose generation counter is exhausted.
    pub fn allocate(
        &mut self,
        caps: &mut CapabilityTable,
        owner: EntityId,
    ) -> Option<SignalHandle> {
        for slot in 0..STREAM_SLOTS {
            if !self.live[slot] && !self.buffers[slot].is_retired() {
                let rights = Rights::READ.union(Rights::WRITE).union(Rights::MAP);
                let capability = caps.grant(owner, rights)?;
                self.live[slot] = true;
                self.owners[slot] = owner;
                self.grants[slot] = [Grant {
                    live: false,
                    holder: VACANT,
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
                return Some(SignalHandle::new(
                    capability,
                    slot as u8,
                    self.buffers[slot].generation(),
                ));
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
        // Idempotent: reuse an existing live read grant for this receiver instead
        // of consuming extra grant and capability slots.
        if let Some(existing) = self.grants[slot].iter().find(|grant| {
            grant.live
                && grant.holder == receiver
                && grant.rights == Rights::READ.union(Rights::MAP)
        }) {
            return Some(SignalHandle::new(
                CapabilityHandle::new(existing.cap_slot, existing.cap_generation, existing.rights),
                handle.slot,
                self.buffers[slot].generation(),
            ));
        }
        let free = self.grants[slot].iter().position(|grant| !grant.live)?;
        let rights = Rights::READ.union(Rights::MAP);
        let capability = caps.grant(receiver, rights)?;
        self.grants[slot][free] = Grant {
            live: true,
            holder: receiver,
            cap_slot: capability.slot,
            cap_generation: capability.generation,
            rights,
        };
        Some(SignalHandle::new(
            capability,
            handle.slot,
            self.buffers[slot].generation(),
        ))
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

    /// Writes bytes directly in-place through a checked handle (zero memcpy).
    pub fn with_mut<R>(
        &mut self,
        caps: &CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
        f: impl FnOnce(&mut [u8; STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        self.check(caps, holder, handle, Rights::WRITE)?;
        self.buffers[handle.slot as usize].with_mut(handle, f)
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

    /// Releases a stream owned by `holder` and revokes every grant on that buffer.
    pub fn release(
        &mut self,
        caps: &mut CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
    ) -> Result<(), StreamError> {
        self.check(caps, holder, handle, Rights::WRITE)?;
        self.reclaim_slot(caps, handle.slot as usize);
        Ok(())
    }

    /// Releases every stream owned by `owner` and drops grants held by `owner`.
    pub fn release_owned_by(&mut self, caps: &mut CapabilityTable, owner: EntityId) {
        for slot in 0..STREAM_SLOTS {
            if self.live[slot] && self.owners[slot] == owner {
                self.reclaim_slot(caps, slot);
            }
        }
        for slot in 0..STREAM_SLOTS {
            if !self.live[slot] {
                continue;
            }
            for grant in &mut self.grants[slot] {
                if grant.live && grant.holder == owner {
                    caps.revoke_slot(grant.cap_slot, grant.cap_generation);
                    grant.live = false;
                    grant.holder = VACANT;
                    grant.rights = Rights::NONE;
                }
            }
        }
    }

    /// Drops every grant bound to a revoked capability slot.
    pub fn drop_capability(&mut self, caps: &mut CapabilityTable, slot: u32, generation: u64) {
        for stream in 0..STREAM_SLOTS {
            if !self.live[stream] {
                continue;
            }
            let owner_grant = self.grants[stream][0];
            if owner_grant.live
                && owner_grant.cap_slot == slot
                && owner_grant.cap_generation == generation
            {
                self.reclaim_slot(caps, stream);
                return;
            }
            for grant in &mut self.grants[stream] {
                if grant.live && grant.cap_slot == slot && grant.cap_generation == generation {
                    grant.live = false;
                    grant.holder = VACANT;
                    grant.rights = Rights::NONE;
                }
            }
        }
    }

    /// Drops the grant that matches `handle` without releasing the whole buffer.
    pub fn revoke_grant(
        &mut self,
        caps: &mut CapabilityTable,
        holder: EntityId,
        handle: SignalHandle,
    ) -> bool {
        let slot = handle.slot as usize;
        if slot >= STREAM_SLOTS || !self.live[slot] {
            return false;
        }
        if handle.generation != self.buffers[slot].generation() {
            return false;
        }
        if self.owners[slot] == holder {
            self.reclaim_slot(caps, slot);
            return true;
        }
        for grant in &mut self.grants[slot] {
            if grant.live
                && grant.holder == holder
                && grant.cap_slot == handle.capability.slot
                && grant.cap_generation == handle.capability.generation
            {
                caps.revoke_slot(grant.cap_slot, grant.cap_generation);
                grant.live = false;
                grant.holder = VACANT;
                grant.rights = Rights::NONE;
                return true;
            }
        }
        false
    }

    fn reclaim_slot(&mut self, caps: &mut CapabilityTable, slot: usize) {
        for grant in &mut self.grants[slot] {
            if grant.live {
                caps.revoke_slot(grant.cap_slot, grant.cap_generation);
                grant.live = false;
                grant.holder = VACANT;
                grant.rights = Rights::NONE;
            }
        }
        self.live[slot] = false;
        self.owners[slot] = VACANT;
        self.buffers[slot].reclaim();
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
        if handle.generation != self.buffers[slot].generation() {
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
