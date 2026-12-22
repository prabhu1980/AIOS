//! Adapter from the seed loop to the Ānandamaya kernel.

use aios_contracts::{
    CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle, StreamError,
};
use aios_kernel::{CallerContext, Kernel};

use crate::seed::SeedKernel;

impl SeedKernel for Kernel {
    fn admit(&mut self, entity: EntityId) -> Option<(CallerContext, CapabilityHandle)> {
        Kernel::admit(self, entity)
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

    fn persist_user_record(&mut self, data: &[u8]) -> bool {
        Kernel::persist_user_record(self, data)
    }

    fn user_record(&self) -> &[u8] {
        Kernel::user_record(self)
    }
}
