//! AArch64 HAL for QEMU virt. PL011 serial, CNTVCT time, panic containment.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

const UART_BASE: usize = 0x0900_0000;
const UART_DR: usize = UART_BASE;
const UART_FR: usize = UART_BASE + 0x18;
static SERIAL_READY: AtomicBool = AtomicBool::new(false);

/// Initializes the serial console.
pub fn init() {
    serial_init();
}

/// Writes text to the PL011 UART.
pub fn serial_write(text: &str) {
    if !SERIAL_READY.load(Ordering::Relaxed) {
        serial_init();
    }
    for byte in text.bytes() {
        write_byte(byte);
    }
}

/// Reads a serialized virtual counter (`ISB; MRS CNTVCT_EL0`).
pub fn read_ticks() -> u64 {
    let ticks: u64;
    // SAFETY: ISB + CNTVCT_EL0 are architected AArch64 instructions with no memory side effect.
    unsafe {
        asm!(
            "isb",
            "mrs {}, cntvct_el0",
            out(reg) ticks,
            options(nomem, nostack, preserves_flags)
        );
    }
    ticks
}

/// True when IRQ (`DAIF.I == 0`) can wake `WFI` into alert stillness.
pub fn wake_armed() -> bool {
    let daif: u64;
    // SAFETY: Reading DAIF is a non-destructive system register read.
    unsafe {
        asm!("mrs {}, daif", out(reg) daif, options(nomem, nostack, preserves_flags));
    }
    daif & (1 << 7) == 0
}

fn serial_init() {
    SERIAL_READY.store(true, Ordering::Relaxed);
}

const UART_TX_SPIN_LIMIT: u32 = 100_000;

fn write_byte(byte: u8) {
    // SAFETY: PL011 registers at 0x0900_0000 are the QEMU virt UART.
    unsafe {
        let mut remaining = UART_TX_SPIN_LIMIT;
        while read32(UART_FR) & (1 << 5) != 0 {
            if remaining == 0 {
                return;
            }
            remaining -= 1;
            core::hint::spin_loop();
        }
        write32(UART_DR, byte as u32);
    }
}

/// Contained halt used by the panic path.
/// Masks Debug/SError/IRQ/FIQ before entering final WFI stillness.
pub fn halt() -> ! {
    // SAFETY: Masking DAIF prevents stray interrupts from re-entering panicked state.
    unsafe {
        asm!("msr daifset, #0xf", options(nomem, nostack));
    }
    loop {
        // SAFETY: WFI is the AArch64 stillness instruction.
        unsafe {
            asm!("wfi", options(nomem, nostack, preserves_flags));
        }
    }
}

unsafe fn write32(addr: usize, value: u32) {
    // SAFETY: caller guarantees `addr` is a mapped MMIO register.
    unsafe {
        core::ptr::write_volatile(addr as *mut u32, value);
    }
}

unsafe fn read32(addr: usize) -> u32 {
    // SAFETY: caller guarantees `addr` is a mapped MMIO register.
    unsafe { core::ptr::read_volatile(addr as *const u32) }
}
