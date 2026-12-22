//! Udāna 5-rung recovery ladder types.

/// Deterministic offline recovery rung.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum RecoveryRung {
    /// Bounded transient retry with deterministic backoff.
    Retry = 1,
    /// Clean entity restart through L1 revocation and fresh admission.
    Restart = 2,
    /// Quarantine plus a deterministic degraded fallback path.
    QuarantineFallback = 3,
    /// A/B boot slot health verdict and rollback trigger.
    AbRollback = 4,
    /// Safe stillness when recovery budgets are exhausted.
    Santa = 5,
}

impl RecoveryRung {
    /// Next rung, or `Santa` at the top of the ladder.
    pub const fn next(self) -> Self {
        match self {
            Self::Retry => Self::Restart,
            Self::Restart => Self::QuarantineFallback,
            Self::QuarantineFallback => Self::AbRollback,
            Self::AbRollback | Self::Santa => Self::Santa,
        }
    }

    /// English name used by the serial console.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Retry => "retry",
            Self::Restart => "restart",
            Self::QuarantineFallback => "quarantine fallback",
            Self::AbRollback => "ab rollback verdict",
            Self::Santa => "santa",
        }
    }
}

/// Outcome of one ladder climb.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LadderOutcome {
    /// Health restored on the named rung.
    Recovered(RecoveryRung),
    /// Entity isolated; fallback path is serving.
    Degraded,
    /// Rollback trigger armed for the named slot.
    Rollback(crate::boot_slot::BootSlot),
    /// Recovery budgets exhausted. Safe stillness.
    Santa,
}

#[cfg(test)]
mod tests {
    use super::RecoveryRung;

    #[test]
    fn ladder_climbs_in_order_and_stops_at_santa() {
        assert_eq!(RecoveryRung::Retry.next(), RecoveryRung::Restart);
        assert_eq!(
            RecoveryRung::Restart.next(),
            RecoveryRung::QuarantineFallback
        );
        assert_eq!(
            RecoveryRung::QuarantineFallback.next(),
            RecoveryRung::AbRollback
        );
        assert_eq!(RecoveryRung::AbRollback.next(), RecoveryRung::Santa);
        assert_eq!(RecoveryRung::Santa.next(), RecoveryRung::Santa);
    }
}
