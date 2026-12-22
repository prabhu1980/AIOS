//! Kernel object: cadence rings, capabilities, streams, durable record.

use aios_contracts::{
    CadenceBand, CapabilityHandle, EntityId, FlowMeta, IpcMessage, Rights, RingError, Signal,
    SignalRing,
};

use crate::capability::CapabilityTable;
use crate::streams::StreamPool;

/// Ring depth for each cadence band.
pub const RING_DEPTH: usize = 16;

/// Durable user-record capacity.
pub const USER_RECORD_CAP: usize = 128;
/// Cycle 1 holder slots: core, sample, supervisor, console.
const MAX_HOLDERS: usize = 4;
/// Pending mailbox depth. Large enough to hold every queued cadence signal.
const PENDING_DEPTH: usize = RING_DEPTH * 4;

/// Ānandamaya kernel state.
pub struct Kernel {
    /// Capability table.
    pub caps: CapabilityTable,
    /// Stream pool.
    pub streams: StreamPool,
    reflex: SignalRing<RING_DEPTH>,
    vital: SignalRing<RING_DEPTH>,
    intelligence: SignalRing<RING_DEPTH>,
    background: SignalRing<RING_DEPTH>,
    pending: [[Option<Signal>; PENDING_DEPTH]; MAX_HOLDERS],
    pending_len: [usize; MAX_HOLDERS],
    user_record: [u8; USER_RECORD_CAP],
    user_record_len: usize,
    next_trace: u64,
}

impl Kernel {
    /// Fresh kernel.
    pub const fn new() -> Self {
        Self {
            caps: CapabilityTable::new(),
            streams: StreamPool::new(),
            reflex: SignalRing::new(),
            vital: SignalRing::new(),
            intelligence: SignalRing::new(),
            background: SignalRing::new(),
            pending: [[None; PENDING_DEPTH]; MAX_HOLDERS],
            pending_len: [0; MAX_HOLDERS],
            user_record: [0; USER_RECORD_CAP],
            user_record_len: 0,
            next_trace: 1,
        }
    }

    /// Next trace id.
    pub fn alloc_trace(&mut self) -> u64 {
        let id = self.next_trace;
        self.next_trace = self.next_trace.saturating_add(1);
        id
    }

    /// Ring for a band.
    pub fn ring(&self, band: CadenceBand) -> &SignalRing<RING_DEPTH> {
        match band {
            CadenceBand::Reflex => &self.reflex,
            CadenceBand::Vital => &self.vital,
            CadenceBand::Intelligence => &self.intelligence,
            CadenceBand::Background => &self.background,
        }
    }

    fn ring_mut(&mut self, band: CadenceBand) -> &mut SignalRing<RING_DEPTH> {
        match band {
            CadenceBand::Reflex => &mut self.reflex,
            CadenceBand::Vital => &mut self.vital,
            CadenceBand::Intelligence => &mut self.intelligence,
            CadenceBand::Background => &mut self.background,
        }
    }

    /// Posts a signal onto its cadence band. Never waits.
    pub fn post(&mut self, signal: Signal) -> Result<(), RingError> {
        let band = signal.band();
        self.ring_mut(band).push(signal)
    }

    /// Drains the highest-priority non-empty band.
    pub fn drain_one(&mut self) -> Option<Signal> {
        for band in CadenceBand::DRAIN_ORDER {
            if let Ok(signal) = self.ring_mut(band).pop() {
                return Some(signal);
            }
        }
        None
    }

    /// Grants a send/receive endpoint capability.
    pub fn grant_endpoint(&mut self, owner: EntityId) -> Option<CapabilityHandle> {
        self.caps.grant(owner, Rights::SEND.union(Rights::RECV))
    }

    /// Sends typed IPC after checking the capability.
    pub fn ipc_send(&mut self, message: IpcMessage) -> Result<u64, RingError> {
        if !self
            .caps
            .check(message.from, message.capability, Rights::SEND)
        {
            return Err(RingError::Full);
        }
        let trace = self.alloc_trace();
        let mut flow = FlowMeta::new(message.flow.cadence_band, trace, message.from);
        flow.backpressure = self.ring(message.flow.cadence_band).backpressure();
        let mut outbound = message;
        outbound.flow = flow;
        self.post(outbound.to_signal())?;
        Ok(trace)
    }

    /// Receives the next signal for `entity` if the holder may receive.
    pub fn ipc_recv(
        &mut self,
        holder: EntityId,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        if !self.caps.check(holder, capability, Rights::RECV) {
            return Err(RingError::Empty);
        }
        if let Some(signal) = self.take_pending(holder) {
            return Ok(signal);
        }
        while let Some(signal) = self.drain_one() {
            if signal.destination == holder {
                return Ok(signal);
            }
            if self.stash_pending(signal).is_err() {
                return Err(RingError::Full);
            }
        }
        Err(RingError::Empty)
    }

    fn holder_index(entity: EntityId) -> Option<usize> {
        match entity.raw() {
            0 => Some(0),
            1 => Some(1),
            2 => Some(2),
            3 => Some(3),
            _ => None,
        }
    }

    fn take_pending(&mut self, holder: EntityId) -> Option<Signal> {
        let index = Self::holder_index(holder)?;
        if self.pending_len[index] == 0 {
            return None;
        }
        let signal = self.pending[index][0];
        let len = self.pending_len[index];
        for slot in 1..len {
            self.pending[index][slot - 1] = self.pending[index][slot];
        }
        self.pending[index][len - 1] = None;
        self.pending_len[index] -= 1;
        signal
    }

    fn stash_pending(&mut self, signal: Signal) -> Result<(), RingError> {
        let Some(index) = Self::holder_index(signal.destination) else {
            return Err(RingError::Full);
        };
        let len = self.pending_len[index];
        if len >= PENDING_DEPTH {
            return Err(RingError::Full);
        }
        self.pending[index][len] = Some(signal);
        self.pending_len[index] += 1;
        Ok(())
    }

    /// Allocates a capability-scoped stream for `owner`.
    pub fn alloc_stream(
        &mut self,
        owner: aios_contracts::EntityId,
    ) -> Option<aios_contracts::SignalHandle> {
        self.streams.allocate(&mut self.caps, owner)
    }

    /// Writes a stream through a checked handle.
    pub fn stream_write(
        &mut self,
        holder: aios_contracts::EntityId,
        handle: aios_contracts::SignalHandle,
        data: &[u8],
    ) -> Result<(), aios_contracts::StreamError> {
        self.streams.write(&self.caps, holder, handle, data)
    }

    /// Reads a stream through a checked handle.
    pub fn stream_read(
        &self,
        holder: aios_contracts::EntityId,
        handle: aios_contracts::SignalHandle,
    ) -> Result<&[u8], aios_contracts::StreamError> {
        self.streams.read(&self.caps, holder, handle)
    }

    /// Writes the user-durable record.
    pub fn persist_user_record(&mut self, data: &[u8]) -> bool {
        if data.len() > USER_RECORD_CAP {
            return false;
        }
        self.user_record[..data.len()].copy_from_slice(data);
        self.user_record_len = data.len();
        true
    }

    /// Reads the user-durable record.
    pub fn user_record(&self) -> &[u8] {
        &self.user_record[..self.user_record_len]
    }
}

impl Default for Kernel {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::Kernel;
    use aios_contracts::{CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp, SignalKind};

    #[test]
    fn ipc_round_trip_on_vital_band() {
        let mut kernel = Kernel::new();
        let core_cap = kernel.grant_endpoint(EntityId::CORE).unwrap();
        let sample_cap = kernel.grant_endpoint(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(IpcMessage {
                capability: core_cap,
                from: EntityId::CORE,
                to: EntityId::SAMPLE,
                op: IpcOp::Ping,
                flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::CORE),
                stream: None,
                word: 1,
            })
            .unwrap();
        let ping = kernel.ipc_recv(EntityId::SAMPLE, sample_cap).unwrap();
        assert_eq!(ping.kind, SignalKind::Ipc(IpcOp::Ping));
        kernel
            .ipc_send(IpcMessage {
                capability: sample_cap,
                from: EntityId::SAMPLE,
                to: EntityId::CORE,
                op: IpcOp::Pong,
                flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::SAMPLE),
                stream: None,
                word: 1,
            })
            .unwrap();
        let pong = kernel.ipc_recv(EntityId::CORE, core_cap).unwrap();
        assert_eq!(pong.kind, SignalKind::Ipc(IpcOp::Pong));
        assert_eq!(pong.flow.cadence_band, CadenceBand::Vital);
    }

    #[test]
    fn persist_round_trip() {
        let mut kernel = Kernel::new();
        assert!(kernel.persist_user_record(b"user-durable:cycle1"));
        assert_eq!(kernel.user_record(), b"user-durable:cycle1");
    }

    #[test]
    fn recv_preserves_signals_for_other_entities() {
        let mut kernel = Kernel::new();
        let core_cap = kernel.grant_endpoint(EntityId::CORE).unwrap();
        let sample_cap = kernel.grant_endpoint(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(IpcMessage {
                capability: core_cap,
                from: EntityId::CORE,
                to: EntityId::SAMPLE,
                op: IpcOp::Ping,
                flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::CORE),
                stream: None,
                word: 7,
            })
            .unwrap();
        assert!(kernel.ipc_recv(EntityId::CORE, core_cap).is_err());
        let ping = kernel.ipc_recv(EntityId::SAMPLE, sample_cap).unwrap();
        assert_eq!(ping.word, 7);
        assert_eq!(ping.destination, EntityId::SAMPLE);
    }

    #[test]
    fn stream_handle_cannot_open_a_different_buffer() {
        let mut kernel = Kernel::new();
        let first = kernel.alloc_stream(EntityId::SAMPLE).unwrap();
        let second = kernel.alloc_stream(EntityId::CORE).unwrap();
        kernel
            .stream_write(EntityId::SAMPLE, first, b"sample-bytes")
            .unwrap();
        kernel
            .stream_write(EntityId::CORE, second, b"core-bytes")
            .unwrap();
        let forged = aios_contracts::SignalHandle::new(first.capability, second.slot);
        assert!(kernel.stream_read(EntityId::SAMPLE, forged).is_err());
        assert_eq!(
            kernel.stream_read(EntityId::SAMPLE, first).unwrap(),
            b"sample-bytes"
        );
    }
}
