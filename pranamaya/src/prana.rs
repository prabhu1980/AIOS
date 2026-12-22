//! Prāṇa: bounded admission, heartbeat liveness, and dispatch energy budgets.

use aios_contracts::EntityId;

/// Maximum entities Prāṇa will admit. Matches the L1 holder table.
pub const MAX_ADMITTED: usize = 12;
/// Default dispatch energy granted each epoch.
pub const DEFAULT_ENERGY: u32 = 8;
/// Guaranteed minimum energy so no admitted entity starves.
pub const MIN_ENERGY: u32 = 1;
/// Heartbeat timeout in deterministic ticks.
pub const HEARTBEAT_TIMEOUT: u64 = 4;

/// Admission or energy failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PranaError {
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
}

#[derive(Clone, Copy)]
struct VitalRecord {
    id: EntityId,
    energy_budget: u32,
    energy_remaining: u32,
    last_heartbeat: u64,
    live: bool,
}

/// Bounded vital intake table.
pub struct Prana {
    records: [Option<VitalRecord>; MAX_ADMITTED],
    epoch: u64,
    now: u64,
}

impl Prana {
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

    /// Current tick.
    pub const fn now(&self) -> u64 {
        self.now
    }

    /// Number of admitted entities.
    pub fn admitted_count(&self) -> usize {
        self.records
            .iter()
            .filter(|record| record.is_some())
            .count()
    }

    /// True when `entity` is admitted and live.
    pub fn is_live(&self, entity: EntityId) -> bool {
        self.find(entity).map(|record| record.live).unwrap_or(false)
    }

    /// Remaining energy for `entity` this epoch.
    pub fn energy_remaining(&self, entity: EntityId) -> Option<u32> {
        self.find(entity).map(|record| record.energy_remaining)
    }

    /// Admits `entity` with a bounded energy budget.
    pub fn admit(&mut self, entity: EntityId, energy_budget: u32) -> Result<(), PranaError> {
        if self.find(entity).is_some() {
            return Err(PranaError::Duplicate);
        }
        let Some(slot) = self.records.iter().position(Option::is_none) else {
            return Err(PranaError::Full);
        };
        let budget = if energy_budget < MIN_ENERGY {
            MIN_ENERGY
        } else {
            energy_budget
        };
        self.records[slot] = Some(VitalRecord {
            id: entity,
            energy_budget: budget,
            energy_remaining: budget,
            last_heartbeat: self.now,
            live: true,
        });
        Ok(())
    }

    /// Records a heartbeat at `tick`.
    pub fn heartbeat(&mut self, entity: EntityId, tick: u64) -> Result<(), PranaError> {
        self.now = tick;
        let Some(record) = self.find_mut(entity) else {
            return Err(PranaError::Unknown);
        };
        if !record.live {
            return Err(PranaError::Dead);
        }
        record.last_heartbeat = tick;
        Ok(())
    }

    /// Charges dispatch energy. A zero-energy entity cannot monopolize the epoch.
    pub fn charge(&mut self, entity: EntityId, cost: u32) -> Result<(), PranaError> {
        let Some(record) = self.find_mut(entity) else {
            return Err(PranaError::Unknown);
        };
        if !record.live {
            return Err(PranaError::Dead);
        }
        if record.energy_remaining < cost {
            return Err(PranaError::Starved);
        }
        record.energy_remaining -= cost;
        Ok(())
    }

    /// Advances time and marks entities whose heartbeats expired.
    pub fn probe(&mut self, tick: u64) -> [Option<EntityId>; MAX_ADMITTED] {
        self.now = tick;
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

    /// Drops `entity` from the vital table after Laya.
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

impl Default for Prana {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{Prana, PranaError, DEFAULT_ENERGY, HEARTBEAT_TIMEOUT, MAX_ADMITTED};
    use aios_contracts::EntityId;

    #[test]
    fn admission_is_bounded_and_rejects_duplicates() {
        let mut prana = Prana::new();
        for id in 0..MAX_ADMITTED as u64 {
            prana.admit(EntityId(id), DEFAULT_ENERGY).unwrap();
        }
        assert_eq!(
            prana.admit(EntityId(99), DEFAULT_ENERGY),
            Err(PranaError::Full)
        );
        assert_eq!(
            prana.admit(EntityId(0), DEFAULT_ENERGY),
            Err(PranaError::Duplicate)
        );
        assert_eq!(prana.admitted_count(), MAX_ADMITTED);
    }

    #[test]
    fn energy_budget_stops_monopoly_and_refill_prevents_starvation() {
        let mut prana = Prana::new();
        prana.admit(EntityId::SAMPLE, 2).unwrap();
        prana.admit(EntityId::CORE, 2).unwrap();
        prana.charge(EntityId::SAMPLE, 1).unwrap();
        prana.charge(EntityId::SAMPLE, 1).unwrap();
        assert_eq!(prana.charge(EntityId::SAMPLE, 1), Err(PranaError::Starved));
        prana.charge(EntityId::CORE, 1).unwrap();
        assert_eq!(prana.energy_remaining(EntityId::CORE), Some(1));
        prana.refill_epoch();
        assert_eq!(prana.energy_remaining(EntityId::SAMPLE), Some(2));
        prana.charge(EntityId::SAMPLE, 1).unwrap();
    }

    #[test]
    fn missed_heartbeat_marks_entity_dead() {
        let mut prana = Prana::new();
        prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        prana.heartbeat(EntityId::SAMPLE, 1).unwrap();
        let expired = prana.probe(1 + HEARTBEAT_TIMEOUT);
        assert!(expired.iter().all(Option::is_none));
        let expired = prana.probe(1 + HEARTBEAT_TIMEOUT + 1);
        assert_eq!(expired[0], Some(EntityId::SAMPLE));
        assert!(!prana.is_live(EntityId::SAMPLE));
        assert_eq!(prana.heartbeat(EntityId::SAMPLE, 10), Err(PranaError::Dead));
    }
}
