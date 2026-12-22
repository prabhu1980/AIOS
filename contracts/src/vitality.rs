//! Sealed L1 lifecycle authority. Admission and revocation require this token.

/// Single boot-minted authority for privileged L1 lifecycle calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VitalityAuthority {
    seal: u64,
}

impl VitalityAuthority {
    /// Kernel-only mint.
    pub const fn kernel_mint(seal: u64) -> Self {
        Self { seal }
    }

    /// Seal bits checked by L1.
    pub const fn seal(self) -> u64 {
        self.seal
    }
}
