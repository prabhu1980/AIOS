//! Invoke a worker only after its own receipt matches. A return is evidence
//! for a response. The parent still must settle the exact pending request.
use super::{Error, Pending, Response, Supervisor, Transfer, CLIENT, PEER, WORKER};
use crate::workloads::{TaskOp, Workers};
use aios_contracts::IpcOp;
use aios_kernel::{arch::TaskExit, Kernel};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TaskFailure {
    Fault(u64, u64),
    Preempted,
    Unavailable,
    Late,
    ExpiredPulse,
    Invalid,
}

impl TaskFailure {
    pub(super) fn reason(self) -> &'static str {
        match self {
            Self::Fault(..) => "fault",
            Self::Preempted => "preempted",
            Self::Unavailable => "unavailable",
            Self::Late | Self::ExpiredPulse => "late",
            Self::Invalid => "invalid",
        }
    }
}

// A returned number is eligible for a Pong only inside the live heartbeat
// window. A late computation cannot turn a timed-out request into a success.
pub(super) fn invoke(
    workers: &mut Workers,
    slot: usize,
    op: TaskOp,
    input: u64,
    issued: u64,
) -> Result<u64, TaskFailure> {
    let expired = || {
        cfg!(target_os = "uefi")
            && aios_kernel::time::irq_ticks().saturating_sub(issued)
                > aios_vijnanamaya::pramana::HEARTBEAT_TIMEOUT
    };
    if expired() {
        return Err(TaskFailure::Late);
    }
    match workers.call(slot, op, input) {
        TaskExit::Fault { code, address } => Err(TaskFailure::Fault(code, address)),
        TaskExit::Preempted => Err(TaskFailure::Preempted),
        TaskExit::Unavailable => Err(TaskFailure::Unavailable),
        TaskExit::Returned(_) if expired() => Err(TaskFailure::Late),
        TaskExit::Returned(n)
            if op == TaskOp::Run && input.checked_add(1 + slot as u64) == Some(n) =>
        {
            Ok(n)
        }
        TaskExit::Returned(_) => Err(TaskFailure::Invalid),
    }
}

impl Pending {
    // A worker can only act on a request actually received from L1.
    pub(super) fn respond(
        &self,
        b: &mut Supervisor,
        k: &mut Kernel,
        workers: &mut Workers,
        op: TaskOp,
    ) -> Result<Response, Error> {
        if !k.caller_is_live(self.caller) {
            return Err(Error::Correlation);
        }
        let received = self.request.receive(b, k)?;
        let slot = match received.destination {
            WORKER => 0,
            PEER => 1,
            _ => return Err(Error::Correlation),
        };
        let outcome = match invoke(workers, slot, op, received.word, self.issued_at) {
            Ok(result) => Ok(Transfer::issue(
                b,
                k,
                received.destination,
                CLIENT,
                IpcOp::Pong,
                result,
                self.seq,
            )?),
            Err(reason) => Err(reason),
        };
        Ok(Response {
            request_trace: received.flow.trace_id,
            outcome,
        })
    }
}
