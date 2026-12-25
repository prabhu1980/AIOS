//! Bounded service entry points. The budget belongs to a physical slot.
//! Time includes trap, interrupt and return overhead between the two reads.
#![forbid(unsafe_code)]

#[cfg(target_os = "uefi")]
use super::{target, Image, Reserved, TaskExit};

struct Budget {
    irq: u64,
    start: u64,
    last: u64,
    remaining: u64,
    charged: u64,
}
impl Budget {
    fn new(irq: u64, now: u64) -> Option<Self> {
        if irq == 0 || irq.checked_mul(5).is_none() {
            return None;
        }
        Some(Self {
            irq,
            start: now,
            last: now,
            remaining: 2 * irq,
            charged: 0,
        })
    }
    fn advance(&mut self, now: u64) -> Option<u64> {
        let period = self.irq * 5;
        now.checked_sub(self.last)?;
        let elapsed = now.checked_sub(self.start)?;
        self.last = now;
        if elapsed >= period {
            self.start = now - elapsed % period;
            self.remaining = 2 * self.irq;
        }
        Some(now - self.start)
    }
    fn begin(&mut self, now: u64) -> Option<u8> {
        self.advance(now)?;
        // A fixed-window rollover is not a service deadline. Clipping here
        // lets a single coincident IRQ cut off even a fully funded call.
        // When credit covers the old window's suffix, end charges the part
        // after rollover against the next window. Never grant spent credit.
        (self.remaining != 0).then(|| self.remaining.div_ceil(self.irq) as u8)
    }
    fn end(&mut self, begin: u64, now: u64) -> Option<()> {
        if begin != self.last || now <= begin {
            return None;
        }
        let since = self.advance(now)?;
        self.remaining = self.remaining.saturating_sub(since.min(now - begin));
        self.charged = self.charged.saturating_add(now - begin);
        Some(())
    }
}

#[cfg(target_os = "uefi")]
pub struct Domain {
    slot: usize,
    generation: u32,
    image: Image,
    online: bool,
    budget: Budget,
}

#[cfg(target_os = "uefi")]
impl Reserved {
    /// No shared or duplicate right. Slots zero through three stay outside
    /// this service pool, even when every other slot is offline.
    pub fn install(
        &mut self,
        slot: usize,
        image: Image,
        clock: crate::time::Calibration,
    ) -> Option<Domain> {
        if !(4..8).contains(&slot) || image.len() != 256 || self.1 & (1 << slot) != 0 {
            return None;
        }
        let budget = Budget::new(clock.per_irq(), crate::time::ticks())?;
        if !target::reset_task(slot, image) {
            return None;
        }
        self.1 |= 1 << slot;
        Some(Domain {
            slot,
            image,
            budget,
            generation: 1,
            online: true,
        })
    }
    pub fn replace(&self, k: &crate::Kernel, epoch: u32, d: &mut Domain) -> bool {
        let c = k.counts();
        let Some(generation) = d.generation.checked_add(1) else {
            return false;
        };
        if d.online
            || !c.stopped
            || epoch == 0
            || c.epoch != epoch
            || self.1 & (1 << d.slot) == 0
            || !target::reset_task(d.slot, d.image)
        {
            return false;
        }
        d.generation = generation;
        d.online = true;
        true
    }
}
#[cfg(target_os = "uefi")]
impl Domain {
    pub fn generation(&self) -> u32 {
        self.generation
    }
    pub fn online(&self) -> bool {
        self.online
    }
    pub fn suspend(&mut self) {
        self.online = false;
    }
    pub fn call(&mut self, word: u64) -> TaskExit {
        self.run(0, word)
    }
    #[cfg(feature = "diagnostics")]
    pub fn interrupt(&mut self, overrun: bool) -> TaskExit {
        self.run(if overrun { 48 } else { 32 }, 0)
    }
    fn run(&mut self, offset: u64, word: u64) -> TaskExit {
        if !self.online {
            return TaskExit::Unavailable;
        }
        self.online = false;
        let begin = crate::time::ticks();
        let Some(slice) = self.budget.begin(begin) else {
            return TaskExit::Unavailable;
        };
        let exit = target::domain_call(self.slot, offset, word, slice);
        if self.budget.end(begin, crate::time::ticks()).is_none() {
            return TaskExit::Unavailable;
        }
        self.online = matches!(exit, TaskExit::Returned(_));
        exit
    }
}

#[cfg(test)]
mod tests {
    use super::Budget;
    #[test]
    fn relaunch_cannot_refill_and_crossing_a_period_charges_both_windows() {
        let mut b = Budget::new(10, 51).unwrap();
        assert_eq!(b.begin(51), Some(2));
        assert_eq!(b.end(51, 72), Some(()));
        assert_eq!(b.begin(90), None);
        assert_eq!(b.begin(100), None);
        assert_eq!(b.begin(101), Some(2));
        assert!(b.end(101, 110).is_some());
        assert_eq!(b.begin(149), Some(2));
        assert!(b.end(149, 156).is_some());
        assert_eq!((b.remaining, b.charged, b.start), (15, 37, 151));
        assert_eq!(b.begin(155), None);
        assert_eq!(b.begin(156), Some(2));
        assert_eq!(b.end(156, 156), None);
        assert!(Budget::new(u64::MAX, 0).is_none());
    }

    #[test]
    fn timer_phase_cannot_shorten_a_funded_slice_or_restore_spent_credit() {
        for phase in 0..50 {
            for balance in 0..=20 {
                let mut b = Budget::new(10, 0).unwrap();
                b.remaining = balance;
                let expected = match balance {
                    0 => None,
                    1..=10 => Some(1),
                    _ => Some(2),
                };
                assert_eq!(b.begin(phase), expected);
                assert_eq!((b.remaining, b.charged), (balance, 0));
            }
        }
    }

    #[test]
    fn rollover_charges_the_new_window_once_including_a_late_return() {
        for begin in 40..50 {
            for after in 0..=21 {
                let mut b = Budget::new(10, 0).unwrap();
                assert_eq!(b.begin(begin), Some(2));
                assert_eq!(b.end(begin, 50 + after), Some(()));
                assert_eq!(b.start, 50);
                assert_eq!(b.charged, 50 + after - begin);
                assert_eq!(b.remaining, 20_u64.saturating_sub(after));
                assert_eq!(b.begin(50 + after).is_none(), after >= 20);
            }
        }
    }
}
