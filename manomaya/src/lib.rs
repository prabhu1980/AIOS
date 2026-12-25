//! Manomaya Kośa (`L3`) — coordinating mind and four-class *Smṛti* memory.
//!
//! Interfaces with external stimuli (`L5`) through the 5 *Jñānendriyas* and
//! 5 *Karmendriyas*, classifies *Citta-vṛtti*, governs attention (*Ekāgratā*)
//! and Tri-Guṇa balance, stores four durable state classes, and submits typed
//! *Saṁkalpa* requests to live L2 `Vijñānamaya` (`DiscernmentGate`).
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod approval;
pub mod domain;
pub mod effector;
pub mod focus;
pub mod goal;
pub mod guna;
pub mod indriya;
pub mod manas;
pub mod memory;
pub mod samkalpa;
pub mod vritti;

pub use approval::EffectScope;
pub use effector::{EffectError, EffectOutcome, KarmendriyaPort};
pub use focus::{FocusEntry, FocusError, FocusTable, NORMAL_FOCUS_SLOTS};
pub use guna::{GunaGovernor, GunaInputs, GUNA_CADENCE, RAJAS_BURST_CAP, TAMAS_QUIET_THRESHOLD};
pub use indriya::{build_request, default_risk, perceive, Evidence, Percept};
pub use manas::{ManasEngine, ManasStepReport, VIPARYAYA_STRIKE_LIMIT};
pub use memory::{
    InMemoryJournal, JournalEntry, MemoryError, MemoryJournal, ReplayReport, SmrtiStore,
};
pub use samkalpa::{
    coherent_source, submit_to_gate, ApprovedIntent, IntentProposal, SamkalpaOutcome,
};
pub use vritti::{classify_stimulus, is_smrti_fresh, MAX_SMRTI_AGE_TICKS};
