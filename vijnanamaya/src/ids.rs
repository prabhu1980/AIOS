//! Outer-sheath entity names. L1 stores only opaque `EntityId` values.

use aios_contracts::EntityId;

/// Serial transport entity.
pub const SERIAL: EntityId = EntityId(5);
/// Block transport entity.
pub const BLOCK: EntityId = EntityId(6);
/// Clock entity.
pub const CLOCK: EntityId = EntityId(7);
/// Entropy entity.
pub const ENTROPY: EntityId = EntityId(8);
/// Simulated VirtIO-class transport entity.
pub const VIRTIO: EntityId = EntityId(9);
/// Degraded fallback entity.
pub const FALLBACK: EntityId = EntityId(10);
