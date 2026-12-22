//! Shared AIOS contracts.
//!
//! This crate is `no_std` and needs no heap. Kernel, runtime, and host tests
//! all speak these types.

#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

pub mod cadence;
pub mod capability;
pub mod entity;
pub mod fixed;
pub mod flow;
pub mod introspection;
pub mod ipc;
pub mod recovery;
pub mod ring;
pub mod signal;
pub mod stream;

pub use cadence::CadenceBand;
pub use capability::{CapabilityHandle, Rights};
pub use entity::EntityId;
pub use flow::{Backpressure, FlowMeta};
pub use introspection::{EntityState, FlowSnapshot, Health, IntrospectionReport, RecoveryRecipe};
pub use ipc::{IpcMessage, IpcOp};
pub use recovery::{RecoveryEvent, RecoveryMachine, RecoveryState};
pub use ring::{RingError, SignalRing};
pub use signal::{Signal, SignalKind};
pub use stream::{SignalHandle, StreamBuffer, StreamError, STREAM_CAPACITY, STREAM_SLOTS};
