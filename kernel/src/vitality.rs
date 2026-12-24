//! Kernel-minted lifecycle authority. Outer crates cannot construct this token.

#![forbid(unsafe_code)]

use core::fmt;
use core::sync::atomic::{AtomicU64, Ordering};

// Diagnostic and live kernels share one loaded image. Never issue the same
// lifecycle or caller identity twice within it. These numbers are not secrets.
// Only boot and admission touch the counter. IPC does not.
static NEXT: AtomicU64 = AtomicU64::new(2);

fn issue(counter: &AtomicU64) -> Option<u64> {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        .ok()
}

pub(crate) fn fresh_seal() -> Option<u64> {
    issue(&NEXT)
}

#[cfg(test)]
mod tests {
    #[test]
    fn identity_space_stops_before_wrap() {
        let n = super::AtomicU64::new(u64::MAX - 1);
        assert_eq!(super::issue(&n), Some(u64::MAX - 1));
        assert_eq!(super::issue(&n), None);
        assert_eq!(super::issue(&n), None);
    }
}

/// Single boot-minted authority for privileged L1 lifecycle calls.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VitalityAuthority {
    seal: u64,
    creator: bool,
}

impl VitalityAuthority {
    pub(crate) const fn mint(seal: u64) -> Self {
        Self {
            seal,
            creator: true,
        }
    }

    /// Admission and retirement only. Repeating this operation cannot amplify it.
    pub const fn lifecycle_only(self) -> Self {
        Self {
            seal: self.seal,
            creator: false,
        }
    }

    pub(crate) const fn may_delegate(self) -> bool {
        self.creator
    }

    pub(crate) const fn seal(self) -> u64 {
        self.seal
    }
}

impl fmt::Debug for VitalityAuthority {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VitalityAuthority")
            .field("seal", &"<redacted>")
            .finish()
    }
}
