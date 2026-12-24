//! Monotonic time from the architecture counter.

#![forbid(unsafe_code)]

/// Reads a monotonic tick count.
pub fn ticks() -> u64 {
    crate::arch::read_ticks()
}

/// Reads the monotonic count of OS-owned hardware timer interrupts.
pub fn irq_ticks() -> u64 {
    crate::watchdog::irq_ticks()
}

#[cfg(test)]
mod tests {
    use super::ticks;

    #[test]
    fn ticks_are_monotonic_on_host() {
        let first = ticks();
        let second = ticks();
        assert!(second >= first);
    }
}

/// Number of counter units observed over whole 100 Hz IRQ intervals. The
/// conversion describes the emulated timer, not an independent wall clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    delta: u64,
    intervals: u64,
}

impl Calibration {
    pub fn observed(start: u64, end: u64, intervals: u64) -> Option<Self> {
        let delta = end.checked_sub(start)?;
        if !(8..=511).contains(&intervals) || delta < intervals {
            return None;
        }
        Some(Self { delta, intervals })
    }

    pub fn per_irq(self) -> u64 {
        self.delta.div_ceil(self.intervals)
    }

    /// Multiply before dividing to round only the final result. Continue in
    /// double width when the intermediate product cannot fit in a u64.
    pub fn nanoseconds(self, elapsed: u64) -> Option<u64> {
        let span = self.intervals * 10_000_000;
        if let Some(t) = elapsed.checked_mul(span) {
            return t.checked_div(self.delta);
        }
        let wide = u128::from(elapsed) * u128::from(span);
        u64::try_from(wide / u128::from(self.delta)).ok()
    }
}

#[cfg(test)]
mod calibration_tests {
    use super::Calibration;
    #[test]
    fn invalid_counter_windows_and_overflows_fail_closed() {
        for (a, b, n) in [
            (10, 10, 8),
            (10, 9, 8),
            (0, 7, 8),
            (0, 80, 7),
            (0, 800, 512),
        ] {
            assert_eq!(Calibration::observed(a, b, n), None);
        }
        let c = Calibration::observed(100, 181, 8).unwrap();
        assert_eq!(c.per_irq(), 11);
        assert_eq!(c.nanoseconds(81), Some(80_000_000));
        assert_eq!(c.nanoseconds(u64::MAX), None);
    }

    #[test]
    fn equivalent_to_exact_integer_proportion_including_large_inputs() {
        for delta in [511, 6_250_000, 250_000_000, u64::MAX] {
            for n in [8, 10, 511] {
                let clock = Calibration::observed(0, delta, n).unwrap();
                for x in [0, 1, delta / 2, delta, u64::MAX / 10, u64::MAX] {
                    let exact = u128::from(x) * u128::from(n) * 10_000_000 / u128::from(delta);
                    assert_eq!(clock.nanoseconds(x), exact.try_into().ok());
                }
            }
        }
    }
}
