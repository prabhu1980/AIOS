//! Stable entity identity.

/// Identifier for a kernel or runtime entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct EntityId(pub u64);

impl EntityId {
    /// Reserved identity for the Ānandamaya core.
    pub const CORE: Self = Self(0);
    /// Cycle 1 sample entity.
    pub const SAMPLE: Self = Self(1);
    /// Cycle 1 supervisor.
    pub const SUPERVISOR: Self = Self(2);
    /// Cycle 1 text console.
    pub const CONSOLE: Self = Self(3);
    /// Cycle 1 audit observer. Used to prove unrelated stream denial.
    pub const AUDIT: Self = Self(4);
    /// Cycle 2 serial transport entity.
    pub const SERIAL: Self = Self(5);
    /// Cycle 2 block transport entity.
    pub const BLOCK: Self = Self(6);
    /// Cycle 2 clock entity.
    pub const CLOCK: Self = Self(7);
    /// Cycle 2 entropy entity.
    pub const ENTROPY: Self = Self(8);
    /// Cycle 2 VirtIO-class transport entity.
    pub const VIRTIO: Self = Self(9);
    /// Cycle 2 degraded fallback entity.
    pub const FALLBACK: Self = Self(10);

    /// Returns the raw numeric identity.
    pub const fn raw(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::EntityId;

    #[test]
    fn reserved_ids_are_distinct() {
        assert_ne!(EntityId::CORE, EntityId::SAMPLE);
        assert_ne!(EntityId::SAMPLE, EntityId::SUPERVISOR);
        assert_eq!(EntityId::CORE.raw(), 0);
    }
}
