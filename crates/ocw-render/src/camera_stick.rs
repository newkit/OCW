//! The camera's right-stick feel (spec 3.2.6 C1), pure and Bevy-free:
//! the stick's shaping (radial dead zone, outer zone, expo curve,
//! sensitivity, invert), the rate ramp, the orbit step (yaw wrap,
//! elevation limits, the zoom of LB + stick), the automatic reset after
//! the rider's chosen idle time (*Reset camera view after*,
//! [`ResetAfter`]), the eased manual reset and the no-wind-up rule
//! against a lifted eye.
//!
//! It lives here, next to the camera that uses it (as
//! [`crate::camera_smooth`]); `ocw_client::camera_stick` re-exports it, so
//! the client, the shared UI and the renderer share one module. The same
//! shaping serves every right-stick camera: the ride's orbit, the
//! workshop's orbit and the unicorn's / OCW Studio's look (C5).

use std::f32::consts::{FRAC_PI_2, PI, TAU};

/// The radial dead zone: a stick closer to the centre is at rest.
pub const DEAD_ZONE: f32 = 0.15;
/// The deflection that counts as full (worn sticks never reach 1.0).
pub const FULL_AT: f32 = 0.95;
/// The expo curve's weight: out = (1 − e)·r + e·r³.
pub const EXPO: f32 = 0.5;
/// The orbit's rates at full deflection and 100 % (rad/s): 180°/s yaw …
pub const YAW_RATE: f32 = PI;
/// … and 90°/s elevation.
pub const PITCH_RATE: f32 = FRAC_PI_2;
/// The rate follows the stick's target with this time constant (s) …
pub const RAMP_S: f32 = 0.08;
/// … and this one when the stick is let go.
pub const RELEASE_S: f32 = 0.05;
/// LB + the stick's Y zooms by e^ZOOM_RATE per second at full deflection.
pub const ZOOM_RATE: f32 = 1.2;
/// The automatic reset ([`ResetAfter`]) eases home over this long for up
/// to 90° away …
pub const RETURN_MIN_S: f32 = 0.6;
/// … growing to this for 180°.
pub const RETURN_MAX_S: f32 = 1.0;
/// The reset (R3, C, the middle click, a two-finger double tap) eases
/// home over this long (s).
pub const RESET_S: f32 = 0.4;
/// The orbit's limits: the elevation (rad) …
pub const MIN_PITCH: f32 = -0.05;
pub const MAX_PITCH: f32 = 1.45;
/// … and the distance (m).
pub const MIN_DISTANCE: f32 = 2.5;
pub const MAX_DISTANCE: f32 = 80.0;
/// The sensitivity's range (1.0 = 100 %).
pub const MIN_SENSITIVITY: f32 = 0.5;
pub const MAX_SENSITIVITY: f32 = 2.0;

/// Where the orbit is: yaw around the rider (rad, 0 = behind, wrapping
/// in 0 … 2π), elevation (rad) and distance (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
}

impl Default for Pose {
    /// The classic chase view: 6.5 m behind, 2.6 m up (21.8°, 7.0 m).
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: (2.6f32).atan2(6.5),
            distance: (6.5f32 * 6.5 + 2.6 * 2.6).sqrt(),
        }
    }
}

/// The expo curve on a magnitude 0 … 1.
pub fn curve(r: f32) -> f32 {
    let r = r.clamp(0.0, 1.0);
    (1.0 - EXPO) * r + EXPO * r * r * r
}

/// The stick's raw (x, y) shaped: the radial dead zone (rescaled so the
/// output starts at 0 just outside it), full at [`FULL_AT`], the expo
/// curve; the direction kept (a diagonal stays a diagonal).
pub fn shape(x: f32, y: f32) -> (f32, f32) {
    let r = (x * x + y * y).sqrt();
    if !r.is_finite() || r <= DEAD_ZONE {
        return (0.0, 0.0);
    }
    let m = curve((r - DEAD_ZONE) / (FULL_AT - DEAD_ZONE));
    (x / r * m, y / r * m)
}

/// The rider's choices for every right-stick camera.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Feel {
    /// 1.0 = 100 % (`controls.camera_sensitivity` / 100).
    pub sensitivity: f32,
    /// Stick up looks down (`controls.invert_y`).
    pub invert_y: bool,
}

impl Default for Feel {
    fn default() -> Self {
        Self {
            sensitivity: 1.0,
            invert_y: false,
        }
    }
}

impl Feel {
    /// The sensitivity within its range.
    pub fn scale(&self) -> f32 {
        self.sensitivity.clamp(MIN_SENSITIVITY, MAX_SENSITIVITY)
    }

    /// The look of a shaped stick as (right, up) −1 … 1, scaled by the
    /// sensitivity and with Y inverted when asked (the unicorn's look
    /// and the workshop's orbit multiply their own rates).
    pub fn look(&self, shaped: (f32, f32)) -> (f32, f32) {
        let y = if self.invert_y { -shaped.1 } else { shaped.1 };
        (shaped.0 * self.scale(), y * self.scale())
    }
}

/// The orbit's target rates (yaw, pitch; rad/s) for a shaped stick:
/// right turns the view right (the yaw goes down, as a mouse drag to the
/// right), up looks up (the camera goes down behind the rider: the
/// elevation goes down) unless inverted.
pub fn orbit_rates(shaped: (f32, f32), feel: &Feel) -> (f32, f32) {
    let (x, y) = feel.look(shaped);
    (-x * YAW_RATE, -y * PITCH_RATE)
}

/// One step of a rate following its target (time constant [`RAMP_S`],
/// [`RELEASE_S`] when the target is 0).
pub fn ramp(current: f32, target: f32, dt: f32) -> f32 {
    // A reversal starts from rest (pulling back answers at once).
    let current = if current * target < 0.0 { 0.0 } else { current };
    let tau = if target == 0.0 { RELEASE_S } else { RAMP_S };
    let k = 1.0 - (-dt.max(0.0) / tau).exp();
    let next = current + (target - current) * k;
    if target == 0.0 && next.abs() < 1e-4 {
        0.0
    } else {
        next
    }
}

/// The yaw difference from `from` to `to` the short way round (−π … π].
pub fn short_way(from: f32, to: f32) -> f32 {
    let d = (to - from).rem_euclid(TAU);
    if d > PI { d - TAU } else { d }
}

/// Float slack for the idle time summed from frame times (s): 100
/// frames of 0.02 s add up to a hair under 2 s.
const IDLE_EPS_S: f64 = 1e-4;

/// The smoothstep of 0 … 1.
pub fn smoothstep(u: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}

/// How long the automatic reset takes for an angle (rad) away from home:
/// 0.6 s up to 90°, growing to 1.0 s at 180°; doubled with reduced
/// motion.
pub fn return_duration(angle: f32, reduced_motion: bool) -> f32 {
    let grow = ((angle.abs() - FRAC_PI_2) / FRAC_PI_2).clamp(0.0, 1.0);
    let d = RETURN_MIN_S + (RETURN_MAX_S - RETURN_MIN_S) * grow;
    if reduced_motion { 2.0 * d } else { d }
}

/// *Reset camera view after* (`controls.camera_reset_after`, spec 3.2.6,
/// decided 2026-12-16): the orbit eases back behind the rider – the
/// direction and the zoom – this long after the last camera input of any
/// device, or never (the default, C1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ResetAfter {
    S2,
    S10,
    S20,
    S30,
    #[default]
    Never,
}

impl ResetAfter {
    /// Every choice, in the menu's order.
    pub const ALL: [ResetAfter; 5] = [Self::S2, Self::S10, Self::S20, Self::S30, Self::Never];

    /// The setting's value: `2s`, `10s`, `20s`, `30s`, `never`.
    pub fn id(self) -> &'static str {
        match self {
            Self::S2 => "2s",
            Self::S10 => "10s",
            Self::S20 => "20s",
            Self::S30 => "30s",
            Self::Never => "never",
        }
    }

    /// The idle time before the reset (s); `None`: never.
    pub fn wait_s(self) -> Option<f32> {
        match self {
            Self::S2 => Some(2.0),
            Self::S10 => Some(10.0),
            Self::S20 => Some(20.0),
            Self::S30 => Some(30.0),
            Self::Never => None,
        }
    }
}

impl std::str::FromStr for ResetAfter {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::ALL
            .into_iter()
            .find(|r| r.id() == s)
            .ok_or_else(|| format!("unknown camera reset '{s}' (2s, 10s, 20s, 30s, never)"))
    }
}

/// The settings the orbit's controller needs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Settings {
    pub feel: Feel,
    pub reset_after: ResetAfter,
    pub reduced_motion: bool,
}

/// One frame of camera input for the controller.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Input {
    /// The look (right, up), each −1 … 1: a shaped stick, Shift + arrows
    /// as full deflection. Not yet scaled by the sensitivity.
    pub look: (f32, f32),
    /// The zoom, −1 … 1 (positive: closer): LB + the stick's Y, + / −.
    /// While set, the look's yaw is held still.
    pub zoom: f32,
    /// LB is held (the stick zooms; the look is ignored).
    pub zoom_held: bool,
    /// Another device moved the orbit this frame (the mouse, the fingers):
    /// counts as camera input (the automatic reset waits, an ease stops).
    pub moved: bool,
    /// Back to the default view (eased over [`RESET_S`]).
    pub reset: bool,
}

impl Input {
    /// Whether anything asked for the camera this frame.
    pub fn any(&self) -> bool {
        self.look != (0.0, 0.0) || self.zoom != 0.0 || self.moved || self.reset
    }
}

/// An ease of the orbit towards a goal.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Ease {
    from: Pose,
    to: Pose,
    /// The yaw's way (the short way round).
    dyaw: f32,
    /// Ease the distance too (both resets do; kept as a switch for an
    /// ease of the direction only).
    distance: bool,
    t: f32,
    duration: f32,
}

impl Ease {
    fn new(from: Pose, to: Pose, distance: bool, duration: f32) -> Self {
        Self {
            from,
            to,
            dyaw: short_way(from.yaw, to.yaw),
            distance,
            t: 0.0,
            duration: duration.max(1e-3),
        }
    }

    fn at(&self) -> Pose {
        let u = smoothstep(self.t / self.duration);
        Pose {
            yaw: (self.from.yaw + self.dyaw * u).rem_euclid(TAU),
            pitch: self.from.pitch + (self.to.pitch - self.from.pitch) * u,
            distance: if self.distance {
                self.from.distance + (self.to.distance - self.from.distance) * u
            } else {
                self.from.distance
            },
        }
    }

    fn done(&self) -> bool {
        self.t >= self.duration
    }
}

/// The orbit's controller: the rate ramp, the time since the last input,
/// a running ease (the automatic or the manual reset). Step it once a
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Control {
    /// The ramped rates (yaw, pitch; rad/s) and zoom (−1 … 1).
    rate: (f32, f32),
    zoom: f32,
    /// Seconds since the last camera input (summed in f64: 30 s of 1/60 s
    /// frames in f32 drift by milliseconds).
    idle_s: f64,
    ease: Option<Ease>,
}

impl Control {
    /// Whether an ease runs (the automatic or the manual reset).
    pub fn easing(&self) -> bool {
        self.ease.is_some()
    }

    /// Seconds since the last camera input.
    pub fn idle_s(&self) -> f32 {
        self.idle_s as f32
    }

    /// The ramped (yaw, pitch) rates now (rad/s).
    pub fn rates(&self) -> (f32, f32) {
        self.rate
    }

    /// One frame: the input moves `pose` (rates ramped, limits kept), a
    /// reset starts the eased way home, a pause of the chosen length
    /// ([`ResetAfter`]) starts the automatic reset, any input stops a
    /// running ease where it is. `home` is the default view.
    pub fn step(&mut self, pose: &mut Pose, input: &Input, s: &Settings, dt: f32) {
        let dt = dt.max(0.0);
        let home = Pose::default();
        // The look's target rates; LB holds the look still and zooms.
        let (look, zoom) = if input.zoom_held {
            ((0.0, 0.0), input.zoom)
        } else {
            (input.look, input.zoom)
        };
        let target = orbit_rates(look, &s.feel);
        self.rate = (
            ramp(self.rate.0, target.0, dt),
            ramp(self.rate.1, target.1, dt),
        );
        self.zoom = ramp(self.zoom, zoom, dt);
        let touched = input.any();
        if touched {
            self.idle_s = 0.0;
        } else {
            self.idle_s += f64::from(dt);
        }
        if input.reset {
            self.ease = Some(Ease::new(*pose, home, true, RESET_S));
            self.rate = (0.0, 0.0);
            self.zoom = 0.0;
        } else if touched {
            // Input takes over from an ease, where it is.
            self.ease = None;
        }
        if self.ease.is_none() {
            pose.yaw = (pose.yaw + self.rate.0 * dt).rem_euclid(TAU);
            pose.pitch = (pose.pitch + self.rate.1 * dt).clamp(MIN_PITCH, MAX_PITCH);
            pose.distance = (pose.distance * (-ZOOM_RATE * self.zoom * dt).exp())
                .clamp(MIN_DISTANCE, MAX_DISTANCE);
        }
        // The automatic reset (C2 (b)): after the chosen pause the
        // direction and the zoom home in one eased motion, once. The idle
        // time is the same for every device (the stick's and the zoom's
        // ramps have run out long before the shortest choice, 2 s).
        if self.ease.is_none()
            && s.reset_after
                .wait_s()
                .is_some_and(|w| self.idle_s + IDLE_EPS_S >= f64::from(w))
            && self.rate == (0.0, 0.0)
            && self.zoom == 0.0
        {
            let dyaw = short_way(pose.yaw, home.yaw);
            let dpitch = home.pitch - pose.pitch;
            let ddist = home.distance - pose.distance;
            if dyaw.abs() > 1e-4 || dpitch.abs() > 1e-4 || ddist.abs() > 1e-3 {
                let angle = dyaw.abs().max(dpitch.abs());
                self.ease = Some(Ease::new(
                    *pose,
                    home,
                    true,
                    return_duration(angle, s.reduced_motion),
                ));
            }
        }
        if let Some(e) = self.ease.as_mut() {
            e.t += dt;
            *pose = e.at();
            if e.done() {
                *pose = e.to_pose();
                self.ease = None;
            }
        }
    }

    /// No wind-up against the ground (C1): while the solids hold the eye
    /// at `effective` elevation above the one the stick asked for and the
    /// stick still pushes down (the elevation's rate below 0), the stored
    /// elevation follows the effective one, so pulling back answers at
    /// once.
    pub fn unwind(&self, pose: &mut Pose, effective: Option<f32>) {
        if let Some(e) = effective
            && e > pose.pitch
            && self.rate.1 < 0.0
        {
            pose.pitch = e.min(MAX_PITCH);
        }
    }
}

impl Ease {
    fn to_pose(self) -> Pose {
        Pose {
            yaw: self.to.yaw.rem_euclid(TAU),
            pitch: self.to.pitch,
            distance: if self.distance {
                self.to.distance
            } else {
                self.from.distance
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 100.0;

    fn deg(r: f32) -> f32 {
        r.to_degrees()
    }

    /// The angle from behind (0 … 180°).
    fn off_home(p: &Pose) -> f32 {
        deg(short_way(p.yaw, 0.0).abs())
    }

    fn run(c: &mut Control, p: &mut Pose, i: Input, s: &Settings, secs: f32) {
        let n = (secs / DT).round() as usize;
        for _ in 0..n {
            c.step(p, &i, s, DT);
        }
    }

    #[test]
    fn the_dead_zone_edges_and_the_outer_zone() {
        assert_eq!(shape(0.149, 0.0), (0.0, 0.0));
        assert_eq!(shape(0.0, -0.149), (0.0, 0.0));
        let just = shape(0.16, 0.0).0;
        assert!(just > 0.0 && just < 0.02, "{just}");
        assert!((shape(0.95, 0.0).0 - 1.0).abs() < 1e-5);
        assert!((shape(1.0, 0.0).0 - 1.0).abs() < 1e-5, "beyond full: 1");
        assert_eq!(shape(f32::NAN, 0.0), (0.0, 0.0));
    }

    #[test]
    fn a_diagonal_keeps_its_direction() {
        // Per axis 0.12 each (inside a per-axis dead zone), but 0.17 off
        // the centre: radial, so it moves – diagonally.
        let (x, y) = shape(0.12, 0.12);
        assert!(x > 0.0 && (x - y).abs() < 1e-6);
        let (x, y) = shape(0.6, -0.3);
        assert!(((y / x) - (-0.5)).abs() < 1e-5, "{x} {y}");
    }

    #[test]
    fn the_curve_ends_and_rises() {
        assert_eq!(curve(0.0), 0.0);
        assert!((curve(1.0) - 1.0).abs() < 1e-6);
        assert!((curve(0.5) - 0.3125).abs() < 1e-6, "finer near the centre");
        let mut last = -1.0;
        for i in 0..=100 {
            let v = curve(i as f32 / 100.0);
            assert!(v > last);
            last = v;
        }
    }

    #[test]
    fn rates_scale_with_the_sensitivity() {
        for (pct, want) in [(50.0, 90.0), (100.0, 180.0), (200.0, 360.0)] {
            let f = Feel {
                sensitivity: pct / 100.0,
                invert_y: false,
            };
            let (yaw, pitch) = orbit_rates((1.0, 1.0), &f);
            assert!((deg(-yaw) - want).abs() < 1e-3, "{pct} %: {}", deg(yaw));
            assert!((deg(-pitch) - want / 2.0).abs() < 1e-3);
        }
        // Up looks up (the elevation goes down); inverted the other way.
        assert!(orbit_rates((0.0, 1.0), &Feel::default()).1 < 0.0);
        let inv = Feel {
            invert_y: true,
            ..Feel::default()
        };
        assert!(orbit_rates((0.0, 1.0), &inv).1 > 0.0);
        // Right turns the view right: the yaw goes down (as the mouse).
        assert!(orbit_rates((1.0, 0.0), &Feel::default()).0 < 0.0);
    }

    #[test]
    fn one_second_full_right_is_180_degrees_less_the_ramp() {
        let mut c = Control::default();
        let mut p = Pose::default();
        let s = Settings::default();
        run(
            &mut c,
            &mut p,
            Input {
                look: (1.0, 0.0),
                ..Default::default()
            },
            &s,
            1.0,
        );
        // 180° less the ramp's lag (180 · 0.08 = 14.4°).
        let turned = off_home(&p);
        assert!((turned - (180.0 - 14.4)).abs() < 1.5, "{turned}");
    }

    #[test]
    fn the_ramp_time_constants() {
        // 63 % of the way after one time constant.
        let mut r = 0.0;
        for _ in 0..8 {
            r = ramp(r, 1.0, 0.01);
        }
        assert!((r - 0.632).abs() < 0.01, "{r}");
        let mut r = 1.0;
        for _ in 0..5 {
            r = ramp(r, 0.0, 0.01);
        }
        assert!((r - 0.368).abs() < 0.01, "release {r}");
        for _ in 0..100 {
            r = ramp(r, 0.0, 0.01);
        }
        assert_eq!(r, 0.0, "no drift");
    }

    #[test]
    fn the_yaw_wraps_and_the_limits_hold() {
        let mut c = Control::default();
        let mut p = Pose::default();
        let s = Settings {
            reset_after: ResetAfter::Never,
            ..Default::default()
        };
        run(
            &mut c,
            &mut p,
            Input {
                look: (-1.0, 0.0),
                ..Default::default()
            },
            &s,
            2.5,
        );
        assert!((0.0..TAU).contains(&p.yaw), "{}", p.yaw);
        run(
            &mut c,
            &mut p,
            Input {
                look: (0.0, 1.0),
                ..Default::default()
            },
            &s,
            3.0,
        );
        assert_eq!(p.pitch, MIN_PITCH);
        run(
            &mut c,
            &mut p,
            Input {
                look: (0.0, -1.0),
                ..Default::default()
            },
            &s,
            3.0,
        );
        assert_eq!(p.pitch, MAX_PITCH);
    }

    #[test]
    fn lb_zooms_between_the_limits_and_holds_the_yaw() {
        let mut c = Control::default();
        let mut p = Pose::default();
        let s = Settings::default();
        let zoom_in = Input {
            look: (1.0, 1.0),
            zoom: 1.0,
            zoom_held: true,
            ..Default::default()
        };
        run(&mut c, &mut p, zoom_in, &s, 0.5);
        assert_eq!(p.yaw, 0.0, "the yaw held still");
        assert!(p.distance < Pose::default().distance);
        run(&mut c, &mut p, zoom_in, &s, 3.0);
        assert_eq!(p.distance, MIN_DISTANCE);
        run(
            &mut c,
            &mut p,
            Input {
                zoom: -1.0,
                zoom_held: true,
                ..zoom_in
            },
            &s,
            4.0,
        );
        assert_eq!(p.distance, MAX_DISTANCE);
        // The whole range in about 3 s: ln(80 / 2.5) / 1.2 = 2.9 s.
        assert!(((80.0f32 / 2.5).ln() / ZOOM_RATE - 2.89).abs() < 0.01);
    }

    /// The automatic reset after 2 s (the shortest choice).
    const AFTER_2S: Settings = Settings {
        feel: Feel {
            sensitivity: 1.0,
            invert_y: false,
        },
        reset_after: ResetAfter::S2,
        reduced_motion: false,
    };

    /// Put to `yaw_deg` by a camera input, then the automatic reset's
    /// timing with `s`.
    fn moved_to(yaw_deg: f32, s: Settings) -> (Control, Pose, Settings) {
        let mut p = Pose {
            yaw: yaw_deg.to_radians(),
            ..Pose::default()
        };
        let mut c = Control::default();
        c.step(
            &mut p,
            &Input {
                moved: true,
                ..Default::default()
            },
            &s,
            DT,
        );
        (c, p, s)
    }

    fn spring_from(yaw_deg: f32) -> (Control, Pose, Settings) {
        moved_to(yaw_deg, AFTER_2S)
    }

    /// Each choice resets after exactly its idle time – not a frame
    /// earlier, and in the frame it is reached (spec 3.2.6, decided
    /// 2026-12-16) – and `never` never does; the default is `never` (C1).
    #[test]
    fn each_choice_resets_after_exactly_its_idle_time() {
        assert_eq!(Settings::default().reset_after, ResetAfter::Never);
        assert_eq!(
            ResetAfter::ALL.map(ResetAfter::id),
            ["2s", "10s", "20s", "30s", "never"]
        );
        for r in ResetAfter::ALL {
            assert_eq!(r.id().parse::<ResetAfter>(), Ok(r));
        }
        assert!("spring".parse::<ResetAfter>().is_err());
        for (r, wait) in [
            (ResetAfter::S2, 2.0),
            (ResetAfter::S10, 10.0),
            (ResetAfter::S20, 20.0),
            (ResetAfter::S30, 30.0),
        ] {
            assert_eq!(r.wait_s(), Some(wait));
            for dt in [DT, 0.02, 1.0 / 60.0] {
                let s = Settings {
                    reset_after: r,
                    ..AFTER_2S
                };
                let (mut c, mut p, s) = moved_to(90.0, s);
                // The input's frame was idle 0 s; count the idle frames.
                let n = (wait / dt).round() as usize;
                for _ in 0..n - 1 {
                    c.step(&mut p, &Input::default(), &s, dt);
                }
                assert!(!c.easing(), "{r:?} at {dt}: nothing a frame early");
                assert!((off_home(&p) - 90.0).abs() < 1e-3);
                c.step(&mut p, &Input::default(), &s, dt);
                assert!(c.easing(), "{r:?} at {dt}: the ease starts at {wait} s");
            }
        }
        assert_eq!(ResetAfter::Never.wait_s(), None);
        let (mut c, mut p, s) = moved_to(
            120.0,
            Settings {
                reset_after: ResetAfter::Never,
                ..AFTER_2S
            },
        );
        p.distance = 20.0;
        run(&mut c, &mut p, Input::default(), &s, 120.0);
        assert!((off_home(&p) - 120.0).abs() < 1e-3, "never");
        assert_eq!(p.distance, 20.0);
        assert!(!c.easing());
    }

    #[test]
    fn the_reset_waits_then_eases_home() {
        let (mut c, mut p, s) = spring_from(90.0);
        let idle = Input::default();
        run(&mut c, &mut p, idle, &s, 1.98);
        assert!((off_home(&p) - 90.0).abs() < 1e-3, "nothing before 2 s");
        run(&mut c, &mut p, idle, &s, 0.03);
        assert!(c.easing(), "the ease starts at 2 s");
        // Half-way at 0.3 s, home at 0.6 s (smoothstep).
        run(&mut c, &mut p, idle, &s, 0.29);
        assert!((off_home(&p) - 45.0).abs() < 3.0, "{}", off_home(&p));
        run(&mut c, &mut p, idle, &s, 0.31);
        assert!(off_home(&p) < 0.01, "{}", off_home(&p));
        assert!(!c.easing());
        assert!((p.pitch - Pose::default().pitch).abs() < 1e-5);
        assert_eq!(return_duration(PI, false), 1.0);
        assert_eq!(return_duration(FRAC_PI_2, false), 0.6);
        assert_eq!(return_duration(0.3, false), 0.6);
        assert_eq!(return_duration(FRAC_PI_2, true), 1.2, "reduced motion");
    }

    /// C2 (b): the automatic reset brings back the direction and the
    /// zoom, in the same eased motion (from 180°: 1.0 s; the zoom half-way
    /// when the direction is).
    #[test]
    fn the_reset_brings_back_direction_and_zoom_together() {
        let (mut c, mut p, s) = spring_from(180.0);
        p.distance = 20.0;
        p.pitch = 1.0;
        run(&mut c, &mut p, Input::default(), &s, 2.0 + 0.5);
        let home = Pose::default();
        // Half-way in time: half-way in angle and in distance.
        let half_d = (20.0 + home.distance) / 2.0;
        assert!((p.distance - half_d).abs() < 0.6, "{}", p.distance);
        assert!((off_home(&p) - 90.0).abs() < 5.0, "{}", off_home(&p));
        run(&mut c, &mut p, Input::default(), &s, 0.45);
        assert!(off_home(&p) > 0.01, "not home before 1.0 s");
        run(&mut c, &mut p, Input::default(), &s, 0.08);
        assert!(off_home(&p) < 0.01);
        assert!((p.distance - home.distance).abs() < 1e-4, "the zoom too");
        assert!((p.pitch - home.pitch).abs() < 1e-5);
        // Only zoomed (behind the rider): the zoom alone comes back.
        let (mut c, mut p, s) = spring_from(0.0);
        p.distance = 40.0;
        run(&mut c, &mut p, Input::default(), &s, 2.0 + 0.7);
        assert!((p.distance - home.distance).abs() < 1e-4, "{}", p.distance);
        // With reduced motion the ease takes twice as long.
        let (mut c, mut p, s) = moved_to(
            180.0,
            Settings {
                reduced_motion: true,
                ..AFTER_2S
            },
        );
        run(&mut c, &mut p, Input::default(), &s, 2.0 + 1.9);
        assert!(off_home(&p) > 0.01);
        run(&mut c, &mut p, Input::default(), &s, 0.15);
        assert!(off_home(&p) < 0.01);
    }

    #[test]
    fn the_reset_goes_the_short_way() {
        let (mut c, mut p, s) = spring_from(350.0);
        let mut max_off = 0.0f32;
        for _ in 0..300 {
            c.step(&mut p, &Input::default(), &s, DT);
            max_off = max_off.max(off_home(&p));
        }
        assert!(max_off <= 10.0 + 1e-3, "over 0°, not back round: {max_off}");
        assert!(off_home(&p) < 0.01);
    }

    #[test]
    fn input_stops_the_ease_where_it_is() {
        let (mut c, mut p, s) = spring_from(120.0);
        run(&mut c, &mut p, Input::default(), &s, 2.3);
        assert!(c.easing());
        let at = off_home(&p);
        c.step(
            &mut p,
            &Input {
                moved: true,
                ..Default::default()
            },
            &s,
            DT,
        );
        assert!(!c.easing());
        run(&mut c, &mut p, Input::default(), &s, 1.5);
        assert!(
            (off_home(&p) - at).abs() < 0.5,
            "it stays until the next pause"
        );
    }

    /// Every kind of camera input restarts the one idle timer: the look
    /// (stick, Shift + arrows), the zoom (LB + stick, + / −) and a move
    /// by another device (the mouse's drag and wheel, the fingers).
    #[test]
    fn every_kind_of_input_restarts_the_timer() {
        for input in [
            Input {
                look: (0.3, 0.0),
                ..Default::default()
            },
            Input {
                look: (0.0, -1.0),
                ..Default::default()
            },
            Input {
                zoom: 1.0,
                zoom_held: true,
                ..Default::default()
            },
            Input {
                zoom: -1.0,
                ..Default::default()
            },
            Input {
                moved: true,
                ..Default::default()
            },
        ] {
            let (mut c, mut p, s) = spring_from(60.0);
            run(&mut c, &mut p, Input::default(), &s, 1.5);
            c.step(&mut p, &input, &s, DT);
            assert_eq!(c.idle_s(), 0.0, "{input:?}");
            // 1.9 s later (the ramps run out within 0.6 s): no reset yet.
            run(&mut c, &mut p, Input::default(), &s, 1.9);
            assert!(!c.easing(), "{input:?}");
            run(&mut c, &mut p, Input::default(), &s, 0.2);
            assert!(c.easing() || off_home(&p) < 0.01, "{input:?}");
        }
    }

    #[test]
    fn never_never_returns() {
        let (mut c, mut p, _) = spring_from(120.0);
        let s = Settings {
            reset_after: ResetAfter::Never,
            ..Default::default()
        };
        run(&mut c, &mut p, Input::default(), &s, 10.0);
        assert!((off_home(&p) - 120.0).abs() < 1e-3);
    }

    #[test]
    fn the_reset_eases_everything_home_in_0_4_s() {
        let mut p = Pose {
            yaw: 2.0,
            pitch: 1.0,
            distance: 30.0,
        };
        let mut c = Control::default();
        let s = Settings {
            reset_after: ResetAfter::Never,
            ..Default::default()
        };
        c.step(
            &mut p,
            &Input {
                reset: true,
                ..Default::default()
            },
            &s,
            DT,
        );
        run(&mut c, &mut p, Input::default(), &s, 0.18);
        assert!(p != Pose::default());
        run(&mut c, &mut p, Input::default(), &s, 0.22);
        assert!(off_home(&p) < 1e-3);
        assert!((p.distance - Pose::default().distance).abs() < 1e-4);
        assert!((p.pitch - Pose::default().pitch).abs() < 1e-5);
    }

    #[test]
    fn no_wind_up_against_a_lifted_eye() {
        let mut c = Control::default();
        let mut p = Pose::default();
        let s = Settings::default();
        // Pushing down (looking up): the elevation goes down …
        run(
            &mut c,
            &mut p,
            Input {
                look: (0.0, 1.0),
                ..Default::default()
            },
            &s,
            0.3,
        );
        let asked = p.pitch;
        // … but the ground holds the eye at 0.3 rad: the stored follows.
        c.unwind(&mut p, Some(0.3));
        assert_eq!(p.pitch, 0.3);
        assert!(asked < 0.3);
        // Not pushing down: the stored stays (the eye drops back when the
        // ground passes).
        let c2 = Control::default();
        let mut p2 = Pose {
            pitch: 0.1,
            ..Pose::default()
        };
        c2.unwind(&mut p2, Some(0.3));
        assert_eq!(p2.pitch, 0.1);
        // Pulling back answers at once: the next frame up raises it.
        c.step(
            &mut p,
            &Input {
                look: (0.0, -1.0),
                ..Default::default()
            },
            &s,
            DT,
        );
        c.step(
            &mut p,
            &Input {
                look: (0.0, -1.0),
                ..Default::default()
            },
            &s,
            DT,
        );
        assert!(p.pitch > 0.3);
    }
}
