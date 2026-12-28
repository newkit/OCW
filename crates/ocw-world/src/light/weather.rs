//! Wet ground and snow on the map's colours, as the shaders put them on
//! the drawn surfaces (`ground.wesl`, `building.wesl`, `see_through.wesl`):
//! at the hit, so a shower or a thaw needs no new map. The shaders' numbers
//! are repeated here because they live in shader code.

use std::sync::OnceLock;

use ocw_sky::season::Ramp;

use super::columns::GroundKind;
use super::ray::{Hit, HitKind};
use crate::looks::colour::{smoothstep, to_linear, to_srgb};

/// The weather on the surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SurfaceWeather {
    /// How wet the surfaces are (0 – 1).
    pub wet: f32,
    /// Snow lying from the session's weather (0 – 1).
    pub snow: f32,
    /// The season's snow by altitude (`SeasonRamps::snow`).
    pub ramp: Ramp,
}

/// How much of its brightness soaked ground keeps: a meadow's, between
/// bare soil and stones (`ocw_render::sheen`, whose tests compare it) …
pub const WET_GROUND: f32 = 0.68;
/// … and a wet asphalt road.
pub const WET_ROAD: f32 = 0.28;

const GROUND_SNOW: [f32; 3] = [0.86, 0.89, 0.93];
const ROOF_SNOW: [f32; 3] = [0.88, 0.9, 0.94];
const CROWN_SNOW: [f32; 3] = [0.85, 0.88, 0.92];

fn table() -> &'static [f32; 256] {
    static T: OnceLock<[f32; 256]> = OnceLock::new();
    T.get_or_init(|| std::array::from_fn(|i| to_linear(i as f32 / 255.0)))
}

/// sRGB bytes in linear light.
#[inline(always)]
pub fn linear(c: [u8; 3]) -> [f32; 3] {
    let t = table();
    [
        t[usize::from(c[0])],
        t[usize::from(c[1])],
        t[usize::from(c[2])],
    ]
}

/// Linear light as sRGB bytes.
pub fn bytes(c: [f32; 3]) -> [u8; 3] {
    c.map(|v| (to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8)
}

/// The share of level ground white at snow cover `snow`: the shader's
/// patches (noise of mean 0.5 and spread 0.13) averaged.
pub fn snow_patches(snow: f32) -> f32 {
    if snow <= 0.0 {
        return 0.0;
    }
    let lo = 1.0 - snow * 1.15;
    [
        (0.34, 0.06),
        (0.47, 0.24),
        (0.6, 0.4),
        (0.73, 0.24),
        (0.86, 0.06),
    ]
    .iter()
    .map(|&(n, w)| w * smoothstep(lo, lo + 0.25, n))
    .sum()
}

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

impl SurfaceWeather {
    /// Snow lying at height `y` (0 – 1).
    pub fn snow_at(&self, y: f32) -> f32 {
        self.snow.max(self.ramp.at(f64::from(y)))
    }

    /// The reflectance (linear) of what a ray hit at height `y`.
    #[inline]
    pub fn reflectance(&self, h: &Hit, y: f32) -> [f32; 3] {
        let c = linear(h.colour);
        let snow = self.snow_at(y);
        if self.wet <= 0.0 && snow <= 0.0 {
            return c;
        }
        let up = h.normal.y;
        let damp = |c: [f32; 3], k: f32| c.map(|v| v * (1.0 + (k - 1.0) * self.wet));
        match h.kind {
            HitKind::Ground => mix(
                damp(c, WET_GROUND),
                GROUND_SNOW,
                smoothstep(0.62, 0.86, up) * snow_patches(snow),
            ),
            HitKind::Road => damp(c, WET_ROAD),
            HitKind::Water | HitKind::Under => c,
            HitKind::Wall | HitKind::Roof => mix(
                damp(c, 0.82),
                ROOF_SNOW,
                smoothstep(0.3, 0.6, up) * smoothstep(0.0, 0.6, snow),
            ),
            HitKind::Crown => self.crown(c, up, snow),
        }
    }

    fn crown(&self, c: [f32; 3], up: f32, snow: f32) -> [f32; 3] {
        mix(c, CROWN_SNOW, smoothstep(0.05, 0.45, up) * snow * 0.85)
    }

    /// The reflectance (linear) of crowns of colour `c` at height `y`, as
    /// seen from all sides: the snow lies on the upper half.
    pub fn crown_reflectance(&self, c: [f32; 3], y: f32) -> [f32; 3] {
        let snow = self.snow_at(y);
        if snow <= 0.0 {
            return c;
        }
        // The mean of the snow over a ball's directions (up = −1 … 1).
        self.crown(c, 0.19, snow)
    }

    /// The reflectance of the ground of `kind`, level.
    pub fn ground(&self, colour: [u8; 3], kind: GroundKind, y: f32) -> [f32; 3] {
        let kind = match kind {
            GroundKind::Land => HitKind::Ground,
            GroundKind::Road => HitKind::Road,
            GroundKind::Water => HitKind::Water,
        };
        self.reflectance(
            &Hit {
                t: 0.0,
                kind,
                normal: glam::Vec3::Y,
                colour,
            },
            y,
        )
    }
}
