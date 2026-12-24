//! Vijñānamaya discernment seam (`DiscernmentGate`).
//!
//! *Sāṁkhya* separation: outer layers like L3 `Manomaya` deliberate
//! (*saṁkalpa–vikalpa*), whereas L2 `Vijñānamaya` (*Buddhi*) renders the
//! decisive verdict (*adhyavasāya / niścaya*). Pure contract types only —
//! zero policy lives in `contracts` or L1 `Ānandamaya`.

use crate::cadence::CadenceBand;
use crate::entity::EntityId;

/// Epistemic source (*Pramāṇa* class) backing a proposal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EpistemicSource {
    /// Direct capability-sealed observation witnessed inside L1/L2 (*Pratyakṣa*).
    Pratyaksha,
    /// Deterministic bounded inference derived from witnessed state (*Anumāna*).
    Anumana,
    /// Trusted boot authority or direct human override testimony (*Āgama*).
    Agama,
    /// Untrusted, external, or speculative claim not yet verified.
    Unverified,
}

/// Risk level of a proposed outward action or durable mutation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RiskLevel {
    /// Observation, preview, or read-only reply.
    ReadOnly,
    /// Bounded mutation within an entity's own scoped state.
    BoundedWrite,
    /// Structural change affecting admission, slots, or another entity.
    Structural,
    /// Irreversible mutation, shutdown, rollback, or external commitment.
    Irreversible,
}

/// Decisive verdict returned by L2 `Vijñānamaya` (*Buddhi*).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiscernmentVerdict {
    /// Clear truth and sufficient energy/poise: action may proceed via L2/L4.
    Approve,
    /// May proceed only in read-only, dry-run, or sandboxed form.
    Constrain,
    /// Pause and wait for calm, energy refill, cooldown, or human confirmation.
    Defer,
    /// Rejected unconditionally (quarantined, dead, or unsafe).
    Veto,
}

/// Typed discernment request submitted to L2 `Vijñānamaya`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiscernmentRequest {
    /// Requesting entity identity.
    pub entity: EntityId,
    /// Cadence band on which the action will travel.
    pub band: CadenceBand,
    /// Epistemic provenance of the request.
    pub source: EpistemicSource,
    /// Risk classification of the proposed effect.
    pub risk: RiskLevel,
    /// Estimated `Ojas` energy cost.
    pub cost: u32,
}

/// L2 `Vijñānamaya` discernment contract consulted by outer layers (e.g. L3 `Manomaya`).
pub trait DiscernmentGate {
    /// Evaluates `req` fail-closed against live L2 state (`Pramāṇa`, `Vairāgya`,
    /// `Saṁvara`, `Utsarga`, and epistemic provenance).
    fn discern(&self, req: &DiscernmentRequest) -> DiscernmentVerdict;
}
