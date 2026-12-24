//! Opt-in 3.6 transport fixtures. No hardware or persistent storage is accessed.

use aios_contracts::device::{
    Backend, DeviceError, DeviceKind, DeviceOp, DevicePortV1, DeviceReceipt, DeviceRequest,
    EndpointRef,
};
use aios_contracts::{CapabilityHandle, EntityId, Rights};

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

    fn authorize<K: VitalKernel>(
        &self,
        kernel: &K,
        caller: K::Caller,
        capability: CapabilityHandle,
    ) -> Result<(), DriverError> {
        if K::caller_entity(caller) != self.owner
            || capability.slot != self.capability.slot
            || capability.generation != self.capability.generation
            || !kernel.check_capability(caller, capability, Rights::SEND)
        {
            return Err(DriverError::Denied);
        }
        Ok(())
    }

    /// Writes serial bytes through a live kernel capability.
    pub fn serial_write<K: VitalKernel>(
        &mut self,
        kernel: &K,
        caller: K::Caller,
        capability: CapabilityHandle,
        data: &[u8],
    ) -> Result<(), DriverError> {
        self.authorize(kernel, caller, capability)?;
        self.driver.serial_write(data)
    }

    /// Submits a simulated VirtIO descriptor through a live kernel capability.
    pub fn virtio_submit<K: VitalKernel>(
        &mut self,
        kernel: &K,
        caller: K::Caller,
        capability: CapabilityHandle,
        data: &[u8],
    ) -> Result<(), DriverError> {
        self.authorize(kernel, caller, capability)?;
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

impl DevicePortV1 for IsolatedDriver {
    fn endpoint(&self) -> EndpointRef {
        EndpointRef {
            id: self.kind.entity(),
            kind: match self.kind {
                DriverKind::Serial => DeviceKind::Serial,
                DriverKind::Block => DeviceKind::Block,
                DriverKind::Clock => DeviceKind::Clock,
                DriverKind::Entropy => DeviceKind::Entropy,
                DriverKind::Virtio => DeviceKind::Virtio,
            },
            generation: 1,
            backend: Backend::Simulation,
        }
    }

    fn submit(
        &mut self,
        request: &DeviceRequest,
        data: &mut [u8],
        now: u64,
    ) -> Result<DeviceReceipt, DeviceError> {
        request.validate(self.endpoint(), data.len(), now)?;
        self.ensure_live().map_err(|_| DeviceError::Unavailable)?;
        let window = &mut data[..request.len];
        let n = match request.operation {
            DeviceOp::Write => {
                match self.kind {
                    DriverKind::Serial => self.serial_write(window),
                    DriverKind::Block => self.block_write(window),
                    DriverKind::Virtio => self.virtio_submit(window),
                    _ => return Err(DeviceError::Denied),
                }
                .map_err(|_| DeviceError::Invalid)?;
                window.len()
            }
            DeviceOp::Read => {
                let word;
                let src = match self.kind {
                    DriverKind::Serial => self.serial_read(),
                    DriverKind::Block => self.block_read(),
                    DriverKind::Virtio => self.virtio_complete(),
                    DriverKind::Clock | DriverKind::Entropy => {
                        if window.len() != 8 {
                            return Err(DeviceError::Invalid);
                        }
                        word = if self.kind == DriverKind::Clock {
                            self.clock_ticks()
                        } else {
                            self.entropy_word()
                        }
                        .map_err(|_| DeviceError::Unavailable)?
                        .to_le_bytes();
                        Ok(word.as_slice())
                    }
                }
                .map_err(|_| DeviceError::Unavailable)?;
                let n = src.len().min(window.len());
                window[..n].copy_from_slice(&src[..n]);
                n
            }
        };
        request.receipt(n, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_contracts::device::submit_authorized;

    #[test]
    fn isolated_simulation_uses_the_same_bounded_read_and_write_contract() {
        let mut uart = IsolatedDriver::new(DriverKind::Serial);
        let read = DeviceRequest {
            endpoint: uart.endpoint(),
            subject: EntityId::SAMPLE,
            subject_generation: 1,
            intent_id: 1,
            request_id: 1,
            attempt: 1,
            operation: DeviceOp::Read,
            len: 4,
            cost: 1,
            deadline: 2,
        };
        let mut data = [0xf1; 8];
        assert_eq!(
            submit_authorized(&mut uart, &read, &mut data, 1, &[])
                .unwrap()
                .bytes,
            0
        );
        assert_eq!(data, [0xf1; 8]);
        let write = DeviceRequest {
            operation: DeviceOp::Write,
            request_id: 2,
            ..read
        };
        assert_eq!(
            submit_authorized(&mut uart, &write, &mut [97, 98, 99, 100], 1, b"abcd")
                .unwrap()
                .bytes,
            4
        );
        let partial = DeviceRequest {
            len: 3,
            request_id: 3,
            ..read
        };
        assert_eq!(
            submit_authorized(&mut uart, &partial, &mut data, 1, &[])
                .unwrap()
                .bytes,
            3
        );
        assert_eq!(&data[..3], b"abc");
        assert_eq!(&data[3..], &[0xf1; 5]);
        uart.quarantine();
        assert_eq!(
            submit_authorized(&mut uart, &read, &mut data, 1, &[]),
            Err(DeviceError::Unavailable)
        );
    }
}
