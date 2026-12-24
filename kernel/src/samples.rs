//! Ordered IRQ observations. The interrupt handler records counter values without
//! allocation or serial I/O. A single foreground reader checks every sequence.
#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicU64, Ordering};

const CAPACITY: usize = 512;
static LOG: Log = Log::new();

struct Sample {
    sequence: AtomicU64,
    counter: AtomicU64,
}
struct Log([Sample; CAPACITY]);

impl Log {
    const fn new() -> Self {
        Self(
            [const {
                Sample {
                    sequence: AtomicU64::new(0),
                    counter: AtomicU64::new(0),
                }
            }; CAPACITY],
        )
    }
    // One non-nested writer. The invalid stamp also protects the wrap boundary.
    fn put(&self, tick: u64, counter: u64) {
        let slot = &self.0[tick as usize % CAPACITY];
        slot.sequence.store(0, Ordering::SeqCst);
        slot.counter.store(counter, Ordering::SeqCst);
        slot.sequence.store(tick, Ordering::SeqCst);
    }
    fn read(&self, tick: u64) -> Option<u64> {
        let slot = &self.0[tick as usize % CAPACITY];
        if tick == 0 || slot.sequence.load(Ordering::SeqCst) != tick {
            return None;
        }
        let counter = slot.counter.load(Ordering::SeqCst);
        (slot.sequence.load(Ordering::SeqCst) == tick).then_some(counter)
    }
}

pub(crate) fn capture(tick: u64, counter: u64) {
    LOG.put(tick, counter)
}

/// Sample only stamped interrupt edges, excluding the partial first period.
pub fn calibrate(first: u64, last: u64) -> Option<crate::time::Calibration> {
    let span = last.checked_sub(first)?;
    if !(8..CAPACITY as u64).contains(&span) {
        return None;
    }
    let start = LOG.read(first)?;
    let mut prev = start;
    for tick in first + 1..=last {
        let next = LOG.read(tick)?;
        if next <= prev {
            return None;
        }
        prev = next;
    }
    crate::time::Calibration::observed(start, prev, span)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    Regressed,
    Overwritten,
    NotRecorded,
}

/// All counts refer to IRQs since this cursor was armed. Late = captured
/// before the final sample of a batch. No event is inferred from elapsed time.
#[derive(Clone, Copy, Debug, Default)]
pub struct Cursor {
    pub start: u64,
    pub through: u64,
    pub captured: u64,
    pub late: u64,
    pub max_batch: u64,
    pub last_counter: Option<u64>,
}

impl Cursor {
    pub fn after(tick: u64) -> Self {
        Self {
            start: tick,
            through: tick,
            ..Self::default()
        }
    }
    pub fn drain(&mut self, through: u64) -> Result<u64, CaptureError> {
        self.drain_from(&LOG, through)
    }
    fn drain_from(&mut self, log: &Log, through: u64) -> Result<u64, CaptureError> {
        let n = through
            .checked_sub(self.through)
            .ok_or(CaptureError::Regressed)?;
        if n > CAPACITY as u64 {
            return Err(CaptureError::Overwritten);
        }
        let mut next = *self;
        for offset in 1..=n {
            let tick = self.through + offset;
            let counter = log.read(tick).ok_or(CaptureError::NotRecorded)?;
            if next.last_counter.is_some_and(|previous| counter < previous) {
                return Err(CaptureError::Regressed);
            }
            next.last_counter = Some(counter);
            next.captured += 1;
        }
        next.through = through;
        next.late += n.saturating_sub(1);
        next.max_batch = next.max_batch.max(n);
        *self = next;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eight_isolated_delays_and_wrap_retain_every_interrupt_once() {
        let log = Log::new();
        let mut cursor = Cursor::after(0);
        // 3.6 only recorded the next status at each increase. Model a delayed
        // drain one tick before each observation. Exact old IRQ times are unknown.
        let observations = [70453, 70826, 71852, 72212, 73668, 75024, 80063, 80778];
        for t in 1..=84861 {
            log.put(t, t * 100);
            if !observations.contains(&(t + 1)) {
                assert!(cursor.drain_from(&log, t).is_ok());
                assert_eq!(cursor.drain_from(&log, t), Ok(0));
            }
        }
        assert_eq!(
            (cursor.captured, cursor.late, cursor.max_batch),
            (84861, 8, 2)
        );
        assert_eq!(cursor.last_counter, Some(8486100));
    }

    #[test]
    fn one_full_window_is_valid_but_one_overwritten_stamp_refuses_the_whole_read() {
        let log = Log::new();
        for n in 1..=512 {
            log.put(n, n * 10)
        }
        let mut first = Cursor::after(0);
        assert_eq!(first.drain_from(&log, 512), Ok(512));
        log.put(513, 5130);
        let mut delayed = Cursor::after(0);
        assert_eq!(
            delayed.drain_from(&log, 512),
            Err(CaptureError::NotRecorded)
        );
        assert_eq!((delayed.through, delayed.captured), (0, 0));
        assert_eq!(first.drain_from(&log, 513), Ok(1));
    }

    #[test]
    fn missing_or_regressed_counters_never_advance_a_partial_batch() {
        let log = Log::new();
        let mut c = Cursor::after(99);
        log.put(100, 555);
        assert_eq!(c.drain_from(&log, 101), Err(CaptureError::NotRecorded));
        log.put(101, 500);
        assert_eq!(c.drain_from(&log, 101), Err(CaptureError::Regressed));
        assert_eq!((c.through, c.captured), (99, 0));
        log.put(101, 600);
        assert_eq!(c.drain_from(&log, 101), Ok(2));
        assert_eq!(c.drain_from(&log, 100), Err(CaptureError::Regressed));
        assert_eq!(c.drain_from(&log, 614), Err(CaptureError::Overwritten));
    }
    #[test]
    fn one_long_delay_is_visible_and_a_coincident_wake_is_not_counted_twice() {
        let log = Log::new();
        let mut c = Cursor::after(999);
        for tick in 1000..=1008 {
            log.put(tick, tick * 2)
        }
        assert_eq!(c.drain_from(&log, 1008), Ok(9));
        assert_eq!(c.drain_from(&log, 1008), Ok(0));
        assert_eq!(c.late, 8);
        assert_eq!(c.captured, 9);
    }
}
