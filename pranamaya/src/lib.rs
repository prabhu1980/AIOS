//! Prāṇamaya vital sheath.
//!
//! Supervisor, cadence scheduler, isolated transport, and the offline 5-rung
//! recovery ladder. This crate lives outside L1 Ānandamaya and speaks to the
//! core only through sealed `CallerContext` tokens and `contracts`.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod apana;
pub mod engine;
pub mod kernel_api;
pub mod prana;
pub mod samana;
pub mod udana;
pub mod vyana;

pub use engine::run_vital_loop;
pub use kernel_api::VitalKernel;
