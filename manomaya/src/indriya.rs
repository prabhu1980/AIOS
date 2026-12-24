//! Five *Jñānendriyas* (perception ingress) and five *Karmendriyas* (action egress).
//!
//! Maps external stimuli and outgoing effector intents cleanly onto L2
//! `DiscernmentRequest` fields (`CadenceBand`, `RiskLevel`, `EpistemicSource`).

use aios_contracts::{
    CadenceBand, DiscernmentRequest, EffectorKind, EntityId, EpistemicSource, RiskLevel,
    SensoryChannel, SensoryEvent, Vritti,
};

use crate::vritti::classify_stimulus;

/// Normalized mental percept produced by a *Jñānendriya*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Percept {
    /// Receiving sensory channel.
    pub channel: SensoryChannel,
    /// Originating entity.
    pub source_entity: EntityId,
    /// Assigned cadence band (respecting `Tvak` priority).
    pub band: CadenceBand,
    /// Unforgeable classified `Vritti`.
    pub vritti: Vritti,
    /// Sanitized epistemic provenance.
    pub epistemic: EpistemicSource,
    /// Correlation trace id.
    pub trace_id: u64,
    /// Compact payload word.
    pub word: u64,
    /// Arrival tick.
    pub tick: u64,
    /// True when this percept is a direct human override on `Tvak`.
    pub human_override: bool,
}

/// Passes a raw [`SensoryEvent`] through its *Jñānendriya* and assigns taint-safe
/// `Vritti`, `EpistemicSource`, and effective `CadenceBand`.
pub const fn perceive(event: &SensoryEvent) -> Percept {
    let (vritti, epistemic) = classify_stimulus(event);
    let human_override = event.is_human_override();
    let band = if human_override {
        CadenceBand::Reflex
    } else {
        match event.channel {
            SensoryChannel::Ghrana => CadenceBand::Vital,
            SensoryChannel::Srotra | SensoryChannel::Tvak => event.band,
            SensoryChannel::Caksus | SensoryChannel::Rasana => CadenceBand::Intelligence,
        }
    };
    Percept {
        channel: event.channel,
        source_entity: event.source_entity,
        band,
        vritti,
        epistemic,
        trace_id: event.trace_id,
        word: event.word,
        tick: event.tick,
        human_override,
    }
}

/// Default conservative [`RiskLevel`] for each *Karmendriya* effector organ.
pub const fn default_risk(effector: EffectorKind) -> RiskLevel {
    match effector {
        EffectorKind::Vak => RiskLevel::ReadOnly,
        EffectorKind::Pada | EffectorKind::Payu => RiskLevel::BoundedWrite,
        EffectorKind::Pani => RiskLevel::Structural,
        EffectorKind::Upastha => RiskLevel::Irreversible,
    }
}

/// Builds an L2 [`DiscernmentRequest`] for one *Karmendriya* effector proposal.
pub const fn build_request(
    entity: EntityId,
    band: CadenceBand,
    effector: EffectorKind,
    source: EpistemicSource,
    risk_override: Option<RiskLevel>,
    cost: u32,
) -> DiscernmentRequest {
    let risk = match risk_override {
        Some(r) => r,
        None => default_risk(effector),
    };
    DiscernmentRequest {
        entity,
        band,
        source,
        risk,
        cost,
    }
}

#[cfg(test)]
mod tests {
    use super::{build_request, default_risk, perceive};
    use aios_contracts::{
        CadenceBand, EffectorKind, EntityId, EpistemicSource, RiskLevel, SensoryChannel,
        SensoryEvent, Vritti,
    };

    #[test]
    fn tvak_override_promotes_to_reflex_and_maps_risks_conservatively() {
        let ev = SensoryEvent {
            channel: SensoryChannel::Tvak,
            source_entity: EntityId::CORE,
            band: CadenceBand::Background,
            trace_id: 7,
            word: 1,
            tick: 2,
            epistemic: EpistemicSource::Agama,
            well_formed: true,
        };
        let p = perceive(&ev);
        assert!(p.human_override);
        assert_eq!(p.band, CadenceBand::Reflex);
        assert_eq!(p.vritti, Vritti::Pramana);
        assert_eq!(default_risk(EffectorKind::Vak), RiskLevel::ReadOnly);
        assert_eq!(default_risk(EffectorKind::Upastha), RiskLevel::Irreversible);
        let req = build_request(
            EntityId::CORE,
            p.band,
            EffectorKind::Pani,
            p.epistemic,
            None,
            1,
        );
        assert_eq!(req.risk, RiskLevel::Structural);
    }
}
