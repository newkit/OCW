//! The lights of the aircraft (spec 14 Phase 18, 18C *The aircraft's
//! lights*): when each lamp is on, how strong it is towards the eye and
//! how it shows on the screen. Pure; `crate::aircraft` draws it.
//!
//! - **Position lights** (red left, green right, white tail) are steady,
//!   each seen only in its own sector: 14 CFR 25.1387 (the angles),
//!   25.1391 and 25.1393 (the least intensities round and above / below).
//! - **Anti-collision lights** flash: the red beacon and the white
//!   strobes, 40 – 100 times a minute (14 CFR 25.1401 (c)), with the
//!   effective intensities of 25.1401 (f), a rotorcraft's of 27.1401 (f).
//!   A frame shows the share of its time a lamp was on ([`Blink::share`]):
//!   no flash is lost between two frames at any frame rate.
//! - **Brightness**: candela over the distance squared, through the haze,
//!   as a star's magnitude on the scale the planets are drawn with
//!   (`ocw_sky::night`), dimmed by the scene's exposure: a point of a
//!   fixed small size whose brightness falls with the distance.

use bevy::math::{Quat, Vec3};

/// A lamp of an aircraft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lamp {
    Red,
    Green,
    White,
    Beacon,
    Strobe,
    Burner,
}

impl Lamp {
    /// The lamp of the model node `name`.
    pub fn of(name: &str) -> Option<Self> {
        Some(match name {
            "light_nav_l" => Self::Red,
            "light_nav_r" => Self::Green,
            "light_tail" => Self::White,
            "light_beacon" => Self::Beacon,
            n if n.starts_with("light_strobe") => Self::Strobe,
            "light_burner" => Self::Burner,
            _ => return None,
        })
    }

    /// Its colour (linear, the main channel 1).
    pub fn rgb(self) -> [f32; 3] {
        match self {
            Self::Red | Self::Beacon => [1.0, 0.035, 0.02],
            Self::Green => [0.035, 1.0, 0.17],
            Self::White | Self::Strobe => [1.0, 1.0, 0.92],
            Self::Burner => [1.0, 0.4, 0.075],
        }
    }

    /// Its luminance at `rgb` × 1 (Rec. 709). Candela count what the eye
    /// sees: a red lamp needs four times the red channel to look as bright
    /// as a white star of its magnitude.
    fn luminance(self) -> f32 {
        let [r, g, b] = self.rgb();
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    /// The most its main channel gets: white burns out to pure white, a
    /// colour stays a colour (more turns pale in the tonemapping).
    fn max_value(self) -> f32 {
        match self {
            Self::White | Self::Strobe => WHITE_MAX,
            _ => COLOUR_MAX,
        }
    }

    /// Whether it flashes (the anti-collision lights).
    pub fn flashes(self) -> bool {
        matches!(self, Self::Beacon | Self::Strobe)
    }
}

/// The part of the directions round the aircraft a lamp is seen from,
/// beside its intensity table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cover {
    /// All round.
    All,
    /// From above (a beacon on the fuselage's top) or below (its twin on
    /// the belly); level with the aircraft each shows half.
    Top,
    Belly,
    /// The left / right half and a little across (a wing-tip strobe).
    Left,
    Right,
}

/// A lamp at its place in the model.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LampSpot {
    pub at: Vec3,
    pub lamp: Lamp,
    pub cover: Cover,
}

/// When a flashing lamp is on: flashes of `on_s` at `starts` (s) in every
/// `period_s`, shifted by `phase_s`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Blink {
    pub period_s: f64,
    pub starts: &'static [f64],
    pub on_s: f64,
    pub phase_s: f64,
}

/// The beacon: once a second (60 a minute).
pub const BEACON_PERIOD_S: f64 = 1.0;
const BEACON_ON_S: f64 = 0.12;
/// A strobe that flashes once (55 a minute), and one that flashes twice in
/// quick succession (46 pairs, 92 flashes a minute).
pub const STROBE_SINGLE_PERIOD_S: f64 = 1.1;
pub const STROBE_DOUBLE_PERIOD_S: f64 = 1.3;
const STROBE_ON_S: f64 = 0.05;
/// The rates differ by up to this share from aircraft to aircraft.
const RATE_SPREAD: f64 = 0.05;

/// Whether the model's strobes flash twice in quick succession (one of the
/// two narrow-bodies) or once.
pub fn double_strobe(model: &str) -> bool {
    model == "vehicles/airliner-twinjet"
}

/// A number 0 – 1 of an aircraft (its own phase and rate).
fn draw(id: u64, salt: u64) -> f64 {
    (ocw_sim::air::mix(id ^ salt.rotate_left(32)) >> 11) as f64 / (1u64 << 53) as f64
}

/// How `lamp` of aircraft `id` (of `model`) flashes; `None`: steady.
pub fn blink(lamp: Lamp, model: &str, id: u64) -> Option<Blink> {
    let (period, starts, on_s, salt): (_, &'static [f64], _, _) = match lamp {
        Lamp::Beacon => (BEACON_PERIOD_S, &[0.0], BEACON_ON_S, 0xBEAC),
        Lamp::Strobe if double_strobe(model) => {
            (STROBE_DOUBLE_PERIOD_S, &[0.0, 0.17], STROBE_ON_S, 0x57B0)
        }
        Lamp::Strobe => (STROBE_SINGLE_PERIOD_S, &[0.0], STROBE_ON_S, 0x57B0),
        _ => return None,
    };
    let period_s = period * (1.0 + RATE_SPREAD * (2.0 * draw(id, salt) - 1.0));
    Some(Blink {
        period_s,
        starts,
        on_s,
        phase_s: period_s * draw(id, salt + 1),
    })
}

impl Blink {
    /// Seconds the lamp was on from the clock's zero to `t`.
    fn on_until(&self, t: f64) -> f64 {
        let x = t + self.phase_s;
        let n = (x / self.period_s).floor();
        let into = x - n * self.period_s;
        n * self.starts.len() as f64 * self.on_s
            + self
                .starts
                .iter()
                .map(|s| (into - s).clamp(0.0, self.on_s))
                .sum::<f64>()
    }

    /// The share (0 – 1) of the frame's time – the `dt` seconds up to `t` –
    /// the lamp was on: what a frame shows of a flash. A flash between two
    /// frames is in the next one, and all frames together show the whole
    /// light of every flash.
    pub fn share(&self, t: f64, dt: f64) -> f32 {
        // A standing clock: on or off as it is now.
        let dt = dt.max(1.0e-6);
        (((self.on_until(t) - self.on_until(t - dt)) / dt) as f32).clamp(0.0, 1.0)
    }

    /// Flashes a minute.
    pub fn per_minute(&self) -> f64 {
        60.0 / self.period_s * self.starts.len() as f64
    }

    /// How much stronger the lamp is during its flash than its *effective*
    /// intensity, the steady light the eye takes it for (14 CFR 25.1401
    /// (e), Blondel and Rey: I = ∫ I dt / (0.2 s + the flash's length)).
    pub fn peak(&self) -> f32 {
        ((0.2 + self.on_s) / self.on_s) as f32
    }
}

/// Linear between `keys` (x ascending), constant beyond them.
fn keyed(keys: &[(f32, f32)], x: f32) -> f32 {
    let (first, last) = (keys[0], keys[keys.len() - 1]);
    if x <= first.0 {
        return first.1;
    }
    for w in keys.windows(2) {
        let ((x0, y0), (x1, y1)) = (w[0], w[1]);
        if x <= x1 {
            return y0 + (y1 - y0) * (x - x0) / (x1 - x0);
        }
    }
    last.1
}

/// The forward position lights (cd) by the angle from dead ahead on their
/// own side (°; negative: across the nose): 14 CFR 25.1391 – 40 to 10°, 30
/// to 20°, 5 to 110° –, fading out in a few degrees beyond its sector.
const FORWARD_CD: [(f32, f32); 7] = [
    (-3.0, 0.0),
    (0.0, 40.0),
    (10.0, 40.0),
    (20.0, 30.0),
    (25.0, 5.0),
    (110.0, 5.0),
    (115.0, 0.0),
];
/// The white tail light (cd) by the angle from dead ahead: 20 in the rear
/// 140°.
const TAIL_CD: [(f32, f32); 2] = [(105.0, 0.0), (110.0, 20.0)];
/// The position lights' share by the angle above or below (25.1393).
const VERTICAL: [(f32, f32); 9] = [
    (0.0, 1.0),
    (5.0, 0.9),
    (10.0, 0.8),
    (15.0, 0.7),
    (20.0, 0.5),
    (30.0, 0.3),
    (40.0, 0.1),
    (50.0, 0.05),
    (90.0, 0.05),
];
/// The anti-collision lights' effective intensity (cd) by the angle above
/// or below (25.1401 (f)); beyond 75° nothing is asked.
const STROBE_CD: [(f32, f32); 6] = [
    (5.0, 400.0),
    (10.0, 240.0),
    (20.0, 80.0),
    (30.0, 40.0),
    (75.0, 20.0),
    (90.0, 10.0),
];
/// The same of a rotorcraft (27.1401 (f)); also every red beacon's here.
/// Beyond 30° nothing is asked: it falls like the table above.
const BEACON_CD: [(f32, f32); 6] = [
    (5.0, 150.0),
    (10.0, 90.0),
    (20.0, 30.0),
    (30.0, 15.0),
    (75.0, 7.5),
    (90.0, 4.0),
];

/// The (effective) intensity (cd) of `spot` towards `dir`, a direction in
/// the aircraft's frame (right +X, up +Y, ahead −Z).
pub fn intensity_cd(spot: &LampSpot, rotorcraft: bool, dir: Vec3) -> f32 {
    let dir = dir.normalize_or(Vec3::NEG_Z);
    // From dead ahead, right positive.
    let round = dir.x.atan2(-dir.z).to_degrees();
    let el = dir.y.clamp(-1.0, 1.0).asin().to_degrees();
    let up = el.abs();
    // Straight above or below every side is the same.
    let side = |own: f32| own * round;
    let cd = match spot.lamp {
        Lamp::Red => keyed(&FORWARD_CD, across(side(-1.0))) * keyed(&VERTICAL, up),
        Lamp::Green => keyed(&FORWARD_CD, across(side(1.0))) * keyed(&VERTICAL, up),
        Lamp::White => keyed(&TAIL_CD, round.abs()) * keyed(&VERTICAL, up),
        Lamp::Strobe if !rotorcraft => keyed(&STROBE_CD, up),
        Lamp::Strobe | Lamp::Beacon => keyed(&BEACON_CD, up),
        Lamp::Burner => 0.0,
    };
    let half = |x: f32| keyed(&[(-1.0, 0.0), (1.0, 1.0)], x);
    cd * match spot.cover {
        Cover::All => 1.0,
        Cover::Top => half(el / 6.0),
        Cover::Belly => half(-el / 6.0),
        Cover::Left => half(-dir.x / 0.1 + 0.5),
        Cover::Right => half(dir.x / 0.1 + 0.5),
    }
}

/// An angle on a lamp's own side (°) with the far side past dead astern as
/// beyond its sector: −170° is 190°, −2° stays a little across the nose.
fn across(a: f32) -> f32 {
    if a < -90.0 { a + 360.0 } else { a }
}

/// The haze thins upwards by this height (m).
const HAZE_HEIGHT_M: f32 = 1_500.0;

/// The share of the light that comes through the air from `from` to `eye`
/// with `visibility_m` (5 % contrast there, Koschmieder) at the lower one's
/// height; the haze thins with the height, so a plane high up is dimmed
/// less than a lamp as far away on the ground.
pub fn transmission(from: Vec3, eye: Vec3, visibility_m: f32) -> f32 {
    let d = from.distance(eye);
    let rise = (from.y - eye.y).abs() / HAZE_HEIGHT_M;
    let mean = if rise < 1.0e-3 {
        1.0
    } else {
        (1.0 - (-rise).exp()) / rise
    };
    (-3.0 * d * mean / visibility_m.max(1.0)).exp()
}

/// The illuminance (lx) of a star of magnitude 0.
pub const MAGNITUDE_0_LX: f32 = 2.54e-6;

/// The magnitude of a light of `cd` at `dist` m with `transmission`.
pub fn magnitude(cd: f32, dist: f32, transmission: f32) -> f32 {
    let lx = cd * transmission / (dist * dist).max(1.0);
    -2.5 * (lx / MAGNITUDE_0_LX).max(1.0e-12).log10()
}

/// What the eye sees by: the faintest star and the scene's exposure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Eye {
    /// `ocw_sky::night::limiting_magnitude`.
    pub limit: f64,
    /// The camera's exposure (EV100).
    pub ev100: f32,
}

/// The exposure of a dark night (`ocw_sky::light`).
const NIGHT_EV100: f32 = ocw_sky::light::DAY_EV100 - ocw_sky::light::MAX_ADAPTATION_STOPS;

/// A light as drawn: a soft point, brightest in its middle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    /// The main colour channel in the middle (linear, before the
    /// tonemapping).
    pub value: f32,
    /// Its radius on the screen (px), where it has faded to nothing.
    pub radius_px: f32,
}

/// A point's radius (px): the same at every distance …
pub const POINT_PX: f32 = 2.0;
/// … until its luminance is this high; what is stronger gets a little glow
/// round its core, up to [`GLARE_PX`].
const GLARE_FROM: f32 = 3.0;
pub const GLARE_PX: f32 = 5.0;
const WHITE_MAX: f32 = 16.0;
const COLOUR_MAX: f32 = 2.0;
/// Fainter ones are not drawn.
const POINT_MIN: f32 = 0.004;

/// How `lamp` at magnitude `mag` shows: on the planets' scale
/// (`point_brightness`, a square root as the eye sees points), gone below
/// the faintest visible star, dimmed by a brighter scene's exposure (the
/// same square root). `flash`: a flashing lamp and the frame's share of its
/// flash; it is judged by its effective intensity and drawn at its peak.
pub fn shown(lamp: Lamp, mag: f32, eye: Eye, flash: Option<(&Blink, f32)>) -> Option<Point> {
    let mag = f64::from(mag);
    let seen = ocw_sky::night::point_visibility(mag, eye.limit);
    let exposure = 2f32.powf(-0.5 * (eye.ev100 - NIGHT_EV100).max(0.0));
    // The frame shows the light of its share of the flash; the square root
    // comes after that, so a long frame keeps a short flash in sight.
    let flashed = flash.map_or(1.0, |(b, share)| (b.peak() * share).sqrt());
    let full = (ocw_sky::night::point_brightness(mag) * seen) as f32
        * crate::night_sky::PLANET_GAIN
        * exposure
        * flashed;
    (full > POINT_MIN).then(|| Point {
        value: (full / lamp.luminance()).min(lamp.max_value()),
        radius_px: (POINT_PX * (full / GLARE_FROM).max(1.0).sqrt()).min(GLARE_PX),
    })
}

/// One light on the screen: where, how big (m) and its colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    pub at: Vec3,
    pub radius_m: f32,
    pub rgb: [f32; 3],
    /// 0: a plain point, fading evenly to its rim; 1: a small core with a
    /// faint glow round it (a strong light close by).
    pub glare: f32,
}

impl Point {
    /// [`Glow::glare`].
    pub fn glare(&self) -> f32 {
        (self.radius_px - POINT_PX) / (GLARE_PX - POINT_PX)
    }
}

/// The vertices of one light in [`glow_mesh`] (the first is its middle).
pub const GLOW_VERTICES: usize = 1 + 2 * RIM as usize;
const RIM: u32 = 8;
/// The core's edge (share of the radius).
const CORE: f32 = 0.45;

/// The points' mesh: per light a small disc facing the camera, a core and
/// a ring round it, its colour (added to the picture) fading to black at
/// the rim. Positions, colours and triangles.
pub fn glow_mesh(glows: &[Glow], facing: Quat) -> (Vec<[f32; 3]>, Vec<[f32; 4]>, Vec<u32>) {
    let n = glows.len() * GLOW_VERTICES;
    let (mut pos, mut col) = (Vec::with_capacity(n), Vec::with_capacity(n));
    let mut idx = Vec::with_capacity(glows.len() * RIM as usize * 9);
    let (right, up) = (facing * Vec3::X, facing * Vec3::Y);
    for g in glows {
        let c = pos.len() as u32;
        let shade = |k: f32| [g.rgb[0] * k, g.rgb[1] * k, g.rgb[2] * k, 1.0];
        pos.push(g.at.to_array());
        col.push(shade(1.0));
        let edge = 1.0 - CORE;
        let edge = edge + (0.08 - edge) * g.glare.clamp(0.0, 1.0);
        for (r, light) in [(CORE, edge), (1.0, 0.0)] {
            for k in 0..RIM {
                let (s, co) = (k as f32 / RIM as f32 * std::f32::consts::TAU).sin_cos();
                pos.push((g.at + (right * co + up * s) * (g.radius_m * r)).to_array());
                col.push(shade(light));
            }
        }
        for k in 0..RIM {
            let (i, j) = (c + 1 + k, c + 1 + (k + 1) % RIM);
            idx.extend_from_slice(&[c, i, j, i, i + RIM, j + RIM, i, j + RIM, j]);
        }
    }
    (pos, col, idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS: [&str; 5] = [
        "vehicles/airliner-twinjet",
        "vehicles/airliner-twinjet-split-winglet",
        "vehicles/plane-high-wing",
        "vehicles/helicopter-light",
        "vehicles/helicopter-medium-transport",
    ];
    const NIGHT: Eye = Eye {
        limit: 6.0,
        ev100: NIGHT_EV100,
    };
    const DAY: Eye = Eye {
        limit: -4.5,
        ev100: ocw_sky::light::DAY_EV100,
    };

    fn spot(lamp: Lamp) -> LampSpot {
        LampSpot {
            at: Vec3::ZERO,
            lamp,
            cover: Cover::All,
        }
    }

    /// The direction `round`° from dead ahead (right positive), `el`° up.
    fn dir(round: f32, el: f32) -> Vec3 {
        let (s, c) = round.to_radians().sin_cos();
        let (es, ec) = el.to_radians().sin_cos();
        Vec3::new(s * ec, es, -c * ec)
    }

    /// 14 CFR 25.1401 (c): 40 – 100 flashes a minute each, at most 180
    /// where beacon and strobes are seen together; the same lamps differ
    /// between two aircraft in phase.
    #[test]
    fn the_flash_rates_are_within_the_regulation() {
        for m in MODELS {
            for id in 0..500 {
                let b = blink(Lamp::Beacon, m, id).unwrap();
                let s = blink(Lamp::Strobe, m, id).unwrap();
                for r in [b.per_minute(), s.per_minute(), 60.0 / s.period_s] {
                    assert!((40.0..=100.0).contains(&r), "{m} {id}: {r}");
                }
                assert!(b.per_minute() + s.per_minute() <= 180.0);
            }
            for l in [Lamp::Red, Lamp::Green, Lamp::White] {
                assert_eq!(blink(l, m, 1), None, "steady");
            }
        }
        let p = |id| blink(Lamp::Strobe, MODELS[0], id).unwrap().phase_s;
        assert!((p(1) - p(2)).abs() > 0.01 || (p(1) - p(3)).abs() > 0.01);
        assert_ne!(double_strobe(MODELS[0]), double_strobe(MODELS[1]));
    }

    /// Regression (a phone at 20 – 30 fps, 2026-12-23): a 48 ms flash fell
    /// between two frames. Every flash is in at least one frame at any
    /// frame rate, with its whole light, and between flashes it is dark.
    #[test]
    fn no_flash_is_lost_at_any_frame_rate() {
        for lamp in [Lamp::Beacon, Lamp::Strobe] {
            for (m, id) in MODELS.into_iter().zip(11u64..) {
                let b = blink(lamp, m, id).unwrap();
                for fps in [7.0, 20.0, 25.0, 30.0, 60.0, 144.0] {
                    let dt = 1.0 / fps;
                    let frames = (60.0 * fps) as usize;
                    let share: Vec<f32> = (1..=frames)
                        .map(|i| b.share(100.0 + i as f64 * dt, dt))
                        .collect();
                    let light: f64 = share.iter().map(|s| f64::from(*s) * dt).sum();
                    let want = b.per_minute() * b.on_s;
                    assert!((light - want).abs() < 2.0 * b.on_s, "{light} for {want}");
                    // The flashes counted: runs of lit frames.
                    let runs = share.windows(2).filter(|w| w[0] == 0.0 && w[1] > 0.0);
                    let flashes = runs.count() as f64;
                    if fps >= 20.0 {
                        assert!((flashes - b.per_minute()).abs() <= 2.0, "{fps}: {flashes}");
                    }
                    let lit = share.iter().filter(|s| **s > 0.0).count() as f64;
                    if fps >= 20.0 {
                        assert!(lit / (frames as f64) < 0.35, "never as if steady");
                    }
                }
            }
        }
        // A standing clock: on or off, no division by nothing.
        let b = blink(Lamp::Beacon, MODELS[0], 3).unwrap();
        assert!([0.0, 1.0].contains(&(b.share(12.3, 0.0).round())));
    }

    /// Red from the left and ahead, green from the right and ahead, white
    /// from behind, with the least intensities of 25.1391 and 25.1393.
    #[test]
    fn each_position_light_is_seen_in_its_sector() {
        let cd = |l, round, el| intensity_cd(&spot(l), false, dir(round, el));
        for (l, own) in [(Lamp::Red, -1.0), (Lamp::Green, 1.0)] {
            for (a, least) in [(1.0, 40.0), (9.9, 40.0), (19.0, 30.0), (60.0, 5.0)] {
                assert!(cd(l, own * a, 0.0) >= least, "{l:?} at {a}");
            }
            assert!(cd(l, own * 109.0, 0.0) >= 5.0 - 1.0e-3);
            for a in [-5.0, -45.0, -90.0, -130.0, 120.0, 180.0] {
                assert_eq!(cd(l, own * a, 0.0), 0.0, "{l:?} at {a}");
            }
            // From well below: 5 %.
            assert!((cd(l, own * 5.0, -60.0) - 2.0).abs() < 0.01);
        }
        for a in [111.0, 150.0, 180.0, -111.0, -150.0] {
            assert!(cd(Lamp::White, a, 0.0) >= 20.0 - 1.0e-3);
        }
        for a in [0.0, 60.0, -100.0] {
            assert_eq!(cd(Lamp::White, a, 0.0), 0.0);
        }
    }

    /// The anti-collision lights of 25.1401 (f) and 27.1401 (f): seen all
    /// round, a pair of beacons or strobes together as much as one.
    #[test]
    fn the_anti_collision_lights_are_seen_all_round() {
        for round in (-180..180).step_by(10) {
            let d = |el| dir(round as f32, el);
            for (el, least) in [(4.0, 400.0), (-9.0, 240.0), (15.0, 80.0), (-25.0, 40.0)] {
                let of = |cover| {
                    let s = LampSpot {
                        cover,
                        ..spot(Lamp::Strobe)
                    };
                    intensity_cd(&s, false, d(el))
                };
                let both = of(Cover::Left) + of(Cover::Right);
                assert!(both >= least, "{round} {el}: {both}");
                assert!(both <= 1000.0);
            }
            for (el, least) in [(0.0, 150.0), (-9.0, 90.0), (25.0, 15.0)] {
                let of = |cover| {
                    let s = LampSpot {
                        cover,
                        ..spot(Lamp::Beacon)
                    };
                    intensity_cd(&s, true, d(el))
                };
                let both = of(Cover::Top) + of(Cover::Belly);
                assert!((both - of(Cover::All)).abs() < 0.01 && both >= least);
            }
        }
    }

    /// 40 cd at 10 km is a star of magnitude 2, a strobe ten times that.
    #[test]
    fn magnitudes_match_the_stars() {
        assert!((magnitude(40.0, 10_000.0, 1.0) - 2.0).abs() < 0.05);
        assert!((magnitude(400.0, 10_000.0, 1.0) + 0.5).abs() < 0.05);
    }

    /// The light of `lamp` seen from `d` (in the aircraft's frame) `km` away.
    fn seen(lamp: Lamp, d: Vec3, km: f32, eye: Eye) -> Option<Point> {
        let mag = magnitude(intensity_cd(&spot(lamp), false, d), km * 1000.0, 1.0);
        let b = blink(lamp, MODELS[1], 1);
        shown(lamp, mag, eye, b.as_ref().map(|b| (b, 1.0)))
    }

    /// Civil twilight, the sun 4° down.
    fn dusk() -> Eye {
        Eye {
            limit: ocw_sky::night::limiting_magnitude(-4.0, -10.0, 0.0, 0.0),
            ev100: NIGHT_EV100 + 4.0,
        }
    }

    /// The brightness by distance (500 m, 3 km, 10 km), so that it does not
    /// drift: at night the steady red is full colour close by, a clear
    /// point at 3 km and a faint one at 10 km, from 45° to its side (5 cd)
    /// as from ahead (40 cd); the strobe is the brightest at each; at dusk
    /// the steady light is gone at 3 km and the strobe still there.
    #[test]
    fn the_brightness_by_distance() {
        let side = dir(-45.0, 0.0);
        let red = |d, km, eye| seen(Lamp::Red, d, km, eye).map_or(0.0, |p| p.value);
        let within = |v: f32, lo: f32, hi: f32| assert!((lo..=hi).contains(&v), "{v}: {lo} {hi}");
        within(red(side, 0.5, NIGHT), 1.5, COLOUR_MAX);
        within(red(side, 3.0, NIGHT), 0.4, 0.8);
        within(red(side, 10.0, NIGHT), 0.08, 0.25);
        within(red(Vec3::NEG_Z, 3.0, NIGHT), 1.4, COLOUR_MAX);
        within(red(Vec3::NEG_Z, 10.0, NIGHT), 0.4, 0.8);
        within(red(side, 0.5, dusk()), 0.5, 1.5);
        assert_eq!(red(side, 3.0, dusk()), 0.0);
        assert_eq!(red(side, 10.0, dusk()), 0.0);
        for (km, lo, hi) in [(0.5, 10.0, WHITE_MAX), (3.0, 2.0, 4.0), (10.0, 0.6, 1.2)] {
            let s = seen(Lamp::Strobe, side, km, NIGHT).unwrap();
            within(s.value, lo, hi);
            // The eye's measure is the luminance, not the channel.
            let r = red(side, km, NIGHT) * Lamp::Red.luminance();
            assert!(s.value * Lamp::Strobe.luminance() > 5.0 * r, "{km} km");
        }
        let d = seen(Lamp::Strobe, side, 3.0, dusk()).unwrap();
        within(d.value, 0.3, 1.5);
    }

    /// The same magnitude looks the same in every colour (as luminance).
    #[test]
    fn a_red_and_a_white_light_of_one_magnitude_are_as_bright() {
        let lum = |l: Lamp| shown(l, 2.0, NIGHT, None).unwrap().value * l.luminance();
        for l in [Lamp::Red, Lamp::Green, Lamp::Beacon] {
            assert!((lum(l) / lum(Lamp::White) - 1.0).abs() < 1.0e-3, "{l:?}");
        }
    }

    /// The camera of the pictures (scripts/air-lights-scenes.toml): 350 m to
    /// the left, 335 m ahead, 120 m below is 46° off the nose on the left –
    /// the red light only; the green covers the right, the white the rear
    /// 140°. From the right only the green, from behind only the white.
    #[test]
    fn one_position_light_is_seen_from_each_side() {
        let from = |right: f32, up: f32, ahead: f32| {
            [Lamp::Red, Lamp::Green, Lamp::White]
                .map(|l| intensity_cd(&spot(l), false, Vec3::new(right, up, -ahead)) > 0.0)
        };
        assert_eq!(from(-350.0, -120.0, 335.0), [true, false, false]);
        assert_eq!(from(-2100.0, -550.0, 2070.0), [true, false, false]);
        assert_eq!(from(1400.0, -560.0, 300.0), [false, true, false]);
        assert_eq!(from(100.0, -50.0, -900.0), [false, false, true]);
    }

    /// The point keeps its size and gets fainter with the distance; only a
    /// strong one close by has a glow.
    #[test]
    fn far_lights_are_fainter_not_smaller() {
        let point =
            |cd, km: f32| shown(Lamp::Red, magnitude(cd, km * 1000.0, 1.0), NIGHT, None).unwrap();
        let (a, b, c) = (point(40.0, 1.0), point(40.0, 3.0), point(40.0, 10.0));
        assert!(a.value >= b.value && b.value > c.value);
        assert_eq!((b.radius_px, c.radius_px), (POINT_PX, POINT_PX));
        assert_eq!(c.glare(), 0.0);
        let b = blink(Lamp::Strobe, MODELS[1], 1).unwrap();
        let strobe = |km: f32, share| {
            let m = magnitude(400.0, km * 1000.0, 1.0);
            shown(Lamp::Strobe, m, NIGHT, Some((&b, share)))
        };
        let s = strobe(10.0, 1.0).unwrap();
        assert_eq!(s.radius_px, POINT_PX, "no blob at 10 km");
        // A flash that fills a quarter of a long frame: a quarter of the
        // light, on the eye's square-root scale half as bright.
        let h = strobe(10.0, 0.25).unwrap();
        assert!((h.value - 0.5 * s.value).abs() < 1.0e-4);
        assert_eq!(strobe(0.1, 0.0), None);
        // Close by: pure white with a glow, never more than GLARE_PX.
        let near = strobe(0.03, 1.0).unwrap();
        assert_eq!((near.radius_px, near.glare()), (GLARE_PX, 1.0));
        assert!((near.value - WHITE_MAX).abs() < 0.2);
    }

    #[test]
    fn haze_dims_and_height_clears_it() {
        let eye = Vec3::ZERO;
        let low = Vec3::new(5_000.0, 0.0, 0.0);
        let high = Vec3::new(3_000.0, 4_000.0, 0.0);
        assert!((transmission(low, eye, 5_000.0) - (-3.0f32).exp()).abs() < 1.0e-3);
        assert!(transmission(low, eye, 5_000.0) < transmission(low, eye, 20_000.0));
        assert!(transmission(high, eye, 5_000.0) > 2.0 * transmission(low, eye, 5_000.0));
        assert!(transmission(low, eye, 150_000.0) > 0.85);
        assert!(transmission(low, eye, 200.0) < 1.0e-6, "hidden by fog");
    }

    /// By day only the flashes show, and only near by.
    #[test]
    fn by_day_only_near_flashes_show() {
        let b = blink(Lamp::Strobe, MODELS[1], 1).unwrap();
        let strobe = |m: f32| {
            let mag = magnitude(400.0, m, 1.0);
            shown(Lamp::Strobe, mag, DAY, Some((&b, 1.0)))
        };
        assert!(strobe(400.0).unwrap().value > 0.5);
        assert_eq!(strobe(3_000.0), None);
        for (cd, m) in [(40.0, 1_000.0), (5.0, 300.0)] {
            assert_eq!(shown(Lamp::Red, magnitude(cd, m, 1.0), DAY, None), None);
        }
    }

    #[test]
    fn the_points_face_the_camera_and_fade_to_the_rim() {
        let g = Glow {
            at: Vec3::new(1.0, 2.0, 3.0),
            radius_m: 0.5,
            rgb: [0.4, 0.2, 0.1],
            glare: 0.0,
        };
        let strong = Glow { glare: 1.0, ..g };
        let (pos, col, idx) = glow_mesh(&[g, strong], Quat::from_rotation_y(0.7));
        assert_eq!((pos.len(), col.len(), idx.len()), (34, 34, 144));
        assert_eq!(col[0], [0.4, 0.2, 0.1, 1.0]);
        assert!(col[9..17].iter().all(|c| c[..3] == [0.0; 3]));
        // A plain point fades evenly, a strong one has a bright core only.
        assert!((col[1][0] - 0.4 * 0.55).abs() < 1.0e-6);
        assert!((col[18][0] - 0.4 * 0.08).abs() < 1.0e-6);
        let back = Quat::from_rotation_y(0.7) * Vec3::Z;
        for (i, p) in pos.iter().enumerate().take(17).skip(1) {
            let d = Vec3::from(*p) - g.at;
            let r = if i < 9 { 0.5 * CORE } else { 0.5 };
            assert!((d.length() - r).abs() < 1.0e-5 && d.dot(back).abs() < 1.0e-5);
        }
        for t in idx.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| Vec3::from(pos[i as usize]));
            assert!((b - a).cross(c - a).dot(back) > 0.0, "faces the camera");
        }
    }
}
