//! The trusted boot service owns the sole serial endpoint. Each poll uses
//! one bounded staging page. Only the byte slice reaches the L4 adapter.
use aios_contracts::device::{
    submit_authorized, Backend, DeviceError, DeviceKind, DeviceOp, DevicePortV1, EndpointRef,
};
use aios_kernel::{
    frames::{Failure, StageBuffer, StagingPort, StagingRight},
    CallerContext,
};
pub use aios_pranamaya::activity::Readiness;
#[cfg(not(target_os = "uefi"))]
use aios_pranamaya::Serial;
use aios_pranamaya::SerialRegisters;
use aios_vijnanamaya::{
    console_grant::{ConsoleGrants, ConsolePolicy, RX_MAX, TX_MAX},
    ids,
};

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
    staging: StagingRight,
    grants: ConsoleGrants,
}

#[cfg(target_os = "uefi")]
mod remote;
#[cfg(target_os = "uefi")]
pub struct Console(Registry<remote::Remote>);
#[cfg(not(target_os = "uefi"))]
pub struct Console(Registry<Serial<Uart>>);

impl Console {
    /// Controlled byte sink for the delayed-confirmation test. It uses the
    /// bound staging right without writing a command byte to the UART.
    #[cfg(any(test, feature = "diagnostics"))]
    pub(crate) fn hold_byte(
        &self,
        k: &mut aios_kernel::Kernel,
        caller: CallerContext,
        cap: aios_contracts::CapabilityHandle,
        byte: u8,
    ) -> Result<(aios_kernel::frames::Frame, aios_kernel::frames::Ticket), Failure> {
        if !self.0.staging.matches(caller, cap) {
            return Err(Failure::Denied);
        }
        let (frame, ticket) = k.staging_port().pin_byte(&self.0.staging, byte)?;
        if k.transfer_out(ticket) != Ok(&[byte][..]) {
            k.settle(ticket, None)?;
            k.frame_release(caller, frame)?;
            return Err(Failure::Bounds);
        }
        Ok((frame, ticket))
    }

    pub(crate) fn start(
        policy: ConsolePolicy<'_, CallerContext, impl Copy>,
        staging: &mut Option<StagingRight>,
        #[cfg(target_os = "uefi")] driver: aios_kernel::arch::Domain,
    ) -> Result<Self, DeviceError> {
        let ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        let (client, cap) = policy.holder()?;
        #[cfg(target_os = "uefi")]
        let port = remote::Remote::attach(ep, client.entity(), cap.generation, driver)?;
        #[cfg(not(target_os = "uefi"))]
        let port = Serial::attach(ep, client.entity(), cap.generation, Uart)?;
        Ok(Self(Registry::bind(policy, staging, port)?))
    }

    pub(crate) fn read(
        &mut self,
        policy: ConsolePolicy<'_, CallerContext, impl Copy>,
        stage: StagingPort<'_>,
        now: u64,
        buf: &mut [u8; RX_MAX],
    ) -> Result<usize, DeviceError> {
        self.0.transfer(policy, stage, now, Some(buf), &[])
    }
    pub(crate) fn write(
        &mut self,
        policy: ConsolePolicy<'_, CallerContext, impl Copy>,
        stage: StagingPort<'_>,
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
        self.0.transfer(policy, stage, now, None, text)?;
        Ok(now)
    }
}

impl<P: DevicePortV1> Registry<P> {
    fn bind(
        policy: ConsolePolicy<'_, CallerContext, impl Copy>,
        staging: &mut Option<StagingRight>,
        port: P,
    ) -> Result<Self, DeviceError> {
        let (client, cap) = policy.holder()?;
        if !staging.as_ref().is_some_and(|s| s.matches(client, cap)) {
            return Err(DeviceError::Denied);
        }
        let grants = policy.bind(port.endpoint())?;
        let staging = staging.take().ok_or(DeviceError::Denied)?;
        Ok(Self {
            port,
            staging,
            grants,
        })
    }

    fn transfer(
        &mut self,
        policy: ConsolePolicy<'_, CallerContext, impl Copy>,
        stage: StagingPort<'_>,
        now: u64,
        rx: Option<&mut [u8; RX_MAX]>,
        tx: &[u8],
    ) -> Result<usize, DeviceError> {
        let op = if rx.is_some() {
            DeviceOp::Read
        } else {
            DeviceOp::Write
        };
        let (request, expected) =
            policy.issue(&mut self.grants, self.port.endpoint(), op, now, tx)?;
        let data = match rx {
            Some(buf) => StageBuffer::Receive(buf),
            None => StageBuffer::Transmit(tx),
        };
        stage
            .transfer(&self.staging, data, |window| {
                // The port accepts mutable bytes in both directions. Map inbound
                // directly and copy outgoing bytes to keep the granted page read-only.
                let mut scratch = [0; TX_MAX];
                let bytes = match window {
                    StageBuffer::Receive(data) => data,
                    StageBuffer::Transmit(src) => {
                        let data = &mut scratch[..src.len()];
                        data.copy_from_slice(src);
                        data
                    }
                };
                submit_authorized(&mut self.port, &request, bytes, now, expected)
                    .map(|receipt| receipt.bytes)
            })
            .map_err(|failure| match failure {
                Failure::Stale => DeviceError::Stale,
                Failure::Denied => DeviceError::Denied,
                Failure::Bounds => DeviceError::Invalid,
                Failure::Busy | Failure::Exhausted => DeviceError::Busy,
            })?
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
    use aios_kernel::{Kernel, VitalityAuthority};
    use aios_vijnanamaya::BuddhiEngine;
    type Supervisor = BuddhiEngine<CallerContext, VitalityAuthority>;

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
    fn a_stage_cannot_be_bound_or_used_with_another_subjects_policy() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let mut b = Supervisor::new(creator);
        let client = EntityId(800);
        let peer = EntityId(801);
        let (c, cap) = b.admit(&mut k, client, 8).unwrap();
        b.admit(&mut k, peer, 8).unwrap();
        let mut right = Some(k.delegate_staging(creator, c, cap, RX_MAX, TX_MAX).unwrap());
        assert!(matches!(
            Console::start(b.console_policy(peer), &mut right),
            Err(DeviceError::Denied)
        ));
        assert!(right.is_some());
        assert_eq!(b.endpoint(DeviceKind::Serial), None);
        let mut port = Console::start(b.console_policy(client), &mut right).unwrap();
        assert!(right.is_none());
        assert_eq!(
            port.write(b.console_policy(peer), k.staging_port(), 1, || 1, b"wrong"),
            Err(DeviceError::Denied)
        );
        assert_eq!(
            port.write(b.console_policy(client), k.staging_port(), 1, || 1, b"ok"),
            Ok(1)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn fresh_tx_after_preemption_uses_the_new_window_without_replaying_io() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let mut b = Supervisor::new(creator);
        let (c, cap) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let mut staging = Some(k.delegate_staging(creator, c, cap, RX_MAX, TX_MAX).unwrap());
        let mut console = Console::start(b.console_policy(c.entity()), &mut staging).unwrap();
        let mut rx = [0; RX_MAX];
        assert_eq!(
            console.read(b.console_policy(c.entity()), k.staging_port(), 7, &mut rx),
            Ok(0)
        );
        assert_eq!(
            console.write(
                b.console_policy(c.entity()),
                k.staging_port(),
                7,
                || 10,
                b"ok"
            ),
            Ok(10)
        );
        assert_eq!(
            console.write(
                b.console_policy(c.entity()),
                k.staging_port(),
                7,
                || 10,
                b"again"
            ),
            Err(DeviceError::Busy)
        );
        assert_eq!(
            console.write(
                b.console_policy(c.entity()),
                k.staging_port(),
                7,
                || 6,
                b"old"
            ),
            Err(DeviceError::Expired)
        );
        assert!(k.revoke_capability(c, cap));
        assert_eq!(
            console.write(
                b.console_policy(c.entity()),
                k.staging_port(),
                11,
                || 11,
                b"late"
            ),
            Err(DeviceError::Stale)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn rebind_routes_only_the_new_client_to_the_replacement_serial_port() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let mut b = Supervisor::new(creator);
        let client = EntityId(800);
        let (c, cap) = b.admit(&mut k, client, 1).unwrap();
        let mut staging = Some(k.delegate_staging(creator, c, cap, RX_MAX, TX_MAX).unwrap());
        let mut first = Console::start(b.console_policy(c.entity()), &mut staging).unwrap();
        let ep = b.endpoint(DeviceKind::Serial).unwrap();
        assert!(k.revoke_entity(creator, client));
        let (new, fresh) = b.admit(&mut k, client, 1).unwrap();
        assert_ne!(fresh.generation, cap.generation);
        assert_eq!(
            first.write(
                b.console_policy(c.entity()),
                k.staging_port(),
                1,
                || 1,
                b"old"
            ),
            Err(DeviceError::Stale)
        );
        assert!(b.unbind_endpoint(ep));
        let new_ep = EndpointRef {
            generation: 2,
            ..ep
        };
        let p = Serial::attach(new_ep, client, fresh.generation, Echo(true)).unwrap();
        let mut staging = Some(
            k.delegate_staging(creator, new, fresh, RX_MAX, TX_MAX)
                .unwrap(),
        );
        let mut registry = Registry::bind(b.console_policy(client), &mut staging, p).unwrap();
        let mut rx = [0; RX_MAX];
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                2,
                Some(&mut rx),
                &[]
            ),
            Ok(1)
        );
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                2,
                None,
                b"new"
            ),
            Ok(3)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn j5_uart_reserve_survives_ordinary_exhaustion_and_rejects_retired_client() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let mut b = Supervisor::new(creator);
        let (c, cap) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let mut staging = Some(k.delegate_staging(creator, c, cap, RX_MAX, TX_MAX).unwrap());
        let ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        let p = Serial::attach(ep, c.entity(), 1, Echo(true)).unwrap();
        let mut registry = Registry::bind(b.console_policy(c.entity()), &mut staging, p).unwrap();
        let pages = k
            .delegate_allocation(creator, c, aios_kernel::frames::ORDINARY)
            .unwrap();
        let (operator, _) = k.admit(creator, EntityId(804)).unwrap();
        let spare = k.delegate_reserve(creator, operator).unwrap();
        let f = k.frame_allocate(&spare).unwrap();
        k.frame_write(operator, f).unwrap().fill(0xA5);
        assert_eq!(k.frame_write(c, f), Err(Failure::Denied));
        for _ in 1..aios_kernel::frames::ORDINARY {
            k.frame_allocate(&pages).unwrap();
        }
        assert_eq!(k.frame_allocate(&pages), Err(Failure::Exhausted));
        let mut rx = [0; RX_MAX];
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                1,
                Some(&mut rx),
                &[]
            ),
            Ok(1)
        );
        assert_eq!(rx[0], b'!');
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                1,
                None,
                b"STOPPED"
            ),
            Ok(7)
        );
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                1,
                None,
                b"dup"
            ),
            Err(DeviceError::Busy)
        );
        assert!(k
            .frame_read(operator, f)
            .unwrap()
            .iter()
            .all(|&b| b == 0xA5));
        assert_eq!(k.frames_in_use(), aios_kernel::frames::ORDINARY);
        assert_eq!(k.pinned(), 0);
        k.admit(creator, c.entity()).unwrap();
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                2,
                None,
                b"late"
            ),
            Err(DeviceError::Stale)
        );
        assert_eq!(k.frames_in_use(), 1);
        assert!(k
            .frame_read(operator, f)
            .unwrap()
            .iter()
            .all(|&b| b == 0xA5));
        k.frame_release(operator, f).unwrap();
        assert_eq!(k.frames_in_use(), 0);
    }
    #[test]
    fn j5_reject_simulation_and_release_after_transmit_timeout() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let mut b = Supervisor::new(creator);
        let (c, cap) = b.admit(&mut k, EntityId(800), 1).unwrap();
        let mut staging = Some(k.delegate_staging(creator, c, cap, RX_MAX, TX_MAX).unwrap());
        let mut ep = EndpointRef {
            id: ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Simulation,
        };
        let sim = Serial::attach(ep, c.entity(), 1, Echo(false)).unwrap();
        assert!(Registry::bind(b.console_policy(c.entity()), &mut staging, sim).is_err());
        ep.backend = Backend::Emulated;
        let p = Serial::attach(ep, c.entity(), 1, Echo(false)).unwrap();
        let mut registry = Registry::bind(b.console_policy(c.entity()), &mut staging, p).unwrap();
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                2,
                None,
                b"fail"
            ),
            Err(DeviceError::Fault)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
        assert_eq!(
            registry.transfer(
                b.console_policy(c.entity()),
                k.staging_port(),
                2,
                None,
                b"fail"
            ),
            Err(DeviceError::Busy)
        );
    }
}
