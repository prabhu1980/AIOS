//! Tri-Guṇa state machine (*Sattva*, *Rajas*, *Tamas*) with bounded *Rajas*,
//! *Ekādaśa* (`11`) poise cadence, and unconditional `Tvak` / `Reflex` wake.

use aios_contracts::{CadenceBand, Guna};

/// Consecutive active burst pulses allowed in `Rajas` before dampening to `Sattva`.
pub const RAJAS_BURST_CAP: u8 = 5;
/// Consecutive quiet pulses before `Sattva` relaxes into `Tamas` (*Nidrā*).
pub const TAMAS_QUIET_THRESHOLD: u32 = 3;
/// *Ekādaśa* renewal cadence guiding balanced `Guna` return to `Sattva`.
pub const GUNA_CADENCE: u32 = 11;
/// Normal state changes hold for two pulses. Pressure and direct wake preempt.
pub const MIN_RESIDENCE: u32 = 2;

/// Inputs observed by the Tri-Guṇa governor on one cycle pulse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GunaInputs {
    /// True when work or stimuli arrived this pulse.
    pub active: bool,
    /// True when L2 reports pressure, storm, or `Ojas` hunger (`<= 25%`).
    pub under_pressure: bool,
    /// True when a direct `Tvak` human override arrived.
    pub human_override: bool,
    /// True when a `CadenceBand::Reflex` fault arrived.
    pub reflex_fault: bool,
}

/// Tri-Guṇa focus and poise governor for L3 `Manomaya`.
pub struct GunaGovernor {
    state: Guna,
    residence: u32,
    clear_streak: u32,
    rajas_streak: u8,
    quiet_streak: u32,
    pulses: u32,
    transitions: u32,
}

impl GunaGovernor {
    /// Healthy poised `Sattva` starting state.
    pub const fn new() -> Self {
        Self {
            state: Guna::Sattva,
            residence: MIN_RESIDENCE,
            clear_streak: MIN_RESIDENCE,
            rajas_streak: 0,
            quiet_streak: 0,
            pulses: 0,
            transitions: 0,
        }
    }

    /// Current operating *Guṇa*.
    #[inline(always)]
    pub const fn state(&self) -> Guna {
        self.state
    }

    /// Total *Guṇa* transitions observed.
    pub const fn transitions(&self) -> u32 {
        self.transitions
    }

    /// Pulses resident in this state, including the initial poised period.
    pub const fn residence(&self) -> u32 {
        self.residence
    }

    /// Wake on ingress without counting receipt as an extra clock pulse.
    pub(crate) fn wake(&mut self) {
        self.quiet_streak = 0;
        self.rajas_streak = 0;
        self.clear_streak = MIN_RESIDENCE;
        if self.state != Guna::Sattva {
            self.transitions = self.transitions.saturating_add(1);
            self.state = Guna::Sattva;
            self.residence = 0;
        }
    }

    /// True when `band` is permitted under the current *Guṇa*.
    pub const fn allows_band(&self, band: CadenceBand) -> bool {
        match self.state {
            Guna::Sattva => matches!(
                band,
                CadenceBand::Reflex | CadenceBand::Vital | CadenceBand::Intelligence
            ),
            Guna::Rajas => true,
            Guna::Tamas => matches!(band, CadenceBand::Reflex | CadenceBand::Background),
        }
    }

    /// Advances the Tri-Guṇa state machine by one bounded cycle pulse.
    pub fn observe(&mut self, input: GunaInputs) -> Guna {
        self.pulses = self.pulses.saturating_add(1);
        let prev = self.state;

        // Unconditional Tamas break: human override or Reflex fault always wakes.
        if input.human_override || input.reflex_fault {
            self.wake();
            self.residence = self.residence.saturating_add(1);
            return self.state;
        }

        self.clear_streak = if input.under_pressure {
            0
        } else {
            self.clear_streak.saturating_add(1)
        };
        if input.under_pressure {
            // Dampen agitation under pressure/hunger rather than thrashing.
            self.rajas_streak = 0;
            self.quiet_streak = self.quiet_streak.saturating_add(1);
            self.state = Guna::Tamas;
        } else if self.residence < MIN_RESIDENCE || self.clear_streak < MIN_RESIDENCE {
            self.quiet_streak = if input.active {
                0
            } else {
                self.quiet_streak.saturating_add(1)
            };
            self.residence = self.residence.saturating_add(1);
            return self.state;
        } else if input.active {
            self.quiet_streak = 0;
            match self.state {
                Guna::Tamas => {
                    self.rajas_streak = 1;
                    self.state = Guna::Sattva;
                }
                Guna::Sattva => {
                    self.rajas_streak = 1;
                    self.state = Guna::Rajas;
                }
                Guna::Rajas => {
                    self.rajas_streak = self.rajas_streak.saturating_add(1);
                    if self.rajas_streak >= RAJAS_BURST_CAP {
                        // Bounded Rajas returns to poised Sattva before thrashing.
                        self.rajas_streak = 0;
                        self.state = Guna::Sattva;
                    }
                }
            }
        } else {
            self.rajas_streak = 0;
            self.quiet_streak = self.quiet_streak.saturating_add(1);
            if self.quiet_streak >= TAMAS_QUIET_THRESHOLD {
                self.state = Guna::Tamas;
            } else if self.state != Guna::Tamas {
                self.state = Guna::Sattva;
            }
        }

        // Ekadasa renewal: calm active cycle re-centers on Sattva every 11th beat.
        if self.pulses % GUNA_CADENCE == 0 && !input.under_pressure && input.active {
            self.state = Guna::Sattva;
            self.rajas_streak = 0;
        }

        if prev != self.state {
            self.transitions = self.transitions.saturating_add(1);
            self.residence = 1;
        } else {
            self.residence = self.residence.saturating_add(1);
        }
        self.state
    }
}

impl Default for GunaGovernor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::{GunaGovernor, GunaInputs, RAJAS_BURST_CAP, TAMAS_QUIET_THRESHOLD};
    use aios_contracts::{CadenceBand, Guna};

    fn quiet() -> GunaInputs {
        GunaInputs {
            active: false,
            under_pressure: false,
            human_override: false,
            reflex_fault: false,
        }
    }

    fn active() -> GunaInputs {
        GunaInputs {
            active: true,
            ..quiet()
        }
    }

    #[test]
    fn rajas_burst_is_bounded_and_returns_to_sattva() {
        let mut g = GunaGovernor::new();
        assert_eq!(g.observe(active()), Guna::Rajas);
        let mut returned = false;
        for _ in 0..RAJAS_BURST_CAP {
            if g.observe(active()) == Guna::Sattva {
                returned = true;
                break;
            }
        }
        assert!(returned);
    }

    #[test]
    fn residence_and_clear_hysteresis_ignore_chatter_but_allow_reflex() {
        let mut g = GunaGovernor::new();
        assert_eq!(g.observe(active()), Guna::Rajas);
        assert_eq!(g.residence(), 1);
        assert_eq!(g.observe(quiet()), Guna::Rajas);
        assert_eq!(g.residence(), 2);
        let pressure = GunaInputs {
            under_pressure: true,
            ..active()
        };
        for _ in 0..6 {
            assert_eq!(g.observe(pressure), Guna::Tamas);
            assert_eq!(g.observe(active()), Guna::Tamas);
        }
        assert_eq!(g.transitions(), 2);
        assert_eq!(g.observe(active()), Guna::Sattva);
        assert_eq!(g.observe(pressure), Guna::Tamas);
        assert_eq!(
            g.observe(GunaInputs {
                reflex_fault: true,
                ..pressure
            }),
            Guna::Sattva
        );
    }

    #[test]
    fn tamas_relaxes_on_quiet_and_breaks_unconditionally_on_override() {
        let mut g = GunaGovernor::new();
        for _ in 0..TAMAS_QUIET_THRESHOLD {
            g.observe(quiet());
        }
        assert_eq!(g.state(), Guna::Tamas);
        assert!(g.allows_band(CadenceBand::Reflex));
        assert!(!g.allows_band(CadenceBand::Intelligence));

        let ov = GunaInputs {
            human_override: true,
            ..quiet()
        };
        assert_eq!(g.observe(ov), Guna::Sattva);
        assert!(g.allows_band(CadenceBand::Intelligence));
    }
}
