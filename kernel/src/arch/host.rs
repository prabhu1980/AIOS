//! Host stubs so kernel logic can be unit-tested.

use core::sync::atomic::{AtomicU64, Ordering};

static TICKS: AtomicU64 = AtomicU64::new(1);

pub fn init() {}

pub fn serial_write(_text: &str) {}

pub fn read_ticks() -> u64 {
    TICKS.fetch_add(1, Ordering::Relaxed)
}
