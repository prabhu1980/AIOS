//! Bounded idle windows. A counter reading, timer IRQ and UART readiness
//! are three different observations. No event is converted to a timer tick.
#![forbid(unsafe_code)]

use crate::interlock::Counts;
use crate::time::Calibration;

pub const MAX_PERIODS: u64 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Window {
    sampled: u64,
    by: u64,
    period: u64,
}

impl Window {
    /// Only a settled stop may extend the usual timer interval. If even
    /// one ordinary operation or control response is due, keep polling.
    pub fn stopped(
        counts: Counts,
        ready: bool,
        now: u64,
        earliest: u64,
        clock: Calibration,
    ) -> Option<Self> {
        if !counts.stopped || !ready || counts.pending() != 0 {
            return None;
        }
        let period = clock.per_irq();
        let bound = now.checked_add(period.checked_mul(MAX_PERIODS)?)?;
        let window = Self {
            sampled: now,
            by: earliest.min(bound),
            period,
        };
        window.periods(now)?;
        Some(window)
    }

    /// Call again inside the masked recheck. Leave one period of reserve
    /// for programming overhead. A due or regressed time must never sleep.
    pub fn periods(self, now: u64) -> Option<u16> {
        if now < self.sampled {
            return None;
        }
        let remaining = self.by.checked_sub(now)?;
        let n = remaining.checked_div(self.period)?.checked_sub(1)?;
        (n >= 2).then_some(n as u16)
    }

    pub fn deadline(self) -> u64 {
        self.by
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cause {
    /// Existing pending data. No new edge is necessary.
    Ready,
    /// An armed receive source woke the CPU.
    Serial,
    /// A real timer interrupt or asserted timer line.
    Timer,
    /// Timing changed or a source could not be confirmed.
    Retry,
}

/// Only readiness is sampled under the IRQ mask. No byte, grant or epoch
/// crosses this boundary. When both FIFOs are ready a shared stub cannot
/// attribute the IRQ to one port, so credit neither with a distinct IRQ.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Notice {
    pub cause: Cause,
    pub primary: bool,
    pub reserved: bool,
}

impl Notice {
    pub const RETRY: Self = Self {
        cause: Cause::Retry,
        primary: false,
        reserved: false,
    };
    pub fn sample(cause: Cause, primary: bool, reserved: bool) -> Self {
        let cause = match (cause, primary, reserved) {
            (Cause::Timer | Cause::Retry, _, _) => {
                return Self {
                    cause,
                    ..Self::RETRY
                }
            }
            (_, false, false) => return Self::RETRY,
            (_, true, true) => Cause::Ready,
            _ => cause,
        };
        Self {
            cause,
            primary,
            reserved,
        }
    }
}

#[derive(Default, Debug)]
pub struct Statistics {
    pub serial: u64,
    pub timer: u64,
    pub ready: u64,
    pub elapsed: u64,
    pub late: u64,
    pub retries: u64,
}
impl Statistics {
    pub fn record(&mut self, cause: Cause, w: Window, end: u64) {
        let bucket = match cause {
            Cause::Ready => &mut self.ready,
            Cause::Serial => &mut self.serial,
            Cause::Timer => &mut self.timer,
            Cause::Retry => &mut self.retries,
        };
        *bucket = bucket.saturating_add(1);
        if end < w.sampled || end > w.by {
            self.late = self.late.saturating_add(1);
        }
        self.elapsed = self.elapsed.saturating_add(end.saturating_sub(w.sampled));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn serial_evidence_is_exclusive_and_never_implied_by_a_timer() {
        for primary in [false, true] {
            for reserved in [false, true] {
                for cause in [Cause::Timer, Cause::Retry, Cause::Serial, Cause::Ready] {
                    let n = Notice::sample(cause, primary, reserved);
                    assert_eq!(
                        n.cause == Cause::Serial,
                        cause == Cause::Serial && primary != reserved
                    );
                    let serial = matches!(cause, Cause::Serial | Cause::Ready);
                    assert_eq!(
                        (n.primary, n.reserved),
                        (serial && primary, serial && reserved)
                    );
                }
            }
        }
    }
    fn stopped() -> Counts {
        Counts {
            epoch: 2,
            stopped: true,
            accepted: 2,
            issued: 2,
            completed: 1,
            failed: 1,
        }
    }
    #[test]
    fn idle_refuses_active_unsettled_backpressured_or_wrapped_deadlines() {
        let c = Calibration::observed(0, 80, 8).unwrap();
        for mask in 0..8 {
            let mut s = stopped();
            s.stopped = mask & 1 != 0;
            s.accepted += u64::from(mask & 2 == 0);
            assert_eq!(
                Window::stopped(s, mask & 4 != 0, 1, 100, c).is_some(),
                mask == 7
            );
        }
        assert!(Window::stopped(stopped(), true, u64::MAX - 1, u64::MAX, c).is_none());
        assert!(Window::stopped(
            stopped(),
            true,
            1,
            100,
            Calibration::observed(0, u64::MAX, 8).unwrap()
        )
        .is_none());
    }
    #[test]
    fn masked_recheck_never_rounds_the_earliest_deadline_up() {
        for delta in 8..=100 {
            let c = Calibration::observed(0, delta, 8).unwrap();
            let period = c.per_irq();
            for deadline in 0..=80 {
                let w = Window::stopped(stopped(), true, 5, deadline, c);
                for now in 0..=85 {
                    let by = deadline.min(5 + 4 * period);
                    let exact = (2u16..=3).rev().find(|n| {
                        now >= 5
                            && u128::from(now) + u128::from(*n + 1) * u128::from(period)
                                <= u128::from(by)
                    });
                    assert_eq!(w.and_then(|x| x.periods(now)), exact);
                }
            }
        }
    }
    #[test]
    fn do_not_infer_irq_from_elapsed_or_uart() {
        let c = Calibration::observed(0, 80, 8).unwrap();
        let w = Window::stopped(stopped(), true, 100, 150, c).unwrap();
        let mut log = Statistics::default();
        for (cause, at) in [
            (Cause::Ready, 100),
            (Cause::Serial, 115),
            (Cause::Timer, 140),
            (Cause::Retry, 99),
            (Cause::Timer, 141),
        ] {
            log.record(cause, w, at);
        }
        assert_eq!(
            (
                log.serial,
                log.timer,
                log.ready,
                log.elapsed,
                log.late,
                log.retries
            ),
            (1, 2, 1, 96, 2, 1)
        );
    }
}
