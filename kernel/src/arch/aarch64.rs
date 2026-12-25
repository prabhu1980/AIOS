//! AArch64 HAL for QEMU virt. PL011 serial, CNTVCT time, OS-owned EL1
//! vector table (`VBAR_EL1`), GICv2 + CNTV 100 Hz timer IRQ, watchdog, panic containment.

use core::arch::{asm, global_asm};
use core::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::TaskExit;
mod tasks;
pub(super) use tasks::{domain_call, prepare_tasks, process_run, reset_task, task_call, user_top};
pub use tasks::{writable_identity, TASK_PAGES};

const UART_BASE: usize = 0x0900_0000;
const UART_DR: usize = UART_BASE;
const UART_FR: usize = UART_BASE + 0x18;
const UART_RX_EMPTY: u32 = 1 << 4;
const UART1: usize = 0x0904_0000;
const UART1_FR: usize = UART1 + 0x18;
const UART_TX_FULL: u32 = 1 << 5;

const GICD_BASE: usize = 0x0800_0000;
const GICD_CTLR: usize = GICD_BASE;
const GICD_ISENABLER0: usize = GICD_BASE + 0x100;
const GICD_IPRIORITYR: usize = GICD_BASE + 0x400;

const GICC_BASE: usize = 0x0801_0000;
const GICC_CTLR: usize = GICC_BASE;
const GICC_PMR: usize = GICC_BASE + 0x004;
const GICC_IAR: usize = GICC_BASE + 0x00C;
const GICC_EOIR: usize = GICC_BASE + 0x010;

/// ARM Generic Virtual Timer PPI interrupt ID.
const PPI_VTIMER: u32 = 27;

static SERIAL_READY: AtomicBool = AtomicBool::new(false);
static CONTROL_READY: AtomicBool = AtomicBool::new(false);
static TIMER_RELOAD: AtomicU64 = AtomicU64::new(625_000);

global_asm!(
    ".balign 2048",
    ".global aios_aa64_vectors",
    "aios_aa64_vectors:",
    // Current EL with SP0
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_irq_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    // Current EL with SPx
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_irq_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    // Lower EL using AArch64
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    // Lower EL using AArch32
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    ".balign 128",
    "b aios_aa64_exception_stub",
    "aios_aa64_exception_stub:",
    "bl aios_aa64_exception_handler",
    "aios_aa64_irq_stub:",
    "sub sp, sp, #176",
    "stp x0, x1, [sp, #0]",
    "stp x2, x3, [sp, #16]",
    "stp x4, x5, [sp, #32]",
    "stp x6, x7, [sp, #48]",
    "stp x8, x9, [sp, #64]",
    "stp x10, x11, [sp, #80]",
    "stp x12, x13, [sp, #96]",
    "stp x14, x15, [sp, #112]",
    "stp x16, x17, [sp, #128]",
    "stp x18, x29, [sp, #144]",
    "str x30, [sp, #160]",
    "bl aios_aa64_irq_handler",
    "ldr x30, [sp, #160]",
    "ldp x18, x29, [sp, #144]",
    "ldp x16, x17, [sp, #128]",
    "ldp x14, x15, [sp, #112]",
    "ldp x12, x13, [sp, #96]",
    "ldp x10, x11, [sp, #80]",
    "ldp x8, x9, [sp, #64]",
    "ldp x6, x7, [sp, #48]",
    "ldp x4, x5, [sp, #32]",
    "ldp x2, x3, [sp, #16]",
    "ldp x0, x1, [sp, #0]",
    "add sp, sp, #176",
    "eret",
);

extern "C" {
    static aios_aa64_vectors: u8;
}

#[no_mangle]
extern "C" fn aios_aa64_exception_handler() -> ! {
    serial_write("exception contained\n");
    halt();
}

#[no_mangle]
extern "C" fn aios_aa64_irq_handler() {
    // SAFETY: GICC MMIO at 0x0801_0000 is owned by the kernel after ExitBootServices.
    let iar = unsafe { read32(GICC_IAR) };
    let intid = iar & 0x3FF;
    let mut tripped = false;
    if intid == PPI_VTIMER {
        let reload = TIMER_RELOAD.load(Ordering::Relaxed);
        // SAFETY: Rearming CNTV_TVAL_EL0 clears the level-triggered PPI before EOI.
        unsafe {
            asm!("msr cntv_tval_el0, {}", in(reg) reload, options(nomem, nostack));
        }
        if !crate::watchdog::on_timer_irq() {
            tripped = true;
        }
    }
    if intid < 1020 {
        // SAFETY: Acknowledge matching interrupt ID on GICv2 CPU interface.
        unsafe {
            write32(GICC_EOIR, iar);
        }
    }
    if tripped {
        serial_write("watchdog tripped\n");
        halt();
    }
}

/// Initializes the serial console.
pub fn init() {
    serial_init();
}

/// Returns the current ARM exception level (`1` = EL1 kernel, `2` = EL2 hypervisor).
pub fn exception_level() -> u64 {
    let raw: u64;
    // SAFETY: Reading CurrentEL is a non-destructive system register read.
    unsafe {
        asm!("mrs {}, CurrentEL", out(reg) raw, options(nomem, nostack, preserves_flags));
    }
    (raw >> 2) & 0x3
}

/// Installs OS-owned `VBAR_EL1` exception vectors, configures GICv2 for PPI 27,
/// arms the ARM Generic Virtual Timer at ~100 Hz, and unmasks IRQ (`DAIF.I`).
pub fn arm_timer_irq() -> bool {
    if exception_level() != 1 {
        return false;
    }
    let cntfrq: u64;
    // SAFETY: Reading CNTFRQ_EL0 is non-destructive and yields the timer frequency.
    unsafe {
        asm!("mrs {}, cntfrq_el0", out(reg) cntfrq, options(nomem, nostack, preserves_flags));
    }
    if cntfrq == 0 {
        return false;
    }
    let reload = (cntfrq / 100).max(1);
    TIMER_RELOAD.store(reload, Ordering::Relaxed);

    // SAFETY: Interrupts are masked while installing VBAR_EL1, GICv2, and CNTV.
    unsafe {
        asm!("msr daifset, #0x2", options(nomem, nostack));
        let vbar = core::ptr::addr_of!(aios_aa64_vectors) as u64;
        asm!("msr vbar_el1, {}", in(reg) vbar, options(nomem, nostack));
        asm!("isb", options(nomem, nostack));

        // Configure GICv2 distributor & CPU interface for PPI 27 (virtual timer).
        write32(GICD_CTLR, 0);
        write32(GICD_ISENABLER0, 1 << PPI_VTIMER);
        let prio_word = GICD_IPRIORITYR + ((PPI_VTIMER as usize) / 4) * 4;
        let shift = ((PPI_VTIMER as usize) % 4) * 8;
        let cur = read32(prio_word) & !(0xFF << shift);
        write32(prio_word, cur | (0x80 << shift));
        write32(GICD_CTLR, 1);

        write32(GICC_PMR, 0xFF);
        write32(GICC_CTLR, 1);

        // Arm virtual timer and unmask IRQ.
        asm!("msr cntv_tval_el0, {}", in(reg) reload, options(nomem, nostack));
        asm!("msr cntv_ctl_el0, {}", in(reg) 1u64, options(nomem, nostack));
        asm!("isb", options(nomem, nostack));
        asm!("msr daifclr, #0x2", options(nomem, nostack));
    }
    wake_armed()
}

/// Writes text to the PL011 UART.
pub fn serial_write(text: &str) {
    let _ = serial_try_write(text);
}

pub fn serial_try_write(text: &str) -> bool {
    if !SERIAL_READY.load(Ordering::Relaxed) {
        serial_init();
    }
    // SAFETY: PL011 registers at 0x0900_0000 are the QEMU virt UART.
    unsafe {
        super::transmit(
            text,
            || read32(UART_FR) & (1 << 5) == 0,
            |byte| write32(UART_DR, byte as u32),
        )
    }
}

/// Poll the PL011 receiver on a timer wake without enabling a UART IRQ.
pub fn serial_try_read() -> Option<u8> {
    // SAFETY: QEMU virt maps this PL011 at UART_BASE. The foreground loop is
    // the only consumer of UART_DR and reads it only while FR.RXFE is clear.
    unsafe {
        if read32(UART_FR) & UART_RX_EMPTY != 0 {
            return None;
        }
        Some(read32(UART_DR) as u8)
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

/// Requires QEMU virt >= 9.1, secure=off and an explicit second -serial.
/// The ID check identifies a mapped device. It cannot probe absent MMIO.
pub(super) fn control_init() -> bool {
    if CONTROL_READY.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: this machine profile maps the second PL011 at UART1. Only the
    // foreground touches it. Leave UART interrupts masked and poll the FIFO.
    unsafe {
        if read32(UART1 + 0xfe0) != 0x11 || read32(UART1 + 0xfe4) != 0x10 {
            return false;
        }
        write32(UART1 + 0x30, 0); // disable while configuring
        write32(UART1 + 0x38, 0); // IMSC
        write32(UART1 + 0x44, 0x7ff); // ICR
        write32(UART1 + 0x24, 13); // IBRD, 24 MHz reference, 115200 baud
        write32(UART1 + 0x28, 1); // FBRD
        write32(UART1 + 0x2c, 0x70); // 8N1, FIFOs enabled
        write32(UART1 + 0x30, 0x301); // RXE, TXE, UARTEN
    }
    CONTROL_READY.store(true, Ordering::Relaxed);
    true
}

pub(super) fn control_read() -> Option<u8> {
    // SAFETY: read the reserved UART1 data register only when RXFE is clear.
    unsafe {
        if !CONTROL_READY.load(Ordering::Relaxed) || read32(UART1_FR) & UART_RX_EMPTY != 0 {
            return None;
        }
        Some(read32(UART1) as u8)
    }
}

pub(super) fn control_write(byte: u8) -> bool {
    // SAFETY: write to the reserved UART1 only when there is FIFO space.
    unsafe {
        if !CONTROL_READY.load(Ordering::Relaxed) || read32(UART1_FR) & UART_TX_FULL != 0 {
            return false;
        }
        write32(UART1, byte as u32);
    }
    true
}

fn serial_init() {
    SERIAL_READY.store(true, Ordering::Relaxed);
}

/// Contained halt used by the panic, exception, and watchdog paths.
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

/// EL1 only. A masked IRQ is a WFI wake source. Never expose the UART
/// SPIs to EL0's preemption path, which is reserved for the timer.
pub(super) fn wait_serial(
    observed: u64,
    window: Option<crate::wake::Window>,
) -> crate::wake::Notice {
    use crate::wake::{Cause, Notice};
    if !wake_armed() || !CONTROL_READY.load(Ordering::Acquire) {
        return Notice::RETRY;
    }
    const UART_SPIS: u32 = (1 << 1) | (1 << 8); // QEMU virt SPI 1 and 8
    const MASK: usize = 0x38;
    const RX: u32 = (1 << 4) | (1 << 6);
    // SAFETY: single CPU on virt with two PL011s and GICv2. Preserve the
    // incoming DAIF. The two dedicated SPIs are inactive on entry and must
    // be disabled, deasserted and cleared before unmasking the timer again.
    unsafe {
        let saved: u64;
        asm!("mrs {}, daif","msr daifset, #2","isb",out(reg)saved,options(nostack));
        let periods = window.map_or(Some(1), |w| w.periods(read_ticks()));
        let reload = TIMER_RELOAD.load(Ordering::Relaxed);
        let limit = periods.and_then(|n| reload.checked_mul(u64::from(n)));
        if crate::time::irq_ticks() != observed
            || !matches!(limit, Some(1..=0x7fffffff))
            || read32(GICD_ISENABLER0 + 4) & UART_SPIS != 0
        {
            asm!("msr daif, {}",in(reg)saved,options(nostack));
            return Notice::RETRY;
        }
        let sample = |cause| {
            Notice::sample(
                cause,
                read32(UART_FR) & UART_RX_EMPTY == 0,
                read32(UART1_FR) & UART_RX_EMPTY == 0,
            )
        };
        let ready = || {
            let n = sample(Cause::Ready);
            n.primary || n.reserved
        };
        if ready() {
            let n = sample(Cause::Ready);
            asm!("msr daif, {}",in(reg)saved,options(nostack));
            return n;
        }
        for irq in [33usize, 40] {
            let shift = 8 * (irq % 4);
            for (base, value) in [(GICD_IPRIORITYR, 0x80u32), (GICD_BASE + 0x800, 1)] {
                let word = base + (irq / 4) * 4;
                write32(word, (read32(word) & !(255 << shift)) | (value << shift));
            }
        }
        let primary = read32(UART_BASE + MASK);
        let reserved = read32(UART1 + MASK);
        write32(UART_BASE + MASK, RX);
        write32(UART1 + MASK, RX);
        write32(GICD_ISENABLER0 + 4, UART_SPIS);
        asm!("dsb sy", "isb", options(nostack));
        let previous: u64;
        asm!("mrs {}, cntv_cval_el0",out(reg)previous,options(nostack));
        let start = read_ticks();
        let at = start.saturating_add(limit.unwrap_or(reload));
        let cause = if previous <= start {
            Cause::Timer
        } else if ready() {
            Cause::Ready
        } else if window.is_none() {
            // The ordinary compare stays live even for a serial wake.
            asm!("dsb sy", "wfi", "isb", options(nostack));
            let pending = read32(GICD_BASE + 0x204) & UART_SPIS;
            let n = sample(Cause::Ready);
            if read_ticks() >= previous {
                Cause::Timer
            } else if (n.primary && pending == 1 << 1) || (n.reserved && pending == 1 << 8) {
                Cause::Serial
            } else if n.primary || n.reserved {
                Cause::Ready
            } else {
                Cause::Retry
            }
        } else if window.is_some_and(|w| at >= w.deadline()) {
            Cause::Retry
        } else {
            // Program an absolute comparator. If the original timer became
            // due while we armed, put it back immediately, preserving its
            // pending edge. On an early UART wake restore the old deadline,
            // never a fresh interval measured from the end of the handler.
            asm!("msr cntv_cval_el0, {}","isb",in(reg)at,options(nostack));
            if read_ticks() >= previous {
                asm!("msr cntv_cval_el0, {}","isb",in(reg)previous,options(nostack));
                Cause::Timer
            } else {
                asm!("dsb sy", "wfi", "isb", options(nostack));
                let pending = read32(GICD_BASE + 0x204) & UART_SPIS;
                if read_ticks() >= at {
                    Cause::Timer
                } else {
                    asm!("msr cntv_cval_el0, {}","isb",in(reg)previous,options(nostack));
                    if pending != 0 && ready() {
                        Cause::Serial
                    } else {
                        Cause::Retry
                    }
                }
            }
        };
        let notice = sample(cause);
        write32(GICD_BASE + 0x184, UART_SPIS);
        write32(UART_BASE + MASK, primary);
        write32(UART1 + MASK, reserved);
        asm!("dsb sy", options(nostack));
        write32(GICD_BASE + 0x284, UART_SPIS);
        asm!("dsb sy","isb","msr daif, {}","isb",in(reg)saved,options(nostack));
        notice
    }
}
