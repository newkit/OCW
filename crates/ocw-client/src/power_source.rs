//! Where the rider's power comes from, and how the power keys and a real
//! trainer share the ride (spec 3.2 *Power source and the power keys*;
//! the user's rule of 2026-11-29: "when braked and at 0 watt, the trainer
//! should still be able to start the ride with the power it indicates").
//!
//! - **A trainer or power meter that sends power always counts.** Its
//!   measured power is the rider's power; the keyboard power (↑, the top
//!   touch zone, the right trigger) is never added to it, and keyboard
//!   power left from before ends when it starts sending.
//! - With it, **↓ (the left trigger, the stick down) is the brake**: it
//!   holds the rider at a stop while it is held, and stays on (*BRAKE*)
//!   after it is let go until the rider **pedals – more than
//!   [`PEDAL_RELEASE_W`] for [`PEDAL_RELEASE_S`] without a break** – or
//!   presses ↑ ("ride on"). The power shown stays the trainer's.
//! - **Without one** (the virtual trainer, or no power device at all) the
//!   keys set the power as before: ↑ adds power, ↓ stops (power 0 and the
//!   brake) until ↑.
//!
//! [`PowerGate`] is the pure state; `ClientCore` owns one and applies it
//! to every device event and to the keys (`input::KeyThrottle`).

use std::time::Duration;

/// Pedalling above this power (W) releases the brake…
pub const PEDAL_RELEASE_W: f64 = 20.0;
/// …once it lasted this long (s) without dropping below.
pub const PEDAL_RELEASE_S: f64 = 1.0;

/// Where the rider's power comes from (the HUD's status line says which).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerSource {
    /// A trainer or power meter sends power: its power counts, the keys
    /// only brake and ride on.
    Trainer,
    /// The virtual trainer (no trainer or power meter): its power and the
    /// keyboard power.
    Virtual,
    /// No power device sends: the keyboard power alone.
    Keys,
}

impl PowerSource {
    /// The HUD's words for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Trainer => "power: trainer",
            Self::Virtual => "power: virtual + keys",
            Self::Keys => "power: keys",
        }
    }

    /// The HUD's brake note: what ends the brake.
    pub fn brake_note(self, compact: bool) -> &'static str {
        match (self, compact) {
            (Self::Trainer, _) => "BRAKE (pedal or up: ride on)",
            (_, false) => "BRAKE (up: ride on)",
            (_, true) => "BRAKE (+ or up: ride on)",
        }
    }
}

/// The power source's state (see the module docs).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PowerGate {
    /// The last power event came from a trainer or power meter (not the
    /// virtual trainer), and it was not lost since.
    measured: bool,
    /// Any power event since the start (or since the trainer was lost).
    any: bool,
    /// ↓ is held this frame: the brake holds whatever the power.
    brake_held: bool,
    /// Since when (the device's clock) the measured power stayed above
    /// [`PEDAL_RELEASE_W`] while braking.
    pedal_since: Option<Duration>,
}

impl PowerGate {
    pub fn source(&self, virtual_device: bool) -> PowerSource {
        if self.measured {
            PowerSource::Trainer
        } else if self.any && virtual_device {
            PowerSource::Virtual
        } else {
            PowerSource::Keys
        }
    }

    /// Whether a trainer or power meter's measured power counts now.
    pub fn measured(&self) -> bool {
        self.measured
    }

    /// ↓ held (or not) this frame.
    pub fn hold_brake(&mut self, held: bool) {
        self.brake_held = held;
        if held {
            self.pedal_since = None;
        }
    }

    /// The brake was set or released (by a key): the pedal count starts
    /// over.
    pub fn brake_changed(&mut self) {
        self.pedal_since = None;
    }

    /// A power event: `virtual_device` = from the virtual trainer. Returns
    /// `true` when it releases the brake (`braking`: the brake is on):
    /// measured power above [`PEDAL_RELEASE_W`] for [`PEDAL_RELEASE_S`],
    /// with ↓ not held.
    pub fn on_power(
        &mut self,
        watts: f64,
        at: Duration,
        virtual_device: bool,
        braking: bool,
    ) -> bool {
        self.any = true;
        self.measured = !virtual_device;
        if !self.measured || !braking || self.brake_held || watts <= PEDAL_RELEASE_W {
            self.pedal_since = None;
            return false;
        }
        match self.pedal_since {
            // A clock going back (another device's): start over.
            Some(since) if at >= since => {
                (at - since).as_secs_f64() >= PEDAL_RELEASE_S && {
                    self.pedal_since = None;
                    true
                }
            }
            _ => {
                self.pedal_since = Some(at);
                false
            }
        }
    }

    /// The trainer or power meter stopped sending (disconnected, failed):
    /// the keys set the power again until it sends.
    pub fn lost(&mut self) {
        *self = Self {
            brake_held: self.brake_held,
            ..Self::default()
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(t: f64) -> Duration {
        Duration::from_secs_f64(t)
    }

    #[test]
    fn the_source_follows_the_last_power_event() {
        let mut g = PowerGate::default();
        assert_eq!(g.source(false), PowerSource::Keys);
        g.on_power(200.0, s(0.0), true, false);
        assert_eq!(g.source(true), PowerSource::Virtual);
        g.on_power(150.0, s(0.25), false, false);
        assert_eq!(g.source(false), PowerSource::Trainer);
        assert!(g.measured());
        g.lost();
        assert_eq!(g.source(false), PowerSource::Keys);
        assert!(!g.measured());
    }

    #[test]
    fn pedalling_for_a_second_releases_the_brake() {
        let mut g = PowerGate::default();
        // 0 W at the stop: nothing.
        assert!(!g.on_power(0.0, s(0.0), false, true));
        // 150 W: counted from the first sample, released after 1 s.
        assert!(!g.on_power(150.0, s(0.25), false, true));
        assert!(!g.on_power(150.0, s(0.75), false, true));
        assert!(g.on_power(150.0, s(1.25), false, true));
    }

    #[test]
    fn a_short_push_or_a_trickle_does_not_release() {
        let mut g = PowerGate::default();
        // 15 W of a coasting flywheel: below the threshold.
        for i in 0..20 {
            assert!(!g.on_power(15.0, s(f64::from(i) * 0.25), false, true));
        }
        // A push of 0.5 s, then 0 W: the count starts over.
        assert!(!g.on_power(200.0, s(5.0), false, true));
        assert!(!g.on_power(200.0, s(5.5), false, true));
        assert!(!g.on_power(0.0, s(5.75), false, true));
        assert!(!g.on_power(200.0, s(6.0), false, true));
        assert!(!g.on_power(200.0, s(6.75), false, true));
        assert!(g.on_power(200.0, s(7.0), false, true));
    }

    #[test]
    fn a_held_brake_holds_while_pedalling() {
        let mut g = PowerGate::default();
        g.hold_brake(true);
        for i in 0..20 {
            assert!(!g.on_power(250.0, s(f64::from(i) * 0.25), false, true));
        }
        // Let go: a second of pedalling from then on rides on.
        g.hold_brake(false);
        assert!(!g.on_power(250.0, s(5.0), false, true));
        assert!(g.on_power(250.0, s(6.0), false, true));
    }

    #[test]
    fn the_virtual_trainer_never_releases_the_brake() {
        let mut g = PowerGate::default();
        for i in 0..20 {
            assert!(!g.on_power(500.0, s(f64::from(i) * 0.25), true, true));
        }
    }

    #[test]
    fn a_clock_going_back_starts_the_count_over() {
        let mut g = PowerGate::default();
        assert!(!g.on_power(150.0, s(10.0), false, true));
        assert!(!g.on_power(150.0, s(0.5), false, true));
        assert!(!g.on_power(150.0, s(1.0), false, true));
        assert!(g.on_power(150.0, s(1.5), false, true));
    }

    #[test]
    fn labels_name_the_source_and_what_ends_the_brake() {
        assert_eq!(PowerSource::Trainer.label(), "power: trainer");
        assert!(PowerSource::Trainer.brake_note(false).contains("pedal"));
        assert!(!PowerSource::Virtual.brake_note(false).contains("pedal"));
        assert_eq!(
            PowerSource::Keys.brake_note(true),
            "BRAKE (+ or up: ride on)"
        );
    }
}
