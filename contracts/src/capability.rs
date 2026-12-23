//! Capability handles. An entity may act only through a handle it holds.

/// Rights attached to a capability handle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rights(u8);

impl Rights {
    /// No rights.
    pub const NONE: Self = Self(0);
    /// May send on the named object.
    pub const SEND: Self = Self(1 << 0);
    /// May receive from the named object.
    pub const RECV: Self = Self(1 << 1);
    /// May read a stream buffer.
    pub const READ: Self = Self(1 << 2);
    /// May write a stream buffer.
    pub const WRITE: Self = Self(1 << 3);
    /// May map a stream buffer into an address space.
    pub const MAP: Self = Self(1 << 4);

    /// Combines two right sets.
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    /// Returns true when every bit in `needed` is present.
    pub const fn contains(self, needed: Self) -> bool {
        self.0 & needed.0 == needed.0
    }

    /// Raw bits.
    pub const fn bits(self) -> u8 {
        self.0
    }

    /// Reconstructs known right bits only.
    pub const fn from_bits(bits: u8) -> Self {
        let known = Self::SEND.0 | Self::RECV.0 | Self::READ.0 | Self::WRITE.0 | Self::MAP.0;
        Self(bits & known)
    }
}

/// Unforgeable-in-practice handle: slot, generation, and rights.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CapabilityHandle {
    /// Slot in the holder capability table.
    pub slot: u32,
    /// Generation that must match the live slot. Zero is reserved for retired slots.
    pub generation: u64,
    /// Rights granted to the holder.
    pub rights: Rights,
}

impl CapabilityHandle {
    /// Builds a handle.
    pub const fn new(slot: u32, generation: u64, rights: Rights) -> Self {
        Self {
            slot,
            generation,
            rights,
        }
    }

    /// Returns true when the handle carries `needed` rights.
    pub const fn allows(self, needed: Rights) -> bool {
        self.rights.contains(needed)
    }
}

#[cfg(test)]
mod tests {
    use super::{CapabilityHandle, Rights};

    #[test]
    fn rights_union_and_contains() {
        let rights = Rights::SEND.union(Rights::RECV);
        assert!(rights.contains(Rights::SEND));
        assert!(rights.contains(Rights::RECV));
        assert!(!rights.contains(Rights::MAP));
    }

    #[test]
    fn handle_checks_rights() {
        let handle = CapabilityHandle::new(3, 1, Rights::READ.union(Rights::MAP));
        assert!(handle.allows(Rights::READ));
        assert!(!handle.allows(Rights::WRITE));
    }
}
