//! `VitalKernel` implementation for the concrete Ānandamaya kernel.

#![forbid(unsafe_code)]

use aios_contracts::{
    CapabilityHandle, EntityId, IpcMessage, Rights, RingError, Signal, SignalHandle, StreamError,
    VitalKernel,
};

use crate::caller::CallerContext;
use crate::core::Kernel;
use crate::vitality::VitalityAuthority;

impl VitalKernel for Kernel {
    type Caller = CallerContext;
    type Authority = VitalityAuthority;

    fn caller_entity(caller: Self::Caller) -> EntityId {
        caller.entity()
    }

    fn caller_is_live(&self, caller: Self::Caller) -> bool {
        Kernel::caller_is_live(self, caller)
    }

    fn mint_vitality(&mut self) -> Option<Self::Authority> {
        Kernel::mint_vitality(self)
    }

    fn admit(
        &mut self,
        authority: Self::Authority,
        entity: EntityId,
    ) -> Option<(Self::Caller, CapabilityHandle)> {
        Kernel::admit(self, authority, entity)
    }

    fn revoke_entity(&mut self, authority: Self::Authority, entity: EntityId) -> bool {
        Kernel::revoke_entity(self, authority, entity)
    }

    fn check_capability(
        &self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        needed: Rights,
    ) -> bool {
        Kernel::check_capability(self, caller, capability, needed)
    }

    fn ipc_send(&mut self, caller: Self::Caller, message: IpcMessage) -> Result<u64, RingError> {
        Kernel::ipc_send(self, caller, message)
    }

    fn ipc_recv(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        Kernel::ipc_recv(self, caller, capability)
    }

    fn pending_mask(&self, entity: EntityId) -> u8 {
        Kernel::pending_mask(self, entity)
    }

    fn ipc_recv_band(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        band: aios_contracts::CadenceBand,
    ) -> Result<Signal, RingError> {
        Kernel::ipc_recv_band(self, caller, capability, band)
    }

    fn alloc_stream(&mut self, caller: Self::Caller) -> Option<SignalHandle> {
        Kernel::alloc_stream(self, caller)
    }

    fn grant_stream_read(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        Kernel::grant_stream_read(self, caller, handle, receiver)
    }

    fn stream_write(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        Kernel::stream_write(self, caller, handle, data)
    }

    fn stream_with_mut<R>(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        f: impl FnOnce(&mut [u8; aios_contracts::STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        Kernel::stream_with_mut(self, caller, handle, f)
    }

    fn stream_read(
        &self,
        caller: Self::Caller,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
        Kernel::stream_read(self, caller, handle)
    }

    fn release_stream(
        &mut self,
        caller: Self::Caller,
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
