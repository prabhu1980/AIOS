//! Kernel capability table.

#![forbid(unsafe_code)]

use aios_contracts::{CapabilityHandle, EntityId, Rights};

const MAX_SLOTS: usize = 64;
const VACANT: EntityId = EntityId(u64::MAX);

#[derive(Clone, Copy)]
struct Slot {
    live: bool,
    generation: u64,
    owner: EntityId,
    rights: Rights,
}

/// Fixed capability table. No heap.
pub struct CapabilityTable {
    slots: [Slot; MAX_SLOTS],
}

impl CapabilityTable {
    /// Empty table.
    pub const fn new() -> Self {
        Self {
            slots: [Slot {
                live: false,
                generation: 1,
                owner: VACANT,
                rights: Rights::NONE,
            }; MAX_SLOTS],
        }
    }

    /// Grants a handle to `owner`. Skips permanently retired slots (`generation == 0`).
    pub fn grant(&mut self, owner: EntityId, rights: Rights) -> Option<CapabilityHandle> {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !slot.live && slot.generation != 0 {
                slot.live = true;
                slot.owner = owner;
                slot.rights = rights;
                return Some(CapabilityHandle::new(index as u32, slot.generation, rights));
            }
        }
        None
    }

    /// Number of live capability slots.
    pub fn live_count(&self) -> usize {
        self.slots.iter().filter(|slot| slot.live).count()
    }

    /// Checks that `holder` owns a live handle with `needed` rights.
    pub fn check(&self, holder: EntityId, handle: CapabilityHandle, needed: Rights) -> bool {
        let Some(slot) = self.slots.get(handle.slot as usize) else {
            return false;
        };
        slot.live
            && slot.generation != 0
            && slot.owner == holder
            && slot.generation == handle.generation
            && slot.rights.contains(needed)
            && handle.allows(needed)
    }

    /// Revokes one live handle owned by `holder` and bumps the slot generation.
    pub fn revoke(&mut self, holder: EntityId, handle: CapabilityHandle) -> bool {
        let Some(slot) = self.slots.get_mut(handle.slot as usize) else {
            return false;
        };
        if !slot.live
            || slot.generation == 0
            || slot.owner != holder
            || slot.generation != handle.generation
        {
            return false;
        }
        Self::reclaim(slot);
        true
    }

    /// Revokes every live handle owned by `owner`.
    pub fn revoke_owned_by(&mut self, owner: EntityId) {
        self.revoke_owned_by_except(owner, u32::MAX, 0);
    }

    /// Revokes every live handle owned by `owner` except one kept slot/generation.
    pub fn revoke_owned_by_except(
        &mut self,
        owner: EntityId,
        keep_slot: u32,
        keep_generation: u64,
    ) {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if slot.live
                && slot.owner == owner
                && !(index as u32 == keep_slot && slot.generation == keep_generation)
            {
                Self::reclaim(slot);
            }
        }
    }

    /// Revokes a live slot by index, used when a stream grant is torn down.
    pub fn revoke_slot(&mut self, slot_index: u32, generation: u64) {
        let Some(slot) = self.slots.get_mut(slot_index as usize) else {
            return;
        };
        if slot.live && slot.generation != 0 && slot.generation == generation {
            Self::reclaim(slot);
        }
    }

    fn reclaim(slot: &mut Slot) {
        slot.live = false;
        slot.owner = VACANT;
        slot.rights = Rights::NONE;
        slot.generation = if slot.generation == 0 || slot.generation == u64::MAX {
            0
        } else {
            slot.generation + 1
        };
    }
}

impl Default for CapabilityTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::CapabilityTable;
    use aios_contracts::{EntityId, Rights};

    #[test]
    fn grant_and_check() {
        let mut table = CapabilityTable::new();
        let handle = table
            .grant(EntityId::SAMPLE, Rights::SEND.union(Rights::RECV))
            .unwrap();
        assert!(table.check(EntityId::SAMPLE, handle, Rights::SEND));
        assert!(!table.check(EntityId::CORE, handle, Rights::SEND));
        assert!(!table.check(EntityId::SAMPLE, handle, Rights::MAP));
    }

    #[test]
    fn revoke_bumps_generation_and_rejects_stale_handle() {
        let mut table = CapabilityTable::new();
        let owner = EntityId(42);
        let first = table.grant(owner, Rights::SEND).unwrap();
        assert!(table.revoke(owner, first));
        assert!(!table.check(owner, first, Rights::SEND));
        let second = table.grant(owner, Rights::SEND).unwrap();
        assert_eq!(second.slot, first.slot);
        assert_ne!(second.generation, first.generation);
        assert!(!table.check(owner, first, Rights::SEND));
        assert!(table.check(owner, second, Rights::SEND));
    }
}
