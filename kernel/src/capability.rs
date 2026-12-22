//! Kernel capability table.

use aios_contracts::{CapabilityHandle, EntityId, Rights};

const MAX_SLOTS: usize = 32;

#[derive(Clone, Copy)]
struct Slot {
    live: bool,
    generation: u32,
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
                owner: EntityId::CORE,
                rights: Rights::NONE,
            }; MAX_SLOTS],
        }
    }

    /// Grants a handle to `owner`.
    pub fn grant(&mut self, owner: EntityId, rights: Rights) -> Option<CapabilityHandle> {
        for (index, slot) in self.slots.iter_mut().enumerate() {
            if !slot.live {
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
            && slot.owner == holder
            && slot.generation == handle.generation
            && slot.rights.contains(needed)
            && handle.allows(needed)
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
}
