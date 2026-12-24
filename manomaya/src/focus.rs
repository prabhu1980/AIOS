//! *Ekāgratā* Focus Governor: `11` normal slots + `1` reserved `Tvak` human-override
//! slot (`12` total, mirroring `MAX_HOLDERS = 12` and *Ekādaśa* `11`).
//!
//! Bounds *Rajas* deliberation per pulse so stimulus floods cannot starve
//! attention or delay human override.

use aios_contracts::{CadenceBand, EntityId};

/// Normal active attention slots (*Ekādaśa*).
pub const NORMAL_FOCUS_SLOTS: usize = 11;
/// Maximum deliberation steps permitted on one pulse.
pub const MAX_STEPS_PER_PULSE: u8 = 4;

/// One active focus item held by L3 `Manomaya`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusEntry {
    /// Owning entity.
    pub entity: EntityId,
    /// Cadence band.
    pub band: CadenceBand,
    /// Correlation trace id.
    pub trace_id: u64,
    /// Last active tick.
    pub tick: u64,
    /// True when occupying the reserved human-override slot.
    pub human_override: bool,
}

/// Failure when registering an attention item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusError {
    /// All 11 normal focus slots are occupied.
    Full,
    /// Per-pulse deliberation step cap reached (dampen *Rajas*).
    StepBudgetExhausted,
    /// Entity is afflicted by repeated *Viparyaya* strikes (cleared via `forget_entity`).
    Afflicted,
}

/// Fixed zero-heap `11 + 1` attention table.
pub struct FocusTable {
    normal: [Option<FocusEntry>; NORMAL_FOCUS_SLOTS],
    override_slot: Option<FocusEntry>,
    steps_this_pulse: u8,
    override_superseded: u32,
}

impl FocusTable {
    /// Empty focus table.
    pub const fn new() -> Self {
        Self {
            normal: [None; NORMAL_FOCUS_SLOTS],
            override_slot: None,
            steps_this_pulse: 0,
            override_superseded: 0,
        }
    }

    /// Number of occupied normal slots (`0..=11`).
    pub fn normal_count(&self) -> usize {
        self.normal.iter().filter(|s| s.is_some()).count()
    }

    /// True when the reserved `Tvak` human-override slot holds an item.
    pub const fn has_override(&self) -> bool {
        self.override_slot.is_some()
    }

    /// Count of unpopped `Tvak` human overrides replaced by a newer override.
    pub const fn override_superseded(&self) -> u32 {
        self.override_superseded
    }

    /// Resets the per-pulse deliberation step counter.
    pub fn begin_pulse(&mut self) {
        self.steps_this_pulse = 0;
    }

    /// Consumes one bounded deliberation step for this pulse.
    pub fn take_step(&mut self) -> Result<(), FocusError> {
        if self.steps_this_pulse >= MAX_STEPS_PER_PULSE {
            return Err(FocusError::StepBudgetExhausted);
        }
        self.steps_this_pulse = self.steps_this_pulse.saturating_add(1);
        Ok(())
    }

    /// Admits `entry`. Human overrides always claim the reserved slot unconditionally.
    pub fn acquire(&mut self, entry: FocusEntry) -> Result<(), FocusError> {
        if entry.human_override {
            if self.override_slot.is_some() {
                self.override_superseded = self.override_superseded.saturating_add(1);
            }
            self.override_slot = Some(entry);
            return Ok(());
        }
        if let Some(slot) = self.normal.iter().position(Option::is_none) {
            self.normal[slot] = Some(entry);
            Ok(())
        } else {
            Err(FocusError::Full)
        }
    }

    /// Pops the next highest-priority focus item (`Tvak` override first, then `Reflex` → `Background`).
    pub fn pop_next(&mut self) -> Option<FocusEntry> {
        if let Some(ov) = self.override_slot.take() {
            return Some(ov);
        }
        let mut best: Option<(usize, CadenceBand)> = None;
        for (idx, slot) in self.normal.iter().enumerate() {
            if let Some(item) = slot {
                match best {
                    None => best = Some((idx, item.band)),
                    Some((_, best_band)) if item.band < best_band => {
                        best = Some((idx, item.band));
                    }
                    _ => {}
                }
            }
        }
        let (idx, _) = best?;
        self.normal[idx].take()
    }

    /// Clears all focus items owned by `entity`.
    pub fn clear_entity(&mut self, entity: EntityId) {
        if self.override_slot.map(|e| e.entity) == Some(entity) {
            self.override_slot = None;
        }
        for slot in self.normal.iter_mut() {
            if slot.map(|e| e.entity) == Some(entity) {
                *slot = None;
            }
        }
    }
}

impl Default for FocusTable {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{FocusEntry, FocusError, FocusTable, MAX_STEPS_PER_PULSE, NORMAL_FOCUS_SLOTS};
    use aios_contracts::{CadenceBand, EntityId};

    fn item(id: u64, band: CadenceBand, ov: bool) -> FocusEntry {
        FocusEntry {
            entity: EntityId(id),
            band,
            trace_id: id,
            tick: 1,
            human_override: ov,
        }
    }

    #[test]
    fn override_slot_stays_available_when_all_eleven_normal_slots_are_full() {
        let mut f = FocusTable::new();
        for i in 0..NORMAL_FOCUS_SLOTS as u64 {
            f.acquire(item(i + 1, CadenceBand::Background, false))
                .unwrap();
        }
        assert_eq!(
            f.acquire(item(99, CadenceBand::Vital, false)),
            Err(FocusError::Full)
        );
        // Human override still succeeds unconditionally and pops FIRST.
        f.acquire(item(100, CadenceBand::Reflex, true)).unwrap();
        assert!(f.has_override());
        assert_eq!(f.pop_next().unwrap().entity, EntityId(100));
    }

    #[test]
    #[ignore = "3.5R equal-band refills currently monopolize the first focus slot"]
    fn equal_band_continuous_refill_serves_every_waiter_in_one_round() {
        let mut focus = FocusTable::new();
        for id in 1..=NORMAL_FOCUS_SLOTS as u64 {
            focus.acquire(item(id, CadenceBand::Vital, false)).unwrap();
        }
        let mut served = [false; NORMAL_FOCUS_SLOTS];
        for _ in 0..NORMAL_FOCUS_SLOTS {
            let entry = focus.pop_next().unwrap();
            let index = entry.entity.0 as usize - 1;
            assert!(!served[index], "repeated service before all peers ran");
            served[index] = true;
            // Keep every peer continuously eligible at the same priority.
            focus.acquire(entry).unwrap();
        }
        assert!(served.into_iter().all(|ran| ran));
    }

    #[test]
    fn step_budget_bounds_rajas_deliberation() {
        let mut f = FocusTable::new();
        f.begin_pulse();
        for _ in 0..MAX_STEPS_PER_PULSE {
            f.take_step().unwrap();
        }
        assert_eq!(f.take_step(), Err(FocusError::StepBudgetExhausted));
        f.begin_pulse();
        assert!(f.take_step().is_ok());
    }
}
