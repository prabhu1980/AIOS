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
    /// Admission only. Never run a service from the wait loop. A zero
    /// balance represents at least two periods spent in this five-period
    /// window. Allow three periods plus one IRQ for phase alignment.
    fn admit(
        &mut self,
        now: u64,
        pause: &mut bool,
        mut next_irq: impl FnMut() -> Option<u64>,
    ) -> Option<(u64, u8)> {
        if let Some(slice) = self.begin(now) {
            return Some((now, slice));
        }
        if now < self.last || self.remaining != 0 || !core::mem::take(pause) {
            return None;
        }
        let boundary = self.start.checked_add(5 * self.irq)?;
        for _ in 0..4 {
            let at = next_irq()?;
            if at <= self.last || at.checked_sub(now)? > 4 * self.irq {
                return None;
            }
            if at >= boundary {
                return Some((at, self.begin(at)?));
            }
            self.last = at;
        }
        None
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
        self.run(0, word, &mut false)
    }
    /// Foreground only. A caller may offer one pause across a group of
    /// calls. This never grants time or repeats an entered call.
    pub fn call_with_pause(&mut self, word: u64, pause: &mut bool) -> TaskExit {
        self.run(0, word, pause)
    }
    #[cfg(feature = "diagnostics")]
    pub fn interrupt(&mut self, overrun: bool) -> TaskExit {
        self.run(if overrun { 48 } else { 32 }, 0, &mut false)
    }
    fn run(&mut self, offset: u64, word: u64, pause: &mut bool) -> TaskExit {
        if !self.online {
            return TaskExit::Unavailable;
        }
        self.online = false;
        let mut first = None;
        let Some((begin, slice)) = self.budget.admit(crate::time::ticks(), pause, || {
            let irq = crate::time::irq_ticks();
            let start = *first.get_or_insert(irq);
            if !crate::arch::wake_armed() {
                return None;
            }
            // Running periodic timer only. Do not arm a stopped window,
            // touch either FIFO payload or refresh the watchdog.
            crate::arch::wait_after(irq);
            let after = crate::time::irq_ticks();
            if after <= irq || after.checked_sub(start)? > 4 {
                return None;
            }
            Some(crate::time::ticks())
        }) else {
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

    #[test]
    fn a_funded_or_unoffered_call_never_pauses() {
        let mut pause = true;
        for phase in 0..50 {
            for balance in 1..=20 {
                let mut b = Budget::new(10, 0).unwrap();
                b.remaining = balance;
                assert_eq!(
                    b.admit(phase, &mut pause, || panic!()),
                    Some((phase, if balance <= 10 { 1 } else { 2 }))
                );
                assert!(pause);
            }
        }
        let mut b = spent();
        assert_eq!(b.admit(20, &mut false, || panic!()), None);
        assert_eq!(b.admit(19, &mut pause, || panic!()), None);
        assert!(pause);
    }

    fn spent() -> Budget {
        let mut b = Budget::new(10, 0).unwrap();
        assert_eq!(b.begin(0), Some(2));
        assert_eq!(b.end(0, 20), Some(()));
        b
    }

    #[test]
    fn exhausted_entry_waits_once_and_preserves_charge_and_phase() {
        for phase in 20..50 {
            for first in 1..=10 {
                let mut b = spent();
                let mut pause = true;
                let mut irq = phase + first;
                let (entry, slice) = b
                    .admit(phase, &mut pause, || {
                        let t = irq;
                        irq += 10;
                        Some(t)
                    })
                    .unwrap();
                assert!((50..60).contains(&entry));
                assert_eq!(slice, 2);
                assert_eq!(
                    (b.start, b.charged, b.remaining, pause),
                    (50, 20, 20, false)
                );
                assert_eq!(b.end(entry, entry + 20), Some(()));
                assert_eq!(b.admit(entry + 20, &mut pause, || panic!()), None);
                assert_eq!((b.charged, b.remaining), (40, 0));
            }
        }
    }

    #[test]
    fn failed_or_interrupted_wait_cannot_dispatch_or_restore_funding() {
        for times in [&[20][..], &[21, 20], &[30, 31, 32, 33, 50], &[40], &[]] {
            let mut next = times.iter().copied();
            let mut b = spent();
            let mut pause = true;
            assert_eq!(b.admit(20, &mut pause, || next.next()), None);
            assert_eq!((pause, b.charged, b.remaining, b.start), (false, 20, 0, 0));
        }
        let mut b = Budget::new(10, u64::MAX - 30).unwrap();
        b.end(u64::MAX - 30, u64::MAX - 10).unwrap();
        assert_eq!(b.admit(u64::MAX, &mut true, || panic!()), None);
    }

    #[test]
    fn a_late_wake_cannot_start_work_outside_the_time_bound() {
        let mut b = spent();
        assert_eq!(b.admit(23, &mut true, || Some(64)), None);
        assert_eq!((b.start, b.charged, b.remaining), (0, 20, 0));
        let mut b = spent();
        assert_eq!(b.admit(23, &mut true, || Some(63)), Some((63, 2)));
        assert_eq!((b.start, b.charged, b.remaining), (50, 20, 20));
        b.end(63, 70).unwrap();
        assert_eq!((b.charged, b.remaining), (27, 13));
    }
}
