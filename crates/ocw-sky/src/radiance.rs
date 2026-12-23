//! How bright and what colour the clear sky is in every direction (spec 14
//! Phase 9, 9B *The sky without compute shaders*; realism plan L1): the sky of a
//! renderer that cannot run a full atmosphere (WebGL 2, phones, a headset's
//! browser, `display.sky simple`), and the sky's light for whatever else
//! needs it (the hemisphere light, the environment map, the light grid).
//!
//! **The air** is Bevy's earth atmosphere (air molecules, ozone and very
//! little dust: Hillaire 2020; ozone's red is our own), so this sky looks like the one the desktop
//! draws; a hazier weather adds dust that scatters forwards ([`aerosol`]).
//! For each direction the light is followed through the air once
//! ([`STEPS`] steps); light scattered more than once comes from a small
//! table of its own ([`Multi`]), as in Hillaire's paper. The curved earth's
//! shadow is in it: the dark band rising opposite the set sun and the red
//! one along the horizon come by themselves.
//!
//! **Shape here, brightness in [`level`].** A [`SkyTable`] is scaled so that
//! level ground gets the same light from it as from an even sky of
//! luminance 1. How bright the sky is follows the light model's skylight
//! ([`crate::light::sky_diffuse`]: measured twilight, where the scattering
//! model alone stays several times too bright), smoothly with the sun:
//!
//! `luminance = lux of the sun above the air × level(sun) × radiance(…)`
//!
//! **In small pieces.** [`SkyBuild`] makes a table row by row, so a browser
//! without threads spreads it over frames.

use std::sync::{Arc, OnceLock};

use crate::light::sky_diffuse;

/// The table's columns: from the sun's bearing (0) to the opposite one, one
/// half of the sky (the other mirrors it), closer together near the sun.
pub const COLUMNS: usize = 64;
/// The table's rows: from the horizon (0) to the zenith, closer together
/// near the horizon.
pub const ROWS: usize = 32;

/// The sun's elevation (°) between two tables.
pub const SUN_STEP_DEG: f64 = 0.25;
/// Below this the sky is black: the table stays the same.
pub const NIGHT_DEG: f64 = -18.0;

/// Steps along a view ray.
const STEPS: usize = 20;
/// The earth's radius and the air's height (km).
const EARTH: f64 = 6360.0;
const AIR: f64 = 100.0;
/// The eye's height (km).
const EYE: f64 = 0.5;
/// Scattering and absorption (1/km, red, green, blue) at the ground.
const RAYLEIGH: [f32; 3] = [5.802e-3, 13.558e-3, 33.1e-3];
/// Red as the eye's (and sRGB's) red sees it, near 610 nm, where ozone takes as
/// much as from green. Bevy has the value at 680 nm, a third of it: hardly
/// a difference by day, but it turns the whole sky purple after sunset.
const OZONE: [f32; 3] = [1.900e-3, 1.881e-3, 0.085e-3];
/// The dust of Bevy's earth atmosphere: it scatters little and absorbs …
const DUST_SCATTER: f32 = 0.444e-3;
const DUST_ABSORB: f32 = 3.996e-3;
/// … and what a hazier air adds only scatters.
const HAZE_SCATTER: f32 = 3.996e-3;
/// How much the dust scatters forwards (Cornette – Shanks).
const FORWARD: f32 = 0.8;
/// The ground's share of light thrown back.
const GROUND: f32 = 0.3;
/// The sun's apparent diameter (rad): its light goes over this width at the
/// earth's edge.
const SUN_WIDTH: f32 = 0.0093;

/// The mean luminance of the clear sky with the sun 60° high, per lux above
/// the air (the model's own, cosine-weighted).
const MEAN_60: f64 = 0.019_74;

fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

/// The mean luminance of the clear sky at a sun elevation (°), per lux of
/// the sun above the air ([`crate::Light::sun_lux_space`]). Sunlight only:
/// without the starlight the light model keeps below −15°.
pub fn level(sun_el_deg: f64) -> f32 {
    let sky = if sun_el_deg < 0.0 {
        sky_diffuse(0.0) * 10f64.powf(sun_el_deg / 2.4)
    } else {
        sky_diffuse(sun_el_deg)
    };
    (MEAN_60 * sky) as f32
}

/// The clear sky's mean colour by the sun's elevation (°), as level ground
/// sees it, luminance 1: [`SkyTable::mean`] of the clean air.
const MEAN: [(f64, [f32; 3]); 11] = [
    (-10.0, [0.468, 0.920, 3.362]),
    (-6.0, [0.754, 0.928, 2.438]),
    (-3.0, [0.990, 0.934, 1.682]),
    (-1.0, [0.955, 0.970, 1.430]),
    (0.0, [0.864, 0.999, 1.407]),
    (2.0, [0.704, 1.037, 1.510]),
    (6.0, [0.578, 1.047, 1.778]),
    (11.0, [0.526, 1.043, 1.972]),
    (20.0, [0.494, 1.037, 2.128]),
    (34.0, [0.478, 1.032, 2.216]),
    (90.0, [0.466, 1.029, 2.283]),
];

/// The sky's mean colour (linear, luminance 1) over the upper half as level
/// ground sees it, for a sun elevation (°) under `clouds` (0 clear … 1 a
/// closed, white cover). Needs no table.
pub fn mean_colour(sun_el_deg: f64, clouds: f32) -> [f32; 3] {
    let i = MEAN
        .partition_point(|k| k.0 <= sun_el_deg)
        .clamp(1, MEAN.len() - 1);
    let ((x0, a), (x1, b)) = (MEAN[i - 1], MEAN[i]);
    let t = ((sun_el_deg - x0) / (x1 - x0)).clamp(0.0, 1.0) as f32;
    let k = clouds.clamp(0.0, 1.0);
    std::array::from_fn(|c| {
        let clear = a[c] + (b[c] - a[c]) * t;
        clear + (1.0 - clear) * k
    })
}

/// How much dust is in the air for the weather's visibility (m): 1 the
/// clean air of a clear day (150 km), up to 10.
pub fn aerosol(visibility_m: f32) -> f32 {
    (150_000.0 / visibility_m.max(1.0))
        .powf(1.2)
        .clamp(1.0, 10.0)
}

/// What a table is made for: the sun's elevation and the dust, in steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct SkyKey {
    /// In [`SUN_STEP_DEG`].
    pub sun: i32,
    /// Quarter octaves of [`aerosol`].
    pub dust: i32,
}

impl SkyKey {
    pub fn new(sun_el_deg: f64, visibility_m: f32) -> Self {
        Self {
            sun: (sun_el_deg.clamp(NIGHT_DEG, 90.0) / SUN_STEP_DEG).round() as i32,
            dust: (aerosol(visibility_m).log2() * 4.0).round() as i32,
        }
    }

    pub fn sun_el_deg(self) -> f64 {
        f64::from(self.sun) * SUN_STEP_DEG
    }

    fn air(self) -> f32 {
        (self.dust as f32 / 4.0).exp2()
    }
}

// --- the air ----------------------------------------------------------------

/// Molecules, dust and ozone at height `h` (km), 1 = the ground's (ozone:
/// its layer's).
fn density(h: f64) -> [f32; 3] {
    [
        (-h / 8.0).exp() as f32,
        (-h / 1.2).exp() as f32,
        (1.0 - (h - 25.0).abs() / 15.0).max(0.0) as f32,
    ]
}

/// What the air does with light, per channel (1/km).
struct Medium {
    dust_scatter: f32,
}

impl Medium {
    fn new(air: f32) -> Self {
        Self {
            dust_scatter: DUST_SCATTER + HAZE_SCATTER * (air - 1.0),
        }
    }

    fn scatter(&self, d: [f32; 3]) -> ([f32; 3], f32) {
        (RAYLEIGH.map(|r| r * d[0]), self.dust_scatter * d[1])
    }

    /// The light's loss: per channel, for densities (1/km) or densities
    /// summed along a way (optical depth).
    fn loss(&self, d: [f32; 3]) -> [f32; 3] {
        let dust = (self.dust_scatter + DUST_ABSORB) * d[1];
        std::array::from_fn(|i| RAYLEIGH[i] * d[0] + dust + OZONE[i] * d[2])
    }
}

/// Where a height lies between the tables' heights (closer together near
/// the ground), for a table of `n`.
fn height_at(h: f64, n: usize) -> (usize, f32) {
    let x = (h / AIR).clamp(0.0, 1.0).sqrt() * (n - 1) as f64;
    let i = (x as usize).min(n - 2);
    (i, (x - i as f64) as f32)
}

fn height_of(i: usize, n: usize) -> f64 {
    AIR * (i as f64 / (n - 1) as f64).powi(2)
}

/// The sine of the earth's edge below the level at height `h` (≤ 0).
fn edge(h: f64) -> f64 {
    let s = EARTH / (EARTH + h);
    -(1.0 - s * s).max(0.0).sqrt()
}

const DEPTH_H: usize = 32;
const DEPTH_MU: usize = 64;

/// The air between a point and space towards the sun: the densities summed
/// up along the way, by the point's height and the sun's height there. The
/// same for every sun and every weather, made once.
fn depths() -> &'static [[[f32; 3]; DEPTH_MU]; DEPTH_H] {
    static T: OnceLock<Box<[[[f32; 3]; DEPTH_MU]; DEPTH_H]>> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Box::new([[[0.0; 3]; DEPTH_MU]; DEPTH_H]);
        for (i, row) in t.iter_mut().enumerate() {
            let h = height_of(i, DEPTH_H);
            let (r, e) = (EARTH + h, edge(h));
            for (j, out) in row.iter_mut().enumerate() {
                let x = j as f64 / (DEPTH_MU - 1) as f64;
                let mu = e + (1.0 - e) * x * x;
                let b = r * mu;
                let top = EARTH + AIR;
                let len = -b + (b * b - r * r + top * top).max(0.0).sqrt();
                let mut sum = [0.0f64; 3];
                const N: usize = 40;
                for k in 0..N {
                    let u = (k as f64 + 0.5) / N as f64;
                    let (s, ds) = (len * u * u, len * 2.0 * u / N as f64);
                    let rs = (r * r + s * s + 2.0 * r * mu * s).sqrt();
                    let d = density((rs - EARTH).max(0.0));
                    for c in 0..3 {
                        sum[c] += f64::from(d[c]) * ds;
                    }
                }
                *out = sum.map(|v| v as f32);
            }
        }
        t
    })
}

/// The share of the sun's light that gets through the air of one dust, by
/// the places of [`depths`].
type Sunlight = [[[f32; 3]; DEPTH_MU]; DEPTH_H];

fn sunlight(medium: &Medium) -> Box<Sunlight> {
    let mut t = Box::new([[[0.0; 3]; DEPTH_MU]; DEPTH_H]);
    for (row, depths) in t.iter_mut().zip(depths()) {
        for (out, d) in row.iter_mut().zip(depths) {
            *out = medium.loss(*d).map(|v| (-v).exp());
        }
    }
    t
}

/// A height, prepared for asking [`Sunlight`] with many sun heights.
#[derive(Clone, Copy)]
struct Height {
    row: usize,
    t: f32,
    edge: f32,
}

impl Height {
    fn new(h: f64) -> Self {
        let (row, t) = height_at(h, DEPTH_H);
        Self {
            row,
            t,
            edge: edge(h) as f32,
        }
    }

    /// The share of the sun's light that arrives, the sun's height there
    /// having the sine `mu`; `None` in the earth's shadow.
    fn sunlight(&self, t: &Sunlight, mu: f32) -> Option<[f32; 3]> {
        let seen = ((mu - self.edge) / SUN_WIDTH + 0.5).clamp(0.0, 1.0);
        if seen <= 0.0 {
            return None;
        }
        let x = ((mu - self.edge) / (1.0 - self.edge))
            .clamp(0.0, 1.0)
            .sqrt();
        let x = x * (DEPTH_MU - 1) as f32;
        let j = (x as usize).min(DEPTH_MU - 2);
        let u = x - j as f32;
        let (a, b) = (&t[self.row], &t[self.row + 1]);
        Some(std::array::from_fn(|c| {
            let lo = a[j][c] + (a[j + 1][c] - a[j][c]) * u;
            let hi = b[j][c] + (b[j + 1][c] - b[j][c]) * u;
            (lo + (hi - lo) * self.t) * seen
        }))
    }
}

// --- light scattered more than once -----------------------------------------

const MULTI_H: usize = 10;
const MULTI_MU: usize = 16;
/// The lowest sun in the table, on [`multi_x`]'s scale (−18°).
const MULTI_LOW: f32 = -0.556;

/// The light scattered twice and more at a point, by its height and the
/// sun's height there, per lux above the air (the infinite series of
/// Hillaire 2020), and the sun's own light there. They depend on the dust
/// only.
#[derive(Debug, Clone, PartialEq)]
pub struct Multi {
    dust: i32,
    at: Vec<[[f32; 3]; MULTI_MU]>,
    sunlight: Box<Sunlight>,
}

/// The sun's height on the table's scale: close together at the horizon.
fn multi_x(mu: f32) -> f32 {
    mu.abs().sqrt().copysign(mu)
}

impl Multi {
    /// The next height's row.
    fn work(&mut self, medium: &Medium) {
        const DIRS: usize = 24;
        const N: usize = 10;
        let h = height_of(self.at.len(), MULTI_H);
        let r = EARTH + h;
        let golden = std::f64::consts::PI * (1.0 + 5f64.sqrt());
        // Per direction and step: where, how much gets back, what scatters.
        struct Step {
            along: [f64; 3],
            height: Height,
            back: [f32; 3],
        }
        let mut steps = Vec::with_capacity(DIRS * (N + 1));
        let mut again = [0.0f32; 3];
        for k in 0..DIRS {
            let z = 1.0 - (2 * k + 1) as f64 / DIRS as f64;
            let s = (1.0 - z * z).sqrt();
            let phi = golden * (k as f64 + 0.5);
            let d = [s * phi.cos(), z, s * phi.sin()];
            let b = r * z;
            let to = |radius: f64| b * b - r * r + radius * radius;
            let ground = z < 0.0 && to(EARTH) > 0.0;
            let len = if ground {
                -b - to(EARTH).sqrt()
            } else {
                -b + to(EARTH + AIR).max(0.0).sqrt()
            };
            let at = |t: f64| {
                let p = [t * d[0], r + t * d[1], t * d[2]];
                let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
                (p.map(|c| c / l), (l - EARTH).max(0.0))
            };
            let mut depth = [0.0f32; 3];
            for n in 0..N {
                let u = (n as f64 + 0.5) / N as f64;
                let (t, dt) = (len * u * u, (len * 2.0 * u / N as f64) as f32);
                let (along, height) = at(t);
                let q = density(height);
                let loss = medium.loss(q);
                let (air, dust) = medium.scatter(q);
                let back = std::array::from_fn(|c| {
                    (-(depth[c] + loss[c] * dt * 0.5)).exp() * (air[c] + dust) * dt
                });
                for c in 0..3 {
                    depth[c] += loss[c] * dt;
                    again[c] += back[c] / DIRS as f32;
                }
                steps.push(Step {
                    along,
                    height: Height::new(height),
                    back: back.map(|v: f32| v / (4.0 * std::f32::consts::PI)),
                });
            }
            if ground {
                let (along, _) = at(len);
                steps.push(Step {
                    along,
                    height: Height::new(0.0),
                    back: depth.map(|v| -(-v).exp() * GROUND / std::f32::consts::PI),
                });
            }
        }
        let mut row = [[0.0; 3]; MULTI_MU];
        for (j, out) in row.iter_mut().enumerate() {
            let x = MULTI_LOW + (1.0 - MULTI_LOW) * j as f32 / (MULTI_MU - 1) as f32;
            let mu = f64::from(x * x.abs());
            let sun = [(1.0 - mu * mu).max(0.0).sqrt(), mu];
            let mut sum = [0.0f32; 3];
            for s in &steps {
                let m = (s.along[0] * sun[0] + s.along[1] * sun[1]) as f32;
                let Some(light) = s.height.sunlight(&self.sunlight, m) else {
                    continue;
                };
                // The ground (marked by its sign) is lit by the sun's height.
                let k = if s.back[0] < 0.0 { -m.max(0.0) } else { 1.0 };
                for c in 0..3 {
                    sum[c] += light[c] * s.back[c] * k;
                }
            }
            *out = std::array::from_fn(|c| sum[c] / DIRS as f32 / (1.0 - again[c]).max(0.05));
        }
        self.at.push(row);
    }

    fn sample(&self, (i, t): (usize, f32), mu: f32) -> [f32; 3] {
        let x = (multi_x(mu) - MULTI_LOW) / (1.0 - MULTI_LOW) * (MULTI_MU - 1) as f32;
        let x = x.clamp(0.0, (MULTI_MU - 1) as f32);
        let j = (x as usize).min(MULTI_MU - 2);
        let u = x - j as f32;
        let (a, b) = (&self.at[i], &self.at[i + 1]);
        std::array::from_fn(|c| {
            let lo = a[j][c] + (a[j + 1][c] - a[j][c]) * u;
            let hi = b[j][c] + (b[j + 1][c] - b[j][c]) * u;
            lo + (hi - lo) * t
        })
    }
}

// --- the table ---------------------------------------------------------------

/// The elevation (rad) of a place `v` (0 the horizon … 1 the zenith) in the
/// table, and back.
fn elevation(v: f32) -> f32 {
    v * v * std::f32::consts::FRAC_PI_2
}

/// Where a direction lies in the table (0 … 1 both ways, the first and the
/// last texel's middle): `from_sun` (rad) the bearing from the sun's,
/// `el` (rad) the elevation. Below the horizon: the horizon.
/// `sky_dome.wesl` does the same.
pub fn place(from_sun: f32, el: f32) -> (f32, f32) {
    (
        (from_sun.abs() / std::f32::consts::PI).min(1.0).sqrt(),
        (el / std::f32::consts::FRAC_PI_2).clamp(0.0, 1.0).sqrt(),
    )
}

/// The clear sky for one [`SkyKey`].
#[derive(Debug, Clone, PartialEq)]
pub struct SkyTable {
    pub key: SkyKey,
    /// [`ROWS`] rows of [`COLUMNS`] (linear colours), from the horizon up.
    pub texels: Vec<[f32; 3]>,
    /// The mean over the upper half as level ground sees it (luminance 1).
    pub mean: [f32; 3],
    multi: Arc<Multi>,
}

impl SkyTable {
    /// The whole table at once (some milliseconds).
    pub fn new(key: SkyKey) -> Self {
        SkyBuild::new(key, None).finish()
    }

    /// The clear sky's light from the bearing `from_sun` (rad, from the
    /// sun's) at the elevation `el` (rad): linear, the mean over the upper
    /// half has luminance 1 (times [`level`] and the sun's lux: its
    /// luminance). The horizon's below it.
    pub fn clear(&self, from_sun: f32, el: f32) -> [f32; 3] {
        let (u, v) = place(from_sun, el);
        let (x, y) = (u * (COLUMNS - 1) as f32, v * (ROWS - 1) as f32);
        let (i, j) = ((x as usize).min(COLUMNS - 2), (y as usize).min(ROWS - 2));
        let (s, t) = (x - i as f32, y - j as f32);
        let at = |i: usize, j: usize| self.texels[j * COLUMNS + i];
        let (a, b, c, d) = (at(i, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1));
        std::array::from_fn(|k| {
            let lo = a[k] + (b[k] - a[k]) * s;
            let hi = c[k] + (d[k] - c[k]) * s;
            lo + (hi - lo) * t
        })
    }

    /// The sky's light from `towards` with the sun at `sun` (unit vectors,
    /// y up), under `clouds` (0 clear … 1 a closed white cover: the CIE's
    /// overcast sky, three times as bright overhead as at the horizon).
    /// Scaled as [`Self::clear`].
    pub fn radiance(&self, towards: [f32; 3], sun: [f32; 3], clouds: f32) -> [f32; 3] {
        let (dl, sl) = (towards[0].hypot(towards[2]), sun[0].hypot(sun[2]));
        let from_sun = if dl * sl < 1e-9 {
            0.0
        } else {
            ((towards[0] * sun[0] + towards[2] * sun[2]) / (dl * sl))
                .clamp(-1.0, 1.0)
                .acos()
        };
        let up = towards[1].clamp(-1.0, 1.0);
        let clear = self.clear(from_sun, up.asin());
        let grey = (1.0 + 2.0 * up.max(0.0)) * (3.0 / 7.0);
        let k = clouds.clamp(0.0, 1.0);
        clear.map(|c| c + (grey - c) * k)
    }
}

/// A [`SkyTable`] being made.
#[derive(Debug, Clone)]
pub struct SkyBuild {
    key: SkyKey,
    multi: Arc<Multi>,
    texels: Vec<[f32; 3]>,
}

impl SkyBuild {
    /// `before`: a table made earlier, whose scattered light is taken over
    /// when the air is the same.
    pub fn new(key: SkyKey, before: Option<&SkyTable>) -> Self {
        let multi = before
            .filter(|t| t.key.dust == key.dust)
            .map(|t| t.multi.clone())
            .unwrap_or_else(|| {
                Arc::new(Multi {
                    sunlight: sunlight(&Medium::new(key.air())),
                    dust: key.dust,
                    at: Vec::with_capacity(MULTI_H),
                })
            });
        Self {
            key,
            multi,
            texels: Vec::with_capacity(COLUMNS * ROWS),
        }
    }

    pub fn key(&self) -> SkyKey {
        self.key
    }

    pub fn done(&self) -> bool {
        self.texels.len() == COLUMNS * ROWS
    }

    /// Does `pieces` pieces of the work (a row of the table, or of the
    /// scattered light: about 0.1 ms each on a desktop); whether it is done.
    pub fn work(&mut self, pieces: usize) -> bool {
        let medium = Medium::new(self.key.air());
        for _ in 0..pieces {
            if self.done() {
                break;
            }
            if self.multi.at.len() < MULTI_H {
                Arc::make_mut(&mut self.multi).work(&medium);
            } else {
                self.row(&medium);
            }
        }
        self.done()
    }

    fn row(&mut self, medium: &Medium) {
        let el = f64::from(elevation(
            (self.texels.len() / COLUMNS) as f32 / (ROWS - 1) as f32,
        ));
        let sun = self.key.sun_el_deg().to_radians();
        let (sin_sun, cos_sun) = sun.sin_cos();
        let (sin_el, cos_el) = el.sin_cos();
        let r = EARTH + EYE;
        let b = r * sin_el;
        let top = EARTH + AIR;
        let len = -b + (b * b - r * r + top * top).sqrt();
        // The way is the same all round: only the sun's place differs.
        struct Step {
            /// The sine of the sun's height there: `up + across × cos` of
            /// the bearing from the sun.
            up: f32,
            across: f32,
            height: Height,
            multi: (usize, f32),
            air: [f32; 3],
            dust: [f32; 3],
        }
        let mut depth = [0.0f32; 3];
        let steps: [Step; STEPS] = std::array::from_fn(|n| {
            let u = (n as f64 + 0.5) / STEPS as f64;
            let (t, dt) = (len * u * u, (len * 2.0 * u / STEPS as f64) as f32);
            let (x, y) = (t * cos_el, r + t * sin_el);
            let l = (x * x + y * y).sqrt();
            let h = (l - EARTH).max(0.0);
            let q = density(h);
            let loss = medium.loss(q);
            let (air, dust) = medium.scatter(q);
            let back: [f32; 3] =
                std::array::from_fn(|c| (-(depth[c] + loss[c] * dt * 0.5)).exp() * dt);
            for c in 0..3 {
                depth[c] += loss[c] * dt;
            }
            Step {
                up: (y / l * sin_sun) as f32,
                across: (x / l * cos_sun) as f32,
                height: Height::new(h),
                multi: height_at(h, MULTI_H),
                air: std::array::from_fn(|c| back[c] * air[c]),
                dust: back.map(|v| v * dust),
            }
        });
        for i in 0..COLUMNS {
            let u = i as f32 / (COLUMNS - 1) as f32;
            let cos_az = (u * u * std::f32::consts::PI).cos();
            let c = (cos_el * cos_sun) as f32 * cos_az + (sin_el * sin_sun) as f32;
            let pi = std::f32::consts::PI;
            let by_air = 3.0 / (16.0 * pi) * (1.0 + c * c);
            let g = FORWARD;
            let by_dust = 3.0 / (8.0 * pi) * (1.0 - g * g) * (1.0 + c * c)
                / ((2.0 + g * g) * (1.0 + g * g - 2.0 * g * c).powf(1.5));
            let mut sum = [0.0f32; 3];
            for s in &steps {
                let mu = s.up + s.across * cos_az;
                let more = self.multi.sample(s.multi, mu);
                let light = s
                    .height
                    .sunlight(&self.multi.sunlight, mu)
                    .unwrap_or([0.0; 3]);
                for k in 0..3 {
                    sum[k] += light[k] * (s.air[k] * by_air + s.dust[k] * by_dust)
                        + more[k] * (s.air[k] + s.dust[k]);
                }
            }
            self.texels.push(sum);
        }
    }

    /// The table (the rest of the work done at once).
    pub fn finish(mut self) -> SkyTable {
        while !self.work(ROWS + MULTI_H) {}
        // The light on level ground: rows are v² of a quarter circle, the
        // columns u² of a half one.
        let (mut sum, mut all) = ([0.0f64; 3], 0.0f64);
        for (i, t) in self.texels.iter().enumerate() {
            let (col, row) = (i % COLUMNS, i / COLUMNS);
            let v = row as f64 / (ROWS - 1) as f64;
            let u = col as f64 / (COLUMNS - 1) as f64;
            let end = |i: usize, n: usize| if i == 0 || i == n - 1 { 0.5 } else { 1.0 };
            let (s, c) = (v * v * std::f64::consts::FRAC_PI_2).sin_cos();
            let w = s * c * v * u * end(col, COLUMNS) * end(row, ROWS);
            all += w;
            for k in 0..3 {
                sum[k] += w * f64::from(t[k]);
            }
        }
        let mean = sum.map(|v| (v / all) as f32);
        let scale = 1.0 / luminance(mean).max(1e-12);
        for t in &mut self.texels {
            *t = t.map(|c| c * scale);
        }
        SkyTable {
            key: self.key,
            texels: self.texels,
            mean: mean.map(|c| c * scale),
            multi: self.multi,
        }
    }
}

#[cfg(test)]
mod tests;
