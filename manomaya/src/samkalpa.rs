//! *Saṁkalpa–Vikalpa*: deliberation forms a typed [`IntentProposal`], and only
//! live L2 [`DiscernmentGate`] can mint a sealed [`ApprovedIntent`] token.
//!
//! Compile-time safety: [`ApprovedIntent`] has private fields and no public
//! constructor — `Vikalpa` speculation cannot bypass `Buddhi` discernment.

use aios_contracts::{
    CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EffectorKind, EntityId,
    EpistemicSource, RiskLevel, Vritti,
};

use crate::indriya::build_request;

/// Candidate intent formed by *Saṁkalpa* before L2 discernment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntentProposal {
    /// Requesting entity.
    pub entity: EntityId,
    /// Target effector organ (*Karmendriya*).
    pub effector: EffectorKind,
    /// Cadence band.
    pub band: CadenceBand,
    /// Epistemic modification tag.
    pub vritti: Vritti,
    /// Sanitized provenance.
    pub source: EpistemicSource,
    /// Explicit risk override (defaults conservatively from `effector`).
    pub risk_override: Option<RiskLevel>,
    /// Estimated `Ojas` cost.
    pub cost: u32,
    /// Correlation trace id.
    pub trace_id: u64,
    /// Compact intent payload word.
    pub word: u64,
}

/// Enforces *Satyam* epistemic coherence between a proposal's `Vritti` and its
/// claimed `EpistemicSource` before it ever reaches L2 `Buddhi`.
///
/// - `Vikalpa` (speculation) cannot claim `Pratyaksha` or `Agama`; downgraded to `Unverified`.
/// - `Smrti` (memory recall) cannot claim fresh `Agama` override; downgraded to `Anumana`.
/// - `Viparyaya` and `Nidra` always downgrade to `Unverified` (and are vetoed).
pub const fn coherent_source(vritti: Vritti, source: EpistemicSource) -> EpistemicSource {
    match (vritti, source) {
        (Vritti::Vikalpa, EpistemicSource::Pratyaksha | EpistemicSource::Agama) => {
            EpistemicSource::Unverified
        }
        (Vritti::Smrti, EpistemicSource::Agama) => EpistemicSource::Anumana,
        (Vritti::Viparyaya | Vritti::Nidra, _) => EpistemicSource::Unverified,
        (_, s) => s,
    }
}

impl IntentProposal {
    /// Converts this proposal into the L2 [`DiscernmentRequest`], applying
    /// [`coherent_source`] so epistemic provenance can never be laundered.
    pub const fn as_request(&self) -> DiscernmentRequest {
        build_request(
            self.entity,
            self.band,
            self.effector,
            coherent_source(self.vritti, self.source),
            self.risk_override,
            self.cost,
        )
    }
}

/// Sealed token proving L2 `Vijñānamaya` approved (or read-only constrained) an intent.
/// Deliberately non-Clone. Only a token bound by ManasEngine can issue an effect.
#[derive(Debug, PartialEq, Eq)]
pub struct ApprovedIntent {
    pub(crate) grant: Option<crate::approval::Grant>,
    proposal: IntentProposal,
    verdict: DiscernmentVerdict,
    evidence: Option<crate::Percept>,
}

impl ApprovedIntent {
    pub(crate) fn bind_evidence(&mut self, percept: &crate::Percept) {
        self.evidence = Some(*percept);
    }

    /// The source observation travels with the verdict until issue.
    pub const fn evidence(&self) -> Option<&crate::Percept> {
        self.evidence.as_ref()
    }

    pub(crate) fn valid_at(&self, generation: u64, now: u64) -> bool {
        generation != 0
            && self.evidence.is_none_or(|e| {
                e.generation == generation
                    && e.tick <= now
                    && now - e.tick <= crate::MAX_SMRTI_AGE_TICKS
            })
    }

    /// Live scope when this is an executable decision, absent for deliberation only.
    pub fn scope(&self) -> Option<&crate::EffectScope> {
        self.grant.as_ref().map(|g| &g.scope)
    }

    /// Approved proposal payload.
    pub const fn proposal(&self) -> &IntentProposal {
        &self.proposal
    }

    /// Verdict granted by L2 (`Approve` or `Constrain`).
    pub const fn verdict(&self) -> DiscernmentVerdict {
        self.verdict
    }

    /// True when the intent was constrained to read-only / preview form.
    pub const fn is_constrained(&self) -> bool {
        matches!(self.verdict, DiscernmentVerdict::Constrain)
    }
}

/// Outcome of submitting an [`IntentProposal`] to L2 [`DiscernmentGate`].
#[derive(Debug, PartialEq, Eq)]
pub enum SamkalpaOutcome {
    /// Sealed token minted; effector may proceed via L2/L4.
    Cleared(ApprovedIntent),
    /// Held back awaiting calm, energy, cooldown, or human confirmation.
    Deferred,
    /// Rejected unconditionally (`Viparyaya` or L2 veto).
    Vetoed,
}

/// Submits `proposal` to live L2 `gate`. `Viparyaya` and `Nidra` are vetoed
/// before even asking L2; epistemic coherence is enforced via [`coherent_source`];
/// only `Approve` or `Constrain` can mint [`ApprovedIntent`].
pub fn submit_to_gate<G: DiscernmentGate>(gate: &G, proposal: IntentProposal) -> SamkalpaOutcome {
    if proposal.cost == 0 || matches!(proposal.vritti, Vritti::Viparyaya | Vritti::Nidra) {
        return SamkalpaOutcome::Vetoed;
    }
    let request = proposal.as_request();
    let mut verdict = gate.discern(&request);
    // Regardless of the gate implementation, uncertainty never grants a
    // mutation or a live send. Only a Vak preview can consume this verdict.
    if verdict == DiscernmentVerdict::Approve
        && (matches!(proposal.vritti, Vritti::Vikalpa | Vritti::Smrti)
            || matches!(
                request.source,
                EpistemicSource::Unverified | EpistemicSource::Anumana
            ))
    {
        verdict = DiscernmentVerdict::Constrain;
    }
    match verdict {
        DiscernmentVerdict::Approve | DiscernmentVerdict::Constrain => {
            SamkalpaOutcome::Cleared(ApprovedIntent {
                grant: None,
                evidence: None,
                proposal: IntentProposal {
                    source: request.source,
                    ..proposal
                },
                verdict,
            })
        }
        DiscernmentVerdict::Defer => SamkalpaOutcome::Deferred,
        DiscernmentVerdict::Veto => SamkalpaOutcome::Vetoed,
    }
}

#[cfg(test)]
mod tests {
    use super::{coherent_source, submit_to_gate, IntentProposal, SamkalpaOutcome};
    use aios_contracts::{
        CadenceBand, DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EffectorKind,
        EntityId, EpistemicSource, RiskLevel, Vritti,
    };

    struct ApproveAll;
    impl DiscernmentGate for ApproveAll {
        fn discern(&self, _req: &DiscernmentRequest) -> DiscernmentVerdict {
            DiscernmentVerdict::Approve
        }
    }

    #[test]
    fn viparyaya_and_nidra_never_clear_even_with_permissive_gate() {
        let base = IntentProposal {
            entity: EntityId::CORE,
            effector: EffectorKind::Pani,
            band: CadenceBand::Intelligence,
            vritti: Vritti::Viparyaya,
            source: EpistemicSource::Unverified,
            risk_override: Some(RiskLevel::BoundedWrite),
            cost: 1,
            trace_id: 1,
            word: 1,
        };
        assert_eq!(submit_to_gate(&ApproveAll, base), SamkalpaOutcome::Vetoed);
        let mut nidra = base;
        nidra.vritti = Vritti::Nidra;
        assert_eq!(submit_to_gate(&ApproveAll, nidra), SamkalpaOutcome::Vetoed);
        let mut ok = base;
        ok.vritti = Vritti::Pramana;
        assert!(matches!(
            submit_to_gate(&ApproveAll, ok),
            SamkalpaOutcome::Cleared(_)
        ));
    }

    #[test]
    fn satyam_coherence_prevents_epistemic_laundering() {
        assert_eq!(
            coherent_source(Vritti::Vikalpa, EpistemicSource::Pratyaksha),
            EpistemicSource::Unverified
        );
        assert_eq!(
            coherent_source(Vritti::Vikalpa, EpistemicSource::Agama),
            EpistemicSource::Unverified
        );
        assert_eq!(
            coherent_source(Vritti::Smrti, EpistemicSource::Agama),
            EpistemicSource::Anumana
        );
        let laundered = IntentProposal {
            entity: EntityId::CORE,
            effector: EffectorKind::Pani,
            band: CadenceBand::Vital,
            vritti: Vritti::Vikalpa,
            source: EpistemicSource::Pratyaksha,
            risk_override: Some(RiskLevel::BoundedWrite),
            cost: 1,
            trace_id: 7,
            word: 1,
        };
        assert_eq!(laundered.as_request().source, EpistemicSource::Unverified);
        let SamkalpaOutcome::Cleared(approved) = submit_to_gate(&ApproveAll, laundered) else {
            panic!("expected cleared under permissive test gate");
        };
        assert_eq!(approved.proposal().source, EpistemicSource::Unverified);
        assert!(approved.is_constrained());
    }
}
