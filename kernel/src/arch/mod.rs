//! Architecture HAL seams.

#[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
mod aarch64;
#[cfg(not(target_os = "uefi"))]
mod host;
#[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
mod x86_64;

/// Fixed dispatch ABI. Entries and user page tables are supplied by the HAL.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskOp {
    Run,
    Fault,
    Overrun,
    Probe,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskExit {
    Returned(u64),
    Fault { code: u64, address: u64 },
    Preempted,
    Unavailable,
}

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
pub use aarch64::{prepare_tasks, reset_task, task_call};
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
pub use x86_64::{prepare_tasks, reset_task, task_call};

/// Host-only functional fixture. Hardware qualification always uses a UEFI guest.
#[cfg(not(target_os = "uefi"))]
pub fn task_call(slot: usize, op: TaskOp, input: u64) -> TaskExit {
    if slot >= 2 {
        return TaskExit::Unavailable;
    }
    match op {
        TaskOp::Run => TaskExit::Returned(input.wrapping_add(slot as u64 + 1)),
        TaskOp::Fault => TaskExit::Fault {
            code: 6,
            address: 1,
        },
        TaskOp::Probe => TaskExit::Fault {
            code: 14,
            address: 2,
        },
        TaskOp::Overrun => TaskExit::Preempted,
    }
}
#[cfg(not(target_os = "uefi"))]
pub fn reset_task(slot: usize) -> bool {
    slot < 2
}

/// Sleep only if the observed IRQ is still current. Called from the
/// interrupt-enabled foreground, never from an exception or critical section.
pub fn wait_after(observed: u64) {
    if !wake_armed() {
        return;
    }
    #[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
    // SAFETY: the caller has enabled interrupts. STI's interrupt shadow covers
    // HLT, so an IRQ between the masked recheck and sleep remains pending.
    unsafe {
        core::arch::asm!("cli", options(nostack));
        if crate::time::irq_ticks() == observed {
            core::arch::asm!("sti", "hlt", options(nostack));
        } else {
            core::arch::asm!("sti", options(nostack));
        }
    }
    #[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
    // SAFETY: WFI observes pending physical IRQs even while DAIF.I is set.
    // Restore the incoming mask, including unrelated exception classes.
    unsafe {
        let saved: u64;
        core::arch::asm!("mrs {}, daif","msr daifset, #2","isb",out(reg)saved,options(nostack));
        if crate::time::irq_ticks() == observed {
            core::arch::asm!("dsb sy", "wfi", options(nostack));
        }
        core::arch::asm!("msr daif, {}","isb",in(reg)saved,options(nostack));
    }
    #[cfg(not(target_os = "uefi"))]
    if crate::time::irq_ticks() == observed {
        core::hint::spin_loop()
    }
}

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
    let _ = serial_try_write(text);
}

/// Report whether every byte reached the transmitter.
pub fn serial_try_write(text: &str) -> bool {
    #[cfg(all(target_arch = "x86_64", target_os = "uefi"))]
    {
        x86_64::serial_try_write(text)
    }
    #[cfg(all(target_arch = "aarch64", target_os = "uefi"))]
    {
        aarch64::serial_try_write(text)
    }
    #[cfg(not(target_os = "uefi"))]
    {
        host::serial_write(text);
        true
    }
}

#[cfg(any(test, target_os = "uefi"))]
const UART_TX_SPIN_LIMIT: u32 = 100_000;

/// Bound each byte's wait and stop at the first timeout.
#[cfg(any(test, target_os = "uefi"))]
fn transmit(text: &str, mut ready: impl FnMut() -> bool, mut put: impl FnMut(u8)) -> bool {
    for byte in text.bytes() {
        let mut remaining = UART_TX_SPIN_LIMIT;
        while !ready() {
            if remaining == 0 {
                return false;
            }
            remaining -= 1;
            core::hint::spin_loop();
        }
        put(byte);
    }
    true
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

#[cfg(test)]
mod tests {
    #[test]
    fn tx_timeout_preserves_only_the_accepted_prefix() {
        let mut polls = 0;
        let mut bytes = Vec::new();
        let ok = super::transmit(
            "abc",
            || {
                polls += 1;
                polls == 2
            },
            |byte| bytes.push(byte),
        );
        assert!(!ok);
        assert_eq!(bytes, b"a");
        assert_eq!(polls, 2 + super::UART_TX_SPIN_LIMIT + 1);
    }
}
