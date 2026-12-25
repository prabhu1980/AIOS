//! Bounded, volatile L3 goal tracking. Observations and proposals confer no rights.
//! The runtime owns unique identities, trusted ticks, live grants and evidence ingress.
//! Keep this record across a worker replacement until the original attempt is settled.

use crate::{EffectScope, Evidence, MAX_SMRTI_AGE_TICKS};
use aios_contracts::EntityId;

/// Numeric case values are local to the skill that interprets them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skill {
    Sound,
    Job,
}

/// One requested effect, from one source incarnation to one scoped destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub skill: Skill,
    pub owner: EntityId,
    pub scope: EffectScope,
    pub source: EntityId,
    pub source_generation: u64,
    pub goal_id: u64,
    pub request_id: u64,
    pub attempt: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Finding {
    Unknown(Skill),
    Clear(Skill),
    /// Proposed local case value. Corroboration must agree exactly.
    Candidate(Skill, u64),
}

impl Finding {
    fn skill(self) -> Skill {
        match self {
            Self::Unknown(skill) | Self::Clear(skill) | Self::Candidate(skill, _) => skill,
        }
    }

    /// Equipment round. The caller supplies the limit for this operating mode.
    /// A repeatable excursion warrants a case, never a diagnosis or equipment action.
    pub fn sound(level: Option<u32>, limit: u32, mode: u32) -> Self {
        match level {
            None => Self::Unknown(Skill::Sound),
            Some(value) if value > limit => Self::Candidate(Skill::Sound, u64::from(mode)),
            Some(_) => Self::Clear(Skill::Sound),
        }
    }

    /// Batch audit. A different job's completion cannot establish this job's state.
    pub fn job(expected: u64, finished: Option<u64>) -> Self {
        if expected != 0 && finished == Some(expected) {
            Self::Candidate(Skill::Job, expected)
        } else {
            Self::Unknown(Skill::Job)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sample {
    /// Source-local evidence reference, strictly increasing within one generation.
    pub seq: u64,
    pub tick: u64,
    pub evidence: Evidence,
    pub finding: Finding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Proposal {
    pub key: Key,
    pub first: Sample,
    pub second: Sample,
}

/// The external issuer checks live rights, budgets and stop at the actual issue point.
/// Use Uncertain if the operation might have started. Denied means it did not start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Submission {
    Denied,
    Issued,
    Uncertain,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Observe,
    Recheck,
    NoAction,
    Inconclusive,
    Proposed,
    Denied,
    Issued,
    Completed,
    Verified,
    Unresolved,
    Reconciled,
    Stopped,
    Expired,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    InvalidKey,
    Mismatch,
    Clock,
    Stale,
    WrongPhase,
}

/// One initial sample plus at most two rechecks. No heap, scheduling or I/O.
#[derive(Debug)]
pub struct Goal {
    key: Key,
    requested_at: u64,
    now: u64,
    samples: [Option<Sample>; 3],
    phase: Phase,
}

impl Goal {
    pub fn new(key: Key, now: u64) -> Result<Self, Error> {
        if key.goal_id == 0
            || key.request_id == 0
            || key.attempt == 0
            || key.source_generation == 0
            || key.scope.subject_generation == 0
            || key.scope.target_generation == 0
            || now >= key.scope.expires_at
        {
            return Err(Error::InvalidKey);
        }
        Ok(Self {
            key,
            requested_at: now,
            now,
            samples: [None; 3],
            phase: Phase::Observe,
        })
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn samples(&self) -> &[Option<Sample>; 3] {
        &self.samples
    }

    /// Missing input still needs a deadline. Stop or expiry cannot undo an issue.
    pub fn advance(&mut self, now: u64) -> Result<Phase, Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if now >= self.key.scope.expires_at {
            self.close(Phase::Expired);
        }
        Ok(self.phase)
    }

    fn close(&mut self, before_issue: Phase) {
        self.phase = match self.phase {
            Phase::Observe | Phase::Recheck | Phase::Proposed => before_issue,
            Phase::Issued | Phase::Completed => Phase::Unresolved,
            other => other,
        };
    }

    pub fn stop(&mut self) -> Phase {
        self.close(Phase::Stopped);
        self.phase
    }

    pub fn observe(&mut self, key: Key, sample: Sample, now: u64) -> Result<Phase, Error> {
        if key != self.key || sample.finding.skill() != self.key.skill {
            return Err(Error::Mismatch);
        }
        if !matches!(self.advance(now)?, Phase::Observe | Phase::Recheck) {
            return Err(Error::WrongPhase);
        }
        let prior = self.samples.iter().flatten().next_back().copied();
        if sample.seq == 0
            || sample.tick < self.requested_at
            || sample.tick > now
            || now - sample.tick > MAX_SMRTI_AGE_TICKS
            || prior.is_some_and(|p| sample.seq <= p.seq || sample.tick == self.requested_at)
        {
            return Err(Error::Stale);
        }
        let next = self
            .samples
            .iter_mut()
            .find(|s| s.is_none())
            .ok_or(Error::WrongPhase)?;
        *next = Some(sample);
        self.requested_at = now;
        let agrees = prior.is_some_and(|p| {
            p.evidence == Evidence::Direct
                && p.finding == sample.finding
                && now - p.tick <= MAX_SMRTI_AGE_TICKS
        });
        self.phase = match (sample.evidence, sample.finding) {
            (Evidence::Direct, Finding::Clear(_)) if prior.is_none() || agrees => Phase::NoAction,
            (Evidence::Direct, Finding::Candidate(_, _)) if agrees => Phase::Proposed,
            _ if self.samples[2].is_some() => Phase::Inconclusive,
            _ => Phase::Recheck,
        };
        Ok(self.phase)
    }

    /// The original evidence pair remains available for settlement after a stop.
    pub fn proposal(&self) -> Option<Proposal> {
        if !matches!(
            self.phase,
            Phase::Proposed
                | Phase::Issued
                | Phase::Completed
                | Phase::Verified
                | Phase::Unresolved
                | Phase::Reconciled
        ) {
            return None;
        }
        let mut pair = self.samples.iter().flatten().rev();
        let second = *pair.next()?;
        let first = *pair.next()?;
        Some(Proposal {
            key: self.key,
            first,
            second,
        })
    }

    /// A single handoff to the trusted runtime. It must validate the exact
    /// proposal and consume its own external grant. This module cannot mint one.
    pub fn issue(
        &mut self,
        now: u64,
        submit: impl FnOnce(&Proposal) -> Submission,
    ) -> Result<Phase, Error> {
        if self.advance(now)? != Phase::Proposed {
            return Err(Error::WrongPhase);
        }
        let proposal = self.proposal().ok_or(Error::WrongPhase)?;
        if now - proposal.first.tick > MAX_SMRTI_AGE_TICKS {
            self.phase = Phase::Inconclusive;
            return Err(Error::Stale);
        }
        // Close the retry path before crossing the external issue boundary.
        self.phase = Phase::Unresolved;
        self.phase = match submit(&proposal) {
            Submission::Denied => Phase::Denied,
            Submission::Issued => Phase::Issued,
            Submission::Uncertain => Phase::Unresolved,
        };
        Ok(self.phase)
    }

    /// Delivery alone never verifies the destination.
    pub fn receipt(&mut self, received: Proposal, now: u64) -> Result<Phase, Error> {
        if self.proposal() != Some(received) {
            return Err(Error::Mismatch);
        }
        if self.advance(now)? != Phase::Issued {
            return Err(Error::WrongPhase);
        }
        self.phase = Phase::Completed;
        Ok(self.phase)
    }

    /// A separately authorized verifier reads the destination by original key.
    /// Even an empty result carries the queried key and never permits a retry.
    pub fn readback(
        &mut self,
        queried: Key,
        actual: Option<Proposal>,
        now: u64,
    ) -> Result<Phase, Error> {
        if queried != self.key || actual.is_some_and(|record| record.key != queried) {
            return Err(Error::Mismatch);
        }
        let phase = self.advance(now)?;
        if !matches!(phase, Phase::Issued | Phase::Completed | Phase::Unresolved) {
            return Err(Error::WrongPhase);
        }
        self.phase = if actual.is_none() || actual != self.proposal() {
            Phase::Unresolved
        } else if phase == Phase::Completed {
            Phase::Verified
        } else {
            Phase::Reconciled
        };
        Ok(self.phase)
    }
}

#[cfg(test)]
mod tests;
