//! Trusted runtime adapter from Prāṇamaya to the concrete Ānandamaya kernel.

use aios_contracts::{
    CallerContext, CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle,
    StreamError, VitalityAuthority,
};
use aios_kernel::Kernel;
use aios_pranamaya::VitalKernel;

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
    fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
        self.kernel.mint_vitality()
    }

    fn admit(
        &mut self,
        authority: VitalityAuthority,
        entity: EntityId,
    ) -> Option<(CallerContext, CapabilityHandle)> {
        self.kernel.admit(authority, entity)
    }

    fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool {
        self.kernel.revoke_entity(authority, entity)
    }

    fn ipc_send(&mut self, caller: CallerContext, message: IpcMessage) -> Result<u64, RingError> {
        self.kernel.ipc_send(caller, message)
    }

    fn ipc_recv(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        self.kernel.ipc_recv(caller, capability)
    }

    fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
        self.kernel.alloc_stream(caller)
    }

    fn grant_stream_read(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        self.kernel.grant_stream_read(caller, handle, receiver)
    }

    fn stream_write(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        self.kernel.stream_write(caller, handle, data)
    }

    fn stream_read(
        &self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
        self.kernel.stream_read(caller, handle)
    }

    fn release_stream(
        &mut self,
        caller: CallerContext,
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
