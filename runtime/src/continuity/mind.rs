//! Typed route to the L3 console domain. Only opaque correlation keys leave
//! the call. No in-process mind or fallback for an offline image.

use super::{Error, PEER, WORKER};
use aios_contracts::EntityId;
use aios_kernel::arch::{Domain, TaskExit};
use aios_manomaya::domain as wire;

#[derive(Clone, Copy)]
pub(super) struct Key {
    generation: u32,
    peer: bool,
    attempt: u32,
    word: u32,
}

impl Key {
    pub(super) fn generation(self) -> u32 {
        self.generation
    }

    fn op(self, verb: u64, data: u32) -> u64 {
        wire::message(verb, self.peer, self.attempt, data)
    }
}

pub(super) struct Mind {
    pub(super) slot: Domain,
    generation: u32,
    next: u32,
    pub(super) pause: bool,
}

fn peer(target: EntityId) -> Result<bool, Error> {
    match target {
        WORKER => Ok(false),
        PEER => Ok(true),
        _ => Err(Error::Rejected),
    }
}

impl Mind {
    pub(super) fn new(slot: Domain) -> Result<Self, Error> {
        let mut mind = Self {
            slot,
            generation: 0,
            next: 0,
            pause: false,
        };
        mind.reset()?;
        Ok(mind)
    }

    /// Called only at installation or after L1 has cleared a replaced page.
    pub(super) fn reset(&mut self) -> Result<(), Error> {
        let generation = self.slot.generation();
        if generation <= self.generation || !self.slot.online() {
            return Err(Error::Supervisor);
        }
        self.generation = generation;
        self.next = 0;
        self.pause = false;
        self.echo(self.control(false), wire::INIT, generation)
    }

    fn control(&self, peer: bool) -> Key {
        Key {
            generation: self.generation,
            peer,
            attempt: 0,
            word: 0,
        }
    }

    fn fail(&mut self) -> Error {
        self.slot.suspend();
        Error::Supervisor
    }

    fn ask(&mut self, key: Key, verb: u64, data: u32) -> Result<u32, Error> {
        if key.generation != self.generation || key.generation != self.slot.generation() {
            return Err(Error::Rejected);
        }
        let op = key.op(verb, data);
        let TaskExit::Returned(answer) = self.slot.call_with_pause(op, &mut self.pause) else {
            return Err(self.fail());
        };
        if key.generation != self.slot.generation() || !self.slot.online() {
            return Err(self.fail());
        }
        if answer == wire::refused(op) {
            return Err(Error::Rejected);
        }
        let result = answer as u32;
        if answer != wire::success(op, result) {
            return Err(self.fail());
        }
        Ok(result)
    }

    fn expect(&mut self, key: Key, verb: u64, data: u32, result: u32) -> Result<(), Error> {
        if self.ask(key, verb, data)? == result {
            Ok(())
        } else {
            Err(self.fail())
        }
    }

    fn echo(&mut self, key: Key, verb: u64, data: u32) -> Result<(), Error> {
        self.expect(key, verb, data, data)
    }

    fn active(&mut self) -> Result<Option<Key>, Error> {
        let id = self.ask(self.control(false), wire::INSPECT, 0)?;
        if id == 0 {
            return Ok(None);
        }
        let attempt = id & wire::MAX_ATTEMPT;
        if attempt == 0 || attempt > self.next || id > wire::PEER_BIT + wire::MAX_ATTEMPT {
            return Err(self.fail());
        }
        Ok(Some(Key {
            attempt,
            ..self.control(id & wire::PEER_BIT != 0)
        }))
    }

    pub(super) fn busy(&mut self) -> Result<bool, Error> {
        Ok(self.active()?.is_some())
    }

    fn scope(
        &mut self,
        key: Key,
        target_generation: u32,
        policy_generation: u32,
        epoch: u32,
        tick: u64,
    ) -> Result<(), Error> {
        self.echo(key, wire::TARGET, target_generation)?;
        self.echo(key, wire::POLICY, policy_generation)?;
        self.echo(key, wire::EPOCH, epoch)?;
        self.echo(key, wire::TIME_HI, (tick >> 32) as u32)?;
        self.echo(key, wire::TIME_LO, tick as u32)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(
        &mut self,
        target: EntityId,
        target_generation: u32,
        policy_generation: u32,
        epoch: u32,
        tick: u64,
        trace: u64,
        word: u32,
    ) -> Result<Key, Error> {
        let peer = peer(target)?;
        if tick == u64::MAX {
            return Err(Error::Time);
        }
        if trace == 0 || target_generation == 0 || policy_generation == 0 || epoch == 0 {
            return Err(Error::Rejected);
        }
        if self.next >= wire::MAX_ATTEMPT {
            return Err(self.fail());
        }
        self.next += 1;
        let key = Key {
            generation: self.generation,
            peer,
            attempt: self.next,
            word,
        };
        self.echo(key, wire::OPEN, word)?;
        self.scope(key, target_generation, policy_generation, epoch, tick)?;
        self.echo(key, wire::TRACE_HI, (trace >> 32) as u32)?;
        self.echo(key, wire::TRACE_LO, trace as u32)?;
        Ok(key)
    }

    /// The sole producer is the witnessed direct console after framing.
    pub(super) fn focus(&mut self, key: Key) -> Result<(), Error> {
        self.expect(key, wire::FOCUS, wire::DIRECT, key.word)
    }

    pub(super) fn grant(&mut self, key: Key, cleared: bool) -> Result<(), Error> {
        self.expect(key, wire::GRANT, u32::from(cleared), key.word)?;
        if !cleared {
            return Err(self.fail());
        }
        Ok(())
    }

    pub(super) fn take(
        &mut self,
        key: Key,
        target_generation: u32,
        policy_generation: u32,
        epoch: u32,
        now: u64,
        word: u32,
    ) -> Result<(), Error> {
        self.scope(key, target_generation, policy_generation, epoch, now)?;
        self.expect(key, wire::TAKE, word, key.word)
    }

    pub(super) fn cancel(&mut self, key: Key) -> Result<(), Error> {
        self.echo(key, wire::CANCEL, 0)
    }

    pub(super) fn cancel_pending(&mut self) -> Result<usize, Error> {
        if let Some(key) = self.active()? {
            self.cancel(key)?;
            return Ok(1);
        }
        Ok(0)
    }

    pub(super) fn episode(&mut self, key: Key) -> Result<(u32, u32), Error> {
        let outcome = self.ask(key, wire::INSPECT, 0)?;
        let word = self.ask(key, wire::INSPECT, 1)?;
        Ok((outcome, word))
    }

    fn remember(&mut self, key: Key, outcome: u32) -> Result<(), Error> {
        self.echo(key, wire::CLOSE, outcome)?;
        if self.episode(key)? != (outcome, key.word) {
            return Err(self.fail());
        }
        Ok(())
    }

    /// Only a definite pre-enqueue refusal can terminate as unsent.
    pub(super) fn unsent(&mut self, key: Key) -> Result<(), Error> {
        self.remember(key, wire::UNSENT)
    }

    /// Record after L1 settlement. A missing episode never authorizes reissue.
    pub(super) fn close(&mut self, key: Key, success: bool) -> Result<(), Error> {
        self.remember(
            key,
            if success {
                wire::VERIFIED
            } else {
                wire::FAILED
            },
        )
    }

    pub(super) fn forget(&mut self, target: EntityId, generation: u32) -> Result<(), Error> {
        let control = self.control(peer(target)?);
        self.echo(control, wire::FORGET, generation)
    }

    /// A diagnostic exception to the outer stale-key filter, only on a
    /// fresh replacement with no possible live grant to consume.
    #[cfg(feature = "diagnostics")]
    pub(super) fn rejected_stale(&mut self, key: Key) -> bool {
        if self.next != 0 || self.generation <= key.generation || !self.slot.online() {
            return false;
        }
        let op = key.op(wire::TAKE, key.word);
        self.slot.call(op) == TaskExit::Returned(wire::refused(op))
            && self.slot.generation() == self.generation
            && self.slot.online()
    }
}
