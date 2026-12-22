//! A/B boot slot identifiers. Decision policy lives in Prāṇamaya.

/// Named boot slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum BootSlot {
    /// Default Cycle image at `EFI/BOOT`.
    A = 0,
    /// Reserved rollback image at `EFI/AIOS/BOOTB.EFI`.
    B = 1,
}

impl BootSlot {
    /// The other slot.
    pub const fn other(self) -> Self {
        match self {
            Self::A => Self::B,
            Self::B => Self::A,
        }
    }

    /// English name used by the serial console.
    pub const fn name(self) -> &'static str {
        match self {
            Self::A => "A",
            Self::B => "B",
        }
    }

    /// Converts a raw recipe byte.
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::A),
            1 => Some(Self::B),
            _ => None,
        }
    }
}

/// Health verdict for one boot slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotHealth {
    /// Slot image verified healthy.
    Healthy,
    /// Slot image failed verification.
    Unhealthy,
    /// Slot has not been judged.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::BootSlot;

    #[test]
    fn slots_are_distinct_and_invert() {
        assert_eq!(BootSlot::A.other(), BootSlot::B);
        assert_eq!(BootSlot::B.other(), BootSlot::A);
        assert_eq!(BootSlot::from_u8(0), Some(BootSlot::A));
        assert_eq!(BootSlot::A.name(), "A");
    }
}
