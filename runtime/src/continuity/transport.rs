//! A mailbox receipt is valid only for its own issued operation.
//! The parent service alone updates client sequence numbers and settles work.
use super::{Error, Supervisor, BAND, CLIENT};
use aios_contracts::{
    CadenceBand, DiscernmentGate, DiscernmentVerdict, EffectorKind, EntityId, FlowMeta, IpcMessage,
    IpcOp, Signal, SignalKind,
};
use aios_kernel::{CallerContext, Kernel};
use aios_manomaya::{EffectError, EffectScope, IntentProposal, KarmendriyaPort};
use core::num::NonZeroU32;

#[derive(Clone, Copy)]
pub(super) struct Transfer {
    from: EntityId,
    to: EntityId,
    op: IpcOp,
    word: u64,
    trace: u64,
}

impl Transfer {
    pub(super) fn destination(&self) -> EntityId {
        self.to
    }
    pub(super) fn trace(&self) -> u64 {
        self.trace
    }
    pub(super) fn word(&self) -> u64 {
        self.word
    }

    pub(super) fn issue(
        b: &mut Supervisor,
        k: &mut Kernel,
        from: EntityId,
        to: EntityId,
        op: IpcOp,
        word: u64,
        seq: u64,
    ) -> Result<Self, Error> {
        let (_, capability) = b.caller(from).ok_or(Error::Admission)?;
        let msg = IpcMessage {
            capability,
            from,
            to,
            op,
            flow: FlowMeta::new(BAND, seq, from),
            stream: None,
            word,
        };
        // L1 assigns the actual mailbox trace independently of the decision number.
        let trace = b
            .spanda_send(k, msg, NonZeroU32::MIN)
            .map_err(|_| Error::Transport)?;
        Ok(Self {
            from,
            to,
            op,
            word,
            trace,
        })
    }
    pub(super) fn verify(self, s: Signal) -> Result<Signal, Error> {
        if s.flow.source_entity != self.from
            || s.destination != self.to
            || s.kind != SignalKind::Ipc(self.op)
            || s.flow.trace_id != self.trace
            || s.flow.cadence_band != BAND
            || s.word != self.word
            || s.stream.is_some()
        {
            return Err(Error::Correlation);
        }
        Ok(s)
    }
    pub(super) fn receive(self, b: &mut Supervisor, k: &mut Kernel) -> Result<Signal, Error> {
        self.verify(b.spanda_recv(k, self.to).map_err(|_| Error::Transport)?)
    }
}

pub(super) struct Port<'a> {
    b: &'a mut Supervisor,
    k: &'a mut Kernel,
    target: EntityId,
    recipient: CallerContext,
    generation: u64,
    issued: Option<(Transfer, aios_kernel::interlock::Receipt)>,
}

pub(super) fn can_exchange(b: &Supervisor, k: &Kernel, id: EntityId) -> bool {
    b.caller(id).is_some_and(|(caller, cap)| {
        k.check_capability(
            caller,
            cap,
            aios_contracts::Rights::SEND.union(aios_contracts::Rights::RECV),
        )
    })
}

impl<'a> Port<'a> {
    pub(super) fn new(
        b: &'a mut Supervisor,
        k: &'a mut Kernel,
        target: EntityId,
        recipient: CallerContext,
        generation: u64,
    ) -> Self {
        Self {
            b,
            k,
            target,
            recipient,
            generation,
            issued: None,
        }
    }

    pub(super) fn into_transfer(self) -> Option<(Transfer, aios_kernel::interlock::Receipt)> {
        self.issued
    }
}

impl KarmendriyaPort for Port<'_> {
    fn recheck(&self, p: &IntentProposal, scope: &EffectScope) -> DiscernmentVerdict {
        if p.entity != CLIENT
            || p.effector != EffectorKind::Vak
            || p.cost != 1
            || p.band != BAND
            || self.issued.is_some()
            || scope.subject_generation != 1
            || scope.target != self.target
            || scope.target_generation != self.generation
            || self.b.caller(self.target).map(|v| v.0) != Some(self.recipient)
            || !can_exchange(self.b, self.k, self.target)
            || !can_exchange(self.b, self.k, CLIENT)
            || self.b.is_quarantined(self.target)
            || self.b.awaiting_probe(self.target)
        {
            return DiscernmentVerdict::Veto;
        }
        self.b.discern(&p.as_request())
    }
    fn speak(
        &mut self,
        entity: EntityId,
        band: CadenceBand,
        seq: u64,
        word: u64,
    ) -> Result<(), EffectError> {
        if entity != CLIENT || band != BAND || self.issued.is_some() {
            return Err(EffectError::PortRejected);
        }
        // Reserve receipt storage before handoff. In this foreground the
        // synchronous send either enqueues once or returns a definite refusal.
        let permit = self.k.accept().ok_or(EffectError::PortRejected)?;
        let Ok(transfer) =
            Transfer::issue(self.b, self.k, entity, self.target, IpcOp::Ping, word, seq)
        else {
            self.k.cancel_unissued(permit);
            return Err(EffectError::PortRejected);
        };
        let receipt = self.k.issue(permit).ok_or(EffectError::PortRejected)?;
        self.issued = Some((transfer, receipt));
        Ok(())
    }
    fn route(&mut self, _: EntityId, _: CadenceBand, _: u64, _: u64) -> Result<(), EffectError> {
        Err(EffectError::PortRejected)
    }
    fn spawn(&mut self, _: EntityId, _: u64) -> Result<EntityId, EffectError> {
        Err(EffectError::PortRejected)
    }
}
