//! The reference (stage GI0): the light at a place by following many random
//! paths through the map until they reach the sky – sun or moon, sky and
//! every bounce, the crowns as leaves that scatter light. Slow and, but for
//! its noise, exact for the map; the light grid is tested against it.
//!
//! Units: radiance as the renderer has it. [`KeyLight::white`] and the
//! results are what a white, matt surface would shine (irradiance / π), so
//! an open white ground under today's flat sky of 600 gets 600.

use glam::Vec3;

use super::columns::GroundKind;
use super::map::LightMap;
use super::ray::{Crowns, Hit, HitKind};
use super::weather::SurfaceWeather;

/// The sun or the moon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLight {
    /// Towards it (length 1; x east, y up, z south).
    pub dir: Vec3,
    /// What a white surface facing it shines: illuminance / π, by colour.
    pub white: [f32; 3],
    /// The moon, not the sun.
    pub moon: bool,
}

impl KeyLight {
    /// From azimuth (degrees from north over east), elevation, illuminance
    /// (scene units) and colour.
    pub fn new(azimuth_deg: f64, elevation_deg: f64, lux: f32, rgb: [f32; 3]) -> Self {
        let (a, e) = (azimuth_deg.to_radians(), elevation_deg.to_radians());
        Self {
            dir: Vec3::new(
                (a.sin() * e.cos()) as f32,
                e.sin() as f32,
                (-a.cos() * e.cos()) as f32,
            ),
            white: rgb.map(|c| c * lux / std::f32::consts::PI),
            moon: false,
        }
    }
}

/// The light of the sky by direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Sky {
    /// The same from everywhere: today's flat ambient light.
    Even([f32; 3]),
    /// A clear sky: brighter around the sun and at the horizon (the CIE's
    /// clear sky, S 011 type 12), scaled so that an open level surface gets
    /// the same light as from `Even(mean)`. `overcast` (0 – 1): how much of
    /// it is the CIE's overcast sky instead, three times as bright overhead
    /// as at the horizon and the same all round.
    Clear {
        mean: [f32; 3],
        sun: Vec3,
        scale: f32,
        overcast: f32,
    },
}

/// The clear sky's brightness towards `d`, not yet scaled.
fn clear(d: Vec3, sun: Vec3) -> f32 {
    let z = d.y.max(0.01);
    let g = d.dot(sun).clamp(-1.0, 1.0);
    let angle = g.acos();
    let gradation = 1.0 - (-0.32 / z).exp();
    let round_sun = 1.0
        + 10.0 * ((-3.0 * angle).exp() - (-3.0 * std::f32::consts::FRAC_PI_2).exp())
        + 0.45 * g * g;
    gradation * round_sun
}

impl Sky {
    /// A clear sky with `mean` light on open level ground.
    pub fn clear(mean: [f32; 3], sun: Vec3) -> Self {
        let mut rng = Rng::new(7);
        let n = 4096;
        let sum: f32 = (0..n)
            .map(|i| clear(cosine(Vec3::Y, spread(i, n, &mut rng)), sun))
            .sum();
        Sky::Clear {
            mean,
            sun,
            scale: n as f32 / sum,
            overcast: 0.0,
        }
    }

    /// [`Sky::clear`] with clouds: `overcast` of 1 is a closed cover.
    pub fn cloudy(mean: [f32; 3], sun: Vec3, overcast: f32) -> Self {
        match Self::clear(mean, sun) {
            Sky::Clear {
                mean, sun, scale, ..
            } => Sky::Clear {
                mean,
                sun,
                scale,
                overcast: overcast.clamp(0.0, 1.0),
            },
            even => even,
        }
    }

    /// How bright direction `d` (upwards) is, as a share of the mean.
    #[inline]
    pub fn shape(&self, d: Vec3) -> f32 {
        match *self {
            Sky::Even(_) => 1.0,
            Sky::Clear {
                sun,
                scale,
                overcast,
                ..
            } => {
                let grey = (1.0 + 2.0 * d.y.max(0.0)) * (3.0 / 7.0);
                if overcast >= 1.0 {
                    return grey;
                }
                let blue = clear(d, sun) * scale;
                blue + (grey - blue) * overcast
            }
        }
    }

    /// The radiance from direction `d` (upwards).
    pub fn towards(&self, d: Vec3) -> [f32; 3] {
        let k = self.shape(d);
        self.mean().map(|c| c * k)
    }

    /// The light on open level ground.
    pub fn mean(&self) -> [f32; 3] {
        match *self {
            Sky::Even(c) | Sky::Clear { mean: c, .. } => c,
        }
    }
}

/// Everything that lights a place.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lighting {
    pub key: Option<KeyLight>,
    pub sky: Sky,
    pub weather: SurfaceWeather,
    /// What the night brightness adds on every side, in the shade too: the
    /// eye's, no light that rays could find (the tracer leaves it out).
    pub base: [f32; 3],
}

/// The same random numbers everywhere (PCG, 32 bits out).
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        let mut r = Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x853C_49E6_748F_EA9B);
        r.next();
        r
    }

    fn next(&mut self) -> u32 {
        let s = self.0;
        self.0 = s
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let x = (((s >> 18) ^ s) >> 27) as u32;
        x.rotate_right((s >> 59) as u32)
    }

    /// 0 ≤ … < 1.
    pub fn unit(&mut self) -> f32 {
        (self.next() >> 8) as f32 / (1u32 << 24) as f32
    }
}

/// The `i`-th of `n` points spread evenly over the unit square, jittered.
fn spread(i: u32, n: u32, rng: &mut Rng) -> [f32; 2] {
    let golden = 0.618_034 * f64::from(i);
    [
        ((i as f32) + rng.unit()) / n as f32,
        ((golden.fract() as f32) + rng.unit() / (n as f32).sqrt()).fract(),
    ]
}

/// A direction around `n`, more often towards it as a matt surface weighs
/// its light (cosine), from two numbers of 0 – 1.
pub fn cosine(n: Vec3, [u, v]: [f32; 2]) -> Vec3 {
    let (a, b) = n.any_orthonormal_pair();
    let r = u.sqrt();
    let (s, c) = (v * std::f32::consts::TAU).sin_cos();
    (a * (r * c) + b * (r * s) + n * (1.0 - u).max(0.0).sqrt()).normalize()
}

/// A direction, all alike.
fn any(rng: &mut Rng) -> Vec3 {
    let y = 1.0 - 2.0 * rng.unit();
    let r = (1.0 - y * y).max(0.0).sqrt();
    let (s, c) = (rng.unit() * std::f32::consts::TAU).sin_cos();
    Vec3::new(r * c, y, r * s)
}

/// How much of the light a leaf scatters on, for crowns that as a whole
/// reflect `r`: thick foliage gets its colour from many scatterings, a
/// single leaf is much brighter (the inverse of van de Hulst's fit for a
/// deep, evenly scattering layer).
pub fn leaf_albedo(r: f32) -> f32 {
    let r = r.clamp(0.0, 0.999);
    let s = 4.097_12 + 4.208_63 * r - (9.592_17 + r * (41.680_8 + 17.712_6 * r)).sqrt();
    (1.0 - s * s).clamp(0.0, 1.0)
}

/// Rays start this far off a surface (m).
pub const LIFT_M: f32 = 0.01;
/// Paths end by chance from this bounce on (without a bias), and for sure
/// at [`MAX_BOUNCES`].
const SURE_BOUNCES: u32 = 4;
const MAX_BOUNCES: u32 = 512;

/// Light at a place, with its noise.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Light {
    /// By colour (linear).
    pub rgb: [f32; 3],
    /// Standard error of its luminance.
    pub noise: f32,
}

impl Light {
    /// Luminance.
    pub fn value(&self) -> f32 {
        crate::looks::colour::lum(self.rgb)
    }
}

/// The map under a light.
#[derive(Debug, Clone, Copy)]
pub struct Tracer<'a> {
    pub map: &'a LightMap,
    pub light: Lighting,
    /// Farthest a ray goes (m).
    pub reach: f32,
}

impl<'a> Tracer<'a> {
    pub fn new(map: &'a LightMap, light: Lighting) -> Self {
        Self {
            map,
            light,
            reach: 4000.0,
        }
    }

    /// The light arriving at `o` from `d` after any number of bounces (the
    /// sun itself not: it is the key light's, drawn on its own). `crowns`:
    /// whether the path starts inside them (only their light then counts
    /// from the start).
    pub fn along(&self, mut o: Vec3, mut d: Vec3, rng: &mut Rng) -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut left = [1.0f32; 3];
        for bounce in 0..MAX_BOUNCES {
            let limit = -(1.0 - rng.unit()).ln();
            let seen = self.map.trace(o, d, self.reach, Crowns::Stop(limit));
            let Some(h) = seen.hit else {
                let sky = if d.y >= 0.0 {
                    self.light.sky.towards(d)
                } else {
                    self.beyond()
                };
                for j in 0..3 {
                    sum[j] += left[j] * sky[j];
                }
                break;
            };
            let p = o + d * h.t;
            let crown = h.kind == HitKind::Crown;
            let c = if crown {
                self.light
                    .weather
                    .crown_reflectance(super::weather::linear(h.colour), p.y)
                    .map(leaf_albedo)
            } else {
                self.light.weather.reflectance(&h, p.y)
            };
            for j in 0..3 {
                left[j] *= c[j];
            }
            o = if crown { p } else { p + h.normal * LIFT_M };
            // The sun on it; a leaf scatters it to all sides alike (a
            // quarter of what a white surface facing the sun shines).
            if let Some(k) = self.light.key {
                let facing = if crown { 0.25 } else { h.normal.dot(k.dir) };
                if facing > 0.0 && k.dir.y > 0.0 {
                    let lit = facing * self.map.light_through(o, k.dir, self.reach);
                    if lit > 0.0 {
                        for j in 0..3 {
                            sum[j] += left[j] * lit * k.white[j];
                        }
                    }
                }
            }
            let most = left[0].max(left[1]).max(left[2]);
            if most <= 0.0 {
                break;
            }
            if bounce >= SURE_BOUNCES && most < 0.95 {
                if rng.unit() >= most {
                    break;
                }
                left = left.map(|v| v / most);
            }
            d = if crown {
                any(rng)
            } else {
                cosine(h.normal, [rng.unit(), rng.unit()])
            };
        }
        sum
    }

    /// The land beyond the map, in the open.
    fn beyond(&self) -> [f32; 3] {
        let c = self
            .light
            .weather
            .ground(self.map.beyond, GroundKind::Land, self.map.top);
        let sky = self.light.sky.mean();
        let sun = self
            .light
            .key
            .map_or([0.0; 3], |k| k.white.map(|w| w * k.dir.y.max(0.0)));
        std::array::from_fn(|j| c[j] * (sky[j] + sun[j]))
    }

    /// The indirect light on a surface at `p` facing `n`: sky and bounced
    /// sun, not the sun itself. `paths` random paths from `seed`.
    pub fn on(&self, p: Vec3, n: Vec3, paths: u32, seed: u64) -> Light {
        const BATCHES: u32 = 16;
        let per = paths.div_ceil(BATCHES).max(1);
        let mut rng = Rng::new(seed);
        let o = p + n * LIFT_M;
        let mut means = [[0.0f64; 3]; BATCHES as usize];
        for m in &mut means {
            for i in 0..per {
                let d = cosine(n, spread(i, per, &mut rng));
                let c = self.along(o, d, &mut rng);
                for j in 0..3 {
                    m[j] += f64::from(c[j]) / f64::from(per);
                }
            }
        }
        let rgb: [f32; 3] = std::array::from_fn(|j| {
            (means.iter().map(|m| m[j]).sum::<f64>() / f64::from(BATCHES)) as f32
        });
        let lum = |m: &[f64; 3]| crate::looks::colour::lum(m.map(|v| v as f32));
        let mean = crate::looks::colour::lum(rgb);
        let var = means.iter().map(|m| (lum(m) - mean).powi(2)).sum::<f32>()
            / (BATCHES * (BATCHES - 1)) as f32;
        Light {
            rgb,
            noise: var.sqrt(),
        }
    }

    /// The part of [`Tracer::on`] that comes straight from the sky: what
    /// sky visibility alone gives.
    pub fn sky_only(&self, p: Vec3, n: Vec3, paths: u32, seed: u64) -> f32 {
        let mut rng = Rng::new(seed);
        let o = p + n * LIFT_M;
        let mut sum = 0.0;
        for i in 0..paths {
            let d = cosine(n, spread(i, paths, &mut rng));
            if d.y > 0.0 {
                let through = self.map.light_through(o, d, self.reach);
                sum += through * crate::looks::colour::lum(self.light.sky.towards(d));
            }
        }
        sum / paths.max(1) as f32
    }

    /// The indirect light at `p` on surfaces facing the six directions
    /// ([`SIX`]): what one probe of the light grid holds.
    pub fn six(&self, p: Vec3, paths: u32, seed: u64) -> [Light; 6] {
        std::array::from_fn(|i| {
            // In the air: no lift off a surface that is not there.
            self.on(p - SIX[i] * LIFT_M, SIX[i], paths, seed + i as u64)
        })
    }

    /// The sun (or moon) on a surface at `p` facing `n`.
    pub fn direct(&self, p: Vec3, n: Vec3) -> [f32; 3] {
        let Some(k) = self.light.key else {
            return [0.0; 3];
        };
        let facing = n.dot(k.dir);
        if facing <= 0.0 {
            return [0.0; 3];
        }
        let lit = facing * self.map.light_through(p + n * LIFT_M, k.dir, self.reach);
        k.white.map(|w| w * lit)
    }

    /// What the surface of `h`, met at `p`, shines: its reflectance times
    /// the sun on it and `indirect` light.
    pub fn shine(&self, h: &Hit, p: Vec3, indirect: [f32; 3]) -> [f32; 3] {
        let c = self.light.weather.reflectance(h, p.y);
        let sun = self.direct(p, h.normal);
        std::array::from_fn(|j| c[j] * (sun[j] + indirect[j]))
    }
}

/// East, west, up, down, south, north.
pub const SIX: [Vec3; 6] = [
    Vec3::X,
    Vec3::NEG_X,
    Vec3::Y,
    Vec3::NEG_Y,
    Vec3::Z,
    Vec3::NEG_Z,
];
/// Their names, in the reference table.
pub const SIX_NAMES: [&str; 6] = ["east", "west", "up", "down", "south", "north"];
