//! Ānandamaya microkernel.
//!
//! Policy-free core: serial bring-up, exception containment, monotonic time,
//! capability tables, cadence rings, stream buffers, revocation, and idle stillness.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod arch;
pub mod caller;
pub mod capability;
pub mod core;
pub mod frames;
pub mod interlock;
pub mod process;
pub mod samples;
pub mod serial;
pub mod stillness;
pub mod streams;
pub mod time;
pub mod vital_api;
pub mod vitality;
pub mod wake;
pub mod watchdog;

pub use crate::caller::CallerContext;
pub use crate::core::Kernel;
pub use crate::vitality::VitalityAuthority;
pub use stillness::{enter_stillness, idle_once};
