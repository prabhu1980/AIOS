//! No approval or transfer crosses an operator poll.
#[cfg(any(test, target_os = "uefi"))]
use super::Service;
use super::{Command, Kernel};

pub(super) struct Request {
    epoch: u32,
    generation: u32,
    observed: u64,
    lane: u8,
    word: u32,
}

impl Request {
    #[cfg(any(test, target_os = "uefi"))]
    pub(super) fn new(k: &Kernel, generation: u32, observed: u64, lane: u8, word: u32) -> Self {
        Self {
            epoch: k.counts().epoch,
            generation,
            observed,
            lane,
            word,
        }
    }

    pub(super) fn resume(&self, k: &Kernel, generation: u32, now: u64) -> Command {
        let c = k.counts();
        if c.stopped
            || c.epoch != self.epoch
            || self.generation != generation
            || now <= self.observed
            || now - self.observed > aios_manomaya::MAX_SMRTI_AGE_TICKS
        {
            return Command::Reject;
        }
        Command::Request(self.lane, self.word)
    }
}

#[cfg(target_os = "uefi")]
impl Service {
    pub(super) fn ready_for_turn(&mut self, port: &mut crate::device_registry::Console) -> bool {
        // One bounded opportunity per protected service per ordinary turn,
        // shared across both lanes. Driver RX and TX share their own pause.
        self.mind.pause = true;
        self.policy.ready_for_turn()
            && self.mind.slot.ready_for_turn()
            && self.console.ready_for_turn()
            && port.ready_for_turn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_decode_has_no_authority_and_is_taken_once() {
        let mut k = Kernel::new();
        let mut s = Service::start(&mut k).unwrap();
        s.held_command = Some(Request::new(&k, s.generation, 1, b'B', 7));
        assert_eq!(k.counts().issued, 0);
        let mut out = String::new();
        s.pulse(&mut k, 2, || panic!("second read"), &mut out)
            .unwrap();
        assert_eq!((k.counts().issued, k.counts().completed), (2, 2));
        assert_eq!(out.matches("REPLY lane=").count(), 2);
        assert!(s.held_command.is_none());
        s.pulse(&mut k, 3, || None, &mut out).unwrap();
        assert_eq!(k.counts().issued, 2);
        s.held_command = Some(Request::new(&k, s.generation, 3, b'Q', 9));
        s.withheld(4).unwrap();
        assert!(s.held_command.is_none());
        s.pulse(&mut k, 5, || None, &mut out).unwrap();
        assert_eq!(k.counts().issued, 2);
    }

    #[test]
    fn deferred_decode_rejects_stale_clock_worker_and_epoch() {
        let k = Kernel::new();
        let req = || Request::new(&k, 1, 10, b'Q', 3);
        let limit = 10 + aios_manomaya::MAX_SMRTI_AGE_TICKS;
        assert_eq!(req().resume(&k, 1, limit), Command::Request(b'Q', 3));
        for (gen, now) in [(1, 9), (1, 10), (2, 11), (1, limit + 1)] {
            assert_eq!(req().resume(&k, gen, now), Command::Reject);
        }
        let mut other = req();
        other.epoch = other.epoch.saturating_add(1);
        assert_eq!(other.resume(&k, 1, 11), Command::Reject);
    }
}
