//! UEFI has no local fallback for a failed domain.
use super::{Error, Health, Service, CLIENT, PEER, WORKER};
#[cfg(target_os = "uefi")]
use aios_kernel::arch::{Domain, Reserved, TaskExit};
use aios_vijnanamaya::domain as msg;

pub(super) struct Policy {
    #[cfg(target_os = "uefi")]
    slot: Domain,
    #[cfg(target_os = "uefi")]
    pause: bool,
    #[cfg(not(target_os = "uefi"))]
    state: [u64; 64],
}
impl Policy {
    #[cfg(target_os = "uefi")]
    pub(super) fn live(&self) -> bool {
        self.slot.online()
    }
    pub(super) fn refuse(&mut self) -> Error {
        #[cfg(target_os = "uefi")]
        self.slot.suspend();
        #[cfg(not(target_os = "uefi"))]
        {
            self.state[0] = 0;
        }
        Error::Supervisor
    }
    #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
    pub(super) fn suspend(&mut self) {
        self.slot.suspend();
    }
    pub(super) fn new(#[cfg(target_os = "uefi")] slot: Domain) -> Result<Self, Error> {
        let mut p = Self {
            #[cfg(target_os = "uefi")]
            slot,
            #[cfg(target_os = "uefi")]
            pause: false,
            #[cfg(not(target_os = "uefi"))]
            state: [0; 64],
        };
        p.begin()?;
        Ok(p)
    }
    pub(super) fn generation(&self) -> u32 {
        #[cfg(target_os = "uefi")]
        {
            self.slot.generation()
        }
        #[cfg(not(target_os = "uefi"))]
        {
            1
        }
    }
    #[cfg(target_os = "uefi")]
    pub(super) fn ready_for_turn(&mut self) -> bool {
        self.pause = true;
        self.slot.ready_for_turn()
    }
    #[cfg(target_os = "uefi")]
    pub(super) fn waited(&self) -> bool {
        !self.pause
    }
    fn begin(&mut self) -> Result<(), Error> {
        #[cfg(target_os = "uefi")]
        {
            self.pause = false;
        }
        let g = self.generation();
        if self.ask(msg::init(g))? != msg::READY {
            return Err(Error::Admission);
        }
        for id in [CLIENT, WORKER, PEER] {
            if self.ask(msg::admit(g, id.0, 64))? != msg::ADMIT {
                return Err(Error::Admission);
            }
        }
        Ok(())
    }
    pub(super) fn ask(&mut self, op: u64) -> Result<u64, Error> {
        #[cfg(target_os = "uefi")]
        match self.slot.call_with_pause(op, &mut self.pause) {
            TaskExit::Returned(n) if n != 0 => Ok(n),
            _ => {
                self.slot.suspend();
                Err(Error::Supervisor)
            }
        }
        #[cfg(not(target_os = "uefi"))]
        match msg::invoke(op, &mut self.state) {
            0 => Err(Error::Supervisor),
            v => Ok(v),
        }
    }
}

#[cfg(all(test, not(target_os = "uefi")))]
mod tests {
    use super::*;
    use aios_kernel::Kernel;

    #[test]
    fn wrong_private_generation_withholds_an_ordinary_request() {
        let mut k = Kernel::new();
        let mut service = Service::start(&mut k).unwrap();
        let before = k.counts();
        service.policy.state[0] = msg::init(2);
        let mut log = String::new();
        assert_eq!(
            service.request(&mut k, &mut log, b'B', 42),
            Err(Error::Supervisor)
        );
        assert_eq!((k.pending_len(WORKER), k.pending_len(PEER)), (0, 0));
        assert_eq!(k.counts(), before);
        assert!(log.is_empty());
        service.policy = Policy::new().unwrap();
        assert_eq!(service.select(b'B'), Ok(msg::B));
    }
}
impl Service {
    pub(super) fn select(&mut self, lane: u8) -> Result<u64, Error> {
        #[cfg(not(target_os = "uefi"))]
        let busy = self.mind.focus().normal_count() != 0 || self.mind.focus().has_override();
        #[cfg(target_os = "uefi")]
        let busy = self.mind.busy()?;
        let message = msg::request(
            self.policy.generation(),
            lane,
            self.paused,
            self.health == Health::Ready,
            self.dispatch[1].fault().is_none(),
            self.dispatch[0].permits(&self.b, self.generation),
            self.dispatch[1].permits(&self.b, 1),
            busy,
            self.b.credits(CLIENT),
            self.b.credits(WORKER),
            self.b.credits(PEER),
        );
        self.policy.ask(message)
    }

    #[cfg(target_os = "uefi")]
    pub fn offline(&self) -> bool {
        !self.policy.slot.online() || !self.mind.slot.online() || self.console.offline()
    }

    #[cfg(target_os = "uefi")]
    pub fn replace_offline(
        &mut self,
        port: &Reserved,
        k: &aios_kernel::Kernel,
        epoch: u32,
    ) -> bool {
        if !self.policy.slot.online() {
            let previous = self.policy.generation();
            if !port.replace(k, epoch, &mut self.policy.slot) {
                return false;
            }
            if self.policy.begin().is_err()
                || self.policy.slot.call(msg::heartbeat(previous, true, true))
                    != TaskExit::Returned(0)
            {
                self.policy.slot.suspend();
                return false;
            }
        }
        if !self.mind.slot.online() {
            let prior = self.mind.slot.generation();
            if !port.replace(k, epoch, &mut self.mind.slot)
                || self.mind.reset().is_err()
                || self.mind.slot.generation() <= prior
            {
                self.mind.slot.suspend();
                return false;
            }
            #[cfg(feature = "diagnostics")]
            if let Some(key) = self.old {
                if !self.mind.rejected_stale(key) {
                    self.mind.slot.suspend();
                    return false;
                }
                self.old = None;
            }
        }
        self.console.replace_offline(port, k, epoch)
            && self.console.clear().is_ok()
            && !self.offline()
    }

    #[cfg(all(target_os = "uefi", feature = "diagnostics"))]
    pub(super) fn interrupt_policy(&mut self, code: u8) -> Result<(), Error> {
        use super::TaskOp;
        use core::fmt::Write;
        // Authorize a single fixed peer check before losing the supervisor.
        if self.select(b'P')? != msg::P {
            return Err(Error::Evidence);
        }
        let generation = self.policy.generation();
        let slot = &mut self.policy.slot;
        let kind = match code {
            b'j' if matches!(slot.interrupt(false), TaskExit::Fault { .. }) => "terminate",
            b'k' => {
                slot.suspend();
                "suspend"
            }
            b'l' if slot.interrupt(true) == TaskExit::Preempted => "overrun",
            _ => return Err(Error::Evidence),
        };
        if slot.call(msg::heartbeat(generation, true, true)) != TaskExit::Unavailable
            || self.workers.call(1, TaskOp::Run, 40) != TaskExit::Returned(42)
        {
            return Err(Error::Evidence);
        }
        let mut out = crate::device_registry::ResponseBuffer::new();
        writeln!(
            out,
            "DOMAIN layer=2 kind={} gen={} peer=42",
            kind, generation
        )?;
        aios_kernel::serial::write(core::str::from_utf8(out.bytes()).map_err(|_| Error::Output)?);
        Ok(())
    }
}
