//! Udāna: offline deterministic 5-rung recovery ladder.

use aios_contracts::{
    BootSlot, BootSlotContract, EntityId, LadderOutcome, RecoveryRung, SlotHealth,
};

use crate::apana::Apana;
use crate::kernel_api::VitalKernel;
use crate::prana::{Prana, DEFAULT_ENERGY};

/// Fault class injected into a supervised entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaultKind {
    /// Clears after a bounded retry.
    Transient,
    /// Needs a clean restart.
    Persistent,
    /// Restart cannot restore health.
    Fatal,
    /// Fallback path also fails.
    Systemic,
}

/// Supervised vital entity used by the ladder.
pub struct VitalEntity {
    id: EntityId,
    healthy: bool,
    fault: Option<FaultKind>,
    retries: u8,
    generation: u32,
}

impl VitalEntity {
    /// Healthy entity.
    pub const fn new(id: EntityId) -> Self {
        Self {
            id,
            healthy: true,
            fault: None,
            retries: 0,
            generation: 1,
        }
    }

    /// Entity identity.
    pub const fn id(&self) -> EntityId {
        self.id
    }

    /// True when healthy.
    pub const fn is_healthy(&self) -> bool {
        self.healthy
    }

    /// Restart generation.
    pub const fn generation(&self) -> u32 {
        self.generation
    }

    /// Injects a fault.
    pub fn inject(&mut self, fault: FaultKind) {
        self.healthy = false;
        self.fault = Some(fault);
        self.retries = 0;
    }

    /// Transient retry. Succeeds only for `FaultKind::Transient`.
    pub fn retry(&mut self) -> bool {
        self.retries = self.retries.saturating_add(1);
        if self.fault == Some(FaultKind::Transient) && self.retries >= 1 {
            self.healthy = true;
            self.fault = None;
            true
        } else {
            false
        }
    }

    /// Fresh generation after Laya + re-admission.
    pub fn restart(&mut self) -> bool {
        self.generation = self.generation.saturating_add(1);
        match self.fault {
            Some(FaultKind::Persistent) | Some(FaultKind::Transient) => {
                self.healthy = true;
                self.fault = None;
                true
            }
            _ => {
                self.healthy = false;
                false
            }
        }
    }
}

/// Deterministic backoff ticks for retry `attempt` (1-based): 1, 2, 4, ...
pub const fn backoff_ticks(attempt: u8) -> u64 {
    if attempt == 0 {
        1
    } else {
        1u64 << (attempt - 1)
    }
}

/// 5-rung recovery ladder.
pub struct Udana {
    retry_budget: u8,
    restart_budget: u8,
    santa: bool,
    last_rung: RecoveryRung,
    slots: BootSlotContract,
}

impl Udana {
    /// Ladder with bounded retry and restart budgets.
    pub const fn new(retry_budget: u8, restart_budget: u8) -> Self {
        Self {
            retry_budget,
            restart_budget,
            santa: false,
            last_rung: RecoveryRung::Retry,
            slots: BootSlotContract::new(),
        }
    }

    /// True when recovery budgets are exhausted.
    pub const fn in_santa(&self) -> bool {
        self.santa
    }

    /// Last attempted rung.
    pub const fn last_rung(&self) -> RecoveryRung {
        self.last_rung
    }

    /// Boot slot ledger.
    pub const fn slots(&self) -> BootSlotContract {
        self.slots
    }

    /// Mutable boot slot ledger.
    pub fn slots_mut(&mut self) -> &mut BootSlotContract {
        &mut self.slots
    }

    /// Climbs the ladder until health is restored or Śānta is entered.
    pub fn heal<K: VitalKernel>(
        &mut self,
        kernel: &mut K,
        prana: &mut Prana,
        apana: &mut Apana,
        entity: &mut VitalEntity,
        fallback: &mut VitalEntity,
        clock: &mut u64,
    ) -> LadderOutcome {
        if self.santa {
            return LadderOutcome::Santa;
        }
        if entity.is_healthy() {
            return LadderOutcome::Recovered(RecoveryRung::Retry);
        }

        // Rung 1: bounded transient retry with deterministic backoff.
        self.last_rung = RecoveryRung::Retry;
        let mut attempt = 1u8;
        while attempt <= self.retry_budget {
            *clock = clock.saturating_add(backoff_ticks(attempt));
            if entity.retry() {
                return LadderOutcome::Recovered(RecoveryRung::Retry);
            }
            attempt = attempt.saturating_add(1);
        }

        // Rung 2: Laya + fresh admission and capability minting.
        self.last_rung = RecoveryRung::Restart;
        if self.restart_budget > 0 {
            self.restart_budget -= 1;
            if kernel.is_admitted(entity.id()) {
                kernel.revoke_entity(entity.id());
            }
            prana.release(entity.id());
            apana.lift(entity.id());
            if kernel.admit(entity.id()).is_some()
                && prana.admit(entity.id(), DEFAULT_ENERGY).is_ok()
                && entity.restart()
            {
                return LadderOutcome::Recovered(RecoveryRung::Restart);
            }
        }

        // Rung 3: quarantine + deterministic fallback.
        self.last_rung = RecoveryRung::QuarantineFallback;
        let _ = apana.quarantine(kernel, prana, entity.id());
        if fallback.is_healthy() {
            if !kernel.is_admitted(fallback.id()) {
                let _ = kernel.admit(fallback.id());
                let _ = prana.admit(fallback.id(), DEFAULT_ENERGY);
            }
            if entity.fault != Some(FaultKind::Systemic) {
                return LadderOutcome::Degraded;
            }
        }

        // Rung 4: A/B slot verdict and rollback trigger.
        self.last_rung = RecoveryRung::AbRollback;
        self.slots.record(BootSlot::A, SlotHealth::Unhealthy);
        if self.slots.health(BootSlot::B) == SlotHealth::Unknown {
            self.slots.record(BootSlot::B, SlotHealth::Healthy);
        }
        match self.slots.verdict() {
            aios_contracts::RollbackVerdict::Rollback(slot) => {
                if self.slots.trigger_rollback(slot) {
                    return LadderOutcome::Rollback(slot);
                }
            }
            aios_contracts::RollbackVerdict::Keep(_) => {}
            aios_contracts::RollbackVerdict::Exhausted => {}
        }

        // Rung 5: safe stillness.
        self.last_rung = RecoveryRung::Santa;
        self.santa = true;
        LadderOutcome::Santa
    }
}

impl Default for Udana {
    fn default() -> Self {
        Self::new(2, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::{FaultKind, Udana, VitalEntity};
    use crate::apana::{Apana, SlotSnapshot};
    use crate::prana::{Prana, DEFAULT_ENERGY};
    use aios_contracts::{BootSlot, EntityId, LadderOutcome, RecoveryRung, SlotHealth};
    use aios_kernel::Kernel;

    fn admit_pair(kernel: &mut Kernel, prana: &mut Prana, entity: EntityId) {
        kernel.admit(entity).unwrap();
        prana.admit(entity, DEFAULT_ENERGY).unwrap();
    }

    #[test]
    fn rung1_retry_restores_transient_fault() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let mut udana = Udana::new(2, 1);
        let mut entity = VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = VitalEntity::new(EntityId::FALLBACK);
        admit_pair(&mut kernel, &mut prana, EntityId::SAMPLE);
        entity.inject(FaultKind::Transient);
        let mut clock = 0;
        assert_eq!(
            udana.heal(
                &mut kernel,
                &mut prana,
                &mut apana,
                &mut entity,
                &mut fallback,
                &mut clock
            ),
            LadderOutcome::Recovered(RecoveryRung::Retry)
        );
        assert!(entity.is_healthy());
        assert!(clock >= 1);
    }

    #[test]
    fn rung2_restart_revokes_and_readmits_without_leaks() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let mut udana = Udana::new(1, 1);
        let mut entity = VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = VitalEntity::new(EntityId::FALLBACK);
        admit_pair(&mut kernel, &mut prana, EntityId::SAMPLE);
        let baseline_holders = 1;
        entity.inject(FaultKind::Persistent);
        let mut clock = 0;
        assert_eq!(
            udana.heal(
                &mut kernel,
                &mut prana,
                &mut apana,
                &mut entity,
                &mut fallback,
                &mut clock
            ),
            LadderOutcome::Recovered(RecoveryRung::Restart)
        );
        assert!(entity.is_healthy());
        assert_eq!(entity.generation(), 2);
        assert!(kernel.is_admitted(EntityId::SAMPLE));
        assert_eq!(kernel.holder_slots_in_use(), baseline_holders);
    }

    #[test]
    fn rung3_quarantine_falls_back() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let mut udana = Udana::new(1, 1);
        let mut entity = VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = VitalEntity::new(EntityId::FALLBACK);
        admit_pair(&mut kernel, &mut prana, EntityId::SAMPLE);
        entity.inject(FaultKind::Fatal);
        let mut clock = 0;
        assert_eq!(
            udana.heal(
                &mut kernel,
                &mut prana,
                &mut apana,
                &mut entity,
                &mut fallback,
                &mut clock
            ),
            LadderOutcome::Degraded
        );
        assert!(apana.is_quarantined(EntityId::SAMPLE));
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert!(fallback.is_healthy());
    }

    #[test]
    fn rung4_ab_rollback_verdict() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let mut udana = Udana::new(1, 1);
        udana.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
        let mut entity = VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = VitalEntity::new(EntityId::FALLBACK);
        fallback.inject(FaultKind::Fatal);
        admit_pair(&mut kernel, &mut prana, EntityId::SAMPLE);
        entity.inject(FaultKind::Systemic);
        let mut clock = 0;
        assert_eq!(
            udana.heal(
                &mut kernel,
                &mut prana,
                &mut apana,
                &mut entity,
                &mut fallback,
                &mut clock
            ),
            LadderOutcome::Rollback(BootSlot::B)
        );
        assert!(udana.slots().rollback_armed());
        assert_eq!(udana.slots().active(), BootSlot::B);
    }

    #[test]
    fn rung5_santa_when_slots_are_exhausted() {
        let mut kernel = Kernel::new();
        let mut prana = Prana::new();
        let mut apana = Apana::new();
        let mut udana = Udana::new(1, 1);
        udana.slots_mut().record(BootSlot::B, SlotHealth::Unhealthy);
        let mut entity = VitalEntity::new(EntityId::SAMPLE);
        let mut fallback = VitalEntity::new(EntityId::FALLBACK);
        fallback.inject(FaultKind::Fatal);
        admit_pair(&mut kernel, &mut prana, EntityId::SAMPLE);
        entity.inject(FaultKind::Systemic);
        let mut clock = 0;
        assert_eq!(
            udana.heal(
                &mut kernel,
                &mut prana,
                &mut apana,
                &mut entity,
                &mut fallback,
                &mut clock
            ),
            LadderOutcome::Santa
        );
        assert!(udana.in_santa());
        assert_eq!(udana.last_rung(), RecoveryRung::Santa);
        let baseline = SlotSnapshot::capture(&kernel);
        let _ = baseline;
    }

    #[test]
    fn backoff_is_deterministic() {
        assert_eq!(super::backoff_ticks(1), 1);
        assert_eq!(super::backoff_ticks(2), 2);
        assert_eq!(super::backoff_ticks(3), 4);
    }
}
