//! In-process one-shot effect approvals. No payload digests and no allocation.
//! One unsettled decision per subject. Traces increase within an incarnation.
//! The trusted runtime retires a subject before recycling its identity.

use core::sync::atomic::{AtomicU64, Ordering};

use aios_contracts::{EffectorKind, EntityId};

use crate::memory::RECORD_CAP;
use crate::{ApprovedIntent, EffectError, IntentProposal, NORMAL_FOCUS_SLOTS};

/// Bind the endpoints and exclusive deadline to the immutable proposal.
/// The subject and target can have completely independent generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EffectScope {
    pub subject_generation: u64,
    pub target: EntityId,
    pub target_generation: u64,
    pub expires_at: u64,
}

impl EffectScope {
    fn accepts(&self, proposal: &IntentProposal, now: u64, bytes: &[u8]) -> bool {
        if self.subject_generation == 0
            || self.target_generation == 0
            || now >= self.expires_at
            || bytes.len() > RECORD_CAP
            || proposal.cost == 0
            || proposal.trace_id == 0
        {
            return false;
        }
        let local =
            self.target == proposal.entity && self.target_generation == self.subject_generation;
        match proposal.effector {
            EffectorKind::Vak => bytes.is_empty(), // The live speech port sends only the word.
            EffectorKind::Pani => local,
            EffectorKind::Pada => local && bytes.is_empty(),
            EffectorKind::Payu if proposal.word == 0 => local && bytes.is_empty(),
            EffectorKind::Payu | EffectorKind::Upastha => {
                self.target == EntityId(proposal.word) && bytes.is_empty()
            }
        }
    }
}

// A serial number links a non-Clone token to exactly one engine's pending
// record, even after retirement or when multiple engines see the same trace.
// This is correlation, not a secret. An exhausted counter never wraps.
static NEXT_TICKET: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Grant {
    pub scope: EffectScope,
    ticket: u64,
    approved_at: u64,
}

struct Pending {
    ticket: u64,
    target: EntityId,
    expires_at: u64,
    bytes: [u8; RECORD_CAP],
    len: usize,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.bytes.fill(0);
    }
}

struct Subject {
    entity: EntityId,
    generation: u64,
    trace: u64,
    pending: Option<Pending>,
}

pub(crate) struct Approvals {
    subjects: [Option<Subject>; NORMAL_FOCUS_SLOTS + 1],
}

pub(crate) enum Reservation {
    Ready(usize),
    Defer,
    Veto,
}

impl Approvals {
    pub const fn new() -> Self {
        Self {
            subjects: [const { None }; NORMAL_FOCUS_SLOTS + 1],
        }
    }

    pub fn prepare(
        &mut self,
        p: &IntentProposal,
        scope: EffectScope,
        now: u64,
        payload: &[u8],
    ) -> Reservation {
        if !scope.accepts(p, now, payload) {
            return Reservation::Veto;
        }
        self.expire(now);
        let Some(i) = self
            .subjects
            .iter()
            .position(|s| s.as_ref().is_some_and(|s| s.entity == p.entity))
        else {
            return self
                .subjects
                .iter()
                .position(Option::is_none)
                .map_or(Reservation::Defer, Reservation::Ready);
        };
        if let Some(s) = &self.subjects[i] {
            if scope.subject_generation < s.generation
                || (scope.subject_generation == s.generation && p.trace_id <= s.trace)
            {
                return Reservation::Veto;
            }
            if scope.subject_generation == s.generation && s.pending.is_some() {
                return Reservation::Defer;
            }
        }
        Reservation::Ready(i)
    }

    pub fn bind(
        &mut self,
        i: usize,
        approved: &mut ApprovedIntent,
        scope: EffectScope,
        now: u64,
        payload: &[u8],
    ) -> bool {
        let Ok(ticket) =
            NEXT_TICKET.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
        else {
            return false;
        };
        let mut bytes = [0; RECORD_CAP];
        bytes[..payload.len()].copy_from_slice(payload);
        // Do not let an abandoned decision reserve its slot beyond the
        // evidence lifetime even if the caller supplied a longer deadline.
        let expires_at = approved.evidence().map_or(scope.expires_at, |e| {
            scope
                .expires_at
                .min(e.tick.saturating_add(crate::MAX_SMRTI_AGE_TICKS + 1))
        });
        let p = approved.proposal();
        self.subjects[i] = Some(Subject {
            entity: p.entity,
            generation: scope.subject_generation,
            trace: p.trace_id,
            pending: Some(Pending {
                ticket,
                target: scope.target,
                expires_at,
                bytes,
                len: payload.len(),
            }),
        });
        approved.grant = Some(Grant {
            ticket,
            scope,
            approved_at: now,
        });
        true
    }

    /// Settle before rechecking or mutating. A failed issue cannot be retried
    /// under an earlier decision. An unrelated token cannot consume this one.
    pub fn consume(
        &mut self,
        approval: &ApprovedIntent,
        generation: u64,
        now: u64,
        payload: &[u8],
    ) -> Result<(), EffectError> {
        let grant = approval.grant.as_ref().ok_or(EffectError::Unscoped)?;
        let p = approval.proposal();
        let pending = self
            .subjects
            .iter_mut()
            .flatten()
            .find(|s| {
                s.entity == p.entity
                    && s.generation == grant.scope.subject_generation
                    && s.trace == p.trace_id
                    && s.pending
                        .as_ref()
                        .is_some_and(|pending| pending.ticket == grant.ticket)
            })
            .and_then(|s| s.pending.take());
        if now < grant.approved_at
            || now >= grant.scope.expires_at
            || generation != grant.scope.subject_generation
            || !approval.valid_at(generation, now)
        {
            return Err(EffectError::Expired);
        }
        let pending = pending.ok_or(EffectError::Cancelled)?;
        if pending.bytes[..pending.len] != *payload {
            return Err(EffectError::PayloadMismatch);
        }
        Ok(())
    }

    pub fn cancel(&mut self, entity: EntityId, generation: u64, trace: u64) -> bool {
        self.subjects
            .iter_mut()
            .flatten()
            .find(|s| (s.entity, s.generation, s.trace) == (entity, generation, trace))
            .is_some_and(|s| s.pending.take().is_some())
    }

    pub fn cancel_subject(&mut self, entity: EntityId) -> usize {
        usize::from(
            self.subjects
                .iter_mut()
                .flatten()
                .find(|s| s.entity == entity)
                .is_some_and(|s| s.pending.take().is_some()),
        )
    }

    pub fn expire(&mut self, now: u64) -> usize {
        let mut expired = 0;
        for s in self.subjects.iter_mut().flatten() {
            if s.pending.as_ref().is_some_and(|p| now >= p.expires_at) {
                s.pending = None;
                expired += 1;
            }
        }
        expired
    }

    pub fn forget(&mut self, entity: EntityId) {
        for slot in &mut self.subjects {
            if let Some(subject) = slot {
                if subject.entity == entity {
                    *slot = None;
                } else if subject.pending.as_ref().is_some_and(|p| p.target == entity) {
                    subject.pending = None;
                }
            }
        }
    }
}
