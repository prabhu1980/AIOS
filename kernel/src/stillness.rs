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
    use super::idle_once;

    #[test]
    fn idle_once_returns_on_host() {
        // Host tests compile the non-HLT fallback.
        idle_once();
    }
}
