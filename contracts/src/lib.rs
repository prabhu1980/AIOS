//! Shared AIOS contracts.
//!
//! This crate is `no_std` and needs no heap. Kernel, runtime, and host tests
//! all speak these types.
//!
//! Made by Purpledrops from heaven.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

pub mod boot_slot;
pub mod cadence;
pub mod capability;
pub mod device;
pub mod entity;
pub mod fixed;
pub mod flow;
pub mod introspection;
pub mod ipc;
pub mod manas;
pub mod recovery;
pub mod ring;
pub mod signal;
pub mod stream;
pub mod udana;
pub mod vijnana;
pub mod vital;

pub use boot_slot::{BootSlot, SlotHealth};
pub use cadence::CadenceBand;
pub use capability::{CapabilityHandle, Rights};
pub use entity::EntityId;
pub use flow::{Backpressure, FlowMeta};
pub use introspection::{EntityState, FlowSnapshot, Health, IntrospectionReport, RecoveryRecipe};
pub use ipc::{IpcMessage, IpcOp};
pub use manas::{
    EffectorKind, Guna, MemoryClass, RecordMeta, SensoryChannel, SensoryEvent, Vritti,
};
pub use recovery::{RecoveryEvent, RecoveryMachine, RecoveryState};
pub use ring::{RingError, SignalRing};
pub use signal::{Signal, SignalKind};
pub use stream::{SignalHandle, StreamBuffer, StreamError, STREAM_CAPACITY, STREAM_SLOTS};
pub use udana::{LadderOutcome, RecoveryRung};
pub use vijnana::{
    DiscernmentGate, DiscernmentRequest, DiscernmentVerdict, EpistemicSource, RiskLevel,
};
pub use vital::VitalKernel;
