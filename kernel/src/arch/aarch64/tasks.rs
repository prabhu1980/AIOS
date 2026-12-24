//! Eight bounded EL0 contexts for single-CPU QEMU virt after ExitBootServices.
//!
//! Each slot owns ten image-resident 4 KiB frames. Its TTBR0 maps only
//! four pages: private user RX and RW/NX stack, privileged RX trampoline
//! and privileged RW/NX exception frame. Both stack neighbours are invalid.
//! No kernel RAM direct map, MMIO or page tables are present at EL0.

use super::super::{Image, ProcessStop};
use super::TaskExit;
use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

global_asm!(include_str!("transition.S"));

extern "C" {
    static aios_aa64_task_vectors: u8;
    static aios_aa64_task_vectors_end: u8;
    fn aios_aa64_enter(frame: *mut Page, root: u64, budget: u64);
}

const PAGE: u64 = 4096;
const CODE: u64 = 0x1_0000;
const SLOTS: usize = 8;
const WORKERS: usize = 2;

const fn stack_base(index: usize) -> u64 {
    0x2_0000 + index as u64 * (4 * PAGE)
}

// transition.S byte offsets divided by eight. EL1 scratch occupies words
// 0..32. Only the frame's own slot can restore its saved EL0 registers.
const ESR: usize = 1;
const FAR: usize = 16 / 8;
const REASON: usize = 32 / 8;
const X0: usize = 256 / 8;
const PC: usize = 504 / 8;
const PSTATE: usize = 512 / 8;
const SP: usize = 520 / 8;
// Word 66 holds TPIDR_EL0. Words 67 onward belong to Rust.
const PHASE: usize = 67;
const EXTENT: usize = 68;
const FRESH: u64 = 0;
const BLOCKED: u64 = 1;
const PREEMPTED: u64 = 2;
const TERMINAL: u64 = 3;
const DOMAIN_IDLE: u64 = 4;
const EL0T: u64 = 0x340; // IRQ enabled, D/A/F masked
const NZCV: u64 = 0xf000_0000;
const SLICE: u64 = 2;
const TABLE: u64 = 3;
const USER: u64 = 1 << 6;
const RO: u64 = 1 << 7;
const PXN: u64 = 1 << 53;
const UXN: u64 = 1 << 54;
// nG, AF, inner shareable, MAIR[3] normal WB, page descriptor.
const NORMAL: u64 = (1 << 11) | (1 << 10) | (3 << 8) | (3 << 2) | 3;
// The privileged aliases use L1 table entry 1. This is a layout constraint,
// independent of which physical intervals the final firmware map describes.
const PRIVILEGED_WINDOW: core::ops::Range<u64> = 0x4000_0000..0x8000_0000;

#[repr(C, align(4096))]
#[derive(Clone, Copy)]
struct Page([u64; 512]);

impl Page {
    const EMPTY: Self = Self([0; 512]);

    fn pa(&self) -> u64 {
        self as *const _ as u64
    }

    fn scrub(&mut self) {
        for word in &mut self.0 {
            // SAFETY: exclusive natural-aligned word. Force clearing of
            // exception frames and stack data even across inlining/LTO.
            unsafe { core::ptr::write_volatile(word, 0) };
        }
    }
}

#[repr(C)]
struct Slot {
    root: Page,
    l1: Page,
    l2: [Page; 2],
    user: Page,
    privileged: [Page; 2],
    code: Page,
    stack: Page,
    frame: Page,
}

pub const TASK_PAGES: usize = core::mem::size_of::<[Slot; SLOTS]>() / PAGE as usize;

const _: () = {
    assert!(TASK_PAGES == 10 * SLOTS);
    // All user leaves and their unmapped neighbours share the low L3 table.
    assert!(stack_base(0) >= CODE + 2 * PAGE);
    assert!(stack_base(SLOTS - 1) + 2 * PAGE <= 512 * PAGE);
};

impl Slot {
    const EMPTY: Self = Self {
        root: Page::EMPTY,
        l1: Page::EMPTY,
        l2: [Page::EMPTY; 2],
        user: Page::EMPTY,
        privileged: [Page::EMPTY; 2],
        code: Page::EMPTY,
        stack: Page::EMPTY,
        frame: Page::EMPTY,
    };

    fn build(&mut self, index: usize, vector: u64) {
        let frame = self.frame.pa();
        self.root.0[0] = self.l1.pa() | TABLE;
        for i in 0..2 {
            self.l1.0[i] = self.l2[i].pa() | TABLE;
        }
        self.l2[0].0[0] = self.user.pa() | TABLE;
        self.user.0[leaf(CODE)] = self.code.pa() | NORMAL | USER | RO | PXN;
        self.user.0[leaf(stack_base(index))] = self.stack.pa() | NORMAL | USER | UXN | PXN;

        // The frame and vectors can straddle a 2 MiB boundary.
        let vector_block = block(vector);
        let frame_block = block(frame);
        let second = usize::from(vector_block != frame_block);
        self.l2[1].0[vector_block] = self.privileged[0].pa() | TABLE;
        self.l2[1].0[frame_block] = self.privileged[second].pa() | TABLE;
        self.privileged[0].0[leaf(vector)] = vector | NORMAL | RO | UXN;
        self.privileged[second].0[leaf(frame)] = frame | NORMAL | PXN | UXN;
    }

    fn reset(&mut self, image: Image) {
        self.frame.scrub();
        self.frame.0[EXTENT] = core::mem::size_of_val(image) as u64;
        self.stack.scrub();
        self.code.0.fill(0);
        // SAFETY: the bounded immutable image fits this exclusive
        // non-executing frame. The target EL0 alias uses normal WB memory.
        unsafe {
            core::ptr::copy_nonoverlapping(
                image.as_flattened().as_ptr(),
                self.code.0.as_mut_ptr().cast(),
                core::mem::size_of_val(image),
            );
            let ctr: u64;
            asm!("mrs {}, ctr_el0", out(reg) ctr, options(nostack, nomem));
            let line = 4 << ((ctr >> 16) & 15);
            let mut p = self.code.pa();
            while p < self.code.pa() + PAGE {
                asm!("dc cvau, {}", in(reg) p, options(nostack));
                p += line;
            }
            asm!("dsb ish", "ic iallu", "dsb ish", "isb", options(nostack));
        }
    }

    fn start(&mut self, index: usize, offset: u64, input: u64, domain: bool) -> bool {
        let f = &mut self.frame.0;
        if !(f[PHASE] == FRESH || (domain && f[PHASE] == DOMAIN_IDLE))
            || offset % 16 != 0
            || offset >= f[EXTENT]
        {
            return false;
        }
        f[X0] = input;
        f[PC] = CODE + offset;
        f[PSTATE] = EL0T;
        f[SP] = user_top(index);
        true
    }

    fn valid_saved_state(&self, index: usize) -> bool {
        let f = &self.frame.0;
        (CODE..CODE + f[EXTENT]).contains(&f[PC])
            && f[PC] & 3 == 0
            && f[PSTATE] & !NZCV == EL0T
            && (stack_base(index) + 16..=user_top(index)).contains(&f[SP])
            && f[SP] & 15 == 0
    }

    fn enter(&mut self, budget: u64) {
        let root = self.root.pa();
        self.frame.0[REASON] = 0;
        // SAFETY: The slot and its aligned frame are exclusive under BUSY.
        // Fresh and resumed entries validate PC, state and stack before ERET.
        // The trampoline restores EL1 TTBR, VBAR, stack and access controls.
        unsafe { aios_aa64_enter(&mut self.frame, root, budget) };
    }

    fn fault(&self) -> (u64, u64) {
        let f = &self.frame.0;
        let address = if matches!(f[ESR] >> 26, 0x20 | 0x24) {
            f[FAR]
        } else {
            f[PC]
        };
        (f[ESR], address)
    }

    // The saved ELR points immediately *after* the SVC. The final word
    // of the image can be an exit instruction, never a continuation PC.
    fn valid_exit(&self, index: usize, domain: bool) -> bool {
        let f = &self.frame.0;
        f[ESR] >> 26 == 0x15
            && f[PSTATE] & !NZCV == EL0T
            && f[SP] == user_top(index)
            && if domain {
                f[ESR] & 0xffff == 2
                    && f[PC] & 3 == 0
                    && (CODE + 4..=CODE + f[EXTENT]).contains(&f[PC])
            } else {
                f[ESR] & 0xffff == 0 && f[PC] == CODE + 16
            }
    }

    fn run(&mut self, index: usize, offset: u64, input: u64, slice: u64) -> TaskExit {
        let domain = index >= WORKERS;
        if !self.start(index, offset, input, domain) {
            return TaskExit::Unavailable;
        }
        self.enter(slice);
        let f = &self.frame.0;
        let result = match f[REASON] {
            2 => TaskExit::Preempted,
            1 if self.valid_exit(index, domain) => TaskExit::Returned(f[X0]),
            1 => {
                let (code, address) = self.fault();
                TaskExit::Fault { code, address }
            }
            _ => TaskExit::Unavailable,
        };
        // End the invocation even on expiry. A successful domain keeps
        // its private stack only. Reset is required after any partial call.
        let extent = f[EXTENT];
        self.frame.scrub();
        self.frame.0[EXTENT] = extent;
        if domain {
            self.frame.0[PHASE] = if matches!(result, TaskExit::Returned(_)) {
                DOMAIN_IDLE
            } else {
                TERMINAL
            };
        }
        result
    }

    fn process(&mut self, index: usize, start: Option<(u64, u64)>, slice: u8) -> ProcessStop {
        match start {
            Some((offset, input)) => {
                if !self.start(index, offset, input, false) {
                    return ProcessStop::Unavailable;
                }
            }
            None => {
                if !matches!(self.frame.0[PHASE], BLOCKED | PREEMPTED)
                    || !self.valid_saved_state(index)
                {
                    return ProcessStop::Unavailable;
                }
                // The bottom word is explicitly reserved by the process ABI.
                if self.frame.0[PHASE] == PREEMPTED {
                    self.stack.0[0] = 1;
                }
            }
        }

        self.enter(u64::from(slice));
        let f = &self.frame.0;
        let value = f[X0];
        let result = match (f[REASON], f[ESR] >> 26, f[ESR] & 0xffff) {
            (2, _, _) if self.valid_saved_state(index) => {
                self.frame.0[PHASE] = PREEMPTED;
                return ProcessStop::Preempted;
            }
            (1, 0x15, 1) if self.valid_saved_state(index) => {
                self.frame.0[PHASE] = BLOCKED;
                return ProcessStop::Blocked(value);
            }
            // Only the exact worker return site supports the original ABI.
            (1, 0x15, 0) if self.valid_exit(index, false) => ProcessStop::Exited(value),
            (1, 0x15, 2) if self.valid_exit(index, true) => ProcessStop::Exited(value),
            (1, _, _) => {
                let (code, address) = self.fault();
                ProcessStop::Fault { code, address }
            }
            _ => ProcessStop::Unavailable,
        };
        self.frame.scrub();
        self.frame.0[PHASE] = TERMINAL;
        result
    }
}

pub(in crate::arch) fn user_top(index: usize) -> u64 {
    stack_base(index) + PAGE
}

fn block(va: u64) -> usize {
    ((va >> 21) & 511) as usize
}

fn leaf(va: u64) -> usize {
    ((va >> 12) & 511) as usize
}

fn identity(addr: u64, writable: bool) -> bool {
    if addr == 0 || addr & (PAGE - 1) != 0 || super::exception_level() != 1 {
        return false;
    }
    let par: u64;
    // SAFETY: EL1 translation query only. S1E1W tests write permission
    // without touching the target; the code vector needs only S1E1R.
    unsafe {
        if writable {
            asm!("at s1e1w, {}", "isb", "mrs {}, par_el1",
                 in(reg) addr, out(reg) par, options(nostack));
        } else {
            asm!("at s1e1r, {}", "isb", "mrs {}, par_el1",
                 in(reg) addr, out(reg) par, options(nostack));
        }
    }
    par & 1 == 0 && (par & 0x0000_ffff_ffff_f000) == addr && par >> 56 == 0xff
}

/// Check the inherited EL1 translation and normal WB memory attributes.
pub fn writable_identity(pa: u64) -> bool {
    identity(pa, true)
}

fn supported() -> bool {
    if super::exception_level() != 1 || !super::wake_armed() {
        return false;
    }
    let (sctlr, tcr, mair, spsel, vbar, timer): (u64, u64, u64, u64, u64, u64);
    // SAFETY: EL1 is confirmed and these are read-only register queries.
    unsafe {
        asm!("mrs {}, sctlr_el1", "mrs {}, tcr_el1", "mrs {}, mair_el1",
             "mrs {}, spsel", "mrs {}, vbar_el1", "mrs {}, cntv_ctl_el0",
             out(reg) sctlr, out(reg) tcr, out(reg) mair, out(reg) spsel,
             out(reg) vbar, out(reg) timer, options(nostack, nomem));
    }
    // EL1h, enabled MMU, four-level TTBR0 with 4 KiB pages, no TTBR1.
    spsel == 1
        && sctlr & 1 != 0
        && (16..=24).contains(&(tcr & 63))
        && (tcr >> 14) & 3 == 0
        && tcr & (1 << 23) != 0
        && (mair >> 24) & 0xff == 0xff
        && timer & 3 == 1
        && vbar == core::ptr::addr_of!(super::aios_aa64_vectors) as u64
        && crate::watchdog::irq_ticks() >= 11
}

struct Pool(UnsafeCell<[Slot; SLOTS]>);
// SAFETY: Only with_slots dereferences this cell, under BUSY. IRQs operate
// on watchdog atomics, never the Rust slot references.
unsafe impl Sync for Pool {}
static POOL: Pool = Pool(UnsafeCell::new([const { Slot::EMPTY }; SLOTS]));
static BUSY: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);

fn with_slots<T>(f: impl FnOnce(&mut [Slot; SLOTS]) -> T) -> Option<T> {
    if BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // SAFETY: successful atomic claim above excludes reentrant callers.
    let result = f(unsafe { &mut *POOL.0.get() });
    BUSY.store(false, Ordering::Release);
    Some(result)
}

/// Install all private roots only after the kernel timer is known live.
pub(in crate::arch) fn prepare_tasks(images: [Image; 2], image_page: impl Fn(u64) -> bool) -> bool {
    if !supported()
        || images
            .iter()
            .any(|image| image.is_empty() || core::mem::size_of_val(*image) > PAGE as usize)
    {
        return false;
    }
    with_slots(|slots| {
        if READY.load(Ordering::Acquire) {
            return false;
        }
        let start = core::ptr::addr_of!(aios_aa64_task_vectors) as u64;
        let end = core::ptr::addr_of!(aios_aa64_task_vectors_end) as u64;
        if !PRIVILEGED_WINDOW.contains(&start)
            || !image_page(start)
            || !identity(start, false)
            || end <= start
            || end - start > PAGE
        {
            return false;
        }
        // Require every page in all slots to be loader-owned before
        // constructing any root. The frame alias indexes L1 entry 1.
        for slot in slots.iter() {
            if !PRIVILEGED_WINDOW.contains(&slot.frame.pa()) {
                return false;
            }
            for i in 0..(core::mem::size_of::<Slot>() as u64 / PAGE) {
                let pa = slot.root.pa() + i * PAGE;
                if pa == start || !image_page(pa) || !writable_identity(pa) {
                    return false;
                }
            }
        }
        for (index, slot) in slots.iter_mut().enumerate() {
            slot.build(index, start);
            if let Some(image) = images.get(index) {
                slot.reset(image);
            }
        }
        READY.store(true, Ordering::Release);
        true
    })
    .unwrap_or(false)
}

/// Wipe the chosen task's data and reload its immutable worker.
pub(in crate::arch) fn reset_task(index: usize, image: Image) -> bool {
    if index >= SLOTS
        || image.is_empty()
        || core::mem::size_of_val(image) > PAGE as usize
        || !READY.load(Ordering::Acquire)
    {
        return false;
    }
    with_slots(|slots| slots[index].reset(image)).is_some()
}

/// Invoke one EL0 worker with a bounded timer quantum.
pub(in crate::arch) fn task_call(index: usize, offset: u64, input: u64) -> TaskExit {
    if index >= WORKERS || !READY.load(Ordering::Acquire) || !supported() {
        return TaskExit::Unavailable;
    }
    with_slots(|slots| slots[index].run(index, offset, input, SLICE))
        .unwrap_or(TaskExit::Unavailable)
}

/// Invoke a private image with a fresh register frame and its existing stack.
pub(in crate::arch) fn domain_call(slot: usize, offset: u64, input: u64, slice: u8) -> TaskExit {
    if !(WORKERS..SLOTS).contains(&slot)
        || !(1..=3).contains(&slice)
        || !READY.load(Ordering::Acquire)
        || !supported()
    {
        return TaskExit::Unavailable;
    }
    with_slots(|slots| slots[slot].run(slot, offset, input, u64::from(slice)))
        .unwrap_or(TaskExit::Unavailable)
}

/// The checked dispatcher owns the slot lifetime and wake policy.
pub(in crate::arch) fn process_run(
    slot: usize,
    start: Option<(u64, u64)>,
    slice: u8,
) -> ProcessStop {
    if slot >= SLOTS || !(1..=3).contains(&slice) || !READY.load(Ordering::Acquire) || !supported()
    {
        return ProcessStop::Unavailable;
    }
    with_slots(|slots| slots[slot].process(slot, start, slice)).unwrap_or(ProcessStop::Unavailable)
}

#[no_mangle]
extern "C" fn aios_aa64_task_tick(remaining: u64) -> u64 {
    // Charge only a timer interrupt taken from EL0, never a prior kernel
    // tick between the call and ERET or a spurious GIC notification.
    let before = crate::watchdog::irq_ticks();
    super::aios_aa64_irq_handler();
    remaining.saturating_sub(u64::from(crate::watchdog::irq_ticks() != before))
}
