//! Physical line activity is independent of command interpretation.
//! Never retain payloads. An empty read alone cannot close a partial line.
#![forbid(unsafe_code)]

#[derive(Default)]
pub struct LineActivity {
    partial: bool,
}

impl LineActivity {
    pub const fn new() -> Self {
        Self { partial: false }
    }

    /// Call only on a successfully granted receive. On replacement leave
    /// a partial line pending until a delimiter is actually observed.
    pub fn receive(&mut self, bytes: &[u8]) {
        if let Some(b) = bytes.last() {
            self.partial = !matches!(b, b'\r' | b'\n');
        }
    }

    pub fn settled(&self) -> bool {
        !self.partial
    }
}

/// Per-channel counts over active waits. One observation is a readiness
/// notification, never a byte count, read permit or completion receipt.
#[derive(Default)]
pub struct Readiness {
    pub interrupts: u64,
    pub ready: u64,
}

impl Readiness {
    pub fn record(&mut self, available: bool, distinct_irq: bool) {
        if available {
            let slot = if distinct_irq {
                &mut self.interrupts
            } else {
                &mut self.ready
            };
            *slot = slot.saturating_add(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn count_only_witnessed_readiness() {
        let mut p = Readiness::default();
        p.record(false, true);
        p.record(false, false);
        p.record(true, false);
        assert_eq!((p.interrupts, p.ready), (0, 1));
        p.ready = u64::MAX;
        p.record(true, true);
        p.record(true, false);
        assert_eq!((p.interrupts, p.ready), (1, u64::MAX));
    }
    #[test]
    fn split_input_and_discard_state_survive_empty_samples() {
        for bytes in [
            b"Q00000007\n".as_slice(),
            b"malformed data\r",
            b"!discard\n",
        ] {
            for i in 1..bytes.len() {
                let mut rx = LineActivity::new();
                rx.receive(&bytes[..i]);
                rx.receive(&[]);
                assert!(!rx.settled());
                rx.receive(&bytes[i..]);
                assert!(rx.settled());
            }
        }
        let mut rx = LineActivity::new();
        rx.receive(b"\nQ");
        assert!(!rx.settled());
    }
}
