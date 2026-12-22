//! Kernel-minted lifecycle authority. Outer crates cannot construct this token.

#![forbid(unsafe_code)]

use core::fmt;

/// Single boot-minted authority for privileged L1 lifecycle calls.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct VitalityAuthority {
    seal: u64,
}

impl VitalityAuthority {
    pub(crate) const fn mint(seal: u64) -> Self {
        Self { seal }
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
