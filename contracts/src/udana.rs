//! Udāna recovery identifiers. Escalation order lives in Prāṇamaya.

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
