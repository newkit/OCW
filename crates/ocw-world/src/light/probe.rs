//! One probe of the light grid measured: rays in all directions through the
//! map, the light at what they meet – the sun by a second ray, everything
//! further from the grid itself, so each round adds a bounce – and the six
//! directions a surface can face.
//!
//! The light is kept in two parts, each as a share of its source: what the
//! sky gives (of its mean light) and what the sun or moon gives (of the
//! light on a white surface facing it). Both are linear, so a cloud before
//! the sun or the dusk needs no ray: the parts are only added up anew. Rays
//! go again when the light comes from elsewhere or the land has another
//! colour.

use glam::{IVec3, Quat, Vec3};

use super::columns::GroundKind;
use super::grid::{Care, Job, LightGrid};
use super::map::LightMap;
use super::ray::{Crowns, HitKind};
use super::trace::{LIFT_M, Lighting, SIX, Sky, leaf_albedo};
use super::weather::SurfaceWeather;

/// Light by its source, for one direction: the sky's share, the key
/// light's (by colour).
pub type Parts = [[f32; 3]; 2];

/// Farthest a probe's ray goes (m).
pub const REACH_M: f32 = 4000.0;

/// The light the grid was measured under.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Source {
    /// Towards the sun or moon; `None`: neither is up.
    pub key: Option<Vec3>,
    /// It is the moon.
    pub moon: bool,
    pub sky: Sky,
    pub weather: SurfaceWeather,
    /// Reflectance of the land beyond the map.
    pub beyond: [f32; 3],
}

impl Source {
    pub fn new(l: &Lighting, map: &LightMap) -> Self {
        Self {
            key: l.key.map(|k| k.dir).filter(|d| d.y > 0.0),
            moon: l.key.is_some_and(|k| k.moon),
            sky: l.sky,
            weather: l.weather,
            beyond: l.weather.ground(map.beyond, GroundKind::Land, map.top),
        }
    }

    /// What open level land shines.
    fn land(&self) -> Parts {
        let sun = self.key.map_or(0.0, |d| d.y);
        [self.beyond, self.beyond.map(|c| c * sun)]
    }

    /// The light on a surface facing `n` in the open.
    pub fn open(&self, n: Vec3) -> Parts {
        let (up, down) = ((1.0 + n.y) * 0.5, (1.0 - n.y) * 0.5);
        let [sky, key] = self.land();
        [sky.map(|c| up + c * down), key.map(|c| c * down)]
    }
}

/// What a probe measured, by [`SIX`]'s directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    pub six: [Parts; 6],
    /// Rays sent (without those to the sun).
    pub rays: u32,
}

/// `n` directions spread evenly over the sphere (a spiral by the golden
/// angle; made with + and × only: the same on every platform).
pub(crate) fn directions(n: u32) -> Vec<Vec3> {
    // Cosine and sine of the golden angle, π (3 − √5).
    let (c, s) = (-0.737_368_878_078_32_f64, 0.675_490_294_261_52_f64);
    let (mut a, mut b) = (1.0f64, 0.0f64);
    (0..n)
        .map(|i| {
            let y = 1.0 - (2.0 * f64::from(i) + 1.0) / f64::from(n);
            let r = (1.0 - y * y).sqrt();
            let d = Vec3::new((a * r) as f32, y as f32, (b * r) as f32);
            (a, b) = (a * c - b * s, a * s + b * c);
            d
        })
        .collect()
}

fn hash(mut v: u64) -> u64 {
    v = v.wrapping_add(0x9E37_79B9_7F4A_7C15);
    v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    v ^ (v >> 31)
}

/// The turn of a probe's rays: neighbours look in other directions, the
/// same probe always in the same, so nothing flickers when it is measured
/// again.
fn turn(seed: u64) -> (Quat, f32) {
    let mut h = seed;
    loop {
        h = hash(h);
        let part = |i: u32| ((h >> (16 * i)) & 0xffff) as f32 / 32767.5 - 1.0;
        let q = Quat::from_xyzw(part(0), part(1), part(2), part(3));
        let l = q.length_squared();
        if (0.01..=1.0).contains(&l) {
            return (
                q * (1.0 / l.sqrt()),
                (hash(h) >> 40) as f32 / (1u32 << 24) as f32,
            );
        }
    }
}

/// Where a probe inside something solid looks for the open, in cells, the
/// nearest first: to the six sides, then over the edges and corners (a
/// probe in the rock beside a tunnel's edge has the tunnel on neither
/// side), up before down.
fn nudges() -> &'static [Vec3] {
    static N: std::sync::OnceLock<Vec<Vec3>> = std::sync::OnceLock::new();
    N.get_or_init(|| {
        let mut all: Vec<Vec3> = Vec::new();
        for y in [1.0, 0.0, -1.0f32] {
            for (x, z) in [-1.0, 0.0, 1.0f32]
                .into_iter()
                .flat_map(|x| [-1.0, 0.0, 1.0f32].map(|z| (x, z)))
            {
                let d = Vec3::new(x, y, z);
                if d != Vec3::ZERO {
                    all.extend([0.25, 0.5, 0.75, 1.0].map(|s| d * s));
                }
            }
        }
        all.sort_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
        all
    })
}

/// The open place a probe at `p` measures at: `p`, or the nearest beside
/// the solid thing it is in (at most a cell away each way); `None`: deep
/// inside.
pub(crate) fn open_place(map: &LightMap, p: Vec3, cell: f32) -> Option<Vec3> {
    if !map.inside(p) {
        return Some(p);
    }
    nudges()
        .iter()
        .map(|d| p + *d * cell)
        .find(|&q| !map.inside(q))
}

impl LightGrid {
    /// Measures a probe; `None`: it is deep inside something solid. Reads
    /// the grid only, so several threads may measure one batch.
    pub fn measure(&self, map: &LightMap, job: Job) -> Option<Measured> {
        let l = &self.levels[usize::from(job.level)];
        if job.care == Care::Copy {
            return Some(Measured {
                six: self.coarser(usize::from(job.level), job.probe),
                rays: 0,
            });
        }
        let o = open_place(map, l.at(job.probe), l.cell)?;
        let rays = if job.care == Care::All {
            &self.full_rays
        } else {
            &self.first_rays
        };
        let i: IVec3 = job.probe;
        let seed = hash(i.x as u32 as u64 | (i.z as u32 as u64) << 32)
            ^ (i.y as u32 as u64 | u64::from(job.level) << 32);
        let (turned, phase) = turn(seed);
        let mut sum = [[[0.0f32; 3]; 2]; 6];
        let mut weight = [0.0f32; 6];
        for (i, d) in rays.iter().enumerate() {
            let d = turned * *d;
            // How deep into crowns this ray goes: spread evenly over the
            // rays like the directions.
            let u = (phase + i as f32 * 0.754_877_7).fract();
            let got = self.along(map, o, d, -(1.0 - u).ln());
            for (axis, v) in [d.x, d.y, d.z].into_iter().enumerate() {
                // SIX: east, west, up, down, south, north.
                let face = axis * 2 + usize::from(v < 0.0);
                let w = v.abs();
                weight[face] += w;
                for (s, g) in sum[face].iter_mut().zip(got) {
                    for (s, g) in s.iter_mut().zip(g) {
                        *s += w * g;
                    }
                }
            }
        }
        Some(Measured {
            six: std::array::from_fn(|f| {
                let k = 1.0 / weight[f].max(1e-6);
                sum[f].map(|c| c.map(|v| v * k))
            }),
            rays: rays.len() as u32,
        })
    }

    /// The light arriving at `o` from `d`, by its source.
    #[inline]
    fn along(&self, map: &LightMap, o: Vec3, d: Vec3, depth: f32) -> Parts {
        let src = &self.source;
        let Some(h) = map.trace(o, d, REACH_M, Crowns::Stop(depth)).hit else {
            return if d.y >= 0.0 {
                [[src.sky.shape(d); 3], [0.0; 3]]
            } else {
                src.land()
            };
        };
        let p = o + d * h.t;
        let crown = h.kind == HitKind::Crown;
        let (c, mut on, facing, from) = if crown {
            // A leaf scatters the light from all sides to all sides.
            let c = src
                .weather
                .crown_reflectance(super::weather::linear(h.colour), p.y)
                .map(leaf_albedo);
            (c, self.around(p), 0.25, p)
        } else {
            let on = self.read(p, h.normal);
            let facing = src.key.map_or(0.0, |k| h.normal.dot(k));
            (
                src.weather.reflectance(&h, p.y),
                on,
                facing,
                p + h.normal * LIFT_M,
            )
        };
        if let Some(k) = src.key
            && facing > 0.0
        {
            let lit = facing * map.light_through(from, k, REACH_M);
            on[1] = on[1].map(|v| v + lit);
        }
        on.map(|part| std::array::from_fn(|j| part[j] * c[j]))
    }

    /// The grid's light on a surface at `p` facing `n`, as the shaders read
    /// it ([`LightGrid::shade`]) but by its source.
    pub(crate) fn read(&self, p: Vec3, n: Vec3) -> Parts {
        let w = [n.x * n.x, n.y * n.y, n.z * n.z];
        let mut faces = [0.0f32; 6];
        for (axis, v) in [n.x, n.y, n.z].into_iter().enumerate() {
            faces[axis * 2 + usize::from(v < 0.0)] = w[axis];
        }
        self.mixed(p, n * self.spec.lift, faces)
            .unwrap_or_else(|| self.source.open(n))
    }

    /// The mean of the light arriving at `p` from all sides.
    fn around(&self, p: Vec3) -> Parts {
        self.mixed(p, Vec3::ZERO, [1.0 / 6.0; 6])
            .unwrap_or_else(|| self.source.open(Vec3::X))
    }

    /// The light at `p`, moved by `lift` cells, of the finest level there,
    /// its directions weighed by `faces`. `None`: outside the grid.
    #[inline]
    pub(crate) fn mixed(&self, p: Vec3, lift: Vec3, faces: [f32; 6]) -> Option<Parts> {
        self.levels
            .iter()
            .find_map(|l| l.mixed(p + lift * l.cell, faces))
    }
}

/// The directions' axes agree with [`SIX`].
const _: () = {
    assert!(SIX[0].x > 0.0 && SIX[1].x < 0.0);
    assert!(SIX[2].y > 0.0 && SIX[3].y < 0.0);
    assert!(SIX[4].z > 0.0 && SIX[5].z < 0.0);
};
