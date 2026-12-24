//! Viveka: Reflex priority with burst hysteresis and deficit fairness.

use core::num::NonZeroU32;

use aios_contracts::{Backpressure, CadenceBand, EntityId};

/// Per-band queue depth.
pub const QUEUE_DEPTH: usize = 16;
/// Consecutive Reflex dispatches allowed before lower bands are served.
pub const REFLEX_BURST: u8 = 3;

/// One schedulable dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Work {
    /// Unique outstanding attempt for this entity, separate from the L1 IPC trace.
    pub trace_id: u64,
    /// Small argument preserved through dispatch.
    pub word: u64,
    /// Entity that will run.
    pub entity: EntityId,
    /// Cadence band of the work.
    pub band: CadenceBand,
    /// NonZero Ojas cost.
    pub cost: NonZeroU32,
}

/// Queue or governor failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VivekaError {
    /// The entity has an outstanding request with this trace.
    Duplicate,
    /// No work is queued.
    Empty,
    /// Governor refused the enqueue because the band is saturated.
    Backpressure,
    /// Remaining work is only transiently unrunnable.
    Deferred,
}

/// Decision for one candidate work item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchDecision {
    /// Pop and run this item.
    Run,
    /// Leave this item queued and try another.
    Defer,
    /// Permanently remove this item.
    Drop,
}

/// Hysteresis governor. Saturated clears only after occupancy falls to half.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackpressureGovernor {
    state: Backpressure,
}

impl BackpressureGovernor {
    /// Clear governor.
    pub const fn new() -> Self {
        Self {
            state: Backpressure::Clear,
        }
    }

    /// Current state.
    pub const fn state(self) -> Backpressure {
        self.state
    }

    /// Updates state from occupancy.
    pub fn observe(&mut self, occupancy: usize, capacity: usize) -> Backpressure {
        if capacity == 0 {
            self.state = Backpressure::Saturated;
            return self.state;
        }
        let saturated = occupancy >= capacity;
        let rising = occupancy * 4 >= capacity * 3;
        let half = occupancy * 2 <= capacity;
        self.state = match self.state {
            Backpressure::Saturated if !half => Backpressure::Saturated,
            Backpressure::Saturated if rising => Backpressure::Rising,
            _ if saturated => Backpressure::Saturated,
            _ if rising => Backpressure::Rising,
            _ => Backpressure::Clear,
        };
        self.state
    }
}

impl Default for BackpressureGovernor {
    fn default() -> Self {
        Self::new()
    }
}

const LOWER_BANDS: [CadenceBand; 3] = [
    CadenceBand::Vital,
    CadenceBand::Intelligence,
    CadenceBand::Background,
];

/// Deterministic cadence scheduler.
pub struct Viveka {
    queues: [[Option<Work>; QUEUE_DEPTH]; 4],
    queued_at: [[u64; QUEUE_DEPTH]; 4],
    last_wait: u64,
    lens: [usize; 4],
    reflex_streak: u8,
    governors: [BackpressureGovernor; 4],
    dispatched: [u32; 4],
    lower_cursor: u8,
}

impl Viveka {
    /// Empty scheduler.
    pub const fn new() -> Self {
        Self {
            queues: [[None; QUEUE_DEPTH]; 4],
            queued_at: [[0; QUEUE_DEPTH]; 4],
            last_wait: 0,
            lens: [0; 4],
            reflex_streak: 0,
            governors: [BackpressureGovernor::new(); 4],
            dispatched: [0; 4],
            lower_cursor: 0,
        }
    }

    /// Occupancy of `band`.
    pub fn occupancy(&self, band: CadenceBand) -> usize {
        self.lens[band as usize]
    }

    /// Governor state of `band`.
    pub fn backpressure(&self, band: CadenceBand) -> Backpressure {
        self.governors[band as usize].state()
    }

    /// Dispatch count for `band`.
    pub fn dispatched(&self, band: CadenceBand) -> u32 {
        self.dispatched[band as usize]
    }

    /// Enqueues work unless the band is saturated.
    pub fn enqueue(&mut self, work: Work) -> Result<(), VivekaError> {
        self.enqueue_at(work, 0)
    }

    /// Clocked submission. Prevent ambiguous completion even across bands.
    pub fn enqueue_at(&mut self, work: Work, tick: u64) -> Result<(), VivekaError> {
        if self
            .queues
            .iter()
            .flatten()
            .flatten()
            .any(|queued| queued.entity == work.entity && queued.trace_id == work.trace_id)
        {
            return Err(VivekaError::Duplicate);
        }
        let index = work.band as usize;
        let occupancy = self.lens[index];
        if occupancy >= QUEUE_DEPTH
            || self.governors[index].observe(occupancy, QUEUE_DEPTH) == Backpressure::Saturated
        {
            self.governors[index].observe(occupancy, QUEUE_DEPTH);
            return Err(VivekaError::Backpressure);
        }
        self.queues[index][occupancy] = Some(work);
        self.queued_at[index][occupancy] = tick;
        self.lens[index] += 1;
        self.governors[index].observe(self.lens[index], QUEUE_DEPTH);
        Ok(())
    }

    /// Direct bounded control path, independent of band saturation and credits.
    pub fn cancel(&mut self, entity: EntityId, trace_id: u64) -> bool {
        for band in [
            CadenceBand::Reflex,
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Background,
        ] {
            if let Some(i) = self.queues[band as usize].iter().position(|slot| {
                slot.is_some_and(|item| item.entity == entity && item.trace_id == trace_id)
            }) {
                return self.remove_at(band, i).is_some();
            }
        }
        false
    }

    /// A replacement generation must never pick up its predecessor's queued work.
    pub fn purge(&mut self, entity: EntityId) {
        for band in [
            CadenceBand::Reflex,
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Background,
        ] {
            for i in (0..self.occupancy(band)).rev() {
                if self.queues[band as usize][i].is_some_and(|item| item.entity == entity) {
                    self.remove_at(band, i);
                }
            }
        }
    }

    /// Trusted ticks spent queued by the most recent dispatch.
    pub const fn last_wait_ticks(&self) -> u64 {
        self.last_wait
    }

    /// Next work item without removing it or mutating scheduler cursors.
    pub fn peek(&self) -> Result<Work, VivekaError> {
        let band = self.choose_band().ok_or(VivekaError::Empty)?;
        self.queues[band as usize][0].ok_or(VivekaError::Empty)
    }

    /// Dispatches the next work item.
    pub fn dispatch(&mut self) -> Result<Work, VivekaError> {
        self.dispatch_where(|_| DispatchDecision::Run)
    }

    /// Inspects, drops, defers, or runs work in one atomic pass.
    pub fn dispatch_where(
        &mut self,
        decide: impl FnMut(&Work) -> DispatchDecision,
    ) -> Result<Work, VivekaError> {
        self.dispatch_where_at(0, decide)
    }

    /// FIFO per band keeps older eligible work ahead of new submissions.
    /// At full demand, each 16 choices yield 12 Reflex, 2 Vital, 1 Intelligence,
    /// 1 Background. These are queue selections, not CPU time shares.
    pub fn dispatch_where_at(
        &mut self,
        now: u64,
        mut decide: impl FnMut(&Work) -> DispatchDecision,
    ) -> Result<Work, VivekaError> {
        let mut deferred = false;
        let mut skipped = [false; 4];
        let mut guard = 0usize;
        while guard < QUEUE_DEPTH * 8 {
            guard += 1;
            let Some(band) = self.choose_band_skipping(&skipped) else {
                return if deferred {
                    Err(VivekaError::Deferred)
                } else {
                    Err(VivekaError::Empty)
                };
            };
            let mut index = 0usize;
            let mut band_deferred = false;
            while index < self.lens[band as usize] {
                let work = self.queues[band as usize][index].ok_or(VivekaError::Empty)?;
                match decide(&work) {
                    DispatchDecision::Drop => {
                        let _ = self.remove_at(band, index);
                    }
                    DispatchDecision::Defer => {
                        deferred = true;
                        band_deferred = true;
                        index += 1;
                    }
                    DispatchDecision::Run => {
                        self.last_wait = now.saturating_sub(self.queued_at[band as usize][index]);
                        let work = self.remove_at(band, index).ok_or(VivekaError::Empty)?;
                        self.note_dispatch(band);
                        return Ok(work);
                    }
                }
            }
            if band_deferred && self.lens[band as usize] > 0 {
                skipped[band as usize] = true;
            }
        }
        if deferred {
            Err(VivekaError::Deferred)
        } else {
            Err(VivekaError::Empty)
        }
    }

    fn choose_band(&self) -> Option<CadenceBand> {
        self.choose_band_skipping(&[false; 4])
    }

    fn choose_band_skipping(&self, skipped: &[bool; 4]) -> Option<CadenceBand> {
        let reflex_waiting =
            self.lens[CadenceBand::Reflex as usize] > 0 && !skipped[CadenceBand::Reflex as usize];
        let lower_waiting = LOWER_BANDS
            .iter()
            .any(|band| self.lens[*band as usize] > 0 && !skipped[*band as usize]);
        if reflex_waiting && !(self.reflex_streak >= REFLEX_BURST && lower_waiting) {
            return Some(CadenceBand::Reflex);
        }
        if lower_waiting {
            return self.choose_lower(skipped);
        }
        if reflex_waiting {
            return Some(CadenceBand::Reflex);
        }
        None
    }

    fn choose_lower(&self, skipped: &[bool; 4]) -> Option<CadenceBand> {
        // Weighted schedule: Vital, Intelligence, Vital, Background.
        const SCHEDULE: [CadenceBand; 4] = [
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Vital,
            CadenceBand::Background,
        ];
        let mut cursor = self.lower_cursor;
        for _ in 0..SCHEDULE.len() {
            let band = SCHEDULE[cursor as usize % SCHEDULE.len()];
            cursor = cursor.wrapping_add(1);
            if self.lens[band as usize] > 0 && !skipped[band as usize] {
                return Some(band);
            }
        }
        LOWER_BANDS
            .into_iter()
            .find(|&band| self.lens[band as usize] > 0 && !skipped[band as usize])
    }

    /// Chooses the next band from an L1 `pending_mask` without mutating scheduler state.
    /// Zero duplicate queues: Viveka conducts fairness directly over Ānandamaya's rings.
    pub fn peek_band_from_mask(&self, mask: u8) -> Option<CadenceBand> {
        if mask == 0 {
            return None;
        }
        let reflex_waiting = mask & 1 != 0;
        let lower_waiting = mask & 0b1110 != 0;
        if reflex_waiting && !(self.reflex_streak >= REFLEX_BURST && lower_waiting) {
            return Some(CadenceBand::Reflex);
        }
        if lower_waiting {
            const SCHEDULE: [CadenceBand; 4] = [
                CadenceBand::Vital,
                CadenceBand::Intelligence,
                CadenceBand::Vital,
                CadenceBand::Background,
            ];
            let mut cursor = self.lower_cursor;
            for _ in 0..SCHEDULE.len() {
                let band = SCHEDULE[cursor as usize % SCHEDULE.len()];
                cursor = cursor.wrapping_add(1);
                if mask & (1 << (band as u8)) != 0 {
                    return Some(band);
                }
            }
            return LOWER_BANDS
                .into_iter()
                .find(|&band| mask & (1 << (band as u8)) != 0);
        }
        Some(CadenceBand::Reflex)
    }

    /// Commits a band choice after L1 `ipc_recv_band` succeeds.
    pub fn note_band_dispatch(&mut self, band: CadenceBand) {
        self.note_dispatch(band);
    }

    fn note_dispatch(&mut self, band: CadenceBand) {
        if band == CadenceBand::Reflex {
            self.reflex_streak = self.reflex_streak.saturating_add(1);
        } else {
            self.reflex_streak = 0;
            self.advance_lower_cursor(band);
        }
        self.dispatched[band as usize] = self.dispatched[band as usize].saturating_add(1);
    }

    fn advance_lower_cursor(&mut self, chosen: CadenceBand) {
        const SCHEDULE: [CadenceBand; 4] = [
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Vital,
            CadenceBand::Background,
        ];
        for _ in 0..SCHEDULE.len() {
            let band = SCHEDULE[self.lower_cursor as usize % SCHEDULE.len()];
            self.lower_cursor = self.lower_cursor.wrapping_add(1);
            if band == chosen {
                return;
            }
        }
    }

    fn remove_at(&mut self, band: CadenceBand, index: usize) -> Option<Work> {
        let slot = band as usize;
        if index >= self.lens[slot] {
            return None;
        }
        let work = self.queues[slot][index]?;
        let len = self.lens[slot];
        for cursor in (index + 1)..len {
            self.queues[slot][cursor - 1] = self.queues[slot][cursor];
            self.queued_at[slot][cursor - 1] = self.queued_at[slot][cursor];
        }
        self.queued_at[slot][len - 1] = 0;
        self.queues[slot][len - 1] = None;
        self.lens[slot] -= 1;
        self.governors[slot].observe(self.lens[slot], QUEUE_DEPTH);
        Some(work)
    }
}

impl Default for Viveka {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{BackpressureGovernor, Viveka, Work, QUEUE_DEPTH, REFLEX_BURST};
    use aios_contracts::{Backpressure, CadenceBand, EntityId};
    use core::num::NonZeroU32;

    fn work(band: CadenceBand, word: u64) -> Work {
        Work {
            trace_id: word,
            word,
            entity: EntityId(word),
            band,
            cost: NonZeroU32::new(1).unwrap(),
        }
    }

    #[test]
    fn saturated_queues_accept_cancellation_and_reject_duplicate_traces() {
        let mut scheduler = Viveka::new();
        for i in 0..QUEUE_DEPTH as u64 {
            scheduler.enqueue(work(CadenceBand::Background, i)).unwrap();
        }
        assert_eq!(
            scheduler.enqueue(work(CadenceBand::Reflex, 3)),
            Err(super::VivekaError::Duplicate)
        );
        assert!(scheduler.cancel(EntityId(3), 3));
        assert!(!scheduler.cancel(EntityId(3), 3));
        scheduler.enqueue(work(CadenceBand::Reflex, 3)).unwrap();
        scheduler.purge(EntityId(3));
        assert_eq!(scheduler.occupancy(CadenceBand::Reflex), 0);
        assert_eq!(
            scheduler.occupancy(CadenceBand::Background),
            QUEUE_DEPTH - 1
        );
    }

    #[test]
    fn full_demand_preserves_weighted_shares_and_bounds_oldest_wait() {
        let mut scheduler = Viveka::new();
        let bands = [
            CadenceBand::Reflex,
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Background,
        ];
        for band in bands {
            scheduler.enqueue_at(work(band, band as u64), 0).unwrap();
        }
        for tick in 1..=1600 {
            let chosen = scheduler
                .dispatch_where_at(tick, |_| super::DispatchDecision::Run)
                .unwrap();
            assert!(scheduler.last_wait_ticks() <= 16);
            scheduler.enqueue_at(chosen, tick).unwrap();
        }
        assert_eq!(
            bands.map(|b| scheduler.dispatched(b)),
            [1200, 200, 100, 100]
        );
    }

    #[test]
    fn reflex_runs_first_under_mixed_load() {
        let mut viveka = Viveka::new();
        viveka.enqueue(work(CadenceBand::Background, 1)).unwrap();
        viveka.enqueue(work(CadenceBand::Intelligence, 2)).unwrap();
        viveka.enqueue(work(CadenceBand::Vital, 3)).unwrap();
        viveka.enqueue(work(CadenceBand::Reflex, 4)).unwrap();
        assert_eq!(viveka.dispatch().unwrap().band, CadenceBand::Reflex);
    }

    #[test]
    fn sustained_reflex_cannot_starve_background() {
        let mut viveka = Viveka::new();
        for i in 0..8 {
            viveka.enqueue(work(CadenceBand::Reflex, i)).unwrap();
        }
        viveka.enqueue(work(CadenceBand::Background, 99)).unwrap();
        let mut saw_background = false;
        for step in 0..8 {
            let next = viveka.dispatch().unwrap();
            if next.band == CadenceBand::Background {
                saw_background = true;
                assert!(step as u8 >= REFLEX_BURST);
                break;
            }
            assert_eq!(next.band, CadenceBand::Reflex);
        }
        assert!(saw_background);
    }

    #[test]
    fn steady_reflex_and_vital_cannot_starve_intelligence_or_background() {
        let mut viveka = Viveka::new();
        viveka.enqueue(work(CadenceBand::Intelligence, 1)).unwrap();
        viveka.enqueue(work(CadenceBand::Background, 2)).unwrap();
        for i in 0..24u64 {
            let _ = viveka.enqueue(work(CadenceBand::Reflex, 10 + i));
            let _ = viveka.enqueue(work(CadenceBand::Vital, 40 + i));
            let _ = viveka.dispatch();
        }
        assert!(viveka.dispatched(CadenceBand::Intelligence) >= 1);
        assert!(viveka.dispatched(CadenceBand::Background) >= 1);
        assert!(viveka.dispatched(CadenceBand::Reflex) >= 1);
    }

    #[test]
    fn saturation_does_not_oscillate() {
        let mut governor = BackpressureGovernor::new();
        assert_eq!(
            governor.observe(QUEUE_DEPTH, QUEUE_DEPTH),
            Backpressure::Saturated
        );
        assert_eq!(
            governor.observe(QUEUE_DEPTH - 1, QUEUE_DEPTH),
            Backpressure::Saturated
        );
        assert_eq!(
            governor.observe(QUEUE_DEPTH / 2, QUEUE_DEPTH),
            Backpressure::Clear
        );
    }

    #[test]
    fn saturated_band_applies_backpressure() {
        let mut viveka = Viveka::new();
        for i in 0..QUEUE_DEPTH as u64 {
            viveka.enqueue(work(CadenceBand::Background, i)).unwrap();
        }
        assert_eq!(
            viveka.enqueue(work(CadenceBand::Background, 99)),
            Err(super::VivekaError::Backpressure)
        );
    }

    #[test]
    fn peek_is_read_only_across_lower_band_rotation() {
        let mut viveka = Viveka::new();
        viveka.enqueue(work(CadenceBand::Vital, 1)).unwrap();
        viveka.enqueue(work(CadenceBand::Intelligence, 2)).unwrap();
        viveka.enqueue(work(CadenceBand::Background, 3)).unwrap();
        for _ in 0..3 {
            let peeked = viveka.peek().unwrap();
            assert_eq!(viveka.peek().unwrap(), peeked);
            let dispatched = viveka.dispatch().unwrap();
            assert_eq!(dispatched, peeked);
        }
    }

    #[test]
    fn dispatch_where_drops_unrunnable_head_and_runs_the_next_item() {
        let mut viveka = Viveka::new();
        viveka.enqueue(work(CadenceBand::Background, 1)).unwrap();
        viveka.enqueue(work(CadenceBand::Background, 2)).unwrap();
        let ran = viveka
            .dispatch_where(|item| {
                if item.entity == EntityId(1) {
                    super::DispatchDecision::Drop
                } else {
                    super::DispatchDecision::Run
                }
            })
            .unwrap();
        assert_eq!(ran.entity, EntityId(2));
        assert_eq!(viveka.occupancy(CadenceBand::Background), 0);
    }
}
