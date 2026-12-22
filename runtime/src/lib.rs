//! Cycle 1 seed runtime.
//!
//! Sample entity, supervisor, storage, and the calm serial report.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

pub mod console;
pub mod kernel_api;
pub mod platform;
pub mod sample;
pub mod seed;
pub mod storage;
pub mod supervisor;

pub use platform::Platform;
pub use seed::run_seed_loop;
