//! One-use grants for the control console. Each clock sample reserves exactly
//! one bounded receive and one bounded transmit, independently of ordinary IPC.
use crate::BuddhiEngine;
use aios_contracts::{
    device::{Backend, DeviceError, DeviceKind, DeviceOp, DeviceRequest, EndpointRef},
    EntityId,
};

pub const RX_MAX: usize = 16;
pub const TX_MAX: usize = 768;

pub struct ConsoleGrants {
    last: u64,
    used: u8,
    next: u64,
    endpoint: EndpointRef,
    subject: EntityId,
}
pub struct Permit<'a> {
    request: DeviceRequest,
    bytes: &'a [u8],
}

impl ConsoleGrants {
    pub fn bind<C: Copy, A: Copy>(
        b: &BuddhiEngine<C, A>,
        subject: EntityId,
    ) -> Result<Self, DeviceError> {
        let endpoint = b
            .endpoint(DeviceKind::Serial)
            .ok_or(DeviceError::Unavailable)?;
        if endpoint.backend != Backend::Emulated || b.caller(subject).is_none() {
            return Err(DeviceError::Denied);
        }
        Ok(Self {
            last: 0,
            used: 0,
            next: 1,
            endpoint,
            subject,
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
            || b.caller(self.subject).is_none()
            || b.is_quarantined(self.subject)
            || b.awaiting_probe(self.subject)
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
            subject_generation: 1,
            intent_id: now,
            request_id,
            attempt: 1,
            operation: op,
            len,
            cost: len as u32,
            deadline: now + 1,
        };
        Ok(Permit { request, bytes })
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
            || b.caller(self.request.subject).is_none()
            || b.is_quarantined(self.request.subject)
            || b.awaiting_probe(self.request.subject)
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
