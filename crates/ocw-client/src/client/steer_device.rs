//! A steering plate steering the own rider (spec 3.4.3, 5.2.1 *Steering
//! plate*): the plate's angle ([`crate::steering`]) becomes the lean of
//! the existing lean steering each frame, its first angles switch the ride
//! to manual steering, a held steer chooses the next junction's exit
//! (2.2.1), and lost readings straighten the rider once (the keys steer
//! again then). Both apps call [`ClientCore::apply_steering_device`] once
//! a frame before `steer_message` (the shared `ocw_ui::steering`).

use super::ClientCore;
use crate::steering::{ExitGesture, SteerLink, Steerer, lean_for};

/// The plate's part of the client.
#[derive(Debug, Clone, Default)]
pub(crate) struct SteerDevice {
    pub(crate) steerer: Steerer,
    exit: ExitGesture,
    /// The plate steers (its first angle switched autodrive off).
    steering: bool,
    /// The link of the last frame (for the changes the log reports).
    last_link: Option<SteerLink>,
}

impl ClientCore {
    /// The steering plate's state (calibration, settings, battery).
    pub fn steerer(&self) -> &Steerer {
        &self.steer_device.steerer
    }

    pub fn steerer_mut(&mut self) -> &mut Steerer {
        &mut self.steer_device.steerer
    }

    /// Whether a steering plate steers the rider now.
    pub fn plate_steers(&self) -> bool {
        self.steer_device.steering
    }

    /// Once a frame at app time `now_s`: the plate's angle as the lean
    /// (spec 3.4.3). A plate's first live angle switches autodrive off
    /// (manual steering; free ride's junctions are then chosen by
    /// steering); while the menu holds the steering nothing is applied.
    /// Readings that stop hold the last angle, then the rider goes
    /// straight once and the keys steer again until the plate is back.
    /// Returns a line for the log when the link changed ("Steering lost").
    pub fn apply_steering_device(&mut self, now_s: f64) -> Option<String> {
        self.steer_device.steerer.tick(now_s);
        let out = self.steer_device.steerer.output(now_s);
        let changed = self.steer_device.last_link != Some(out.link);
        self.steer_device.last_link = Some(out.link);
        let note = changed.then(|| out.link.text().to_owned());
        if changed {
            self.steer_log
                .event("link", format!("plate link: {}", out.link.text()));
        }
        if self.rider_id.is_none() || self.steering_held() {
            return note.filter(|_| out.link != SteerLink::Off);
        }
        match out.link {
            SteerLink::Off => return None,
            SteerLink::Live | SteerLink::Holding => {
                if !self.steer_device.steering {
                    // The plate takes over: manual steering.
                    self.steer_device.steering = true;
                    self.steer_log
                        .event("link", "the plate steers (manual steering)");
                    self.steer_device.exit = ExitGesture::default();
                }
            }
            SteerLink::Lost => {
                if self.steer_device.steering {
                    // Straight once; the keys steer from now on.
                    self.steer_device.steering = false;
                    self.steer_log.event(
                        "link",
                        "the plate stopped steering: straight, the keys steer",
                    );
                    self.set_lean(0.0);
                }
                return note;
            }
        }
        let speed = self.predictor.state().speed;
        self.set_lean(lean_for(out.delta_deg, speed));
        // Junctions by steering into them (2.2.1 with a plate).
        if let Some(side) = self.steer_device.exit.feed(out.delta_deg, now_s) {
            let active = self.junction_active();
            let said = if active {
                self.choose_direction(side.word())
            } else {
                None
            };
            self.steer_log.event(
                "junction",
                format!(
                    "plate exit gesture {} (wheel {:+.1} deg): {}",
                    side.word(),
                    out.delta_deg,
                    match (&said, active) {
                        (Some(s), _) => s.as_str(),
                        (None, true) => "no exit that way",
                        (None, false) => "no junction ahead",
                    }
                ),
            );
            if let Some(said) = said {
                return Some(said);
            }
        }
        note
    }
}
