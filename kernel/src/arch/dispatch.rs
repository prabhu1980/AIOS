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

/// Unique dispatch handle. Cannot be minted by cloning or reacquired on reset.
/// Boot owns the only installation. Dispatch cannot change the loaded images.
#[cfg(target_os = "uefi")]
pub struct DispatchBank(Layout);

#[cfg(target_os = "uefi")]
impl DispatchBank {
    pub fn install(images: [Image; 2], image_page: impl Fn(u64) -> bool) -> Option<Self> {
        let layout = Layout::checked(images)?;
        target::prepare_tasks(images, image_page).then_some(Self(layout))
    }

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
