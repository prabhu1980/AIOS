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
