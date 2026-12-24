//! Read-only console view. It can neither change authorization nor settle work.
use super::{Error, Health, Service, BACKUP, CLIENT, PEER, WORKER};
use aios_kernel::Kernel;
use core::fmt::Write;

impl Service {
    pub(super) fn status(&mut self, k: &Kernel, out: &mut impl Write) -> Result<(), Error> {
        #[cfg(not(target_os = "uefi"))]
        let focused =
            self.mind.focus().normal_count() + usize::from(self.mind.focus().has_override());
        #[cfg(target_os = "uefi")]
        let focused = usize::from(self.mind.busy()?);
        let samples = self.samples.unwrap_or_default();
        let queued: usize = [CLIENT, WORKER, PEER, BACKUP]
            .into_iter()
            .map(|id| k.pending_len(id))
            .sum();
        let reason = match self.health {
            Health::Ready if self.generation == 1 => "ok",
            Health::Ready => "restarted",
            Health::Withheld { .. } => "stalled",
            Health::Recovering { .. } | Health::Retiring => "recovering",
            Health::Contained => "contained",
        };
        writeln!(
            out,
            concat!(
                "STATUS tick={} paused={} holders={} caps={} streams={} queued={} outstanding={} ",
                "credits={} completed={} quiet={} wakes={} gen={} reason={} missed={} focus={} ",
                "origin={} captured={} late={} max_batch={} lost={} clock={} failed={} frames={} pinned={}"
            ),
            self.tick,
            u8::from(self.paused),
            k.holder_slots_in_use(),
            k.capability_slots_in_use(),
            k.stream_slots_in_use(),
            queued,
            self.outstanding(),
            self.b.credits(CLIENT),
            self.completed,
            self.quiet,
            self.wakes,
            self.generation,
            reason,
            self.missed,
            focused,
            samples.start,
            samples.captured,
            samples.late,
            samples.max_batch,
            if self.samples.is_some() {
                self.tick - samples.start - samples.captured
            } else {
                0
            },
            if self.samples.is_some() {
                "irq"
            } else {
                "fixture"
            },
            self.failed,
            k.frames_in_use(),
            k.pinned(),
        )?;
        Ok(())
    }
}
