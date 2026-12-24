//! *Citta-vṛtti* epistemic classification and *Smṛti* freshness validation.
//!
//! Prevents *Viparyaya* (spoofed/malformed input) and *Vikalpa* (unverified
//! speculation) from masquerading as *Pramāṇa* truth.

use aios_contracts::{EpistemicSource, RecordMeta, SensoryChannel, SensoryEvent, Vritti};

/// Maximum age (in trusted ticks) before recalled `ServiceState` is flagged stale.
pub const MAX_SMRTI_AGE_TICKS: u64 = 64;

/// Classifies an incoming [`SensoryEvent`] into its unforgeable `Vritti` and
/// sanitized `EpistemicSource`.
///
/// Rule: only `Tvak` human override or L1/L2-witnessed `Pratyaksha` may enter
/// as `Pramana`. Any external claim asserting `Agama` on another channel is
/// downgraded to `Unverified` / `Viparyaya`.
pub const fn classify_stimulus(event: &SensoryEvent) -> (Vritti, EpistemicSource) {
    if !event.well_formed {
        return (Vritti::Viparyaya, EpistemicSource::Unverified);
    }
    match (event.channel, event.epistemic) {
        (SensoryChannel::Tvak, EpistemicSource::Agama) => (Vritti::Pramana, EpistemicSource::Agama),
        // Non-Tvak claims cannot self-assert Agama (human override).
        (_, EpistemicSource::Agama) => (Vritti::Viparyaya, EpistemicSource::Unverified),
        (_, EpistemicSource::Pratyaksha) => (Vritti::Pramana, EpistemicSource::Pratyaksha),
        (_, EpistemicSource::Anumana) => (Vritti::Vikalpa, EpistemicSource::Anumana),
        (_, EpistemicSource::Unverified) => (Vritti::Vikalpa, EpistemicSource::Unverified),
    }
}

/// Validates whether recalled *Smṛti* metadata is still live and uncorrupted.
pub const fn is_smrti_fresh(meta: &RecordMeta, expected_generation: u64, now: u64) -> bool {
    meta.generation != 0
        && meta.generation == expected_generation
        && meta.tick <= now
        && now - meta.tick <= MAX_SMRTI_AGE_TICKS
        && !matches!(meta.vritti, Vritti::Viparyaya)
}

#[cfg(test)]
mod tests {
    use super::{classify_stimulus, is_smrti_fresh, MAX_SMRTI_AGE_TICKS};
    use aios_contracts::{
        CadenceBand, EntityId, EpistemicSource, MemoryClass, RecordMeta, SensoryChannel,
        SensoryEvent, Vritti,
    };

    fn ev(channel: SensoryChannel, epistemic: EpistemicSource, well_formed: bool) -> SensoryEvent {
        SensoryEvent {
            channel,
            source_entity: EntityId::SAMPLE,
            band: CadenceBand::Intelligence,
            trace_id: 1,
            word: 42,
            tick: 1,
            epistemic,
            well_formed,
        }
    }

    #[test]
    fn spoofed_agama_outside_tvak_is_downgraded_to_viparyaya() {
        assert_eq!(
            classify_stimulus(&ev(SensoryChannel::Tvak, EpistemicSource::Agama, true)),
            (Vritti::Pramana, EpistemicSource::Agama)
        );
        assert_eq!(
            classify_stimulus(&ev(SensoryChannel::Srotra, EpistemicSource::Agama, true)),
            (Vritti::Viparyaya, EpistemicSource::Unverified)
        );
        assert_eq!(
            classify_stimulus(&ev(
                SensoryChannel::Rasana,
                EpistemicSource::Pratyaksha,
                false
            )),
            (Vritti::Viparyaya, EpistemicSource::Unverified)
        );
    }

    #[test]
    fn smrti_freshness_rejects_retired_mismatched_and_stale_records() {
        let meta = RecordMeta {
            class: MemoryClass::ServiceState,
            entity: EntityId::CORE,
            generation: 3,
            tick: 10,
            vritti: Vritti::Pramana,
            digest: 0x1234,
        };
        assert!(is_smrti_fresh(&meta, 3, 10));
        assert!(!is_smrti_fresh(&meta, 3, 9));
        assert!(is_smrti_fresh(&meta, 3, 10 + MAX_SMRTI_AGE_TICKS));
        assert!(!is_smrti_fresh(&meta, 3, 10 + MAX_SMRTI_AGE_TICKS + 1));
        assert!(!is_smrti_fresh(&meta, 4, 10));
        let mut retired = meta;
        retired.generation = 0;
        assert!(!is_smrti_fresh(&retired, 0, 10));
    }
}
