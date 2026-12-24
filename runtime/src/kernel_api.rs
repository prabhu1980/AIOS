//! Trusted runtime adapter from Prāṇamaya to the concrete Ānandamaya kernel.

use aios_contracts::{
    CapabilityHandle, EntityId, IpcMessage, Rights, RingError, Signal, SignalHandle, StreamError,
    VitalKernel,
};
use aios_kernel::{CallerContext, Kernel, VitalityAuthority};

/// Concrete L1 adapter. Lives in the trusted runtime integration layer.
pub struct KernelAdapter<'a> {
    kernel: &'a mut Kernel,
}

impl<'a> KernelAdapter<'a> {
    /// Wraps a live kernel.
    pub fn new(kernel: &'a mut Kernel) -> Self {
        Self { kernel }
    }
}

impl VitalKernel for KernelAdapter<'_> {
    type Caller = CallerContext;
    type Authority = VitalityAuthority;

    fn caller_entity(caller: Self::Caller) -> EntityId {
        caller.entity()
    }

    fn caller_is_live(&self, caller: Self::Caller) -> bool {
        self.kernel.caller_is_live(caller)
    }

    fn mint_vitality(&mut self) -> Option<Self::Authority> {
        self.kernel.mint_vitality()
    }

    fn admit(
        &mut self,
        authority: Self::Authority,
        entity: EntityId,
    ) -> Option<(Self::Caller, CapabilityHandle)> {
        self.kernel.admit(authority, entity)
    }

    fn revoke_entity(&mut self, authority: Self::Authority, entity: EntityId) -> bool {
        self.kernel.revoke_entity(authority, entity)
    }

    fn check_capability(
        &self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        needed: Rights,
    ) -> bool {
        self.kernel.check_capability(caller, capability, needed)
    }

    fn ipc_send(&mut self, caller: Self::Caller, message: IpcMessage) -> Result<u64, RingError> {
        self.kernel.ipc_send(caller, message)
    }

    fn ipc_recv(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        self.kernel.ipc_recv(caller, capability)
    }

    fn pending_mask(&self, entity: EntityId) -> u8 {
        self.kernel.pending_mask(entity)
    }

    fn ipc_recv_band(
        &mut self,
        caller: Self::Caller,
        capability: CapabilityHandle,
        band: aios_contracts::CadenceBand,
    ) -> Result<Signal, RingError> {
        self.kernel.ipc_recv_band(caller, capability, band)
    }

    fn alloc_stream(&mut self, caller: Self::Caller) -> Option<SignalHandle> {
        self.kernel.alloc_stream(caller)
    }

    fn grant_stream_read(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        self.kernel.grant_stream_read(caller, handle, receiver)
    }

    fn stream_write(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        self.kernel.stream_write(caller, handle, data)
    }

    fn stream_with_mut<R>(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
        f: impl FnOnce(&mut [u8; aios_contracts::STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        self.kernel.stream_with_mut(caller, handle, f)
    }

    fn stream_read(
        &self,
        caller: Self::Caller,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
        self.kernel.stream_read(caller, handle)
    }

    fn release_stream(
        &mut self,
        caller: Self::Caller,
        handle: SignalHandle,
    ) -> Result<(), StreamError> {
        self.kernel.release_stream(caller, handle)
    }

    fn capability_slots_in_use(&self) -> usize {
        self.kernel.capability_slots_in_use()
    }

    fn stream_slots_in_use(&self) -> usize {
        self.kernel.stream_slots_in_use()
    }

    fn holder_slots_in_use(&self) -> usize {
        self.kernel.holder_slots_in_use()
    }

    fn is_admitted(&self, entity: EntityId) -> bool {
        self.kernel.is_admitted(entity)
    }

    fn pending_len(&self, entity: EntityId) -> usize {
        self.kernel.pending_len(entity)
    }
}
