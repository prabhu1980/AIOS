//! Samāna: Reflex priority with burst hysteresis and deficit fairness.

use core::num::NonZeroU32;

use aios_contracts::{Backpressure, CadenceBand, EntityId};

/// Per-band queue depth.
pub const QUEUE_DEPTH: usize = 16;
/// Consecutive Reflex dispatches allowed before lower bands are served.
pub const REFLEX_BURST: u8 = 3;

/// One schedulable dispatch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Work {
    /// Entity that will run.
    pub entity: EntityId,
    /// Cadence band of the work.
    pub band: CadenceBand,
    /// NonZero Ojas cost.
    pub cost: NonZeroU32,
}

/// Queue or governor failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamanaError {
    /// No work is queued.
    Empty,
    /// Governor refused the enqueue because the band is saturated.
    Backpressure,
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
pub struct Samana {
    queues: [[Option<Work>; QUEUE_DEPTH]; 4],
    lens: [usize; 4],
    reflex_streak: u8,
    governors: [BackpressureGovernor; 4],
    dispatched: [u32; 4],
    lower_cursor: u8,
}

impl Samana {
    /// Empty scheduler.
    pub const fn new() -> Self {
        Self {
            queues: [[None; QUEUE_DEPTH]; 4],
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
    pub fn enqueue(&mut self, work: Work) -> Result<(), SamanaError> {
        let index = work.band as usize;
        let occupancy = self.lens[index];
        if occupancy >= QUEUE_DEPTH
            || self.governors[index].observe(occupancy, QUEUE_DEPTH) == Backpressure::Saturated
        {
            self.governors[index].observe(occupancy, QUEUE_DEPTH);
            return Err(SamanaError::Backpressure);
        }
        self.queues[index][occupancy] = Some(work);
        self.lens[index] += 1;
        self.governors[index].observe(self.lens[index], QUEUE_DEPTH);
        Ok(())
    }

    /// Next work item without removing it.
    pub fn peek(&mut self) -> Result<Work, SamanaError> {
        let band = self.choose_band().ok_or(SamanaError::Empty)?;
        self.queues[band as usize][0].ok_or(SamanaError::Empty)
    }

    /// Dispatches the next work item.
    pub fn dispatch(&mut self) -> Result<Work, SamanaError> {
        let band = self.choose_band().ok_or(SamanaError::Empty)?;
        let work = self.pop_band(band).ok_or(SamanaError::Empty)?;
        if band == CadenceBand::Reflex {
            self.reflex_streak = self.reflex_streak.saturating_add(1);
        } else {
            self.reflex_streak = 0;
        }
        self.dispatched[band as usize] = self.dispatched[band as usize].saturating_add(1);
        Ok(work)
    }

    fn choose_band(&mut self) -> Option<CadenceBand> {
        let reflex_waiting = self.lens[CadenceBand::Reflex as usize] > 0;
        let lower_waiting = LOWER_BANDS.iter().any(|band| self.lens[*band as usize] > 0);
        if reflex_waiting && !(self.reflex_streak >= REFLEX_BURST && lower_waiting) {
            return Some(CadenceBand::Reflex);
        }
        if lower_waiting {
            return self.choose_lower();
        }
        if reflex_waiting {
            return Some(CadenceBand::Reflex);
        }
        None
    }

    fn choose_lower(&mut self) -> Option<CadenceBand> {
        // Weighted schedule: Vital, Intelligence, Vital, Background.
        const SCHEDULE: [CadenceBand; 4] = [
            CadenceBand::Vital,
            CadenceBand::Intelligence,
            CadenceBand::Vital,
            CadenceBand::Background,
        ];
        for _ in 0..SCHEDULE.len() {
            let band = SCHEDULE[self.lower_cursor as usize % SCHEDULE.len()];
            self.lower_cursor = self.lower_cursor.wrapping_add(1);
            if self.lens[band as usize] > 0 {
                return Some(band);
            }
        }
        LOWER_BANDS
            .into_iter()
            .find(|&band| self.lens[band as usize] > 0)
    }

    fn pop_band(&mut self, band: CadenceBand) -> Option<Work> {
        let index = band as usize;
        if self.lens[index] == 0 {
            return None;
        }
        let work = self.queues[index][0]?;
        let len = self.lens[index];
        for slot in 1..len {
            self.queues[index][slot - 1] = self.queues[index][slot];
        }
        self.queues[index][len - 1] = None;
        self.lens[index] -= 1;
        self.governors[index].observe(self.lens[index], QUEUE_DEPTH);
        Some(work)
    }
}

impl Default for Samana {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{BackpressureGovernor, Samana, Work, QUEUE_DEPTH, REFLEX_BURST};
    use aios_contracts::{Backpressure, CadenceBand, EntityId};
    use core::num::NonZeroU32;

    fn work(band: CadenceBand, word: u64) -> Work {
        Work {
            entity: EntityId(word),
            band,
            cost: NonZeroU32::new(1).unwrap(),
        }
    }

    #[test]
    fn reflex_runs_first_under_mixed_load() {
        let mut samana = Samana::new();
        samana.enqueue(work(CadenceBand::Background, 1)).unwrap();
        samana.enqueue(work(CadenceBand::Intelligence, 2)).unwrap();
        samana.enqueue(work(CadenceBand::Vital, 3)).unwrap();
        samana.enqueue(work(CadenceBand::Reflex, 4)).unwrap();
        assert_eq!(samana.dispatch().unwrap().band, CadenceBand::Reflex);
    }

    #[test]
    fn sustained_reflex_cannot_starve_background() {
        let mut samana = Samana::new();
        for i in 0..8 {
            samana.enqueue(work(CadenceBand::Reflex, i)).unwrap();
        }
        samana.enqueue(work(CadenceBand::Background, 99)).unwrap();
        let mut saw_background = false;
        for step in 0..8 {
            let next = samana.dispatch().unwrap();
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
        let mut samana = Samana::new();
        samana.enqueue(work(CadenceBand::Intelligence, 1)).unwrap();
        samana.enqueue(work(CadenceBand::Background, 2)).unwrap();
        for i in 0..24u64 {
            let _ = samana.enqueue(work(CadenceBand::Reflex, 10 + i));
            let _ = samana.enqueue(work(CadenceBand::Vital, 40 + i));
            let _ = samana.dispatch();
        }
        assert!(samana.dispatched(CadenceBand::Intelligence) >= 1);
        assert!(samana.dispatched(CadenceBand::Background) >= 1);
        assert!(samana.dispatched(CadenceBand::Reflex) >= 1);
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
        let mut samana = Samana::new();
        for i in 0..QUEUE_DEPTH as u64 {
            samana.enqueue(work(CadenceBand::Background, i)).unwrap();
        }
        assert_eq!(
            samana.enqueue(work(CadenceBand::Background, 99)),
            Err(super::SamanaError::Backpressure)
        );
    }
}
