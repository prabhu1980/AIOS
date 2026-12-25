//! Fault and witness handling. Only the request owner settles a request.
use super::transport::can_exchange;
use super::{invoke, Error, Health, Service, TaskFailure, Transfer, PEER, WORKER};
use crate::workloads::TaskOp;
use aios_contracts::{EntityId, IpcOp, LadderOutcome};
use aios_kernel::Kernel;
use aios_vijnanamaya::execution::FaultRecord;
use core::fmt::Write;

impl Service {
    // Refrain from renewing only the faulting identity. L2 reclaims its
    // capability and holder at expiry. P has no independent replacement.
    pub(super) fn stop_task(
        &mut self,
        out: &mut impl Write,
        entity: EntityId,
        failure: TaskFailure,
        fatal: bool,
    ) -> Result<(), Error> {
        let generation = self.generation(entity);
        let (code, address) = match failure {
            TaskFailure::Fault(code, address) => (code, address),
            _ => (0, 0),
        };
        let slot = usize::from(entity == PEER);
        if !self.dispatch[slot].report(FaultRecord {
            entity,
            generation,
            code,
            location: address,
            tick: self.tick,
        }) {
            return Err(Error::Correlation);
        }
        if entity == WORKER {
            self.health = Health::Withheld {
                fatal,
                earliest: self.tick.saturating_add(30),
            };
            writeln!(
                out,
                "STALLED tick={} gen={} code={} address={}",
                self.tick, generation, code, address
            )?;
        }
        Ok(())
    }

    pub(super) fn recover(&mut self, k: &mut Kernel, out: &mut impl Write) -> Result<(), Error> {
        use aios_vijnanamaya::domain as msg;
        let witness = self.dispatch[1].fault().is_none() && can_exchange(&self.b, k, PEER);
        match self.policy.ask(msg::recovery(
            self.policy.generation(),
            witness,
            self.b.credits(PEER),
        ))? {
            msg::CONTAIN => {
                self.health = Health::Contained;
                writeln!(out, "CONTAINED gen={} tick={}", self.generation, self.tick)?;
                return Ok(());
            }
            msg::DEFER => return Ok(()),
            msg::PROBE if witness => (),
            _ => return Err(self.policy.refuse()),
        }
        match self
            .b
            .request_recovery(k, &mut self.worker, &mut self.fallback)
        {
            LadderOutcome::Waiting { .. } => (),
            LadderOutcome::AwaitingProbe => {
                if !self.workers.reset(0) {
                    return self.retire_probe(out, TaskFailure::Unavailable);
                }
                let challenge = self.tick;
                let ping = Transfer::issue(
                    &mut self.b,
                    k,
                    PEER,
                    WORKER,
                    IpcOp::Ping,
                    challenge,
                    self.tick,
                )?;
                let input = ping.receive(&mut self.b, k)?;
                #[cfg(any(test, feature = "diagnostics"))]
                let op = core::mem::replace(&mut self.probe_op, TaskOp::Run);
                #[cfg(not(any(test, feature = "diagnostics")))]
                let op = TaskOp::Run;
                let value = match invoke(&mut self.workers, 0, op, input.word, challenge) {
                    Ok(value) => value,
                    Err(reason) => return self.retire_probe(out, reason),
                };
                let pong =
                    Transfer::issue(&mut self.b, k, WORKER, PEER, IpcOp::Pong, value, self.tick)?;
                let reply = pong.receive(&mut self.b, k)?;
                if !self
                    .b
                    .confirm_restart(k, &mut self.worker, reply, pong.trace(), challenge + 1)
                    || self.worker.generation() <= self.generation
                {
                    return self.retire_probe(out, TaskFailure::Invalid);
                }
                self.generation = self.worker.generation();
                if !self.dispatch[0].resume(self.generation) {
                    return Err(Error::Recovery);
                }
                self.health = Health::Ready;
                self.replaced(k);
                writeln!(out, "RECOVERED gen={} tick={}", self.generation, self.tick)?;
            }
            LadderOutcome::Contained => {
                self.health = Health::Contained;
                writeln!(out, "CONTAINED gen={} tick={}", self.generation, self.tick)?;
            }
            _ => return Err(Error::Recovery),
        }
        Ok(())
    }

    fn retire_probe(&mut self, out: &mut impl Write, reason: TaskFailure) -> Result<(), Error> {
        // Never advertise the provisional generation. L2 will revoke it at
        // heartbeat expiry while the independent lane remains available.
        self.health = Health::Retiring;
        writeln!(
            out,
            "PROBE_FAILED gen={} reason={} tick={}",
            self.worker.generation(),
            reason.reason(),
            self.tick
        )?;
        Ok(())
    }
}
