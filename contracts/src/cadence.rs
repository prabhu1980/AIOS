//! Cadence bands for rhythmic signal flow.

/// Explicit frequency band for a signal ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum CadenceBand {
    /// Hardware interrupts, faults, immediate containment.
    Reflex = 0,
    /// Health checks, supervision heartbeats, recovery.
    Vital = 1,
    /// High-throughput reasoning and context flow.
    Intelligence = 2,
    /// Deferred work.
    Background = 3,
}

impl CadenceBand {
    /// Drain order: Reflex first, Background last.
    pub const DRAIN_ORDER: [Self; 4] = [
        Self::Reflex,
        Self::Vital,
        Self::Intelligence,
        Self::Background,
    ];

    /// English name used by the serial console.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Reflex => "reflex",
            Self::Vital => "vital",
            Self::Intelligence => "intelligence",
            Self::Background => "background",
        }
    }

    /// Converts a raw discriminant.
    pub const fn from_u8(value: u8) -> Option<Self> {
        match value {
            0 => Some(Self::Reflex),
            1 => Some(Self::Vital),
            2 => Some(Self::Intelligence),
            3 => Some(Self::Background),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::CadenceBand;

    #[test]
    fn drain_order_starts_with_reflex() {
        assert_eq!(CadenceBand::DRAIN_ORDER[0], CadenceBand::Reflex);
        assert_eq!(CadenceBand::DRAIN_ORDER[3], CadenceBand::Background);
        assert_eq!(CadenceBand::Vital.name(), "vital");
    }
}
