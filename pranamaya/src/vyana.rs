//! Vyāna / Nāḍī: isolated transports and leak-proof StreamBuffer circulation.

use aios_contracts::{
    CallerContext, CapabilityHandle, EntityId, Rights, SignalHandle, StreamError, STREAM_CAPACITY,
};

use crate::ids;
use crate::kernel_api::VitalKernel;

/// Isolated transport class. Drivers live outside L1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverKind {
    /// Serial console transport.
    Serial,
    /// Block device transport.
    Block,
    /// Monotonic clock.
    Clock,
    /// Deterministic entropy source.
    Entropy,
    /// Simulated VirtIO-class queue transport.
    Virtio,
}

impl DriverKind {
    /// Entity identity reserved for this driver.
    pub const fn entity(self) -> EntityId {
        match self {
            Self::Serial => ids::SERIAL,
            Self::Block => ids::BLOCK,
            Self::Clock => ids::CLOCK,
            Self::Entropy => ids::ENTROPY,
            Self::Virtio => ids::VIRTIO,
        }
    }
}

/// Physical VirtIO MMIO seam. Cycle 2 records the window; it does not touch MMIO.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtioMmioSeam {
    base: usize,
}

impl VirtioMmioSeam {
    /// Records a physical MMIO window without mapping it.
    pub const fn new(base: usize) -> Self {
        Self { base }
    }

    /// Documented MMIO base. No volatile access occurs here.
    pub const fn base(self) -> usize {
        self.base
    }
}

/// Driver health.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverHealth {
    /// Serving.
    Healthy,
    /// Isolated after a fault.
    Quarantined,
}

/// Capability-scoped transport port. Simulated backends sit behind this gate.
pub struct TransportPort {
    driver: IsolatedDriver,
    owner: EntityId,
    capability: CapabilityHandle,
}

impl TransportPort {
    /// Binds a simulated driver to an owner capability.
    pub const fn bind(
        driver: IsolatedDriver,
        owner: EntityId,
        capability: CapabilityHandle,
    ) -> Self {
        Self {
            driver,
            owner,
            capability,
        }
    }

    fn authorize(
        &self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<(), DriverError> {
        if caller.entity() != self.owner
            || capability.slot != self.capability.slot
            || capability.generation != self.capability.generation
            || !capability.allows(Rights::WRITE)
        {
            return Err(DriverError::Denied);
        }
        Ok(())
    }

    /// Writes serial bytes through a checked capability.
    pub fn serial_write(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
        data: &[u8],
    ) -> Result<(), DriverError> {
        self.authorize(caller, capability)?;
        self.driver.serial_write(data)
    }

    /// Submits a simulated VirtIO descriptor through a checked capability.
    pub fn virtio_submit(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
        data: &[u8],
    ) -> Result<(), DriverError> {
        self.authorize(caller, capability)?;
        self.driver.virtio_submit(data)
    }

    /// Isolates the bound driver.
    pub fn quarantine(&mut self) {
        self.driver.quarantine();
    }

    /// Inner simulated driver.
    pub fn driver(&self) -> &IsolatedDriver {
        &self.driver
    }

    /// Mutable simulated driver after the port has been authorized by the engine.
    pub fn driver_mut(&mut self) -> &mut IsolatedDriver {
        &mut self.driver
    }
}

/// Simulated isolated driver backend. No MMIO.
pub struct IsolatedDriver {
    kind: DriverKind,
    health: DriverHealth,
    serial: [u8; 64],
    serial_len: usize,
    block: [u8; 64],
    ticks: u64,
    entropy: u64,
    virtio: [u8; 64],
    virtio_len: usize,
}

impl IsolatedDriver {
    /// Healthy simulated driver of `kind`.
    pub const fn new(kind: DriverKind) -> Self {
        Self {
            kind,
            health: DriverHealth::Healthy,
            serial: [0; 64],
            serial_len: 0,
            block: [0; 64],
            ticks: 1,
            entropy: 0x9E37_79B9_7F4A_7C15,
            virtio: [0; 64],
            virtio_len: 0,
        }
    }

    /// Driver class.
    pub const fn kind(&self) -> DriverKind {
        self.kind
    }

    /// Current health.
    pub const fn health(&self) -> DriverHealth {
        self.health
    }

    /// Isolates the driver. Further I/O is refused.
    pub fn quarantine(&mut self) {
        self.health = DriverHealth::Quarantined;
        self.serial_len = 0;
        self.virtio_len = 0;
    }

    fn ensure_live(&self) -> Result<(), DriverError> {
        if self.health == DriverHealth::Quarantined {
            Err(DriverError::Quarantined)
        } else {
            Ok(())
        }
    }

    /// Writes serial bytes on the simulated backend.
    pub fn serial_write(&mut self, data: &[u8]) -> Result<(), DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Serial || data.len() > self.serial.len() {
            return Err(DriverError::Denied);
        }
        self.serial[..data.len()].copy_from_slice(data);
        self.serial_len = data.len();
        Ok(())
    }

    /// Reads serial bytes.
    pub fn serial_read(&self) -> Result<&[u8], DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Serial {
            return Err(DriverError::Denied);
        }
        Ok(&self.serial[..self.serial_len])
    }

    /// Writes a block payload.
    pub fn block_write(&mut self, data: &[u8]) -> Result<(), DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Block || data.len() > self.block.len() {
            return Err(DriverError::Denied);
        }
        self.block = [0; 64];
        self.block[..data.len()].copy_from_slice(data);
        Ok(())
    }

    /// Reads the block payload.
    pub fn block_read(&self) -> Result<&[u8], DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Block {
            return Err(DriverError::Denied);
        }
        Ok(&self.block)
    }

    /// Advances and returns the clock.
    pub fn clock_ticks(&mut self) -> Result<u64, DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Clock {
            return Err(DriverError::Denied);
        }
        let now = self.ticks;
        self.ticks = self.ticks.saturating_add(1);
        Ok(now)
    }

    /// Deterministic entropy word.
    pub fn entropy_word(&mut self) -> Result<u64, DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Entropy {
            return Err(DriverError::Denied);
        }
        let mut x = self.entropy;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.entropy = x;
        Ok(x)
    }

    /// Posts bytes onto the simulated VirtIO-class queue.
    pub fn virtio_submit(&mut self, data: &[u8]) -> Result<(), DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Virtio || data.len() > self.virtio.len() {
            return Err(DriverError::Denied);
        }
        self.virtio[..data.len()].copy_from_slice(data);
        self.virtio_len = data.len();
        Ok(())
    }

    /// Completes the simulated VirtIO-class queue.
    pub fn virtio_complete(&self) -> Result<&[u8], DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Virtio {
            return Err(DriverError::Denied);
        }
        Ok(&self.virtio[..self.virtio_len])
    }
}

/// Driver operation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriverError {
    /// Caller lacks the driver capability.
    Denied,
    /// Driver is quarantined.
    Quarantined,
}

/// Circulates bytes from `producer` to `consumer` through a shared stream.
///
/// Every path after allocation releases the stream. Cleanup errors are preserved.
pub fn circulate<K: VitalKernel>(
    kernel: &mut K,
    producer: CallerContext,
    consumer: CallerContext,
    unrelated: CallerContext,
    payload: &[u8],
) -> Result<(), CirculateError> {
    let owned = kernel.alloc_stream(producer).ok_or(CirculateError::Alloc)?;
    let outcome = circulate_body(kernel, producer, consumer, unrelated, owned, payload);
    match (outcome, kernel.release_stream(producer, owned)) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(cause), Ok(())) => Err(cause),
        (Ok(()), Err(cleanup)) => Err(CirculateError::Release(cleanup)),
        (Err(cause), Err(cleanup)) => Err(CirculateError::Cleanup {
            cause: cause_code(cause),
            cleanup,
        }),
    }
}

fn circulate_body<K: VitalKernel>(
    kernel: &mut K,
    producer: CallerContext,
    consumer: CallerContext,
    unrelated: CallerContext,
    owned: SignalHandle,
    payload: &[u8],
) -> Result<(), CirculateError> {
    if payload.len() > STREAM_CAPACITY {
        return Err(CirculateError::Write(StreamError::OutOfRange));
    }
    kernel
        .stream_write(producer, owned, payload)
        .map_err(CirculateError::Write)?;
    let granted = kernel
        .grant_stream_read(producer, owned, consumer.entity())
        .ok_or(CirculateError::Grant)?;
    let view = kernel
        .stream_read(consumer, granted)
        .map_err(CirculateError::Read)?;
    if view != payload {
        return Err(CirculateError::Mismatch);
    }
    if kernel.stream_read(unrelated, granted).is_ok() {
        return Err(CirculateError::Isolation);
    }
    if kernel.stream_read(consumer, owned).is_ok() {
        return Err(CirculateError::Isolation);
    }
    Ok(())
}

fn cause_code(error: CirculateError) -> u8 {
    match error {
        CirculateError::Alloc => 1,
        CirculateError::Write(_) => 2,
        CirculateError::Grant => 3,
        CirculateError::Read(_) => 4,
        CirculateError::Mismatch => 5,
        CirculateError::Isolation => 6,
        CirculateError::Release(_) => 7,
        CirculateError::Cleanup { cause, .. } => cause,
    }
}

/// Circulation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CirculateError {
    /// Stream allocation failed.
    Alloc,
    /// Write failed.
    Write(StreamError),
    /// Grant failed.
    Grant,
    /// Authorized read failed.
    Read(StreamError),
    /// Payload mismatch.
    Mismatch,
    /// Isolation check failed.
    Isolation,
    /// Release failed after a successful body.
    Release(StreamError),
    /// Body failed and cleanup also failed.
    Cleanup {
        /// Body failure code.
        cause: u8,
        /// Cleanup error.
        cleanup: StreamError,
    },
}

#[cfg(test)]
mod tests {
    use super::{circulate, DriverKind, IsolatedDriver, TransportPort, VirtioMmioSeam};
    use crate::ids;
    use crate::kernel_api::VitalKernel;
    use aios_contracts::{CallerContext, CapabilityHandle, EntityId, Rights, STREAM_CAPACITY};
    use aios_kernel::Kernel;

    struct KernelL1<'a> {
        kernel: &'a mut Kernel,
        authority: aios_contracts::VitalityAuthority,
    }

    impl VitalKernel for KernelL1<'_> {
        fn mint_vitality(&mut self) -> Option<aios_contracts::VitalityAuthority> {
            self.kernel.mint_vitality()
        }
        fn admit(
            &mut self,
            authority: aios_contracts::VitalityAuthority,
            entity: EntityId,
        ) -> Option<(CallerContext, CapabilityHandle)> {
            self.kernel.admit(authority, entity)
        }
        fn revoke_entity(
            &mut self,
            authority: aios_contracts::VitalityAuthority,
            entity: EntityId,
        ) -> bool {
            self.kernel.revoke_entity(authority, entity)
        }
        fn ipc_send(
            &mut self,
            caller: CallerContext,
            message: aios_contracts::IpcMessage,
        ) -> Result<u64, aios_contracts::RingError> {
            self.kernel.ipc_send(caller, message)
        }
        fn ipc_recv(
            &mut self,
            caller: CallerContext,
            capability: CapabilityHandle,
        ) -> Result<aios_contracts::Signal, aios_contracts::RingError> {
            self.kernel.ipc_recv(caller, capability)
        }
        fn alloc_stream(&mut self, caller: CallerContext) -> Option<aios_contracts::SignalHandle> {
            self.kernel.alloc_stream(caller)
        }
        fn grant_stream_read(
            &mut self,
            caller: CallerContext,
            handle: aios_contracts::SignalHandle,
            receiver: EntityId,
        ) -> Option<aios_contracts::SignalHandle> {
            self.kernel.grant_stream_read(caller, handle, receiver)
        }
        fn stream_write(
            &mut self,
            caller: CallerContext,
            handle: aios_contracts::SignalHandle,
            data: &[u8],
        ) -> Result<(), aios_contracts::StreamError> {
            self.kernel.stream_write(caller, handle, data)
        }
        fn stream_read(
            &self,
            caller: CallerContext,
            handle: aios_contracts::SignalHandle,
        ) -> Result<&[u8], aios_contracts::StreamError> {
            self.kernel.stream_read(caller, handle)
        }
        fn release_stream(
            &mut self,
            caller: CallerContext,
            handle: aios_contracts::SignalHandle,
        ) -> Result<(), aios_contracts::StreamError> {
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

    fn armed() -> (Kernel, aios_contracts::VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    #[test]
    fn transport_ports_enforce_capability_and_kind() {
        let mut serial = IsolatedDriver::new(DriverKind::Serial);
        serial.serial_write(b"vyana").unwrap();
        assert_eq!(serial.serial_read().unwrap(), b"vyana");
        assert!(serial.block_write(b"nope").is_err());

        let owner = CallerContext::kernel_mint(ids::SERIAL, 1);
        let cap = CapabilityHandle::new(1, 1, Rights::WRITE.union(Rights::SEND));
        let mut port =
            TransportPort::bind(IsolatedDriver::new(DriverKind::Serial), ids::SERIAL, cap);
        port.serial_write(owner, cap, b"ok").unwrap();
        let stranger = CallerContext::kernel_mint(ids::BLOCK, 2);
        assert!(port.serial_write(stranger, cap, b"no").is_err());
        port.quarantine();
        assert!(port.serial_write(owner, cap, b"late").is_err());

        let seam = VirtioMmioSeam::new(0x0a00_0000);
        assert_eq!(seam.base(), 0x0a00_0000);
    }

    #[test]
    fn stream_circulation_is_capability_isolated() {
        let (mut kernel, authority) = armed();
        let (producer, _) = kernel.admit(authority, ids::VIRTIO).unwrap();
        let (consumer, _) = kernel.admit(authority, EntityId::CORE).unwrap();
        let (unrelated, _) = kernel.admit(authority, EntityId::AUDIT).unwrap();
        let mut l1 = KernelL1 {
            kernel: &mut kernel,
            authority,
        };
        circulate(&mut l1, producer, consumer, unrelated, b"circulate-bytes").unwrap();
        assert_eq!(l1.stream_slots_in_use(), 0);
        let _ = l1.authority;
    }

    #[test]
    fn oversized_writes_never_leak_stream_slots() {
        let (mut kernel, authority) = armed();
        let (producer, _) = kernel.admit(authority, ids::VIRTIO).unwrap();
        let (consumer, _) = kernel.admit(authority, EntityId::CORE).unwrap();
        let (unrelated, _) = kernel.admit(authority, EntityId::AUDIT).unwrap();
        let mut l1 = KernelL1 {
            kernel: &mut kernel,
            authority,
        };
        let huge = [7u8; STREAM_CAPACITY + 1];
        for _ in 0..128 {
            assert!(circulate(&mut l1, producer, consumer, unrelated, &huge).is_err());
            assert_eq!(l1.stream_slots_in_use(), 0);
            assert_eq!(l1.capability_slots_in_use(), 3);
        }
    }
}
