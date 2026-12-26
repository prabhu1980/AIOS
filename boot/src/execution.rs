//! The boot owner exercises the same public process ABI used by services.
#![forbid(unsafe_code)]
use aios_kernel::{
    arch::{Image, ProcessBank},
    process::{Error, Id, ProcessStop, Receipt},
    time::Calibration,
};
use core::fmt::Write;

pub const QUANTUM: u32 = 4;
pub const PERIOD: u32 = 20;

struct Probe<'a> {
    bank: &'a mut ProcessBank,
    limit: u64,
    max_over: u64,
    #[cfg(feature = "diagnostics")]
    rejection: Option<(u64, u64)>,
}

impl Probe<'_> {
    fn observe(&mut self, r: Receipt) -> Result<ProcessStop, Error> {
        self.max_over = self.max_over.max(r.overshoot);
        if r.elapsed == 0 || r.overshoot > self.limit {
            #[cfg(feature = "diagnostics")]
            {
                self.rejection = Some((r.elapsed, r.allowance));
            }
            return Err(Error::Clock);
        }
        Ok(r.stop)
    }

    fn next(&mut self, id: Id) -> Result<ProcessStop, Error> {
        for _ in 0..64 {
            match self.bank.run(id) {
                Ok(r) => return self.observe(r),
                Err(Error::Budget) => aios_kernel::idle_once(),
                Err(e) => return Err(e),
            }
        }
        Err(Error::Budget)
    }

    fn complete(&mut self, id: Id) -> Result<ProcessStop, Error> {
        for _ in 0..8 {
            let stop = self.next(id)?;
            if stop != ProcessStop::Preempted {
                return Ok(stop);
            }
        }
        Err(Error::State)
    }
}

fn require(ok: bool) -> Result<(), Error> {
    ok.then_some(()).ok_or(Error::State)
}

#[inline(never)]
pub fn qualify(
    bank: &mut ProcessBank,
    code: [Image; 2],
    clock: Calibration,
    out: &mut impl Write,
    #[cfg(feature = "diagnostics")] fixture: Image,
) -> Result<(), Error> {
    let mut p = Probe {
        bank,
        max_over: 0,
        #[cfg(feature = "diagnostics")]
        rejection: None,
        limit: clock.per_irq().checked_mul(4).ok_or(Error::Clock)?,
    };
    require(p.bank.create(code[0], code[0].len(), 0) == Err(Error::Bounds))?;
    let ids = [
        p.bank.create(code[0], 0, 10)?,
        p.bank.create(code[1], 0, 20)?,
        p.bank.create(code[0], 0, 30)?,
    ];
    require(
        ids.map(Id::slot) == [0, 1, 2] && p.bank.create(code[0], 0, 0) == Err(Error::Capacity),
    )?;
    for (id, expected) in ids.into_iter().zip([11, 22, 31]) {
        require(
            p.complete(id)? == ProcessStop::Exited(expected) && p.bank.inspect(id)?.charged > 0,
        )?;
        p.bank.reclaim(id)?;
    }
    writeln!(out, "K3_READY slots=3 exits=3 q={QUANTUM} t={PERIOD}")
        .map_err(|_| Error::Platform)?;
    #[cfg(feature = "diagnostics")]
    if let Err(error) = p.exercise(fixture, clock, out) {
        // Preserve the rejection. Only report after leaving the timed path.
        if error == Error::Clock {
            match p.rejection {
                Some((elapsed, allowance)) => {
                    let _ = writeln!(out, "K3_CLOCK receipt elapsed={elapsed} allowance={allowance} max_over={} limit={}", p.max_over, p.limit);
                }
                None => {
                    let _ = writeln!(
                        out,
                        "K3_CLOCK counter-or-arithmetic max_over={} limit={}",
                        p.max_over, p.limit
                    );
                }
            }
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(feature = "diagnostics")]
fn arithmetic(stage: &str) -> Error {
    aios_kernel::serial::writeln(stage);
    Error::Clock
}

#[cfg(feature = "diagnostics")]
impl Probe<'_> {
    #[inline(never)]
    fn exercise(
        &mut self,
        image: Image,
        clock: Calibration,
        out: &mut impl Write,
    ) -> Result<(), Error> {
        use ProcessStop::*;
        let ids = [
            self.bank.create(image, 0, 11)?,
            self.bank.create(image, 0, 22)?,
            self.bank.create(image, 0, 33)?,
        ];
        for id in ids {
            require(self.next(id)? == Preempted && self.bank.wake(id) == Err(Error::State))?;
        }
        for i in [2, 0, 1] {
            let id = ids[i];
            require(self.complete(id)? == Blocked([12, 23, 34][i]))?;
            require(
                self.bank.run(id) == Err(Error::State)
                    && self.bank.reclaim(id) == Err(Error::State),
            )?;
        }
        for i in [1, 0, 2] {
            let id = ids[i];
            let prior = self.bank.inspect(id)?;
            self.bank.wake(id)?;
            require(
                self.bank.wake(id) == Err(Error::State)
                    && self.bank.inspect(id)?.remaining == prior.remaining,
            )?;
            require(
                self.complete(id)? == Exited([13, 24, 35][i])
                    && self.bank.inspect(id)?.charged > prior.charged,
            )?;
            self.bank.reclaim(id)?;
        }
        self.faults(image)?;
        self.exhaust(image, clock)?;
        self.recycle(image, out)?;
        let faults = if cfg!(target_arch = "aarch64") { 2 } else { 1 };
        let ns = clock
            .nanoseconds(self.max_over)
            .ok_or_else(|| arithmetic("K3_CLOCK convert"))?;
        writeln!(out,"K3_PROCESS preempted=3 blocked=3 resumed=3 cycles=1000 stale=1000 faults={} denied=2 max_over={} limit={} ns={}",faults,self.max_over,self.limit,ns).map_err(|_| Error::Platform)
    }

    /// Keep at most three processes live and retain only a bounded set of
    /// charges. A charge covers all entries until exit, excluding waits,
    /// allocation, reclamation, sorting and serial output.
    #[inline(never)]
    fn recycle(&mut self, image: Image, out: &mut impl Write) -> Result<(), Error> {
        let mut charges = [0u32; 1000];
        let mut visits = [0u32; 3];
        for (batch, chunk) in charges.chunks_mut(3).enumerate() {
            if batch % 10 == 0 {
                aios_kernel::watchdog::pet();
            }
            let first = (batch * 3 + 1) as u64;
            let mut ids = [self.bank.create(image, 1, first)?; 3];
            for (i, id) in ids[..chunk.len()].iter_mut().enumerate().skip(1) {
                *id = self.bank.create(image, 1, first + i as u64)?;
            }
            for (i, sample) in chunk.iter_mut().enumerate() {
                let id = ids[i];
                require(
                    id.slot() == i
                        && self.complete(id)? == ProcessStop::Exited(first + i as u64 + 1),
                )?;
                *sample = self
                    .bank
                    .inspect(id)?
                    .charged
                    .try_into()
                    .map_err(|_| arithmetic("K3_CLOCK charge"))?;
                visits[i] += 1;
                self.bank.reclaim(id)?;
                require(self.bank.run(id) == Err(Error::Stale))?;
            }
        }
        charges.sort_unstable();
        require(visits == [334, 333, 333] && charges[0] != 0)?;
        // Nearest rank in 1,000 samples, reporting native counter units.
        writeln!(
            out,
            "K3_CHARGE unit=ticks n=1000 slots={},{},{} p50={} p99={} p999={} max={}",
            visits[0], visits[1], visits[2], charges[499], charges[989], charges[998], charges[999]
        )
        .map_err(|_| Error::Platform)
    }

    fn faults(&mut self, image: Image) -> Result<(), Error> {
        #[cfg(target_arch = "x86_64")]
        let faults = [(2, 6)];
        #[cfg(target_arch = "aarch64")]
        let faults = [(2, 0x3c), (4, 7)];
        for (entry, expected) in faults {
            let id = self.bank.create(image, entry, 0)?;
            let ProcessStop::Fault { code, .. } = self.complete(id)? else {
                return Err(Error::Platform);
            };
            #[cfg(target_arch = "aarch64")]
            let code = code >> 26;
            require(code == expected && self.bank.run(id) == Err(Error::State))?;
            self.bank.reclaim(id)?;
        }
        Ok(())
    }

    fn exhaust(&mut self, image: Image, clock: Calibration) -> Result<(), Error> {
        use aios_kernel::time::ticks;
        let id = self.bank.create(image, 3, 0)?;
        // Align an overrun test with a fresh period so replacement cannot
        // accidentally cross a boundary and legitimately acquire new credit.
        let start = self.bank.inspect(id)?.period_start;
        let period = clock
            .per_irq()
            .checked_mul(PERIOD.into())
            .ok_or_else(|| arithmetic("K3_CLOCK period"))?;
        let now = ticks();
        let edge = now
            .checked_add(
                period
                    - now
                        .checked_sub(start)
                        .ok_or_else(|| arithmetic("K3_CLOCK origin"))?
                        % period,
            )
            .ok_or_else(|| arithmetic("K3_CLOCK edge"))?;
        for _ in 0..64 {
            if ticks() >= edge {
                break;
            }
            aios_kernel::idle_once();
        }
        require(ticks() >= edge)?;
        for _ in 0..8 {
            match self.bank.run(id) {
                Ok(r) => require(self.observe(r)? == ProcessStop::Preempted)?,
                Err(Error::Budget) => {
                    let used = self.bank.inspect(id)?;
                    require(used.remaining == 0 && used.charged > 0)?;
                    self.bank.revoke(id)?;
                    self.bank.reclaim(id)?;
                    let new = self.bank.create(image, 1, 0)?;
                    require(
                        new.slot() == id.slot()
                            && new.generation() > id.generation()
                            && self.bank.run(id) == Err(Error::Stale)
                            && self.bank.run(new) == Err(Error::Budget)
                            && self.bank.inspect(new)?.period_start == used.period_start,
                    )?;
                    self.bank.revoke(new)?;
                    return self.bank.reclaim(new);
                }
                Err(e) => return Err(e),
            }
        }
        Err(Error::Budget)
    }
}
