//! Niścaya: offline deterministic 5-rung recovery ladder.

use aios_contracts::{CapabilityHandle, EntityId, LadderOutcome, RecoveryRung};

use crate::bija::{BootSlotLedger, RollbackVerdict};
use crate::kernel_api::VitalKernel;
use crate::pramana::{Pramana, DEFAULT_ENERGY, MAX_ADMITTED};
use crate::vairagya::Vairagya;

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
#[derive(Clone, Copy)]
pub struct DiscernedEntity {
    id: EntityId,
    healthy: bool,
    fault: Option<FaultKind>,
    retries: u8,
    restarts: u8,
    resume: RecoveryRung,
    probe_deadline: Option<u64>,
    generation: u32,
}

impl DiscernedEntity {
    /// Healthy entity.
    pub const fn new(id: EntityId) -> Self {
        Self {
            id,
            healthy: true,
            fault: None,
            retries: 0,
            restarts: 0,
            resume: RecoveryRung::Retry,
            probe_deadline: None,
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

    /// Current fault, if any.
    pub const fn fault(&self) -> Option<FaultKind> {
        self.fault
    }

    /// Injects a fault.
    pub fn inject(&mut self, fault: FaultKind) {
        self.healthy = false;
        self.fault = Some(fault);
        self.retries = 0;
        self.restarts = 0;
        self.resume = RecoveryRung::Retry;
        self.probe_deadline = None;
    }

    /// Transient retry. Succeeds only for `FaultKind::Transient`.
    fn retry(&mut self, live: bool) -> bool {
        self.retries = self.retries.saturating_add(1);
        if live && self.fault == Some(FaultKind::Transient) {
            self.healthy = true;
            self.fault = None;
            true
        } else {
            false
        }
    }

    /// Only Buddhi may mark a replacement ready after receiving a fresh reply.
    pub(crate) fn confirm_probe(&mut self, tick: u64) -> bool {
        if self.probe_deadline.is_none_or(|deadline| tick > deadline) {
            return false;
        }
        self.probe_deadline = None;
        self.healthy = true;
        self.fault = None;
        self.resume = RecoveryRung::Retry;
        true
    }

    /// Fresh generation after Laya + re-admission.
    fn restart(&mut self, tick: u64) -> bool {
        self.generation = self.generation.saturating_add(1);
        match self.fault {
            Some(FaultKind::Persistent) | Some(FaultKind::Transient) => {
                self.probe_deadline = Some(tick.saturating_add(crate::pramana::HEARTBEAT_TIMEOUT));
                true
            }
            _ => {
                self.healthy = false;
                false
            }
        }
    }
}

/// Next rung. Escalation order lives here, not in contracts.
pub const fn next_rung(rung: RecoveryRung) -> RecoveryRung {
    match rung {
        RecoveryRung::Retry => RecoveryRung::Restart,
        RecoveryRung::Restart => RecoveryRung::QuarantineFallback,
        RecoveryRung::QuarantineFallback => RecoveryRung::AbRollback,
        RecoveryRung::AbRollback | RecoveryRung::Santa => RecoveryRung::Santa,
    }
}

/// Deterministic backoff ticks for retry `attempt` (1-based). Caps the shift.
pub const fn backoff_ticks(attempt: u8) -> u64 {
    if attempt == 0 {
        1
    } else {
        let shift = if attempt > 63 { 62 } else { attempt - 1 };
        1u64 << shift
    }
}

/// Borrowed inputs for one Niścaya climb.
pub struct HealRequest<'a, K: VitalKernel> {
    /// L1 surface.
    pub kernel: &'a mut K,
    /// Lifecycle authority.
    pub authority: K::Authority,
    /// Vital table.
    pub pramana: &'a mut Pramana,
    /// Quarantine ledger.
    pub vairagya: &'a mut Vairagya,
    /// Faulted entity.
    pub entity: &'a mut DiscernedEntity,
    /// Fallback entity.
    pub fallback: &'a mut DiscernedEntity,
    /// Recovery clock.
    pub clock: &'a mut u64,
}

/// Recovery result plus any newly minted L1 caller tokens.
pub struct HealReport<C: Copy> {
    /// Ladder outcome.
    pub outcome: LadderOutcome,
    /// Fresh caller minted by a successful restart.
    pub restarted: Option<(C, CapabilityHandle)>,
    /// Caller minted or reused for the fallback entity.
    pub fallback: Option<(C, CapabilityHandle)>,
}

/// 5-rung recovery ladder.
pub struct Niscaya {
    retry_budget: u8,
    restart_budget: u8,
    santa: bool,
    last_rung: RecoveryRung,
    slots: BootSlotLedger,
    backoffs: [Option<(EntityId, u64)>; MAX_ADMITTED],
    last_ready_at: u64,
}

impl Niscaya {
    /// Ladder with bounded retry and restart budgets.
    pub const fn new(retry_budget: u8, restart_budget: u8) -> Self {
        Self {
            retry_budget,
            restart_budget,
            santa: false,
            last_rung: RecoveryRung::Retry,
            slots: BootSlotLedger::new(),
            backoffs: [None; MAX_ADMITTED],
            last_ready_at: 0,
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
    pub const fn slots(&self) -> BootSlotLedger {
        self.slots
    }

    /// Mutable boot slot ledger.
    pub fn slots_mut(&mut self) -> &mut BootSlotLedger {
        &mut self.slots
    }

    /// Earliest trusted tick at which the most recently recorded recovery retry may proceed (Kāla).
    pub const fn recovery_ready_at(&self) -> u64 {
        self.last_ready_at
    }

    /// True once `tick` has reached the most recently recorded recovery backoff deadline.
    pub const fn recovery_ready(&self, tick: u64) -> bool {
        tick >= self.last_ready_at
    }

    /// Per-entity Kāla backoff deadline, if one is active for `entity`.
    pub fn entity_ready_at(&self, entity: EntityId) -> Option<u64> {
        self.backoffs
            .iter()
            .flatten()
            .find(|(id, _)| *id == entity)
            .map(|(_, ready_at)| *ready_at)
    }

    /// True when `entity` is currently gated by its own Kāla backoff deadline.
    pub fn is_backoff_gated(&self, entity: EntityId, now: u64) -> bool {
        self.entity_ready_at(entity)
            .map(|ready_at| now < ready_at)
            .unwrap_or(false)
    }

    /// Records the Kāla backoff deadline for `entity` without disturbing other entities.
    pub fn record_backoff(&mut self, entity: EntityId, outcome: LadderOutcome, ready_at: u64) {
        self.last_ready_at = ready_at;
        if matches!(outcome, LadderOutcome::Recovered(_)) {
            self.clear_backoff(entity);
            return;
        }
        if let Some(entry) = self
            .backoffs
            .iter_mut()
            .flatten()
            .find(|(id, _)| *id == entity)
        {
            entry.1 = ready_at;
            return;
        }
        if let Some(slot) = self.backoffs.iter().position(Option::is_none) {
            self.backoffs[slot] = Some((entity, ready_at));
        }
    }

    /// Clears `entity`'s backoff entry (called on recovery or dissolution/forget).
    pub fn clear_backoff(&mut self, entity: EntityId) {
        if let Some(idx) = self
            .backoffs
            .iter()
            .position(|entry| entry.map(|(id, _)| id) == Some(entity))
        {
            self.backoffs[idx] = None;
        }
    }

    /// Begins a fresh recovery cycle after `Śānta` stillness, preserving the
    /// boot-slot ledger (the *bīja* remembered across cycles).
    pub fn reset_cycle(&mut self, retry_budget: u8, restart_budget: u8) {
        self.retry_budget = retry_budget;
        self.restart_budget = restart_budget;
        self.santa = false;
        self.last_rung = RecoveryRung::Retry;
        self.backoffs = [None; MAX_ADMITTED];
        self.last_ready_at = 0;
    }

    /// Climbs the ladder until health is restored or Śānta is entered.
    pub fn heal<K: VitalKernel>(&mut self, req: HealRequest<'_, K>) -> LadderOutcome {
        self.heal_report(req).outcome
    }

    /// Climbs the ladder and returns any replacement caller tokens.
    pub fn heal_report<K: VitalKernel>(
        &mut self,
        req: HealRequest<'_, K>,
    ) -> HealReport<K::Caller> {
        let HealRequest {
            kernel,
            authority,
            pramana,
            vairagya,
            entity,
            fallback,
            clock,
        } = req;
        let mut report = HealReport {
            outcome: LadderOutcome::Santa,
            restarted: None,
            fallback: None,
        };
        if self.santa {
            return report;
        }
        if let Some(deadline) = entity.probe_deadline {
            if *clock <= deadline && pramana.is_live(entity.id()) && kernel.is_admitted(entity.id())
            {
                report.outcome = LadderOutcome::AwaitingProbe;
                return report;
            }
            // An unverified replacement must not leave the service waiting forever.
            entity.probe_deadline = None;
            entity.resume = RecoveryRung::QuarantineFallback;
        }
        if entity.is_healthy() {
            report.outcome = LadderOutcome::Recovered(RecoveryRung::Retry);
            return report;
        }

        if entity.resume == RecoveryRung::Retry {
            self.last_rung = RecoveryRung::Retry;
            if entity.retries < self.retry_budget {
                let now = *clock;
                let due = self.entity_ready_at(entity.id());
                if let Some(ready_at) = due {
                    if now < ready_at {
                        report.outcome = LadderOutcome::Waiting { ready_at };
                        return report;
                    }
                    // One attempt per wake. Base the next deadline on actual elapsed time.
                    self.clear_backoff(entity.id());
                    let live = pramana.is_live(entity.id()) && kernel.is_admitted(entity.id());
                    if entity.retry(live) {
                        report.outcome = LadderOutcome::Recovered(RecoveryRung::Retry);
                        return report;
                    }
                }
                if entity.retries < self.retry_budget {
                    if let Some(ready_at) = now.checked_add(backoff_ticks(entity.retries + 1)) {
                        report.outcome = LadderOutcome::Waiting { ready_at };
                        self.record_backoff(entity.id(), report.outcome, ready_at);
                        if self.entity_ready_at(entity.id()).is_some() {
                            return report;
                        }
                    }
                    // No representable future deadline or timer capacity: fail boundedly.
                }
            }
            entity.resume = RecoveryRung::Restart;
        }

        if entity.resume as u8 <= RecoveryRung::Restart as u8 {
            self.last_rung = RecoveryRung::Restart;
            if entity.restarts < self.restart_budget {
                entity.restarts += 1;
                if vairagya
                    .release_both(kernel, authority, pramana, entity.id())
                    .is_err()
                {
                    report.outcome = self.escalate_or_santa(entity, RecoveryRung::Restart);
                    return report;
                }
                if vairagya.is_admission_frozen() {
                    entity.resume = RecoveryRung::AbRollback;
                } else {
                    vairagya.lift(entity.id());
                    if let Some(admitted) = kernel.admit(authority, entity.id()) {
                        if pramana.admit(entity.id(), DEFAULT_ENERGY).is_ok()
                            && entity.restart(*clock)
                        {
                            entity.resume = RecoveryRung::Retry;
                            report.outcome = LadderOutcome::AwaitingProbe;
                            report.restarted = Some(admitted);
                            return report;
                        }
                        let _ = vairagya.release_both(kernel, authority, pramana, entity.id());
                    }
                }
            }
            if entity.resume as u8 <= RecoveryRung::Restart as u8 {
                entity.resume = RecoveryRung::QuarantineFallback;
            }
        }

        if entity.resume as u8 <= RecoveryRung::QuarantineFallback as u8 {
            self.last_rung = RecoveryRung::QuarantineFallback;
            if vairagya
                .quarantine(kernel, authority, pramana, entity.id())
                .is_err()
            {
                report.outcome = self.escalate_or_santa(entity, RecoveryRung::QuarantineFallback);
                return report;
            }
            if fallback.is_healthy() && entity.fault() != Some(FaultKind::Systemic) {
                if vairagya.is_admission_frozen() && !kernel.is_admitted(fallback.id()) {
                    entity.resume = RecoveryRung::AbRollback;
                    report.outcome =
                        self.escalate_or_santa(entity, RecoveryRung::QuarantineFallback);
                    return report;
                }
                if !kernel.is_admitted(fallback.id()) {
                    match kernel.admit(authority, fallback.id()) {
                        Some(admitted) => report.fallback = Some(admitted),
                        None => {
                            let _ =
                                vairagya.release_both(kernel, authority, pramana, fallback.id());
                            report.outcome =
                                self.escalate_or_santa(entity, RecoveryRung::QuarantineFallback);
                            return report;
                        }
                    }
                }
                if !pramana.is_admitted(fallback.id())
                    && pramana.admit(fallback.id(), DEFAULT_ENERGY).is_err()
                {
                    let _ = vairagya.release_both(kernel, authority, pramana, fallback.id());
                    report.outcome =
                        self.escalate_or_santa(entity, RecoveryRung::QuarantineFallback);
                    return report;
                }
                if !kernel.is_admitted(fallback.id())
                    || !pramana.is_admitted(fallback.id())
                    || !pramana.is_live(fallback.id())
                    || vairagya.is_quarantined(fallback.id())
                {
                    report.outcome =
                        self.escalate_or_santa(entity, RecoveryRung::QuarantineFallback);
                    return report;
                }
                entity.resume = RecoveryRung::Retry;
                report.outcome = LadderOutcome::Degraded;
                return report;
            }
            entity.resume = RecoveryRung::AbRollback;
        }

        if entity.resume as u8 <= RecoveryRung::AbRollback as u8 {
            self.last_rung = RecoveryRung::AbRollback;
            match self.slots.verdict() {
                RollbackVerdict::Rollback(slot) => {
                    if self.slots.trigger_rollback(slot) {
                        entity.resume = RecoveryRung::Retry;
                        report.outcome = LadderOutcome::Rollback(slot);
                        return report;
                    }
                }
                RollbackVerdict::Keep(_) => {
                    report.outcome = LadderOutcome::Contained;
                    return report;
                }
                RollbackVerdict::Probe(slot) => {
                    report.outcome = LadderOutcome::ProbeSlot(slot);
                    return report;
                }
                RollbackVerdict::Exhausted => {}
            }
        }

        self.last_rung = RecoveryRung::Santa;
        self.santa = true;
        entity.resume = RecoveryRung::Santa;
        report.outcome = LadderOutcome::Santa;
        report
    }

    fn escalate_or_santa(
        &mut self,
        entity: &mut DiscernedEntity,
        rung: RecoveryRung,
    ) -> LadderOutcome {
        let next = next_rung(rung);
        self.last_rung = next;
        entity.resume = next;
        if next == RecoveryRung::Santa {
            self.santa = true;
            LadderOutcome::Santa
        } else {
            LadderOutcome::Escalate(rung)
        }
    }
}

impl Default for Niscaya {
    fn default() -> Self {
        Self::new(2, 1)
    }
}

#[cfg(test)]
mod tests {
    use super::{backoff_ticks, DiscernedEntity, FaultKind, Niscaya};
    use crate::ids;
    use crate::kernel_api::VitalKernel;
    use crate::pramana::{Pramana, DEFAULT_ENERGY};
    use crate::vairagya::Vairagya;
    use aios_contracts::{
        BootSlot, CapabilityHandle, EntityId, IpcMessage, LadderOutcome, RecoveryRung, RingError,
        Signal, SignalHandle, SlotHealth, StreamError,
    };
    use aios_kernel::{CallerContext, Kernel, VitalityAuthority};

    fn armed() -> (Kernel, VitalityAuthority) {
        let mut kernel = Kernel::new();
        let authority = kernel.mint_vitality().unwrap();
        (kernel, authority)
    }

    fn admit_pair(
        kernel: &mut Kernel,
        authority: VitalityAuthority,
        pramana: &mut Pramana,
        entity: EntityId,
    ) {
        kernel.admit(authority, entity).unwrap();
        pramana.admit(entity, DEFAULT_ENERGY).unwrap();
    }

    #[test]
    fn regression_35r_keep_healthy_slot_after_failed_fallback() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(0, 0);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        // Isolate the slot decision from retry and restart timing.
        entity.inject(FaultKind::Fatal);
        fallback.inject(FaultKind::Fatal);
        niscaya.slots_mut().record(BootSlot::A, SlotHealth::Healthy);
        let mut clock = 0;
        let outcome = niscaya.heal(super::HealRequest {
            kernel: &mut kernel,
            authority,
            pramana: &mut pramana,
            vairagya: &mut vairagya,
            entity: &mut entity,
            fallback: &mut fallback,
            clock: &mut clock,
        });
        assert_eq!(outcome, LadderOutcome::Contained);
        assert!(!niscaya.in_santa());
        assert_eq!(niscaya.slots().active(), BootSlot::A);
        assert!(!niscaya.slots().rollback_armed());
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
    }

    // A host test controls the clock. Production never advances its own deadline.
    fn advance_to_result<K: VitalKernel>(
        ladder: &mut Niscaya,
        req: super::HealRequest<'_, K>,
    ) -> LadderOutcome {
        for _ in 0..=u8::MAX {
            let outcome = ladder.heal(super::HealRequest {
                kernel: req.kernel,
                authority: req.authority,
                pramana: req.pramana,
                vairagya: req.vairagya,
                entity: req.entity,
                fallback: req.fallback,
                clock: req.clock,
            });
            if let LadderOutcome::Waiting { ready_at } = outcome {
                assert!(ready_at > *req.clock);
                *req.clock = ready_at;
            } else {
                return outcome;
            }
        }
        panic!("exceeded bounded retry budget");
    }

    #[test]
    fn rung1_retry_restores_transient_fault() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(2, 1);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Transient);
        let mut clock = 0;
        assert_eq!(
            advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                }
            ),
            LadderOutcome::Recovered(RecoveryRung::Retry)
        );
        assert!(clock >= 1);
    }

    #[test]
    fn retry_budgets_are_finite_and_shift_safe() {
        for budget in [0u8, 1, 64, 65, 255] {
            let (mut kernel, authority) = armed();
            let mut pramana = Pramana::new();
            let mut vairagya = Vairagya::new();
            let mut niscaya = Niscaya::new(budget, 0);
            let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
            let mut fallback = DiscernedEntity::new(ids::FALLBACK);
            fallback.inject(FaultKind::Fatal);
            admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
            entity.inject(FaultKind::Persistent);
            niscaya
                .slots_mut()
                .record(BootSlot::A, SlotHealth::Unhealthy);
            niscaya
                .slots_mut()
                .record(BootSlot::B, SlotHealth::Unhealthy);
            let mut clock = 0u64;
            let outcome = advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                },
            );
            assert_eq!(outcome, LadderOutcome::Santa);
            assert!(niscaya.in_santa());
            let _ = backoff_ticks(budget);
        }
        assert_eq!(backoff_ticks(0), 1);
        assert_eq!(backoff_ticks(1), 1);
        assert_eq!(backoff_ticks(64), 1u64 << 62);
        assert_eq!(backoff_ticks(65), 1u64 << 62);
        assert_eq!(backoff_ticks(255), 1u64 << 62);
    }

    #[test]
    fn rung3_does_not_report_degraded_when_fallback_admit_fails() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(0, 0);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Fatal);
        niscaya.slots_mut().record(BootSlot::A, SlotHealth::Healthy);
        let mut clock = 0;
        let mut refusing = RefuseFallback { inner: &mut kernel };
        let outcome = advance_to_result(
            &mut niscaya,
            crate::niscaya::HealRequest {
                kernel: &mut refusing,
                authority,
                pramana: &mut pramana,
                vairagya: &mut vairagya,
                entity: &mut entity,
                fallback: &mut fallback,
                clock: &mut clock,
            },
        );
        assert_ne!(outcome, LadderOutcome::Degraded);
        assert!(!refusing.inner.is_admitted(ids::FALLBACK));
    }

    struct RefuseFallback<'a> {
        inner: &'a mut Kernel,
    }

    impl VitalKernel for RefuseFallback<'_> {
        type Caller = CallerContext;
        type Authority = VitalityAuthority;

        fn caller_entity(caller: Self::Caller) -> EntityId {
            caller.entity()
        }
        fn caller_is_live(&self, caller: Self::Caller) -> bool {
            self.inner.caller_is_live(caller)
        }
        fn mint_vitality(&mut self) -> Option<VitalityAuthority> {
            self.inner.mint_vitality()
        }
        fn check_capability(
            &self,
            caller: Self::Caller,
            capability: CapabilityHandle,
            needed: aios_contracts::Rights,
        ) -> bool {
            self.inner.check_capability(caller, capability, needed)
        }
        fn admit(
            &mut self,
            authority: VitalityAuthority,
            entity: EntityId,
        ) -> Option<(CallerContext, CapabilityHandle)> {
            if entity == ids::FALLBACK {
                return None;
            }
            self.inner.admit(authority, entity)
        }
        fn revoke_entity(&mut self, authority: VitalityAuthority, entity: EntityId) -> bool {
            self.inner.revoke_entity(authority, entity)
        }
        fn ipc_send(
            &mut self,
            caller: CallerContext,
            message: IpcMessage,
        ) -> Result<u64, RingError> {
            self.inner.ipc_send(caller, message)
        }
        fn ipc_recv(
            &mut self,
            caller: CallerContext,
            capability: CapabilityHandle,
        ) -> Result<Signal, RingError> {
            self.inner.ipc_recv(caller, capability)
        }
        fn alloc_stream(&mut self, caller: CallerContext) -> Option<SignalHandle> {
            self.inner.alloc_stream(caller)
        }
        fn grant_stream_read(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            receiver: EntityId,
        ) -> Option<SignalHandle> {
            self.inner.grant_stream_read(caller, handle, receiver)
        }
        fn stream_write(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
            data: &[u8],
        ) -> Result<(), StreamError> {
            self.inner.stream_write(caller, handle, data)
        }
        fn stream_read(
            &self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<&[u8], StreamError> {
            self.inner.stream_read(caller, handle)
        }
        fn release_stream(
            &mut self,
            caller: CallerContext,
            handle: SignalHandle,
        ) -> Result<(), StreamError> {
            self.inner.release_stream(caller, handle)
        }
        fn capability_slots_in_use(&self) -> usize {
            self.inner.capability_slots_in_use()
        }
        fn stream_slots_in_use(&self) -> usize {
            self.inner.stream_slots_in_use()
        }
        fn holder_slots_in_use(&self) -> usize {
            self.inner.holder_slots_in_use()
        }
        fn is_admitted(&self, entity: EntityId) -> bool {
            self.inner.is_admitted(entity)
        }
        fn pending_len(&self, entity: EntityId) -> usize {
            self.inner.pending_len(entity)
        }
    }

    #[test]
    fn rung2_restart_revokes_and_readmits_without_leaks() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(1, 1);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Persistent);
        let mut clock = 0;
        assert_eq!(
            advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                }
            ),
            LadderOutcome::AwaitingProbe
        );
        assert!(!entity.is_healthy(), "readmission still requires live IPC");
        assert_eq!(entity.generation(), 2);
        assert!(kernel.is_admitted(EntityId::SAMPLE));
        assert_eq!(kernel.holder_slots_in_use(), 1);
    }

    #[test]
    fn rung3_quarantine_falls_back() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(1, 1);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Fatal);
        let mut clock = 0;
        assert_eq!(
            advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                }
            ),
            LadderOutcome::Degraded
        );
        assert!(vairagya.is_quarantined(EntityId::SAMPLE));
        assert!(!kernel.is_admitted(EntityId::SAMPLE));
        assert!(pramana.is_live(ids::FALLBACK));
    }

    #[test]
    fn rung5_santa_when_slots_are_exhausted() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(1, 1);
        niscaya
            .slots_mut()
            .record(BootSlot::A, SlotHealth::Unhealthy);
        niscaya
            .slots_mut()
            .record(BootSlot::B, SlotHealth::Unhealthy);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        fallback.inject(FaultKind::Fatal);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Systemic);
        let mut clock = 0;
        assert_eq!(
            advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                }
            ),
            LadderOutcome::Santa
        );
        assert!(niscaya.in_santa());
    }

    #[test]
    fn failed_rung3_advances_to_rollback_on_the_next_heal() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(0, 0);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Fatal);
        niscaya
            .slots_mut()
            .record(BootSlot::A, SlotHealth::Unhealthy);
        niscaya.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
        let mut clock = 0;
        let mut refusing = RefuseFallback { inner: &mut kernel };
        let first = advance_to_result(
            &mut niscaya,
            crate::niscaya::HealRequest {
                kernel: &mut refusing,
                authority,
                pramana: &mut pramana,
                vairagya: &mut vairagya,
                entity: &mut entity,
                fallback: &mut fallback,
                clock: &mut clock,
            },
        );
        assert_eq!(
            first,
            LadderOutcome::Escalate(RecoveryRung::QuarantineFallback)
        );
        let second = advance_to_result(
            &mut niscaya,
            crate::niscaya::HealRequest {
                kernel: &mut refusing,
                authority,
                pramana: &mut pramana,
                vairagya: &mut vairagya,
                entity: &mut entity,
                fallback: &mut fallback,
                clock: &mut clock,
            },
        );
        assert_eq!(second, LadderOutcome::Rollback(BootSlot::B));
    }

    #[test]
    fn restart_returns_the_replacement_caller() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(0, 1);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        let (original, _) = kernel.admit(authority, EntityId::SAMPLE).unwrap();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        entity.inject(FaultKind::Persistent);
        let mut clock = 0;
        let report = niscaya.heal_report(crate::niscaya::HealRequest {
            kernel: &mut kernel,
            authority,
            pramana: &mut pramana,
            vairagya: &mut vairagya,
            entity: &mut entity,
            fallback: &mut fallback,
            clock: &mut clock,
        });
        assert_eq!(report.outcome, LadderOutcome::AwaitingProbe);
        let (fresh, _) = report.restarted.expect("restart caller");
        assert_ne!(fresh, original);
        assert!(kernel.caller_is_live(fresh));
        assert!(!kernel.caller_is_live(original));
    }

    #[test]
    fn admission_freeze_refuses_restart_and_escalates_to_rollback() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        for id in 0..12u64 {
            vairagya
                .quarantine(&mut kernel, authority, &mut pramana, EntityId(200 + id))
                .unwrap();
        }
        kernel.admit(authority, EntityId::SAMPLE).unwrap();
        pramana.admit(EntityId::SAMPLE, DEFAULT_ENERGY).unwrap();
        assert_eq!(
            vairagya.quarantine(&mut kernel, authority, &mut pramana, EntityId(300)),
            Err(crate::vairagya::VairagyaError::QuarantineFull)
        );
        assert!(vairagya.is_admission_frozen());
        assert!(pramana.is_admitted(EntityId::SAMPLE));
        let mut niscaya = Niscaya::new(0, 1);
        niscaya
            .slots_mut()
            .record(BootSlot::A, SlotHealth::Unhealthy);
        niscaya.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        entity.inject(FaultKind::Persistent);
        let mut clock = 0;
        let outcome = advance_to_result(
            &mut niscaya,
            crate::niscaya::HealRequest {
                kernel: &mut kernel,
                authority,
                pramana: &mut pramana,
                vairagya: &mut vairagya,
                entity: &mut entity,
                fallback: &mut fallback,
                clock: &mut clock,
            },
        );
        assert_eq!(outcome, LadderOutcome::Rollback(BootSlot::B));
        assert!(!kernel.is_admitted(ids::FALLBACK));
    }

    #[test]
    fn rung4_uses_recorded_slot_health() {
        let (mut kernel, authority) = armed();
        let mut pramana = Pramana::new();
        let mut vairagya = Vairagya::new();
        let mut niscaya = Niscaya::new(0, 0);
        niscaya
            .slots_mut()
            .record(BootSlot::A, SlotHealth::Unhealthy);
        niscaya.slots_mut().record(BootSlot::B, SlotHealth::Healthy);
        let mut entity = DiscernedEntity::new(EntityId::SAMPLE);
        let mut fallback = DiscernedEntity::new(ids::FALLBACK);
        fallback.inject(FaultKind::Fatal);
        admit_pair(&mut kernel, authority, &mut pramana, EntityId::SAMPLE);
        entity.inject(FaultKind::Systemic);
        let mut clock = 0;
        assert_eq!(
            advance_to_result(
                &mut niscaya,
                crate::niscaya::HealRequest {
                    kernel: &mut kernel,
                    authority,
                    pramana: &mut pramana,
                    vairagya: &mut vairagya,
                    entity: &mut entity,
                    fallback: &mut fallback,
                    clock: &mut clock,
                }
            ),
            LadderOutcome::Rollback(BootSlot::B)
        );
    }

    #[test]
    fn per_entity_backoff_does_not_overwrite_other_entity() {
        let mut niscaya = Niscaya::new(2, 1);
        let a = EntityId::SAMPLE;
        let b = EntityId::CORE;
        niscaya.record_backoff(a, LadderOutcome::Escalate(RecoveryRung::Retry), 16);
        assert!(niscaya.is_backoff_gated(a, 5));
        assert!(!niscaya.is_backoff_gated(b, 5));
        // B recovers at tick 3: A's backoff deadline at 16 must remain intact.
        niscaya.record_backoff(b, LadderOutcome::Recovered(RecoveryRung::Retry), 3);
        assert!(niscaya.is_backoff_gated(a, 5));
        assert_eq!(niscaya.entity_ready_at(a), Some(16));
        assert_eq!(niscaya.entity_ready_at(b), None);
        assert!(!niscaya.is_backoff_gated(a, 16));
        niscaya.clear_backoff(a);
        assert_eq!(niscaya.entity_ready_at(a), None);
    }
}
