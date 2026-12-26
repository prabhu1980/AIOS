//! A settlement can outlive its failed console turn. Keep only the latest
//! affected identities, never the payload, grant or a way to replay work.
use super::{Error, Kernel, Service};
use crate::device_registry::Console;
use aios_vijnanamaya::d5::{Outcome, Reason};
use core::fmt::{self, Write};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settlement {
    pub trace: u64,
    pub generation: u32,
    /// 0 absent, 1 completed, 2 failed.
    pub outcome: u8,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Delivery {
    /// Interlock epoch at settlement, before any later operator stop.
    pub epoch: u32,
    /// 0 none, 1 unsent, 2 submission unconfirmed, 3 local receipt only.
    pub state: u8,
    /// Fixed Q, P order regardless of completion order.
    pub lanes: [Settlement; 2],
}

/// D5 reports follow terminal order. Operator readback follows lane order.
#[derive(Default)]
pub(super) struct Outputs {
    turn: Delivery,
    first: usize,
    pub(super) interrupted: bool,
}

impl Outputs {
    pub(super) fn settle(&mut self, epoch: u32, peer: bool, id: (u64, u32), failed: bool) {
        let lane = usize::from(peer);
        if self.first().trace == 0 {
            self.turn.epoch = epoch;
            self.first = lane;
        }
        self.turn.lanes[lane] = Settlement {
            trace: id.0,
            generation: id.1,
            outcome: if failed { 2 } else { 1 },
        };
    }

    pub(super) fn first(&self) -> Settlement {
        self.turn.lanes[self.first]
    }

    pub(super) fn secondary(&self) -> u64 {
        self.turn.lanes[1 - self.first].trace
    }

    pub(super) fn finish(&mut self, last: &mut Delivery, reason: Reason, outcome: Outcome) {
        if self.first().trace != 0 && (self.interrupted || outcome != Outcome::Transmitted) {
            self.turn.state = match (reason, outcome) {
                (Reason::Output, _) => 1,
                (_, Outcome::Transmitted) => 3,
                _ => 2,
            };
            *last = self.turn;
        }
        *self = Self::default();
    }
}

/// Stop writing on the first formatter failure. Let every already accepted
/// lane settle and report its own terminal outcome before returning the error.
pub(super) struct Render<'a, W> {
    pub(super) writer: &'a mut W,
    pub(super) failed: bool,
}
impl<W: Write> Write for Render<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        if !self.failed && self.writer.write_str(s).is_err() {
            self.failed = true;
        }
        Ok(())
    }
}

impl Service {
    /// Bounded, read-only evidence, independent of the lossy telemetry queue.
    pub fn last_delivery(&self) -> Delivery {
        self.history.last_delivery
    }

    pub(super) fn finish_console(
        &mut self,
        k: &mut Kernel,
        port: &mut Console,
        sample: impl FnOnce() -> u64,
        bytes: &[u8],
        pulse: Result<(), Error>,
    ) -> Result<u64, Error> {
        let outputs = &self.history.outputs;
        if outputs.first().trace != 0 {
            #[cfg(target_os = "uefi")]
            let live = self.policy.live() && !port.offline();
            #[cfg(not(target_os = "uefi"))]
            let live = true;
            let state = k.counts();
            // Only a complete turn or a fully rendered Q with a refused P
            // may reach the authorized transmitter. Keep its original epoch.
            if (pulse.is_err() && !outputs.interrupted)
                || !bytes.ends_with(b"\n")
                || state.stopped
                || state.epoch != outputs.turn.epoch
                || !live
            {
                self.output_failure(k);
                return pulse.and(Err(Error::Output));
            }
            // Submit once. The original service error survives a failed TX.
            // The independent delivery record retains the local outcome.
            return pulse.and(self.send_output(k, port, sample, bytes));
        }
        pulse?;
        self.send_output(k, port, sample, bytes)
    }
}
