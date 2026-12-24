//! Two bounded EL0 workers for single-CPU QEMU virt after ExitBootServices.
//!
//! Each slot owns ten image-resident 4 KiB frames. Its TTBR0 maps only
//! four pages: private user RX and RW/NX stack, privileged RX trampoline
//! and privileged RW/NX exception frame. Both stack neighbours are invalid.
//! No kernel RAM direct map, MMIO or page tables are present at EL0.

use super::super::Image;
use super::TaskExit;
use core::arch::{asm, global_asm};
use core::cell::UnsafeCell;
use core::sync::atomic::{AtomicBool, Ordering};

global_asm!(include_str!("transition.S"));

extern "C" {
    static aios_aa64_task_vectors: u8;
    static aios_aa64_task_vectors_end: u8;
    fn aios_aa64_enter(
        frame: *mut Page,
        root: u64,
        entry: u64,
        sp: u64,
        input: u64,
        reserved: u64,
        budget: u64,
    );
}

const PAGE: u64 = 4096;
const CODE: u64 = 0x1_0000;
const STACK: [u64; 2] = [0x2_0000, 0x2_4000];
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

pub const TASK_PAGES: usize = core::mem::size_of::<[Slot; 2]>() / PAGE as usize;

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

    fn build(&mut self, index: usize, vector: u64, image: Image) {
        let frame = self.frame.pa();
        self.root.0[0] = self.l1.pa() | TABLE;
        for i in 0..2 {
            self.l1.0[i] = self.l2[i].pa() | TABLE;
        }
        self.l2[0].0[0] = self.user.pa() | TABLE;
        self.user.0[leaf(CODE)] = self.code.pa() | NORMAL | USER | RO | PXN;
        self.user.0[leaf(STACK[index])] = self.stack.pa() | NORMAL | USER | UXN | PXN;

        // The frame and vectors can straddle a 2 MiB boundary.
        let vector_block = block(vector);
        let frame_block = block(frame);
        let second = usize::from(vector_block != frame_block);
        self.l2[1].0[vector_block] = self.privileged[0].pa() | TABLE;
        self.l2[1].0[frame_block] = self.privileged[second].pa() | TABLE;
        self.privileged[0].0[leaf(vector)] = vector | NORMAL | RO | UXN;
        self.privileged[second].0[leaf(frame)] = frame | NORMAL | PXN | UXN;
        self.reset(image);
    }

    fn reset(&mut self, image: Image) {
        self.frame.scrub();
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

    fn run(&mut self, index: usize, offset: u64, input: u64) -> TaskExit {
        let sp = user_top(index);
        let root = self.root.pa();
        // SAFETY: Exclusive slot, page alignment/attributes and CPU regime
        // checked at preparation. The dispatcher checked the entry range.
        // The trampoline restores EL1 TTBR, VBAR, stack and IRQ masks.
        unsafe {
            aios_aa64_enter(&mut self.frame, root, CODE + offset, sp, input, 0, SLICE);
        }
        // transition.S frame words 0..5: x0, ESR, FAR, PC, reason, SP_EL0.
        let [value, esr, far, pc, reason, user_sp, ..] = self.frame.0;
        self.frame.scrub();
        match reason {
            2 => TaskExit::Preempted,
            1 if esr >> 26 == 0x15 && esr & 0xffff == 0 && pc == CODE + 16 && user_sp == sp => {
                TaskExit::Returned(value)
            }
            1 => TaskExit::Fault {
                code: esr,
                address: if matches!(esr >> 26, 0x20 | 0x24) {
                    far
                } else {
                    pc
                },
            },
            _ => TaskExit::Unavailable,
        }
    }
}

pub(in crate::arch) fn user_top(index: usize) -> u64 {
    STACK[index] + PAGE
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

struct Pool(UnsafeCell<[Slot; 2]>);
// SAFETY: Only with_slots dereferences this cell, under BUSY. IRQs operate
// on watchdog atomics, never the Rust slot references.
unsafe impl Sync for Pool {}
static POOL: Pool = Pool(UnsafeCell::new([Slot::EMPTY, Slot::EMPTY]));
static BUSY: AtomicBool = AtomicBool::new(false);
static READY: AtomicBool = AtomicBool::new(false);

fn with_slots<T>(f: impl FnOnce(&mut [Slot; 2]) -> T) -> Option<T> {
    if BUSY.swap(true, Ordering::Acquire) {
        return None;
    }
    // SAFETY: successful atomic claim above excludes reentrant callers.
    let result = f(unsafe { &mut *POOL.0.get() });
    BUSY.store(false, Ordering::Release);
    Some(result)
}

/// Install both private roots only after the kernel timer is known live.
pub(in crate::arch) fn prepare_tasks(images: [Image; 2], image_page: impl Fn(u64) -> bool) -> bool {
    if !supported() {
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
        // Require every page in both slots to be loader-owned before
        // constructing either root. The frame alias indexes L1 entry 1.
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
            slot.build(index, start, images[index]);
        }
        READY.store(true, Ordering::Release);
        true
    })
    .unwrap_or(false)
}

/// Wipe the chosen task's data and reload its immutable worker.
pub(in crate::arch) fn reset_task(index: usize, image: Image) -> bool {
    if index >= 2 || !READY.load(Ordering::Acquire) {
        return false;
    }
    with_slots(|slots| slots[index].reset(image)).is_some()
}

/// Invoke one EL0 worker with a bounded timer quantum.
pub(in crate::arch) fn task_call(index: usize, offset: u64, input: u64) -> TaskExit {
    if index >= 2 || !READY.load(Ordering::Acquire) || !supported() {
        return TaskExit::Unavailable;
    }
    with_slots(|slots| slots[index].run(index, offset, input)).unwrap_or(TaskExit::Unavailable)
}

#[no_mangle]
extern "C" fn aios_aa64_task_tick(remaining: u64) -> u64 {
    // Charge only a timer interrupt taken from EL0, never a prior kernel
    // tick between the call and ERET or a spurious GIC notification.
    let before = crate::watchdog::irq_ticks();
    super::aios_aa64_irq_handler();
    remaining.saturating_sub(u64::from(crate::watchdog::irq_ticks() != before))
}
