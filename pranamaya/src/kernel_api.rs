//! L1 operations the vital sheath may call. No driver or scheduler policy.

use aios_contracts::{
    CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle, StreamError,
};
use aios_kernel::{CallerContext, Kernel};

/// Sealed L1 surface used by Prāṇamaya.
pub trait VitalKernel {
    /// Admits an entity and mints a sealed caller plus endpoint.
    fn admit(&mut self, entity: EntityId) -> Option<(CallerContext, CapabilityHandle)>;
    /// Dissolves an entity through L1 Laya.
    fn revoke_entity(&mut self, entity: EntityId) -> bool;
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

impl VitalKernel for Kernel {
    fn admit(&mut self, entity: EntityId) -> Option<(CallerContext, CapabilityHandle)> {
        Kernel::admit(self, entity)
    }

    fn revoke_entity(&mut self, entity: EntityId) -> bool {
        Kernel::revoke_entity(self, entity)
    }

    fn ipc_send(&mut self, caller: CallerContext, message: IpcMessage) -> Result<u64, RingError> {
        Kernel::ipc_send(self, caller, message)
    }

    fn ipc_recv(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        Kernel::ipc_recv(self, caller, capability)
    }

    fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
        Kernel::alloc_stream(self, caller)
    }

    fn grant_stream_read(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        Kernel::grant_stream_read(self, caller, handle, receiver)
    }

    fn stream_write(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        Kernel::stream_write(self, caller, handle, data)
    }

    fn stream_read(
        &self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
        Kernel::stream_read(self, caller, handle)
    }

    fn release_stream(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<(), StreamError> {
        Kernel::release_stream(self, caller, handle)
    }

    fn capability_slots_in_use(&self) -> usize {
        Kernel::capability_slots_in_use(self)
    }

    fn stream_slots_in_use(&self) -> usize {
        Kernel::stream_slots_in_use(self)
    }

    fn holder_slots_in_use(&self) -> usize {
        Kernel::holder_slots_in_use(self)
    }

    fn is_admitted(&self, entity: EntityId) -> bool {
        Kernel::is_admitted(self, entity)
    }

    fn pending_len(&self, entity: EntityId) -> usize {
        Kernel::pending_len(self, entity)
    }
}
