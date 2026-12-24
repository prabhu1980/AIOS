//! Kernel-minted caller identity. Entities cannot forge this token.

#![forbid(unsafe_code)]

use core::fmt;

use aios_contracts::EntityId;

/// Sealed caller token. Only the kernel can mint a live context.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CallerContext {
    entity: EntityId,
    seal: u64,
    slot: usize,
}

impl CallerContext {
    /// Entity bound to this token.
    pub const fn entity(self) -> EntityId {
        self.entity
    }

    pub(crate) const fn mint(entity: EntityId, seal: u64, slot: usize) -> Self {
        Self { entity, seal, slot }
    }

    pub(crate) const fn slot(self) -> usize {
        self.slot
    }

    pub(crate) const fn seal(self) -> u64 {
        self.seal
    }
}

impl fmt::Debug for CallerContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CallerContext")
            .field("entity", &self.entity)
            .field("seal", &"<redacted>")
            .finish()
    }
}
