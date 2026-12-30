//! Looking around with the phone (spec 3.2.9, *Look around with the
//! phone*): from the device's orientation sensors to the camera's rotation.
//! Pure: no browser, no clock, nothing logged or kept.
//!
//! The way of a direction, always as quaternions (Euler angles flip when
//! the phone looks straight up or down):
//!
//! 1. The browser's `alpha`, `beta`, `gamma` turn the device's axes (x to
//!    the right of the upright screen, y to its top, z out of the glass)
//!    into the ground's (x east, y north, z up).
//! 2. Where that "north" points depends on the phone: magnetic north for
//!    absolute readings (Android), any direction at all for relative ones
//!    (iPhone), whose compass heading then gives the difference
//!    ([`Offset`]); without a compass the view starts where the game's
//!    camera looked.
//! 3. Clockwise by the declination, the map grid's true north and the
//!    rider's correction by hand.
//! 4. The screen's turn, so held sideways the picture stands upright.
//!
//! Smoothing ([`Smooth`]): trembling below half a degree is averaged over
//! 0.25 s, a turn is followed with 0.025 s.

use glam::{DMat3, DQuat, DVec3};

mod declination;
#[cfg(test)]
mod tests;
pub mod view;

pub use declination::declination_deg;

/// Smoothing time while the phone is held still (s) …
pub const STILL_S: f64 = 0.25;
/// … and while it turns (s).
pub const TURNING_S: f64 = 0.025;
/// Differences (degrees) between which the one goes over into the other.
pub const STILL_TO_TURNING_DEG: (f64, f64) = (0.4, 2.5);
/// How slowly the compass corrects the gyroscope's direction (s): its own
/// trembling and passing cars never show.
pub const COMPASS_S: f64 = 4.0;
/// A compass worse than this (degrees) is a poor one: the rider is told.
pub const POOR_COMPASS_DEG: f64 = 25.0;
/// A compass reading this far off (degrees) is not believed at once …
const OUTLIER_DEG: f64 = 35.0;
/// … but after it has said so for this long (s).
const OUTLIER_S: f64 = 2.0;
/// The hint about a poor compass stays this long (s) and comes back after
/// a pause at the earliest.
const HINT_S: f64 = 6.0;
const HINT_PAUSE_S: f64 = 60.0;
/// Farthest up and down when turning by finger only (degrees).
const HAND_PITCH_MAX_DEG: f64 = 85.0;

/// A compass's word beside a relative reading (iPhone:
/// `webkitCompassHeading`, `webkitCompassAccuracy`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Compass {
    /// Degrees clockwise from magnetic north.
    pub heading_deg: f64,
    /// ± degrees; negative: no valid heading.
    pub accuracy_deg: f64,
}

/// One reading of the orientation sensors (degrees, as the browser's
/// `deviceorientation` events give them).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub alpha: f64,
    pub beta: f64,
    pub gamma: f64,
    /// Whether `alpha` counts from magnetic north.
    pub absolute: bool,
    pub compass: Option<Compass>,
}

impl Reading {
    /// Device axes → ground axes (east, north, up of the reading's own
    /// north). `None` for a reading with a hole in it.
    fn attitude(&self) -> Option<DQuat> {
        let q = DQuat::from_rotation_z(self.alpha.to_radians())
            * DQuat::from_rotation_x(self.beta.to_radians())
            * DQuat::from_rotation_y(self.gamma.to_radians());
        q.is_finite().then_some(q)
    }
}

/// An angle in −180 … 180: the short way round.
pub fn short_way_deg(a: f64) -> f64 {
    (a + 180.0).rem_euclid(360.0) - 180.0
}

/// The direction (degrees clockwise from the frame's north) of a vector on
/// the ground.
fn azimuth_deg(v: DVec3) -> f64 {
    v.x.atan2(v.y).to_degrees()
}

/// A turn clockwise seen from above, in ground axes (z up).
fn clockwise(deg: f64) -> DQuat {
    DQuat::from_rotation_z(-deg.to_radians())
}

/// How far (degrees clockwise) the compass says the reading's frame is off
/// magnetic north. An iPhone's heading is that of the phone's top edge;
/// held upright, where the top edge points at the sky, that of its back.
/// `None` in between, where the two hand over, unless `any` is good enough.
fn compass_offset_deg(q: DQuat, heading_deg: f64, any: bool) -> Option<f64> {
    let top = q * DVec3::Y;
    let back = q * DVec3::NEG_Z;
    // sin 40° and sin 50° of the top edge's elevation.
    let axis = match top.z.abs() {
        z if z < 0.643 => top,
        z if z > 0.766 && back.z.abs() < 0.766 => back,
        z if any && z < std::f64::consts::FRAC_1_SQRT_2 => top,
        _ if any => back,
        _ => return None,
    };
    Some(short_way_deg(heading_deg - azimuth_deg(axis)))
}

/// The slowly followed difference between a relative reading's north and
/// the compass's.
#[derive(Debug, Clone, Copy, Default)]
struct Offset {
    deg: Option<f64>,
    /// How long it has been followed (s): quick at first.
    age: f64,
    /// How long the compass has contradicted it (s).
    against: f64,
}

impl Offset {
    fn follow(&mut self, to: f64, accuracy_deg: f64, dt: f64) {
        let Some(at) = self.deg else {
            self.deg = Some(short_way_deg(to));
            return;
        };
        let off = short_way_deg(to - at);
        if off.abs() > OUTLIER_DEG && self.age > 1.0 {
            self.against += dt;
            if self.against < OUTLIER_S {
                return;
            }
            // It means it: line up again.
            self.age = 0.0;
        }
        self.against = 0.0;
        self.age += dt;
        let time = if self.age < 1.0 {
            0.3
        } else if accuracy_deg > POOR_COMPASS_DEG {
            4.0 * COMPASS_S
        } else {
            COMPASS_S
        };
        self.deg = Some(short_way_deg(at + off * (1.0 - (-dt / time).exp())));
    }
}

/// The adaptive low pass of the attitude.
#[derive(Debug, Clone, Copy, Default)]
struct Smooth(Option<DQuat>);

impl Smooth {
    fn follow(&mut self, to: DQuat, dt: f64) -> DQuat {
        let q = match self.0 {
            None => to,
            Some(at) => {
                // glam's slerp and angle go the short way (q and −q are
                // the same attitude).
                let to = if at.dot(to) < 0.0 { -to } else { to };
                let off = at.angle_between(to).to_degrees();
                let (lo, hi) = STILL_TO_TURNING_DEG;
                let u = ((off - lo) / (hi - lo)).clamp(0.0, 1.0);
                let time = STILL_S * (TURNING_S / STILL_S).powf(u);
                at.slerp(to, 1.0 - (-dt / time).exp()).normalize()
            }
        };
        self.0 = Some(q);
        q
    }
}

/// What the place adds to a compass's direction.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bearings {
    /// The declination there ([`declination_deg`]).
    pub declination_deg: f64,
    /// True north in the drawn metres (`RideView::grid_north_deg`).
    pub grid_north_deg: f64,
    /// Where the game's camera looked when the view began (degrees
    /// clockwise from the grid's north): the start without a compass.
    pub start_deg: f64,
}

/// What the view's direction comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Steering {
    /// The sensors, lined up with north by a compass.
    Compass,
    /// The sensors without a compass: north is where the rider puts it.
    NoCompass,
    /// The finger only.
    Finger,
}

/// The camera's direction (drawn metres: x east, y up, z south).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub look: [f64; 3],
    pub up: [f64; 3],
}

/// The state of one look-around view, from its tap to its end.
#[derive(Debug, Clone, Default)]
pub struct LookAround {
    attitude: Option<DQuat>,
    absolute: bool,
    smooth: Smooth,
    offset: Offset,
    last_compass: Option<Compass>,
    /// Seconds since the last compass reading was used.
    since_compass: f64,
    /// The start of a relative view without a compass (clockwise degrees).
    free_offset: Option<f64>,
    screen_deg: f64,
    hand_deg: f64,
    /// Up and down by finger (degrees), only without sensors.
    hand_pitch_deg: f64,
    poor_for: f64,
    hint_for: f64,
    hint_pause: f64,
}

impl LookAround {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in a reading. An absolute one is never followed by a relative
    /// one: with a compass the view does not fall back to none.
    pub fn read(&mut self, r: &Reading) {
        let Some(q) = r.attitude() else { return };
        if self.absolute && !r.absolute {
            return;
        }
        if r.absolute && !self.absolute {
            // The first absolute reading: another north, no glide to it.
            self.absolute = true;
            self.smooth = Smooth::default();
        }
        self.attitude = Some(q);
        let compass = r
            .compass
            .filter(|c| c.heading_deg.is_finite() && c.accuracy_deg.is_finite());
        if compass.is_some() {
            self.last_compass = compass;
        }
        if let Some(c) = compass.filter(|c| c.accuracy_deg >= 0.0)
            && let Some(o) = compass_offset_deg(q, c.heading_deg, self.offset.deg.is_none())
        {
            self.offset.follow(o, c.accuracy_deg, self.since_compass);
            self.since_compass = 0.0;
        }
    }

    /// The screen's turn (degrees, `window.orientation` or
    /// `screen.orientation.angle`: 90 = the phone's top edge to the left).
    pub fn set_screen(&mut self, deg: f64) {
        if deg.is_finite() {
            self.screen_deg = (deg / 90.0).round() * 90.0;
        }
    }

    pub fn steering(&self) -> Steering {
        match self.attitude {
            None => Steering::Finger,
            Some(_) if self.absolute || self.offset.deg.is_some() => Steering::Compass,
            Some(_) => Steering::NoCompass,
        }
    }

    /// A finger's drag in fractions of the picture's width and height; the
    /// ground stays under the finger. Up and down only without sensors.
    pub fn drag(&mut self, dx: f64, dy: f64, fov_deg: (f64, f64)) {
        if !(dx.is_finite() && dy.is_finite()) {
            return;
        }
        self.hand_deg = short_way_deg(self.hand_deg - dx * fov_deg.0);
        if self.attitude.is_none() {
            self.hand_pitch_deg = (self.hand_pitch_deg + dy * fov_deg.1)
                .clamp(-HAND_PITCH_MAX_DEG, HAND_PITCH_MAX_DEG);
        }
    }

    /// The correction by hand (degrees clockwise, −180 … 180).
    pub fn hand_deg(&self) -> f64 {
        self.hand_deg
    }

    pub fn reset_hand(&mut self) {
        self.hand_deg = 0.0;
        self.hand_pitch_deg = 0.0;
    }

    /// Whether to show the advice about a poor compass now.
    pub fn poor_compass_hint(&self) -> bool {
        self.hint_for > 0.0
    }

    /// One frame of `dt` seconds.
    pub fn step(&mut self, dt: f64, b: &Bearings) -> Look {
        let dt = dt.clamp(0.0, 0.25);
        self.since_compass = (self.since_compass + dt).min(1.0);
        self.step_hint(dt);
        let Some(target) = self.attitude else {
            return self.finger_look(b);
        };
        let device = self.smooth.follow(target, dt);
        let screen = device * DQuat::from_rotation_z(-self.screen_deg.to_radians());
        let north = if self.absolute {
            b.declination_deg + b.grid_north_deg
        } else if let Some(o) = self.offset.deg {
            o + b.declination_deg + b.grid_north_deg
        } else {
            *self
                .free_offset
                .get_or_insert_with(|| short_way_deg(b.start_deg - heading_deg(screen)))
        };
        let q = clockwise(north + self.hand_deg) * screen;
        Look {
            look: drawn(q * DVec3::NEG_Z),
            up: drawn(q * DVec3::Y),
        }
    }

    fn finger_look(&self, b: &Bearings) -> Look {
        let yaw = (b.start_deg + self.hand_deg).to_radians();
        let pitch = self.hand_pitch_deg.to_radians();
        let ahead = DVec3::new(yaw.sin(), yaw.cos(), 0.0);
        Look {
            look: drawn(ahead * pitch.cos() + DVec3::Z * pitch.sin()),
            up: drawn(DVec3::Z * pitch.cos() - ahead * pitch.sin()),
        }
    }

    fn step_hint(&mut self, dt: f64) {
        let poor = self
            .last_compass
            .is_some_and(|c| c.accuracy_deg < 0.0 || c.accuracy_deg > POOR_COMPASS_DEG);
        self.poor_for = if poor { self.poor_for + dt } else { 0.0 };
        self.hint_pause = (self.hint_pause - dt).max(0.0);
        self.hint_for = if poor {
            (self.hint_for - dt).max(0.0)
        } else {
            0.0
        };
        if self.poor_for > 1.0 && self.hint_pause == 0.0 {
            self.hint_for = HINT_S;
            self.hint_pause = HINT_PAUSE_S;
        }
    }
}

/// Ground axes (east, north, up) → the drawn ones (x east, y up, z south).
fn drawn(v: DVec3) -> [f64; 3] {
    let v = v.normalize();
    [v.x, v.z, -v.y]
}

/// The heading of a screen attitude (degrees clockwise): where its back
/// looks, or near the vertical where the picture's upper edge lies.
fn heading_deg(screen: DQuat) -> f64 {
    let m = DMat3::from_quat(screen);
    let (up, look) = (m.y_axis, -m.z_axis);
    azimuth_deg(if look.z.abs() < 0.9 {
        look
    } else if look.z < 0.0 {
        up
    } else {
        -up
    })
}
