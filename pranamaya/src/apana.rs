//! Apāna: quarantine, Laya dissolution, and leak-free slot reclamation.

use aios_contracts::EntityId;

use crate::kernel_api::VitalKernel;
use crate::prana::{Prana, MAX_ADMITTED};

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

/// Quarantine ledger. Dissolution always goes through L1 `revoke_entity`.
pub struct Apana {
    quarantined: [Option<EntityId>; MAX_ADMITTED],
}

impl Apana {
    /// Empty quarantine table.
    pub const fn new() -> Self {
        Self {
            quarantined: [None; MAX_ADMITTED],
        }
    }

    /// True when `entity` is quarantined.
    pub fn is_quarantined(&self, entity: EntityId) -> bool {
        self.quarantined.contains(&Some(entity))
    }

    /// Number of quarantined entities.
    pub fn quarantined_count(&self) -> usize {
        self.quarantined
            .iter()
            .filter(|entry| entry.is_some())
            .count()
    }

    /// Quarantines `entity`: Laya revocation, mailbox purge, vital-table release.
    pub fn quarantine<K: VitalKernel>(
        &mut self,
        kernel: &mut K,
        prana: &mut Prana,
        entity: EntityId,
    ) -> bool {
        if self.is_quarantined(entity) {
            return kernel.revoke_entity(entity) || !kernel.is_admitted(entity);
        }
        let Some(slot) = self.quarantined.iter().position(Option::is_none) else {
            return false;
        };
        let revoked = if kernel.is_admitted(entity) {
            kernel.revoke_entity(entity)
        } else {
            true
        };
        if !revoked {
            return false;
        }
        prana.release(entity);
        self.quarantined[slot] = Some(entity);
        kernel.pending_len(entity) == 0 && !kernel.is_admitted(entity)
    }

    /// Clears a quarantine mark so a later fresh admission can proceed.
    pub fn lift(&mut self, entity: EntityId) -> bool {
        if let Some(index) = self
            .quarantined
            .iter()
            .position(|entry| *entry == Some(entity))
        {
            self.quarantined[index] = None;
            true
        } else {
            false
        }
    }
}

impl Default for Apana {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{Apana, SlotSnapshot};
    use crate::prana::{Prana, DEFAULT_ENERGY};
    use aios_contracts::{CadenceBand, EntityId, FlowMeta, IpcMessage, IpcOp};
    use aios_kernel::Kernel;

    #[test]
    fn quarantine_revokes_and_leaves_zero_slots() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let baseline = SlotSnapshot::capture(&kernel);
        let (sample, sample_cap) = kernel.admit(EntityId::SAMPLE).unwrap();
        let (core, core_cap) = kernel.admit(EntityId::CORE).unwrap();
        prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        prana.admit(EntityId::CORE, DEFAULT_ENERGY).unwrap();
        let stream = kernel.alloc_stream(sample).unwrap();
        kernel.stream_write(sample, stream, b"vital").unwrap();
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
        assert!(apana.quarantine(&mut kernel, &mut prana, EntityId::SAMPLE));
        assert!(apana.is_quarantined(EntityId::SAMPLE));
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert!(kernel.ipc_recv(sample, sample_cap).is_err());
        assert!(kernel.stream_read(sample, stream).is_err());
        assert_eq!(kernel.pending_len(EntityId::CORE), 0);
        assert!(kernel.ipc_recv(core, core_cap).is_err());
        assert!(kernel.revoke_entity(EntityId::CORE));
        prana.release(EntityId::CORE);
        assert_eq!(SlotSnapshot::capture(&kernel), baseline);
    }

    #[test]
    fn repeated_fault_revoke_readmit_never_leaks_slots() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let baseline = SlotSnapshot::capture(&kernel);
        for _ in 0..64 {
            let (caller, _) = kernel.admit(EntityId::SAMPLE).unwrap();
            prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
            let stream = kernel.alloc_stream(caller).unwrap();
            kernel.stream_write(caller, stream, b"cycle").unwrap();
            assert!(apana.quarantine(&mut kernel, &mut prana, EntityId::SAMPLE));
            assert_eq!(SlotSnapshot::capture(&kernel), baseline);
            assert!(apana.lift(EntityId::SAMPLE));
        }
        assert_eq!(kernel.holder_slots_in_use(), 0);
        assert_eq!(kernel.capability_slots_in_use(), 0);
        assert_eq!(kernel.stream_slots_in_use(), 0);
    }
}
