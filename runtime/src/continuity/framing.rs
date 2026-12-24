//! A bounded parser. It cannot dispatch work, issue approvals or mutate service state.
//! Stop takes effect on the byte itself and discards the rest of the same line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Request(u8, u32),
    Stop,
    Cancel,
    Resume,
    Status,
    Reject,
    #[cfg(target_os = "uefi")]
    Paused,
    #[cfg(any(test, feature = "diagnostics"))]
    Stall(bool),
}

#[cfg(target_os = "uefi")]
mod remote;
#[cfg(target_os = "uefi")]
pub(super) use remote::Console;

#[cfg(not(target_os = "uefi"))]
#[derive(Default)]
pub(super) struct Console {
    data: [u8; 9],
    len: usize,
    discard: bool,
    after_stop: bool,
    started: u64,
    generation: u32,
}

#[cfg(not(target_os = "uefi"))]
impl Console {
    pub(super) fn push(&mut self, byte: u8, now: u64, generation: u32) -> Option<Command> {
        if byte == b'!' {
            self.len = 0;
            self.discard = false;
            self.after_stop = true;
            return Some(Command::Stop);
        }
        if self.after_stop {
            self.after_stop = !matches!(byte, b'\n' | b'\r');
            return None;
        }
        if self.len == 0 {
            self.started = now;
            self.generation = generation;
        } else if now.saturating_sub(self.started) > aios_manomaya::MAX_SMRTI_AGE_TICKS
            || self.generation != generation
        {
            self.discard = true;
        }
        if byte != b'\n' && byte != b'\r' {
            if self.len == self.data.len() {
                self.discard = true;
            } else {
                self.data[self.len] = byte;
                self.len += 1;
            }
            return None;
        }
        let frame = &self.data[..self.len];
        self.len = 0;
        if core::mem::take(&mut self.discard) {
            return Some(Command::Reject);
        }
        Some(match frame {
            b"" => return None,
            b"?" => Command::Status,
            b"C" => Command::Cancel,
            b"R" => Command::Resume,
            #[cfg(any(test, feature = "diagnostics"))]
            b"F" | b"X" => Command::Stall(frame == b"X"),
            [lane, digits @ ..]
                if (matches!(lane, b'Q' | b'P' | b'B')
                    || cfg!(any(test, feature = "diagnostics"))
                        && matches!(lane, b'F' | b'X' | b'T'))
                    && digits.len() == 8
                    && digits.iter().all(u8::is_ascii_hexdigit) =>
            {
                let n = digits
                    .iter()
                    .fold(0, |n, b| (n << 4) | (*b as char).to_digit(16).unwrap_or(0));
                Command::Request(*lane, n)
            }
            _ => Command::Reject,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_age_is_inclusive_and_generation_cannot_cross_a_partial_frame() {
        let age = aios_manomaya::MAX_SMRTI_AGE_TICKS;
        for (elapsed, generation, outcome) in [
            (age, 4, Command::Request(b'Q', 0xabcdef01)),
            (age + 1, 4, Command::Reject),
            (0, 5, Command::Reject),
        ] {
            let mut c = Console::default();
            for &byte in b"QABCDef01" {
                assert_eq!(c.push(byte, 10, 4), None);
            }
            assert_eq!(c.push(b'\r', 10 + elapsed, generation), Some(outcome));
            assert_eq!(c.push(b'\n', 10 + elapsed, generation), None);
        }
    }

    #[test]
    fn stop_remains_available_while_discarding_an_overflow() {
        let mut c = Console::default();
        for _ in 0..100 {
            assert_eq!(c.push(b'X', 1, 1), None);
        }
        assert_eq!(c.push(b'!', 1, 1), Some(Command::Stop));
        for &byte in b"R\r\n" {
            assert_eq!(c.push(byte, 2, 1), None);
        }
        assert_eq!(c.push(b'?', 3, 2), None);
        assert_eq!(c.push(b'\n', 3, 2), Some(Command::Status));
    }
}
