//! Version 1 of the in-process device boundary. This is not a wire ABI.
//! Runtime owns the registry. A port has no global kernel or lifecycle handle.

use crate::EntityId;

/// Maximum transfer size for a single bounded V1 grant.
pub const MAX_GRANT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceKind {
    Serial,
    Block,
    Clock,
    Entropy,
    Virtio,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Simulation,
    Emulated,
    Physical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EndpointRef {
    pub id: EntityId,
    pub generation: u64,
    pub kind: DeviceKind,
    pub backend: Backend,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceOp {
    Read,
    Write,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceError {
    Unavailable,
    Stale,
    Invalid,
    Expired,
    Busy,
    Denied,
    Fault,
}

/// Exact grant metadata. The caller supplies the bounded transfer window separately.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRequest {
    pub endpoint: EndpointRef,
    pub subject: EntityId,
    pub subject_generation: u64,
    pub intent_id: u64,
    pub request_id: u64,
    pub attempt: u32,
    pub operation: DeviceOp,
    pub len: usize,
    pub cost: u32,
    /// Exclusive deadline in the same monotonic tick domain as the supervisor.
    pub deadline: u64,
}

/// Synchronous completion. A receipt records a transfer, never a claim of durability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceReceipt {
    pub endpoint: EndpointRef,
    pub request_id: u64,
    pub attempt: u32,
    pub bytes: usize,
    pub completed_at: u64,
}

impl DeviceRequest {
    pub fn validate(
        &self,
        endpoint: EndpointRef,
        available: usize,
        now: u64,
    ) -> Result<(), DeviceError> {
        if self.endpoint != endpoint || endpoint.generation == 0 || self.subject_generation == 0 {
            return Err(DeviceError::Stale);
        }
        if now >= self.deadline {
            return Err(DeviceError::Expired);
        }
        if self.cost == 0
            || self.len == 0
            || self.len > MAX_GRANT
            || self.len > available
            || self.request_id == 0
            || self.attempt == 0
            || self.intent_id == 0
        {
            return Err(DeviceError::Invalid);
        }
        Ok(())
    }

    pub fn receipt(&self, bytes: usize, now: u64) -> Result<DeviceReceipt, DeviceError> {
        if bytes > self.len {
            return Err(DeviceError::Fault);
        }
        if now >= self.deadline {
            return Err(DeviceError::Expired);
        }
        Ok(DeviceReceipt {
            endpoint: self.endpoint,
            request_id: self.request_id,
            attempt: self.attempt,
            bytes,
            completed_at: now,
        })
    }
}

pub trait DevicePortV1 {
    fn endpoint(&self) -> EndpointRef;
    /// Read fills the granted prefix; write consumes it. Busy denotes no issue.
    fn submit(
        &mut self,
        request: &DeviceRequest,
        data: &mut [u8],
        now: u64,
    ) -> Result<DeviceReceipt, DeviceError>;
}

/// Compare writes with the exact, immutable bytes from the approved operation.
/// Runtime is responsible for checking and consuming the scoped grant once.
/// Reads have no input payload. A poll may complete with zero bytes.
pub fn submit_authorized<P: DevicePortV1 + ?Sized>(
    port: &mut P,
    request: &DeviceRequest,
    data: &mut [u8],
    now: u64,
    expected_write: &[u8],
) -> Result<DeviceReceipt, DeviceError> {
    request.validate(port.endpoint(), data.len(), now)?;
    match request.operation {
        DeviceOp::Write if data[..request.len] != *expected_write => {
            return Err(DeviceError::Denied)
        }
        DeviceOp::Read if !expected_write.is_empty() => return Err(DeviceError::Denied),
        _ => {}
    }
    submit_window(port, request, data, now)
}

/// Read or poll a checked window. Writes require the approved bytes.
pub fn submit_checked<P: DevicePortV1 + ?Sized>(
    port: &mut P,
    request: &DeviceRequest,
    data: &mut [u8],
    now: u64,
) -> Result<DeviceReceipt, DeviceError> {
    if request.operation != DeviceOp::Read {
        return Err(DeviceError::Denied);
    }
    submit_authorized(port, request, data, now, &[])
}

/// Give the backend only the authorized window and reject stale or mismatched completions.
/// An error after submission requires reconciliation before any non-idempotent retry.
fn submit_window<P: DevicePortV1 + ?Sized>(
    port: &mut P,
    request: &DeviceRequest,
    data: &mut [u8],
    now: u64,
) -> Result<DeviceReceipt, DeviceError> {
    let receipt = port.submit(request, &mut data[..request.len], now)?;
    if receipt.endpoint != port.endpoint()
        || receipt.completed_at < now
        || request.receipt(receipt.bytes, receipt.completed_at)? != receipt
    {
        return Err(DeviceError::Fault);
    }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Uart(EndpointRef, bool, usize);

    impl DevicePortV1 for Uart {
        fn endpoint(&self) -> EndpointRef {
            self.0
        }
        fn submit(
            &mut self,
            req: &DeviceRequest,
            data: &mut [u8],
            now: u64,
        ) -> Result<DeviceReceipt, DeviceError> {
            self.2 += 1;
            if req.operation == DeviceOp::Read {
                data.fill(0x64);
            }
            let mut receipt = req.receipt(data.len(), now)?;
            if self.1 {
                receipt.attempt += 1;
            }
            Ok(receipt)
        }
    }

    #[test]
    fn exact_window_and_attempt_are_enforced() {
        let endpoint = EndpointRef {
            id: EntityId(5),
            generation: 1,
            backend: Backend::Simulation,
            kind: DeviceKind::Serial,
        };
        let mut port = Uart(endpoint, false, 0);
        let request = DeviceRequest {
            endpoint,
            subject: EntityId::CORE,
            subject_generation: 1,
            intent_id: 1,
            request_id: 2,
            attempt: 1,
            operation: DeviceOp::Read,
            len: 2,
            cost: 1,
            deadline: 8,
        };
        let mut bytes = [0xea; 4];
        assert_eq!(
            submit_checked(&mut port, &request, &mut bytes, 7)
                .unwrap()
                .bytes,
            2
        );
        assert_eq!(bytes, [0x64, 0x64, 0xea, 0xea]);
        assert_eq!(request.receipt(0, 7).unwrap().bytes, 0);
        assert_eq!(
            DeviceRequest {
                len: MAX_GRANT + 1,
                ..request
            }
            .validate(endpoint, MAX_GRANT + 1, 7),
            Err(DeviceError::Invalid)
        );
        assert_eq!(
            DeviceRequest {
                len: MAX_GRANT,
                ..request
            }
            .validate(endpoint, MAX_GRANT, 7),
            Ok(())
        );
        assert_eq!(
            submit_authorized(&mut port, &request, &mut bytes, 7, &[1]),
            Err(DeviceError::Denied)
        );
        let write = DeviceRequest {
            operation: DeviceOp::Write,
            ..request
        };
        assert_eq!(
            submit_checked(&mut port, &write, &mut bytes, 7),
            Err(DeviceError::Denied)
        );
        for different in [&[0x64, 0x65][..], &[0x64], &[0x64, 0x64, 0xea]] {
            assert_eq!(
                submit_authorized(&mut port, &write, &mut bytes, 7, different),
                Err(DeviceError::Denied)
            );
        }
        assert_eq!(
            submit_authorized(&mut port, &write, &mut bytes, 7, &[0x64, 0x64])
                .unwrap()
                .bytes,
            2
        );
        assert_eq!(bytes, [0x64, 0x64, 0xea, 0xea]);
        assert_eq!(
            submit_checked(&mut port, &request, &mut bytes, 8),
            Err(DeviceError::Expired)
        );
        assert_eq!(
            submit_checked(&mut port, &request, &mut bytes[..1], 7),
            Err(DeviceError::Invalid)
        );
        port.0.generation += 1;
        assert_eq!(
            submit_checked(&mut port, &request, &mut bytes, 7),
            Err(DeviceError::Stale)
        );
        assert_eq!(port.2, 2);
        port.0 = endpoint;
        port.1 = true;
        assert_eq!(
            submit_checked(&mut port, &request, &mut bytes, 7),
            Err(DeviceError::Fault)
        );
        assert_eq!(request.receipt(3, 7), Err(DeviceError::Fault));
    }
}
