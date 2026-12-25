//! Single-CPU dispatch ownership. A loaded image is an immutable sequence
//! of 16-byte entry blocks. L1 does not select the meaning of an entry.
#![forbid(unsafe_code)]

pub type Image = &'static [[u8; 16]];

#[cfg(all(target_os = "uefi", target_arch = "aarch64"))]
use super::aarch64 as target;
#[cfg(all(target_os = "uefi", target_arch = "x86_64"))]
use super::x86_64 as target;
#[cfg(target_os = "uefi")]
use super::TaskExit;

mod calls;
#[cfg(target_os = "uefi")]
pub use calls::Domain;

struct Layout {
    images: [Image; 2],
}

impl Layout {
    fn checked(images: [Image; 2]) -> Option<Self> {
        images
            .iter()
            .all(|code| {
                !code.is_empty() && core::mem::size_of_val(*code) <= crate::frames::PAGE_SIZE
            })
            .then_some(Self { images })
    }
    fn offset(&self, slot: usize, entry: usize) -> Option<u64> {
        self.images.get(slot)?.get(entry)?;
        Some((entry * 16) as u64)
    }
}

#[cfg(target_os = "uefi")]
use crate::process::{Error, Id, Limit, Reading, Receipt, Table};

/// Sole owner of the private address spaces. User programs cannot supply
/// their own clock, resume PC, mappings or saved registers.
#[cfg(target_os = "uefi")]
pub struct ProcessBank {
    layout: Layout,
    table: Table,
}

#[cfg(target_os = "uefi")]
impl ProcessBank {
    pub fn install(
        images: [Image; 2],
        limit: Limit,
        image_page: impl Fn(u64) -> bool,
    ) -> Option<Self> {
        let layout = Layout::checked(images)?;
        let table = Table::new(crate::time::ticks(), limit).ok()?;
        target::prepare_tasks(images, image_page).then_some(Self { layout, table })
    }
    pub fn create(&mut self, image: Image, entry: usize, input: u64) -> Result<Id, Error> {
        self.table
            .create(entry, image.len(), input, |i| target::reset_task(i, image))
    }
    pub fn run(&mut self, id: Id) -> Result<Receipt, Error> {
        self.table.run(id, crate::time::ticks, target::process_run)
    }
    pub fn inspect(&mut self, id: Id) -> Result<Reading, Error> {
        self.table.inspect(id)
    }
    pub fn wake(&mut self, id: Id) -> Result<(), Error> {
        self.table.wake(id)
    }
    pub fn revoke(&mut self, id: Id) -> Result<(), Error> {
        self.table.revoke(id)
    }
    pub fn reclaim(&mut self, id: Id) -> Result<(), Error> {
        // Restore the immutable startup image and wipe all private state.
        // Slot two is inaccessible after handoff.
        let images = self.layout.images;
        self.table.reclaim(id, |i| {
            target::reset_task(i, images.get(i).unwrap_or(&images[0]))
        })
    }
    /// One-way handoff. A failed boot must never release a live bank.
    pub fn into_workers(self, control: [Image; 2]) -> Option<(DispatchBank, Reserved)> {
        if !self.table.is_drained() {
            return None;
        }
        let layout = Layout::checked(control)?;
        if !target::reset_task(2, control[0])
            || !target::reset_task(3, control[1])
            || !target::control_init()
        {
            return None;
        }
        Some((DispatchBank(self.layout), Reserved(layout, 0)))
    }
}

/// Reserved private pages and transport. Ordinary workers never get this right.
#[cfg(target_os = "uefi")]
pub struct Reserved(Layout, u8);

#[cfg(target_os = "uefi")]
impl Reserved {
    /// A readiness notification cannot reprogram the running periodic
    /// timer, acknowledge the UART payload, or admit ordinary work.
    pub fn wait_active(&self, k: &crate::Kernel, observed: u64) -> crate::wake::Notice {
        if k.counts().stopped || k.pinned() != 0 {
            return crate::wake::Notice::RETRY;
        }
        target::wait_serial(observed, None)
    }

    /// Only the reserved control owner may request a stopped window.
    /// Recheck the live gate here so a stale snapshot cannot extend it.
    pub fn wait_stopped(
        &self,
        k: &crate::Kernel,
        observed: u64,
        window: crate::wake::Window,
    ) -> crate::wake::Cause {
        let c = k.counts();
        if !c.stopped || c.pending() != 0 || k.pinned() != 0 {
            return crate::wake::Cause::Retry;
        }
        target::wait_serial(observed, Some(window)).cause
    }

    pub fn read(&self) -> Option<u8> {
        target::control_read()
    }
    pub fn write(&self, byte: u8) -> bool {
        target::control_write(byte)
    }
    pub fn decode(&mut self, byte: u8) -> Option<u64> {
        match target::domain_call(2, 0, byte.into(), 2) {
            TaskExit::Returned(v) if v >> 40 == 0 => Some(v),
            _ => {
                target::reset_task(2, self.0.images[0]);
                None
            }
        }
    }
    pub fn stop(&self, k: &mut crate::Kernel) {
        k.gate.stop();
    }
    /// Separate image evaluates recovery and reopening. Commit still checks
    /// the epoch and any unresolved issue against the kernel's own record.
    pub fn decide(
        &mut self,
        k: &mut crate::Kernel,
        op: u8,
        epoch: u32,
        ready: bool,
        held: bool,
    ) -> bool {
        let c = k.counts();
        if !c.stopped || c.epoch != epoch || epoch == 0 {
            return false;
        }
        let flags = u64::from(ready) | (u64::from(held) << 1) | (u64::from(c.pending() != 0) << 2);
        let input = (flags << 8) | u64::from(op);
        match target::domain_call(3, 0, input, 2) {
            TaskExit::Returned(v) if v == u64::from(op) => match op {
                b'+' => k.gate.resume(epoch, ready && !held),
                b'R' => !ready,
                b'K' => held,
                _ => false,
            },
            TaskExit::Returned(_) => false,
            _ => {
                target::reset_task(3, self.0.images[1]);
                false
            }
        }
    }
}

/// Unique fixed-image handle for the original one-shot service. Its methods
/// cannot run concurrently with, reset, or resume a live process.
#[cfg(target_os = "uefi")]
pub struct DispatchBank(Layout);

#[cfg(target_os = "uefi")]
impl DispatchBank {
    pub fn reset(&mut self, slot: usize) -> bool {
        self.0
            .images
            .get(slot)
            .is_some_and(|code| target::reset_task(slot, code))
    }

    pub fn call(&mut self, slot: usize, entry: usize, input: u64) -> TaskExit {
        let Some(offset) = self.0.offset(slot, entry) else {
            return TaskExit::Unavailable;
        };
        target::task_call(slot, offset, input)
    }

    pub fn user_stack_top(&self, slot: usize) -> Option<u64> {
        self.0.images.get(slot)?;
        Some(target::user_top(slot))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SMALL: Image = &[[0; 16]; 1];
    const FULL: Image = &[[0; 16]; 256];

    #[test]
    fn installation_rejects_empty_and_oversized_images_in_either_slot() {
        for bad in [&[][..], &[[1; 16]; 257][..]] {
            assert!(Layout::checked([bad, SMALL]).is_none());
            assert!(Layout::checked([FULL, bad]).is_none());
        }
    }

    #[test]
    fn dispatch_checks_each_images_own_extent_before_computing_addresses() {
        let layout = Layout::checked([SMALL, FULL]).unwrap();
        assert_eq!(layout.offset(0, 0), Some(0));
        assert_eq!(layout.offset(0, 1), None);
        assert_eq!(layout.offset(1, 255), Some(4080));
        for (slot, entry) in [(1, 256), (1, usize::MAX), (2, 0), (usize::MAX, 0)] {
            assert_eq!(layout.offset(slot, entry), None);
        }
    }
}
