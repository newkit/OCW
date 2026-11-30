//! Touch haptics (spec 3.2.3 *Haptics*, step TS6): which touch moments
//! give a short vibration, pure and wasm-safe. `ocw_ui::touch` feeds it
//! every frame and sends the pulse as a message; the browser app plays it
//! through `navigator.vibrate` where that exists (Chrome and Firefox on
//! Android), the desktop app ignores it (winit has no API; gamepad rumble
//! is separate).
//!
//! - **10 ms** on a tap step: a steering tap (one line or lean step), a
//!   faster / slower step of the power zones (a tap, or the start of a
//!   hold at the top, which is the ramp's first step), and an exit chosen
//!   by a tap on the junction fan (the exit change);
//! - **20 ms** when the junction's choice locks (about 20 m before it), on
//!   a touch device only – a rider on keys alone feels nothing.
//!
//! Holds give no pulse beyond their first step (no buzz while steering),
//! and a frame gives at most one pulse (the longest of its moments).
//! Setting `controls.haptics on|off` (default on).

/// A tap step's or an exit change's pulse (ms).
pub const TAP_MS: u32 = 10;
/// The junction's choice locking (ms).
pub const LOCK_MS: u32 = 20;

/// One vibration of `ms` milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    pub ms: u32,
}

/// What happened this frame (filled by the touch system).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cues {
    /// A steering tap stepped the line or the lean.
    pub tap_step: bool,
    /// A faster / slower step (a tap, or a hold's first step at the top).
    pub power_step: bool,
    /// A tap on the fan chose an exit (the client took it).
    pub exit_chosen: bool,
    /// The junction ahead, if any: whether its choice is locked.
    pub junction_locked: Option<bool>,
}

/// The pulses' state: the junction's lock as last seen, and counts for
/// the page's test hook (`window.ocw.steer()`).
#[derive(Debug, Clone, Default)]
pub struct Haptics {
    was_locked: Option<bool>,
    /// Pulses given so far, and the last one's length (ms).
    pub pulses: u32,
    pub last_ms: u32,
}

impl Haptics {
    /// This frame's pulse. `enabled`: `controls.haptics`; `touch_device`:
    /// the touch hints' presence (a touch-first device, or a touch since
    /// the last key / mouse use).
    pub fn frame(&mut self, enabled: bool, touch_device: bool, cues: Cues) -> Option<Pulse> {
        // The lock is followed even while off, so switching on during an
        // approach does not fire for a lock that happened before.
        let locked_now = cues.junction_locked == Some(true) && self.was_locked == Some(false);
        self.was_locked = cues.junction_locked;
        if !enabled {
            return None;
        }
        let ms = if locked_now && touch_device {
            LOCK_MS
        } else if cues.tap_step || cues.power_step || cues.exit_chosen {
            TAP_MS
        } else {
            return None;
        };
        self.pulses += 1;
        self.last_ms = ms;
        Some(Pulse { ms })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap() -> Cues {
        Cues {
            tap_step: true,
            ..Cues::default()
        }
    }

    #[test]
    fn a_tap_step_a_power_step_and_an_exit_change_pulse_10_ms() {
        let mut h = Haptics::default();
        assert_eq!(h.frame(true, true, tap()), Some(Pulse { ms: TAP_MS }));
        let power = Cues {
            power_step: true,
            ..Cues::default()
        };
        assert_eq!(h.frame(true, true, power), Some(Pulse { ms: 10 }));
        let exit = Cues {
            exit_chosen: true,
            ..Cues::default()
        };
        assert_eq!(h.frame(true, true, exit), Some(Pulse { ms: 10 }));
        assert_eq!((h.pulses, h.last_ms), (3, 10));
        // A frame without a moment (a hold going on, nothing touched).
        assert_eq!(h.frame(true, true, Cues::default()), None);
        assert_eq!(h.pulses, 3);
    }

    #[test]
    fn the_lock_pulses_20_ms_once_when_it_happens() {
        let mut h = Haptics::default();
        let at = |locked| Cues {
            junction_locked: Some(locked),
            ..Cues::default()
        };
        assert_eq!(h.frame(true, true, at(false)), None, "approaching");
        assert_eq!(h.frame(true, true, at(true)), Some(Pulse { ms: LOCK_MS }));
        assert_eq!(h.frame(true, true, at(true)), None, "once");
        // Past the junction, then the next one.
        assert_eq!(h.frame(true, true, Cues::default()), None);
        assert_eq!(h.frame(true, true, at(false)), None);
        assert_eq!(h.frame(true, true, at(true)), Some(Pulse { ms: 20 }));
        // A tap in the frame of the lock: one pulse, the longer one.
        h.frame(true, true, at(false));
        let both = Cues {
            tap_step: true,
            junction_locked: Some(true),
            ..Cues::default()
        };
        assert_eq!(h.frame(true, true, both), Some(Pulse { ms: 20 }));
    }

    #[test]
    fn a_junction_that_appears_locked_gives_no_lock_pulse() {
        let mut h = Haptics::default();
        let locked = Cues {
            junction_locked: Some(true),
            ..Cues::default()
        };
        assert_eq!(h.frame(true, true, locked), None);
    }

    #[test]
    fn no_lock_pulse_without_a_touch_device() {
        let mut h = Haptics::default();
        let at = |locked| Cues {
            junction_locked: Some(locked),
            ..Cues::default()
        };
        h.frame(true, false, at(false));
        assert_eq!(h.frame(true, false, at(true)), None);
    }

    #[test]
    fn off_gives_nothing_and_no_late_lock_pulse() {
        let mut h = Haptics::default();
        assert_eq!(h.frame(false, true, tap()), None);
        let at = |locked| Cues {
            junction_locked: Some(locked),
            ..Cues::default()
        };
        h.frame(false, true, at(false));
        h.frame(false, true, at(true));
        // Switched on after the lock: nothing for it.
        assert_eq!(h.frame(true, true, at(true)), None);
        assert_eq!(h.pulses, 0);
    }
}
