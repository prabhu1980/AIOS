//! L1 operations the vital sheath may call. No concrete kernel types.

use aios_contracts::{
    CallerContext, CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle,
    StreamError, VitalityAuthority,
};

/// Sealed L1 surface used by Prāṇamaya.
pub trait VitalKernel {
    /// Mints the single boot lifecycle authority.
    fn mint_vitality(&mut self) -> Option<VitalityAuthority>;
    /// Admits an entity under sealed lifecycle authority.
    fn admit(
        &mut self,
        authority: VitalityAuthority,
        entity: EntityId,
    ) -> Option<(CallerContext, CapabilityHandle)>;
    /// Dissolves an entity through L1 Laya.
    fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool;
    /// Sends capability IPC.
    fn ipc_send(&mut self, caller: CallerContext, message: IpcMessage) -> Result<u64, RingError>;
    /// Receives capability IPC.
    fn ipc_recv(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError>;
    /// Allocates a stream owned by the caller.
    fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle>;
    /// Grants a receiver read authority.
    fn grant_stream_read(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle>;
    /// Writes a stream.
    fn stream_write(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError>;
    /// Reads a stream.
    fn stream_read(
        &self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError>;
    /// Releases a stream owned by the caller.
    fn release_stream(
        &mut self,
        caller: CallerContext,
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
