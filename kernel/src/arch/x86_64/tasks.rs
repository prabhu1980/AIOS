//! Eight independently resettable CPL3 slots for the single-CPU q35 handoff.
//! The page pool lives inside the loaded EFI image. Its low identity alias
//! is kernel-only, as is the existing q35 identity mapping it shares.
//! Each private CR3 maps one RX page, one RW/NX user stack page and a
//! guarded four-page RW/NX ring 0 interrupt stack. No firmware allocations.

use super::super::{Image, ProcessStop, TaskExit};
use super::{wake_armed, IdtEntry, IdtPtr, IDT, IDT_ATTR_INT_GATE};
use core::{
    arch::{asm, global_asm, x86_64::__cpuid},
    cell::UnsafeCell,
    ptr,
    sync::atomic::{AtomicBool, AtomicU8, Ordering},
};

global_asm!(include_str!("entry.S"));

extern "win64" {
    fn aios_task_enter(frame: *mut Call);
    fn aios_task_return();
    fn aios_task_block();
    fn aios_task_undefined();
    fn aios_task_gp();
    fn aios_task_page_fault();
}

// Layout shared with entry.S. The register array in pop order and the
// five IRETQ words are one contiguous, CPL0-only return frame.
#[repr(C, align(16))]
struct Call {
    root: u64,
    exit: u64,
    data: u64,
    extent: u64,
    regs: [u64; 15],
    rip: u64,
    cs: u64,
    flags: u64,
    rsp: u64,
    ss: u64,
    fx: [u8; 512],
}

// Only IRETQ consumes saved flags. Accept the CPU's resume flag (RF)
// independently of the user arithmetic, direction and ID flags.
const fn valid_flags(flags: u64) -> bool {
    const REQUIRED: u64 = 0x202; // IF and architectural bit 1
    const USER: u64 = 0x8d5 | (1 << 10) | (1 << 21);
    const RF: u64 = 1 << 16;
    flags & REQUIRED == REQUIRED && flags & !(REQUIRED | USER | RF) == 0
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(offset_of!(Call, root) == 0 && offset_of!(Call, exit) == 8);
    assert!(offset_of!(Call, data) == 16 && offset_of!(Call, regs) == 32);
    assert!(offset_of!(Call, rip) == 152 && offset_of!(Call, cs) == 160);
    assert!(offset_of!(Call, flags) == 168 && offset_of!(Call, rsp) == 176);
    assert!(offset_of!(Call, ss) == 184 && offset_of!(Call, fx) == 192);
    assert!(size_of::<Call>() == 704);
    assert!(valid_flags(0x202) && valid_flags(0x10646)); // q35 IRQ
    assert!(!valid_flags(0x10446)); // IF clear
    assert!(!valid_flags(0x11646) && !valid_flags(0x12646)); // IOPL
    assert!(!valid_flags(0x14646) && !valid_flags(0x30646)); // NT, VM
    assert!(!valid_flags(0x10746)); // unsupported single-step
};

const FRESH: u64 = 0;
const EXITED: u64 = 1;
const PREEMPTED: u64 = 2;
const BLOCKED: u64 = 3;
const DOMAIN_IDLE: u64 = 4;
const CONSUMED: u64 = u64::MAX;

impl Call {
    // Keep the entire static bank in zero-fill storage. No slot is usable
    // until prepare_pool installs EMPTY with its architectural defaults.
    const COLD: Self = Self {
        root: 0,
        exit: FRESH,
        data: 0,
        extent: 0,
        regs: [0; 15],
        rip: 0,
        cs: 0,
        flags: 0,
        rsp: 0,
        ss: 0,
        fx: [0; 512],
    };
    const EMPTY: Self = Self {
        cs: 0x1b,
        flags: 0x202,
        ss: 0x23,
        fx: {
            let mut state = [0; 512];
            state[0] = 0x7f; // default x87 control word
            state[1] = 0x03;
            state[24] = 0x80; // default MXCSR
            state[25] = 0x1f;
            state
        },
        ..Self::COLD
    };

    fn valid_return(&self, slot: usize) -> bool {
        let top = user_top(slot);
        self.cs == 0x1b
            && self.ss == 0x23
            && valid_flags(self.flags)
            && (CODE..CODE + self.extent).contains(&self.rip)
            && (top - PAGE as u64 + 8..=top).contains(&self.rsp)
    }
}

const SLOTS: usize = 8;
const WORKERS: usize = 2;
const PAGE: usize = 4096;
const USER_BASE: u64 = 1 << 39;
const CODE: u64 = USER_BASE + PAGE as u64;
// Leave a guard above the last user stack and below the IRQ stack.
const IRQ_PAGE: usize = stack_page(SLOTS - 1) + 2;
const IRQ_PAGES: usize = 4;
const IRQ_TOP: u64 = USER_BASE + ((IRQ_PAGE + IRQ_PAGES) * PAGE) as u64;
const PRESENT: u64 = 1;
const WRITE: u64 = 2;
const USER: u64 = 4;
const NX: u64 = 1 << 63;
const FRAME_MASK: u64 = 0x000f_ffff_ffff_f000;
const SLICE_TICKS: u8 = 3;

const fn stack_page(slot: usize) -> usize {
    3 + slot * 2
}

pub(in crate::arch) const fn user_top(slot: usize) -> u64 {
    USER_BASE + ((stack_page(slot) + 1) * PAGE) as u64
}

#[repr(C, align(4096))]
struct Pool {
    root: [u64; 512],
    l3: [u64; 512],
    l2: [u64; 512],
    leaf: [u64; 512],
    code: [u8; PAGE],
    stack: [u8; PAGE],
    irq: [[u8; PAGE]; IRQ_PAGES],
}

pub const TASK_PAGES: usize = core::mem::size_of::<[Pool; SLOTS]>() / PAGE;

const _: () = {
    assert!(TASK_PAGES == 10 * SLOTS);
    assert!(stack_page(0) > 2 && IRQ_PAGE + IRQ_PAGES < 512);
};

impl Pool {
    const ZERO: Self = Self {
        root: [0; 512],
        l3: [0; 512],
        l2: [0; 512],
        leaf: [0; 512],
        code: [0; PAGE],
        stack: [0; PAGE],
        irq: [[0; PAGE]; IRQ_PAGES],
    };
}

#[repr(C, align(16))]
struct Descriptors {
    gdt: [u64; 7],
    tss: [u8; 104],
}

struct Storage {
    frames: UnsafeCell<[Call; SLOTS]>,
    pools: UnsafeCell<[Pool; SLOTS]>,
    descriptors: UnsafeCell<Descriptors>,
}

// SAFETY: Single boot CPU. Only the holder of BUSY mutates idle pools.
// GDT/TSS are installed once with interrupts masked, then owned by the CPU.
unsafe impl Sync for Storage {}

static STORAGE: Storage = Storage {
    frames: UnsafeCell::new([const { Call::COLD }; SLOTS]),
    pools: UnsafeCell::new([const { Pool::ZERO }; SLOTS]),
    descriptors: UnsafeCell::new(Descriptors {
        gdt: [0; 7],
        tss: [0; 104],
    }),
};
static READY: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static REMAINING: AtomicU8 = AtomicU8::new(0);

pub(super) fn prepared() -> bool {
    READY.load(Ordering::Acquire)
}

// Only IRQ0 spends the budget. Entry and exit write it with IRQs masked.
// A separate countdown keeps slicing independent of clock rollover.
pub(super) fn account_tick() -> bool {
    let left = REMAINING.load(Ordering::Acquire);
    if left == 0 {
        return false;
    }
    REMAINING.store(left - 1, Ordering::Release);
    left == 1
}

/// Check the inherited q35 mapping before borrowing physical RAM. Firmware
/// provides identity aliases for the page-table structures themselves. Walk
/// all four levels including 1 GiB and 2 MiB leaves, honoring ancestor RW.
pub fn writable_identity(pa: u64) -> bool {
    if pa == 0 || pa >= USER_BASE || pa & (PAGE as u64 - 1) != 0 {
        return false;
    }
    let (cr3, cr4): (u64, u64);
    // SAFETY: CPL0 in the inherited kernel address space, prior to dispatch.
    unsafe {
        asm!("mov {}, cr3", "mov {}, cr4", out(reg) cr3, out(reg) cr4, options(nostack, preserves_flags));
    }
    if cr4 & (1 << 12) != 0 {
        return false;
    }
    let mut table = cr3 & FRAME_MASK;
    for shift in [39u32, 30, 21, 12] {
        if table == 0 || table >= USER_BASE {
            return false;
        }
        let offset = ((pa >> shift) & 511) * 8;
        // SAFETY: The live CR3 or a present non-leaf entry supplied this
        // aligned table. The index is within its 4 KiB identity alias.
        let entry = unsafe { ptr::read_volatile((table + offset) as *const u64) };
        if entry & (PRESENT | WRITE) != PRESENT | WRITE {
            return false;
        }
        if shift == 12 || entry & (1 << 7) != 0 {
            let mask = FRAME_MASK & !((1u64 << shift) - 1);
            return shift != 39 && entry & mask == pa & mask;
        }
        table = entry & FRAME_MASK;
    }
    false
}

fn prepare_pool(slot: usize, image: Image) -> bool {
    let root: u64;
    // SAFETY: The q35 UEFI handoff supplies a four-level identity map.
    // Only the kernel CR3 is active when creating or resetting a pool.
    unsafe {
        asm!("mov {}, cr3", out(reg) root, options(nostack, preserves_flags));
        let identity = ptr::read_volatile((root & FRAME_MASK) as *const u64);
        let p = &mut (*STORAGE.pools.get())[slot];
        let frame = &mut (*STORAGE.frames.get())[slot];
        let size = core::mem::size_of_val(image);
        if size == 0
            || size > PAGE
            || identity & PRESENT == 0
            || p.root.as_ptr() as u64 & (PAGE as u64 - 1) != 0
            || (p as *mut Pool as u64) + core::mem::size_of::<Pool>() as u64 > USER_BASE
        {
            return false;
        }
        ptr::write_bytes(p, 0, 1);
        *frame = Call::EMPTY;
        frame.extent = size as u64;
        frame.root = p.root.as_ptr() as u64;
        p.code[..size].copy_from_slice(image.as_flattened());
        p.root[0] = identity & !USER;
        let table = PRESENT | USER | WRITE;
        p.root[1] = p.l3.as_ptr() as u64 | table;
        p.l3[0] = p.l2.as_ptr() as u64 | table;
        p.l2[0] = p.leaf.as_ptr() as u64 | table;
        p.leaf[1] = p.code.as_ptr() as u64 | PRESENT | USER;
        // Leave both adjacent guard pages and the peer's stack unmapped.
        p.leaf[stack_page(slot)] = p.stack.as_ptr() as u64 | PRESENT | USER | WRITE | NX;
        for (i, page) in p.irq.iter().enumerate() {
            p.leaf[IRQ_PAGE + i] = page.as_ptr() as u64 | PRESENT | WRITE | NX;
        }
    }
    true
}

fn install_descriptors(cr4: u64) {
    // SAFETY: On the q35 boot CPU after timer grounding, IF is set and no
    // task is live. Commit the GDT, TSS and IDT selector change under CLI.
    unsafe {
        asm!("cli", options(nostack));
        let (low, high): (u32, u32);
        const EFER: u32 = 0xc000_0080;
        asm!("rdmsr", in("ecx") EFER, out("eax") low, out("edx") high, options(nostack));
        asm!("wrmsr", in("ecx") EFER, in("eax") low | (1 << 11), in("edx") high, options(nostack));
        // Disable global translations, user FS/GS-base writes, XSAVE/AVX
        // and protection keys. The supported FP state is FXSAVE64 only.
        const UNSUPPORTED: u64 = (1 << 7) | (1 << 16) | (1 << 18) | (1 << 22);
        asm!("mov cr4, {}", in(reg) cr4 & !UNSUPPORTED, options(nostack));

        let d = &mut *STORAGE.descriptors.get();
        d.tss[4..12].copy_from_slice(&IRQ_TOP.to_le_bytes());
        // No I/O bitmap within the TSS, IOPL stays 0.
        d.tss[102..104].copy_from_slice(&104u16.to_le_bytes());
        let base = d.tss.as_ptr() as u64;
        d.gdt = [
            0,
            0x00af_9a00_0000_ffff, // 08 ring 0 code
            0x00cf_9200_0000_ffff, // 10 ring 0 data
            0x00af_fa00_0000_ffff, // 1b ring 3 code
            0x00cf_f200_0000_ffff, // 23 ring 3 data
            103 | ((base & 0xff_ffff) << 16) | (0x89 << 40) | ((base & 0xff00_0000) << 32),
            base >> 32,
        ];
        let gdtr = IdtPtr {
            limit: (core::mem::size_of_val(&d.gdt) - 1) as u16,
            base: d.gdt.as_ptr() as u64,
        };
        let idt = &mut *IDT.0.get();
        for gate in idt.iter_mut() {
            gate.selector = 8;
        }
        let interrupt = |handler: unsafe extern "win64" fn()| {
            IdtEntry::gate(handler as *const () as usize, 8, IDT_ATTR_INT_GATE)
        };
        idt[6] = interrupt(aios_task_undefined);
        idt[13] = interrupt(aios_task_gp);
        idt[14] = interrupt(aios_task_page_fault);
        idt[0x80] = IdtEntry::gate(
            aios_task_return as *const () as usize,
            8,
            IDT_ATTR_INT_GATE | 0x60,
        );
        idt[0x81] = IdtEntry::gate(
            aios_task_block as *const () as usize,
            8,
            IDT_ATTR_INT_GATE | 0x60,
        );
        asm!(
            "lgdt [{ptr}]",
            "push 8",
            "lea rax, [rip + 2f]",
            "push rax",
            "retfq",
            "2:",
            "mov ax, 16",
            "mov ds, ax",
            "mov es, ax",
            "mov ss, ax",
            "mov ax, 40",
            "ltr ax",
            ptr = in(reg) &gdtr,
            out("rax") _,
        );
        asm!("sti", options(nostack));
    }
}

/// Reserve all private spaces. Only the two legacy images start installed.
pub(in crate::arch) fn prepare_tasks(images: [Image; 2], image_page: impl Fn(u64) -> bool) -> bool {
    if !wake_armed() || crate::watchdog::irq_ticks() == 0 || BUSY.swap(true, Ordering::Acquire) {
        return false;
    }
    let mut ready = false;
    if !prepared() {
        let (cr0, cr4): (u64, u64);
        // SAFETY: q35 x86_64 implements CPUID and we are running at CPL0.
        let supported = unsafe {
            asm!("mov {}, cr0", "mov {}, cr4", out(reg) cr0, out(reg) cr4, options(nostack, preserves_flags));
            const FP: u32 = (1 << 24) | (1 << 25) | (1 << 26);
            cr0 & 0x0c == 0
                && cr4 & (1 << 9) != 0
                && __cpuid(1).edx & FP == FP
                && __cpuid(0x8000_0000).eax >= 0x8000_0001
                && __cpuid(0x8000_0001).edx & (1 << 20) != 0
        };
        let base = STORAGE.pools.get() as u64;
        let reserved = (0..TASK_PAGES).all(|index| {
            let pa = base + (index * PAGE) as u64;
            image_page(pa) && writable_identity(pa)
        });
        let frames = STORAGE.frames.get() as u64;
        let first = frames & !(PAGE as u64 - 1);
        let end = frames + core::mem::size_of::<[Call; SLOTS]>() as u64;
        let contexts = (first..end)
            .step_by(PAGE)
            .all(|pa| image_page(pa) && writable_identity(pa));
        if supported
            && cr4 & (1 << 12) == 0
            && reserved
            && contexts
            && images
                .into_iter()
                .enumerate()
                .all(|(i, img)| prepare_pool(i, img))
        {
            install_descriptors(cr4);
            READY.store(true, Ordering::Release);
            ready = true;
        }
    }
    BUSY.store(false, Ordering::Release);
    ready
}

fn acquire(slot: usize) -> bool {
    slot < SLOTS && prepared() && wake_armed() && !BUSY.swap(true, Ordering::Acquire)
}

/// Rebuild a stopped task's private tables, stacks and code in place.
pub(in crate::arch) fn reset_task(slot: usize, image: Image) -> bool {
    if !acquire(slot) {
        return false;
    }
    let result = prepare_pool(slot, image);
    BUSY.store(false, Ordering::Release);
    result
}

/// Legacy operations are one-shot even if their slice expires.
pub(in crate::arch) fn task_call(slot: usize, offset: u64, input: u64) -> TaskExit {
    if slot >= WORKERS {
        return TaskExit::Unavailable;
    }
    one_shot(slot, offset, input, SLICE_TICKS)
}

/// The caller selects an installed private image and an entry. Each
/// invocation receives fresh registers. Only its stack persists until reset.
pub(in crate::arch) fn domain_call(slot: usize, offset: u64, input: u64, slice: u8) -> TaskExit {
    if !(WORKERS..SLOTS).contains(&slot) {
        return TaskExit::Unavailable;
    }
    one_shot(slot, offset, input, slice)
}

fn one_shot(slot: usize, offset: u64, input: u64, slice: u8) -> TaskExit {
    match run(slot, Some((offset, input)), slice, false) {
        ProcessStop::Exited(n) => TaskExit::Returned(n),
        ProcessStop::Preempted => TaskExit::Preempted,
        ProcessStop::Fault { code, address } => TaskExit::Fault { code, address },
        _ => TaskExit::Unavailable,
    }
}

/// The checked dispatch owner validates the lifetime and wake permission.
/// A new process consumes a fresh reset. Only a saved stop can be continued.
pub(in crate::arch) fn process_run(
    slot: usize,
    start: Option<(u64, u64)>,
    slice: u8,
) -> ProcessStop {
    run(slot, start, slice, true)
}

fn run(slot: usize, start: Option<(u64, u64)>, slice: u8, resumable: bool) -> ProcessStop {
    if !(1..=SLICE_TICKS).contains(&slice) || !acquire(slot) {
        return ProcessStop::Unavailable;
    }
    // SAFETY: BUSY excludes all other foreground access. The saved frame
    // remains owned by this call until the assembly returns on the boot CR3.
    let frame = unsafe { &mut (*STORAGE.frames.get())[slot] };
    let result = dispatch(slot, frame, start, slice, resumable);
    BUSY.store(false, Ordering::Release);
    result
}

fn dispatch(
    slot: usize,
    frame: &mut Call,
    start: Option<(u64, u64)>,
    slice: u8,
    resumable: bool,
) -> ProcessStop {
    // SAFETY: The pool is idle under BUSY. No stack reference survives
    // the address-space switch. The first word is reserved by this ABI.
    let p = unsafe { &mut (*STORAGE.pools.get())[slot] };
    let root = p.root.as_ptr() as u64;
    if frame.root != root || frame.extent == 0 {
        return ProcessStop::Unavailable;
    }
    let pending = matches!(frame.exit, PREEMPTED | BLOCKED);
    let domain = !resumable && slot >= WORKERS;
    if let Some((offset, input)) = start {
        if pending
            || (resumable && frame.exit != FRESH)
            || (domain && !matches!(frame.exit, FRESH | DOMAIN_IDLE))
            || offset >= frame.extent
            || offset % 16 != 0
        {
            return ProcessStop::Unavailable;
        }
        if !domain {
            p.stack.fill(0);
        }
        *frame = Call {
            root,
            extent: frame.extent,
            rip: CODE + offset,
            rsp: user_top(slot),
            ..Call::EMPTY
        };
        frame.regs[0] = input;
    } else {
        if !pending || !frame.valid_return(slot) {
            return ProcessStop::Unavailable;
        }
        if frame.exit == PREEMPTED {
            p.stack[..8].copy_from_slice(&1u64.to_le_bytes());
        }
    }
    frame.exit = CONSUMED;
    frame.data = 0;
    // SAFETY: CLI/STI pair spans the trampoline. IRETQ enables IRQs only
    // after the task CR3, frame and stack are live. Each gate masks IRQs.
    unsafe {
        asm!("cli", options(nostack));
        REMAINING.store(slice, Ordering::Release);
        aios_task_enter(frame);
        REMAINING.store(0, Ordering::Release);
        asm!("sti", options(nostack));
    }
    let result = match frame.exit {
        EXITED => ProcessStop::Exited(frame.data),
        PREEMPTED => ProcessStop::Preempted,
        BLOCKED => ProcessStop::Blocked(frame.data),
        6 | 13 | 14 => ProcessStop::Fault {
            code: frame.exit,
            address: frame.data,
        },
        _ => ProcessStop::Unavailable,
    };
    if domain && frame.exit == EXITED {
        frame.exit = DOMAIN_IDLE;
    } else if !resumable || !matches!(frame.exit, PREEMPTED | BLOCKED) {
        frame.exit = CONSUMED;
    }
    result
}
