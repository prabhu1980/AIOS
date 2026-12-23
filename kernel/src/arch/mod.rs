//! Architecture HAL seams.

#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod aarch64;
#[cfg(not(target_os = "uefi"))]
mod host;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86_64;

/// Initializes serial, exceptions, and the architecture timer.
pub fn init() {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    x86_64::init();
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    aarch64::init();
    #[cfg(not(target_os = "uefi"))]
    host::init();
}

/// Writes text to the architecture serial console.
pub fn serial_write(text: &str) {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    x86_64::serial_write(text);
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    aarch64::serial_write(text);
    #[cfg(not(target_os = "uefi"))]
    host::serial_write(text);
}

/// Reads the monotonic counter.
pub fn read_ticks() -> u64 {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::read_ticks()
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::read_ticks()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        host::read_ticks()
    }
}

/// True when hardware interrupts are armed to wake `HLT` / `WFI` into alert stillness.
/// Returns `false` on host (no hardware interrupt controller) or when IRQs are masked.
pub fn wake_armed() -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::wake_armed()
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::wake_armed()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        false
    }
}

/// Contained halt after a panic.
pub fn halt() -> ! {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::halt()
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::halt()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        loop {
            core::hint::spin_loop();
        }
    }
}

/// Architecture name for the boot banner.
pub fn name() -> &'static str {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        "x86_64"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        "aarch64"
    }
    #[cfg(not(target_os = "uefi"))]
    {
        "host"
    }
}
