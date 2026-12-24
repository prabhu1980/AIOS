//! Policy-free deadman watchdog and monotonic hardware timer IRQ counter.
//!
//! Invoked directly from the OS-owned timer IRQ handler on `x86_64` and `aarch64`.
//! If the main cycle stops petting the watchdog past the configured *Ekādaśa*
//! multiple of IRQ ticks, the timer handler contains the stall cleanly.

#![forbid(unsafe_code)]

use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Default deadman timeout (`30 * 11 = 330` timer IRQs, ~3.3 s at 100 Hz).
pub const WATCHDOG_LIMIT_TICKS: u64 = 330;
/// Minimum allowed deadline (*Ekādaśa* beats).
pub const MIN_WATCHDOG_TICKS: u64 = 11;

static IRQ_TICKS: AtomicU64 = AtomicU64::new(0);
static LAST_PET: AtomicU64 = AtomicU64::new(0);
static LIMIT: AtomicU64 = AtomicU64::new(WATCHDOG_LIMIT_TICKS);
static ARMED: AtomicBool = AtomicBool::new(false);
static TRIPPED: AtomicBool = AtomicBool::new(false);

/// Arms the deadman watchdog anchored at the current timer IRQ count.
pub fn arm(limit_ticks: u64) {
    let clamped = if limit_ticks < MIN_WATCHDOG_TICKS {
        MIN_WATCHDOG_TICKS
    } else {
        limit_ticks
    };
    let now = IRQ_TICKS.load(Ordering::Acquire);
    LAST_PET.store(now, Ordering::Release);
    LIMIT.store(clamped, Ordering::Release);
    TRIPPED.store(false, Ordering::Release);
    ARMED.store(true, Ordering::Release);
}

/// Refreshes the deadman deadline from the live main cycle.
pub fn pet() {
    let now = IRQ_TICKS.load(Ordering::Acquire);
    LAST_PET.store(now, Ordering::Release);
}

/// Disarms the watchdog.
pub fn disarm() {
    ARMED.store(false, Ordering::Release);
}

/// True when the deadman watchdog is armed.
pub fn is_armed() -> bool {
    ARMED.load(Ordering::Acquire)
}

/// True when a timer IRQ observed a missed deadline.
pub fn is_tripped() -> bool {
    TRIPPED.load(Ordering::Acquire)
}

/// Monotonic count of OS-owned hardware timer interrupts observed since boot.
pub fn irq_ticks() -> u64 {
    IRQ_TICKS.load(Ordering::Acquire)
}

/// Called from the architecture timer IRQ handler.
///
/// Advances [`irq_ticks`] by one and returns `false` if the armed watchdog
/// deadline expired so the caller can contain the stall immediately.
pub fn on_timer_irq() -> bool {
    // The sole writer is the non-nested timer interrupt on the single active CPU.
    // Publish the head only after the corresponding sample is readable.
    let now = IRQ_TICKS.load(Ordering::Relaxed).saturating_add(1);
    crate::samples::capture(now, crate::time::ticks());
    IRQ_TICKS.store(now, Ordering::Release);
    if !ARMED.load(Ordering::Acquire) {
        return true;
    }
    let last = LAST_PET.load(Ordering::Acquire);
    let limit = LIMIT.load(Ordering::Acquire);
    if now.saturating_sub(last) > limit {
        TRIPPED.store(true, Ordering::Release);
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{
        arm, disarm, irq_ticks, is_armed, is_tripped, on_timer_irq, pet, MIN_WATCHDOG_TICKS,
    };

    #[test]
    fn watchdog_pets_keep_alive_and_stall_trips() {
        disarm();
        arm(MIN_WATCHDOG_TICKS);
        assert!(is_armed());
        assert!(!is_tripped());

        let start = irq_ticks();
        for _ in 0..MIN_WATCHDOG_TICKS {
            assert!(on_timer_irq());
        }
        assert_eq!(irq_ticks(), start + MIN_WATCHDOG_TICKS);
        pet();
        // Fresh deadline survives another full window.
        for _ in 0..MIN_WATCHDOG_TICKS {
            assert!(on_timer_irq());
        }
        // One more tick without petting trips the deadman.
        assert!(!on_timer_irq());
        assert!(is_tripped());
        disarm();
        assert!(!is_armed());
    }
}
