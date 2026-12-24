//! Diagnostic pressure uses the actual interlock, frame bank and mailboxes.
//! The isolated control path owns polling and the stop boundary. No ordinary
//! heartbeat, recharge or retry runs here while a historical receipt is held.
use super::{CallerContext, Health, Service, TaskOp, CLIENT, PEER, WORKER};
use crate::device_registry::Console;
use aios_contracts::{
    CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp, Rights, RingError, SignalKind,
};
use aios_kernel::{
    arch::TaskExit,
    core::RING_DEPTH,
    frames::{Failure, Frame, Settlement, Ticket, ORDINARY},
    interlock::{Counts, Permit, Receipt},
    Kernel,
};
use core::num::NonZeroU32;

const HOLDERS: [EntityId; 3] = [CLIENT, WORKER, PEER];
const CAPACITY: usize = RING_DEPTH * CadenceBand::DRAIN_ORDER.len();
const PAYLOAD: u8 = 0x51;

pub(super) struct Pressure {
    before: Counts,
    q: Permit,
    p: Receipt,
    owner: CallerContext,
    pages: [Frame; 3],
    staging: Frame,
    ticket: Ticket,
    overran: bool,
    recovered: bool,
}

fn occupied(k: &Kernel, depth: usize) -> bool {
    HOLDERS.into_iter().all(|id| {
        CadenceBand::DRAIN_ORDER
            .into_iter()
            .all(|band| k.ring_for(id, band).is_some_and(|ring| ring.len() == depth))
    })
}

impl Service {
    fn no_credits(&self) -> bool {
        HOLDERS.into_iter().all(|id| self.b.credits(id) == 0)
    }

    fn fill_rings(&mut self, k: &mut Kernel) -> bool {
        for id in HOLDERS {
            let Some((caller, capability)) = self.b.caller(id) else {
                return false;
            };
            // If an earlier pulse spent part of the allowance, preload only
            // that deficit as L1 fixture data. Spend every remaining unit via
            // the actual L2 gate. A fresh 64-credit holder uses L2 throughout.
            let Some(mut preload) = CAPACITY.checked_sub(self.b.credits(id) as usize) else {
                return false;
            };
            for band in CadenceBand::DRAIN_ORDER {
                let mut msg = IpcMessage {
                    capability,
                    from: id,
                    to: id,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(band, 0, id),
                    stream: None,
                    word: 0,
                };
                for index in 0..RING_DEPTH {
                    // Both workers receive the same first byte. L1 assigns
                    // distinct trace numbers, never calculated from the word.
                    msg.word = u64::from(PAYLOAD) + index as u64;
                    let sent = if preload > 0 {
                        preload -= 1;
                        k.ipc_send(caller, msg).is_ok()
                    } else {
                        self.b.spanda_send(k, msg, NonZeroU32::MIN).is_ok()
                    };
                    if !sent {
                        return false;
                    }
                }
                if k.ipc_send(caller, msg) != Err(RingError::Full) {
                    return false;
                }
            }
        }
        self.no_credits() && occupied(k, RING_DEPTH)
    }

    /// Called after an ordinary read has completed and released its stage.
    /// Failure is a diagnostic stop, never permission to resume ordinary work.
    pub fn begin_pressure(&mut self, k: &mut Kernel, port: &mut Console) -> bool {
        let before = k.counts();
        if self.pressure.is_some()
            || self.health != Health::Ready
            || self.outstanding() != 0
            || before.stopped
            || before.pending() != 0
            || before.accepted.checked_add(2).is_none()
            || k.frames_in_use() != 0
            || k.holder_slots_in_use() != HOLDERS.len()
            || !occupied(k, 0)
            || !HOLDERS.into_iter().all(|id| {
                self.b.caller(id).is_some_and(|(caller, cap)| {
                    k.check_capability(caller, cap, Rights::SEND.union(Rights::RECV))
                })
            })
        {
            return false;
        }
        let Some((owner, cap)) = self.b.caller(CLIENT) else {
            return false;
        };
        let (Some(q), Some(p)) = (k.accept(), k.accept()) else {
            return false;
        };
        if p == q || k.accept().is_some() {
            return false;
        }
        let Some(p) = k.issue(p) else { return false };
        let Ok((staging, ticket)) = port.hold_byte(k, owner, cap, PAYLOAD) else {
            return false;
        };
        let [Ok(a), Ok(b), Ok(c)] =
            core::array::from_fn::<_, 3, _>(|_| k.frame_allocate(&self.allocation))
        else {
            return false;
        };
        self.pressure = Some(Pressure {
            before,
            q,
            p,
            owner,
            pages: [a, b, c],
            staging,
            ticket,
            overran: false,
            recovered: false,
        });
        let after = k.counts();
        after.accepted == before.accepted + 2
            && after.pending() == 2
            && after.issued == before.issued + 1
            && k.frames_in_use() == ORDINARY
            && k.pinned() == 1
            && k.frame_allocate(&self.allocation) == Err(Failure::Exhausted)
            && k.frame_read(owner, staging) == Err(Failure::Busy)
            && self.fill_rings(k)
    }

    /// Exactly one bounded overrun per invocation. Boot polls the reserved
    /// channel before each subsequent quantum and never calls this after stop.
    pub fn pressure_step(&mut self) -> bool {
        let Some(p) = self.pressure.as_mut() else {
            return false;
        };
        if p.recovered
            || self.workers.call(0, TaskOp::Overrun, u64::from(PAYLOAD)) != TaskExit::Preempted
        {
            return false;
        }
        p.overran = true;
        true
    }

    pub fn recover_pressure(&mut self, k: &mut Kernel) -> bool {
        if !self.no_credits() || !occupied(k, RING_DEPTH) {
            return false;
        }
        let Some(p) = self.pressure.as_mut() else {
            return false;
        };
        let stopped = k.counts();
        if !p.overran
            || p.recovered
            || !stopped.stopped
            || stopped.epoch == p.before.epoch
            || stopped.pending() != 1
            || stopped.failed != p.before.failed + 1
            || stopped.completed != p.before.completed
            || stopped.issued != p.before.issued + 1
            || k.issue(p.q).is_some()
            || k.counts() != stopped
            || k.frames_in_use() != ORDINARY
            || k.pinned() != 1
        {
            return false;
        }
        for id in HOLDERS {
            let Some((caller, cap)) = self.b.caller(id) else {
                return false;
            };
            for band in CadenceBand::DRAIN_ORDER {
                for index in 0..RING_DEPTH {
                    let Ok(item) = k.ipc_recv_band(caller, cap, band) else {
                        return false;
                    };
                    if item.destination != id
                        || item.flow.source_entity != id
                        || item.flow.cadence_band != band
                        || item.kind != SignalKind::Ipc(IpcOp::HealthCheck)
                        || item.word != u64::from(PAYLOAD) + index as u64
                    {
                        return false;
                    }
                }
            }
        }
        for frame in p.pages {
            if k.frame_release(p.owner, frame).is_err() {
                return false;
            }
        }
        // Fixed readiness checks only. Neither probe issues an ordinary permit.
        for slot in 0..2 {
            if !self.workers.reset(slot)
                || self.workers.call(slot, TaskOp::Run, 40) != TaskExit::Returned(41 + slot as u64)
            {
                return false;
            }
        }
        p.recovered = occupied(k, 0)
            && k.frames_in_use() == 1
            && k.pinned() == 1
            && k.frame_read(p.owner, p.staging) == Err(Failure::Busy)
            && k.counts() == stopped;
        p.recovered
    }

    pub fn settle_pressure(&mut self, k: &mut Kernel) -> bool {
        let Some(p) = self.pressure.as_ref() else {
            return false;
        };
        let before = k.counts();
        if !before.stopped
            || !p.recovered
            || !self.no_credits()
            || before.pending() != 1
            || k.settle(p.ticket, Some(1)) != Ok(Settlement::Delivered(1))
            || !k
                .frame_read(p.owner, p.staging)
                .is_ok_and(|bytes| bytes[0] == PAYLOAD)
            || !k.finish(p.p, true)
            || k.frame_release(p.owner, p.staging).is_err()
        {
            return false;
        }
        let after = k.counts();
        if k.settle(p.ticket, Some(1)) != Err(Failure::Stale)
            || k.finish(p.p, true)
            || k.counts() != after
            || after.pending() != 0
            || after.completed != before.completed + 1
            || after.failed != before.failed
            || k.frames_in_use() != 0
            || k.pinned() != 0
        {
            return false;
        }
        self.pressure = None;
        true
    }
}

#[cfg(all(test, not(target_os = "uefi")))]
mod tests {
    use super::*;
    #[test]
    fn stop_keeps_the_issued_byte_and_cancels_only_its_equal_unissued_peer() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        let mut console = s.bind_console().unwrap();
        assert!(!s.pressure_step());
        assert!(s.begin_pressure(&mut k, &mut console));
        assert!(!s.begin_pressure(&mut k, &mut console));
        assert_eq!(HOLDERS.map(|id| k.pending_len(id)), [64; 3]);
        assert_eq!(HOLDERS.map(|id| s.b.credits(id)), [0; 3]);
        assert_eq!(
            (k.frames_in_use(), k.pinned(), k.counts().pending()),
            (4, 1, 2)
        );
        assert!(s.pressure_step() && s.pressure_step());
        assert!(!s.recover_pressure(&mut k));
        k.test_close();
        k.test_close();
        assert_eq!((k.counts().failed, k.counts().pending()), (1, 1));
        assert!(!s.settle_pressure(&mut k));
        assert!(s.recover_pressure(&mut k));
        assert!(!s.recover_pressure(&mut k));
        assert!(!s.pressure_step());
        assert_eq!(HOLDERS.map(|id| k.pending_len(id)), [0; 3]);
        assert_eq!(
            (k.frames_in_use(), k.pinned(), k.counts().pending()),
            (1, 1, 1)
        );
        for now in 1..=40 {
            s.withheld(now).unwrap();
        }
        assert_eq!(HOLDERS.map(|id| s.b.credits(id)), [0; 3]);
        assert_eq!(
            (k.frames_in_use(), k.pinned(), k.counts().pending()),
            (1, 1, 1)
        );
        assert!(s.settle_pressure(&mut k));
        let done = k.counts();
        assert!(!s.settle_pressure(&mut k));
        assert_eq!(k.counts(), done);
        assert!(done.stopped);
        assert_eq!(
            (
                done.accepted,
                done.issued,
                done.failed,
                done.completed,
                done.pending()
            ),
            (2, 1, 1, 1, 0)
        );
        assert_eq!((k.frames_in_use(), k.pinned()), (0, 0));
        assert_eq!(HOLDERS.map(|id| s.b.credits(id)), [0; 3]);
    }
}
