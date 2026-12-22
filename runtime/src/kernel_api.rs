//! Adapter from the seed loop to the Ānandamaya kernel.

use aios_contracts::{
    CapabilityHandle, EntityId, IpcMessage, RingError, Signal, SignalHandle, StreamError,
};
use aios_kernel::Kernel;

use crate::seed::SeedKernel;

impl SeedKernel for Kernel {
    fn grant_endpoint(&mut self, owner: EntityId) -> Option<CapabilityHandle> {
        Kernel::grant_endpoint(self, owner)
    }

    fn ipc_send(&mut self, message: IpcMessage) -> Result<u64, RingError> {
        Kernel::ipc_send(self, message)
    }

    fn ipc_recv(
        &mut self,
        holder: EntityId,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        Kernel::ipc_recv(self, holder, capability)
    }

    fn alloc_stream(&mut self, owner: EntityId) -> Option<SignalHandle> {
        Kernel::alloc_stream(self, owner)
    }

    fn stream_write(
        &mut self,
        holder: EntityId,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        Kernel::stream_write(self, holder, handle, data)
    }

    fn stream_read(&self, holder: EntityId, handle: SignalHandle) -> Result<&[u8], StreamError> {
        Kernel::stream_read(self, holder, handle)
    }

    fn persist_user_record(&mut self, data: &[u8]) -> bool {
        Kernel::persist_user_record(self, data)
    }

    fn user_record(&self) -> &[u8] {
        Kernel::user_record(self)
    }
}
