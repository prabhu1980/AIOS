//! x86_64 HAL for QEMU q35. COM1 serial, TSC time, panic containment.

use core::arch::asm;
use core::sync::atomic::{AtomicBool, Ordering};

const COM1: u16 = 0x3F8;
static SERIAL_READY: AtomicBool = AtomicBool::new(false);

/// Initializes the serial console.
pub fn init() {
    serial_init();
}

/// Writes text to COM1.
pub fn serial_write(text: &str) {
    if !SERIAL_READY.load(Ordering::Relaxed) {
        serial_init();
    }
    for byte in text.bytes() {
        write_byte(byte);
    }
}

/// Reads the timestamp counter.
pub fn read_ticks() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: RDTSC is available in QEMU long mode and has no memory effect.
    unsafe {
        asm!(
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

fn serial_init() {
    // SAFETY: COM1 ports are the QEMU q35 UART and are reserved for the kernel console.
    unsafe {
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x80);
        outb(COM1, 0x03);
        outb(COM1 + 1, 0x00);
        outb(COM1 + 3, 0x03);
        outb(COM1 + 2, 0xC7);
        outb(COM1 + 4, 0x0B);
    }
    SERIAL_READY.store(true, Ordering::Relaxed);
}

fn write_byte(byte: u8) {
    // SAFETY: COM1 line-status and data ports belong to the kernel console.
    unsafe {
        while inb(COM1 + 5) & 0x20 == 0 {}
        outb(COM1, byte);
    }
}

/// Contained halt used by the panic path after boot services.
pub fn halt() -> ! {
    loop {
        // SAFETY: HLT is the x86_64 stillness instruction.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

unsafe fn outb(port: u16, value: u8) {
    // SAFETY: caller guarantees `port` is a kernel-owned I/O port.
    unsafe {
        asm!("out dx, al", in("dx") port, in("al") value, options(nomem, nostack, preserves_flags));
    }
}

unsafe fn inb(port: u16) -> u8 {
    let value: u8;
    // SAFETY: caller guarantees `port` is a kernel-owned I/O port.
    unsafe {
        asm!("in al, dx", in("dx") port, out("al") value, options(nomem, nostack, preserves_flags));
    }
    value
}
