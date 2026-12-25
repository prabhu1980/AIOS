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

#[cfg(test)]
mod tests {
    use super::*;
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
