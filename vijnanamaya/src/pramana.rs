//! Pramāṇa and Ojas: bounded admission, validated heartbeats, NonZero energy.

use core::num::NonZeroU32;

use aios_contracts::EntityId;

/// Maximum entities Pramāṇa will admit. Matches the L1 holder table.
pub const MAX_ADMITTED: usize = 12;
/// Default dispatch energy granted each epoch.
pub const DEFAULT_ENERGY: u32 = 8;
/// Guaranteed minimum energy so no admitted entity starves.
pub const MIN_ENERGY: u32 = 1;
/// Hard ceiling on per-epoch energy (Kalā) so no single entity can monopolize the womb.
pub const MAX_ENERGY: u32 = 64;
/// Heartbeat timeout in deterministic ticks.
pub const HEARTBEAT_TIMEOUT: u64 = 4;

/// Admission or energy failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PramanaError {
    /// Admission table is full.
    Full,
    /// Entity is already admitted.
    Duplicate,
    /// Entity is not admitted.
    Unknown,
    /// Dispatch energy is exhausted for this epoch.
    Starved,
    /// Heartbeat arrived for a dead or unknown entity.
    Dead,
    /// Heartbeat tick is in the future or older than the last accepted beat.
    InvalidTick,
    /// Clock moved backwards.
    ClockRegression,
    /// Entity is quarantined.
    Quarantined,
    /// Quarantine or containment failed.
    ContainmentFailed,
    /// Entity is temporarily shuttered by Saṁvara after a glitch/storm burst.
    Shuttered,
}

#[derive(Clone, Copy)]
struct VitalRecord {
    id: EntityId,
    energy_budget: u32,
    energy_remaining: u32,
    last_heartbeat: u64,
    live: bool,
}

/// Bounded vital intake table and Ojas energy accounts.
pub struct Pramana {
    records: [Option<VitalRecord>; MAX_ADMITTED],
    epoch: u64,
    now: u64,
}

impl Pramana {
    /// Empty vital table.
    pub const fn new() -> Self {
        Self {
            records: [None; MAX_ADMITTED],
            epoch: 0,
            now: 0,
        }
    }

    /// Current epoch.
    pub const fn epoch(&self) -> u64 {
        self.epoch
    }

    /// Current trusted tick.
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Advances the trusted clock. A regression mutates nothing.
    pub fn advance_clock(&mut self, tick: u64) -> Result<(), PramanaError> {
        // The same clock edge can be observed by several peers and the
        // service cycle. It cannot start another epoch.
        if tick == self.now {
            return Ok(());
        }
        if tick < self.now {
            return Err(PramanaError::ClockRegression);
        }
        // Replenish once across any number of missed epochs. Even an IPC-only
        // entity or a queue of entirely deferred jobs must make progress.
        let beats = u64::from(crate::pratibha::VISHRANTI_STRETCH_CADENCE);
        if tick / beats != self.now / beats {
            self.refill_epoch();
        }
        self.now = tick;
        Ok(())
    }

    /// Number of admitted entities.
    pub fn admitted_count(&self) -> usize {
        self.records
            .iter()
            .filter(|record| record.is_some())
            .count()
    }

    /// True when `entity` is admitted.
    pub fn is_admitted(&self, entity: EntityId) -> bool {
        self.find(entity).is_some()
    }

    /// True when `entity` is admitted and live.
    pub fn is_live(&self, entity: EntityId) -> bool {
        self.find(entity).map(|record| record.live).unwrap_or(false)
    }

    /// Remaining Ojas for `entity` this epoch.
    pub fn energy_remaining(&self, entity: EntityId) -> Option<u32> {
        self.find(entity).map(|record| record.energy_remaining)
    }

    /// Epoch energy budget for `entity`.
    pub fn energy_budget(&self, entity: EntityId) -> Option<u32> {
        self.find(entity).map(|record| record.energy_budget)
    }

    /// Admits `entity` with a bounded energy budget.
    pub fn admit(&mut self, entity: EntityId, energy_budget: u32) -> Result<(), PramanaError> {
        if self.find(entity).is_some() {
            return Err(PramanaError::Duplicate);
        }
        let Some(slot) = self.records.iter().position(Option::is_none) else {
            return Err(PramanaError::Full);
        };
        let budget = energy_budget.clamp(MIN_ENERGY, MAX_ENERGY);
        self.records[slot] = Some(VitalRecord {
            id: entity,
            energy_budget: budget,
            energy_remaining: budget,
            last_heartbeat: self.now,
            live: true,
        });
        Ok(())
    }

    /// Records a heartbeat. Invalid ticks mutate nothing, including the clock.
    pub fn heartbeat(&mut self, entity: EntityId, tick: u64) -> Result<(), PramanaError> {
        let now = self.now;
        let Some(record) = self.find_mut(entity) else {
            return Err(PramanaError::Unknown);
        };
        if !record.live {
            return Err(PramanaError::Dead);
        }
        if tick < record.last_heartbeat || tick > now {
            return Err(PramanaError::InvalidTick);
        }
        record.last_heartbeat = tick;
        Ok(())
    }

    /// Charges a validated NonZero Ojas cost.
    pub fn charge(&mut self, entity: EntityId, cost: NonZeroU32) -> Result<(), PramanaError> {
        let Some(record) = self.find_mut(entity) else {
            return Err(PramanaError::Unknown);
        };
        if !record.live {
            return Err(PramanaError::Dead);
        }
        let cost = cost.get();
        if record.energy_remaining < cost {
            return Err(PramanaError::Starved);
        }
        record.energy_remaining -= cost;
        Ok(())
    }

    /// Refunds energy when a guarded L1 action is rejected, preserving Ojas conservation.
    pub fn refund(&mut self, entity: EntityId, cost: NonZeroU32) {
        if let Some(record) = self.find_mut(entity) {
            record.energy_remaining = record
                .energy_remaining
                .saturating_add(cost.get())
                .min(record.energy_budget);
        }
    }

    /// Marks entities whose heartbeats expired at the current trusted tick.
    pub fn probe(&mut self) -> [Option<EntityId>; MAX_ADMITTED] {
        let tick = self.now;
        let mut expired = [None; MAX_ADMITTED];
        let mut count = 0usize;
        for record in self.records.iter_mut().flatten() {
            if record.live && tick.saturating_sub(record.last_heartbeat) > HEARTBEAT_TIMEOUT {
                record.live = false;
                expired[count] = Some(record.id);
                count += 1;
            }
        }
        expired
    }

    /// Starts a new epoch and restores every live entity's energy budget.
    pub fn refill_epoch(&mut self) {
        self.epoch = self.epoch.saturating_add(1);
        for record in self.records.iter_mut().flatten() {
            if record.live {
                record.energy_remaining = record.energy_budget;
            }
        }
    }

    /// Visits every live admitted entity with `(id, energy_remaining, energy_budget, last_heartbeat)`.
    pub fn scan_live(&self, mut visit: impl FnMut(EntityId, u32, u32, u64)) {
        for record in self.records.iter().flatten() {
            if record.live {
                visit(
                    record.id,
                    record.energy_remaining,
                    record.energy_budget,
                    record.last_heartbeat,
                );
            }
        }
    }

    /// Drops `entity` from the vital table. Missing entities are a no-op.
    pub fn release(&mut self, entity: EntityId) -> bool {
        if let Some(index) = self
            .records
            .iter()
            .position(|record| record.map(|item| item.id) == Some(entity))
        {
            self.records[index] = None;
            true
        } else {
            false
        }
    }

    fn find(&self, entity: EntityId) -> Option<VitalRecord> {
        self.records
            .iter()
            .flatten()
            .copied()
            .find(|record| record.id == entity)
    }

    fn find_mut(&mut self, entity: EntityId) -> Option<&mut VitalRecord> {
        self.records
            .iter_mut()
            .flatten()
            .find(|record| record.id == entity)
    }
}

impl Default for Pramana {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{Pramana, PramanaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
    use aios_contracts::EntityId;
    use core::num::NonZeroU32;

    fn cost(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).unwrap()
    }

    #[test]
    fn admission_is_bounded_and_rejects_duplicates() {
        let mut pramana = Pramana::new();
        for id in 0..MAX_ADMITTED as u64 {
            pramana.admit(EntityId(id), DEFAULT_ENERGY).unwrap();
        }
        assert_eq!(
            pramana.admit(EntityId(99), DEFAULT_ENERGY),
            Err(PramanaError::Full)
        );
        assert_eq!(
            pramana.admit(EntityId(0), DEFAULT_ENERGY),
            Err(PramanaError::Duplicate)
        );
    }

    #[test]
    fn repeated_edge_updates_only_the_named_record_and_never_refills_twice() {
        let mut p = Pramana::new();
        for i in 0..MAX_ADMITTED as u64 {
            p.admit(EntityId(i), 2).unwrap();
        }
        let last = EntityId(MAX_ADMITTED as u64 - 1);
        let tick = u64::from(crate::pratibha::VISHRANTI_STRETCH_CADENCE);
        p.advance_clock(tick).unwrap();
        p.charge(last, cost(1)).unwrap();
        for _ in 0..3 {
            p.advance_clock(tick).unwrap();
            p.heartbeat(last, tick).unwrap();
        }
        assert_eq!(p.energy_remaining(last), Some(1));
        assert_eq!(p.probe().iter().flatten().count(), MAX_ADMITTED - 1);
        assert!(p.is_live(last));
        assert_eq!(p.heartbeat(EntityId(0), tick), Err(PramanaError::Dead));
        assert!(p.release(last));
        assert_eq!(p.heartbeat(last, tick), Err(PramanaError::Unknown));
    }

    #[test]
    fn invalid_heartbeat_does_not_advance_clock_or_mutate() {
        let mut pramana = Pramana::new();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        pramana.advance_clock(4).unwrap();
        pramana.heartbeat(EntityId::SAMPLE, 4).unwrap();
        assert_eq!(
            pramana.heartbeat(EntityId::SAMPLE, 3),
            Err(PramanaError::InvalidTick)
        );
        assert_eq!(
            pramana.heartbeat(EntityId::SAMPLE, 9),
            Err(PramanaError::InvalidTick)
        );
        assert_eq!(
            pramana.heartbeat(EntityId::CORE, 4),
            Err(PramanaError::Unknown)
        );
        assert_eq!(pramana.now(), 4);
        assert_eq!(pramana.advance_clock(3), Err(PramanaError::ClockRegression));
        assert_eq!(pramana.now(), 4);
    }

    #[test]
    fn energy_budget_stops_monopoly_and_refill_prevents_starvation() {
        let mut pramana = Pramana::new();
        pramana.admit(EntityId::SAMPLE, 2).unwrap();
        pramana.admit(EntityId::CORE, 2).unwrap();
        pramana.charge(EntityId::SAMPLE, cost(1)).unwrap();
        pramana.charge(EntityId::SAMPLE, cost(1)).unwrap();
        assert_eq!(
            pramana.charge(EntityId::SAMPLE, cost(1)),
            Err(PramanaError::Starved)
        );
        pramana.charge(EntityId::CORE, cost(1)).unwrap();
        pramana.refill_epoch();
        pramana.charge(EntityId::SAMPLE, cost(1)).unwrap();
    }

    #[test]
    fn missed_heartbeat_marks_entity_dead() {
        let mut pramana = Pramana::new();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        pramana.advance_clock(1).unwrap();
        pramana.heartbeat(EntityId::SAMPLE, 1).unwrap();
        pramana.advance_clock(1 + HEARTBEAT_TIMEOUT).unwrap();
        assert!(pramana.probe().iter().all(Option::is_none));
        pramana.advance_clock(1 + HEARTBEAT_TIMEOUT + 1).unwrap();
        assert_eq!(pramana.probe()[0], Some(EntityId::SAMPLE));
        assert!(!pramana.is_live(EntityId::SAMPLE));
    }

    #[test]
    fn energy_budget_clamped_to_max_and_refund_conserves() {
        let mut pramana = Pramana::new();
        pramana.admit(EntityId::SAMPLE, u32::MAX).unwrap();
        assert_eq!(
            pramana.energy_budget(EntityId::SAMPLE),
            Some(super::MAX_ENERGY)
        );
        pramana.charge(EntityId::SAMPLE, cost(4)).unwrap();
        assert_eq!(
            pramana.energy_remaining(EntityId::SAMPLE),
            Some(super::MAX_ENERGY - 4)
        );
        pramana.refund(EntityId::SAMPLE, cost(10));
        assert_eq!(
            pramana.energy_remaining(EntityId::SAMPLE),
            Some(super::MAX_ENERGY)
        );
    }
}
