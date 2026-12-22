//! Typed capability IPC messages.

use crate::capability::CapabilityHandle;
use crate::entity::EntityId;
use crate::flow::FlowMeta;
use crate::signal::{Signal, SignalKind};
use crate::stream::SignalHandle;

/// IPC opcode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum IpcOp {
    /// Liveness request.
    Ping = 1,
    /// Liveness reply.
    Pong = 2,
    /// Publish an introspection report.
    PublishIntrospection = 3,
    /// Persist a user-durable record.
    PersistRecord = 4,
    /// Inject a controlled fault.
    InjectFault = 5,
    /// Ask for health.
    HealthCheck = 6,
    /// Report healthy.
    HealthOk = 7,
    /// Supervisor restart request.
    Restart = 8,
}

/// Capability IPC message: handle plus signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IpcMessage {
    /// Capability that authorizes the send.
    pub capability: CapabilityHandle,
    /// Sender.
    pub from: EntityId,
    /// Receiver.
    pub to: EntityId,
    /// Opcode.
    pub op: IpcOp,
    /// Flow metadata.
    pub flow: FlowMeta,
    /// Optional stream handle for zero-copy bulk data.
    pub stream: Option<SignalHandle>,
    /// Correlation or small argument.
    pub word: u64,
}

impl IpcMessage {
    /// Converts the message into a ring signal.
    pub const fn to_signal(self) -> Signal {
        let mut signal = Signal::new(self.flow, self.to, SignalKind::Ipc(self.op), self.word);
        signal.stream = self.stream;
        signal
    }
}

#[cfg(test)]
mod tests {
    use super::{IpcMessage, IpcOp};
    use crate::cadence::CadenceBand;
    use crate::capability::{CapabilityHandle, Rights};
    use crate::entity::EntityId;
    use crate::flow::FlowMeta;
    use crate::signal::SignalKind;

    #[test]
    fn ipc_message_becomes_a_typed_signal() {
        let message = IpcMessage {
            capability: CapabilityHandle::new(1, 1, Rights::SEND),
            from: EntityId::CORE,
            to: EntityId::SAMPLE,
            op: IpcOp::Ping,
            flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::CORE),
            stream: None,
            word: 0,
        };
        let signal = message.to_signal();
        assert_eq!(signal.kind, SignalKind::Ipc(IpcOp::Ping));
        assert_eq!(signal.destination, EntityId::SAMPLE);
        assert_eq!(signal.flow.source_entity, EntityId::CORE);
    }
}
