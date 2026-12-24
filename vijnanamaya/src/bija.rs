//! A/B boot slot ledger and rollback verdicts. Policy lives in Vijñānamaya.

use aios_contracts::{BootSlot, SlotHealth};

/// Deterministic A/B rollback verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RollbackVerdict {
    /// Active slot remains healthy.
    Keep(BootSlot),
    /// Switch to the named healthy slot.
    Rollback(BootSlot),
    /// This slot needs an independent health probe before selecting an image.
    Probe(BootSlot),
    /// Neither slot can serve.
    Exhausted,
}

/// In-memory A/B slot ledger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BootSlotLedger {
    active: BootSlot,
    health_a: SlotHealth,
    health_b: SlotHealth,
    rollback_armed: bool,
}

impl BootSlotLedger {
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

    /// Records a trusted health verdict for `slot`.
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

    /// Judges the actual active slot against its peer.
    pub fn verdict(self) -> RollbackVerdict {
        let active_health = self.health(self.active);
        let other = self.active.other();
        let other_health = self.health(other);
        match (active_health, other_health) {
            (SlotHealth::Healthy, _) => RollbackVerdict::Keep(self.active),
            (SlotHealth::Unhealthy, SlotHealth::Healthy) => RollbackVerdict::Rollback(other),
            (SlotHealth::Unknown, _) => RollbackVerdict::Probe(self.active),
            (SlotHealth::Unhealthy, SlotHealth::Unknown) => RollbackVerdict::Probe(other),
            (SlotHealth::Unhealthy, SlotHealth::Unhealthy) => RollbackVerdict::Exhausted,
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

impl Default for BootSlotLedger {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{BootSlotLedger, RollbackVerdict};
    use aios_contracts::{BootSlot, SlotHealth};

    #[test]
    fn unhealthy_active_slot_rolls_back_to_healthy_peer() {
        let mut slots = BootSlotLedger::new();
        slots.record(BootSlot::A, SlotHealth::Unhealthy);
        slots.record(BootSlot::B, SlotHealth::Healthy);
        assert_eq!(slots.verdict(), RollbackVerdict::Rollback(BootSlot::B));
        assert!(slots.trigger_rollback(BootSlot::B));
        assert_eq!(slots.active(), BootSlot::B);
    }

    #[test]
    fn unknown_peer_does_not_invent_health() {
        let mut slots = BootSlotLedger::new();
        slots.record(BootSlot::A, SlotHealth::Unhealthy);
        assert_eq!(slots.verdict(), RollbackVerdict::Probe(BootSlot::B));
        assert!(!slots.trigger_rollback(BootSlot::B));
    }

    #[test]
    fn all_eighteen_active_and_peer_health_pairs() {
        use SlotHealth::{Healthy, Unhealthy, Unknown};
        for active in [BootSlot::A, BootSlot::B] {
            let peer = active.other();
            for (current, other, expected) in [
                (Healthy, Healthy, RollbackVerdict::Keep(active)),
                (Healthy, Unhealthy, RollbackVerdict::Keep(active)),
                (Healthy, Unknown, RollbackVerdict::Keep(active)),
                (Unknown, Healthy, RollbackVerdict::Probe(active)),
                (Unknown, Unhealthy, RollbackVerdict::Probe(active)),
                (Unknown, Unknown, RollbackVerdict::Probe(active)),
                (Unhealthy, Healthy, RollbackVerdict::Rollback(peer)),
                (Unhealthy, Unknown, RollbackVerdict::Probe(peer)),
                (Unhealthy, Unhealthy, RollbackVerdict::Exhausted),
            ] {
                let mut slots = BootSlotLedger {
                    active,
                    ..BootSlotLedger::new()
                };
                slots.record(active, current);
                slots.record(peer, other);
                assert_eq!(slots.verdict(), expected);
                assert!(!slots.rollback_armed());
            }
        }
    }

    #[test]
    fn rollback_judges_the_actual_active_slot() {
        let mut slots = BootSlotLedger::new();
        slots.record(BootSlot::A, SlotHealth::Healthy);
        slots.record(BootSlot::B, SlotHealth::Healthy);
        assert!(slots.trigger_rollback(BootSlot::B));
        slots.record(BootSlot::B, SlotHealth::Unhealthy);
        slots.record(BootSlot::A, SlotHealth::Healthy);
        assert_eq!(slots.verdict(), RollbackVerdict::Rollback(BootSlot::A));
    }
}
