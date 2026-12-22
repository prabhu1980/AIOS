//! Sealed caller identity minted by L1. Outer layers cannot invent a live seal.

use crate::entity::EntityId;

/// Sealed caller token. Fields stay private so a holder cannot rewrite identity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallerContext {
    entity: EntityId,
    seal: u64,
}

impl CallerContext {
    /// Entity bound to this token.
    pub const fn entity(self) -> EntityId {
        self.entity
    }

    /// Kernel-only mint. Outer sheaths must receive tokens from L1.
    pub const fn kernel_mint(entity: EntityId, seal: u64) -> Self {
        Self { entity, seal }
    }

    /// Seal bits checked by L1.
    pub const fn seal(self) -> u64 {
        self.seal
    }
}
