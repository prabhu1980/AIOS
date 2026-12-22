//! Apāna: quarantine, Laya dissolution, and leak-free slot reclamation.

use aios_contracts::{EntityId, VitalityAuthority};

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

/// Quarantine failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApanaError {
    /// L1 revocation failed.
    RevokeFailed,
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

    /// True when the quarantine ledger has no free slot.
    pub fn is_full(&self) -> bool {
        self.quarantined.iter().all(Option::is_some)
    }

    /// Idempotent dual release of L1 holder and Prāṇa record.
    pub fn release_both<K: VitalKernel>(
        &self,
        kernel: &mut K,
        authority: VitalityAuthority,
        prana: &mut Prana,
        entity: EntityId,
    ) -> Result<(), ApanaError> {
        if kernel.is_admitted(entity) && !kernel.revoke_entity(authority, entity) {
            return Err(ApanaError::RevokeFailed);
        }
        prana.release(entity);
        if kernel.is_admitted(entity) || kernel.pending_len(entity) != 0 {
            return Err(ApanaError::RevokeFailed);
        }
        Ok(())
    }

    /// Quarantines `entity`. A full ledger still contains the entity.
    pub fn quarantine<K: VitalKernel>(
        &mut self,
        kernel: &mut K,
        authority: VitalityAuthority,
        prana: &mut Prana,
        entity: EntityId,
    ) -> Result<(), ApanaError> {
        self.release_both(kernel, authority, prana, entity)?;
        if self.is_quarantined(entity) {
            return Ok(());
        }
        if let Some(slot) = self.quarantined.iter().position(Option::is_none) {
            self.quarantined[slot] = Some(entity);
        }
        Ok(())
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
    use crate::kernel_api::VitalKernel;
    use crate::prana::{Prana, DEFAULT_ENERGY};
    use aios_contracts::{
        CadenceBand, CallerContext, CapabilityHandle, EntityId, FlowMeta, IpcMessage, IpcOp,
        RingError, Signal, SignalHandle, StreamError, VitalityAuthority,
    };
    use aios_kernel::Kernel;

    struct KernelL1<'a> {
        kernel: &'a mut Kernel,
    }

    impl VitalKernel for KernelL1<'_> {
        fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
            self.kernel.mint_vitality()
        }
        fn admit(
            &mut self,
            authority: VitalityAuthority,
            entity: EntityId,
        ) -> Option<(CallerContext, CapabilityHandle)> {
            self.kernel.admit(authority, entity)
        }
        fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool {
            self.kernel.revoke_entity(authority, entity)
        }
        fn ipc_send(
            &mut self,
            caller: CallerContext,
            message: IpcMessage,
        ) -> Result<u64, RingError> {
            self.kernel.ipc_send(caller, message)
        }
        fn ipc_recv(
            &mut self,
            caller: CallerContext,
            capability: CapabilityHandle,
        ) -> Result<Signal, RingError> {
            self.kernel.ipc_recv(caller, capability)
        }
        fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
            self.kernel.alloc_stream(caller)
        }
        fn grant_stream_read(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            receiver: EntityId,
        ) -> Option<SignalHandle> {
            self.kernel.grant_stream_read(caller, handle, receiver)
        }
        fn stream_write(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            data: &[u8],
        ) -> Result<(), StreamError> {
            self.kernel.stream_write(caller, handle, data)
        }
        fn stream_read(
            &self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<&[u8], StreamError> {
            self.kernel.stream_read(caller, handle)
        }
        fn release_stream(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<(), StreamError> {
            self.kernel.release_stream(caller, handle)
        }
        fn capability_slots_in_use(&self) -> usize {
            self.kernel.capability_slots_in_use()
        }
        fn stream_slots_in_use(&self) -> usize {
            self.kernel.stream_slots_in_use()
        }
        fn holder_slots_in_use(&self) -> usize {
            self.kernel.holder_slots_in_use()
        }
        fn is_admitted(&self, entity: EntityId) -> bool {
            self.kernel.is_admitted(entity)
        }
        fn pending_len(&self, entity: EntityId) -> usize {
            self.kernel.pending_len(entity)
        }
    }

    fn armed() -> (Kernel, VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    #[test]
    fn quarantine_purges_queued_and_stashed_ipc_and_restores_slots() {
        let (mut raw, authority) = armed();
        let mut kernel = KernelL1 { kernel: &mut raw };
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let baseline = SlotSnapshot::capture(&kernel);
        let (sample, sample_cap) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
        let (core, core_cap) = kernel.admit(authority, EntityId::CORE).unwrap();
        prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        prana.admit(EntityId::CORE, DEFAULT_ENERGY).unwrap();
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
        apana
            .quarantine(&mut kernel, authority, &mut prana, EntityId::SAMPLE)
            .unwrap();
        assert!(apana.is_quarantined(EntityId::SAMPLE));
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert_eq!(kernel.pending_len(EntityId::CORE), 0);
        assert_eq!(kernel.ipc_recv(core, core_cap), Err(RingError::Empty));
        assert!(matches!(
            kernel.ipc_recv(sample, sample_cap),
            Err(RingError::Denied)
        ));
        apana
            .release_both(&mut kernel, authority, &mut prana, EntityId::CORE)
            .unwrap();
        apana
            .release_both(&mut kernel, authority, &mut prana, EntityId::CORE)
            .unwrap();
        assert_eq!(SlotSnapshot::capture(&kernel), baseline);
    }

    #[test]
    fn full_quarantine_ledger_still_contains_the_entity() {
        let (mut raw, authority) = armed();
        let mut kernel = KernelL1 { kernel: &mut raw };
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        for id in 0..12u64 {
            apana
                .quarantine(&mut kernel, authority, &mut prana, EntityId(100 + id))
                .unwrap();
        }
        assert!(apana.is_full());
        kernel.admit(authority, EntityId::SAMPLE).unwrap();
        prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        apana
            .quarantine(&mut kernel, authority, &mut prana, EntityId::SAMPLE)
            .unwrap();
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert!(!prana.is_admitted(EntityId::SAMPLE));
    }

    #[test]
    fn repeated_fault_revoke_readmit_never_leaks_slots() {
        let (mut raw, authority) = armed();
        let mut kernel = KernelL1 { kernel: &mut raw };
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let baseline = SlotSnapshot::capture(&kernel);
        for _ in 0..64 {
            let (caller, _) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
            prana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
            let stream = kernel.alloc_stream(caller).unwrap();
            kernel.stream_write(caller, stream, b"cycle").unwrap();
            apana
                .quarantine(&mut kernel, authority, &mut prana, EntityId::SAMPLE)
                .unwrap();
            assert_eq!(SlotSnapshot::capture(&kernel), baseline);
            assert!(apana.lift(EntityId::SAMPLE));
        }
    }
}
