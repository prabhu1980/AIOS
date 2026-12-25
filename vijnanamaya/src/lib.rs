//! Vijñānamaya Kośa — L2 intuition & discernment sheath (*Jñāna-Śakti / Buddhi*).
//!
//! Replaces the old Prāṇamaya structural naming while keeping pure `Ojas` energy
//! mechanics unchanged: `pramana` (witnessed admission & sovereign `Ojas`),
//! `vairagya` (detachment & leak-free dissolution), `viveka` (discriminating
//! cadence balance), `pratyaksha` (isolated perceptual conduits), `niscaya`
//! (decisive 5-rung ascent), and `pratibha` (5-fold *Ṛtaṁbharā* intuitive
//! reflexes). Speaks to L1 Ānandamaya only through sealed tokens and `contracts`.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod bija;
pub mod buddhi;
pub mod console_grant;
pub mod d5;
pub mod domain;
pub mod execution;
pub mod ids;
pub mod kala;
pub mod kernel_api;
pub mod niscaya;
pub mod pramana;
pub mod pratibha;
pub mod pratyaksha;
pub mod vairagya;
pub mod viveka;

pub use buddhi::{run_buddhi_loop, BuddhiEngine};
pub use kala::KalaClock;
pub use kernel_api::VitalKernel;
pub use pratibha::Pratibha;
