//! Vyāna: isolated driver/transport interfaces and StreamBuffer circulation.

use aios_contracts::{EntityId, SignalHandle};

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
    /// VirtIO-class queue transport.
    Virtio,
}

impl DriverKind {
    /// Entity identity reserved for this driver.
    pub const fn entity(self) -> EntityId {
        match self {
            Self::Serial => EntityId::SERIAL,
            Self::Block => EntityId::BLOCK,
            Self::Clock => EntityId::CLOCK,
            Self::Entropy => EntityId::ENTROPY,
            Self::Virtio => EntityId::VIRTIO,
        }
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

/// Capability-scoped isolated driver. No driver code runs inside L1.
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
    /// Healthy driver of `kind`.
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

    /// Writes serial bytes.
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

    /// Posts bytes onto the VirtIO-class queue.
    pub fn virtio_submit(&mut self, data: &[u8]) -> Result<(), DriverError> {
        self.ensure_live()?;
        if self.kind != DriverKind::Virtio || data.len() > self.virtio.len() {
            return Err(DriverError::Denied);
        }
        self.virtio[..data.len()].copy_from_slice(data);
        self.virtio_len = data.len();
        Ok(())
    }

    /// Completes the VirtIO-class queue.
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
/// The producer writes, grants the consumer a read handle, and the consumer
/// reads under its own authority. An unrelated entity cannot read the buffer.
pub fn circulate<K: VitalKernel>(
    kernel: &mut K,
    producer: aios_kernel::CallerContext,
    consumer: aios_kernel::CallerContext,
    unrelated: aios_kernel::CallerContext,
    payload: &[u8],
) -> Result<(), CirculateError> {
    let owned = kernel.alloc_stream(producer).ok_or(CirculateError::Alloc)?;
    kernel
        .stream_write(producer, owned, payload)
        .map_err(|_| CirculateError::Write)?;
    let granted = kernel
        .grant_stream_read(producer, owned, consumer.entity())
        .ok_or(CirculateError::Grant)?;
    let view = kernel
        .stream_read(consumer, granted)
        .map_err(|_| CirculateError::Read)?;
    if view != payload {
        return Err(CirculateError::Mismatch);
    }
    if kernel.stream_read(unrelated, granted).is_ok() {
        return Err(CirculateError::Isolation);
    }
    if kernel.stream_read(consumer, owned).is_ok() {
        return Err(CirculateError::Isolation);
    }
    kernel
        .release_stream(producer, owned)
        .map_err(|_| CirculateError::Release)?;
    let _ = granted;
    let _: SignalHandle = owned;
    Ok(())
}

/// Circulation failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CirculateError {
    /// Stream allocation failed.
    Alloc,
    /// Write failed.
    Write,
    /// Grant failed.
    Grant,
    /// Authorized read failed.
    Read,
    /// Payload mismatch.
    Mismatch,
    /// Isolation check failed.
    Isolation,
    /// Release failed.
    Release,
}

#[cfg(test)]
mod tests {
    use super::{circulate, DriverHealth, DriverKind, IsolatedDriver};
    use aios_contracts::EntityId;
    use aios_kernel::Kernel;

    #[test]
    fn drivers_are_kind_scoped_and_quarantine_stops_io() {
        let mut serial = IsolatedDriver::new(DriverKind::Serial);
        serial.serial_write(b"vyana").unwrap();
        assert_eq!(serial.serial_read().unwrap(), b"vyana");
        assert!(serial.block_write(b"nope").is_err());
        serial.quarantine();
        assert_eq!(serial.health(), DriverHealth::Quarantined);
        assert!(serial.serial_write(b"again").is_err());

        let mut block = IsolatedDriver::new(DriverKind::Block);
        block.block_write(b"sector").unwrap();
        assert_eq!(&block.block_read().unwrap()[..6], b"sector");

        let mut clock = IsolatedDriver::new(DriverKind::Clock);
        assert_eq!(clock.clock_ticks().unwrap(), 1);
        assert_eq!(clock.clock_ticks().unwrap(), 2);

        let mut entropy = IsolatedDriver::new(DriverKind::Entropy);
        let first = entropy.entropy_word().unwrap();
        let second = entropy.entropy_word().unwrap();
        assert_ne!(first, second);

        let mut virtio = IsolatedDriver::new(DriverKind::Virtio);
        virtio.virtio_submit(b"desc").unwrap();
        assert_eq!(virtio.virtio_complete().unwrap(), b"desc");
    }

    #[test]
    fn stream_circulation_is_capability_isolated() {
        let mut kernel = Kernel::new();
        let (producer, _) = kernel.admit(EntityId::VIRTIO).unwrap();
        let (consumer, _) = kernel.admit(EntityId::CORE).unwrap();
        let (unrelated, _) = kernel.admit(EntityId::AUDIT).unwrap();
        circulate(
            &mut kernel,
            producer,
            consumer,
            unrelated,
            b"circulate-bytes",
        )
        .unwrap();
        assert_eq!(kernel.stream_slots_in_use(), 0);
    }
}
