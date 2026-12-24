//! Platform services and monotonic hardware `KalaClock` bridge.

use core::cell::Cell;

use aios_vijnanamaya::KalaClock;

/// Console, clock, and durable storage seam for the runtime.
pub trait Platform {
    /// Writes text to the console.
    fn write(&mut self, text: &str);
    /// Writes a line.
    fn writeln(&mut self, text: &str) {
        self.write(text);
        self.write("\n");
    }
    /// Monotonic ticks.
    fn ticks(&self) -> u64;
    /// Architecture name.
    fn arch_name(&self) -> &'static str;
}

/// Non-regressing `KalaClock` backed by an OS-owned hardware tick/IRQ source.
///
/// Enforces *Kāla*'s strict forward arrow: even if a raw sample stalls or
/// wraps, [`KalaClock::now`] never moves backwards.
pub struct HardwareKalaClock {
    read: fn() -> u64,
    last: Cell<u64>,
}

impl HardwareKalaClock {
    /// Creates a monotonic clock reading from `read`.
    pub fn new(read: fn() -> u64) -> Self {
        let seed = read();
        Self {
            read,
            last: Cell::new(seed),
        }
    }

    /// Reads and latches the latest monotonic tick.
    pub fn sample(&self) -> u64 {
        let raw = (self.read)();
        let prev = self.last.get();
        let next = if raw > prev { raw } else { prev };
        self.last.set(next);
        next
    }
}

impl KalaClock for HardwareKalaClock {
    fn now(&self) -> u64 {
        self.sample()
    }
}

#[cfg(test)]
mod tests {
    use super::HardwareKalaClock;
    use aios_vijnanamaya::KalaClock;
    use core::sync::atomic::{AtomicU64, Ordering};

    static FAKE_HW: AtomicU64 = AtomicU64::new(10);

    fn read_fake() -> u64 {
        FAKE_HW.load(Ordering::Relaxed)
    }

    #[test]
    fn hardware_kala_clock_never_regresses() {
        FAKE_HW.store(10, Ordering::Relaxed);
        let clock = HardwareKalaClock::new(read_fake);
        assert_eq!(clock.now(), 10);
        FAKE_HW.store(25, Ordering::Relaxed);
        assert_eq!(clock.now(), 25);
        // Simulated regression must be clamped to previous latched value.
        FAKE_HW.store(12, Ordering::Relaxed);
        assert_eq!(clock.now(), 25);
        FAKE_HW.store(30, Ordering::Relaxed);
        assert_eq!(clock.now(), 30);
    }
}
