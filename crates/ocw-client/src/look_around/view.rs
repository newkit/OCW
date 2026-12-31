//! The look-around control: when it is there, what it says, and what its
//! sensors have to say. The sensors' values stay inside [`LookAround`];
//! [`View::json`] – what the page reads – has none.

use std::collections::VecDeque;

use super::{Bearings, Look, LookAround, Reading, Steering};

/// How long a note stays (s).
const NOTE_S: f64 = 8.0;
/// Without a reading for this long the device has no sensors (s).
const SENSORS_S: f64 = 2.5;
/// A correction by hand from here on is offered to be taken back (°).
const CORRECTED_DEG: f64 = 1.0;

/// The line at the first use.
pub const SAFETY: &str = "Use this view only when standing still in a safe place.";
pub const MISSING: &str = "No motion data is available, so drag to look around.";
pub const DENIED: &str = "Motion access is off, so drag to look around.";
pub const NO_COMPASS: &str = "With no compass, drag sideways to line up the view.";
pub const POOR_COMPASS: &str =
    "The compass is uncertain, so move the phone in a figure of eight or drag to correct the view.";

/// What the source of the orientation says.
#[derive(Clone, Copy, PartialEq)]
pub enum Event {
    /// The rider tapped the control and the sensors were asked.
    Started,
    /// The rider tapped it again; nothing is read any more.
    Stopped,
    /// The sensors' word, and the screen's turn then (degrees).
    Reading(Reading, f64),
    /// The rider or the system said no.
    Denied,
    /// The rider takes the correction by hand back.
    Reset,
    /// The rider closed the note.
    Read,
}

#[derive(Default)]
struct On {
    look: LookAround,
    /// Seconds since the tap.
    age: f64,
    /// The rider knows what steers the view.
    told: bool,
}

/// The control and its view.
#[derive(Default)]
pub struct View {
    on: Option<On>,
    /// The location mode is on: the control stands beside it.
    offered: bool,
    /// What to say, the first for so much longer (s).
    notes: VecDeque<(String, f64)>,
    /// The poor compass's hint, closed by the rider.
    hint_read: bool,
    safety_said: bool,
}

impl View {
    pub fn is_on(&self) -> bool {
        self.on.is_some()
    }

    pub fn offered(&self) -> bool {
        self.offered
    }

    fn say(&mut self, text: &str) {
        self.notes.push_back((text.to_owned(), NOTE_S));
    }

    fn end(&mut self) {
        self.on = None;
        self.notes.clear();
        self.hint_read = false;
    }

    /// Whether the location mode shows a place to stand at. `true`: the
    /// view ended with it, the sensors are to be let go.
    pub fn offer(&mut self, offered: bool) -> bool {
        self.offered = offered;
        let ends = !offered && self.on.is_some();
        if ends {
            self.end();
        }
        ends
    }

    pub fn event(&mut self, e: Event) {
        match e {
            Event::Started => {
                self.end();
                self.on = Some(On::default());
                if !self.safety_said {
                    self.safety_said = true;
                    self.say(SAFETY);
                }
            }
            Event::Stopped => self.end(),
            Event::Reading(r, screen_deg) => {
                if let Some(on) = &mut self.on {
                    let before = on.look.steering();
                    on.look.set_screen(screen_deg);
                    on.look.read(&r);
                    if on.told && before != on.look.steering() {
                        // A compass may start while the safety line is
                        // still visible. Never show an obsolete warning.
                        self.notes
                            .retain(|(text, _)| text != MISSING && text != NO_COMPASS);
                        on.told = false;
                    }
                }
            }
            Event::Denied => {
                if let Some(on) = &mut self.on {
                    on.told = true;
                    self.say(DENIED);
                }
            }
            Event::Reset => {
                if let Some(on) = &mut self.on {
                    on.look.reset_hand();
                }
            }
            Event::Read => {
                if self.notes.pop_front().is_none() {
                    self.hint_read = true;
                }
            }
        }
    }

    /// A finger's drag ([`LookAround::drag`]).
    pub fn drag(&mut self, dx: f64, dy: f64, fov_deg: (f64, f64)) {
        if let Some(on) = &mut self.on {
            on.look.drag(dx, dy, fov_deg);
        }
    }

    /// One frame; the camera's direction while the view is on.
    pub fn step(&mut self, dt: f64, b: &Bearings) -> Option<Look> {
        if let Some((_, left)) = self.notes.front_mut() {
            *left -= dt;
            if *left <= 0.0 {
                self.notes.pop_front();
            }
        }
        let on = self.on.as_mut()?;
        on.age += dt;
        let look = on.look.step(dt, b);
        if !on.look.poor_compass_hint() {
            self.hint_read = false;
        }
        if !on.told && on.age >= SENSORS_S {
            on.told = true;
            match on.look.steering() {
                Steering::Compass => {}
                Steering::NoCompass => self.say(NO_COMPASS),
                Steering::Finger => self.say(MISSING),
            }
        }
        Some(look)
    }

    pub fn note(&self) -> Option<&str> {
        if let Some((t, _)) = self.notes.front() {
            return Some(t);
        }
        let on = self.on.as_ref()?;
        (on.look.poor_compass_hint() && !self.hint_read).then_some(POOR_COMPASS)
    }

    /// Whether a drag changed the direction enough to offer a reset.
    pub fn corrected(&self) -> bool {
        self.on.as_ref().is_some_and(|on| {
            on.look.hand_deg().abs() >= CORRECTED_DEG
                || on.look.hand_pitch_deg.abs() >= CORRECTED_DEG
        })
    }

    /// The control for the page: no direction in it.
    pub fn json(&self) -> String {
        let label = if self.is_on() {
            "Looking around – tap to go back to the ride"
        } else {
            "Look around with the phone"
        };
        serde_json::json!({
            "offered": self.offered,
            "on": self.is_on(),
            "label": label,
            "note": self.note(),
            "corrected": self.corrected(),
        })
        .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look_around::Compass;

    const B: Bearings = Bearings {
        declination_deg: 0.0,
        grid_north_deg: 0.0,
        start_deg: 0.0,
    };

    fn reading(compass: Option<Compass>) -> Event {
        Event::Reading(
            Reading {
                alpha: 123.0,
                beta: 80.0,
                gamma: 3.0,
                absolute: false,
                compass,
            },
            0.0,
        )
    }

    fn compass(accuracy_deg: f64) -> Option<Compass> {
        Some(Compass {
            heading_deg: 217.0,
            accuracy_deg,
        })
    }

    fn run(v: &mut View, secs: f64, e: Option<Event>) {
        for _ in 0..(secs * 60.0) as usize {
            if let Some(e) = e {
                v.event(e);
            }
            v.step(1.0 / 60.0, &B);
        }
    }

    #[test]
    fn it_ends_with_the_location() {
        let mut v = View::default();
        assert!(!v.offer(true));
        assert!(v.step(0.1, &B).is_none(), "off until the tap");
        v.event(Event::Started);
        assert!(v.step(0.1, &B).is_some());
        assert!(v.offer(false), "the sensors are let go");
        assert!(!v.is_on() && v.note().is_none());
        assert!(!v.offer(false));
    }

    #[test]
    fn the_safety_line_comes_once() {
        let mut v = View::default();
        v.event(Event::Started);
        assert_eq!(v.note(), Some(SAFETY));
        run(&mut v, NOTE_S + 0.1, Some(reading(compass(10.0))));
        assert_eq!(v.note(), None);
        v.event(Event::Stopped);
        v.event(Event::Started);
        assert_eq!(v.note(), None);
    }

    #[test]
    fn a_late_compass_clears_the_missing_sensor_note() {
        let mut v = View::default();
        v.event(Event::Started);
        run(&mut v, 3.0, None);
        run(&mut v, 0.1, Some(reading(None)));
        assert_eq!(v.note(), Some(SAFETY));
        v.event(Event::Read);
        assert_eq!(v.note(), Some(NO_COMPASS));
        run(&mut v, 0.1, Some(reading(compass(10.0))));
        assert_eq!(v.note(), None);
    }

    #[test]
    fn it_says_what_is_missing_after_the_safety_line() {
        for (e, want) in [(None, MISSING), (Some(reading(None)), NO_COMPASS)] {
            let mut v = View::default();
            v.event(Event::Started);
            run(&mut v, 3.0, e);
            assert_eq!(v.note(), Some(SAFETY));
            v.event(Event::Read);
            assert_eq!(v.note(), Some(want));
            run(&mut v, NOTE_S + 0.1, e);
            assert_eq!(v.note(), None, "said once");
        }
        // Refused: the finger still turns the picture.
        let mut v = View::default();
        v.event(Event::Started);
        v.event(Event::Denied);
        v.event(Event::Read);
        assert_eq!(v.note(), Some(DENIED));
        let a = v.step(0.016, &B).unwrap();
        v.drag(0.5, 0.0, (40.0, 65.0));
        let b = v.step(0.016, &B).unwrap();
        assert!(a.look[0].abs() < 1e-9 && b.look[0] < -0.3, "{b:?}");
        v.event(Event::Reset);
        v.drag(0.0, 0.4, (40.0, 65.0));
        assert!(v.corrected(), "a vertical drag alone can be reset");
        v.event(Event::Reset);
        assert!(!v.corrected());
        run(&mut v, 20.0, None);
        assert_eq!(v.note(), None, "not \"missing\" as well");
    }

    #[test]
    fn a_poor_compass_is_said_and_can_be_closed() {
        let mut v = View {
            safety_said: true,
            ..Default::default()
        };
        v.event(Event::Started);
        run(&mut v, 1.5, Some(reading(compass(50.0))));
        assert_eq!(v.note(), Some(POOR_COMPASS));
        v.event(Event::Read);
        assert_eq!(v.note(), None);
    }

    #[test]
    fn the_page_reads_no_direction() {
        let mut v = View::default();
        v.offer(true);
        v.event(Event::Started);
        run(&mut v, 1.0, Some(reading(compass(10.0))));
        v.drag(-0.4, 0.0, (40.0, 65.0));
        assert!(v.corrected());
        let j: serde_json::Value = serde_json::from_str(&v.json()).unwrap();
        for (k, x) in j.as_object().unwrap() {
            assert!(!x.is_number(), "{k}: {x}");
        }
        assert!(
            !v.json().chars().any(|c| c.is_ascii_digit()),
            "{}",
            v.json()
        );
        v.event(Event::Reset);
        assert!(!v.corrected());
    }
}
