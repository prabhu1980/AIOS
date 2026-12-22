//! Kernel object: cadence rings, capabilities, streams, and admitted holders.

#![forbid(unsafe_code)]

use crate::caller::CallerContext;
use crate::capability::CapabilityTable;
use crate::streams::StreamPool;
use crate::vitality::VitalityAuthority;
use aios_contracts::{
    CadenceBand, CapabilityHandle, EntityId, FlowMeta, IpcMessage, Rights, RingError, Signal,
    SignalHandle, SignalRing, StreamError,
};

/// Ring depth for each cadence band.
pub const RING_DEPTH: usize = 16;

/// Holder slots. Identities are opaque `EntityId` values admitted at runtime.
pub const MAX_HOLDERS: usize = 12;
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
    holders: [Option<EntityId>; MAX_HOLDERS],
    pending: [[Option<Signal>; PENDING_DEPTH]; MAX_HOLDERS],
    pending_len: [usize; MAX_HOLDERS],
    inflight: [usize; MAX_HOLDERS],
    seals: [u64; MAX_HOLDERS],
    next_seal: u64,
    next_trace: u64,
    vitality: VitalityAuthority,
    vitality_minted: bool,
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
            holders: [None; MAX_HOLDERS],
            pending: [[None; PENDING_DEPTH]; MAX_HOLDERS],
            pending_len: [0; MAX_HOLDERS],
            inflight: [0; MAX_HOLDERS],
            seals: [0; MAX_HOLDERS],
            next_seal: 1,
            next_trace: 1,
            vitality: VitalityAuthority::mint(0xA11A_5A11_71A1_0001),
            vitality_minted: false,
        }
    }

    /// Mints the single boot lifecycle authority. Later calls return `None`.
    pub fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
        if self.vitality_minted {
            return None;
        }
        self.vitality_minted = true;
        Some(self.vitality)
    }

    fn authorize_vitality(&self, authority: VitalityAuthority) -> bool {
        self.vitality_minted && authority.seal() == self.vitality.seal()
    }

    /// Admits an entity and mints a sealed caller context plus endpoint.
    ///
    /// Privileged path: the caller must present the boot-minted `VitalityAuthority`.
    /// Re-admission of a live entity reclaims that entity's previous slots
    /// after the new endpoint grant succeeds.
    pub fn admit(
        &mut self,
        authority: VitalityAuthority,
        entity: EntityId,
    ) -> Option<(CallerContext, CapabilityHandle)> {
        if !self.authorize_vitality(authority) {
            return None;
        }
        let existing = self.holder_index(entity);
        let index = match existing {
            Some(index) => index,
            None => self.holders.iter().position(Option::is_none)?,
        };
        let endpoint = self.grant_endpoint(entity)?;
        if existing.is_some() {
            self.reclaim_entity_resources(entity, Some(endpoint));
        }
        self.holders[index] = Some(entity);
        let seal = self.next_seal;
        self.next_seal = self.next_seal.saturating_add(1);
        self.seals[index] = seal;
        Some((CallerContext::mint(entity, seal), endpoint))
    }

    /// Dissolves an admitted entity: capabilities, streams, mailbox, and holder slot.
    pub fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool {
        if !self.authorize_vitality(authority) {
            return false;
        }
        let Some(index) = self.holder_index(entity) else {
            return false;
        };
        self.reclaim_entity_resources(entity, None);
        self.holders[index] = None;
        self.seals[index] = 0;
        self.pending_len[index] = 0;
        self.inflight[index] = 0;
        self.pending[index] = [None; PENDING_DEPTH];
        true
    }

    /// Revokes one capability held by the sealed caller.
    pub fn revoke_capability(&mut self, caller: CallerContext, handle: CapabilityHandle) -> bool {
        let Ok(holder) = self.authorize(caller) else {
            return false;
        };
        if !self.caps.revoke(holder, handle) {
            return false;
        }
        self.streams
            .drop_capability(&mut self.caps, handle.slot, handle.generation);
        true
    }

    /// Releases a stream owned by the sealed caller and reclaims its slot.
    pub fn release_stream(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
    ) -> Result<(), StreamError> {
        let holder = self.authorize(caller).map_err(|_| StreamError::Denied)?;
        self.streams.release(&mut self.caps, holder, handle)
    }

    /// Live capability slots. Used by tests to prove failed grants do not leak.
    pub fn capability_slots_in_use(&self) -> usize {
        self.caps.live_count()
    }

    /// True when `caller` holds a live handle with `needed` rights.
    pub fn check_capability(
        &self,
        caller: CallerContext,
        capability: CapabilityHandle,
        needed: Rights,
    ) -> bool {
        let Ok(holder) = self.authorize(caller) else {
            return false;
        };
        self.caps.check(holder, capability, needed)
    }

    /// Live stream slots. Used by tests to prove reclamation.
    pub fn stream_slots_in_use(&self) -> usize {
        self.streams.live_count()
    }

    /// Live holder slots. Used by tests to prove Laya leaves no admitted entity.
    pub fn holder_slots_in_use(&self) -> usize {
        self.holders
            .iter()
            .filter(|holder| holder.is_some())
            .count()
    }

    /// True when `entity` currently occupies a holder slot.
    pub fn is_admitted(&self, entity: EntityId) -> bool {
        self.holder_index(entity).is_some()
    }

    /// Pending mailbox occupancy for an admitted entity.
    pub fn pending_len(&self, entity: EntityId) -> usize {
        self.holder_index(entity)
            .map(|index| self.pending_len[index])
            .unwrap_or(0)
    }

    /// True when `caller` still matches the live seal.
    pub fn caller_is_live(&self, caller: CallerContext) -> bool {
        self.authorize(caller).is_ok()
    }

    fn authorize(&self, caller: CallerContext) -> Result<EntityId, RingError> {
        let Some(index) = self.holder_index(caller.entity()) else {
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
        self.holder_index(dest)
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
        if self.holder_index(message.to).is_none() {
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
        if let Some(index) = self.holder_index(message.to) {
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

    fn holder_index(&self, entity: EntityId) -> Option<usize> {
        self.holders
            .iter()
            .position(|holder| *holder == Some(entity))
    }

    fn note_left_ring(&mut self, dest: EntityId) {
        if let Some(index) = self.holder_index(dest) {
            self.inflight[index] = self.inflight[index].saturating_sub(1);
        }
    }

    fn mailbox_has_space(&self, dest: EntityId) -> bool {
        self.holder_index(dest)
            .map(|index| self.pending_len[index] < PENDING_DEPTH)
            .unwrap_or(false)
    }

    fn take_pending(&mut self, holder: EntityId) -> Option<Signal> {
        let index = self.holder_index(holder)?;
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
        let Some(index) = self.holder_index(signal.destination) else {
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
        self.holder_index(receiver)?;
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

    fn reclaim_entity_resources(
        &mut self,
        entity: EntityId,
        keep_endpoint: Option<CapabilityHandle>,
    ) {
        self.streams.release_owned_by(&mut self.caps, entity);
        if let Some(keep) = keep_endpoint {
            self.caps
                .revoke_owned_by_except(entity, keep.slot, keep.generation);
        } else {
            self.caps.revoke_owned_by(entity);
        }
        self.drop_signals_for(entity);
        if let Some(index) = self.holder_index(entity) {
            self.pending[index] = [None; PENDING_DEPTH];
            self.pending_len[index] = 0;
            self.inflight[index] = 0;
        }
    }

    fn drop_signals_for(&mut self, entity: EntityId) {
        for band in CadenceBand::DRAIN_ORDER {
            let mut kept = [None; RING_DEPTH];
            let mut kept_len = 0usize;
            while let Ok(signal) = self.ring_mut(band).pop() {
                if signal.destination != entity && signal.flow.source_entity != entity {
                    kept[kept_len] = Some(signal);
                    kept_len += 1;
                } else {
                    self.note_left_ring(signal.destination);
                }
            }
            for signal in kept.iter().take(kept_len).flatten() {
                let _ = self.ring_mut(band).push(*signal);
            }
        }
        self.drop_pending_from(entity);
    }

    fn drop_pending_from(&mut self, entity: EntityId) {
        for index in 0..MAX_HOLDERS {
            let mut kept = [None; PENDING_DEPTH];
            let mut kept_len = 0usize;
            for slot in 0..self.pending_len[index] {
                if let Some(signal) = self.pending[index][slot] {
                    if signal.destination != entity && signal.flow.source_entity != entity {
                        kept[kept_len] = Some(signal);
                        kept_len += 1;
                    }
                }
            }
            self.pending[index] = [None; PENDING_DEPTH];
            self.pending[index][..kept_len].copy_from_slice(&kept[..kept_len]);
            self.pending_len[index] = kept_len;
        }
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

    const CORE: EntityId = EntityId(10);
    const SAMPLE: EntityId = EntityId(11);
    const SUPERVISOR: EntityId = EntityId(12);
    const CONSOLE: EntityId = EntityId(13);
    const AUDIT: EntityId = EntityId(14);

    fn armed() -> (Kernel, crate::vitality::VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    #[test]
    fn admit_requires_minted_vitality_authority() {
        let mut kernel = Kernel::new();
        let forged = crate::vitality::VitalityAuthority::mint(1);
        assert!(kernel.admit(forged, SAMPLE).is_none());
        let authority = kernel.mint_vitality().unwrap();
        assert!(kernel.mint_vitality().is_none());
        assert!(kernel.admit(authority, SAMPLE).is_some());
        assert!(!kernel.revoke_entity(forged, SAMPLE));
        assert!(kernel.revoke_entity(authority, SAMPLE));
    }

    #[test]
    fn ipc_round_trip_on_vital_band() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, CORE),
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
                    from: SAMPLE,
                    to: CORE,
                    op: IpcOp::Pong,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, SAMPLE),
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
    fn kernel_admits_opaque_entity_ids() {
        let (mut kernel, authority) = armed();
        let opaque = EntityId(99);
        let (caller, cap) = kernel.admit(authority, opaque).unwrap();
        assert_eq!(caller.entity(), opaque);
        assert!(kernel.capability_slots_in_use() >= 1);
        let _ = cap;
        assert!(kernel.admit(authority, EntityId(100)).is_some());
    }

    #[test]
    fn recv_preserves_signals_for_other_entities() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 7, CORE),
                    stream: None,
                    word: 7,
                },
            )
            .unwrap();
        assert!(kernel.ipc_recv(core, core_cap).is_err());
        let ping = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(ping.word, 7);
        assert_eq!(ping.destination, SAMPLE);
    }

    #[test]
    fn forged_caller_is_rejected() {
        let (mut kernel, authority) = armed();
        let (_core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        let forged = crate::caller::CallerContext::mint(CORE, 0);
        let message = IpcMessage {
            capability: core_cap,
            from: CORE,
            to: SAMPLE,
            op: IpcOp::Ping,
            flow: FlowMeta::new(CadenceBand::Vital, 1, CORE),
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
                    from: SAMPLE,
                    to: CORE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, SAMPLE),
                    stream: None,
                    word: 1,
                },
            )
            .is_err());
        let _ = sample_cap;
    }

    #[test]
    fn stream_handle_cannot_open_a_different_buffer() {
        let (mut kernel, authority) = armed();
        let (sample, _) = kernel.admit(authority, SAMPLE).unwrap();
        let (core, _) = kernel.admit(authority, CORE).unwrap();
        let first = kernel.alloc_stream(sample).unwrap();
        let second = kernel.alloc_stream(core).unwrap();
        kernel.stream_write(sample, first, b"sample-bytes").unwrap();
        kernel.stream_write(core, second, b"core-bytes").unwrap();
        let forged =
            aios_contracts::SignalHandle::new(first.capability, second.slot, first.generation);
        assert!(kernel.stream_read(sample, forged).is_err());
        assert_eq!(kernel.stream_read(sample, first).unwrap(), b"sample-bytes");
    }

    #[test]
    fn receiver_reads_shared_stream_under_own_authority() {
        let (mut kernel, authority) = armed();
        let (sample, _) = kernel.admit(authority, SAMPLE).unwrap();
        let (core, _) = kernel.admit(authority, CORE).unwrap();
        let (audit, _) = kernel.admit(authority, AUDIT).unwrap();
        let owned = kernel.alloc_stream(sample).unwrap();
        kernel
            .stream_write(sample, owned, b"zero-copy-seed")
            .unwrap();
        let core_read = kernel.grant_stream_read(sample, owned, CORE).unwrap();
        assert_eq!(
            kernel.stream_read(core, core_read).unwrap(),
            b"zero-copy-seed"
        );
        assert!(kernel.stream_read(audit, core_read).is_err());
        assert!(kernel.stream_read(core, owned).is_err());
    }

    #[test]
    fn full_mailbox_preserves_accepted_signals() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        for word in 0..PENDING_DEPTH as u64 {
            kernel
                .ipc_send(
                    core,
                    IpcMessage {
                        capability: core_cap,
                        from: CORE,
                        to: SAMPLE,
                        op: IpcOp::Ping,
                        flow: FlowMeta::new(CadenceBand::Background, word, CORE),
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
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 99, CORE),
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
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Background, 1, CORE),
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
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Reflex, 2, CORE),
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
            FlowMeta::new(CadenceBand::Vital, 0, CORE),
            SAMPLE,
            SignalKind::Heartbeat,
            0,
        );
    }

    #[test]
    fn newer_reflex_beats_stashed_background() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Background, 1, CORE),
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
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Reflex, 2, CORE),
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
        let (mut kernel, authority) = armed();
        let (sample, _) = kernel.admit(authority, SAMPLE).unwrap();
        let _ = kernel.admit(authority, CORE).unwrap();
        let _ = kernel.admit(authority, SUPERVISOR).unwrap();
        let _ = kernel.admit(authority, CONSOLE).unwrap();
        let _ = kernel.admit(authority, AUDIT).unwrap();
        let owned = kernel.alloc_stream(sample).unwrap();
        kernel.grant_stream_read(sample, owned, CORE).unwrap();
        kernel.grant_stream_read(sample, owned, SUPERVISOR).unwrap();
        kernel.grant_stream_read(sample, owned, CONSOLE).unwrap();
        let before = kernel.capability_slots_in_use();
        assert!(kernel.grant_stream_read(sample, owned, AUDIT).is_none());
        assert_eq!(kernel.capability_slots_in_use(), before);
    }

    #[test]
    fn failed_readmit_keeps_existing_caller() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        while kernel.grant_endpoint(CONSOLE).is_some() {}
        assert!(kernel.admit(authority, SAMPLE).is_none());
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 3, CORE),
                    stream: None,
                    word: 3,
                },
            )
            .unwrap();
        let ping = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(ping.word, 3);
    }

    #[test]
    fn repeated_admit_revoke_never_exhausts_slots() {
        let (mut kernel, authority) = armed();
        for cycle in 0..64u64 {
            let entity = EntityId(20);
            let (caller, cap) = kernel.admit(authority, entity).unwrap();
            let stream = kernel.alloc_stream(caller).unwrap();
            kernel.stream_write(caller, stream, b"cycle").unwrap();
            assert_eq!(kernel.stream_read(caller, stream).unwrap(), b"cycle");
            assert!(kernel.revoke_entity(authority, entity));
            assert!(kernel.ipc_recv(caller, cap).is_err());
            assert!(kernel.stream_read(caller, stream).is_err());
            assert_eq!(kernel.capability_slots_in_use(), 0);
            assert_eq!(kernel.stream_slots_in_use(), 0);
            let _ = cycle;
        }
    }

    #[test]
    fn holder_slots_track_admit_and_revoke() {
        let (mut kernel, authority) = armed();
        assert_eq!(kernel.holder_slots_in_use(), 0);
        let _ = kernel.admit(authority, SAMPLE).unwrap();
        assert_eq!(kernel.holder_slots_in_use(), 1);
        assert!(kernel.is_admitted(SAMPLE));
        assert!(kernel.revoke_entity(authority, SAMPLE));
        assert_eq!(kernel.holder_slots_in_use(), 0);
        assert!(!kernel.is_admitted(SAMPLE));
        assert_eq!(kernel.pending_len(SAMPLE), 0);
    }

    #[test]
    fn stale_handles_are_rejected_after_slot_reuse() {
        let (mut kernel, authority) = armed();
        let entity = EntityId(21);
        let (old_caller, old_cap) = kernel.admit(authority, entity).unwrap();
        let old_stream = kernel.alloc_stream(old_caller).unwrap();
        kernel
            .stream_write(old_caller, old_stream, b"generation-one")
            .unwrap();
        assert!(kernel.revoke_entity(authority, entity));

        let (new_caller, new_cap) = kernel.admit(authority, entity).unwrap();
        let new_stream = kernel.alloc_stream(new_caller).unwrap();
        kernel
            .stream_write(new_caller, new_stream, b"generation-two")
            .unwrap();

        assert!(kernel.ipc_recv(old_caller, old_cap).is_err());
        assert!(kernel
            .ipc_send(
                new_caller,
                IpcMessage {
                    capability: old_cap,
                    from: entity,
                    to: entity,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, entity),
                    stream: None,
                    word: 1,
                },
            )
            .is_err());
        assert!(kernel.stream_read(new_caller, old_stream).is_err());
        assert!(kernel
            .stream_write(new_caller, old_stream, b"nope")
            .is_err());
        assert_eq!(
            kernel.stream_read(new_caller, new_stream).unwrap(),
            b"generation-two"
        );
        assert_ne!(old_cap.generation, new_cap.generation);
        assert_ne!(old_stream.generation, new_stream.generation);
    }

    #[test]
    fn revoke_drops_sender_signals_already_stashed_for_another_entity() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 4, CORE),
                    stream: None,
                    word: 4,
                },
            )
            .unwrap();
        // Drain the ring into SAMPLE's mailbox without delivering to SAMPLE.
        assert!(kernel.ipc_recv(core, core_cap).is_err());
        assert!(kernel.revoke_entity(authority, CORE));
        assert!(kernel.ipc_recv(sample, sample_cap).is_err());
    }

    #[test]
    fn release_stream_reclaims_slot_and_rejects_stale_handle() {
        let (mut kernel, authority) = armed();
        let (sample, _) = kernel.admit(authority, SAMPLE).unwrap();
        let first = kernel.alloc_stream(sample).unwrap();
        kernel.stream_write(sample, first, b"one").unwrap();
        kernel.release_stream(sample, first).unwrap();
        assert_eq!(kernel.stream_slots_in_use(), 0);
        assert!(kernel.stream_read(sample, first).is_err());
        let second = kernel.alloc_stream(sample).unwrap();
        assert_eq!(second.slot, first.slot);
        assert_ne!(second.generation, first.generation);
        kernel.stream_write(sample, second, b"two").unwrap();
        assert!(kernel.stream_read(sample, first).is_err());
        assert_eq!(kernel.stream_read(sample, second).unwrap(), b"two");
    }
}
