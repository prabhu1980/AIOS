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

/// Per-holder ring depth for each cadence band.
/// Each admitted entity rests in its own quiet set of rings so no noisy flow
/// can disturb another entity or spill across cadence bands.
pub const RING_DEPTH: usize = 16;

/// Holder slots. Identities are opaque `EntityId` values admitted at runtime.
pub const MAX_HOLDERS: usize = 12;

/// Number of cadence bands per holder mailbox.
const BAND_COUNT: usize = 4;

/// Ānandamaya kernel state.
pub struct Kernel {
    pub(crate) gate: crate::interlock::Gate,
    pub(crate) pages: crate::frames::Pool,
    caps: CapabilityTable,
    streams: StreamPool,
    holders: [Option<EntityId>; MAX_HOLDERS],
    mailboxes: [[SignalRing<RING_DEPTH>; BAND_COUNT]; MAX_HOLDERS],
    nonempty: [u8; MAX_HOLDERS],
    seals: [u64; MAX_HOLDERS],
    next_trace: u64,
    vitality: VitalityAuthority,
    vitality_minted: bool,
}

impl Kernel {
    /// Fresh kernel.
    pub const fn new() -> Self {
        Self {
            gate: crate::interlock::Gate::new(),
            caps: CapabilityTable::new(),
            pages: crate::frames::Pool::new(),
            streams: StreamPool::new(),
            holders: [None; MAX_HOLDERS],
            mailboxes: [const { [const { SignalRing::new() }; BAND_COUNT] }; MAX_HOLDERS],
            nonempty: [0; MAX_HOLDERS],
            seals: [0; MAX_HOLDERS],
            next_trace: 1,
            vitality: VitalityAuthority::mint(0),
            vitality_minted: false,
        }
    }

    /// Mints the single boot lifecycle authority. Later calls return `None`.
    pub fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
        if self.vitality_minted {
            return None;
        }
        self.vitality = VitalityAuthority::mint(crate::vitality::fresh_seal()?);
        self.vitality_minted = true;
        Some(self.vitality)
    }

    pub(crate) fn authorize_vitality(&self, authority: VitalityAuthority) -> bool {
        self.vitality_minted && authority.seal() == self.vitality.seal()
    }

    pub(crate) fn authorize_creator(&self, authority: VitalityAuthority) -> bool {
        authority.may_delegate() && self.authorize_vitality(authority)
    }

    /// Admits an entity and mints a sealed caller context plus endpoint.
    ///
    /// Privileged path: the caller must present the boot-minted `VitalityAuthority`.
    /// Re-admission of a live entity reclaims that entity's previous slots
    /// after the new endpoint grant succeeds. Fails closed if the monotonic
    /// seal space is exhausted.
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
        let seal = crate::vitality::fresh_seal()?;
        let endpoint = self.grant_endpoint(entity)?;
        if existing.is_some() {
            self.reclaim_entity_resources(entity, Some(endpoint));
        } else {
            self.reset_mailbox(index);
        }
        self.holders[index] = Some(entity);
        self.seals[index] = seal;
        Some((CallerContext::mint(entity, seal, index), endpoint))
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
        self.reset_mailbox(index);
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

    /// Pending mailbox occupancy for an admitted entity across all four bands.
    pub fn pending_len(&self, entity: EntityId) -> usize {
        let Some(index) = self.holder_index(entity) else {
            return 0;
        };
        self.mailboxes[index].iter().map(SignalRing::len).sum()
    }

    /// True when `caller` still matches the live seal.
    pub fn caller_is_live(&self, caller: CallerContext) -> bool {
        self.authorize(caller).is_ok()
    }

    fn authorize(&self, caller: CallerContext) -> Result<EntityId, RingError> {
        // The slot is a lookup hint only. Revalidate the live incarnation
        // and its opaque entity on every operation, including after reuse.
        let index = caller.slot();
        if index >= MAX_HOLDERS
            || self.holders[index] != Some(caller.entity())
            || self.seals[index] == 0
            || self.seals[index] != caller.seal()
        {
            return Err(RingError::Denied);
        }
        Ok(caller.entity())
    }

    /// Stop accepting new sends before an identifier could be repeated.
    fn alloc_trace(&mut self) -> Result<u64, RingError> {
        let id = self.next_trace;
        self.next_trace = id.checked_add(1).ok_or(RingError::Full)?;
        Ok(id)
    }

    /// Ring for a band inside `entity`'s isolated mailbox.
    pub fn ring_for(&self, entity: EntityId, band: CadenceBand) -> Option<&SignalRing<RING_DEPTH>> {
        let index = self.holder_index(entity)?;
        Some(&self.mailboxes[index][band as usize])
    }

    /// Grants a send/receive endpoint capability. Privileged kernel path.
    pub(crate) fn grant_endpoint(&mut self, owner: EntityId) -> Option<CapabilityHandle> {
        self.caps.grant(owner, Rights::SEND.union(Rights::RECV))
    }

    /// Sends typed IPC directly into the destination's isolated band ring in O(1).
    pub fn ipc_send(
        &mut self,
        caller: CallerContext,
        message: IpcMessage,
    ) -> Result<u64, RingError> {
        if self.gate.closed() {
            return Err(RingError::Denied);
        }
        let holder = self.authorize(caller)?;
        if holder != message.from {
            return Err(RingError::Denied);
        }
        if !self.caps.check(holder, message.capability, Rights::SEND) {
            return Err(RingError::Denied);
        }
        let dest_index = self.holder_index(message.to).ok_or(RingError::Invalid)?;
        let band_index = message.flow.cadence_band as usize;
        let backpressure = self.mailboxes[dest_index][band_index].backpressure();
        if self.mailboxes[dest_index][band_index].len() >= RING_DEPTH {
            return Err(RingError::Full);
        }
        let trace = self.alloc_trace()?;
        let mut flow = FlowMeta::new(message.flow.cadence_band, trace, holder);
        flow.backpressure = backpressure;
        let mut outbound = message;
        outbound.from = holder;
        outbound.flow = flow;
        self.mailboxes[dest_index][band_index].push(outbound.to_signal())?;
        self.nonempty[dest_index] |= 1 << band_index;
        Ok(trace)
    }

    /// Bitmask of non-empty cadence bands waiting for `entity` (bit `band as u8`).
    /// Zero means complete stillness for that entity.
    pub fn pending_mask(&self, entity: EntityId) -> u8 {
        self.holder_index(entity)
            .map(|index| self.nonempty[index])
            .unwrap_or(0)
    }

    /// Receives the next signal from one explicit cadence band in the caller's
    /// isolated mailbox in O(1). Policy-free mechanism so outer flow layers
    /// (`Prāṇamaya`) can drive fairness directly over L1 without duplicate queues.
    pub fn ipc_recv_band(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
        band: CadenceBand,
    ) -> Result<Signal, RingError> {
        let holder = self.authorize(caller)?;
        if !self.caps.check(holder, capability, Rights::RECV) {
            return Err(RingError::Denied);
        }
        let index = caller.slot();
        let band_idx = band as usize;
        if self.nonempty[index] & (1 << band_idx) == 0 {
            return Err(RingError::Empty);
        }
        let signal = self.mailboxes[index][band_idx].pop()?;
        if self.mailboxes[index][band_idx].is_empty() {
            self.nonempty[index] &= !(1 << band_idx);
        }
        Ok(signal)
    }

    /// Receives the next signal from the caller's own isolated mailbox in O(1)
    /// using the stateless structural order `Reflex > Vital > Intelligence > Background`.
    /// Fairness/burst policy belongs in outer flow layers via `pending_mask` + `ipc_recv_band`.
    pub fn ipc_recv(
        &mut self,
        caller: CallerContext,
        capability: CapabilityHandle,
    ) -> Result<Signal, RingError> {
        let holder = self.authorize(caller)?;
        if !self.caps.check(holder, capability, Rights::RECV) {
            return Err(RingError::Denied);
        }
        let index = caller.slot();
        let mask = self.nonempty[index];
        if mask == 0 {
            return Err(RingError::Empty);
        }
        let band_idx = mask.trailing_zeros() as usize;
        let signal = self.mailboxes[index][band_idx].pop()?;
        if self.mailboxes[index][band_idx].is_empty() {
            self.nonempty[index] &= !(1 << band_idx);
        }
        Ok(signal)
    }

    fn reset_mailbox(&mut self, index: usize) {
        self.mailboxes[index] = [const { SignalRing::new() }; BAND_COUNT];
        self.nonempty[index] = 0;
    }

    fn holder_index(&self, entity: EntityId) -> Option<usize> {
        self.holders
            .iter()
            .position(|holder| *holder == Some(entity))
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

    /// Writes a stream directly in-place through a checked handle (zero memcpy).
    /// Boundary-less SAS/SPL ownership transfer: no intermediate copy, no page remap.
    pub fn stream_with_mut<R>(
        &mut self,
        caller: CallerContext,
        handle: SignalHandle,
        f: impl FnOnce(&mut [u8; aios_contracts::STREAM_CAPACITY], &mut usize) -> R,
    ) -> Result<R, StreamError> {
        let holder = self.authorize(caller).map_err(|_| StreamError::Denied)?;
        self.streams.with_mut(&self.caps, holder, handle, f)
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
        self.pages.retire(entity);
        self.streams.release_owned_by(&mut self.caps, entity);
        if let Some(keep) = keep_endpoint {
            self.caps
                .revoke_owned_by_except(entity, keep.slot, keep.generation);
        } else {
            self.caps.revoke_owned_by(entity);
        }
        self.drop_signals_for(entity);
    }

    fn drop_signals_for(&mut self, entity: EntityId) {
        let own_index = self.holder_index(entity);
        if let Some(index) = own_index {
            self.reset_mailbox(index);
        }
        for index in 0..MAX_HOLDERS {
            if self.holders[index].is_none()
                || Some(index) == own_index
                || self.nonempty[index] == 0
            {
                continue;
            }
            for band in 0..BAND_COUNT {
                if self.nonempty[index] & (1 << band) == 0 {
                    continue;
                }
                let mut kept = [None; RING_DEPTH];
                let mut kept_len = 0usize;
                while let Ok(signal) = self.mailboxes[index][band].pop() {
                    if signal.destination != entity && signal.flow.source_entity != entity {
                        kept[kept_len] = Some(signal);
                        kept_len += 1;
                    }
                }
                for signal in kept.iter().take(kept_len).flatten() {
                    let _ = self.mailboxes[index][band].push(*signal);
                }
                if kept_len == 0 {
                    self.nonempty[index] &= !(1 << band);
                }
            }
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
    use super::{Kernel, BAND_COUNT, MAX_HOLDERS, RING_DEPTH};
    use aios_contracts::{
        CadenceBand, CapabilityHandle, EntityId, FlowMeta, IpcMessage, IpcOp, RingError, Signal,
        SignalKind,
    };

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

    fn ping(
        from: EntityId,
        capability: CapabilityHandle,
        to: EntityId,
        band: CadenceBand,
        word: u64,
    ) -> IpcMessage {
        IpcMessage {
            capability,
            from,
            to,
            op: IpcOp::Ping,
            flow: FlowMeta::new(band, 0, from),
            stream: None,
            word,
        }
    }

    #[test]
    fn baseline_35r_all_mailboxes_reach_capacity_and_drain_independently() {
        assert_eq!((MAX_HOLDERS, BAND_COUNT, RING_DEPTH), (12, 4, 16));
        let (mut kernel, authority) = armed();
        let peers: [_; MAX_HOLDERS] =
            std::array::from_fn(|i| kernel.admit(authority, EntityId(100 + i as u64)).unwrap());
        assert!(kernel.admit(authority, AUDIT).is_none());
        let (sender, cap) = peers[0];
        for (peer, _) in peers {
            let dest = peer.entity();
            for band in CadenceBand::DRAIN_ORDER {
                for seq in 0..RING_DEPTH as u64 {
                    let msg = ping(sender.entity(), cap, dest, band, seq);
                    kernel.ipc_send(sender, msg).unwrap();
                }
                let excess = ping(sender.entity(), cap, dest, band, u64::MAX);
                assert_eq!(kernel.ipc_send(sender, excess), Err(RingError::Full));
            }
            assert_eq!(kernel.pending_len(dest), BAND_COUNT * RING_DEPTH);
            assert_eq!(kernel.pending_mask(dest), 0b1111);
        }

        // All 768 slots are occupied. Drain in a different order from enqueue.
        let mut drained = 0;
        for (peer, endpoint) in peers.into_iter().rev() {
            let dest = peer.entity();
            let mut mask = 0b1111;
            for band in CadenceBand::DRAIN_ORDER.into_iter().rev() {
                for seq in 0..RING_DEPTH as u64 {
                    assert_eq!(kernel.pending_mask(dest), mask);
                    let got = kernel.ipc_recv_band(peer, endpoint, band).unwrap();
                    assert_eq!((got.destination, got.band(), got.word), (dest, band, seq));
                    drained += 1;
                }
                mask &= !(1 << band as u8);
                assert_eq!(kernel.pending_mask(dest), mask);
                assert_eq!(
                    kernel.ipc_recv_band(peer, endpoint, band),
                    Err(RingError::Empty)
                );
            }
            assert_eq!(kernel.pending_len(dest), 0);
        }
        assert_eq!(drained, 768);
    }

    #[test]
    fn baseline_35r_release_and_revoke_restore_live_peer_baseline() {
        let (mut kernel, authority) = armed();
        let (peer, peer_cap) = kernel.admit(authority, CORE).unwrap();
        let (other, other_cap) = kernel.admit(authority, AUDIT).unwrap();
        for round in 0..128u64 {
            let (owner, cap) = kernel.admit(authority, SAMPLE).unwrap();
            assert_eq!(kernel.pending_mask(SAMPLE), 0);
            let stream = kernel.alloc_stream(owner).unwrap();
            kernel
                .stream_write(owner, stream, &round.to_le_bytes())
                .unwrap();
            let grant = kernel.grant_stream_read(owner, stream, CORE).unwrap();
            assert_eq!(
                kernel.stream_read(peer, grant).unwrap(),
                &round.to_le_bytes()
            );
            for band in CadenceBand::DRAIN_ORDER {
                kernel
                    .ipc_send(owner, ping(SAMPLE, cap, CORE, band, 0))
                    .unwrap();
                kernel
                    .ipc_send(other, ping(AUDIT, other_cap, CORE, band, round))
                    .unwrap();
                kernel
                    .ipc_send(peer, ping(CORE, peer_cap, SAMPLE, band, 1))
                    .unwrap();
            }
            // Exercise explicit release and implicit cleanup on alternating rounds.
            if round % 2 == 0 {
                kernel.release_stream(owner, stream).unwrap();
                assert_eq!(kernel.capability_slots_in_use(), 3);
                assert!(kernel.stream_read(peer, grant).is_err());
            }
            assert!(kernel.revoke_entity(authority, SAMPLE));
            assert!(!kernel.caller_is_live(owner));
            assert!(kernel.stream_read(peer, grant).is_err());
            assert_eq!(kernel.holder_slots_in_use(), 2);
            assert_eq!(kernel.capability_slots_in_use(), 2);
            assert_eq!(kernel.stream_slots_in_use(), 0);
            assert_eq!(kernel.pending_len(CORE), BAND_COUNT);
            for band in CadenceBand::DRAIN_ORDER {
                let got = kernel.ipc_recv(peer, peer_cap).unwrap();
                assert_eq!(
                    (got.flow.source_entity, got.band(), got.word),
                    (AUDIT, band, round)
                );
            }
            assert_eq!(kernel.pending_mask(CORE), 0);
        }
    }

    #[test]
    fn baseline_35r_idle_steps_resume_for_ipc_then_go_quiet() {
        let (mut kernel, authority) = armed();
        let (sender, cap) = kernel.admit(authority, CORE).unwrap();
        let (peer, endpoint) = kernel.admit(authority, SAMPLE).unwrap();
        let mut received = Vec::new();
        // Host checks the work predicate and bounded pulse. IRQ wake needs QEMU.
        for step in 0..8 {
            if matches!(step, 1 | 2 | 6) {
                let msg = ping(CORE, cap, SAMPLE, CadenceBand::Vital, step);
                kernel.ipc_send(sender, msg).unwrap();
            }
            let pending = kernel.pending_mask(SAMPLE) != 0;
            let ran = crate::stillness::cycle_step(
                || pending,
                || received.push(kernel.ipc_recv(peer, endpoint).unwrap().word),
            );
            assert_eq!(ran, matches!(step, 1 | 2 | 6));
        }
        assert_eq!(received, [1, 2, 6]);
        assert_eq!(kernel.pending_len(SAMPLE), 0);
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
    fn exhausted_trace_space_never_credits_a_second_send() {
        let (mut k, key) = armed();
        let (a, ac) = k.admit(key, CORE).unwrap();
        let (b, bc) = k.admit(key, SAMPLE).unwrap();
        k.next_trace = u64::MAX - 1;
        let msg = ping(CORE, ac, SAMPLE, CadenceBand::Vital, 9);
        assert_eq!(k.ipc_send(a, msg), Ok(u64::MAX - 1));
        assert_eq!(k.ipc_send(a, msg), Err(RingError::Full));
        assert_eq!(k.ipc_recv(b, bc).unwrap().flow.trace_id, u64::MAX - 1);
        assert_eq!(k.ipc_send(a, msg), Err(RingError::Full));
        assert_eq!(k.pending_len(SAMPLE), 0);
    }

    #[test]
    fn cached_mailbox_location_is_valid_only_for_the_current_occupant_and_seal() {
        let mut k = Kernel::new();
        let key = k.mint_vitality().unwrap();
        let mut peers = [None; MAX_HOLDERS];
        for (i, slot) in peers.iter_mut().enumerate() {
            *slot = Some(k.admit(key, EntityId(100 + i as u64)).unwrap().0);
        }
        for (i, entry) in peers.into_iter().enumerate().rev() {
            let old = entry.unwrap();
            assert_eq!(old.slot(), i);
            assert!(k.revoke_entity(key, old.entity()));
            let (other, cap) = k.admit(key, EntityId(200 + i as u64)).unwrap();
            assert_eq!(other.slot(), i);
            for stale in [
                old,
                crate::caller::CallerContext::mint(old.entity(), other.seal(), i),
                crate::caller::CallerContext::mint(other.entity(), other.seal(), MAX_HOLDERS),
            ] {
                assert_eq!(k.ipc_recv(stale, cap), Err(RingError::Denied));
                assert_eq!(
                    k.ipc_recv_band(stale, cap, CadenceBand::Vital),
                    Err(RingError::Denied)
                );
            }
            let (new, cap) = k.admit(key, other.entity()).unwrap();
            assert_eq!(k.ipc_recv(other, cap), Err(RingError::Denied));
            assert_eq!(k.ipc_recv(new, cap), Err(RingError::Empty));
        }
    }

    #[test]
    fn forged_caller_is_rejected() {
        let (mut kernel, authority) = armed();
        let (_core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let (sample, sample_cap) = kernel.admit(authority, SAMPLE).unwrap();
        let forged = crate::caller::CallerContext::mint(CORE, 0, 0);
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
        for word in 0..RING_DEPTH as u64 {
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
        }
        assert_eq!(
            kernel.ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Background, 99, CORE),
                    stream: None,
                    word: 99,
                },
            ),
            Err(aios_contracts::RingError::Full)
        );
        // Distinct cadence band remains unblocked inside the same receiver.
        kernel
            .ipc_send(
                core,
                IpcMessage {
                    capability: core_cap,
                    from: CORE,
                    to: SAMPLE,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Vital, 77, CORE),
                    stream: None,
                    word: 77,
                },
            )
            .unwrap();
        let vital = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(vital.band(), CadenceBand::Vital);
        assert_eq!(vital.word, 77);
        let first = kernel.ipc_recv(sample, sample_cap).unwrap();
        assert_eq!(first.band(), CadenceBand::Background);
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

    #[test]
    fn isolated_mailboxes_prevent_cross_entity_dos() {
        let (mut kernel, authority) = armed();
        let (core, core_cap) = kernel.admit(authority, CORE).unwrap();
        let _ = kernel.admit(authority, SAMPLE).unwrap();
        let (sup, sup_cap) = kernel.admit(authority, SUPERVISOR).unwrap();
        let (audit, audit_cap) = kernel.admit(authority, AUDIT).unwrap();

        for word in 0..RING_DEPTH as u64 {
            kernel
                .ipc_send(
                    core,
                    IpcMessage {
                        capability: core_cap,
                        from: CORE,
                        to: SAMPLE,
                        op: IpcOp::HealthCheck,
                        flow: FlowMeta::new(CadenceBand::Reflex, word, CORE),
                        stream: None,
                        word,
                    },
                )
                .unwrap();
        }
        // Unrelated pair stays completely unaffected.
        kernel
            .ipc_send(
                sup,
                IpcMessage {
                    capability: sup_cap,
                    from: SUPERVISOR,
                    to: AUDIT,
                    op: IpcOp::HealthCheck,
                    flow: FlowMeta::new(CadenceBand::Reflex, 55, SUPERVISOR),
                    stream: None,
                    word: 55,
                },
            )
            .unwrap();
        let received = kernel.ipc_recv(audit, audit_cap).unwrap();
        assert_eq!(received.word, 55);
    }

    #[test]
    fn outer_flow_drives_fairness_over_policy_free_rings() {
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
                    flow: FlowMeta::new(CadenceBand::Background, 777, CORE),
                    stream: None,
                    word: 777,
                },
            )
            .unwrap();
        // Simulated outer flow-layer burst rule (e.g. Prāṇamaya / Samāna):
        let mut reflex_streak = 0u8;
        let mut delivered_at = None;
        for step in 0..16u64 {
            kernel
                .ipc_send(
                    core,
                    IpcMessage {
                        capability: core_cap,
                        from: CORE,
                        to: SAMPLE,
                        op: IpcOp::HealthCheck,
                        flow: FlowMeta::new(CadenceBand::Reflex, step, CORE),
                        stream: None,
                        word: step,
                    },
                )
                .unwrap();
            let mask = kernel.pending_mask(SAMPLE);
            let chosen = if reflex_streak >= 3 && (mask & (1 << CadenceBand::Background as u8)) != 0
            {
                reflex_streak = 0;
                CadenceBand::Background
            } else {
                reflex_streak += 1;
                CadenceBand::Reflex
            };
            let got = kernel.ipc_recv_band(sample, sample_cap, chosen).unwrap();
            if got.band() == CadenceBand::Background && got.word == 777 {
                delivered_at = Some(step);
                break;
            }
        }
        assert_eq!(delivered_at, Some(3));
    }

    #[test]
    fn stream_with_mut_enforces_owner_and_bounds() {
        let (mut kernel, authority) = armed();
        let (owner, _) = kernel.admit(authority, SAMPLE).unwrap();
        let (reader, _) = kernel.admit(authority, CORE).unwrap();
        let owned = kernel.alloc_stream(owner).unwrap();
        kernel
            .stream_with_mut(owner, owned, |buf, len| {
                buf[..7].copy_from_slice(b"asasnga");
                *len = 7;
            })
            .unwrap();
        let read_h = kernel.grant_stream_read(owner, owned, CORE).unwrap();
        assert_eq!(kernel.stream_read(reader, read_h).unwrap(), b"asasnga");
        // Reader cannot mutate in-place.
        assert!(kernel
            .stream_with_mut(reader, read_h, |_, len| *len = 0)
            .is_err());
        // Oversized published length is rejected without corrupting prior len.
        assert_eq!(
            kernel.stream_with_mut(owner, owned, |_, len| *len =
                aios_contracts::STREAM_CAPACITY + 1),
            Err(aios_contracts::StreamError::OutOfRange)
        );
        assert_eq!(kernel.stream_read(reader, read_h).unwrap(), b"asasnga");
    }

    #[test]
    fn grant_stream_read_is_idempotent_and_saves_slots() {
        let (mut kernel, authority) = armed();
        let (owner, _) = kernel.admit(authority, SAMPLE).unwrap();
        let (reader, _) = kernel.admit(authority, CORE).unwrap();
        let owned = kernel.alloc_stream(owner).unwrap();
        kernel.stream_write(owner, owned, b"shared").unwrap();
        let first = kernel.grant_stream_read(owner, owned, CORE).unwrap();
        let caps_after_first = kernel.capability_slots_in_use();
        let second = kernel.grant_stream_read(owner, owned, CORE).unwrap();
        assert_eq!(first, second);
        assert_eq!(kernel.capability_slots_in_use(), caps_after_first);
        assert_eq!(kernel.stream_read(reader, second).unwrap(), b"shared");
    }
}
