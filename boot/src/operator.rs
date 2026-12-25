//! Read-only stopped-system status on the separate operator UART.
#![forbid(unsafe_code)]

use aios_kernel::wake::Statistics;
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

#[cfg(test)]
mod tests {
    use super::*;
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
