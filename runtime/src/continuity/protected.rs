//! User-mode perception, one-shot approval and episode memory for the
//! fixed scalar service. The trusted bridge checks rights and binds each
//! reply to the original L1 receipt. No mutable reference crosses a domain.
use super::{
    mind::Key, EffectScope, EffectorKind, EntityId, EpistemicSource, Error, IntentProposal, Kernel,
    Pending, Port, Service, BAND, CLIENT,
};
use aios_contracts::{DiscernmentVerdict, Vritti};
use aios_manomaya::KarmendriyaPort;

struct Observation {
    key: Key,
    subject: aios_kernel::CallerContext,
    target: EntityId,
    generation: u32,
    policy: u32,
    epoch: u32,
    tick: u64,
    trace: u64,
    word: u32,
}
impl Observation {
    fn check(&self, s: &mut Service, k: &mut Kernel) -> Result<(), Error> {
        if self.tick != s.tick
            || self.epoch != k.counts().epoch
            || k.counts().stopped
            || !s.policy.live()
            || s.policy.generation() != self.policy
            || s.generation(self.target) != self.generation
            || self.key.generation() != s.mind.slot.generation()
        {
            return Err(Error::Rejected);
        }
        let proposal = IntentProposal {
            entity: CLIENT,
            effector: EffectorKind::Vak,
            band: BAND,
            vritti: Vritti::Pramana,
            source: EpistemicSource::Pratyaksha,
            risk_override: None,
            cost: 1,
            trace_id: self.trace,
            word: self.word.into(),
        };
        let scope = EffectScope {
            subject_generation: 1,
            target: self.target,
            target_generation: self.generation.into(),
            expires_at: self.tick.checked_add(1).ok_or(Error::Time)?,
        };
        let port = Port::new(
            &mut s.b,
            k,
            self.target,
            self.subject,
            self.generation.into(),
        );
        match port.recheck(&proposal, &scope) {
            DiscernmentVerdict::Approve => Ok(()),
            DiscernmentVerdict::Constrain => Err(Error::Preview),
            DiscernmentVerdict::Defer => Err(Error::Deferred),
            DiscernmentVerdict::Veto => Err(Error::Rejected),
        }
    }
}

impl Service {
    fn observe(&mut self, k: &Kernel, target: EntityId, word: u32) -> Result<Observation, Error> {
        // Fail before opening a focus that cannot own a terminal receipt.
        if self.seq == u64::MAX || self.decisions == u64::MAX {
            return Err(Error::Evidence);
        }
        let (subject, _) = self.b.caller(target).ok_or(Error::Admission)?;
        let trace = self.attempt.checked_add(1).ok_or(Error::Evidence)?;
        self.attempt = trace;
        let policy = self.policy.generation();
        let generation = self.generation(target);
        let epoch = k.counts().epoch;
        let tick = self.tick;
        let key = self
            .mind
            .open(target, generation, policy, epoch, tick, trace, word)?;
        self.mind.focus(key)?;
        Ok(Observation {
            key,
            subject,
            target,
            generation,
            policy,
            epoch,
            tick,
            trace,
            word,
        })
    }

    fn grant(&mut self, k: &mut Kernel, o: &Observation) -> Result<(), Error> {
        if let Err(err) = o.check(self, k) {
            self.mind.cancel(o.key)?;
            return Err(err);
        }
        self.mind.grant(o.key, true)
    }

    fn handoff(&mut self, k: &mut Kernel, o: Observation) -> Result<Pending, Error> {
        let seq = self.seq.checked_add(1).ok_or(Error::Evidence)?;
        let decision = self.decisions.checked_add(1).ok_or(Error::Evidence)?;
        if let Err(err) = o.check(self, k) {
            self.mind.cancel(o.key)?;
            return Err(err);
        }
        self.mind.take(
            o.key,
            self.generation(o.target),
            self.policy.generation(),
            k.counts().epoch,
            self.tick,
            o.word,
        )?;
        // TAKE can itself cross the pre-entry wait. The service sample,
        // attempt and scope must still match. No new expiry or trace.
        if !self.mind.pause || self.policy.waited() {
            if let Err(err) = o.check(self, k) {
                self.mind.unsent(o.key)?;
                return Err(err);
            }
        }
        let mut port = Port::new(&mut self.b, k, o.target, o.subject, o.generation.into());
        if port.speak(CLIENT, BAND, o.trace, o.word.into()).is_err() {
            self.mind.unsent(o.key)?;
            return Err(Error::Transport);
        }
        let (request, receipt) = port.into_transfer().ok_or(Error::Transport)?;
        self.seq = seq;
        self.decisions = decision;
        Ok(Pending {
            key: o.key,
            receipt,
            seq,
            decision,
            caller: o.subject,
            issued_at: o.tick,
            generation: o.generation,
            request,
        })
    }

    pub(super) fn issue(
        &mut self,
        k: &mut Kernel,
        target: EntityId,
        n: u32,
    ) -> Result<Pending, Error> {
        let o = self.observe(k, target, n)?;
        self.grant(k, &o)?;
        self.handoff(k, o)
    }

    // An interrupted memory update must never prevent the other lane's
    // already-issued receipt from settling. L1 owns the outcome either way.
    pub(super) fn remember(&mut self, key: Key, success: bool) {
        if self.mind.slot.online()
            && self.mind.slot.generation() == key.generation()
            && self.mind.close(key, success).is_err()
        {
            self.mind.slot.suspend();
        }
    }
}

#[cfg(feature = "diagnostics")]
impl Service {
    pub(super) fn interrupt_mind(&mut self, k: &mut Kernel, raw: u8) -> Result<(), Error> {
        use super::{msg, TaskOp, PEER, WORKER};
        use aios_kernel::arch::TaskExit;
        use core::fmt::Write;
        let index = raw - b'm';
        let both = index >= 4;
        let cut = index % 4;
        if self.select(b'B')? != msg::B {
            return Err(Error::Evidence);
        }
        let generation = self.mind.slot.generation();
        let counts = k.counts();
        let peer = self.issue(k, PEER, 40)?;
        let candidate = self.observe(k, WORKER, 40)?;
        let key = candidate.key;
        if cut >= 1 {
            self.grant(k, &candidate)?;
        }
        let pending = if cut >= 2 {
            Some(self.handoff(k, candidate)?)
        } else {
            None
        };
        let returned = if cut == 3 {
            Some(pending.as_ref().ok_or(Error::Evidence)?.respond(
                &mut self.b,
                k,
                &mut self.workers,
                TaskOp::Run,
            )?)
        } else {
            None
        };
        if !matches!(self.mind.slot.interrupt(false), TaskExit::Fault { .. }) {
            return Err(Error::Evidence);
        }
        if both {
            self.policy.suspend();
        }
        self.old = Some(key);
        if self.mind.slot.online() || both == self.policy.live() {
            return Err(Error::Evidence);
        }
        let mut out = crate::device_registry::ResponseBuffer::new();
        let mut issued = 1;
        if let Some(p) = pending {
            let response = match returned {
                Some(v) => v,
                None => p.respond(&mut self.b, k, &mut self.workers, TaskOp::Run)?,
            };
            let r = p.receipt;
            self.complete(k, &mut out, p, response)?;
            if k.finish(r, true) {
                return Err(Error::Evidence);
            }
            issued += 1;
        }
        let response = peer.respond(&mut self.b, k, &mut self.workers, TaskOp::Run)?;
        let r = peer.receipt;
        self.complete(k, &mut out, peer, response)?;
        let after = k.counts();
        if k.finish(r, true)
            || after.issued - counts.issued != issued
            || after.accepted - counts.accepted != issued
            || after.completed - counts.completed != issued
            || after.failed != counts.failed
            || after.pending() != 0
            || [CLIENT, PEER, WORKER]
                .into_iter()
                .any(|id| k.pending_len(id) != 0)
        {
            return Err(Error::Evidence);
        }
        writeln!(
            out,
            "DOMAIN layer=3 cut={} both={} gen={} issued={} duplicates=0",
            cut,
            u8::from(both),
            generation,
            issued
        )?;
        aios_kernel::serial::write(core::str::from_utf8(out.bytes()).map_err(|_| Error::Output)?);
        Ok(())
    }
}
