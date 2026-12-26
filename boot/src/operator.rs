//! Read-only stopped-system status on the separate operator UART.
#![forbid(unsafe_code)]

use aios_kernel::{interlock::Counts, wake::Statistics};
use aios_runtime::continuity::Delivery;

pub fn new_loss(prior: Delivery, current: Delivery, counts: Counts) -> bool {
    !counts.stopped
        && counts.pending() == 0
        && counts.epoch == current.epoch
        && matches!(current.state, 1 | 2)
        && current.lanes != prior.lanes
        && current
            .lanes
            .iter()
            .any(|lane| lane.trace != 0 && lane.generation != 0 && matches!(lane.outcome, 1 | 2))
}

pub fn delivery(out: &mut impl Write, epoch: u32, d: Delivery) -> Result {
    let [q, p] = d.lanes;
    writeln!(
        out,
        "TX {} {} {} {} {} {} {} {} {}",
        epoch, d.epoch, d.state, q.trace, q.generation, q.outcome, p.trace, p.generation, p.outcome
    )
}
use core::fmt::{Result, Write};

/// No ordinary channel output and no payload/evidence contents.
pub fn status(
    out: &mut impl Write,
    epoch: u32,
    w: &Statistics,
    reports: u64,
    lost: u64,
    generation: u32,
    recovered: u64,
) -> Result {
    writeln!(
        out,
        "D5 {} 1 {} {} {} {} {} {} {} {} {}",
        epoch, w.serial, w.timer, w.ready, w.elapsed, w.late, reports, lost, generation, recovered
    )
}

pub fn may_rest(
    partial: bool,
    last: u64,
    last_wake: Option<u64>,
    observed: u64,
    flushed: bool,
) -> bool {
    flushed
        && observed > last
        && last_wake != Some(observed)
        && (!partial || observed.saturating_sub(last) > 64)
}

/// One early reserved poll per IRQ. Only an advancing timer can open the
/// next ordinary turn. Simultaneous readiness still gives control priority.
pub fn active(
    notice: aios_kernel::wake::Notice,
    primary: &mut aios_runtime::device_registry::Readiness,
    reserved: &mut aios_runtime::device_registry::Readiness,
) -> bool {
    let irq = notice.cause == aios_kernel::wake::Cause::Serial;
    primary.record(notice.primary, irq);
    reserved.record(notice.reserved, irq);
    notice.reserved
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_readiness_preserves_stop_and_does_not_double_credit() {
        use aios_kernel::wake::{Cause, Notice};
        let mut p = Default::default();
        let mut r = Default::default();
        for (primary, reserved) in [(true, false), (false, true), (true, true)] {
            assert_eq!(
                active(
                    Notice::sample(Cause::Serial, primary, reserved),
                    &mut p,
                    &mut r
                ),
                reserved
            );
        }
        assert!(!active(
            Notice::sample(Cause::Timer, true, true),
            &mut p,
            &mut r
        ));
        assert_eq!((p.interrupts, p.ready, r.interrupts, r.ready), (1, 1, 1, 1));
    }
    #[test]
    fn pending_word_and_backpressure_keep_periodic_fallback() {
        assert!(!may_rest(true, 5, None, 69, true));
        assert!(may_rest(true, 5, None, 70, true));
        assert!(!may_rest(false, 5, None, 5, true));
        assert!(!may_rest(false, 5, Some(6), 6, true));
        assert!(!may_rest(false, 5, None, 6, false));
        assert!(may_rest(false, 5, None, 6, true));
    }
    #[test]
    fn stopped_delivery_status_keeps_terminal_lanes_and_requires_a_fresh_error() {
        use aios_runtime::continuity::Settlement;
        let mut c = aios_kernel::Kernel::new().counts();
        let previous = Delivery::default();
        let mut incident = Delivery {
            epoch: c.epoch,
            state: 1,
            ..previous
        };
        assert!(!new_loss(previous, incident, c));
        incident.lanes[0] = Settlement {
            trace: 455,
            generation: 1,
            outcome: 1,
        };
        assert!(new_loss(previous, incident, c));
        assert!(!new_loss(incident, incident, c));
        let mut line = String::new();
        delivery(&mut line, 2, incident).unwrap();
        assert_eq!(line, "TX 2 1 1 455 1 1 0 0 0\n");
        incident.state = 3;
        assert!(!new_loss(previous, incident, c));
        incident.state = 2;
        assert!(new_loss(previous, incident, c));
        c.stopped = true;
        assert!(!new_loss(previous, incident, c));
        c.stopped = false;
        c.epoch += 1;
        assert!(!new_loss(previous, incident, c));
        c.epoch -= 1;
        c.accepted += 1;
        assert!(!new_loss(previous, incident, c));
        incident.lanes[1] = Settlement {
            trace: u64::MAX,
            generation: u32::MAX,
            outcome: 2,
        };
        line.clear();
        delivery(&mut line, u32::MAX, incident).unwrap();
        assert!(line.len() <= 192 && line.ends_with(" 2\n"));
    }
    #[test]
    fn bounded_status_has_an_unambiguous_layout() {
        let mut s = String::new();
        let w = Statistics {
            serial: 1,
            timer: 2,
            ready: 3,
            elapsed: 4,
            late: 5,
            retries: 6,
        };
        status(&mut s, 9, &w, 10, 11, 12, 13).unwrap();
        assert_eq!(s, "D5 9 1 1 2 3 4 5 10 11 12 13\n");
        s.clear();
        let n = u64::MAX;
        let w = Statistics {
            serial: n,
            timer: n,
            ready: n,
            elapsed: n,
            late: n,
            retries: n,
        };
        status(&mut s, u32::MAX, &w, n, n, u32::MAX, n).unwrap();
        assert!(s.len() <= 288);
    }
}
