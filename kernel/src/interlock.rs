//! Single-core ordinary issue boundary and bounded independent receipt store.
//! Only a holder of the separate boot dispatch right can reopen the latch.
#![forbid(unsafe_code)]
use crate::Kernel;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Permit {
    serial: u64,
    epoch: u32,
    bank: u64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Receipt(Permit);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub epoch: u32,
    pub stopped: bool,
    pub accepted: u64,
    pub issued: u64,
    pub completed: u64,
    pub failed: u64,
}
impl Counts {
    pub fn pending(self) -> u64 {
        self.accepted - self.completed - self.failed
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Entry {
    Empty,
    Ready(Permit),
    Sent(Receipt),
}

pub(crate) struct Gate {
    counts: Counts,
    entries: [Entry; 2],
    seal: u64,
}
impl Gate {
    pub(crate) const fn new() -> Self {
        Self {
            counts: Counts {
                epoch: 1,
                stopped: false,
                accepted: 0,
                issued: 0,
                completed: 0,
                failed: 0,
            },
            entries: [Entry::Empty; 2],
            seal: 0,
        }
    }
    pub(crate) fn closed(&self) -> bool {
        self.counts.stopped
    }
    #[cfg(any(test, target_os = "uefi", feature = "diagnostics"))]
    pub(crate) fn stop(&mut self) {
        if !self.closed() {
            self.counts.stopped = true;
            // Zero permanently seals a bank that has exhausted the epoch space.
            self.counts.epoch = self.counts.epoch.checked_add(1).unwrap_or(0);
            for e in &mut self.entries {
                if matches!(e, Entry::Ready(_)) {
                    *e = Entry::Empty;
                    self.counts.failed += 1;
                }
            }
        }
    }
    #[cfg(any(test, target_os = "uefi"))]
    pub(crate) fn resume(&mut self, epoch: u32, ready: bool) -> bool {
        if !self.closed()
            || epoch == 0
            || epoch != self.counts.epoch
            || !ready
            || self.counts.pending() != 0
        {
            return false;
        }
        self.counts.stopped = false;
        true
    }
}

impl Kernel {
    #[cfg(all(feature = "diagnostics", not(target_os = "uefi")))]
    pub fn test_close(&mut self) {
        self.gate.stop();
    }
    pub fn counts(&self) -> Counts {
        self.gate.counts
    }
    pub fn accept(&mut self) -> Option<Permit> {
        let g = &mut self.gate;
        if g.closed() {
            return None;
        }
        let n = g.counts.accepted.checked_add(1)?;
        let e = g.entries.iter_mut().find(|e| **e == Entry::Empty)?;
        if g.seal == 0 {
            g.seal = crate::vitality::fresh_seal()?;
        }
        let p = Permit {
            serial: n,
            epoch: g.counts.epoch,
            bank: g.seal,
        };
        *e = Entry::Ready(p);
        g.counts.accepted = n;
        Some(p)
    }
    /// Only a definitely unissued request can be cancelled. Once sent,
    /// settlement needs the actual receipt even across an epoch change.
    pub fn cancel_unissued(&mut self, p: Permit) -> bool {
        let g = &mut self.gate;
        let Some(e) = g.entries.iter_mut().find(|e| **e == Entry::Ready(p)) else {
            return false;
        };
        *e = Entry::Empty;
        g.counts.failed += 1;
        true
    }
    pub fn issue(&mut self, p: Permit) -> Option<Receipt> {
        let g = &mut self.gate;
        if g.closed() || g.counts.epoch != p.epoch {
            return None;
        }
        let e = g.entries.iter_mut().find(|e| **e == Entry::Ready(p))?;
        let receipt = Receipt(p);
        *e = Entry::Sent(receipt);
        g.counts.issued += 1;
        Some(receipt)
    }
    /// A historical receipt is valid across stop. It permits no new work.
    pub fn finish(&mut self, r: Receipt, success: bool) -> bool {
        let g = &mut self.gate;
        let Some(e) = g.entries.iter_mut().find(|e| **e == Entry::Sent(r)) else {
            return false;
        };
        *e = Entry::Empty;
        if success {
            g.counts.completed += 1
        } else {
            g.counts.failed += 1
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn committed_stop_withholds_one_and_tracks_one_until_real_receipt() {
        let mut k = Kernel::new();
        let q = k.accept().unwrap();
        let p = k.accept().unwrap();
        assert_eq!(k.accept(), None);
        let r = k.issue(p).unwrap();
        assert_eq!(k.issue(p), None);
        k.gate.stop();
        k.gate.stop();
        assert_eq!(
            k.counts(),
            Counts {
                epoch: 2,
                stopped: true,
                accepted: 2,
                issued: 1,
                completed: 0,
                failed: 1
            }
        );
        assert_eq!(k.issue(q), None);
        assert_eq!(k.accept(), None);
        assert!(!k.gate.resume(2, true));
        assert!(k.finish(r, true));
        assert!(!k.finish(r, true));
        assert!(!k.gate.resume(1, true));
        assert!(!k.gate.resume(2, false));
        assert!(k.gate.resume(2, true));
        assert_eq!(k.issue(q), None);
        let next = k.accept().unwrap();
        let new = k.issue(next).unwrap();
        assert_ne!(new, r);
        assert!(!k.finish(r, false));
        assert!(k.finish(new, true));
        assert_eq!(
            (
                k.counts().completed,
                k.counts().failed,
                k.counts().pending()
            ),
            (2, 1, 0)
        );
    }
    #[test]
    fn definite_rejection_releases_only_its_unissued_reservation() {
        let mut k = Kernel::new();
        let a = k.accept().unwrap();
        let b = k.accept().unwrap();
        let r = k.issue(b).unwrap();
        assert!(!k.cancel_unissued(b));
        assert!(k.cancel_unissued(a));
        assert!(!k.cancel_unissued(a));
        assert!(k.issue(a).is_none());
        assert_eq!((k.counts().failed, k.counts().pending()), (1, 1));
        assert!(k.finish(r, true));
        assert_eq!(k.counts().pending(), 0);
    }
    #[test]
    fn epochs_and_receipts_cannot_wrap_or_cross_banks() {
        let mut a = Kernel::new();
        let mut b = Kernel::new();
        let pa = a.accept().unwrap();
        let pb = b.accept().unwrap();
        assert!(a.issue(pb).is_none());
        let ra = a.issue(pa).unwrap();
        let rb = b.issue(pb).unwrap();
        assert!(!a.finish(rb, true));
        assert!(a.finish(ra, true));
        a.gate.counts.epoch = u32::MAX;
        a.gate.stop();
        assert!(!a.gate.resume(0, true));
        assert!(a.gate.closed());
        b.gate.counts.accepted = u64::MAX;
        assert!(b.accept().is_none());
    }
}
