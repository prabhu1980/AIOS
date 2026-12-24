//! Pañca Pratibhā: the five secondary protective, reflex, and lingering vital
//! currents inside L4 Vijñānamaya (*Śakti*).
//!
//! Each Pratibhā guards *Śiva* (L1 Ānandamaya — the pure, policy-free *Garbha*
//! holding immutable seals, bounded rings, and `HLT`/`WFI` stillness) without
//! placing a single byte of policy, history, or rate-tracking inside L1:
//!
//! - [`Utsarga`] (नाग — belching / sudden pressure expulsion): vents trapped
//!   burst pressure when L1 rings return `Full` or `Viveka` reports saturation,
//!   shedding non-critical `Background` flow before *Garbha* chokes.
//! - [`Samvara`] (कूर्म — blinking / protective eyelid shutter): shutters noisy
//!   or storming entities behind a bounded cooldown so futile rapid wakes never
//!   disturb Ānandamaya's `HLT`/`WFI` stillness, then reopens once calm.
//! - [`Bodha`] (कृकर — sneeze/cough & hunger/thirst): flags repeated foreign
//!   irritants (malformed/denied/invalid calls) *and* announces vital `Ojas`
//!   hunger or heartbeat thirst **before** starvation or silent death.
//! - [`Viśrānti`] (देवदत्त — yawn / deep restorative stretch): relieves
//!   stagnation every 11 (*Ekādaśa*) active pulses with an epoch-renewal cue
//!   and grants clean permission to subside into Ānandamaya stillness after
//!   sustained quiet.
//! - [`Dhrti`] (धनञ्जय — abiding nourishment & final lingering witness):
//!   keeps an unbroken FNV-1a continuity digest across vital transitions and
//!   lingers even after dispatch halts (`Śānta`/shutdown) until every L1 slot
//!   is accounted back to *Śiva*.

use aios_contracts::{CadenceBand, EntityId};

use crate::pramana::MAX_ADMITTED;

/// Consecutive pressure events before Utsarga vents excess flow.
pub const UTSARGA_VENT_THRESHOLD: u16 = 3;
/// Glitch strikes inside `SAMVARA_WINDOW_TICKS` before Saṁvara closes the shutter.
pub const SAMVARA_BLINK_THRESHOLD: u8 = 3;
/// Rolling window (in trusted ticks) for counting Saṁvara strikes.
pub const SAMVARA_WINDOW_TICKS: u64 = 8;
/// Cooldown duration (in trusted ticks) while a Saṁvara shutter stays closed.
pub const SAMVARA_COOLDOWN_TICKS: u64 = 4;
/// Consecutive irritant events before Bodha signals ejection.
pub const BODHA_EJECT_THRESHOLD: u8 = 3;
/// Active pulses between Viśrānti restorative stretches (*Ekādaśa* cycle).
pub const VISHRANTI_STRETCH_CADENCE: u32 = 11;
/// Consecutive quiet pulses before Viśrānti grants stillness handoff to Śiva.
pub const VISHRANTI_REST_THRESHOLD: u32 = 3;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

/// Pressure-relief cue emitted by [`Utsarga`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UtsargaEvent {
    /// Trapped burst pressure crossed threshold; caller should shed lower flow.
    Vent {
        /// Saturated cadence band.
        band: CadenceBand,
        /// Cumulative vents performed by Utsarga.
        relief_count: u32,
    },
}

/// Utsarga (नाग): sudden expulsion of trapped burst pressure.
///
/// *Śiva–Śakti pair:* Ānandamaya simply holds bounded rings and returns
/// `RingError::Full`; it never decides what to shed. Utsarga senses pressure
/// streaks per band and signals relief before congestion spreads.
pub struct Utsarga {
    streaks: [u16; 4],
    pressured_mask: u8,
    vents: u32,
}

impl Utsarga {
    /// Calm Utsarga with zero pressure streaks.
    pub const fn new() -> Self {
        Self {
            streaks: [0; 4],
            pressured_mask: 0,
            vents: 0,
        }
    }

    /// Total pressure-relief vents emitted.
    pub const fn vents(&self) -> u32 {
        self.vents
    }

    /// Bitmask of cadence bands currently experiencing pressure.
    #[inline(always)]
    pub const fn pressured_mask(&self) -> u8 {
        self.pressured_mask
    }

    /// True while `band` has an active pressure streak.
    pub const fn is_pressured(&self, band: CadenceBand) -> bool {
        (self.pressured_mask & (1u8 << (band as u8))) != 0
    }

    /// True when Utsarga recommends shedding non-critical `Background` flow.
    /// Higher bands (`Reflex`, `Vital`, `Intelligence`) are never shed here.
    pub const fn should_shed_background(&self, band: CadenceBand) -> bool {
        matches!(band, CadenceBand::Background)
            && self.streaks[CadenceBand::Background as usize] >= UTSARGA_VENT_THRESHOLD
    }

    /// Records a ring-full or saturation observation for `band`.
    pub fn observe_pressure(&mut self, band: CadenceBand, saturated: bool) -> Option<UtsargaEvent> {
        if !saturated {
            self.observe_clear(band);
            return None;
        }
        let idx = band as usize;
        self.streaks[idx] = self.streaks[idx].saturating_add(1);
        self.pressured_mask |= 1u8 << (band as u8);
        if self.streaks[idx] >= UTSARGA_VENT_THRESHOLD {
            self.vents = self.vents.saturating_add(1);
            Some(UtsargaEvent::Vent {
                band,
                relief_count: self.vents,
            })
        } else {
            None
        }
    }

    /// Clears the pressure streak for `band` once flow moves freely again.
    #[inline(always)]
    pub fn observe_clear(&mut self, band: CadenceBand) {
        let bit = 1u8 << (band as u8);
        if (self.pressured_mask & bit) != 0 {
            self.streaks[band as usize] = 0;
            self.pressured_mask &= !bit;
        }
    }
}

impl Default for Utsarga {
    fn default() -> Self {
        Self::new()
    }
}

/// Result of reporting a glitch/fault burst to [`Samvara`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SamvaraState {
    /// Eye remains open; flow may continue.
    Open,
    /// Eyelid blinked shut until `until` (trusted tick) to shield stillness.
    Shuttered {
        /// Earliest tick at which Saṁvara automatically reopens.
        until: u64,
    },
}

#[derive(Clone, Copy)]
struct SamvaraGate {
    entity: EntityId,
    window_start: u64,
    strikes: u8,
    shuttered_until: u64,
    shuttered: bool,
}

/// Saṁvara (कूर्म): involuntary protective blink shielding Ānandamaya from storms.
///
/// *Śiva–Śakti pair:* Ānandamaya waits quietly in `HLT`/`WFI` and does not count
/// wake or fault storms. Saṁvara closes the shutter on a noisy entity for a
/// bounded cooldown, then automatically reopens once ticks advance past calm.
pub struct Samvara {
    gates: [Option<SamvaraGate>; MAX_ADMITTED],
    active_shutters: u8,
    overflow_active: bool,
    overflow_until: u64,
    blinks: u32,
}

impl Samvara {
    /// Wide-open Saṁvara with no active shutters.
    pub const fn new() -> Self {
        Self {
            gates: [None; MAX_ADMITTED],
            active_shutters: 0,
            overflow_active: false,
            overflow_until: 0,
            blinks: 0,
        }
    }

    /// Total times Saṁvara closed a protective shutter.
    pub const fn blinks(&self) -> u32 {
        self.blinks
    }

    /// Number of entities currently shuttered (does not include overflow latch).
    #[inline(always)]
    pub const fn active_shutters(&self) -> u8 {
        self.active_shutters
    }

    /// True when any entity shutter or the overflow latch is active.
    #[inline(always)]
    pub const fn has_shutters(&self) -> bool {
        self.active_shutters != 0 || self.overflow_active
    }

    /// True while `entity`'s shutter (or the full-table overflow latch) is closed at `now`.
    /// Single-branch fast path when calm.
    #[inline(always)]
    pub fn is_shuttered(&self, entity: EntityId, now: u64) -> bool {
        if !self.has_shutters() {
            return false;
        }
        if self.overflow_active && now < self.overflow_until {
            return true;
        }
        self.gates
            .iter()
            .flatten()
            .any(|gate| gate.entity == entity && gate.shuttered && now < gate.shuttered_until)
    }

    /// Records a glitch or storm event for `entity` at trusted tick `now`.
    pub fn record_glitch(&mut self, entity: EntityId, now: u64) -> SamvaraState {
        let slot = self
            .gates
            .iter()
            .position(|g| g.map(|item| item.entity) == Some(entity))
            .or_else(|| self.gates.iter().position(Option::is_none));
        let Some(idx) = slot else {
            // Table saturated: latch symmetric protective shutter until cooldown elapses.
            let until = self
                .overflow_until
                .max(now.saturating_add(SAMVARA_COOLDOWN_TICKS));
            self.overflow_active = true;
            self.overflow_until = until;
            self.blinks = self.blinks.saturating_add(1);
            return SamvaraState::Shuttered { until };
        };
        let mut gate = self.gates[idx].unwrap_or(SamvaraGate {
            entity,
            window_start: now,
            strikes: 0,
            shuttered_until: 0,
            shuttered: false,
        });
        if gate.shuttered && now < gate.shuttered_until {
            return SamvaraState::Shuttered {
                until: gate.shuttered_until,
            };
        }
        if gate.shuttered && now >= gate.shuttered_until {
            gate.shuttered = false;
            self.active_shutters = self.active_shutters.saturating_sub(1);
            gate.window_start = now;
            gate.strikes = 0;
        }
        if now.saturating_sub(gate.window_start) > SAMVARA_WINDOW_TICKS {
            gate.window_start = now;
            gate.strikes = 0;
        }
        gate.strikes = gate.strikes.saturating_add(1);
        let state = if gate.strikes >= SAMVARA_BLINK_THRESHOLD {
            let until = now.saturating_add(SAMVARA_COOLDOWN_TICKS);
            gate.shuttered = true;
            gate.shuttered_until = until;
            gate.strikes = 0;
            self.active_shutters = self.active_shutters.saturating_add(1);
            self.blinks = self.blinks.saturating_add(1);
            SamvaraState::Shuttered { until }
        } else {
            SamvaraState::Open
        };
        self.gates[idx] = Some(gate);
        state
    }

    /// Reopens any shutters (and the overflow latch) whose cooldown has elapsed by `now`.
    /// Returns the number of shutters reopened.
    pub fn poll_reopen(&mut self, now: u64) -> u32 {
        if !self.has_shutters() {
            return 0;
        }
        let mut reopened = 0u32;
        if self.overflow_active && now >= self.overflow_until {
            self.overflow_active = false;
            self.overflow_until = 0;
            reopened = reopened.saturating_add(1);
        }
        for gate in self.gates.iter_mut().flatten() {
            if gate.shuttered && now >= gate.shuttered_until {
                gate.shuttered = false;
                gate.strikes = 0;
                gate.window_start = now;
                self.active_shutters = self.active_shutters.saturating_sub(1);
                reopened = reopened.saturating_add(1);
            }
        }
        reopened
    }

    /// Removes all Saṁvara state for `entity` (called on `Vairāgya` release/forget).
    #[inline(always)]
    pub fn clear(&mut self, entity: EntityId) {
        if let Some(idx) = self
            .gates
            .iter()
            .position(|g| g.map(|item| item.entity) == Some(entity))
        {
            if self.gates[idx].map(|g| g.shuttered).unwrap_or(false) {
                self.active_shutters = self.active_shutters.saturating_sub(1);
            }
            self.gates[idx] = None;
        }
    }
}

impl Default for Samvara {
    fn default() -> Self {
        Self::new()
    }
}

/// Foreign irritant class detected by [`Bodha`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IrritantKind {
    /// Invalid or revoked capability/handle/destination rejected by L1.
    Rejected,
    /// Access or boundary violation denied by policy.
    Denied,
    /// Invalid or regressed heartbeat timestamp.
    BadTick,
}

/// Dual vital reflex alert emitted by [`Bodha`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodhaAlert {
    /// Irritant streak is below sneeze threshold (noted cleanly).
    Irritated {
        /// Offending entity.
        entity: EntityId,
        /// Irritant class.
        kind: IrritantKind,
        /// Consecutive irritants observed.
        count: u8,
    },
    /// Forceful sneeze/cough: irritant threshold reached, escalate to Vairāgya/Saṁvara.
    Eject {
        /// Offending entity.
        entity: EntityId,
        /// Irritant class.
        kind: IrritantKind,
        /// Consecutive irritants observed.
        count: u8,
    },
    /// Hunger: entity's `Ojas` dropped to or below 25% reserve before stalling.
    Hunger {
        /// Low-energy entity.
        entity: EntityId,
        /// Remaining `Ojas`.
        remaining: u32,
        /// Full epoch `Ojas` budget.
        budget: u32,
    },
    /// Thirst: entity's heartbeat is one tick away from expiring.
    Thirst {
        /// Aging entity.
        entity: EntityId,
        /// Ticks since last valid heartbeat.
        age: u64,
        /// Timeout threshold.
        timeout: u64,
    },
}

#[derive(Clone, Copy)]
struct IrritantTrack {
    entity: EntityId,
    count: u8,
    last_kind: IrritantKind,
}

/// Bodha (कृकर): sneezing/coughing out irritants and signaling hunger/thirst.
///
/// *Śiva–Śakti pair:* Ānandamaya rejects bad seals cleanly without remembering
/// offenders or entity energy reserves. Bodha notices repeated irritants and
/// raises early hunger/thirst alarms before deadlock or silent expiry.
pub struct Bodha {
    tracks: [Option<IrritantTrack>; MAX_ADMITTED],
    active_irritants: u8,
    ejections: u32,
    hunger_alerts: u32,
}

impl Bodha {
    /// Clear Bodha with no active irritant streaks.
    pub const fn new() -> Self {
        Self {
            tracks: [None; MAX_ADMITTED],
            active_irritants: 0,
            ejections: 0,
            hunger_alerts: 0,
        }
    }

    /// Total sneeze/eject alerts emitted.
    pub const fn ejections(&self) -> u32 {
        self.ejections
    }

    /// Number of entities with active irritant streaks.
    #[inline(always)]
    pub const fn active_irritants(&self) -> u8 {
        self.active_irritants
    }

    /// Total hunger/thirst alerts emitted.
    pub const fn hunger_alerts(&self) -> u32 {
        self.hunger_alerts
    }

    /// Records a foreign irritant event for `entity`.
    pub fn record_irritant(&mut self, entity: EntityId, kind: IrritantKind) -> BodhaAlert {
        let slot = self
            .tracks
            .iter()
            .position(|t| t.map(|item| item.entity) == Some(entity))
            .or_else(|| self.tracks.iter().position(Option::is_none));
        let Some(idx) = slot else {
            self.ejections = self.ejections.saturating_add(1);
            return BodhaAlert::Eject {
                entity,
                kind,
                count: BODHA_EJECT_THRESHOLD,
            };
        };
        let is_new = self.tracks[idx].is_none();
        let count = self.tracks[idx]
            .map(|t| t.count.saturating_add(1))
            .unwrap_or(1);
        self.tracks[idx] = Some(IrritantTrack {
            entity,
            count,
            last_kind: kind,
        });
        if is_new {
            self.active_irritants = self.active_irritants.saturating_add(1);
        }
        if count >= BODHA_EJECT_THRESHOLD {
            self.ejections = self.ejections.saturating_add(1);
            BodhaAlert::Eject {
                entity,
                kind,
                count,
            }
        } else {
            BodhaAlert::Irritated {
                entity,
                kind,
                count,
            }
        }
    }

    /// Checks whether a live entity is approaching `Ojas` hunger or heartbeat thirst.
    pub fn check_deficit(
        &mut self,
        entity: EntityId,
        energy_remaining: u32,
        energy_budget: u32,
        last_heartbeat: u64,
        now: u64,
        timeout: u64,
    ) -> Option<BodhaAlert> {
        let age = now.saturating_sub(last_heartbeat);
        if timeout > 0 && age >= timeout.saturating_sub(1) && age <= timeout {
            self.hunger_alerts = self.hunger_alerts.saturating_add(1);
            return Some(BodhaAlert::Thirst {
                entity,
                age,
                timeout,
            });
        }
        if energy_budget > 0 && u64::from(energy_remaining) * 4 <= u64::from(energy_budget) {
            self.hunger_alerts = self.hunger_alerts.saturating_add(1);
            return Some(BodhaAlert::Hunger {
                entity,
                remaining: energy_remaining,
                budget: energy_budget,
            });
        }
        None
    }

    /// Last irritant kind recorded for `entity`, if any.
    pub fn last_irritant(&self, entity: EntityId) -> Option<IrritantKind> {
        if self.active_irritants == 0 {
            return None;
        }
        self.tracks
            .iter()
            .flatten()
            .find(|t| t.entity == entity)
            .map(|t| t.last_kind)
    }

    /// Decays `entity`'s irritant count by one after clean flow so alternating
    /// bad/good bursts cannot reset the streak to zero.
    #[inline(always)]
    pub fn decay(&mut self, entity: EntityId) {
        if self.active_irritants == 0 {
            return;
        }
        if let Some(idx) = self
            .tracks
            .iter()
            .position(|t| t.map(|item| item.entity) == Some(entity))
        {
            if let Some(track) = self.tracks[idx].as_mut() {
                if track.count <= 1 {
                    self.tracks[idx] = None;
                    self.active_irritants = self.active_irritants.saturating_sub(1);
                } else {
                    track.count -= 1;
                }
            }
        }
    }

    /// Clears irritant state for `entity` on full dissolution/forget.
    #[inline(always)]
    pub fn clear(&mut self, entity: EntityId) {
        if self.active_irritants == 0 {
            return;
        }
        if let Some(idx) = self
            .tracks
            .iter()
            .position(|t| t.map(|item| item.entity) == Some(entity))
        {
            self.tracks[idx] = None;
            self.active_irritants = self.active_irritants.saturating_sub(1);
        }
    }
}

impl Default for Bodha {
    fn default() -> Self {
        Self::new()
    }
}

/// Restorative or stillness cue emitted by [`Vishranti`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VishrantiCue {
    /// Active cycle reached *Ekādaśa* cadence (11): stretch/refresh `Ojas` epoch.
    RefreshEpoch,
    /// Quiet streak reached threshold: Śakti relaxes so Śiva may hold `HLT`/`WFI`.
    EnterStillness,
}

/// Viśrānti (देवदत्त): yawn / restorative stretch relieving fatigue and
/// opening the door to Ānandamaya stillness.
///
/// *Śiva–Śakti pair:* Ānandamaya provides pure hardware stillness (`idle_once`
/// / `run_cycle`). Vishranti senses stagnation or prolonged quiet, triggers
/// timely renewal, and signals when the core can rest at zero frequency.
pub struct Vishranti {
    idle_streak: u32,
    pulses_since_epoch: u32,
    stretches: u32,
    rest_granted: bool,
}

impl Vishranti {
    /// Fresh Vishranti awaiting the first pulse.
    pub const fn new() -> Self {
        Self {
            idle_streak: 0,
            pulses_since_epoch: 0,
            stretches: 0,
            rest_granted: false,
        }
    }

    /// Consecutive quiet pulses observed.
    pub const fn idle_streak(&self) -> u32 {
        self.idle_streak
    }

    /// Number of *Ekādaśa* epoch-refresh cues emitted.
    pub const fn stretches(&self) -> u32 {
        self.stretches
    }

    /// True when Śakti has relaxed and is ready for Ānandamaya `HLT`/`WFI`.
    pub const fn ready_for_stillness(&self) -> bool {
        self.rest_granted
    }

    /// Observes one `Spanda` pulse and returns any restorative/stillness cue.
    pub fn observe_pulse(&mut self, did_work: bool) -> Option<VishrantiCue> {
        if did_work {
            self.idle_streak = 0;
            self.rest_granted = false;
            self.pulses_since_epoch = self.pulses_since_epoch.saturating_add(1);
            if self.pulses_since_epoch >= VISHRANTI_STRETCH_CADENCE {
                self.pulses_since_epoch = 0;
                self.stretches = self.stretches.saturating_add(1);
                return Some(VishrantiCue::RefreshEpoch);
            }
            None
        } else {
            self.idle_streak = self.idle_streak.saturating_add(1);
            if self.idle_streak >= VISHRANTI_REST_THRESHOLD && !self.rest_granted {
                self.rest_granted = true;
                Some(VishrantiCue::EnterStillness)
            } else {
                None
            }
        }
    }
}

impl Default for Vishranti {
    fn default() -> Self {
        Self::new()
    }
}

/// Lifecycle transition tag folded into [`Dhrti`]'s continuity digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum TransitionTag {
    /// Entity admitted into Vijñānamaya and Ānandamaya.
    Admit = 1,
    /// Entity quarantined/dissolved by Vairāgya.
    Quarantine = 2,
    /// Containment failed and remained pending.
    ContainmentFailed = 3,
    /// Niścaya attempted recovery.
    Recovery = 4,
    /// Orderly exit or `Śānta` stillness began.
    Linger = 5,
    /// Niścaya began a fresh recovery cycle while preserving the *bīja* boot-slot ledger.
    ResetCycle = 6,
    /// Niścaya evaluated an A/B boot-slot rollback verdict.
    RollbackVerdict = 7,
}

/// Forensic/teardown witness retained by [`Dhrti`] after other Pramāṇas stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ExitWitness {
    /// Trusted tick when lingering began.
    pub tick: u64,
    /// L1 holder slots occupied at halt.
    pub holders: usize,
    /// L1 capability slots occupied at halt.
    pub capabilities: usize,
    /// L1 stream slots occupied at halt.
    pub streams: usize,
    /// Unbroken continuity digest up to halt.
    pub digest: u64,
}

/// Dhṛti (धनञ्जय): pervasive nourishment and last-to-depart witness.
///
/// *Śiva–Śakti pair:* Ānandamaya preserves the immutable boot seal and retired
/// `u64` generations (`0`). Dhṛti maintains an unbroken non-cryptographic
/// FNV-1a continuity digest for accidental drift detection across transitions
/// (adversarial attestation belongs behind a keyed MAC at the hardware edge)
/// and lingers after `Śānta`/shutdown to verify every L1 slot returned cleanly
/// to *Śiva*.
pub struct Dhrti {
    digest: u64,
    transitions: u64,
    lingering: bool,
    exit: Option<ExitWitness>,
}

impl Dhrti {
    /// Fresh continuity witness seeded at the FNV-1a offset basis.
    pub const fn new() -> Self {
        Self {
            digest: FNV_OFFSET,
            transitions: 0,
            lingering: false,
            exit: None,
        }
    }

    /// Current unbroken continuity digest.
    pub const fn digest(&self) -> u64 {
        self.digest
    }

    /// Number of transitions recorded.
    pub const fn transitions(&self) -> u64 {
        self.transitions
    }

    /// True once Dhṛti entered lingering post-halt watch.
    pub const fn is_lingering(&self) -> bool {
        self.lingering
    }

    /// Recorded post-halt witness, if lingering began.
    pub const fn exit_witness(&self) -> Option<ExitWitness> {
        self.exit
    }

    /// Folds one vital transition into the continuity digest.
    pub fn record_transition(
        &mut self,
        tag: TransitionTag,
        entity: EntityId,
        tick: u64,
        slot_sum: usize,
    ) {
        let mut h = self.digest;
        h = mix_byte(h, tag as u8);
        h = mix_u64(h, entity.0);
        h = mix_u64(h, tick);
        h = mix_u64(h, slot_sum as u64);
        self.digest = h;
        self.transitions = self.transitions.saturating_add(1);
    }

    /// Verifies that the continuity digest matches an expected *bīja* checkpoint.
    pub const fn verify_lineage(&self, expected: u64) -> bool {
        self.digest == expected
    }

    /// Marks the lingering phase after `Śānta`/shutdown and snapshots L1 occupancy.
    pub fn begin_linger(
        &mut self,
        tick: u64,
        holders: usize,
        capabilities: usize,
        streams: usize,
    ) -> ExitWitness {
        self.record_transition(
            TransitionTag::Linger,
            EntityId(0),
            tick,
            holders.saturating_add(capabilities).saturating_add(streams),
        );
        let witness = ExitWitness {
            tick,
            holders,
            capabilities,
            streams,
            digest: self.digest,
        };
        self.lingering = true;
        self.exit = Some(witness);
        witness
    }

    /// Clears lingering watch when a fresh recovery cycle begins after `Śānta`.
    pub fn resume_from_linger(&mut self) {
        self.lingering = false;
    }

    /// True when the lingering exit snapshot accounts for every borrowed L1 slot
    /// back at `baseline` `(holders, capabilities, streams)`.
    pub const fn is_accounted_clean(&self, baseline: (usize, usize, usize)) -> bool {
        match self.exit {
            Some(w) => {
                w.holders == baseline.0 && w.capabilities == baseline.1 && w.streams == baseline.2
            }
            None => false,
        }
    }
}

impl Default for Dhrti {
    fn default() -> Self {
        Self::new()
    }
}

/// All five Pratibhās carried by L4 Vijñānamaya (*Śakti*).
pub struct Pratibha {
    /// Sudden burst-pressure relief valve.
    pub utsarga: Utsarga,
    /// Protective blink shutter against wake/fault storms.
    pub samvara: Samvara,
    /// Irritant sneeze reflex and hunger/thirst early warning.
    pub bodha: Bodha,
    /// *Ekādaśa* restorative stretch and stillness handoff cue.
    pub vishranti: Vishranti,
    /// Abiding continuity digest and lingering teardown witness.
    pub dhrti: Dhrti,
}

impl Pratibha {
    /// Calm initial state for all five Pratibhās.
    pub const fn new() -> Self {
        Self {
            utsarga: Utsarga::new(),
            samvara: Samvara::new(),
            bodha: Bodha::new(),
            vishranti: Vishranti::new(),
            dhrti: Dhrti::new(),
        }
    }

    /// True when Utsarga, Saṁvara, and Bodha are all completely quiet.
    /// Gives the steady `spanda_send` fast path near-zero friction at rest.
    #[inline(always)]
    pub const fn is_calm(&self) -> bool {
        self.utsarga.pressured_mask() == 0
            && !self.samvara.has_shutters()
            && self.bodha.active_irritants() == 0
    }

    /// Clears per-entity reflex state when an entity leaves Vijñānamaya.
    #[inline(always)]
    pub fn forget_entity(&mut self, entity: EntityId) {
        self.samvara.clear(entity);
        self.bodha.clear(entity);
    }
}

impl Default for Pratibha {
    fn default() -> Self {
        Self::new()
    }
}

#[inline(always)]
const fn mix_byte(hash: u64, byte: u8) -> u64 {
    (hash ^ (byte as u64)).wrapping_mul(FNV_PRIME)
}

#[inline(always)]
const fn mix_u64(hash: u64, value: u64) -> u64 {
    let b = value.to_le_bytes();
    let h = mix_byte(hash, b[0]);
    let h = mix_byte(h, b[1]);
    let h = mix_byte(h, b[2]);
    let h = mix_byte(h, b[3]);
    let h = mix_byte(h, b[4]);
    let h = mix_byte(h, b[5]);
    let h = mix_byte(h, b[6]);
    mix_byte(h, b[7])
}

#[cfg(test)]
mod tests {
    use super::{
        Bodha, BodhaAlert, Dhrti, IrritantKind, Pratibha, Samvara, SamvaraState, TransitionTag,
        Utsarga, UtsargaEvent, Vishranti, VishrantiCue, BODHA_EJECT_THRESHOLD,
        SAMVARA_BLINK_THRESHOLD, SAMVARA_COOLDOWN_TICKS, UTSARGA_VENT_THRESHOLD,
        VISHRANTI_REST_THRESHOLD, VISHRANTI_STRETCH_CADENCE,
    };
    use aios_contracts::{CadenceBand, EntityId};

    #[test]
    fn utsarga_vents_pressure_and_only_sheds_background() {
        let mut utsarga = Utsarga::new();
        for i in 1..UTSARGA_VENT_THRESHOLD {
            assert_eq!(
                utsarga.observe_pressure(CadenceBand::Background, true),
                None
            );
            assert!(utsarga.is_pressured(CadenceBand::Background));
            assert!(!utsarga.should_shed_background(CadenceBand::Background));
            let _ = i;
        }
        assert_eq!(
            utsarga.observe_pressure(CadenceBand::Background, true),
            Some(UtsargaEvent::Vent {
                band: CadenceBand::Background,
                relief_count: 1
            })
        );
        assert!(utsarga.should_shed_background(CadenceBand::Background));
        assert!(!utsarga.should_shed_background(CadenceBand::Reflex));
        utsarga.observe_clear(CadenceBand::Background);
        assert!(!utsarga.is_pressured(CadenceBand::Background));
        assert!(!utsarga.should_shed_background(CadenceBand::Background));
    }

    #[test]
    fn samvara_shutters_on_storm_and_reopens_after_cooldown() {
        let mut samvara = Samvara::new();
        let e = EntityId::SAMPLE;
        for _ in 0..(SAMVARA_BLINK_THRESHOLD - 1) {
            assert_eq!(samvara.record_glitch(e, 10), SamvaraState::Open);
            assert!(!samvara.is_shuttered(e, 10));
        }
        assert_eq!(
            samvara.record_glitch(e, 10),
            SamvaraState::Shuttered {
                until: 10 + SAMVARA_COOLDOWN_TICKS
            }
        );
        assert!(samvara.is_shuttered(e, 10));
        assert!(samvara.is_shuttered(e, 10 + SAMVARA_COOLDOWN_TICKS - 1));
        assert_eq!(samvara.poll_reopen(10 + SAMVARA_COOLDOWN_TICKS - 1), 0);
        assert_eq!(samvara.poll_reopen(10 + SAMVARA_COOLDOWN_TICKS), 1);
        assert!(!samvara.is_shuttered(e, 10 + SAMVARA_COOLDOWN_TICKS));
        assert_eq!(samvara.active_shutters(), 0);
        assert_eq!(samvara.blinks(), 1);
    }

    #[test]
    fn bodha_ejects_irritants_and_warns_hunger_and_thirst() {
        let mut bodha = Bodha::new();
        let e = EntityId::CORE;
        for i in 1..BODHA_EJECT_THRESHOLD {
            assert_eq!(
                bodha.record_irritant(e, IrritantKind::Rejected),
                BodhaAlert::Irritated {
                    entity: e,
                    kind: IrritantKind::Rejected,
                    count: i
                }
            );
        }
        assert_eq!(
            bodha.record_irritant(e, IrritantKind::Rejected),
            BodhaAlert::Eject {
                entity: e,
                kind: IrritantKind::Rejected,
                count: BODHA_EJECT_THRESHOLD
            }
        );
        assert_eq!(bodha.last_irritant(e), Some(IrritantKind::Rejected));
        bodha.clear(e);
        assert_eq!(bodha.last_irritant(e), None);
        assert_eq!(
            bodha.check_deficit(e, 2, 8, 10, 10, 4),
            Some(BodhaAlert::Hunger {
                entity: e,
                remaining: 2,
                budget: 8
            })
        );
        assert_eq!(
            bodha.check_deficit(e, 8, 8, 10, 13, 4),
            Some(BodhaAlert::Thirst {
                entity: e,
                age: 3,
                timeout: 4
            })
        );
    }

    #[test]
    fn vishranti_stretches_on_eleven_and_grants_stillness_on_quiet() {
        let mut dev = Vishranti::new();
        for _ in 0..(VISHRANTI_STRETCH_CADENCE - 1) {
            assert_eq!(dev.observe_pulse(true), None);
        }
        assert_eq!(dev.observe_pulse(true), Some(VishrantiCue::RefreshEpoch));
        assert_eq!(dev.stretches(), 1);
        for _ in 0..(VISHRANTI_REST_THRESHOLD - 1) {
            assert_eq!(dev.observe_pulse(false), None);
            assert!(!dev.ready_for_stillness());
        }
        assert_eq!(dev.observe_pulse(false), Some(VishrantiCue::EnterStillness));
        assert!(dev.ready_for_stillness());
        assert_eq!(dev.observe_pulse(true), None);
        assert!(!dev.ready_for_stillness());
    }

    #[test]
    fn dhrti_preserves_lineage_and_verifies_clean_exit() {
        let mut dh = Dhrti::new();
        let initial = dh.digest();
        dh.record_transition(TransitionTag::Admit, EntityId::CORE, 1, 2);
        assert_ne!(dh.digest(), initial);
        let cp = dh.digest();
        assert!(dh.verify_lineage(cp));
        let witness = dh.begin_linger(9, 1, 1, 0);
        assert!(dh.is_lingering());
        assert_eq!(dh.exit_witness(), Some(witness));
        assert!(dh.is_accounted_clean((1, 1, 0)));
        assert!(!dh.is_accounted_clean((1, 2, 0)));
    }

    #[test]
    fn pratibha_forget_clears_per_entity_reflex_state() {
        let mut u = Pratibha::new();
        let e = EntityId::SAMPLE;
        for _ in 0..SAMVARA_BLINK_THRESHOLD {
            let _ = u.samvara.record_glitch(e, 1);
        }
        let _ = u.bodha.record_irritant(e, IrritantKind::Denied);
        assert!(u.samvara.is_shuttered(e, 1));
        assert_eq!(u.bodha.last_irritant(e), Some(IrritantKind::Denied));
        u.forget_entity(e);
        assert!(!u.samvara.is_shuttered(e, 1));
        assert_eq!(u.bodha.last_irritant(e), None);
    }

    #[test]
    fn samvara_overflow_is_symmetric_and_reopens() {
        let mut samvara = Samvara::new();
        for id in 0..crate::pramana::MAX_ADMITTED as u64 {
            assert_eq!(
                samvara.record_glitch(EntityId(id + 1), 10),
                SamvaraState::Open
            );
        }
        let extra = EntityId(999);
        assert_eq!(
            samvara.record_glitch(extra, 10),
            SamvaraState::Shuttered {
                until: 10 + SAMVARA_COOLDOWN_TICKS
            }
        );
        assert!(samvara.has_shutters());
        assert!(samvara.is_shuttered(extra, 10));
        assert!(samvara.is_shuttered(extra, 10 + SAMVARA_COOLDOWN_TICKS - 1));
        assert_eq!(samvara.poll_reopen(10 + SAMVARA_COOLDOWN_TICKS - 1), 0);
        assert_eq!(samvara.poll_reopen(10 + SAMVARA_COOLDOWN_TICKS), 1);
        assert!(!samvara.has_shutters());
        assert!(!samvara.is_shuttered(extra, 10 + SAMVARA_COOLDOWN_TICKS));
    }

    #[test]
    fn bodha_decay_stops_alternating_evasion() {
        let mut bodha = Bodha::new();
        let e = EntityId::CORE;
        // 2 bad (+2), 1 good (-1 -> 1), 2 bad (+2 -> 3 => Eject!)
        assert!(matches!(
            bodha.record_irritant(e, IrritantKind::Rejected),
            BodhaAlert::Irritated { count: 1, .. }
        ));
        assert!(matches!(
            bodha.record_irritant(e, IrritantKind::Rejected),
            BodhaAlert::Irritated { count: 2, .. }
        ));
        bodha.decay(e);
        assert_eq!(bodha.active_irritants(), 1);
        assert!(matches!(
            bodha.record_irritant(e, IrritantKind::Rejected),
            BodhaAlert::Irritated { count: 2, .. }
        ));
        assert!(matches!(
            bodha.record_irritant(e, IrritantKind::Rejected),
            BodhaAlert::Eject { count: 3, .. }
        ));
        bodha.decay(e);
        bodha.decay(e);
        bodha.decay(e);
        assert_eq!(bodha.active_irritants(), 0);
    }
}
