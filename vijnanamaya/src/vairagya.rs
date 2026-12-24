//! Vairāgya: quarantine, Laya dissolution, and leak-free slot reclamation.

use aios_contracts::EntityId;

use crate::kernel_api::VitalKernel;
use crate::pramana::{Pramana, MAX_ADMITTED};

/// Ekādaśa clearance cadence: every 11th pulse checks whether Vairāgya can reopen flow.
pub const CYCLE_CADENCE: u32 = 11;

/// Snapshot of L1 occupancy used to prove zero leaks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotSnapshot {
    /// Live capability slots.
    pub capabilities: usize,
    /// Live stream slots.
    pub streams: usize,
    /// Live holder slots.
    pub holders: usize,
}

impl SlotSnapshot {
    /// Captures current L1 occupancy.
    pub fn capture<K: VitalKernel>(kernel: &K) -> Self {
        Self {
            capabilities: kernel.capability_slots_in_use(),
            streams: kernel.stream_slots_in_use(),
            holders: kernel.holder_slots_in_use(),
        }
    }
}

/// Quarantine failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VairagyaError {
    /// L1 revocation failed.
    RevokeFailed,
    /// Quarantine ledger is full. Admissions are frozen.
    QuarantineFull,
}

/// Quarantine ledger. Dissolution always goes through L1 `revoke_entity`.
pub struct Vairagya {
    quarantined: [Option<EntityId>; MAX_ADMITTED],
    overflow_ring: [Option<EntityId>; MAX_ADMITTED],
    overflow_head: usize,
    overflow: bool,
    overflow_count: u32,
}

impl Vairagya {
    /// Empty quarantine table.
    pub const fn new() -> Self {
        Self {
            quarantined: [None; MAX_ADMITTED],
            overflow_ring: [None; MAX_ADMITTED],
            overflow_head: 0,
            overflow: false,
            overflow_count: 0,
        }
    }

    /// True when `entity` is recorded on the quarantine ledger or overflow tombstones.
    pub fn is_quarantined(&self, entity: EntityId) -> bool {
        self.quarantined.contains(&Some(entity)) || self.overflow_ring.contains(&Some(entity))
    }

    /// True after a full-ledger overflow froze admissions.
    pub const fn is_admission_frozen(&self) -> bool {
        self.overflow
    }

    /// Compatibility alias for the admission freeze latch.
    pub const fn admission_frozen(&self) -> bool {
        self.is_admission_frozen()
    }

    /// Number of quarantine containment events that overflowed the fixed ledger.
    pub const fn overflow_count(&self) -> u32 {
        self.overflow_count
    }

    /// Clears the overflow freeze once space has been reclaimed (Tirobhāva without permanent stasis).
    pub fn unfreeze_if_space(&mut self) -> bool {
        if self.overflow && !self.is_full() {
            self.overflow = false;
            true
        } else {
            false
        }
    }

    /// Observes the vital pulse counter and reopens admissions on every 11th beat if space freed.
    pub fn note_pulse(&mut self, pulse: u32) -> bool {
        if self.overflow && pulse % CYCLE_CADENCE == 0 {
            self.unfreeze_if_space()
        } else {
            false
        }
    }

    /// Number of quarantined entities.
    pub fn quarantined_count(&self) -> usize {
        self.quarantined
            .iter()
            .filter(|entry| entry.is_some())
            .count()
    }

    /// True when the quarantine ledger has no free slot.
    pub fn is_full(&self) -> bool {
        self.quarantined.iter().all(Option::is_some)
    }

    /// Idempotent dual release of L1 holder and Pramāṇa record.
    pub fn release_both<K: VitalKernel>(
        &self,
        kernel: &mut K,
        authority: K::Authority,
        pramana: &mut Pramana,
        entity: EntityId,
    ) -> Result<(), VairagyaError> {
        if kernel.is_admitted(entity) && !kernel.revoke_entity(authority, entity) {
            return Err(VairagyaError::RevokeFailed);
        }
        pramana.release(entity);
        if kernel.is_admitted(entity) || kernel.pending_len(entity) != 0 {
            return Err(VairagyaError::RevokeFailed);
        }
        Ok(())
    }

    /// Quarantines `entity`. A full ledger fails closed, records a tombstone
    /// for the overflowed entity, and freezes admissions until capacity is
    /// reclaimed and `unfreeze_if_space()` clears the latch.
    pub fn quarantine<K: VitalKernel>(
        &mut self,
        kernel: &mut K,
        authority: K::Authority,
        pramana: &mut Pramana,
        entity: EntityId,
    ) -> Result<(), VairagyaError> {
        self.release_both(kernel, authority, pramana, entity)?;
        if self.quarantined.contains(&Some(entity)) {
            return Ok(());
        }
        if let Some(slot) = self.quarantined.iter().position(Option::is_none) {
            self.quarantined[slot] = Some(entity);
            return Ok(());
        }
        self.overflow = true;
        self.overflow_count = self.overflow_count.saturating_add(1);
        if !self.overflow_ring.contains(&Some(entity)) {
            self.overflow_ring[self.overflow_head] = Some(entity);
            self.overflow_head = (self.overflow_head + 1) % MAX_ADMITTED;
        }
        Err(VairagyaError::QuarantineFull)
    }

    /// Clears a quarantine mark (or overflow tombstone) so a fresh admission can proceed.
    pub fn lift(&mut self, entity: EntityId) -> bool {
        let mut removed = false;
        if let Some(index) = self
            .quarantined
            .iter()
            .position(|entry| *entry == Some(entity))
        {
            self.quarantined[index] = None;
            removed = true;
        }
        if let Some(index) = self
            .overflow_ring
            .iter()
            .position(|entry| *entry == Some(entity))
        {
            self.overflow_ring[index] = None;
            removed = true;
        }
        removed
    }
}

impl Default for Vairagya {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{SlotSnapshot, Vairagya};
    use crate::pramana::{Pramana, DEFAULT_ENERGY};
    use aios_contracts::{CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp, RingError};
    use aios_kernel::{Kernel, VitalityAuthority};

    fn armed() -> (Kernel, VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    #[test]
    fn quarantine_purges_queued_and_stashed_ipc_and_restores_slots() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let baseline = SlotSnapshot::capture(&kernel);
        let (sample, sample_cap) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
        let (core, core_cap) = kernel.admit(authority, EntityId::CORE).unwrap();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        pramana.admit(EntityId::CORE, DEFAULT_ENERGY).unwrap();
        let stream = kernel.alloc_stream(sample).unwrap();
        kernel.stream_write(sample, stream, b"vital").unwrap();
        let granted = kernel
            .grant_stream_read(sample, stream, EntityId::CORE)
            .unwrap();
        assert_eq!(kernel.stream_read(core, granted).unwrap(), b"vital");
        kernel
            .ipc_send(
                sample,
                IpcMessage {
                    capability: sample_cap,
                    from: EntityId::SAMPLE,
                    to: EntityId::CORE,
                    op: IpcOp::Ping,
                    flow: FlowMeta::new(CadenceBand::Vital, 1, EntityId::SAMPLE),
                    stream: None,
                    word: 1,
                },
            )
            .unwrap();
        assert_eq!(kernel.ipc_recv(sample, sample_cap), Err(RingError::Empty));
        assert_eq!(kernel.pending_len(EntityId::CORE), 1);
        vairagya
            .quarantine(&mut kernel, authority, &mut pramana, EntityId::SAMPLE)
            .unwrap();
        assert!(vairagya.is_quarantined(EntityId::SAMPLE));
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert_eq!(kernel.pending_len(EntityId::CORE), 0);
        assert_eq!(kernel.ipc_recv(core, core_cap), Err(RingError::Empty));
        assert!(matches!(
            kernel.ipc_recv(sample, sample_cap),
            Err(RingError::Denied)
        ));
        vairagya
            .release_both(&mut kernel, authority, &mut pramana, EntityId::CORE)
            .unwrap();
        vairagya
            .release_both(&mut kernel, authority, &mut pramana, EntityId::CORE)
            .unwrap();
        assert_eq!(SlotSnapshot::capture(&kernel), baseline);
    }

    #[test]
    fn full_quarantine_ledger_still_contains_the_entity() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        for id in 0..12u64 {
            vairagya
                .quarantine(&mut kernel, authority, &mut pramana, EntityId(100 + id))
                .unwrap();
        }
        assert!(vairagya.is_full());
        kernel.admit(authority, EntityId::SAMPLE).unwrap();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        assert_eq!(
            vairagya.quarantine(&mut kernel, authority, &mut pramana, EntityId::SAMPLE),
            Err(super::VairagyaError::QuarantineFull)
        );
        assert!(vairagya.is_admission_frozen());
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert!(!pramana.is_admitted(EntityId::SAMPLE));
        // Overflow tombstone keeps the faulted entity quarantined even after unfreeze.
        assert!(vairagya.is_quarantined(EntityId::SAMPLE));
        kernel.admit(authority, EntityId::CORE).unwrap();
        pramana.admit(EntityId::CORE, DEFAULT_ENERGY).unwrap();
        assert!(pramana.is_live(EntityId::CORE));
        assert!(!vairagya.is_quarantined(EntityId::CORE));
    }

    #[test]
    fn repeated_fault_revoke_readmit_never_leaks_slots() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let baseline = SlotSnapshot::capture(&kernel);
        for _ in 0..64 {
            let (caller, _) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
            pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
            let stream = kernel.alloc_stream(caller).unwrap();
            kernel.stream_write(caller, stream, b"cycle").unwrap();
            vairagya
                .quarantine(&mut kernel, authority, &mut pramana, EntityId::SAMPLE)
                .unwrap();
            assert_eq!(SlotSnapshot::capture(&kernel), baseline);
            assert!(vairagya.lift(EntityId::SAMPLE));
        }
    }

    #[test]
    fn overflow_tracks_count_and_unfreezes_once_space_returns() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        for id in 0..12u64 {
            vairagya
                .quarantine(&mut kernel, authority, &mut pramana, EntityId(500 + id))
                .unwrap();
        }
        assert!(vairagya
            .quarantine(&mut kernel, authority, &mut pramana, EntityId(900))
            .is_err());
        assert_eq!(vairagya.overflow_count(), 1);
        assert!(vairagya.is_admission_frozen());
        // Cannot unfreeze while still full.
        assert!(!vairagya.unfreeze_if_space());
        assert!(vairagya.is_admission_frozen());
        // Once one slot is reclaimed, unfreezing reopens admission cleanly,
        // while the overflowed entity remains quarantined via its tombstone.
        assert!(vairagya.lift(EntityId(500)));
        assert!(vairagya.unfreeze_if_space());
        assert!(!vairagya.is_admission_frozen());
        assert!(vairagya.is_quarantined(EntityId(900)));
        assert!(vairagya.lift(EntityId(900)));
        assert!(!vairagya.is_quarantined(EntityId(900)));
    }
}
