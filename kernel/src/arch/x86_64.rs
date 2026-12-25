//! x86_64 HAL for QEMU q35. COM1 serial, TSC time, OS-owned IDT,
//! remapped 8259 PIC + PIT 100 Hz timer IRQ, watchdog enforcement, panic containment.

use core::arch::asm;
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

mod tasks;
pub(super) use tasks::{domain_call, prepare_tasks, process_run, reset_task, task_call, user_top};
pub use tasks::{writable_identity, TASK_PAGES};

const COM1: u16 = 0x3F8;
const COM2: u16 = 0x2F8;
const PIC1_CMD: u16 = 0x20;
const PIC1_DATA: u16 = 0x21;
const PIC2_CMD: u16 = 0xA0;
const PIC2_DATA: u16 = 0xA1;
const PIT_CH0: u16 = 0x40;
const PIT_CMD: u16 = 0x43;
/// 1_193_182 Hz / 11_932 ≈ 100.0 Hz OS timer heartbeat.
const PIT_DIVISOR_100HZ: u16 = 11_932;

const IDT_LEN: usize = 256;
const IDT_ATTR_INT_GATE: u8 = 0x8E;
const IRQ_TIMER_VEC: usize = 0x20;

static PIT_ONCE: AtomicBool = AtomicBool::new(false);
static SERIAL_READY: AtomicBool = AtomicBool::new(false);
static CONTROL_READY: AtomicBool = AtomicBool::new(false);

#[repr(C)]
#[derive(Clone, Copy)]
struct IdtEntry {
    offset_low: u16,
    selector: u16,
    ist: u8,
    type_attr: u8,
    offset_mid: u16,
    offset_high: u32,
    zero: u32,
}

impl IdtEntry {
    const fn missing() -> Self {
        Self {
            offset_low: 0,
            selector: 0,
            ist: 0,
            type_attr: 0,
            offset_mid: 0,
            offset_high: 0,
            zero: 0,
        }
    }

    fn gate(handler: usize, selector: u16, type_attr: u8) -> Self {
        Self {
            offset_low: handler as u16,
            selector,
            ist: 0,
            type_attr,
            offset_mid: (handler >> 16) as u16,
            offset_high: (handler >> 32) as u32,
            zero: 0,
        }
    }
}

#[repr(C, packed)]
struct IdtPtr {
    limit: u16,
    base: u64,
}

#[repr(C, align(16))]
struct IdtCell(UnsafeCell<[IdtEntry; IDT_LEN]>);

// SAFETY: Written only by the single boot CPU with interrupts masked,
// initially for IRQ0 and then when installing the task gates.
unsafe impl Sync for IdtCell {}

static IDT: IdtCell = IdtCell(UnsafeCell::new([IdtEntry::missing(); IDT_LEN]));

// The IRQ stub and CPL3 gates share the register layout in x86_64/entry.S.

extern "C" {
    fn aios_x86_64_timer_stub();
    fn aios_x86_64_uart_stub();
    fn aios_x86_64_spurious_stub();
}

#[no_mangle]
extern "C" fn aios_x86_64_exception_handler() -> ! {
    serial_write("exception contained\n");
    halt();
}

#[no_mangle]
extern "C" fn aios_x86_64_timer_handler() -> u32 {
    // Send EOI first so we do not wedge the PIC if the watchdog halts.
    // SAFETY: Master 8259 PIC command port is owned by the kernel after ExitBootServices.
    unsafe {
        if PIT_ONCE.swap(false, Ordering::AcqRel) {
            outb(PIT_CMD, 0x36);
            outb(PIT_CH0, PIT_DIVISOR_100HZ as u8);
            outb(PIT_CH0, (PIT_DIVISOR_100HZ >> 8) as u8);
        }
        outb(PIC1_CMD, 0x20);
    }
    if !crate::watchdog::on_timer_irq() {
        serial_write("watchdog tripped\n");
        halt();
    }
    u32::from(tasks::account_tick())
}

/// Initializes the serial console.
pub fn init() {
    serial_init();
}

/// Installs the OS-owned IDT, remaps the 8259 PIC with only IRQ0 unmasked,
/// configures PIT channel 0 to ~100 Hz, and enables interrupts (`sti`).
pub fn arm_timer_irq() -> bool {
    if tasks::prepared() {
        // The live IDT includes the syscall and fault gates. Do not erase them.
        return wake_armed();
    }
    let cs: u16;
    // SAFETY: Reading CS in long mode is non-destructive and yields the live code selector.
    unsafe {
        asm!("cli", options(nomem, nostack));
        asm!("mov {:x}, cs", out(reg) cs, options(nomem, nostack, preserves_flags));
    }

    let exc_addr = aios_x86_64_exception_handler as *const () as usize;
    let timer_addr = aios_x86_64_timer_stub as *const () as usize;
    let spurious_addr = aios_x86_64_spurious_stub as *const () as usize;

    // SAFETY: Interrupts are masked (`cli`) and single-core boot owns `IDT`.
    unsafe {
        let table = &mut *IDT.0.get();
        for entry in table.iter_mut() {
            *entry = IdtEntry::gate(spurious_addr, cs, IDT_ATTR_INT_GATE);
        }
        // CPU exceptions 0..=31 enter containment rather than triple-faulting.
        for slot in table.iter_mut().take(32) {
            *slot = IdtEntry::gate(exc_addr, cs, IDT_ATTR_INT_GATE);
        }
        table[IRQ_TIMER_VEC] = IdtEntry::gate(timer_addr, cs, IDT_ATTR_INT_GATE);

        let serial_gate = IdtEntry::gate(
            aios_x86_64_uart_stub as *const () as usize,
            cs,
            IDT_ATTR_INT_GATE,
        );
        table[IRQ_TIMER_VEC + 3] = serial_gate;
        table[IRQ_TIMER_VEC + 4] = serial_gate;
        let idtr = IdtPtr {
            limit: (core::mem::size_of::<[IdtEntry; IDT_LEN]>() - 1) as u16,
            base: table.as_ptr() as u64,
        };
        asm!("lidt [{}]", in(reg) &idtr, options(readonly, nostack, preserves_flags));

        // Remap 8259 PICs: master -> 0x20..0x27, slave -> 0x28..0x2F.
        outb(PIC1_CMD, 0x11);
        io_wait();
        outb(PIC2_CMD, 0x11);
        io_wait();
        outb(PIC1_DATA, 0x20);
        io_wait();
        outb(PIC2_DATA, 0x28);
        io_wait();
        outb(PIC1_DATA, 0x04);
        io_wait();
        outb(PIC2_DATA, 0x02);
        io_wait();
        outb(PIC1_DATA, 0x01);
        io_wait();
        outb(PIC2_DATA, 0x01);
        io_wait();
        // Mask all legacy IRQs except IRQ0 (PIT timer).
        outb(PIC1_DATA, 0xFE);
        outb(PIC2_DATA, 0xFF);

        // Program PIT channel 0 to mode 3 (square wave), ~100 Hz.
        outb(PIT_CMD, 0x36);
        outb(PIT_CH0, (PIT_DIVISOR_100HZ & 0xFF) as u8);
        outb(PIT_CH0, (PIT_DIVISOR_100HZ >> 8) as u8);

        asm!("sti", options(nomem, nostack));
    }
    wake_armed()
}

/// Writes text to COM1.
pub fn serial_write(text: &str) {
    let _ = serial_try_write(text);
}

pub fn serial_try_write(text: &str) -> bool {
    if !SERIAL_READY.load(Ordering::Relaxed) {
        serial_init();
    }
    // SAFETY: COM1 line-status and data ports belong to the kernel console.
    unsafe { super::transmit(text, || inb(COM1 + 5) & 0x20 != 0, |byte| outb(COM1, byte)) }
}

/// Poll COM1 once on a timer wake. IRQ4 stays masked.
pub fn serial_try_read() -> Option<u8> {
    // SAFETY: serial_init reserves COM1 and clears DLAB. Only the foreground
    // loop consumes the receiver buffer, and only when LSR.DR indicates data.
    unsafe {
        if inb(COM1 + 5) & 1 == 0 {
            return None;
        }
        Some(inb(COM1))
    }
}

/// Reads a serialized monotonic timestamp counter (`LFENCE; RDTSC`).
pub fn read_ticks() -> u64 {
    let lo: u32;
    let hi: u32;
    // SAFETY: LFENCE + RDTSC are available in x86_64 long mode and have no memory side effect.
    unsafe {
        asm!(
            "lfence",
            "rdtsc",
            out("eax") lo,
            out("edx") hi,
            options(nomem, nostack, preserves_flags)
        );
    }
    ((hi as u64) << 32) | (lo as u64)
}

/// True when maskable hardware interrupts (`RFLAGS.IF`) can wake `HLT`.
pub fn wake_armed() -> bool {
    let rflags: u64;
    // SAFETY: Reading RFLAGS onto the stack and popping into a register has no side effect.
    unsafe {
        asm!(
            "pushfq",
            "pop {}",
            out(reg) rflags,
            options(nomem, preserves_flags)
        );
    }
    rflags & (1 << 9) != 0
}

/// Reserve COM2. The foreground enables IRQ3 only during a settled stop.
pub(super) fn control_init() -> bool {
    if CONTROL_READY.load(Ordering::Relaxed) {
        return true;
    }
    // SAFETY: the foreground owns COM2. An absent ISA port cannot echo both
    // scratch patterns. DLAB is clear before touching IER and on return.
    unsafe {
        for pattern in [0x55, 0xaa] {
            outb(COM2 + 7, pattern);
            if inb(COM2 + 7) != pattern {
                return false;
            }
        }
        outb(COM2 + 3, 0x03);
        outb(COM2 + 1, 0);
        outb(COM2 + 3, 0x83);
        outb(COM2, 1); // divisor 1, 115200 baud
        outb(COM2 + 1, 0);
        outb(COM2 + 3, 0x03); // 8N1
        outb(COM2 + 2, 0x07); // enable FIFO, clear both queues
        outb(COM2 + 4, 0x03); // DTR and RTS, IRQ output off
    }
    CONTROL_READY.store(true, Ordering::Relaxed);
    true
}

pub(super) fn control_read() -> Option<u8> {
    // SAFETY: only the foreground consumes initialized COM2, once per poll.
    unsafe {
        if !CONTROL_READY.load(Ordering::Relaxed) || inb(COM2 + 5) & 1 == 0 {
            return None;
        }
        Some(inb(COM2))
    }
}

pub(super) fn control_write(byte: u8) -> bool {
    // SAFETY: COM2 is reserved above. Return immediately if THR is busy.
    unsafe {
        if !CONTROL_READY.load(Ordering::Relaxed) || inb(COM2 + 5) & 0x20 == 0 {
            return false;
        }
        outb(COM2, byte);
    }
    true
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

/// Contained halt used by the panic, exception, and watchdog paths.
/// Masks interrupts first so stray events cannot re-enter halted state.
pub fn halt() -> ! {
    // SAFETY: CLI prevents re-entry into corrupted state before final HLT stillness.
    unsafe {
        asm!("cli", options(nomem, nostack));
    }
    loop {
        // SAFETY: HLT is the x86_64 stillness instruction.
        unsafe {
            asm!("hlt", options(nomem, nostack, preserves_flags));
        }
    }
}

#[inline]
unsafe fn io_wait() {
    // SAFETY: Port 0x80 is the standard x86 POST delay port.
    unsafe {
        outb(0x80, 0x00);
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

/// Foreground wait. Only a settled stop may change the timer. UART interrupts are unmasked only
/// across the HLT shadow and never while an ordinary task can run.
pub(super) fn wait_serial(
    observed: u64,
    window: Option<crate::wake::Window>,
) -> crate::wake::Notice {
    use crate::wake::{Cause, Notice};
    if !wake_armed() || !CONTROL_READY.load(Ordering::Acquire) {
        return Notice::RETRY;
    }
    // SAFETY: q35, one CPU, initialized IDT and PIC. Only this foreground
    // owns the PIT and the IERs. CLI brackets every arm/check and restore.
    // No FIFO byte is consumed. The dedicated stub masks both serial lines
    // before EOI, so a level that stays asserted cannot block the timer.
    unsafe {
        asm!("cli", options(nostack));
        let periods = window.map_or(Some(1), |w| w.periods(read_ticks()));
        if crate::time::irq_ticks() != observed || periods.is_none() || inb(PIC1_DATA) != 0xfe {
            asm!("sti", options(nostack));
            return Notice::RETRY;
        }
        let sample = |cause| Notice::sample(cause, inb(COM1 + 5) & 1 != 0, inb(COM2 + 5) & 1 != 0);
        let early = sample(Cause::Ready);
        if early.primary || early.reserved {
            asm!("sti", options(nostack));
            return early;
        }
        let divisor = PIT_DIVISOR_100HZ * periods.unwrap_or(1);
        outb(COM2 + 4, 0x0b);
        outb(COM1 + 1, 1);
        outb(COM2 + 1, 1);
        outb(PIC1_DATA, 0xe6); // IRQ0, IRQ3 and IRQ4 only
        let cause = if inb(COM1 + 5) & 1 != 0 || inb(COM2 + 5) & 1 != 0 {
            Cause::Ready
        } else {
            // Mode 0, terminal count. In the timer handler re-arm mode 3
            // immediately, even if the foreground never runs again.
            if window.is_some() {
                PIT_ONCE.store(true, Ordering::Release);
                outb(PIT_CMD, 0x30);
                outb(PIT_CH0, divisor as u8);
                outb(PIT_CH0, (divisor >> 8) as u8);
            }
            asm!("sti", "hlt", "cli", options(nostack));
            if window.is_some() && PIT_ONCE.swap(false, Ordering::AcqRel) {
                outb(PIT_CMD, 0x36);
                outb(PIT_CH0, PIT_DIVISOR_100HZ as u8);
                outb(PIT_CH0, (PIT_DIVISOR_100HZ >> 8) as u8);
            }
            if crate::time::irq_ticks() != observed {
                Cause::Timer
            } else if inb(PIC1_DATA) == 0xfe && (inb(COM1 + 5) & 1 != 0 || inb(COM2 + 5) & 1 != 0) {
                Cause::Serial
            } else {
                Cause::Retry
            }
        };
        let notice = sample(cause);
        outb(PIC1_DATA, 0xfe);
        outb(COM1 + 1, 0);
        outb(COM2 + 1, 0);
        outb(COM2 + 4, 0x03);
        asm!("sti", options(nostack));
        notice
    }
}
