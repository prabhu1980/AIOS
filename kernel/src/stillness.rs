//! True idle stillness. Zero frequency at rest.

/// Sleeps until the next interrupt. Never busy-waits.
///
/// # Safety
///
/// The caller must have a wake source armed, or accept that the core remains
/// asleep. Cycle 1 calls this only after the seed loop prints completion.
pub fn enter_stillness() -> ! {
    loop {
        arch_wait();
    }
}

/// One idle wait. Used when a ring is empty and the core has nothing to drain.
pub fn idle_once() {
    arch_wait();
}

/// One cycle step owned by Ānandamaya: runs `pulse` only when work awaits,
/// otherwise rests once in hardware stillness (`HLT` / `WFI`).
pub fn cycle_step(mut has_work: impl FnMut() -> bool, mut pulse: impl FnMut()) -> bool {
    if has_work() {
        pulse();
        true
    } else {
        idle_once();
        false
    }
}

/// Infinite cycle purely owned by Ānandamaya:
/// sleeps in hardware stillness while quiet, wakes to run one bounded pulse,
/// and returns immediately to stillness forever.
pub fn run_cycle(mut has_work: impl FnMut() -> bool, mut pulse: impl FnMut()) -> ! {
    loop {
        let _ = cycle_step(&mut has_work, &mut pulse);
    }
}

fn arch_wait() {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        // SAFETY: HLT waits for interrupt and does not touch memory.
        unsafe {
            core::arch::asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        // SAFETY: WFI waits for interrupt and does not touch memory.
        unsafe {
            core::arch::asm!("wfi", options(nomem, nostack, preserves_flags));
        }
    }
    #[cfg(not(all(
        any(target_arch = "x86_64", target_arch = "aarch64"),
        target_os = "uefi"
    )))]
    {
        core::hint::spin_loop();
    }
}

#[cfg(test)]
mod tests {
    use super::{cycle_step, idle_once};

    #[test]
    fn idle_once_returns_on_host() {
        // Host tests compile the non-HLT fallback.
        idle_once();
    }

    #[test]
    fn cycle_step_runs_pulse_only_when_work_waits() {
        let mut pulses = 0u32;
        assert!(!cycle_step(|| false, || pulses += 1));
        assert_eq!(pulses, 0);
        assert!(cycle_step(|| true, || pulses += 1));
        assert_eq!(pulses, 1);
    }
}
