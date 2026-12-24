//! Boot owns the separate UART and two fixed invocation rights. The ordinary
//! console never receives either. User images see one word, never a pointer.
#![forbid(unsafe_code)]
use aios_kernel::{
    arch::Reserved,
    time::{ticks, Calibration},
    Kernel,
};
use aios_runtime::{continuity::Service, device_registry::Console};
use core::fmt::{self, Write};

struct Output {
    bytes: [u8; 192],
    len: usize,
    sent: usize,
}
impl Write for Output {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let end = self.len.checked_add(s.len()).ok_or(fmt::Error)?;
        self.bytes
            .get_mut(self.len..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}
pub struct Control {
    port: Reserved,
    clock: Calibration,
    out: Output,
    latch: u64,
    isolated: bool,
    last: u64,
}
impl Control {
    pub fn new(port: Reserved, clock: Calibration) -> Self {
        Self {
            port,
            clock,
            out: Output {
                bytes: [0; 192],
                len: 0,
                sent: 0,
            },
            latch: 0,
            isolated: false,
            last: 0,
        }
    }
    fn us(&self, start: u64, end: u64) -> u64 {
        self.clock
            .nanoseconds(end.saturating_sub(start))
            .unwrap_or(u64::MAX)
            / 1000
    }

    fn flush(&mut self) {
        // Count through actual first-byte acceptance, even if TX was busy.
        for _ in 0..192 {
            if self.out.sent >= self.out.len || !self.port.write(self.out.bytes[self.out.sent]) {
                break;
            }
            if self.out.sent == 0 {
                let delay = self.us(self.latch, ticks());
                let _ = writeln!(self.out, " {delay}");
            }
            self.out.sent += 1;
        }
    }

    fn execute(&mut self, k: &mut Kernel, s: &mut Service, device: &mut Console, word: u64) -> u8 {
        let op = word as u8;
        let epoch = (word >> 8) as u32;
        let held = k.pinned() != 0;
        match op {
            b'!' => self.port.stop(k),
            b'?' => {}
            b'+' | b'K' | b'R' if self.port.decide(k, op, epoch, !self.isolated, held) => {
                if op == b'R' && (s.offline() || device.offline()) {
                    if !s.replace_offline(&self.port, k, epoch)
                        || !device.replace_offline(&self.port, k, epoch)
                    {
                        return b'X';
                    }
                    self.isolated = s.under_pressure();
                }
                #[cfg(feature = "diagnostics")]
                if op == b'R' && s.under_pressure() {
                    if !s.recover_pressure(k) {
                        return b'X';
                    }
                    s.clear_pressure();
                    self.isolated = false;
                }
                #[cfg(feature = "diagnostics")]
                if op == b'K' && !s.settle_pressure(k) {
                    return b'X';
                }
            }
            _ => return b'X',
        }
        op
    }

    /// Single-core admission point. No ordinary dispatch runs during this
    /// method. A stopped system still drains time and the reserved channel.
    pub fn poll(
        &mut self,
        k: &mut Kernel,
        s: &mut Service,
        device: &mut Console,
        now: u64,
    ) -> bool {
        let stopped = k.counts().stopped;
        self.isolated |= s.under_pressure() || s.offline() || device.offline();
        // A resume receipt must never precede the disposal of old input.
        let mut drained = true;
        if stopped || self.isolated {
            for i in 0..32 {
                if aios_kernel::serial::try_read_byte().is_none() {
                    break;
                }
                if i == 31 {
                    drained = false
                }
            }
        }
        self.flush();
        for _ in 0..16 {
            let Some(byte) = self.port.read() else { break };
            let seen = ticks();
            if now.saturating_sub(self.last) > 64 {
                // A partial old epoch can never be completed by a later session.
                let _ = self.port.decode(b'?');
            }
            self.last = now;
            let word = self.port.decode(byte).unwrap_or(88);
            let word = if byte == b'!' { u64::from(b'!') } else { word };
            if word == 0 {
                continue;
            }
            // A full notification channel cannot postpone a stop. All other
            // commands are single-flight, so a lost acknowledgement is queried.
            if self.out.sent < self.out.len && byte != b'!' {
                continue;
            }
            let op = if word as u8 == b'+' && !drained {
                b'X'
            } else {
                self.execute(k, s, device, word)
            };
            self.latch = ticks();
            let elapsed = self.us(seen, self.latch);
            let c = k.counts();
            if self.out.sent == self.out.len {
                self.out.len = 0;
                self.out.sent = 0;
                let _ = write!(
                    self.out,
                    "{} {} {} {} {} {} {} {} {} {} {} {}",
                    char::from(op),
                    c.epoch,
                    u8::from(c.stopped),
                    u8::from(!self.isolated),
                    c.accepted,
                    c.completed,
                    c.failed,
                    c.pending(),
                    c.issued,
                    k.pinned(),
                    u8::from(s.under_pressure()),
                    elapsed
                );
                self.flush();
            }
            break;
        }
        if stopped || k.counts().stopped || self.isolated {
            if s.withheld(now).is_err() {
                self.port.stop(k);
                self.isolated = true;
            }
            #[cfg(feature = "diagnostics")]
            if s.under_pressure() && !k.counts().stopped && !s.pressure_step() {
                self.port.stop(k);
            }
            return true;
        }
        false
    }
}
