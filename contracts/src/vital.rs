//! Generic L1 surface. Caller and authority tokens are associated types so
//! outer crates cannot construct or forge them.

use crate::cadence::CadenceBand;
use crate::capability::{CapabilityHandle, Rights};
use crate::entity::EntityId;
use crate::ipc::IpcMessage;
use crate::ring::RingError;
use crate::signal::Signal;
use crate::stream::{SignalHandle, StreamError};

/// Sealed L1 operations used by Prāṇamaya.
pub trait VitalKernel {
    /// Kernel-minted caller token. Unforgeable outside the implementing crate.
    type Caller: Copy;
    /// Kernel-minted lifecycle authority. Unforgeable outside the implementing crate.
    type Authority: Copy;

    /// Entity bound to a caller token.
    fn caller_entity(caller: Self::Caller) -> EntityId;
    /// True when the caller token still matches a live L1 seal.
    fn caller_is_live(&self, caller: Self::Caller) -> bool;
    /// Mints the single boot lifecycle authority.
    fn mint_vitality(&mut self) -> Option<Self::Authority>;
    /// Admits an entity under sealed lifecycle authority.
    fn admit(
        &mut self,
        authority: Self::Authority,
        entity: EntityId,
    ) -> Option<(Self::Caller, CapabilityHandle)>;
    /// Dissolves an entity through L1 Laya.
    fn revoke_entity(&mut self, authority: Self::Authority, entity: EntityId) -> bool;
    /// Checks a live capability for `needed` rights.
    fn check_capability(
        &self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        needed: Rights,
    ) -> bool;
    /// Sends capability IPC.
    fn ipc_send(&mut self, caller: Self::Caller, message: IpcMessage) -> Result<u64, RingError>;
    /// Receives capability IPC.
    fn ipc_recv(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError>;
    /// Bitmask of non-empty cadence bands waiting for `entity` (bit `band as u8`).
    /// Zero indicates complete stillness.
    fn pending_mask(&self, entity: EntityId) -> u8 {
        if self.pending_len(entity) > 0 {
            1
        } else {
            0
        }
    }
    /// Receives one signal from an explicit cadence band so outer flow layers
    /// can conduct fairness directly over L1 without duplicate queues.
    fn ipc_recv_band(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        _band: CadenceBand,
    ) -> Result<Signal, RingError> {
        self.ipc_recv(caller, capability)
    }
    /// Allocates a stream owned by the caller.
    fn alloc_stream(&mut self, caller: Self::Caller) -> Option<SignalHandle>;
    /// Grants a receiver read authority.
    fn grant_stream_read(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle>;
    /// Writes a stream.
    fn stream_write(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError>;
    /// Writes a stream directly in-place through a checked handle (zero memcpy).
    fn stream_with_mut<R>(
        &mut self,
        _caller: Self::Caller,
        _handle: SignalHandle,
        _f: impl FnOnce(&mut [u8; crate::stream::STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        Err(StreamError::Denied)
    }
    /// Reads a stream.
    fn stream_read(&self, caller: Self::Caller, handle: SignalHandle)
        -> Result<&[u8], StreamError>;
    /// Releases a stream owned by the caller.
    fn release_stream(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
    ) -> Result<(), StreamError>;
    /// Live capability slots.
    fn capability_slots_in_use(&self) -> usize;
    /// Live stream slots.
    fn stream_slots_in_use(&self) -> usize;
    /// Live holder slots.
    fn holder_slots_in_use(&self) -> usize;
    /// True when the entity is admitted.
    fn is_admitted(&self, entity: EntityId) -> bool;
    /// Pending mailbox occupancy.
    fn pending_len(&self, entity: EntityId) -> usize;
}
