//! Recovery outcomes. Escalation policy lives in Vijñānamaya.

/// Deterministic offline recovery rung identifier.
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

/// Outcome of one ladder climb.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LadderOutcome {
    /// Wait for this trusted tick before attempting the next retry.
    Waiting { ready_at: u64 },
    /// Replacement rights exist, but the service has not yet answered a fresh probe.
    AwaitingProbe,
    /// The failed service remains isolated on a known healthy image.
    Contained,
    /// Image health remains unknown. Obtain independent evidence before deciding.
    ProbeSlot(crate::boot_slot::BootSlot),
    /// Health restored on the named rung.
    Recovered(RecoveryRung),
    /// Entity isolated; fallback path is serving.
    Degraded,
    /// Rollback trigger armed for the named slot.
    Rollback(crate::boot_slot::BootSlot),
    /// Recovery budgets exhausted. Safe stillness.
    Santa,
    /// A rung failed and recovery must escalate.
    Escalate(RecoveryRung),
}
