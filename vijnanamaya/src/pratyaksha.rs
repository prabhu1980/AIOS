//! Pratyakṣa / Nāḍī: isolated transports and leak-proof StreamBuffer circulation.

use aios_contracts::{SignalHandle, StreamError, STREAM_CAPACITY};

use crate::kernel_api::VitalKernel;

#[cfg(any(test, feature = "simulation"))]
pub mod simulation;
#[cfg(any(test, feature = "simulation"))]
pub use simulation::*;

/// Circulates bytes from `producer` to `consumer` through a shared stream.
///
/// Every path after allocation releases the stream. Cleanup errors are preserved.
pub fn circulate<K: VitalKernel>(
    kernel: &mut K,
    producer: K::Caller,
    consumer: K::Caller,
    unrelated: K::Caller,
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
    producer: K::Caller,
    consumer: K::Caller,
    unrelated: K::Caller,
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
        .grant_stream_read(producer, owned, K::caller_entity(consumer))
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
    use aios_contracts::{CapabilityHandle, EntityId, STREAM_CAPACITY};
    use aios_kernel::{Kernel, VitalityAuthority};

    fn armed() -> (Kernel, VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    #[test]
    fn transport_ports_enforce_capability_and_kind() {
        let mut serial = IsolatedDriver::new(DriverKind::Serial);
        serial.serial_write(b"pratyaksha").unwrap();
        assert_eq!(serial.serial_read().unwrap(), b"pratyaksha");
        assert!(serial.block_write(b"nope").is_err());

        let (mut kernel, authority) = armed();
        let (owner, cap) = kernel.admit(authority, ids::SERIAL).unwrap();
        let (stranger, _) = kernel.admit(authority, ids::BLOCK).unwrap();
        let mut port =
            TransportPort::bind(IsolatedDriver::new(DriverKind::Serial), ids::SERIAL, cap);
        port.serial_write(&kernel, owner, cap, b"ok").unwrap();
        assert!(port.serial_write(&kernel, stranger, cap, b"no").is_err());
        let forged = CapabilityHandle::new(cap.slot, cap.generation.wrapping_add(9), cap.rights);
        assert!(port
            .serial_write(&kernel, owner, forged, b"forged")
            .is_err());
        assert!(kernel.revoke_entity(authority, ids::SERIAL));
        assert!(port.serial_write(&kernel, owner, cap, b"revoked").is_err());

        let seam = VirtioMmioSeam::new(0x0a00_0000);
        assert_eq!(seam.base(), 0x0a00_0000);
    }

    #[test]
    fn stream_circulation_is_capability_isolated() {
        let (mut kernel, authority) = armed();
        let (producer, _) = kernel.admit(authority, ids::VIRTIO).unwrap();
        let (consumer, _) = kernel.admit(authority, EntityId::CORE).unwrap();
        let (unrelated, _) = kernel.admit(authority, EntityId::AUDIT).unwrap();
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

    #[test]
    fn oversized_writes_never_leak_stream_slots() {
        let (mut kernel, authority) = armed();
        let (producer, _) = kernel.admit(authority, ids::VIRTIO).unwrap();
        let (consumer, _) = kernel.admit(authority, EntityId::CORE).unwrap();
        let (unrelated, _) = kernel.admit(authority, EntityId::AUDIT).unwrap();
        let huge = [7u8; STREAM_CAPACITY + 1];
        for _ in 0..128 {
            assert!(circulate(&mut kernel, producer, consumer, unrelated, &huge).is_err());
            assert_eq!(kernel.stream_slots_in_use(), 0);
            assert_eq!(kernel.capability_slots_in_use(), 3);
        }
    }
}
