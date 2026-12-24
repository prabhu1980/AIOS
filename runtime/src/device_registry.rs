//! The trusted boot service owns the sole serial endpoint. Each poll uses
//! one bounded staging page. Only the byte slice reaches the L4 adapter.
use aios_contracts::device::{
    submit_authorized, Backend, DeviceError, DeviceKind, DeviceOp, DevicePortV1, EndpointRef,
};
use aios_kernel::{
    frames::{Direction, Settlement},
    CallerContext, Kernel, VitalityAuthority,
};
use aios_pranamaya::{Serial, SerialRegisters};
use aios_vijnanamaya::{
    console_grant::{ConsoleGrants, RX_MAX, TX_MAX},
    ids, BuddhiEngine,
};

type Supervisor = BuddhiEngine<CallerContext, VitalityAuthority>;

/// No raw addresses, IRQ line, reset register or lifecycle token are exposed
/// to the transport. The boot HAL owns exactly one polled serial endpoint.
struct Uart;
impl SerialRegisters for Uart {
    fn receive(&mut self) -> Option<u8> {
        aios_kernel::serial::try_read_byte()
    }
    fn transmit(&mut self, ascii: &str) -> bool {
        aios_kernel::serial::try_write(ascii)
    }
}

pub(crate) struct Registry<P> {
    port: P,
    live: CallerContext,
    grants: ConsoleGrants,
}

pub struct Console(Registry<Serial<Uart>>);

impl Console {
    pub(crate) fn start(b: &mut Supervisor, client: CallerContext) -> Result<Self, DeviceError> {
        let ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        let (_, cap) = b.caller(client.entity()).ok_or(DeviceError::Denied)?;
        let port = Serial::attach(ep, client.entity(), cap.generation, Uart)?;
        Ok(Self(Registry::bind(b, client, port)?))
    }

    pub(crate) fn read(
        &mut self,
        b: &Supervisor,
        k: &mut Kernel,
        now: u64,
        buf: &mut [u8; RX_MAX],
    ) -> Result<usize, DeviceError> {
        self.0.transfer(b, k, now, Some(buf), &[])
    }
    pub(crate) fn write(
        &mut self,
        b: &Supervisor,
        k: &mut Kernel,
        read_at: u64,
        sample: impl FnOnce() -> u64,
        text: &[u8],
    ) -> Result<u64, DeviceError> {
        if text.is_empty() {
            return Ok(read_at);
        }
        // Processing can consume several real IRQs. Authorize TX at issue.
        let now = sample();
        if now < read_at {
            return Err(DeviceError::Expired);
        }
        self.0.transfer(b, k, now, None, text)?;
        Ok(now)
    }
}

impl<P: DevicePortV1> Registry<P> {
    fn bind(b: &mut Supervisor, live: CallerContext, port: P) -> Result<Self, DeviceError> {
        let ep = port.endpoint();
        if ep.kind != DeviceKind::Serial
            || ep.backend != Backend::Emulated
            || b.caller(live.entity()).map(|v| v.0) != Some(live)
            || b.endpoint(DeviceKind::Serial).is_some()
        {
            return Err(DeviceError::Denied);
        }
        b.bind_endpoint(ep)?;
        let grants = ConsoleGrants::bind(b, live.entity())?;
        Ok(Self { port, live, grants })
    }

    fn transfer(
        &mut self,
        b: &Supervisor,
        k: &mut Kernel,
        now: u64,
        rx: Option<&mut [u8; RX_MAX]>,
        tx: &[u8],
    ) -> Result<usize, DeviceError> {
        let op = if rx.is_some() {
            DeviceOp::Read
        } else {
            DeviceOp::Write
        };
        let grant = self.grants.grant(b, op, now, tx)?;
        if !b.caller(self.live.entity()).is_some_and(|(caller, cap)| {
            caller == self.live
                && k.check_capability(
                    caller,
                    cap,
                    match op {
                        DeviceOp::Read => aios_contracts::Rights::RECV,
                        DeviceOp::Write => aios_contracts::Rights::SEND,
                    },
                )
        }) {
            return Err(DeviceError::Stale);
        }
        let (request, expected) = grant.consume(b, self.port.endpoint(), now)?;
        let page = k
            .frame_reserved(b.authority(), self.live)
            .map_err(|_| DeviceError::Busy)?;
        let result = (|| {
            let direction = if rx.is_some() {
                Direction::FromDevice
            } else {
                Direction::ToDevice
            };
            if rx.is_none() {
                k.frame_write(self.live, page)
                    .map_err(|_| DeviceError::Fault)?[..tx.len()]
                    .copy_from_slice(tx);
            }
            let ticket = k
                .pin(self.live, page, request.len, direction)
                .map_err(|_| DeviceError::Busy)?;
            let sent = match direction {
                Direction::FromDevice => k
                    .transfer_in(ticket)
                    .map_err(|_| DeviceError::Fault)
                    .and_then(|slice| {
                        submit_authorized(&mut self.port, &request, slice, now, expected)
                    }),
                Direction::ToDevice => {
                    // A device API takes mutable bytes. Copy the read-only mapped
                    // prefix so the adapter cannot alter a frame it may only read.
                    let mut scratch = [0; TX_MAX];
                    k.transfer_out(ticket)
                        .map_err(|_| DeviceError::Fault)
                        .and_then(|src| {
                            let data = &mut scratch[..src.len()];
                            data.copy_from_slice(src);
                            submit_authorized(&mut self.port, &request, data, now, expected)
                        })
                }
            };
            let status = k
                .settle(ticket, sent.as_ref().ok().map(|receipt| receipt.bytes))
                .map_err(|_| DeviceError::Fault)?;
            let receipt = sent?;
            if status != Settlement::Delivered(receipt.bytes) {
                return Err(DeviceError::Fault);
            }
            if let Some(buf) = rx {
                let bytes = k
                    .frame_read(self.live, page)
                    .map_err(|_| DeviceError::Fault)?;
                buf[..receipt.bytes].copy_from_slice(&bytes[..receipt.bytes]);
            }
            Ok(receipt.bytes)
        })();
        k.frame_release(self.live, page)
            .map_err(|_| DeviceError::Fault)?;
        result
    }
}

pub(crate) struct ResponseBuffer {
    data: [u8; TX_MAX],
    len: usize,
}
impl ResponseBuffer {
    pub fn new() -> Self {
        Self {
            data: [0; TX_MAX],
            len: 0,
        }
    }
    pub fn bytes(&self) -> &[u8] {
        &self.data[..self.len]
    }
}
impl core::fmt::Write for ResponseBuffer {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        if s.len() > self.data.len() - self.len {
            return Err(core::fmt::Error);
        }
        self.data[self.len..self.len + s.len()].copy_from_slice(s.as_bytes());
        self.len += s.len();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_contracts::EntityId;
    struct Echo(bool);
    impl SerialRegisters for Echo {
        fn receive(&mut self) -> Option<u8> {
            Some(b'!')
        }
        fn transmit(&mut self, _: &str) -> bool {
            self.0
        }
    }

    #[test]
    fn fresh_tx_after_preemption_uses_the_new_window_without_replaying_io() {
        let mut k = Kernel::new();
        let mut b = Supervisor::new(k.mint_vitality().unwrap());
        let (c, cap) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let mut console = Console::start(&mut b, c).unwrap();
        let mut rx = [0; RX_MAX];
        assert_eq!(console.read(&b, &mut k, 7, &mut rx), Ok(0));
        assert_eq!(console.write(&b, &mut k, 7, || 10, b"ok"), Ok(10));
        assert_eq!(
            console.write(&b, &mut k, 7, || 10, b"again"),
            Err(DeviceError::Busy)
        );
        assert_eq!(
            console.write(&b, &mut k, 7, || 6, b"old"),
            Err(DeviceError::Expired)
        );
        assert!(k.revoke_capability(c, cap));
        assert_eq!(
            console.write(&b, &mut k, 11, || 11, b"late"),
            Err(DeviceError::Stale)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn rebind_routes_only_the_new_client_to_the_replacement_serial_port() {
        let mut k = Kernel::new();
        let mut b = Supervisor::new(k.mint_vitality().unwrap());
        let client = EntityId(800);
        let (c, cap) = b.admit(&mut k, client, 1).unwrap();
        let mut first = Console::start(&mut b, c).unwrap();
        let ep = b.endpoint(DeviceKind::Serial).unwrap();
        assert!(k.revoke_entity(b.authority(), client));
        let (new, fresh) = b.admit(&mut k, client, 1).unwrap();
        assert_ne!(fresh.generation, cap.generation);
        assert_eq!(
            first.write(&b, &mut k, 1, || 1, b"old"),
            Err(DeviceError::Stale)
        );
        assert!(b.unbind_endpoint(ep));
        let new_ep = EndpointRef {
            generation: 2,
            ..ep
        };
        let p = Serial::attach(new_ep, client, fresh.generation, Echo(true)).unwrap();
        let mut registry = Registry::bind(&mut b, new, p).unwrap();
        let mut rx = [0; RX_MAX];
        assert_eq!(registry.transfer(&b, &mut k, 2, Some(&mut rx), &[]), Ok(1));
        assert_eq!(registry.transfer(&b, &mut k, 2, None, b"new"), Ok(3));
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn j5_uart_reserve_survives_ordinary_exhaustion_and_rejects_retired_client() {
        let mut k = Kernel::new();
        let mut b = Supervisor::new(k.mint_vitality().unwrap());
        let (c, _) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        let p = Serial::attach(ep, c.entity(), 1, Echo(true)).unwrap();
        let mut registry = Registry::bind(&mut b, c, p).unwrap();
        for _ in 0..aios_kernel::frames::ORDINARY {
            k.frame_allocate(c).unwrap();
        }
        let mut rx = [0; RX_MAX];
        assert_eq!(registry.transfer(&b, &mut k, 1, Some(&mut rx), &[]), Ok(1));
        assert_eq!(rx[0], b'!');
        assert_eq!(registry.transfer(&b, &mut k, 1, None, b"STOPPED"), Ok(7));
        assert_eq!(
            registry.transfer(&b, &mut k, 1, None, b"dup"),
            Err(DeviceError::Busy)
        );
        assert_eq!(k.frames_in_use(), aios_kernel::frames::ORDINARY);
        assert_eq!(k.pinned(), 0);
        k.admit(b.authority(), c.entity()).unwrap();
        assert_eq!(
            registry.transfer(&b, &mut k, 2, None, b"late"),
            Err(DeviceError::Stale)
        );
        assert_eq!(k.frames_in_use(), 0);
    }
    #[test]
    fn j5_reject_simulation_and_release_after_transmit_timeout() {
        let mut k = Kernel::new();
        let mut b = Supervisor::new(k.mint_vitality().unwrap());
        let (c, _) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let mut ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Simulation,
        };
        let sim = Serial::attach(ep, c.entity(), 1, Echo(false)).unwrap();
        assert!(Registry::bind(&mut b, c, sim).is_err());
        ep.backend = Backend::Emulated;
        let p = Serial::attach(ep, c.entity(), 1, Echo(false)).unwrap();
        let mut registry = Registry::bind(&mut b, c, p).unwrap();
        assert_eq!(
            registry.transfer(&b, &mut k, 2, None, b"fail"),
            Err(DeviceError::Fault)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
        assert_eq!(
            registry.transfer(&b, &mut k, 2, None, b"fail"),
            Err(DeviceError::Busy)
        );
    }
}
