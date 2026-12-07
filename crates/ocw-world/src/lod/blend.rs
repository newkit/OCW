//! How the levels of detail meet (spec 4.7.4 Q12): one render distance
//! sets how far each level reaches ([`Reach`]), and every switch – the
//! level-0 tiles to L1 (or a package's far terrain), L1 to L2, L2 to L3 –
//! is blended, never a hard line:
//!
//! - **Geomorphing:** over the last [`BLEND_SHARE`] of a finer level's
//!   reach its vertices move to the coarser level's surface ([`morph`],
//!   [`coarse_delta`]), so at the switch both surfaces are the same – no
//!   step.
//! - **A per-pixel cross-fade over the same band:** the finer level keeps a
//!   pixel with the weight `1 − s(d)`, the coarser one with `s(d)`
//!   ([`weight`]), by the same screen-space noise, so every pixel shows
//!   exactly one of them and the band is a gradient; the boundary is round
//!   (by the horizontal distance per pixel), not the square edge of the
//!   loaded tiles.
//! - **No hole:** a coarser square fades in only where the finer level is
//!   drawn over it, a finer square fades out only where the coarser level
//!   is there ([`SubState`]).
//!
//! The Earth's curvature ([`curvature_drop`]) is drawn by the same vertex
//! step. `ocw-render`'s `lod_blend.wesl` mirrors these functions.
//!
//! Pure: no files, threads or clocks.

use super::{BLEND_SHARE, L1_BEYOND_LEVEL0_M, L1_RANGE_M, L1_SHARE, L2_RANGE_M, L3_RANGE_M};

/// The Earth's mean radius (m).
pub const EARTH_RADIUS_M: f64 = 6_371_000.0;
/// The share of the curvature's drop the air's refraction gives back
/// (the standard atmosphere's k ≈ 0.13).
pub const REFRACTION: f64 = 0.13;

/// How far a point at horizontal distance `d` (m) from the eye lies below
/// the eye's tangent plane, as the eye sees it: d² / 2R, less
/// [`REFRACTION`] of it (60 km: 246 m, 120 km: 983 m, 250 km: 4.27 km).
pub fn curvature_drop(d: f64) -> f64 {
    d * d / (2.0 * EARTH_RADIUS_M) * (1.0 - REFRACTION)
}

/// The level-0 ring's round boundary when nothing else is known (m): the
/// riding ring of 5 × 5 tiles.
pub const LEVEL0_M: f64 = 2_000.0;

/// How far each level is drawn for a render distance (spec 4.7.4 Q12; m).
/// Each finer level blends into the next coarser one over the last
/// [`BLEND_SHARE`] of its reach ([`Reach::band`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reach {
    /// The render distance (m, at most [`L3_RANGE_M`]): the far plane and
    /// the fog follow it.
    pub view_m: f64,
    /// The level-0 tiles' round boundary (inside their loaded ring).
    pub level0_m: f64,
    /// L1 (and a package's far terrain): about a quarter of the distance,
    /// beyond the level-0 ring, at most [`L1_RANGE_M`] (where the pyramid's
    /// L1 is built).
    pub l1_m: f64,
    /// L2: to the distance, at most [`L2_RANGE_M`].
    pub l2_m: f64,
    /// L3: to the distance beyond L2 (0: the view ends within L2).
    pub l3_m: f64,
}

impl Reach {
    /// The reaches for a render distance (`None`: unlimited, = 400 km)
    /// with the level-0 ring's boundary at `level0_m`.
    pub fn new(view_m: Option<f64>, level0_m: f64) -> Self {
        let view = view_m
            .filter(|v| v.is_finite())
            .unwrap_or(L3_RANGE_M)
            .clamp(500.0, L3_RANGE_M);
        let level0 = level0_m.max(100.0);
        // The bands never overlap: each level's band starts beyond the
        // finer level's reach.
        let gap = |finer: f64| finer / (1.0 - BLEND_SHARE) + 500.0;
        let l1 = (L1_SHARE * view)
            .min(L1_RANGE_M)
            .max(level0 + L1_BEYOND_LEVEL0_M)
            .max(gap(level0));
        let l2 = view.min(L2_RANGE_M).max(gap(l1));
        let l3 = if view > l2 { view.max(gap(l2)) } else { 0.0 };
        Self {
            view_m: view,
            level0_m: level0,
            l1_m: l1,
            l2_m: l2,
            l3_m: l3,
        }
    }

    /// The data a device fetches for a render distance (the far view's
    /// plan, a region download): the ring at [`LEVEL0_M`].
    pub fn fetch(view_m: Option<f64>) -> Self {
        Self::new(view_m, LEVEL0_M)
    }

    /// The reach of a level of the pyramid (0: not drawn).
    pub fn of(&self, level: super::Level) -> f64 {
        match level {
            super::Level::L1 => self.l1_m,
            super::Level::L2 => self.l2_m,
            super::Level::L3 => self.l3_m,
        }
    }

    /// Where a level that reaches `end` blends into the next coarser one:
    /// the last [`BLEND_SHARE`] of it.
    pub fn band(end: f64) -> (f64, f64) {
        (end * (1.0 - BLEND_SHARE), end)
    }

    /// Rounded to `step` metres (the materials are not touched for every
    /// metre the fog eases).
    pub fn rounded(&self, step: f64) -> Self {
        let r = |v: f64| (v / step).round() * step;
        Self {
            view_m: r(self.view_m),
            level0_m: r(self.level0_m),
            l1_m: r(self.l1_m),
            l2_m: r(self.l2_m),
            l3_m: r(self.l3_m),
        }
    }
}

/// `smoothstep(a, b, x)` as WGSL computes it.
pub fn smoothstep(a: f64, b: f64, x: f64) -> f64 {
    if b <= a {
        return if x < a { 0.0 } else { 1.0 };
    }
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// How far a finer level's vertex at horizontal distance `d` has moved to
/// the coarser surface (0 … 1) in its band.
pub fn morph(d: f64, band: (f64, f64)) -> f64 {
    smoothstep(band.0, band.1, d)
}

/// The share of the pixels a level keeps at distance `d`: fading in over
/// the finer level's band (`inner`, where the finer level is drawn over
/// it), fading out over its own (`outer`, where the coarser level is
/// there). With the same band the finer level's and the coarser one's
/// weights add up to 1 at every distance.
pub fn weight(d: f64, inner: Option<(f64, f64)>, outer: Option<(f64, f64)>) -> f64 {
    let i = inner.map_or(1.0, |b| smoothstep(b.0, b.1, d));
    let o = outer.map_or(1.0, |b| 1.0 - smoothstep(b.0, b.1, d));
    i * o
}

/// Whether a pixel with the screen noise `n` (0 … 1) is drawn by a level
/// with these bands (`lod_blend.wesl`'s `keep`): `n` at or above
/// `1 − inner` and below `1 − outer` – complementary for the two sides of
/// a band, so a pixel is never drawn twice nor left empty.
pub fn keep(n: f64, d: f64, inner: Option<(f64, f64)>, outer: Option<(f64, f64)>) -> bool {
    let i = inner.map_or(1.0, |b| smoothstep(b.0, b.1, d));
    let o = outer.map_or(0.0, |b| smoothstep(b.0, b.1, d));
    n >= 1.0 - i && n < 1.0 - o
}

/// The coarser level's surface under vertex `(i, k)` of a finer grid whose
/// every `ratio`-th vertex is a coarser vertex (level-0 → far grid:
/// `far_stride`, L1 → L2 and L2 → L3: 4), less the vertex's own height:
/// the geomorph's offset. The coarser cells are split like the meshes,
/// along `(i + 1, k)` – `(i, k + 1)`. `h(i, k)` for `i, k` in `0 ..= last`;
/// 0 where a height is missing.
pub fn coarse_delta(
    h: &dyn Fn(usize, usize) -> f32,
    last: usize,
    ratio: usize,
    i: usize,
    k: usize,
) -> f32 {
    let own = h(i, k);
    if ratio <= 1
        || last < ratio
        || !own.is_finite()
        || (i.is_multiple_of(ratio) && k.is_multiple_of(ratio))
    {
        return 0.0;
    }
    let cells = last / ratio;
    let ci = (i / ratio).min(cells - 1);
    let ck = (k / ratio).min(cells - 1);
    let (i0, k0) = (ci * ratio, ck * ratio);
    let (i1, k1) = ((i0 + ratio).min(last), (k0 + ratio).min(last));
    let tx = (i as f32 - i0 as f32) / (i1 - i0).max(1) as f32;
    let tz = (k as f32 - k0 as f32) / (k1 - k0).max(1) as f32;
    let (h00, h10, h01, h11) = (h(i0, k0), h(i1, k0), h(i0, k1), h(i1, k1));
    let y = if tx + tz <= 1.0 {
        h00 + tx * (h10 - h00) + tz * (h01 - h00)
    } else {
        h11 + (1.0 - tx) * (h01 - h11) + (1.0 - tz) * (h10 - h11)
    };
    if y.is_finite() { y - own } else { 0.0 }
}

/// What a square of a level draws (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SubState {
    /// Drawn at all.
    pub visible: bool,
    /// Fades in over the finer level's band (the finer level is drawn
    /// over it).
    pub inner: bool,
    /// Fades out over its own band (the coarser level is there).
    pub outer: bool,
}

/// The state of a square of a level whose finer level is drawn over it
/// (`finer`), whose coarser level is built under it (`coarser`), lying
/// from `near` to `far` (m, horizontal) from the eye, with the finer
/// level's band `inner` and its own `outer`: hidden where the finer level
/// covers it wholly (nearer than the finer band) or the coarser one does
/// (beyond its own band).
pub fn sub_state(
    finer: bool,
    coarser: bool,
    near: f64,
    far: f64,
    inner: (f64, f64),
    outer: (f64, f64),
) -> SubState {
    let covered = finer && far < inner.0;
    let replaced = coarser && near > outer.1;
    SubState {
        visible: !covered && !replaced,
        inner: finer,
        outer: coarser,
    }
}
