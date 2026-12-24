//! One synchronous, bounded transfer on a dedicated ordinary slot. Initial
//! delegation touches metadata only, before page backing becomes available.
#![forbid(unsafe_code)]

use super::{Direction, Failure, Settlement, ORDINARY, PAGE_SIZE, STAGING_SLOT};
use crate::{CallerContext, Kernel, VitalityAuthority};
use aios_contracts::{CapabilityHandle, Rights};

/// Bound to one caller incarnation, its exact capability and direction limits.
/// Allocation, pinning and settlement stay inside L1.
#[derive(Debug, PartialEq, Eq)]
pub struct StagingRight {
    owner: CallerContext,
    cap: CapabilityHandle,
    rx: usize,
    tx: usize,
}

impl StagingRight {
    pub fn matches(&self, owner: CallerContext, cap: CapabilityHandle) -> bool {
        self.owner == owner && self.cap == cap
    }
}

/// The data window is mutable only for incoming bytes.
pub enum StageBuffer<'a> {
    Receive(&'a mut [u8]),
    Transmit(&'a [u8]),
}

/// No lifecycle, page grant, mapping or ordinary allocation entry points.
pub struct StagingPort<'a>(&'a mut Kernel);

impl Kernel {
    /// Designate the last ordinary slot until this incarnation retires.
    /// Existing pages and pins cannot be displaced, even by startup.
    pub fn delegate_staging(
        &mut self,
        authority: VitalityAuthority,
        owner: CallerContext,
        cap: CapabilityHandle,
        rx: usize,
        tx: usize,
    ) -> Result<StagingRight, Failure> {
        if !self.authorize_creator(authority)
            || !self.check_capability(owner, cap, Rights::SEND.union(Rights::RECV))
        {
            return Err(Failure::Denied);
        }
        if !(1..=PAGE_SIZE).contains(&rx) || !(1..=PAGE_SIZE).contains(&tx) {
            return Err(Failure::Bounds);
        }
        let slot = &self.pages.slots[STAGING_SLOT];
        if self.pages.staging.is_some() || slot.owner.is_some() || slot.active.is_some() {
            return Err(Failure::Busy);
        }
        self.pages.staging = Some(owner);
        Ok(StagingRight { owner, cap, rx, tx })
    }

    pub fn staging_port(&mut self) -> StagingPort<'_> {
        StagingPort(self)
    }
}

impl StagingPort<'_> {
    /// Diagnostics withhold confirmation after the transport takes one
    /// byte. Reserve only the designated page and retain its real ticket.
    #[cfg(any(test, feature = "diagnostics"))]
    pub fn pin_byte(
        self,
        right: &StagingRight,
        byte: u8,
    ) -> Result<(super::Frame, super::Ticket), Failure> {
        let k = self.0;
        if k.gate.closed() {
            return Err(Failure::Denied);
        }
        let owner = right.owner;
        if k.pages.staging != Some(owner) || !k.check_capability(owner, right.cap, Rights::SEND) {
            return Err(Failure::Stale);
        }
        if right.tx == 0 {
            return Err(Failure::Bounds);
        }
        let frame = k.pages.allocate(owner, STAGING_SLOT..ORDINARY)?;
        let result = k
            .frame_write(owner, frame)
            .map(|bytes| bytes[0] = byte)
            .and_then(|()| k.pin(owner, frame, 1, Direction::ToDevice));
        if result.is_err() {
            k.frame_release(owner, frame)?;
        }
        result.map(|ticket| (frame, ticket))
    }

    /// The inner result belongs to the synchronous transport. A transport
    /// failure still closes the ticket and releases the page. Only a confirmed
    /// inbound prefix can be copied into the caller's destination.
    pub fn transfer<E>(
        self,
        right: &StagingRight,
        buffer: StageBuffer<'_>,
        submit: impl FnOnce(StageBuffer<'_>) -> Result<usize, E>,
    ) -> Result<Result<usize, E>, Failure> {
        let k = self.0;
        if k.gate.closed() {
            return Err(Failure::Denied);
        }
        let owner = right.owner;
        let (length, limit, direction, needed) = match &buffer {
            StageBuffer::Receive(bytes) => {
                (bytes.len(), right.rx, Direction::FromDevice, Rights::RECV)
            }
            StageBuffer::Transmit(bytes) => {
                (bytes.len(), right.tx, Direction::ToDevice, Rights::SEND)
            }
        };
        if k.pages.staging != Some(owner) || !k.check_capability(owner, right.cap, needed) {
            return Err(Failure::Stale);
        }
        if !(1..=limit).contains(&length) {
            return Err(Failure::Bounds);
        }
        let frame = k.pages.allocate(owner, STAGING_SLOT..ORDINARY)?;
        let outcome = (|| {
            if let StageBuffer::Transmit(bytes) = &buffer {
                k.frame_write(owner, frame)?[..length].copy_from_slice(bytes);
            }
            let ticket = k.pin(owner, frame, length, direction)?;
            let result = match direction {
                Direction::FromDevice => k.transfer_in(ticket).map(StageBuffer::Receive),
                Direction::ToDevice => k.transfer_out(ticket).map(StageBuffer::Transmit),
            }
            .map(submit);
            let count = result.as_ref().ok().and_then(|r| r.as_ref().ok()).copied();
            let settled = k.settle(ticket, count)?;
            if let Some(n) = count {
                if settled != Settlement::Delivered(n) {
                    return Err(Failure::Bounds);
                }
                if let StageBuffer::Receive(dst) = buffer {
                    dst[..n].copy_from_slice(&k.frame_read(owner, frame)?[..n]);
                }
            }
            result
        })();
        k.frame_release(owner, frame)?;
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_contracts::EntityId;

    fn unreachable_stage(_: StageBuffer<'_>) -> Result<usize, ()> {
        panic!("a refused transfer must not reach the adapter");
    }

    #[test]
    fn delayed_confirmation_keeps_the_designated_page_until_settlement() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let (client, cap) = k.admit(creator, EntityId(17)).unwrap();
        let stage = k.delegate_staging(creator, client, cap, 1, 8).unwrap();
        let (page, ticket) = k.staging_port().pin_byte(&stage, 42).unwrap();
        assert_eq!(page.slot, STAGING_SLOT);
        assert_eq!(k.transfer_out(ticket), Ok(&[42][..]));
        assert_eq!(
            k.staging_port().pin_byte(&stage, 43),
            Err(Failure::Exhausted)
        );
        k.gate.stop();
        assert_eq!(k.staging_port().pin_byte(&stage, 44), Err(Failure::Denied));
        assert_eq!(k.frame_read(client, page), Err(Failure::Busy));
        assert_eq!(k.settle(ticket, Some(1)), Ok(Settlement::Delivered(1)));
        assert_eq!(k.settle(ticket, Some(1)), Err(Failure::Stale));
        k.frame_release(client, page).unwrap();
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn designated_slot_cannot_displace_an_outstanding_page_or_ticket() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let (client, cap) = k.admit(creator, EntityId(17)).unwrap();
        let (peer, _) = k.admit(creator, EntityId(18)).unwrap();
        assert_eq!(
            k.delegate_staging(creator, peer, cap, 1, 8),
            Err(Failure::Denied)
        );
        assert_eq!(
            k.delegate_staging(VitalityAuthority::mint(0), client, cap, 1, 8),
            Err(Failure::Denied)
        );
        assert_eq!(
            k.delegate_staging(creator, client, cap, 0, 8),
            Err(Failure::Bounds)
        );
        assert_eq!(
            k.delegate_staging(creator, client, cap, 1, PAGE_SIZE + 1),
            Err(Failure::Bounds)
        );

        let allowance = k.delegate_allocation(creator, peer, ORDINARY).unwrap();
        for _ in 0..STAGING_SLOT {
            k.frame_allocate(&allowance).unwrap();
        }
        let final_page = k.frame_allocate(&allowance).unwrap();
        let ticket = k.pin(peer, final_page, 1, Direction::FromDevice).unwrap();
        k.frame_release(peer, final_page).unwrap();
        assert_eq!(
            k.delegate_staging(creator, client, cap, 1, 8),
            Err(Failure::Busy)
        );
        assert_eq!(k.settle(ticket, None), Ok(Settlement::Retired));
        let stage = k.delegate_staging(creator, client, cap, 1, 8).unwrap();
        assert_eq!(
            k.delegate_staging(creator, client, cap, 1, 8),
            Err(Failure::Busy)
        );
        assert_eq!(k.frame_allocate(&allowance), Err(Failure::Exhausted));
        assert_eq!(k.frames_in_use(), STAGING_SLOT);
        let mut buf = [0; 1];
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Receive(&mut buf), |window| {
                    let StageBuffer::Receive(data) = window else {
                        panic!("incorrect direction")
                    };
                    assert_eq!(data.len(), 1);
                    data[0] = 42;
                    Ok::<_, ()>(1)
                }),
            Ok(Ok(1))
        );
        assert_eq!(buf, [42]);
        assert_eq!((k.frames_in_use(), k.pinned()), (STAGING_SLOT, 0));
        assert!(k.revoke_entity(creator, client.entity()));
        let retired = k.frame_allocate(&allowance).unwrap();
        assert_eq!(retired.slot, STAGING_SLOT);
        assert!(k
            .frame_read(peer, retired)
            .unwrap()
            .iter()
            .all(|&byte| byte == 0));
        assert!(k.revoke_entity(creator, peer.entity()));
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }

    #[test]
    fn bounded_stage_checks_both_directions_and_retires_invalid_completions() {
        let mut k = Kernel::new();
        let creator = k.mint_vitality().unwrap();
        let (client, cap) = k.admit(creator, EntityId(17)).unwrap();
        let stage = k.delegate_staging(creator, client, cap, 3, 5).unwrap();
        let mut dst = [0xAA; 4];
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Receive(&mut dst), unreachable_stage),
            Err(Failure::Bounds)
        );
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Transmit(b"longer"), unreachable_stage),
            Err(Failure::Bounds)
        );
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Transmit(b"hello"), |data| {
                    let StageBuffer::Transmit(bytes) = data else {
                        panic!("wrong direction")
                    };
                    assert_eq!(bytes, b"hello");
                    Ok::<_, ()>(4)
                }),
            Err(Failure::Bounds)
        );
        for count in [Ok(4), Err(())] {
            let result =
                k.staging_port()
                    .transfer(&stage, StageBuffer::Receive(&mut dst[..3]), |data| {
                        let StageBuffer::Receive(bytes) = data else {
                            panic!("wrong direction")
                        };
                        bytes.fill(0x11);
                        count
                    });
            assert_eq!(
                result,
                if count.is_ok() {
                    Err(Failure::Bounds)
                } else {
                    Ok(Err(()))
                }
            );
            assert_eq!(dst, [0xAA; 4]);
            assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
        }
        assert!(k.revoke_capability(client, cap));
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Transmit(b"late"), unreachable_stage),
            Err(Failure::Stale)
        );
        assert!(k.revoke_entity(creator, client.entity()));
        let (new, cap) = k.admit(creator, client.entity()).unwrap();
        let fresh = k.delegate_staging(creator, new, cap, 3, 5).unwrap();
        assert_eq!(
            k.staging_port()
                .transfer(&stage, StageBuffer::Transmit(b"late"), unreachable_stage),
            Err(Failure::Stale)
        );
        assert_eq!(
            k.staging_port()
                .transfer(&fresh, StageBuffer::Transmit(b"fresh"), |_| Ok::<_, ()>(5)),
            Ok(Ok(5))
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
    }
}
