//! Kernel-minted caller identity. Entities cannot forge this token.

#![forbid(unsafe_code)]

use aios_contracts::EntityId;

/// Sealed caller token. Only the kernel can mint a live context.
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

    pub(crate) const fn mint(entity: EntityId, seal: u64) -> Self {
        Self { entity, seal }
    }

    pub(crate) const fn seal(self) -> u64 {
        self.seal
    }
}
