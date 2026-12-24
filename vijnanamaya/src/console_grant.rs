//! One-use grants for the control console. Each clock sample reserves exactly
//! one bounded receive and one bounded transmit, independently of ordinary IPC.
use crate::BuddhiEngine;
use aios_contracts::{
    device::{Backend, DeviceError, DeviceKind, DeviceOp, DeviceRequest, EndpointRef},
    CapabilityHandle, EntityId,
};

pub const RX_MAX: usize = 16;
pub const TX_MAX: usize = 768;

/// A single-subject console view. The holder can neither obtain lifecycle
/// authority nor modify admission, recovery, cost or direction policy.
pub struct ConsolePolicy<'a, C: Copy, A: Copy> {
    engine: &'a mut BuddhiEngine<C, A>,
    subject: EntityId,
}

impl<C: Copy, A: Copy> BuddhiEngine<C, A> {
    pub fn console_policy(&mut self, subject: EntityId) -> ConsolePolicy<'_, C, A> {
        ConsolePolicy {
            engine: self,
            subject,
        }
    }
}

impl<C: Copy, A: Copy> ConsolePolicy<'_, C, A> {
    pub fn holder(&self) -> Result<(C, CapabilityHandle), DeviceError> {
        self.engine.caller(self.subject).ok_or(DeviceError::Stale)
    }

    pub fn bind(self, endpoint: EndpointRef) -> Result<ConsoleGrants, DeviceError> {
        if endpoint.kind != DeviceKind::Serial
            || endpoint.backend != Backend::Emulated
            || self.engine.endpoint(DeviceKind::Serial).is_some()
            || binding(self.engine, self.subject).is_none()
        {
            return Err(DeviceError::Denied);
        }
        self.engine.bind_endpoint(endpoint)?;
        ConsoleGrants::bind(self.engine, self.subject)
    }

    pub fn issue<'a>(
        self,
        grants: &mut ConsoleGrants,
        endpoint: EndpointRef,
        op: DeviceOp,
        now: u64,
        bytes: &'a [u8],
    ) -> Result<(DeviceRequest, &'a [u8]), DeviceError> {
        if self.subject != grants.subject {
            return Err(DeviceError::Denied);
        }
        grants
            .grant(self.engine, op, now, bytes)?
            .consume(self.engine, endpoint, now)
    }
}

pub struct ConsoleGrants {
    last: u64,
    used: u8,
    next: u64,
    endpoint: EndpointRef,
    subject: EntityId,
    binding: CapabilityHandle,
}
pub struct Permit<'a> {
    request: DeviceRequest,
    bytes: &'a [u8],
    binding: CapabilityHandle,
}

// Match the complete L2 binding, including slot. Two different capability
// slots can have the same generation. Runtime separately checks L1 liveness.
fn binding<C: Copy, A: Copy>(
    b: &BuddhiEngine<C, A>,
    subject: EntityId,
) -> Option<CapabilityHandle> {
    let (_, cap) = b.caller(subject)?;
    (cap.generation != 0 && !b.is_quarantined(subject) && !b.awaiting_probe(subject)).then_some(cap)
}

impl ConsoleGrants {
    pub fn bind<C: Copy, A: Copy>(
        b: &BuddhiEngine<C, A>,
        subject: EntityId,
    ) -> Result<Self, DeviceError> {
        let endpoint = b
            .endpoint(DeviceKind::Serial)
            .ok_or(DeviceError::Unavailable)?;
        if endpoint.backend != Backend::Emulated {
            return Err(DeviceError::Denied);
        }
        let binding = binding(b, subject).ok_or(DeviceError::Denied)?;
        Ok(Self {
            last: 0,
            used: 0,
            next: 1,
            endpoint,
            subject,
            binding,
        })
    }

    pub fn grant<'a, C: Copy, A: Copy>(
        &mut self,
        b: &BuddhiEngine<C, A>,
        op: DeviceOp,
        now: u64,
        bytes: &'a [u8],
    ) -> Result<Permit<'a>, DeviceError> {
        if now < self.last || now == 0 || now == u64::MAX {
            return Err(DeviceError::Expired);
        }
        if b.endpoint(DeviceKind::Serial) != Some(self.endpoint)
            || binding(b, self.subject) != Some(self.binding)
        {
            return Err(DeviceError::Stale);
        }
        let (len, bit) = match op {
            DeviceOp::Read if bytes.is_empty() => (RX_MAX, 1),
            DeviceOp::Write if (1..=TX_MAX).contains(&bytes.len()) => (bytes.len(), 2),
            _ => return Err(DeviceError::Invalid),
        };
        if now != self.last {
            self.used = 0;
            self.last = now;
        }
        if self.used & bit != 0 {
            return Err(DeviceError::Busy);
        }
        let request_id = self.next;
        self.next = request_id.checked_add(1).ok_or(DeviceError::Unavailable)?;
        self.used |= bit;
        let request = DeviceRequest {
            endpoint: self.endpoint,
            subject: self.subject,
            subject_generation: self.binding.generation,
            intent_id: now,
            request_id,
            attempt: 1,
            operation: op,
            len,
            cost: len as u32,
            deadline: now + 1,
        };
        Ok(Permit {
            request,
            bytes,
            binding: self.binding,
        })
    }
}

impl<'a> Permit<'a> {
    pub fn consume<C: Copy, A: Copy>(
        self,
        b: &BuddhiEngine<C, A>,
        endpoint: EndpointRef,
        now: u64,
    ) -> Result<(DeviceRequest, &'a [u8]), DeviceError> {
        if b.endpoint(DeviceKind::Serial) != Some(endpoint)
            || binding(b, self.request.subject) != Some(self.binding)
        {
            return Err(DeviceError::Stale);
        }
        self.request.validate(endpoint, self.request.len, now)?;
        Ok((self.request, self.bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use aios_kernel::Kernel;

    #[test]
    fn readmission_invalidates_the_old_console_binding_and_unissued_permit() {
        for change_slot in [false, true] {
            let mut k = Kernel::new();
            let creator = k.mint_vitality().unwrap();
            let mut b = BuddhiEngine::new(creator);
            let client = EntityId(800);
            let ep = EndpointRef {
                id: crate::ids::SERIAL,
                generation: 1,
                kind: DeviceKind::Serial,
                backend: Backend::Emulated,
            };
            b.bind_endpoint(ep).unwrap();
            assert!(matches!(
                ConsoleGrants::bind(&b, client),
                Err(DeviceError::Denied)
            ));
            let (_, original) = b.admit(&mut k, client, 1).unwrap();
            let mut grants = ConsoleGrants::bind(&b, client).unwrap();
            let held = grants.grant(&b, DeviceOp::Write, 1, b"old").unwrap();
            assert!(k.revoke_entity(creator, client));
            if change_slot {
                b.admit(&mut k, EntityId(801), 1).unwrap();
            }
            let (_, fresh) = b.admit(&mut k, client, 1).unwrap();
            assert_eq!(original.slot != fresh.slot, change_slot);
            assert_ne!(original, fresh);
            assert_eq!(held.consume(&b, ep, 1), Err(DeviceError::Stale));
            assert!(matches!(
                grants.grant(&b, DeviceOp::Read, 2, &[]),
                Err(DeviceError::Stale)
            ));
            let mut rebound = ConsoleGrants::bind(&b, client).unwrap();
            let read = rebound.grant(&b, DeviceOp::Read, 2, &[]).unwrap();
            let (request, _) = read.consume(&b, ep, 2).unwrap();
            assert_eq!(request.subject_generation, fresh.generation);
        }
    }

    #[test]
    fn one_window_per_direction_and_generation_rechecked_at_issue() {
        let mut k = Kernel::new();
        let mut b = BuddhiEngine::new(k.mint_vitality().unwrap());
        let client = EntityId(800);
        b.admit(&mut k, client, 1).unwrap();
        assert!(ConsoleGrants::bind(&b, client).is_err());
        let ep = EndpointRef {
            id: crate::ids::SERIAL,
            generation: 1,
            kind: DeviceKind::Serial,
            backend: Backend::Emulated,
        };
        b.bind_endpoint(ep).unwrap();
        let mut grants = ConsoleGrants::bind(&b, client).unwrap();
        assert!(grants
            .grant(&b, DeviceOp::Write, 1, &[0; TX_MAX + 1])
            .is_err());
        let tx = grants.grant(&b, DeviceOp::Write, 1, b"stop").unwrap();
        assert!(grants.grant(&b, DeviceOp::Write, 1, b"stop").is_err());
        let rx = grants.grant(&b, DeviceOp::Read, 1, &[]).unwrap();
        assert_eq!(rx.consume(&b, ep, 2), Err(DeviceError::Expired));
        let (req, bytes) = tx.consume(&b, ep, 1).unwrap();
        assert_eq!((req.cost, bytes), (4, b"stop" as &[u8]));
        let pending = grants.grant(&b, DeviceOp::Read, 2, &[]).unwrap();
        b.bind_endpoint(EndpointRef {
            generation: 2,
            ..ep
        })
        .unwrap();
        assert_eq!(pending.consume(&b, ep, 2), Err(DeviceError::Stale));
        assert!(grants.grant(&b, DeviceOp::Read, 3, &[]).is_err());
    }
}
