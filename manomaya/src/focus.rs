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
/// At most three priority picks before the oldest normal waiter gets a turn.
pub const MAX_PRIORITY_PICKS: u8 = 3;

/// One active focus item held by L3 `Manomaya`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FocusEntry {
    /// Ingress evidence for source-bound decisions. Synthetic focus has none.
    pub evidence: Option<crate::indriya::Percept>,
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
    /// A stimulus was stamped in the future or has exceeded its freshness window.
    Stale,
    /// All 11 normal focus slots are occupied.
    Full,
    /// Per-pulse deliberation step cap reached (dampen *Rajas*).
    StepBudgetExhausted,
    /// Entity is afflicted by repeated *Viparyaya* strikes (cleared via `forget_entity`).
    Afflicted,
}

/// Fixed zero-heap `11 + 1` attention table.
pub struct FocusTable {
    // Occupied slots form one contiguous prefix in arrival order.
    normal: [Option<FocusEntry>; NORMAL_FOCUS_SLOTS],
    priority_picks: u8,
    override_slot: Option<FocusEntry>,
    steps_this_pulse: u8,
    override_superseded: u32,
    last_superseded: Option<FocusEntry>,
}

impl FocusTable {
    /// Empty focus table.
    pub const fn new() -> Self {
        Self {
            normal: [None; NORMAL_FOCUS_SLOTS],
            priority_picks: 0,
            override_slot: None,
            steps_this_pulse: 0,
            override_superseded: 0,
            last_superseded: None,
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

    /// Last replaced override, so the runtime can record its owner and trace.
    pub const fn last_superseded(&self) -> Option<FocusEntry> {
        self.last_superseded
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
            if let Some(old) = self.override_slot {
                self.last_superseded = Some(old);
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

    /// Direct overrides always win. Normal selections are FIFO within a band.
    /// Bound priority overtakes of the oldest waiter even under constant refill.
    pub fn pop_next(&mut self) -> Option<FocusEntry> {
        self.pop_allowed(|_| true)
    }

    pub(crate) fn pop_allowed(
        &mut self,
        eligible: impl Fn(CadenceBand) -> bool,
    ) -> Option<FocusEntry> {
        if let Some(ov) = self.override_slot.take() {
            return Some(ov);
        }
        let entries = self
            .normal
            .iter()
            .flatten()
            .enumerate()
            .filter(|(_, e)| eligible(e.band));
        let oldest = entries.clone().next()?.0;
        let idx = if self.priority_picks >= MAX_PRIORITY_PICKS {
            oldest
        } else {
            entries.min_by_key(|(_, entry)| entry.band)?.0
        };
        let selected = self.normal[idx]?;
        self.priority_picks = if idx == oldest {
            0
        } else {
            self.priority_picks + 1
        };
        self.remove_at(idx);
        Some(selected)
    }

    fn remove_at(&mut self, idx: usize) {
        self.normal.copy_within(idx + 1.., idx);
        self.normal[NORMAL_FOCUS_SLOTS - 1] = None;
    }

    /// Clears all focus items owned by `entity`.
    pub fn clear_entity(&mut self, entity: EntityId) {
        self.cancel_pending(entity);
        if self.last_superseded.is_some_and(|e| e.entity == entity) {
            self.last_superseded = None;
        }
    }

    /// Cancel queued work while retaining override history and the pulse budget.
    pub(crate) fn cancel_pending(&mut self, entity: EntityId) -> usize {
        let mut removed = 0;
        if self
            .override_slot
            .is_some_and(|entry| entry.entity == entity)
        {
            self.override_slot = None;
            removed += 1;
        }
        for idx in (0..NORMAL_FOCUS_SLOTS).rev() {
            if self.normal[idx].is_some_and(|entry| entry.entity == entity) {
                self.remove_at(idx);
                removed += 1;
                if idx == 0 {
                    self.priority_picks = 0;
                }
            }
        }
        removed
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
            evidence: None,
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
    fn override_reports_displaced_trace_and_jump_keeps_normal_fifo() {
        let mut f = FocusTable::new();
        for id in [1, 2, 3] {
            f.acquire(item(id, CadenceBand::Vital, false)).unwrap();
        }
        f.clear_entity(EntityId(2));
        f.acquire(item(4, CadenceBand::Vital, false)).unwrap();
        f.acquire(item(5, CadenceBand::Reflex, true)).unwrap();
        f.acquire(item(6, CadenceBand::Reflex, true)).unwrap();
        assert_eq!(f.override_superseded(), 1);
        assert_eq!(f.last_superseded().unwrap().trace_id, 5);
        for id in [6, 1, 3, 4] {
            assert_eq!(f.pop_next().unwrap().trace_id, id);
        }
        assert!(f.pop_next().is_none());
    }

    #[test]
    fn background_progress_is_bounded_under_continuous_reflex_arrivals() {
        let mut f = FocusTable::new();
        f.acquire(item(42, CadenceBand::Background, false)).unwrap();
        for id in 0..super::MAX_PRIORITY_PICKS {
            f.acquire(item(u64::from(id), CadenceBand::Reflex, false))
                .unwrap();
            assert_eq!(f.pop_next().unwrap().band, CadenceBand::Reflex);
        }
        f.acquire(item(10, CadenceBand::Reflex, false)).unwrap();
        f.acquire(item(11, CadenceBand::Reflex, true)).unwrap();
        assert_eq!(f.pop_next().unwrap().trace_id, 11);
        assert_eq!(f.pop_next().unwrap().trace_id, 42);
        assert_eq!(f.pop_next().unwrap().trace_id, 10);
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
