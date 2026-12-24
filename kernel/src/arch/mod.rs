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

/// Nonblocking console input. Only the boot console has a hardware backend.
pub fn serial_try_read() -> Option<u8> {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::serial_try_read()
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::serial_try_read()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        None
    }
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

/// Installs OS-owned exception vectors and arms the hardware timer IRQ source.
/// Returns `true` when interrupts are live and driving [`crate::watchdog::irq_ticks`].
pub fn arm_timer_irq() -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::arm_timer_irq()
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::arm_timer_irq()
    }
    #[cfg(not(target_os = "uefi"))]
    {
        false
    }
}

/// Current exception level (AArch64) or ring (x86_64) for boot diagnostics.
pub fn exception_level() -> u64 {
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::exception_level()
    }
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        0
    }
    #[cfg(not(target_os = "uefi"))]
    {
        0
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
