//! A/B boot slot contract. Rollback names a slot; it does not load firmware.

/// Named boot slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BootSlot {
    /// Default Cycle image at `EFI/BOOT`.
    A = 0,
    /// Reserved rollback image at `EFI/AIOS/BOOTB.EFI`.
    B = 1,
}

impl BootSlot {
    /// The other slot.
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    /// English name used by the serial console.
    pub const fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }

    /// Converts a raw recipe byte.
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::A),
            1 => Some(Self::B),
            _ => None,
        }
    }
}

/// Health verdict for one boot slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotHealth {
    /// Slot image verified healthy.
    Healthy,
    /// Slot image failed verification.
    Unhealthy,
    /// Slot has not been judged.
    Unknown,
}

/// Deterministic A/B rollback verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackVerdict {
    /// Active slot remains healthy.
    Keep(BootSlot),
    /// Switch to the named healthy slot.
    Rollback(BootSlot),
    /// Neither slot can serve. Udāna must enter Śānta.
    Exhausted,
}

/// In-memory A/B slot ledger. Firmware chain-load stays in the boot stub.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootSlotContract {
    active: BootSlot,
    health_a: SlotHealth,
    health_b: SlotHealth,
    rollback_armed: bool,
}

impl BootSlotContract {
    /// Slot A active, both slots unjudged.
    pub const fn new() -> Self {
        Self {
            active: BootSlot::A,
            health_a: SlotHealth::Unknown,
            health_b: SlotHealth::Unknown,
            rollback_armed: false,
        }
    }

    /// Active slot.
    pub const fn active(self) -> BootSlot {
        self.active
    }

    /// True after a rollback trigger has been recorded.
    pub const fn rollback_armed(self) -> bool {
        self.rollback_armed
    }

    /// Records a health verdict for `slot`.
    pub fn record(&mut self, slot: BootSlot, health: SlotHealth) {
        match slot {
            BootSlot::A => self.health_a = health,
            BootSlot::B => self.health_b = health,
        }
    }

    /// Health of `slot`.
    pub const fn health(self, slot: BootSlot) -> SlotHealth {
        match slot {
            BootSlot::A => self.health_a,
            BootSlot::B => self.health_b,
        }
    }

    /// Judges the active slot against the reserved slot.
    pub fn verdict(self) -> RollbackVerdict {
        let active_health = self.health(self.active);
        let other = self.active.other();
        let other_health = self.health(other);
        match (active_health, other_health) {
            (SlotHealth::Healthy, _) => RollbackVerdict::Keep(self.active),
            (SlotHealth::Unhealthy, SlotHealth::Healthy) => RollbackVerdict::Rollback(other),
            (SlotHealth::Unknown, SlotHealth::Healthy) => RollbackVerdict::Keep(self.active),
            _ => RollbackVerdict::Exhausted,
        }
    }

    /// Arms rollback onto `slot` when that slot is healthy.
    pub fn trigger_rollback(&mut self, slot: BootSlot) -> bool {
        if self.health(slot) != SlotHealth::Healthy {
            return false;
        }
        self.active = slot;
        self.rollback_armed = true;
        true
    }
}

impl Default for BootSlotContract {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{BootSlot, BootSlotContract, RollbackVerdict, SlotHealth};

    #[test]
    fn unhealthy_active_slot_rolls_back_to_healthy_peer() {
        let mut slots = BootSlotContract::new();
        slots.record(BootSlot::A, SlotHealth::Unhealthy);
        slots.record(BootSlot::B, SlotHealth::Healthy);
        assert_eq!(slots.verdict(), RollbackVerdict::Rollback(BootSlot::B));
        assert!(slots.trigger_rollback(BootSlot::B));
        assert_eq!(slots.active(), BootSlot::B);
        assert!(slots.rollback_armed());
    }

    #[test]
    fn both_unhealthy_slots_exhaust_recovery() {
        let mut slots = BootSlotContract::new();
        slots.record(BootSlot::A, SlotHealth::Unhealthy);
        slots.record(BootSlot::B, SlotHealth::Unhealthy);
        assert_eq!(slots.verdict(), RollbackVerdict::Exhausted);
        assert!(!slots.trigger_rollback(BootSlot::B));
    }
}
