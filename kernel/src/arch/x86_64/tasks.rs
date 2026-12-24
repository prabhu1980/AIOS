//! Two fixed, one-shot CPL3 tasks for the single-CPU q35 handoff.
//! The page pool lives inside the loaded EFI image. Its low identity alias
//! is kernel-only, as is the existing q35 identity mapping it shares.
//! Each private CR3 maps one RX page, one RW/NX user stack page and a
//! guarded four-page RW/NX ring 0 interrupt stack. No firmware allocations.

use super::super::{Image, TaskExit};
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
    fn aios_task_undefined();
    fn aios_task_gp();
    fn aios_task_page_fault();

}

// Layout shared with entry.S. Only the kernel constructs or accesses this frame.
#[repr(C)]
struct Call {
    root: u64,
    entry: u64,
    stack: u64,
    input: u64,
    exit: u64,
    data: u64,
}

const SLOTS: usize = 2;
const PAGE: usize = 4096;
const USER_BASE: u64 = 1 << 39;
const CODE: u64 = USER_BASE + PAGE as u64;
const IRQ_PAGE: usize = 8;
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
    pools: UnsafeCell<[Pool; SLOTS]>,
    descriptors: UnsafeCell<Descriptors>,
}

// SAFETY: Single boot CPU. Only the holder of BUSY mutates idle pools.
// GDT/TSS are installed once with interrupts masked, then owned by the CPU.
unsafe impl Sync for Storage {}

static STORAGE: Storage = Storage {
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
        if identity & PRESENT == 0
            || p.root.as_ptr() as u64 & (PAGE as u64 - 1) != 0
            || (p as *mut Pool as u64) + core::mem::size_of::<Pool>() as u64 > USER_BASE
        {
            return false;
        }
        ptr::write_bytes(p, 0, 1);
        p.code[..core::mem::size_of_val(image)].copy_from_slice(image.as_flattened());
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
        // Drop any global firmware translations on every CR3 switch.
        asm!("mov cr4, {}", in(reg) cr4 & !(1 << 7), options(nostack));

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

/// Install two fixed task spaces after the OS timer has begun delivering IRQs.
pub(in crate::arch) fn prepare_tasks(images: [Image; 2], image_page: impl Fn(u64) -> bool) -> bool {
    if !wake_armed() || crate::watchdog::irq_ticks() == 0 || BUSY.swap(true, Ordering::Acquire) {
        return false;
    }
    let mut ready = false;
    if !prepared() {
        let cr4: u64;
        // SAFETY: q35 x86_64 implements CPUID and we are running at CPL0.
        let nx = unsafe {
            asm!("mov {}, cr4", out(reg) cr4, options(nostack, preserves_flags));
            __cpuid(0x8000_0000).eax >= 0x8000_0001 && __cpuid(0x8000_0001).edx & (1 << 20) != 0
        };
        let base = STORAGE.pools.get() as u64;
        let reserved = (0..TASK_PAGES).all(|index| {
            let pa = base + (index * PAGE) as u64;
            image_page(pa) && writable_identity(pa)
        });
        if nx && cr4 & (1 << 12) == 0 && reserved && (0..SLOTS).all(|i| prepare_pool(i, images[i]))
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

/// Dispatch one bounded operation. Faults and preemptions discard user state.
/// Only the INT 0x80 return gate produces a successful result.
pub(in crate::arch) fn task_call(slot: usize, offset: u64, input: u64) -> TaskExit {
    if !acquire(slot) {
        return TaskExit::Unavailable;
    }
    // SAFETY: BUSY ensures the pool is inactive. Build a kernel-only frame
    // from fixed user entry offsets. No reference survives the CR3 change.
    let mut call = unsafe {
        let p = &mut (*STORAGE.pools.get())[slot];
        p.stack.fill(0);
        Call {
            root: p.root.as_ptr() as u64,
            entry: CODE + offset,
            stack: user_top(slot),
            input,
            exit: 0,
            data: 0,
        }
    };
    // SAFETY: Paired CLI/STI only around the handoff. IRETQ sets IF in
    // user mode. Every return gate runs with IF clear, including IRQ0,
    // which has already advanced the clock and checked the watchdog.
    unsafe {
        asm!("cli", options(nostack));
        REMAINING.store(SLICE_TICKS, Ordering::Release);
        aios_task_enter(&mut call);
        REMAINING.store(0, Ordering::Release);
        asm!("sti", options(nostack));
    }
    BUSY.store(false, Ordering::Release);
    match call.exit {
        1 => TaskExit::Returned(call.data),
        2 => TaskExit::Preempted,
        6 | 13 | 14 => TaskExit::Fault {
            code: call.exit,
            address: call.data,
        },
        _ => TaskExit::Unavailable,
    }
}
