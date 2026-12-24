//! Manomaya Kośa contracts (`L3` mind, senses, epistemic *Vṛtti*, Tri-Guṇa,
//! and four durable *Smṛti* state classes).
//!
//! Pure `no_std` types shared across layers — zero policy lives here or in
//! L1 `Ānandamaya`.

use crate::cadence::CadenceBand;
use crate::entity::EntityId;
use crate::vijnana::EpistemicSource;

/// Tri-Guṇa operating quality of L3 `Manomaya` (*Sāṁkhya* / Bhagavad Gītā).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Guna {
    /// Clarity, poise, balanced focus (*Ekāgratā*). Healthy steady state.
    Sattva = 0,
    /// Kinetic drive, burst deliberation, active I/O. Bounded to prevent thrash.
    Rajas = 1,
    /// Inertia, dampening, rest/consolidation (*Nidrā*). Yields to stillness.
    Tamas = 2,
}

/// Five *Citta-vṛttis* (*Patañjali Yoga Sūtra 1.6*) tagging every mental item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Vritti {
    /// Valid cognition / capability-sealed fact or human override testimony.
    Pramana = 0,
    /// Misperception, malformed payload, spoofed provenance, or failed seal.
    Viparyaya = 1,
    /// Conceptual construct, draft plan, or unverified external claim.
    Vikalpa = 2,
    /// Quiescent, parked, or hibernated state snapshot.
    Nidra = 3,
    /// Recalled record from one of the four durable *Smṛti* classes.
    Smrti = 4,
}

impl Vritti {
    /// True when this mental modification carries verified truth suitable for
    /// durable mutation (still requires L2 `DiscernmentGate::Approve`).
    pub const fn is_verified(self) -> bool {
        matches!(self, Self::Pramana)
    }
}

/// Five *Jñānendriyas* (sensory organs of perception: external world → L3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SensoryChannel {
    /// Hearing: async events, timers, wake alerts, future audio (*Śrotra*).
    Srotra = 0,
    /// Touch: direct human input and physical override (*Tvak*).
    Tvak = 1,
    /// Sight: display/compositor frame metadata and visual buffers (*Cakṣus*).
    Caksus = 2,
    /// Taste: structured data ingestion and schema parsing (*Rasanā*).
    Rasana = 3,
    /// Smell: anomaly, drift, and backpressure scent (*Ghrāṇa*).
    Ghrana = 4,
}

/// Five *Karmendriyas* (effector organs of action: L3 → L2 → external world).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum EffectorKind {
    /// Speech: replies, console/UI output, IPC messages (*Vāk*).
    Vak = 0,
    /// Hand: durable state writes, record commits, commands (*Pāṇi*).
    Pani = 1,
    /// Feet: routing, context switches, navigation (*Pāda*).
    Pada = 2,
    /// Elimination: eviction, scratch scrubbing, stale purge (*Pāyu*).
    Payu = 3,
    /// Generation: spawning sessions or scoped child intents (*Upastha*).
    Upastha = 4,
}

/// Four durable state classes owned by L3 `Manomaya` (`docs/ARCHITECTURE.md`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MemoryClass {
    /// Read-only sealed OS metadata/config (*Śruti / Dharma* — pure Sattva).
    OsImmutable = 0,
    /// User records & preferences (*Smṛti-nidhi* — Sattva + Tamas).
    UserDurable = 1,
    /// Bounded entity checkpoints (*Saṁskāra* — Rajas + Sattva).
    ServiceState = 2,
    /// Short-lived deliberation workspace (*Vikalpa-kṣetra* — zero-scrubbed).
    EphemeralScratch = 3,
}

/// Provenance and freshness metadata attached to every *Smṛti* record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordMeta {
    /// Durable state class.
    pub class: MemoryClass,
    /// Owning entity identity.
    pub entity: EntityId,
    /// Non-zero owner generation (`0` denotes retired/uninitialized).
    pub generation: u64,
    /// Trusted `Kāla` tick when written.
    pub tick: u64,
    /// Epistemic modification tag at write time.
    pub vritti: Vritti,
    /// Content integrity checksum (FNV-1a drift check).
    pub digest: u64,
}

/// One typed external stimulus arriving through a *Jñānendriya*.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SensoryEvent {
    /// Sensory organ receiving this event.
    pub channel: SensoryChannel,
    /// Originating entity.
    pub source_entity: EntityId,
    /// Cadence band on which the stimulus arrived.
    pub band: CadenceBand,
    /// Correlation trace identifier.
    pub trace_id: u64,
    /// Compact payload word (bulk bytes stay in zero-copy `StreamBuffer`).
    pub word: u64,
    /// Trusted arrival tick.
    pub tick: u64,
    /// Claimed provenance (tainted unless arriving on trusted human-override path).
    pub epistemic: EpistemicSource,
    /// True only when syntactically/structurally valid at ingress.
    pub well_formed: bool,
}

impl SensoryEvent {
    /// True when this stimulus represents an unconditional human override on `Tvak`.
    pub const fn is_human_override(&self) -> bool {
        matches!(self.channel, SensoryChannel::Tvak)
            && matches!(self.epistemic, EpistemicSource::Agama)
            && self.well_formed
    }
}
