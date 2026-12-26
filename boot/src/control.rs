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
    bytes: [u8; 288],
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
    last_wake: Option<u64>,
    partial: bool,
    telemetry: bool,
    reports: u64,
    wake: aios_kernel::wake::Statistics,
    primary: aios_runtime::device_registry::Readiness,
    reserved: aios_runtime::device_registry::Readiness,
}
impl Control {
    pub fn new(port: Reserved, clock: Calibration) -> Self {
        Self {
            port,
            clock,
            out: Output {
                bytes: [0; 288],
                len: 0,
                sent: 0,
            },
            latch: 0,
            isolated: false,
            last: 0,
            last_wake: None,
            partial: false,
            telemetry: false,
            reports: 0,
            wake: aios_kernel::wake::Statistics::default(),
            primary: Default::default(),
            reserved: Default::default(),
        }
    }

    /// Extend only settled, independently stopped windows. Never defer an
    /// incomplete control word, in-flight receipt, or response transmission.
    pub fn wait(&mut self, k: &Kernel, observed: u64) -> bool {
        use aios_kernel::wake::{Cause, Window, MAX_PERIODS};
        let c = k.counts();
        if !c.stopped && !self.isolated && self.last_wake != Some(observed) {
            let n = self.port.wait_active(k, observed);
            if crate::operator::active(n, &mut self.primary, &mut self.reserved) {
                self.last_wake = Some(observed);
                return true;
            }
            // On ordinary readiness only the authorized L4 turn may read
            // the FIFO. A retry or a spurious wake cannot mint a turn.
            aios_kernel::arch::wait_after(observed);
            return false;
        }
        if c.stopped && !self.isolated && k.pinned() == 0 && self.wake.late == 0 {
            let start = ticks();
            let ready = crate::operator::may_rest(
                self.partial,
                self.last,
                self.last_wake,
                observed,
                self.out.sent == self.out.len,
            );
            let by = start.saturating_add(self.clock.per_irq().saturating_mul(MAX_PERIODS));
            if let Some(window) = Window::stopped(c, ready, start, by, self.clock) {
                let cause = self.port.wait_stopped(k, observed, window);
                if cause == Cause::Retry {
                    aios_kernel::arch::wait_after(observed);
                }
                self.wake.record(cause, window, ticks());
                if matches!(cause, Cause::Serial | Cause::Ready) {
                    // Always give the ordinary timer a turn after any input.
                    self.last_wake = Some(observed);
                    return true;
                }
                return false;
            }
        }
        aios_kernel::arch::wait_after(observed);
        false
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
            if self.out.sent == 0 && !self.telemetry {
                let delay = self.us(self.latch, ticks());
                let _ = writeln!(self.out, " {delay}");
            }
            self.out.sent += 1;
        }
    }

    pub fn stop_for_output(&self, k: &mut Kernel) {
        self.port.stop(k);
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
        advance: bool,
    ) -> bool {
        // The D5 producer never waits for this reader. Count each
        // accepted report once and bound our cost by the FIFO capacity.
        while s.next_report().is_some() {
            self.reports = self.reports.saturating_add(1);
        }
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
            if matches!(byte, b'@' | b'#' | b'$' | b'%') && stopped && self.out.sent == self.out.len
            {
                // A read-only status request cannot complete an old epoch.
                let _ = self.port.decode(b'?');
                self.partial = false;
                self.out.len = 0;
                self.out.sent = 0;
                self.telemetry = true;
                if byte == b'%' {
                    let _ = crate::operator::delivery(
                        &mut self.out,
                        k.counts().epoch,
                        s.last_delivery(),
                    );
                    self.flush();
                    break;
                }
                if byte == b'$' {
                    let _ = writeln!(
                        self.out,
                        "P1 {} {} {} {} {}",
                        k.counts().epoch,
                        self.primary.interrupts,
                        self.primary.ready,
                        self.reserved.interrupts,
                        self.reserved.ready
                    );
                    self.flush();
                    break;
                }
                if byte == b'#' {
                    let (trace, failed, probed) = s.last_incident();
                    let _ = writeln!(
                        self.out,
                        "K5 {} {} {} {} {}",
                        k.counts().epoch,
                        trace,
                        failed,
                        probed,
                        self.wake.retries
                    );
                    self.flush();
                    break;
                }
                let (loss, generation, recovered) = s.observer_counts();
                let lost = loss
                    .missing
                    .saturating_add(loss.regressed)
                    .saturating_add(loss.overflow);
                let _ = crate::operator::status(
                    &mut self.out,
                    k.counts().epoch,
                    &self.wake,
                    self.reports,
                    lost,
                    generation,
                    recovered,
                );
                self.flush();
                break;
            }
            let word = self.port.decode(byte).unwrap_or(88);
            let word = if byte == b'!' { u64::from(b'!') } else { word };
            self.partial = word == 0;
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
                self.telemetry = false;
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
            if advance && s.withheld(now).is_err() {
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
