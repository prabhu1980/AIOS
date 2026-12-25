//! Prāṇamaya P0. Bounded serial transport over an explicitly scoped register
//! adapter. No page allocator, IRQ configuration, task or reset authority.
#![no_std]
#![forbid(unsafe_code)]

pub mod activity;
pub mod domain;

#[cfg(not(target_os = "uefi"))]
use aios_contracts::{
    device::{
        DeviceError, DeviceKind, DeviceOp, DevicePortV1, DeviceReceipt, DeviceRequest, EndpointRef,
    },
    EntityId,
};

/// Only the two polling operations of a single UART are exposed.
pub trait SerialRegisters {
    fn receive(&mut self) -> Option<u8>;
    fn transmit(&mut self, ascii: &str) -> bool;
}

// Host-only reference adapter. UEFI requires the independently installed page.
#[cfg(not(target_os = "uefi"))]
pub struct Serial<R> {
    endpoint: EndpointRef,
    client: EntityId,
    generation: u64,
    registers: R,
    last_request: u64,
}
#[cfg(not(target_os = "uefi"))]
impl<R: SerialRegisters> Serial<R> {
    pub fn attach(
        endpoint: EndpointRef,
        client: EntityId,
        generation: u64,
        registers: R,
    ) -> Result<Self, DeviceError> {
        if endpoint.kind != DeviceKind::Serial || endpoint.generation == 0 || generation == 0 {
            return Err(DeviceError::Invalid);
        }
        Ok(Self {
            endpoint,
            client,
            generation,
            registers,
            last_request: 0,
        })
    }
}

#[cfg(not(target_os = "uefi"))]
impl<R: SerialRegisters> DevicePortV1 for Serial<R> {
    fn endpoint(&self) -> EndpointRef {
        self.endpoint
    }
    fn submit(
        &mut self,
        req: &DeviceRequest,
        data: &mut [u8],
        now: u64,
    ) -> Result<DeviceReceipt, DeviceError> {
        req.validate(self.endpoint, data.len(), now)?;
        if data.len() != req.len
            || req.subject != self.client
            || req.subject_generation != self.generation
            || req.attempt != 1
            || req.cost as usize != req.len
            || req.request_id <= self.last_request
            || req.intent_id != now
            || req.deadline != now.checked_add(1).ok_or(DeviceError::Expired)?
        {
            return Err(DeviceError::Denied);
        }
        // Consume before touching the hardware. A partially accepted write must
        // not be automatically submitted again after a transmitter timeout.
        self.last_request = req.request_id;
        let bytes = match req.operation {
            DeviceOp::Read => {
                let mut read = 0;
                for cell in data {
                    let Some(byte) = self.registers.receive() else {
                        break;
                    };
                    *cell = byte;
                    read += 1;
                    if matches!(byte, b'!' | b'\n' | b'\r') {
                        break;
                    }
                }
                read
            }
            DeviceOp::Write => {
                let text = core::str::from_utf8(data).map_err(|_| DeviceError::Invalid)?;
                if !text.is_ascii() || !self.registers.transmit(text) {
                    return Err(DeviceError::Fault);
                }
                data.len()
            }
        };
        req.receipt(bytes, now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_contracts::device::{submit_authorized, Backend};
    struct Stub {
        bytes: &'static [u8],
        writes: usize,
    }
    impl SerialRegisters for Stub {
        fn receive(&mut self) -> Option<u8> {
            let (byte, rest) = self.bytes.split_first()?;
            self.bytes = rest;
            Some(*byte)
        }
        fn transmit(&mut self, _: &str) -> bool {
            self.writes += 1;
            false
        }
    }
    fn fixture() -> (Serial<Stub>, DeviceRequest) {
        let ep = EndpointRef {
            id: EntityId(5),
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Simulation,
        };
        let client = EntityId(800);
        (
            Serial::attach(
                ep,
                client,
                1,
                Stub {
                    bytes: b"a!R\n",
                    writes: 0,
                },
            )
            .unwrap(),
            DeviceRequest {
                endpoint: ep,
                subject: client,
                subject_generation: 1,
                intent_id: 7,
                request_id: 1,
                attempt: 1,
                operation: DeviceOp::Read,
                len: 4,
                cost: 4,
                deadline: 8,
            },
        )
    }
    #[test]
    fn stop_ends_batch_immediately_and_suffix_remains_available() {
        let (mut port, mut r) = fixture();
        let mut buf = [33; 8];
        let n = submit_authorized(&mut port, &r, &mut buf, 7, &[])
            .unwrap()
            .bytes;
        assert_eq!(&buf[..n], b"a!");
        assert_eq!(&buf[n..], &[33; 6]);
        assert_eq!(
            submit_authorized(&mut port, &r, &mut buf, 7, &[]),
            Err(DeviceError::Denied)
        );
        r.request_id += 1;
        assert_eq!(
            submit_authorized(&mut port, &r, &mut buf, 7, &[])
                .unwrap()
                .bytes,
            2
        );
        assert_eq!(&buf[..2], b"R\n");
        r.request_id += 1;
        assert_eq!(
            submit_authorized(&mut port, &r, &mut buf, 7, &[])
                .unwrap()
                .bytes,
            0
        );
    }

    #[test]
    fn stale_or_wrong_scope_never_reaches_hardware_and_partial_tx_cannot_replay() {
        let (mut port, mut r) = fixture();
        r.operation = DeviceOp::Write;
        let mut data = *b"TEST";
        for bad in [
            DeviceRequest {
                subject: EntityId(9),
                ..r
            },
            DeviceRequest { attempt: 2, ..r },
            DeviceRequest {
                subject_generation: 2,
                ..r
            },
            DeviceRequest { cost: 5, ..r },
            DeviceRequest {
                endpoint: EndpointRef {
                    generation: 2,
                    ..r.endpoint
                },
                ..r
            },
        ] {
            assert!(submit_authorized(&mut port, &bad, &mut data, 7, b"TEST").is_err());
        }
        assert!(submit_authorized(&mut port, &r, &mut data, 8, b"TEST").is_err());
        assert_eq!(port.registers.writes, 0);
        assert_eq!(
            submit_authorized(&mut port, &r, &mut data, 7, b"TEST"),
            Err(DeviceError::Fault)
        );
        assert_eq!(
            submit_authorized(&mut port, &r, &mut data, 7, b"TEST"),
            Err(DeviceError::Denied)
        );
        assert_eq!(port.registers.writes, 1);
    }
}
