//! Typed control signals. Bulk bytes travel by `SignalHandle`, not inside the ring.

use crate::cadence::CadenceBand;
use crate::entity::EntityId;
use crate::flow::FlowMeta;
use crate::ipc::IpcOp;
use crate::stream::SignalHandle;

/// Kind of control signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SignalKind {
    /// Capability IPC operation.
    Ipc(IpcOp),
    /// Hardware or injected fault.
    Fault,
    /// Supervision heartbeat.
    Heartbeat,
    /// Stream handle ready for a consumer.
    StreamReady,
}

/// One Cycle 1 ring message. Multi-core lock-free concurrency arrives later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Signal {
    /// Flow metadata observed by Vijñānamaya.
    pub flow: FlowMeta,
    /// Destination entity.
    pub destination: EntityId,
    /// Signal kind.
    pub kind: SignalKind,
    /// Optional zero-copy stream handle.
    pub stream: Option<SignalHandle>,
    /// Small inline word for opcodes and counters. Not a bulk payload.
    pub word: u64,
}

impl Signal {
    /// Builds a signal with the given flow metadata.
    pub const fn new(flow: FlowMeta, destination: EntityId, kind: SignalKind, word: u64) -> Self {
        Self {
            flow,
            destination,
            kind,
            stream: None,
            word,
        }
    }

    /// Attaches a stream handle.
    pub const fn with_stream(mut self, handle: SignalHandle) -> Self {
        self.stream = Some(handle);
        self
    }

    /// Cadence band of this signal.
    pub const fn band(&self) -> CadenceBand {
        self.flow.cadence_band
    }
}

#[cfg(test)]
mod tests {
    use super::{Signal, SignalKind};
    use crate::cadence::CadenceBand;
    use crate::entity::EntityId;
    use crate::flow::FlowMeta;
    use crate::ipc::IpcOp;

    #[test]
    fn signal_carries_flow_metadata() {
        let signal = Signal::new(
            FlowMeta::new(CadenceBand::Intelligence, 42, EntityId::CORE),
            EntityId::SAMPLE,
            SignalKind::Ipc(IpcOp::Ping),
            7,
        );
        assert_eq!(signal.flow.trace_id, 42);
        assert_eq!(signal.band(), CadenceBand::Intelligence);
        assert!(signal.stream.is_none());
    }
}
