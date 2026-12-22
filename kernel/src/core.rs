//! Kernel object: cadence rings, capabilities, streams, durable record.

use aios_contracts::{
    CadenceBand, CapabilityHandle, EntityId, FlowMeta, IpcMessage, Rights, RingError, Signal,
    SignalHandle, SignalRing, StreamError,
};

use crate::caller::CallerContext;
use crate::capability::CapabilityTable;
use crate::streams::StreamPool;

/// Ring depth for each cadence band.
pub const RING_DEPTH: usize = 16;

/// Durable user-record capacity.
pub const USER_RECORD_CAP: usize = 128;
/// Cycle 1 holder slots: core, sample, supervisor, console, audit.
const MAX_HOLDERS: usize = 5;
/// Pending mailbox depth. Large enough to hold every queued cadence signal.
const PENDING_DEPTH: usize = RING_DEPTH * 4;

/// Ānandamaya kernel state.
pub struct Kernel {
    caps: CapabilityTable,
    streams: StreamPool,
    reflex: SignalRing<RING_DEPTH>,
    vital: SignalRing<RING_DEPTH>,
    intelligence: SignalRing<RING_DEPTH>,
    background: SignalRing<RING_DEPTH>,
    pending: [[Option<Signal>; PENDING_DEPTH]; MAX_HOLDERS],
    pending_len: [usize; MAX_HOLDERS],
    inflight: [usize; MAX_HOLDERS],
    seals: [u64; MAX_HOLDERS],
    next_seal: u64,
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
            inflight: [0; MAX_HOLDERS],
            seals: [0; MAX_HOLDERS],
            next_seal: 1,
            user_record: [0; USER_RECORD_CAP],
            user_record_len: 0,
            next_trace: 1,
        }
    }

    /// Admits an entity and mints a sealed caller context plus endpoint.
    ///
    /// Cycle 1 trust boundary: the in-process boot/runtime harness calls this
    /// through `&mut Kernel`. Hardware privilege separation arrives later.
    pub fn admit(&mut self, entity: EntityId) -> Option<(CallerContext, CapabilityHandle)> {
        let index = Self::holder_index(entity)?;
        let endpoint = self.grant_endpoint(entity)?;
        let seal = self.next_seal;
        self.next_seal = self.next_seal.saturating_add(1);
        self.seals[index] = seal;
        Some((CallerContext::mint(entity, seal), endpoint))
    }

    /// Live capability slots. Used by tests to prove failed grants do not leak.
    pub fn capability_slots_in_use(&self) -> usize {
        self.caps.live_count()
    }

    fn authorize(&self, caller: CallerContext) -> Result<EntityId, RingError> {
        let Some(index) = Self::holder_index(caller.entity()) else {
            return Err(RingError::Denied);
        };
        if self.seals[index] == 0 || self.seals[index] != caller.seal() {
            return Err(RingError::Denied);
        }
        Ok(caller.entity())
    }

    /// Next trace id.
    pub(crate) fn alloc_trace(&mut self) -> u64 {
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

    /// Posts a signal onto its cadence band. Privileged kernel path.
    pub(crate) fn post(&mut self, signal: Signal) -> Result<(), RingError> {
        let band = signal.band();
        self.ring_mut(band).push(signal)
    }

    fn peek_drain(&self) -> Option<(CadenceBand, Signal)> {
        for band in CadenceBand::DRAIN_ORDER {
            if let Ok(signal) = self.ring(band).peek() {
                return Some((band, signal));
            }
        }
        None
    }

    /// Grants a send/receive endpoint capability. Privileged kernel path.
    pub(crate) fn grant_endpoint(&mut self, owner: EntityId) -> Option<CapabilityHandle> {
        self.caps.grant(owner, Rights::SEND.union(Rights::RECV))
    }

    fn queued_for(&self, dest: EntityId) -> usize {
        Self::holder_index(dest)
            .map(|index| self.pending_len[index] + self.inflight[index])
            .unwrap_or(PENDING_DEPTH)
    }

    /// Sends typed IPC after checking the sealed caller and capability.
    pub fn ipc_send(
        &mut self,
        caller: CallerContext,
        message: IpcMessage,
    ) -> Result<u64, RingError> {
        let holder = self.authorize(caller)?;
        if holder != message.from {
            return Err(RingError::Denied);
        }
        if !self.caps.check(holder, message.capability, Rights::SEND) {
            return Err(RingError::Denied);
        }
        if Self::holder_index(message.to).is_none() {
            return Err(RingError::Invalid);
        }
        if self.queued_for(message.to) >= PENDING_DEPTH {
            return Err(RingError::Full);
        }
        let trace = self.alloc_trace();
        let mut flow = FlowMeta::new(message.flow.cadence_band, trace, holder);
        flow.backpressure = self.ring(message.flow.cadence_band).backpressure();
        let mut outbound = message;
        outbound.from = holder;
        outbound.flow = flow;
        self.post(outbound.to_signal())?;
        if let Some(index) = Self::holder_index(message.to) {
            self.inflight[index] = self.inflight[index].saturating_add(1);
        }
        Ok(trace)
    }

    /// Receives the next signal for the sealed caller.
    pub fn ipc_recv(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        let holder = self.authorize(caller)?;
        if !self.caps.check(holder, capability, Rights::RECV) {
            return Err(RingError::Denied);
        }
        loop {
            let Some((band, signal)) = self.peek_drain() else {
                break;
            };
            if !self.mailbox_has_space(signal.destination) {
                return Err(RingError::Full);
            }
            let moved = self.ring_mut(band).pop()?;
            self.note_left_ring(moved.destination);
            self.stash_pending(moved)?;
        }
        self.take_pending(holder).ok_or(RingError::Empty)
    }

    fn holder_index(entity: EntityId) -> Option<usize> {
        match entity.raw() {
            0 => Some(0),
            1 => Some(1),
            2 => Some(2),
            3 => Some(3),
            4 => Some(4),
            _ => None,
        }
    }

    fn note_left_ring(&mut self, dest: EntityId) {
        if let Some(index) = Self::holder_index(dest) {
            self.inflight[index] = self.inflight[index].saturating_sub(1);
        }
    }

    fn mailbox_has_space(&self, dest: EntityId) -> bool {
        Self::holder_index(dest)
            .map(|index| self.pending_len[index] < PENDING_DEPTH)
            .unwrap_or(false)
    }

    fn take_pending(&mut self, holder: EntityId) -> Option<Signal> {
        let index = Self::holder_index(holder)?;
        if self.pending_len[index] == 0 {
            return None;
        }
        let mut best = 0usize;
        let mut best_band = CadenceBand::Background;
        for slot in 0..self.pending_len[index] {
            if let Some(signal) = self.pending[index][slot] {
                if slot == 0 || signal.band() < best_band {
                    best = slot;
                    best_band = signal.band();
                }
            }
        }
        let signal = self.pending[index][best];
        let len = self.pending_len[index];
        for slot in (best + 1)..len {
            self.pending[index][slot - 1] = self.pending[index][slot];
        }
        self.pending[index][len - 1] = None;
        self.pending_len[index] -= 1;
        signal
    }

    fn stash_pending(&mut self, signal: Signal) -> Result<(), RingError> {
        let Some(index) = Self::holder_index(signal.destination) else {
            return Err(RingError::Invalid);
        };
        let len = self.pending_len[index];
        if len >= PENDING_DEPTH {
            return Err(RingError::Full);
        }
        self.pending[index][len] = Some(signal);
        self.pending_len[index] += 1;
        Ok(())
    }

    /// Allocates a capability-scoped stream for the sealed caller.
    pub fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
        let owner = self.authorize(caller).ok()?;
        self.streams.allocate(&mut self.caps, owner)
    }

    /// Grants a receiver read authority on a buffer owned by the caller.
    pub fn grant_stream_read(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        receiver: EntityId,
    ) -> Option<SignalHandle> {
        let owner = self.authorize(caller).ok()?;
        Self::holder_index(receiver)?;
        self.streams
            .grant_read(&mut self.caps, owner, handle, receiver)
    }

    /// Writes a stream through a checked handle.
    pub fn stream_write(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        data: &[u8],
    ) -> Result<(), StreamError> {
        let holder = self.authorize(caller).map_err(|_| StreamError::Denied)?;
        self.streams.write(&self.caps, holder, handle, data)
    }

    /// Reads a stream through a checked handle.
    pub fn stream_read(
        &self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<&[u8], StreamError> {
        let holder = self.authorize(caller).map_err(|_| StreamError::Denied)?;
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
    use super::{Kernel, PENDING_DEPTH};
    use aios_contracts::{CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp, Signal, SignalKind};

    #[test]
    fn ipc_round_trip_on_vital_band() {
        let mut kernel = Kernel::new();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::CORE),
                    stream: None,
                    word: 1,
                },
            )
            .unwrap();
        let ping = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(ping.kind, SignalKind::Ipc(IpcOp::Ping));
        kernel
            .ipc_send(
                sample,
                IpcMessage {
                    capability: sample_cap,
                    from: EntityId::SAMPLE,
                    to: EntityId::CORE,
                    op: IpcOp::Pong,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::SAMPLE),
                    stream: None,
                    word: 1,
                },
            )
            .unwrap();
        let pong = kernel.ipc_recv(core, core_cap).unwrap();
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
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 7, EntityId::CORE),
                    stream: None,
                    word: 7,
                },
            )
            .unwrap();
        assert!(kernel.ipc_recv(core, core_cap).is_err());
        let ping = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(ping.word, 7);
        assert_eq!(ping.destination, EntityId::SAMPLE);
    }

    #[test]
    fn forged_caller_is_rejected() {
        let mut kernel = Kernel::new();
        let (_core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        let forged = crate::caller::CallerContext::mint(EntityId::CORE, 0);
        let message = IpcMessage {
            capability: core_cap,
            from: EntityId::CORE,
            to: EntityId::SAMPLE,
            op: IpcOp::Ping,
            flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::CORE),
            stream: None,
            word: 1,
        };
        assert_eq!(
            kernel.ipc_send(forged, message),
            Err(aios_contracts::RingError::Denied)
        );
        assert!(kernel.ipc_recv(forged, core_cap).is_err());
        assert!(kernel
            .ipc_send(
                sample,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::SAMPLE,
                    to: EntityId::CORE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::SAMPLE),
                    stream: None,
                    word: 1,
                },
            )
            .is_err());
        let _ = sample_cap;
    }

    #[test]
    fn stream_handle_cannot_open_a_different_buffer() {
        let mut kernel = Kernel::new();
        let (sample, _) = kernel.admit(EntityId::SAMPLE).unwrap();
        let (core, _) = kernel.admit(EntityId::CORE).unwrap();
        let first = kernel.alloc_stream(sample).unwrap();
        let second = kernel.alloc_stream(core).unwrap();
        kernel.stream_write(sample, first, b"sample-bytes").unwrap();
        kernel.stream_write(core, second, b"core-bytes").unwrap();
        let forged = aios_contracts::SignalHandle::new(first.capability, second.slot);
        assert!(kernel.stream_read(sample, forged).is_err());
        assert_eq!(kernel.stream_read(sample, first).unwrap(), b"sample-bytes");
    }

    #[test]
    fn receiver_reads_shared_stream_under_own_authority() {
        let mut kernel = Kernel::new();
        let (sample, _) = kernel.admit(EntityId::SAMPLE).unwrap();
        let (core, _) = kernel.admit(EntityId::CORE).unwrap();
        let (audit, _) = kernel.admit(EntityId::AUDIT).unwrap();
        let owned = kernel.alloc_stream(sample).unwrap();
        kernel
            .stream_write(sample, owned, b"zero-copy-seed")
            .unwrap();
        let core_read = kernel
            .grant_stream_read(sample, owned, EntityId::CORE)
            .unwrap();
        assert_eq!(
            kernel.stream_read(core, core_read).unwrap(),
            b"zero-copy-seed"
        );
        assert!(kernel.stream_read(audit, core_read).is_err());
        assert!(kernel.stream_read(core, owned).is_err());
    }

    #[test]
    fn full_mailbox_preserves_accepted_signals() {
        let mut kernel = Kernel::new();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        for word in 0..PENDING_DEPTH as u64 {
            kernel
                .ipc_send(
                    core,
                    IpcMessage {
                        capability: core_cap,
                        from: EntityId::CORE,
                        to: EntityId::SAMPLE,
                        op: IpcOp::Ping,
                        flow: FlowMeta::new(CadenceBand::Background, word, EntityId::CORE),
                        stream: None,
                        word,
                    },
                )
                .unwrap();
            // Move accepted signals into SAMPLE's mailbox by receiving as CORE.
            assert!(kernel.ipc_recv(core, core_cap).is_err());
        }
        assert_eq!(
            kernel.ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 99, EntityId::CORE),
                    stream: None,
                    word: 99,
                },
            ),
            Err(aios_contracts::RingError::Full)
        );
        let first = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(first.word, 0);
    }

    #[test]
    fn pending_mailbox_prefers_reflex_over_background() {
        let mut kernel = Kernel::new();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Background, 1, EntityId::CORE),
                    stream: None,
                    word: 1,
                },
            )
            .unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Reflex, 2, EntityId::CORE),
                    stream: None,
                    word: 2,
                },
            )
            .unwrap();
        // Force both into SAMPLE pending by receiving as CORE.
        let _ = kernel.ipc_recv(core, core_cap);
        let _ = kernel.ipc_recv(core, core_cap);
        let first = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(first.band(), CadenceBand::Reflex);
        assert_eq!(first.word, 2);
        let _ = Signal::new(
            FlowMeta::new(CadenceBand::Vital, 0, EntityId::CORE),
            EntityId::SAMPLE,
            SignalKind::Heartbeat,
            0,
        );
    }

    #[test]
    fn newer_reflex_beats_stashed_background() {
        let mut kernel = Kernel::new();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Background, 1, EntityId::CORE),
                    stream: None,
                    word: 1,
                },
            )
            .unwrap();
        assert!(kernel.ipc_recv(core, core_cap).is_err());
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Reflex, 2, EntityId::CORE),
                    stream: None,
                    word: 2,
                },
            )
            .unwrap();
        let first = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(first.band(), CadenceBand::Reflex);
        assert_eq!(first.word, 2);
        let second = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(second.band(), CadenceBand::Background);
        assert_eq!(second.word, 1);
    }

    #[test]
    fn failed_grant_read_does_not_leak_capability_slot() {
        let mut kernel = Kernel::new();
        let (sample, _) = kernel.admit(EntityId::SAMPLE).unwrap();
        let _ = kernel.admit(EntityId::CORE).unwrap();
        let _ = kernel.admit(EntityId::SUPERVISOR).unwrap();
        let _ = kernel.admit(EntityId::CONSOLE).unwrap();
        let _ = kernel.admit(EntityId::AUDIT).unwrap();
        let owned = kernel.alloc_stream(sample).unwrap();
        kernel
            .grant_stream_read(sample, owned, EntityId::CORE)
            .unwrap();
        kernel
            .grant_stream_read(sample, owned, EntityId::SUPERVISOR)
            .unwrap();
        kernel
            .grant_stream_read(sample, owned, EntityId::CONSOLE)
            .unwrap();
        let before = kernel.capability_slots_in_use();
        assert!(kernel
            .grant_stream_read(sample, owned, EntityId::AUDIT)
            .is_none());
        assert_eq!(kernel.capability_slots_in_use(), before);
    }

    #[test]
    fn failed_readmit_keeps_existing_caller() {
        let mut kernel = Kernel::new();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        while kernel.grant_endpoint(EntityId::CONSOLE).is_some() {}
        assert!(kernel.admit(EntityId::SAMPLE).is_none());
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: EntityId::CORE,
                    to: EntityId::SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 3, EntityId::CORE),
                    stream: None,
                    word: 3,
                },
            )
            .unwrap();
        let ping = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(ping.word, 3);
    }
}
