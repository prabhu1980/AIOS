//! Prāṇamaya vital sheath.
//!
//! Supervisor, cadence scheduler, isolated transport, and the offline 5-rung
//! recovery ladder. This crate lives outside L1 Ānandamaya and speaks to the
//! core only through sealed tokens and `contracts`.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod apana;
pub mod clock;
pub mod engine;
pub mod ids;
pub mod kernel_api;
pub mod prana;
pub mod samana;
pub mod slots;
pub mod udana;
pub mod upaprana;
pub mod vyana;

pub use clock::OjasClock;
pub use engine::{run_vital_loop, VitalEngine};
pub use kernel_api::VitalKernel;
pub use upaprana::Upaprana;
