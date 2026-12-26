//! One typed channel into the private console. Host reference parsing is
//! unavailable here. A bad response takes this console out of service.
use super::Command;
use crate::{continuity::Error, domain as msg};
use aios_kernel::{
    arch::{Domain, Reserved, TaskExit},
    Kernel,
};

pub(in crate::continuity) struct Console {
    slot: Domain,
    staged: bool,
    pause: bool,
    // Last acknowledged projection, used to initialize a replacement. The
    // active page owns the transition and whether to dispatch a request.
    paused: bool,
}

impl Console {
    pub(in crate::continuity) fn new(slot: Domain) -> Result<Self, Error> {
        let mut console = Self {
            slot,
            staged: false,
            pause: false,
            paused: false,
        };
        console.begin()?;
        Ok(console)
    }

    pub(in crate::continuity) fn ready_for_turn(&mut self) -> bool {
        self.pause = true;
        self.slot.ready_for_turn()
    }

    pub(in crate::continuity) fn waited(&self) -> bool {
        !self.pause
    }

    fn begin(&mut self) -> Result<(), Error> {
        self.pause = false;
        self.staged = false;
        self.expect(
            msg::init(
                self.slot.generation(),
                cfg!(feature = "diagnostics"),
                self.paused,
            ),
            msg::READY,
        )
    }

    fn fail(&mut self) -> Error {
        self.slot.suspend();
        Error::Supervisor
    }

    fn ask(&mut self, word: u64) -> Result<u64, Error> {
        match self.slot.call_with_pause(word, &mut self.pause) {
            TaskExit::Returned(v) if v != 0 => Ok(v),
            _ => Err(self.fail()),
        }
    }

    fn expect(&mut self, word: u64, expected: u64) -> Result<(), Error> {
        if self.ask(word)? == expected {
            Ok(())
        } else {
            Err(self.fail())
        }
    }

    pub(in crate::continuity) fn offline(&self) -> bool {
        !self.slot.online()
    }

    pub(in crate::continuity) fn stage(&mut self, data: &[u8]) -> Result<Option<u8>, Error> {
        if self.staged || self.offline() {
            return Err(self.fail());
        }
        if data.is_empty() {
            return Ok(None);
        }
        self.expect(msg::stage(self.slot.generation(), data.len()), msg::MORE)?;
        let mut reply = msg::MORE;
        for bytes in data.chunks(8) {
            if reply != msg::MORE {
                return Err(self.fail());
            }
            let mut raw = [0; 8];
            raw[..bytes.len()].copy_from_slice(bytes);
            reply = self.ask(u64::from_le_bytes(raw))?;
        }
        #[cfg(feature = "diagnostics")]
        if let [b @ (b'j'..=b'v' | b'~')] = data {
            if reply == msg::RAW | (u64::from(*b) << 8) {
                return Ok(Some(*b));
            }
        }
        if reply != msg::STAGED {
            return Err(self.fail());
        }
        self.staged = true;
        Ok(None)
    }

    pub(in crate::continuity) fn decode(
        &mut self,
        tick: u64,
        worker: u32,
    ) -> Result<(Option<Command>, bool), Error> {
        if self.offline() {
            return Err(self.fail());
        }
        if !self.staged {
            return Ok((None, self.paused));
        }
        self.expect(msg::commit(worker), msg::TIME)?;
        let reply = self.ask(tick)?;
        self.staged = false;
        let paused = reply & msg::PAUSE_BIT != 0;
        let op = reply & !msg::PAUSE_BIT;
        let event = match op {
            33 if paused => Some(Command::Stop),
            82 if !paused => Some(Command::Resume),
            _ if paused != self.paused => return Err(self.fail()),
            msg::NONE => None,
            msg::REJECT => Some(Command::Reject),
            msg::PAUSED if paused => Some(Command::Paused),
            63 => Some(Command::Status),
            67 => Some(Command::Cancel),
            #[cfg(feature = "diagnostics")]
            70 | 88 => Some(Command::Stall(op == 88)),
            _ if !paused && op & 255 == msg::REQUEST && op >> 48 == 0 => {
                let lane = (op >> 8) as u8;
                if !(matches!(lane, b'Q' | b'P' | b'B')
                    || cfg!(feature = "diagnostics") && matches!(lane, b'F' | b'X' | b'T'))
                {
                    return Err(self.fail());
                }
                Some(Command::Request(lane, (op >> 16) as u32))
            }
            _ => return Err(self.fail()),
        };
        self.paused = paused;
        Ok((event, paused))
    }

    pub(in crate::continuity) fn clear(&mut self) -> Result<(), Error> {
        self.staged = false;
        if self.offline() {
            return Ok(());
        }
        self.expect(msg::clear(self.slot.generation()), msg::READY)
    }

    pub(in crate::continuity) fn replace_offline(
        &mut self,
        port: &Reserved,
        k: &Kernel,
        epoch: u32,
    ) -> bool {
        if !self.offline() {
            return true;
        }
        let old = self.slot.generation();
        if !port.replace(k, epoch, &mut self.slot) {
            return false;
        }
        if self.begin().is_err() || self.slot.call(msg::stage(old, 1)) != TaskExit::Returned(0) {
            self.slot.suspend();
            return false;
        }
        true
    }

    #[cfg(feature = "diagnostics")]
    pub(in crate::continuity) fn interrupt(&mut self, code: u8) -> bool {
        let hit = match code {
            b'j' => matches!(self.slot.interrupt(false), TaskExit::Fault { .. }),
            b'k' => {
                self.slot.suspend();
                true
            }
            b'l' => self.slot.interrupt(true) == TaskExit::Preempted,
            _ => false,
        };
        hit && self.slot.call(msg::clear(self.slot.generation())) == TaskExit::Unavailable
    }
}
