//! Cycle 2 seed runtime.
//!
//! Sample entity, supervisor, storage, Prāṇamaya vital loop, and the calm serial report.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod console;
pub mod continuity;
pub mod device_registry;
pub mod domain;
pub mod handoff;
pub mod kernel_api;
pub mod manas_loop;
pub mod platform;
#[cfg(any(test, all(feature = "diagnostics", target_os = "uefi")))]
mod qualification;
pub mod sample;
pub mod seed;
pub mod storage;
pub mod supervisor;
pub mod workloads;

pub use manas_loop::run_manomaya_loop;
pub use platform::Platform;
pub use seed::run_seed_loop;
