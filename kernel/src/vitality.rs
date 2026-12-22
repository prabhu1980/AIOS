//! Kernel-minted lifecycle authority. Outer crates cannot construct this token.

#![forbid(unsafe_code)]

/// Single boot-minted authority for privileged L1 lifecycle calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
