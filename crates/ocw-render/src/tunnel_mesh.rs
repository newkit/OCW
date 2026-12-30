//! The look of tunnels and galleries (spec 3.2 *Tunnels*, 2026-11-28):
//! meshes for the [`SectionKind`]s of a tunnel ([`ocw_world::tunnels`])
//! along its axis, and the one small texture they share.
//!
//! - **Bored:** a vault of sprayed concrete (shotcrete grain, panel joints
//!   every 10 m), the lower 1.6 m of the walls painted light, soot darker
//!   towards the crown above the lanes; raised walkways with kerbs, the
//!   road markings carried on; a cable tray along the vault with lamps
//!   every 12 m (every 4 m in the 40 m entrance zones, as real tunnels
//!   light their entrances more for the eye coming from daylight); the
//!   light pools on the road and walls are baked into the vertex colours
//!   (the tube is unlit: sunlight and tree shadows would reach through
//!   the hill); reflectors every 25 m, emergency niches with SOS signs
//!   every 150 m, jet fans every 200 m in tunnels over 400 m; a concrete
//!   portal frame at each end.
//! - **Gallery:** lit concrete: the wall on the hill side, a roof slab,
//!   pillars and a parapet on the open valley side, lamps under the roof.
//! - **Open:** the road surface with its markings and kerbs.
//!
//! The texture ([`tunnel_texture_pixels`], 256 × 256 RGBA8 with its mip
//! chain: 349,524 bytes) is a tileable grey: shotcrete grain, faint
//! streaks along the tunnel and a joint line; UVs are in metres along and
//! around the tube (one repeat per [`TEX_REPEAT_M`]), and a slow noise in
//! the vertex colours hides the repetition.

use bevy::prelude::*;
use ocw_world::looks::surfaces;
use ocw_world::tunnels::mouth::{Mouth, roofed};
use ocw_world::tunnels::{
    self as tn, AxisSample, BOX_ROOF_M, CROWN_M, GALLERY_PILLAR_STEP_M, GALLERY_ROOF_M,
    GALLERY_SLAB_M, SectionKind, WALL_M,
};

use crate::package::MeshArrays;

/// Size of the tunnel texture (square, px).
pub const TEX_SIZE: u32 = 256;
/// One texture repeat covers this many metres.
pub const TEX_REPEAT_M: f32 = 4.0;
/// Lamps along the vault (m), and in the entrance zones.
pub const LAMP_STEP_M: f64 = 12.0;
pub const ENTRANCE_LAMP_STEP_M: f64 = 4.0;
pub const ENTRANCE_ZONE_M: f64 = 40.0;
/// Painted band at the foot of the walls (m).
pub const LIGHT_BAND_M: f64 = 1.6;
/// Walkway (kerb) height beside the road (m; 0 while kerbs are off,
/// `road_dress::KERBS_ENABLED`, spec 4.8.10 W2d: the walkways lie flush,
/// and while sidewalks are off they are asphalt shoulders).
pub const WALKWAY_M: f32 = ocw_world::road_dress::kerb_used_const(0.2);
pub use ocw_world::tunnels::COLLAR_M;
const REFLECTOR_STEP_M: f64 = 25.0;
const NICHE_STEP_M: f64 = 150.0;
const FAN_STEP_M: f64 = 200.0;
const FAN_MIN_TUNNEL_M: f64 = 400.0;

/// The meshes of one tunnel: the tube (unlit, textured), its fittings
/// (unlit, plain), what glows (lamps, signs, reflectors) and the lit
/// concrete (portals, galleries, open road).
#[derive(Default)]
pub struct TunnelMeshes {
    pub tube: MeshArrays,
    pub fittings: MeshArrays,
    pub glow: MeshArrays,
    pub lit: MeshArrays,
}

impl TunnelMeshes {
    pub fn is_empty(&self) -> bool {
        self.tube.indices.is_empty()
            && self.fittings.indices.is_empty()
            && self.glow.indices.is_empty()
            && self.lit.indices.is_empty()
    }

    /// Vertices of all parts.
    pub fn vertices(&self) -> usize {
        [&self.tube, &self.fittings, &self.glow, &self.lit]
            .iter()
            .map(|m| m.positions.len())
            .sum()
    }
}

/// One point of a tunnel's axis: the road surface's centre, the right
/// unit vector (x, z), the road width and its lanes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxisPoint {
    pub s: f64,
    pub pos: Vec3,
    pub right: Vec2,
    pub width: f64,
    /// Lanes of the road ([`tn::lamp_lanes`]); 0: unknown, from the width
    /// alone (two from 5.5 m, as the tube's centre line).
    pub lanes: u8,
}

impl AxisPoint {
    /// From a sample of [`ocw_world::tunnels::probe`]; `lift` raises the
    /// road surface (the drawn road lies above the profile).
    pub fn from_sample(x: &AxisSample, width: f64, lanes: u8, lift: f32) -> Self {
        Self {
            s: x.s,
            pos: Vec3::new(x.p[0] as f32, x.road_y as f32 + lift, x.p[1] as f32),
            right: Vec2::new(-x.dir[1] as f32, x.dir[0] as f32),
            width,
            lanes,
        }
    }

    fn half(&self) -> f32 {
        tn::half_width(self.width) as f32
    }

    /// The lanes of the road here (at least one).
    pub fn lane_count(&self) -> u8 {
        if self.lanes > 0 {
            self.lanes
        } else if self.width + 1e-9 >= 2.0 * tn::MIN_LANE_M {
            2
        } else {
            1
        }
    }

    /// The lamp rows: lateral offsets (m, right positive) from the road
    /// centre – the centre of a one-lane road, else each lane's centre.
    pub fn lamp_rows(&self) -> Vec<f32> {
        tn::lane_centres(self.width, self.lane_count())
            .into_iter()
            .map(|l| l as f32)
            .collect()
    }

    /// The point at lateral `l` (right positive) and height `h`.
    fn at(&self, l: f32, h: f32) -> Vec3 {
        self.pos + Vec3::new(self.right.x * l, h, self.right.y * l)
    }

    fn forward(&self) -> Vec3 {
        Vec3::new(self.right.y, 0.0, -self.right.x)
    }
}

/// Deterministic value noise in 0 … 1 (integer lattice, smooth).
fn hash01(i: i64, seed: u64) -> f32 {
    let mut h =
        (i as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ seed.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^= h >> 32;
    h = h.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    h ^= h >> 29;
    (h & 0xFFFF) as f32 / 65535.0
}

fn noise1(x: f64, seed: u64) -> f32 {
    let i = x.floor();
    let t = (x - i) as f32;
    let t = t * t * (3.0 - 2.0 * t);
    let (a, b) = (hash01(i as i64, seed), hash01(i as i64 + 1, seed));
    a + (b - a) * t
}

/// Light on the tube at `s` (0 … 1): the pools under the lamps.
pub fn lamp_light(s: f64, lamps: &[f64]) -> f32 {
    // Lamps are sorted: look at the neighbours only.
    let i = lamps.partition_point(|&l| l < s);
    let mut best: f32 = 0.0;
    let near = &lamps[i.saturating_sub(2)..(i + 2).min(lamps.len())];
    for &l in near {
        let d = ((s - l) / 4.5) as f32;
        best = best.max((-d * d).exp());
    }
    best
}

/// The lamp positions (distance along) of a bored stretch `from` … `to`:
/// every [`LAMP_STEP_M`], every [`ENTRANCE_LAMP_STEP_M`] within
/// [`ENTRANCE_ZONE_M`] of each end.
pub fn lamp_positions(from: f64, to: f64) -> Vec<f64> {
    let mut out = Vec::new();
    let mut s = from + 2.0;
    while s <= to - 1.0 {
        out.push(s);
        let entrance = s - from < ENTRANCE_ZONE_M || to - s < ENTRANCE_ZONE_M;
        s += if entrance {
            ENTRANCE_LAMP_STEP_M
        } else {
            LAMP_STEP_M
        };
    }
    out
}

struct Builder<'a> {
    m: &'a mut MeshArrays,
}

impl Builder<'_> {
    fn quad(&mut self, v: [Vec3; 4], uv: [[f32; 2]; 4], c: [[f32; 4]; 4]) {
        // v: a, b (one ring), c, d (the next): a-c-b, b-c-d, wound so the
        // triangles face along `n` (the lit, double-sided materials flip the
        // normal by the side seen: a normal against the winding lit every
        // gallery, deck and portal as if it faced away – the dark grey
        // gallery roofs and open roads of 2026-11-28).
        let n = (v[2] - v[0]).cross(v[1] - v[0]).normalize_or_zero();
        let base = self.m.positions.len() as u32;
        for k in 0..4 {
            self.m.positions.push(v[k].to_array());
            self.m.normals.push(n.to_array());
            self.m.colors.push(c[k]);
            self.m.uvs.push(uv[k]);
        }
        self.m
            .indices
            .extend([base, base + 2, base + 1, base + 1, base + 2, base + 3]);
    }

    /// A box from `centre` with half extents along `ax` (forward), `ay`
    /// (up) and `az` (right), all faces.
    fn cuboid(&mut self, centre: Vec3, ax: Vec3, ay: Vec3, az: Vec3, c: [f32; 4]) {
        let p = |sx: f32, sy: f32, sz: f32| centre + ax * sx + ay * sy + az * sz;
        let faces: [[Vec3; 4]; 6] = [
            [
                p(-1., 1., -1.),
                p(-1., 1., 1.),
                p(1., 1., -1.),
                p(1., 1., 1.),
            ],
            [
                p(-1., -1., 1.),
                p(-1., -1., -1.),
                p(1., -1., 1.),
                p(1., -1., -1.),
            ],
            [
                p(-1., -1., -1.),
                p(-1., 1., -1.),
                p(1., -1., -1.),
                p(1., 1., -1.),
            ],
            [
                p(-1., 1., 1.),
                p(-1., -1., 1.),
                p(1., 1., 1.),
                p(1., -1., 1.),
            ],
            [
                p(-1., -1., 1.),
                p(-1., 1., 1.),
                p(-1., -1., -1.),
                p(-1., 1., -1.),
            ],
            [
                p(1., -1., -1.),
                p(1., 1., -1.),
                p(1., -1., 1.),
                p(1., 1., 1.),
            ],
        ];
        for f in faces {
            self.quad(f, [[0.0; 2]; 4], [c; 4]);
        }
    }

    /// A flat panel on a wall: centre, unit `along` and `up`, half sizes.
    fn panel(&mut self, centre: Vec3, along: Vec3, up: Vec3, hw: f32, hh: f32, c: [f32; 4]) {
        let v = [
            centre - along * hw - up * hh,
            centre - along * hw + up * hh,
            centre + along * hw - up * hh,
            centre + along * hw + up * hh,
        ];
        self.quad(v, [[0.0; 2]; 4], [c; 4]);
    }

    /// A cylinder along `axis` (unit) of `radius`, `half_len`, 10 sides.
    fn cylinder(
        &mut self,
        centre: Vec3,
        axis: Vec3,
        radius: f32,
        half_len: f32,
        c: [f32; 4],
        rim: [f32; 4],
    ) {
        let side = axis.cross(Vec3::Y).normalize_or_zero();
        let up = side.cross(axis).normalize_or_zero();
        const N: usize = 10;
        let ring = |k: usize, r: f32| {
            let a = std::f32::consts::TAU * k as f32 / N as f32;
            (side * a.cos() + up * a.sin()) * r
        };
        for k in 0..N {
            let (r0, r1) = (ring(k, radius), ring(k + 1, radius));
            let (a, b) = (centre - axis * half_len, centre + axis * half_len);
            self.quad([a + r0, a + r1, b + r0, b + r1], [[0.0; 2]; 4], [c; 4]);
            // The rims (dark fan face) at both ends.
            let (i0, i1) = (ring(k, radius * 0.85), ring(k + 1, radius * 0.85));
            self.quad([a + i0, a + i1, a + r0, a + r1], [[0.0; 2]; 4], [rim; 4]);
            self.quad([b + i1, b + i0, b + r1, b + r0], [[0.0; 2]; 4], [rim; 4]);
        }
    }
}

fn grey(v: f32) -> [f32; 4] {
    [v, v, v, 1.0]
}

fn scale(c: [f32; 4], f: f32) -> [f32; 4] {
    [c[0] * f, c[1] * f, c[2] * f, c[3]]
}

/// The tube's wall and vault profile from the left foot over the crown
/// to the right foot: (lateral, height, colour key), the walls split at
/// the painted band.
fn vault_profile(half: f32, boxed: bool) -> Vec<(f32, f32)> {
    let (w, c) = (WALL_M as f32, CROWN_M as f32);
    let band = LIGHT_BAND_M as f32;
    let w = if boxed { BOX_ROOF_M as f32 } else { w };
    let mut p = vec![
        (-half, WALKWAY_M),
        (-half, band),
        (-half, band + 0.08),
        (-half, w),
    ];
    const ARCH: usize = 14;
    for k in 1..ARCH {
        if boxed {
            // A flat roof, split as the arch for the soot and the light.
            p.push((half * (-1.0 + 2.0 * k as f32 / ARCH as f32), w));
            continue;
        }
        let a = std::f32::consts::PI * (1.0 - k as f32 / ARCH as f32);
        p.push((half * a.cos(), w + (c - w) * a.sin()));
    }
    p.extend([
        (half, w),
        (half, band + 0.08),
        (half, band),
        (half, WALKWAY_M),
    ]);
    p
}

/// Colour of the vault at lateral `l`, height `h` (before light).
fn vault_colour(l: f32, h: f32, half: f32, road_half: f32) -> [f32; 4] {
    let band = LIGHT_BAND_M as f32;
    if h <= band + 0.01 {
        // The painted band, a little dirty at the foot.
        let v = surfaces::TUNNEL_BAND + 0.08 * (h / band);
        return [v, v * 0.99, v * 0.95, 1.0];
    }
    if h <= band + 0.09 {
        return [0.16, 0.16, 0.17, 1.0]; // the dark line over the band
    }
    // Concrete, darker towards the crown and over the lanes (soot).
    let up = ((h - band) / (CROWN_M as f32 - band)).clamp(0.0, 1.0);
    let over_lanes = (1.0 - (l.abs() / road_half.max(0.5)).min(1.0)).powf(0.7);
    let soot = 0.35 * up * up + 0.22 * over_lanes * up;
    let v = surfaces::TUNNEL_CONCRETE * (1.0 - soot);
    let _ = half;
    [v * 1.02, v, v * 0.96, 1.0]
}

/// Height of the tube's drawn ceiling above the road at lateral `l` (m):
/// the vault (or the box's flat roof) of [`vault_profile`] as meshed – its
/// chords, which lie a little under the true arch of
/// [`tn::roof_height`], so what hangs from it hangs from what is seen.
pub fn ceiling_height(l: f32, half: f32, boxed: bool) -> f32 {
    let prof = vault_profile(half, boxed);
    let l = l.clamp(-half, half);
    prof.windows(2)
        .filter(|w| (w[1].0 - w[0].0).abs() > 1e-6)
        .filter(|w| l >= w[0].0.min(w[1].0) && l <= w[0].0.max(w[1].0))
        .map(|w| {
            let t = (l - w[0].0) / (w[1].0 - w[0].0);
            w[0].1 + (w[1].1 - w[0].1) * t
        })
        .fold(f32::MIN, f32::max)
}

/// Gap between a lamp's top and the ceiling it is mounted on (m).
pub const LAMP_MOUNT_GAP_M: f32 = 0.02;
/// A lamp's half sizes (m): along the road, its body's height, across.
pub const LAMP_HALF_ALONG_M: f32 = 0.6;
pub const LAMP_HALF_THICK_M: f32 = 0.04;
pub const LAMP_HALF_ACROSS_M: f32 = 0.11;
/// Lamps under a gallery's roof every this many metres.
pub const GALLERY_LAMP_STEP_M: f64 = 15.0;

/// One tunnel lamp (a box): its centre and half-extent vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lamp {
    /// Distance along the axis and lateral offset from the road centre.
    pub s: f64,
    pub lateral: f32,
    pub centre: Vec3,
    /// Half extents: along the road (with its grade), up (out of the
    /// ceiling's face) and across (along the ceiling's slope).
    pub along: Vec3,
    pub up: Vec3,
    pub across: Vec3,
}

impl Lamp {
    /// The four corners of the face towards the ceiling.
    pub fn top_corners(&self) -> [Vec3; 4] {
        let t = self.centre + self.up;
        [
            t - self.along - self.across,
            t - self.along + self.across,
            t + self.along - self.across,
            t + self.along + self.across,
        ]
    }
}

/// The point of `axis` at `s` (interpolated).
pub(crate) fn axis_point_at(axis: &[AxisPoint], s: f64) -> AxisPoint {
    let i = axis.partition_point(|p| p.s < s).clamp(1, axis.len() - 1);
    let (a, b) = (axis[i - 1], axis[i]);
    let t = ((s - a.s) / (b.s - a.s).max(1e-9)).clamp(0.0, 1.0) as f32;
    AxisPoint {
        s,
        pos: a.pos.lerp(b.pos, t),
        right: a.right.lerp(b.right, t).normalize_or_zero(),
        width: a.width,
        lanes: a.lanes,
    }
}

/// A lamp at `s`, `l` (lateral) under a ceiling `ceiling(l)` (height
/// above the road): its top face's two edges across [`LAMP_MOUNT_GAP_M`]
/// under the ceiling, tilted with it (on the arch's slope over a lane),
/// along the road's grade.
fn mount_lamp(axis: &[AxisPoint], s: f64, l: f32, ceiling: &dyn Fn(f32) -> f32) -> Lamp {
    let p = axis_point_at(axis, s);
    let hw = LAMP_HALF_ACROSS_M;
    let (c0, c1) = (
        ceiling(l - hw) - LAMP_MOUNT_GAP_M,
        ceiling(l + hw) - LAMP_MOUNT_GAP_M,
    );
    // In the cross-section (lateral, height): the top face from (l − hw,
    // c0) to (l + hw, c1), its downward normal `nd`.
    let t = Vec2::new(2.0 * hw, c1 - c0).normalize();
    let nd = Vec2::new(t.y, -t.x);
    let r = Vec3::new(p.right.x, 0.0, p.right.y);
    let th = LAMP_HALF_THICK_M;
    let top = Vec2::new(l, (c0 + c1) / 2.0);
    let c = top + nd * th;
    // Along the road: from the axis behind to the axis ahead (grade, bend).
    let (pa, pb) = (
        axis_point_at(axis, s - f64::from(LAMP_HALF_ALONG_M)),
        axis_point_at(axis, s + f64::from(LAMP_HALF_ALONG_M)),
    );
    let along = (pb.pos - pa.pos).normalize_or_zero() * LAMP_HALF_ALONG_M;
    Lamp {
        s,
        lateral: l,
        centre: p.at(c.x, c.y),
        along,
        up: -(r * nd.x + Vec3::Y * nd.y) * th,
        across: r * hw + Vec3::Y * (c1 - c0) / 2.0,
    }
}

/// The lamps of a tunnel (spec 3.2 *Tunnels*, *Lamps over the road*):
/// on the ceiling of its bored and box sections ([`lamp_positions`]) and
/// under its galleries' roofs (every [`GALLERY_LAMP_STEP_M`]), one row
/// over the road's centre, or one over each lane's centre
/// ([`AxisPoint::lamp_rows`]), following the road's centreline.
pub fn tunnel_lamps(axis: &[AxisPoint], sections: &[tn::Section]) -> Vec<Lamp> {
    let mut out = Vec::new();
    if axis.len() < 2 {
        return out;
    }
    for sec in sections {
        let positions: Vec<f64> = match sec.kind {
            SectionKind::Bored | SectionKind::Box => lamp_positions(sec.from, sec.to),
            SectionKind::Gallery { .. } => {
                let k0 = (sec.from / GALLERY_LAMP_STEP_M).ceil() as i64;
                let k1 = (sec.to / GALLERY_LAMP_STEP_M).floor() as i64;
                (k0..=k1)
                    .map(|k| k as f64 * GALLERY_LAMP_STEP_M)
                    .filter(|&s| s > sec.from + 1.0 && s < sec.to - 1.0)
                    .collect()
            }
            SectionKind::Open => continue,
        };
        // The ceiling's height above the road at lateral `l`.
        let ceiling = |l: f32, half: f32| match sec.kind {
            SectionKind::Gallery { .. } => GALLERY_ROOF_M as f32,
            kind => ceiling_height(l, half, kind == SectionKind::Box),
        };
        for s in positions {
            let p = axis_point_at(axis, s);
            let half = p.half();
            for l in p.lamp_rows() {
                out.push(mount_lamp(axis, s, l, &|x| ceiling(x, half)));
            }
        }
    }
    out
}

/// Light across the tube at lateral `l` (factor): full under a lamp row,
/// a little less towards the walls.
fn row_light(l: f32, rows: &[f32], half: f32) -> f32 {
    let d = rows.iter().map(|r| (l - r).abs()).fold(f32::MAX, f32::min);
    1.0 - 0.12 * (d / half.max(0.5)).min(1.0)
}

/// Builds the meshes of one tunnel: its axis points (every
/// [`tn::STEP_M`], from the edge's start) and its sections.
pub fn tunnel_meshes(axis: &[AxisPoint], sections: &[tn::Section], seed: u64) -> TunnelMeshes {
    tunnel_meshes_with(axis, sections, seed, [true, true], false)
}

/// [`tunnel_meshes_at`] without the terrain round it: a frame at every
/// open end of a roofed stretch, no walls in front. `portals` says whether
/// each end of the axis is one (false where the tunnel goes on in the next
/// edge of the graph: no frame inside the hill). `roads_drawn`: the package
/// draws the road of the open and gallery stretches as road strips
/// (`ocw_world::tunnels::surface_strips`, with the road meshes and
/// materials of the road they continue): no road surface of our own there,
/// only the gallery's structure.
pub fn tunnel_meshes_with(
    axis: &[AxisPoint],
    sections: &[tn::Section],
    seed: u64,
    portals: [bool; 2],
    roads_drawn: bool,
) -> TunnelMeshes {
    let mouths = plain_mouths(axis, sections, portals);
    tunnel_meshes_at(axis, sections, seed, &mouths, &[], roads_drawn)
}

/// The mouths of a tunnel with no terrain known: only their planes.
fn plain_mouths(axis: &[AxisPoint], sections: &[tn::Section], portals: [bool; 2]) -> Vec<Mouth> {
    let mut out = Vec::new();
    if axis.len() < 2 {
        return out;
    }
    let total = axis.last().map_or(0.0, |a| a.s);
    for (i, k) in sections.iter().enumerate().filter(|(_, k)| roofed(k.kind)) {
        for (sign, at) in [(-1.0, k.from), (1.0, k.to)] {
            let beside = if sign < 0.0 {
                i.checked_sub(1).map(|j| sections[j])
            } else {
                sections.get(i + 1).copied()
            };
            if beside.is_some_and(|b| roofed(b.kind))
                || (beside.is_none() && !portals[usize::from(sign > 0.0)])
            {
                continue;
            }
            let s = (at + sign * COLLAR_M).clamp(0.0, total);
            out.push(Mouth {
                s,
                out: sign,
                kind: k.kind,
                beyond: beside.map_or(SectionKind::Open, |b| b.kind),
                road: Vec::new(),
                on_road: 0,
                others: Vec::new(),
            });
        }
    }
    out
}

/// The meshes of a tunnel in its terrain: its axis, its `sections`, its
/// `mouths` with the road and the ground in front of them
/// ([`ocw_world::tunnels::mouth`]) and the axis `samples` (where little or
/// no ground covers the tube, its outside is drawn). The lining ends
/// exactly in the portal's plane, the frame stands on it, and in front of
/// it the floor reaches from the road to the walls that hold the ground
/// back (spec 3.2 *Tunnels*, *The portals close*, 2026-12-24).
pub fn tunnel_meshes_at(
    axis: &[AxisPoint],
    sections: &[tn::Section],
    seed: u64,
    mouths: &[Mouth],
    samples: &[AxisSample],
    roads_drawn: bool,
) -> TunnelMeshes {
    let (mut out, frames) = tunnel_parts(axis, sections, seed, mouths, samples, roads_drawn);
    frames.into_iter().for_each(|f| out.lit.append(f.mesh));
    out
}

/// A portal's frame, apart from the rest: other tubes cut it.
pub(crate) struct Frame {
    pub mesh: MeshArrays,
    /// The road under it (m).
    pub road_y: f32,
}

impl Frame {
    /// Only what stands: where another tube took a frame's feet, the piece of
    /// its arch between them hung in the air (Tenerife, 2026-12-29).
    pub fn standing(mut self) -> MeshArrays {
        // What has a corner in common is one piece.
        const SAME_M: f32 = 0.01;
        const FOOT_AT_MOST_M: f32 = 1.0;
        let m = &self.mesh;
        let at = |i: u32| Vec3::from(m.positions[i as usize]);
        let (tris, _) = m.indices.as_chunks::<3>();
        let mut stands: Vec<bool> = (tris.iter())
            .map(|t| t.iter().any(|&i| at(i).y < self.road_y + FOOT_AT_MOST_M))
            .collect();
        let mut open: Vec<usize> = (0..tris.len()).filter(|&k| stands[k]).collect();
        while let Some(k) = open.pop() {
            let near = |i: &u32| {
                let p = at(*i);
                (tris[k].iter()).any(|&j| at(j).distance_squared(p) < SAME_M * SAME_M)
            };
            for (o, t) in tris.iter().enumerate() {
                if !stands[o] && t.iter().any(near) {
                    stands[o] = true;
                    open.push(o);
                }
            }
        }
        let left = tris.iter().zip(&stands).filter(|(_, s)| **s);
        self.mesh.indices = left.flat_map(|(t, _)| *t).collect();
        self.mesh
    }
}

/// [`tunnel_meshes_at`] with the portals' frames apart.
pub(crate) fn tunnel_parts(
    axis: &[AxisPoint],
    sections: &[tn::Section],
    seed: u64,
    mouths: &[Mouth],
    samples: &[AxisSample],
    roads_drawn: bool,
) -> (TunnelMeshes, Vec<Frame>) {
    let mut out = TunnelMeshes::default();
    let mut frames = Vec::new();
    if axis.len() < 2 {
        return (out, frames);
    }
    let kind_at = |s: f64| {
        sections
            .iter()
            .find(|k| s >= k.from - 1e-6 && s <= k.to + 1e-6)
            .map_or(SectionKind::Open, |k| k.kind)
    };
    // Points of the axis exactly where a stretch ends and where a portal
    // stands: the lining was made of whole 2 m pieces, and ended up to a
    // metre before its frame (the Steg tunnel, 2026-12-24).
    let axis = &split_axis(
        axis,
        sections
            .iter()
            .flat_map(|k| [k.from, k.to])
            .chain(mouths.iter().map(|m| m.s)),
    )[..];
    // Roofed stretches (bored tubes, boxes) with their collars (into the
    // next section).
    let bored: Vec<(f64, f64, bool)> = sections
        .iter()
        .filter(|k| roofed(k.kind))
        .map(|k| (k.from, k.to, k.kind == SectionKind::Box))
        .collect();
    let in_tube = |s: f64| {
        bored
            .iter()
            .find(|&&(a, b, _)| s >= a - 1e-6 && s <= b + 1e-6)
            .or_else(|| {
                bored
                    .iter()
                    .find(|&&(a, b, _)| s >= a - COLLAR_M - 1e-6 && s <= b + COLLAR_M + 1e-6)
            })
            .map(|&(_, _, boxed)| boxed)
    };
    let lamps: Vec<f64> = bored
        .iter()
        .flat_map(|&(a, b, _)| lamp_positions(a, b))
        .collect();
    for w in axis.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mid = (a.s + b.s) / 2.0;
        if let Some(boxed) = in_tube(mid) {
            tube_segment(&mut out, a, b, &lamps, seed, boxed);
            if bare(samples, a.s, b.s, boxed) {
                shell_segment(&mut out.lit, &a, &b, boxed, seed);
            }
        } else {
            match kind_at(mid) {
                SectionKind::Gallery { hill_right } => {
                    gallery_segment(&mut out, a, b, hill_right, seed, !roads_drawn);
                    gallery_foot(&mut out.lit, a, b, hill_right, seed, samples);
                }
                _ if roads_drawn => {}
                _ => open_segment(&mut out, a, b),
            }
        }
    }
    let point_at = |s: f64| axis_point_at(axis, s);
    // Fittings along the roofed stretches.
    for &(from, to, boxed) in &bored {
        let len = to - from;
        let mut fit = Builder {
            m: &mut out.fittings,
        };
        // The cable tray along the vault over the left walkway (clear of
        // the lamp rows over the lanes).
        let mut s = from;
        while s < to {
            let e = (s + tn::STEP_M * 4.0).min(to);
            let (p, q) = (point_at(s), point_at(e));
            let l = -(p.half() - tn::SIDE_M as f32 / 2.0);
            let h = ceiling_height(l, p.half(), boxed) - 0.18;
            let c = (p.at(l, h) + q.at(l, h)) / 2.0;
            let ax = (q.at(l, h) - p.at(l, h)) / 2.0;
            let r = Vec3::new(p.right.x, 0.0, p.right.y);
            fit.cuboid(c, ax, Vec3::Y * 0.06, r * 0.16, grey(0.12));
            s = e;
        }
        // Jet fans in long tunnels, in pairs under the crown.
        if len >= FAN_MIN_TUNNEL_M && !boxed {
            let mut s = from + 100.0;
            while s < to - 100.0 {
                let p = point_at(s);
                for side in [-1.0f32, 1.0] {
                    let l = side * 0.42 * p.half();
                    let h = ceiling_height(l, p.half(), false) - 0.95;
                    fit.cylinder(p.at(l, h), p.forward(), 0.55, 1.8, grey(0.36), grey(0.06));
                }
                s += FAN_STEP_M;
            }
        }
        // Emergency niches (dark recesses) on the right wall.
        let mut s = from + NICHE_STEP_M / 2.0;
        while s < to - 20.0 {
            let p = point_at(s);
            let c = p.at(p.half() - 0.02, WALKWAY_M + 1.1);
            fit.panel(c, p.forward(), Vec3::Y, 0.7, 1.05, grey(0.09));
            s += NICHE_STEP_M;
        }
        // Glowing: SOS signs over the niches, reflectors (the lamps
        // below, with the galleries').
        let mut glow = Builder { m: &mut out.glow };
        let mut s = from + NICHE_STEP_M / 2.0;
        while s < to - 20.0 {
            let p = point_at(s);
            let c = p.at(p.half() - 0.04, WALKWAY_M + 2.55);
            glow.panel(c, p.forward(), Vec3::Y, 0.32, 0.2, [0.55, 0.78, 1.0, 1.0]);
            s += NICHE_STEP_M;
        }
        let mut s = from + REFLECTOR_STEP_M / 2.0;
        while s < to {
            let p = point_at(s);
            for side in [-1.0f32, 1.0] {
                let c = p.at(side * (p.half() - 0.03), WALKWAY_M + 0.75);
                glow.panel(c, p.forward(), Vec3::Y, 0.06, 0.06, [0.95, 0.55, 0.12, 1.0]);
            }
            s += REFLECTOR_STEP_M;
        }
        // Where a tube meets a box inside, a bulkhead closes the arch over
        // the box's roof.
        for at in [from, to] {
            let meets = |k: &tn::Section| {
                k.kind == SectionKind::Box
                    && ((k.from - at).abs() < 1e-6 || (k.to - at).abs() < 1e-6)
            };
            if !boxed && sections.iter().any(meets) {
                bulkhead(&mut out.fittings, &point_at(at));
            }
        }
    }
    for m in mouths {
        portal(&mut out.lit, &mut frames, axis, m, seed);
    }
    // The lamps on the ceilings, over the road's centre or its lanes.
    let mut glow = Builder { m: &mut out.glow };
    for lamp in tunnel_lamps(axis, sections) {
        glow.cuboid(
            lamp.centre,
            lamp.along,
            lamp.up,
            lamp.across,
            [1.0, 0.88, 0.66, 1.0],
        );
    }
    (out, frames)
}

/// The road surface across a segment from `a` to `b`, lanes, kerbs and
/// walkways to `half`, with markings; `light` per end scales the
/// colours. `sunlit`: the lit mesh of galleries and open stretches, whose
/// asphalt matches the package's roads in daylight (the tube's unlit
/// asphalt is darker: the lamps' pools are baked into it).
/// The asphalt of the sunlit road pieces (vertex colour, linear; times the
/// texture's grain): as light as the package's asphalt roads in daylight,
/// so an open stretch or a gallery floor does not show as a dark patch on
/// the road (the Arcalís video, 2026-11-28).
pub const SUNLIT_ASPHALT: [f32; 4] = [0.8, 0.8, 0.82, 1.0];

fn road_surface(
    m: &mut MeshArrays,
    a: AxisPoint,
    b: AxisPoint,
    half: f32,
    light: [f32; 2],
    walkway: bool,
    sunlit: bool,
) {
    let rh = (a.width / 2.0) as f32;
    let asphalt = if sunlit {
        SUNLIT_ASPHALT
    } else {
        [0.11, 0.11, 0.115, 1.0]
    };
    let kerb = grey(0.42);
    let mut bl = Builder { m };
    let strip = |bl: &mut Builder, l0: f32, h0: f32, l1: f32, h1: f32, c: [f32; 4]| {
        // From right to left, so the normal faces up.
        let v = [a.at(l1, h1), a.at(l0, h0), b.at(l1, h1), b.at(l0, h0)];
        let tm = TEX_REPEAT_M;
        // Across in metres (height on the kerbs' faces, so they are not
        // smeared).
        let (v0, v1) = (l0 + h0, l1 + h1);
        // In the sun: one column of the texture (its grain across, no
        // vault joint every 4 m across the road).
        let (ua, ub) = if sunlit {
            (0.5, 0.5)
        } else {
            (a.s as f32 / tm, b.s as f32 / tm)
        };
        let uv = [[ua, v1 / tm], [ua, v0 / tm], [ub, v1 / tm], [ub, v0 / tm]];
        let (ca, cb) = (scale(c, light[0]), scale(c, light[1]));
        bl.quad(v, uv, [ca, ca, cb, cb]);
    };
    strip(&mut bl, -rh, 0.0, rh, 0.0, asphalt);
    if walkway {
        let wk = WALKWAY_M;
        // No walkway while sidewalks are off (`road_dress::SIDEWALKS_ENABLED`,
        // spec 4.8.10 W2d): the floor beside the carriageway to the walls
        // is a flush asphalt shoulder, the edge lines mark the road.
        let walk = if ocw_world::road_dress::SIDEWALKS_ENABLED {
            kerb
        } else {
            asphalt
        };
        strip(&mut bl, -half, wk, -rh, wk, walk);
        if wk > 0.0 {
            // The kerb faces (none while kerbs are off, spec 4.8.10 W2d).
            strip(&mut bl, -rh, wk, -rh, 0.0, kerb);
            strip(&mut bl, rh, 0.0, rh, wk, kerb);
        }
        strip(&mut bl, rh, wk, half, wk, walk);
    } else {
        // Skirts down to the terrain laid 0.3 m below the road.
        strip(&mut bl, -rh - 0.3, -0.5, -rh, 0.0, kerb);
        strip(&mut bl, rh, 0.0, rh + 0.3, -0.5, kerb);
    }
    // Markings: edge lines, dashed lines between the lanes (the lamp
    // rows hang over the lanes' centres).
    let white = [0.82, 0.82, 0.80, 1.0];
    let lift = 0.006;
    for l in [-rh + 0.3, rh - 0.3] {
        strip(&mut bl, l - 0.075, lift, l + 0.075, lift, white);
    }
    let lanes = a.lane_count();
    if lanes >= 2 && (a.s / 9.0).fract() < 0.34 {
        let w = (a.width / f64::from(lanes)) as f32;
        for k in 1..lanes {
            let l = -rh + w * f32::from(k);
            strip(&mut bl, l - 0.06, lift, l + 0.06, lift, white);
        }
    }
}

fn tube_segment(
    out: &mut TunnelMeshes,
    a: AxisPoint,
    b: AxisPoint,
    lamps: &[f64],
    seed: u64,
    boxed: bool,
) {
    let half = a.half();
    let rh = (a.width / 2.0) as f32;
    let light = |s: f64| {
        let pool = lamp_light(s, lamps);
        let slow = 0.9 + 0.1 * noise1(s / 7.0, seed);
        (0.42 + 0.58 * pool) * slow
    };
    let (la, lb) = (light(a.s), light(b.s));
    // Floor and markings (light pools on the road a little stronger).
    road_surface(
        &mut out.tube,
        a,
        b,
        half,
        [0.35 + 0.75 * (la - 0.42), 0.35 + 0.75 * (lb - 0.42)],
        true,
        false,
    );
    // Walls and vault.
    let prof = vault_profile(half, boxed);
    let mut arc = vec![0.0f32];
    for w in prof.windows(2) {
        let d = (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1);
        arc.push(arc.last().copied().unwrap_or(0.0) + d);
    }
    let tm = TEX_REPEAT_M;
    let mut bl = Builder { m: &mut out.tube };
    for k in 0..prof.len() - 1 {
        let ((l0, h0), (l1, h1)) = (prof[k], prof[k + 1]);
        // The band's line is its own colour; elsewhere per vertex.
        let c0 = vault_colour(l0, h0, half, rh);
        let mut c1 = vault_colour(l1, h1, half, rh);
        let mut c0b = c0;
        if (h0 - (LIGHT_BAND_M as f32)).abs() < 0.01 && (h1 - h0) > 0.05 && l0 == l1 {
            c0b = [0.16, 0.16, 0.17, 1.0];
            c1 = c0b;
        }
        if (h1 - (LIGHT_BAND_M as f32)).abs() < 0.01 && (h0 - h1) > 0.05 && l0 == l1 {
            c1 = [0.16, 0.16, 0.17, 1.0];
            c0b = c1;
        }
        // Light: most under the lamp rows (over the lanes), a little
        // less towards the walls.
        let rows = a.lamp_rows();
        let side = |l: f32| row_light(l, &rows, half);
        let v = [a.at(l0, h0), a.at(l1, h1), b.at(l0, h0), b.at(l1, h1)];
        let uv = [
            [a.s as f32 / tm, arc[k] / tm],
            [a.s as f32 / tm, arc[k + 1] / tm],
            [b.s as f32 / tm, arc[k] / tm],
            [b.s as f32 / tm, arc[k + 1] / tm],
        ];
        bl.quad(
            v,
            uv,
            [
                scale(c0b, la * side(l0)),
                scale(c1, la * side(l1)),
                scale(c0b, lb * side(l0)),
                scale(c1, lb * side(l1)),
            ],
        );
    }
}

/// The galleries' concrete (vertex colour, linear, times the texture's
/// grain): as light as the tube's painted lower band.
pub const GALLERY_CONCRETE: f32 = surfaces::GALLERY_CONCRETE;
/// The soot near the slab's valley edge and on its edge face (factor).
pub const GALLERY_EDGE_SOOT: f32 = 0.66;

fn gallery_segment(
    out: &mut TunnelMeshes,
    a: AxisPoint,
    b: AxisPoint,
    hill_right: bool,
    seed: u64,
    road: bool,
) {
    let half = a.half();
    if road {
        road_surface(&mut out.lit, a, b, half, [1.0, 1.0], true, true);
    }
    let sg: f32 = if hill_right { 1.0 } else { -1.0 };
    let roof = GALLERY_ROOF_M as f32;
    let slab = GALLERY_SLAB_M as f32;
    // Light weathered concrete like the tube's painted band (it was a dark
    // grey slab from above), soot only near the slab's edges.
    let concrete = |s: f64| {
        let v = GALLERY_CONCRETE * (0.9 + 0.1 * noise1(s / 9.0, seed));
        [v * 1.02, v, v * 0.95, 1.0]
    };
    let (ca, cb) = (concrete(a.s), concrete(b.s));
    let tm = TEX_REPEAT_M;
    let mut bl = Builder { m: &mut out.lit };
    let face = |bl: &mut Builder, l0: f32, h0: f32, l1: f32, h1: f32, f: f32| {
        let v = [a.at(l0, h0), a.at(l1, h1), b.at(l0, h0), b.at(l1, h1)];
        let uv = [
            [a.s as f32 / tm, (h0 + l0) / tm],
            [a.s as f32 / tm, (h1 + l1) / tm],
            [b.s as f32 / tm, (h0 + l0) / tm],
            [b.s as f32 / tm, (h1 + l1) / tm],
        ];
        // The wall's top takes its light from lower down, not through the
        // roof ([`crate::tunnel_material::LOWER_M`]).
        let wall = l0 == l1 && h0.min(h1) < roof;
        let lit = |c: [f32; 4], h: f32| {
            let low = wall && h == roof;
            let c = scale(c, f);
            [c[0], c[1], c[2], if low { 0.0 } else { 1.0 }]
        };
        bl.quad(v, uv, [lit(ca, h0), lit(ca, h1), lit(cb, h0), lit(cb, h1)]);
    };
    // The hill-side wall (inner face) and the slab: underside, edge, top.
    let wall = sg * half;
    let valley = -sg * (half + 0.6);
    // Inner faces run from the road side outwards so the normal faces in.
    // The wall's foot: on the walkway, or into the ground beside the
    // package's road strip.
    let foot = if road { WALKWAY_M } else { -0.3 };
    if hill_right {
        face(&mut bl, wall, foot, wall, roof, 0.95);
        face(&mut bl, wall, roof, valley, roof, 0.7);
        face(
            &mut bl,
            valley,
            roof,
            valley,
            roof + slab,
            GALLERY_EDGE_SOOT,
        );
        let (t0, t1) = (valley, wall + 0.4);
        face(
            &mut bl,
            t0,
            roof + slab,
            t0 + 0.5,
            roof + slab,
            GALLERY_EDGE_SOOT,
        );
        face(&mut bl, t0 + 0.5, roof + slab, t1 - 0.4, roof + slab, 1.0);
        face(&mut bl, t1 - 0.4, roof + slab, t1, roof + slab, 0.85);
    } else {
        face(&mut bl, wall, roof, wall, foot, 0.95);
        face(&mut bl, valley, roof, wall, roof, 0.7);
        face(
            &mut bl,
            valley,
            roof + slab,
            valley,
            roof,
            GALLERY_EDGE_SOOT,
        );
        let (t0, t1) = (wall - 0.4, valley);
        face(&mut bl, t0, roof + slab, t0 + 0.4, roof + slab, 0.85);
        face(&mut bl, t0 + 0.4, roof + slab, t1 - 0.5, roof + slab, 1.0);
        face(
            &mut bl,
            t1 - 0.5,
            roof + slab,
            t1,
            roof + slab,
            GALLERY_EDGE_SOOT,
        );
    }
    // Pillars and the parapet on the valley side.
    let pl = -sg * (half - 0.1);
    let r = Vec3::new(a.right.x, 0.0, a.right.y);
    let step = GALLERY_PILLAR_STEP_M;
    let ka = (a.s / step).floor();
    let kb = (b.s / step).floor();
    if kb > ka {
        let s = kb * step;
        let t = ((s - a.s) / (b.s - a.s).max(1e-9)) as f32;
        let p = AxisPoint {
            s,
            pos: a.pos.lerp(b.pos, t),
            ..a
        };
        let c = p.at(pl, roof / 2.0);
        bl.cuboid(
            c,
            p.forward() * 0.3,
            Vec3::Y * (roof / 2.0),
            r * 0.3,
            scale(ca, 0.92),
        );
    }
    let par = (b.pos - a.pos) / 2.0;
    let c = (a.at(pl, 0.55) + b.at(pl, 0.55)) / 2.0;
    bl.cuboid(c, par, Vec3::Y * 0.45, r * 0.15, scale(ca, 0.85));
    // The lamps under the slab: [`tunnel_lamps`].
}

/// What closes a gallery to the ground: the floor from the road's edges to
/// the wall and the parapet, and on the valley side a wall from under the
/// road up to the parapet, higher where the ground beside it lies higher –
/// it is cut away inside the gallery, so without them the hill was open
/// there (2026-12-24).
fn gallery_foot(
    m: &mut MeshArrays,
    a: AxisPoint,
    b: AxisPoint,
    hill_right: bool,
    seed: u64,
    samples: &[AxisSample],
) {
    let v = GALLERY_CONCRETE * 0.85 * (0.9 + 0.1 * noise1(a.s / 9.0, seed));
    let c = [[v * 1.02, v, v * 0.95, 1.0]; 4];
    let tm = TEX_REPEAT_M;
    let u = [a.s as f32 / tm, b.s as f32 / tm];
    let mut bl = Builder { m };
    let mut face = |a: [Vec3; 2], b: [Vec3; 2]| {
        let w = a[0].distance(a[1]).max(b[0].distance(b[1])) / tm;
        let uv = [[u[0], 0.0], [u[0], w], [u[1], 0.0], [u[1], w]];
        bl.quad([a[0], a[1], b[0], b[1]], uv, c);
    };
    // Just under the floor of a tube's frame that stands in the gallery.
    let y = -APRON_DROP_M - 0.003;
    let half = a.half();
    let rh = (a.width / 2.0) as f32 - 0.05;
    for (r, l) in [(half, rh), (-rh, -half)] {
        face([a.at(r, y), a.at(l, y)], [b.at(r, y), b.at(l, y)]);
    }
    let sg: f32 = if hill_right { -1.0 } else { 1.0 };
    let (inner, outer) = (sg * (half - 0.25), sg * (half + 0.05));
    let top = |p: &AxisPoint| {
        let g = over_at(samples, p.s, sg * half).max(over_at(samples, p.s, sg * (half + 0.3)));
        (g + WING_WALL_OVER_M).clamp(PARAPET_FOOT_M, GALLERY_ROOF_M as f32)
    };
    let ring = |p: &AxisPoint| {
        let t = top(p);
        [
            p.at(inner, -FOOT_M),
            p.at(inner, t),
            p.at(outer, t),
            p.at(outer, -FOOT_M),
        ]
    };
    let (ra, rb) = (ring(&a), ring(&b));
    for k in 0..3 {
        let (p, q) = if sg < 0.0 { (k + 1, k) } else { (k, k + 1) };
        face([ra[q], ra[p]], [rb[q], rb[p]]);
    }
}

/// The parapet of a gallery begins this high over the road (m).
const PARAPET_FOOT_M: f32 = 0.11;

/// The ground over the road (m) at `s`, `l` metres beside its centre, from
/// the axis `samples` (none: under it).
fn over_at(samples: &[AxisSample], s: f64, l: f32) -> f32 {
    let i = samples.partition_point(|x| x.s < s);
    let at = |i: usize| samples.get(i).or(samples.last());
    let (Some(a), Some(b)) = (at(i.saturating_sub(1)), at(i)) else {
        return -1.0;
    };
    let t = ((s - a.s) / (b.s - a.s).max(1e-9)).clamp(0.0, 1.0) as f32;
    ground_over(a, l) * (1.0 - t) + ground_over(b, l) * t
}

fn open_segment(out: &mut TunnelMeshes, a: AxisPoint, b: AxisPoint) {
    road_surface(&mut out.lit, a, b, a.half(), [1.0, 1.0], false, true);
}

/// `axis` with points at every one of `at` inside it.
fn split_axis(axis: &[AxisPoint], at: impl Iterator<Item = f64>) -> Vec<AxisPoint> {
    let mut out = axis.to_vec();
    let (Some(first), Some(last)) = (axis.first(), axis.last()) else {
        return out;
    };
    for s in at {
        let near = |p: &AxisPoint| (p.s - s).abs() < 1e-6;
        if s > first.s && s < last.s && !out.iter().any(near) {
            out.push(axis_point_at(axis, s));
        }
    }
    out.sort_by(|a, b| a.s.total_cmp(&b.s));
    out
}

/// Whether little ground (or none) lies over the tube between `a` and `b`
/// (its outside shows, or nearly).
fn bare(samples: &[AxisSample], a: f64, b: f64, boxed: bool) -> bool {
    samples
        .iter()
        .filter(|x| x.s >= a - tn::STEP_M && x.s <= b + tn::STEP_M)
        .any(|x| {
            let c = if boxed { x.box_cover() } else { x.roof_cover() };
            c < SHELL_COVER_M
        })
}

/// The tube's outside is drawn where less ground than this covers it (m).
const SHELL_COVER_M: f64 = 0.5;
/// The tube's outside lies this far outside its inside (m): just over the
/// terrain's cut, so that it does not stand up through a road on the tunnel.
pub(crate) const SHELL_M: f32 = 0.06;
/// How deep walls, frames and floors in front of a portal reach below the
/// road (m).
const FOOT_M: f32 = 0.6;
/// The thickness of the walls that hold the ground back in front of a
/// portal (m).
pub const WING_WALL_T_M: f32 = 0.3;
/// They stand this much higher than the ground behind them (m).
pub const WING_WALL_OVER_M: f32 = 0.35;
/// And at least this much, also where another way runs (m).
const OVER_MIN_M: f32 = 0.1;
/// The floor beside the road in front of a portal lies this much lower than
/// the road's surface (m: two surfaces at one height flicker).
const APRON_DROP_M: f32 = 0.015;
/// The front edge of the lining's floor reaches this far down (m).
const EDGE_M: f32 = 0.1;

/// The tube's outside: the lining's outer face, in daylight.
fn shell_segment(m: &mut MeshArrays, a: &AxisPoint, b: &AxisPoint, boxed: bool, seed: u64) {
    let v = GALLERY_CONCRETE * 0.9 * (0.9 + 0.1 * noise1(a.s / 7.0, seed));
    let c = [v * 1.02, v, v * 0.95, 1.0];
    let (ring_a, ring_b) = (
        outer_profile(a.half(), SHELL_M, boxed),
        outer_profile(b.half(), SHELL_M, boxed),
    );
    let tm = TEX_REPEAT_M;
    let mut bl = Builder { m };
    for k in 0..ring_a.len() - 1 {
        // From right to left, so the faces look out.
        let ((l0, h0), (l1, h1)) = (ring_a[k + 1], ring_a[k]);
        let ((p0, g0), (p1, g1)) = (ring_b[k + 1], ring_b[k]);
        let uv = [
            [a.s as f32 / tm, (l0 + h0) / tm],
            [a.s as f32 / tm, (l1 + h1) / tm],
            [b.s as f32 / tm, (l0 + h0) / tm],
            [b.s as f32 / tm, (l1 + h1) / tm],
        ];
        bl.quad(
            [a.at(l0, h0), a.at(l1, h1), b.at(p0, g0), b.at(p1, g1)],
            uv,
            [c; 4],
        );
    }
}

/// [`vault_profile`] `by` metres farther out, down to [`FOOT_M`] below the
/// road.
pub(crate) fn outer_profile(half: f32, by: f32, boxed: bool) -> Vec<(f32, f32)> {
    let mut p: Vec<(f32, f32)> = vault_profile(half, boxed)
        .into_iter()
        .map(|(l, h)| (l * (half + by) / half, h))
        .collect();
    let wall = if boxed { BOX_ROOF_M } else { WALL_M } as f32;
    for q in &mut p {
        if boxed && q.1 >= wall {
            q.1 += by;
        } else if q.1 > wall {
            let rise = (CROWN_M - WALL_M) as f32;
            q.1 = wall + (q.1 - wall) * (rise + by) / rise;
        }
    }
    p.insert(0, (-half - by, -FOOT_M));
    p.push((half + by, -FOOT_M));
    p
}

/// The ground over the road (m) `l` metres beside the centre of `x`, from
/// its probes.
fn ground_over(x: &AxisSample, l: f32) -> f32 {
    let h = x.half as f32;
    let beside = h + tn::SIDE_PROBE_M as f32;
    let pts = [
        (-beside, x.side[0] as f32),
        (-h, x.over(0) as f32),
        (-h / 2.0, x.over(1) as f32),
        (0.0, x.over(2) as f32),
        (h / 2.0, x.over(3) as f32),
        (h, x.over(4) as f32),
        (beside, x.side[1] as f32),
    ];
    let i = pts.partition_point(|p| p.0 < l).clamp(1, pts.len() - 1);
    let (a, b) = (pts[i - 1], pts[i]);
    a.1 + (b.1 - a.1) * ((l - a.0) / (b.0 - a.0)).clamp(0.0, 1.0)
}

/// A place in front of a portal: the road there and the ground over it at
/// any offset.
struct Station {
    at: AxisPoint,
    /// So far in front of the portal (m).
    s: f64,
    ground: [(AxisSample, f32); 2],
    /// A road is drawn up to here.
    road: bool,
    /// The floor lies so far under the road's surface (m).
    drop: f32,
    /// No wall is higher than this over the road (left, right: another way
    /// runs there), but for the ground it holds back.
    limit: [f32; 2],
}

impl Station {
    fn over(&self, l: f32) -> f32 {
        self.ground.iter().map(|(x, w)| ground_over(x, l) * w).sum()
    }

    /// The highest ground the wall holds back there: before a portal on a
    /// steep slope the ground falls so far within a metre that between the
    /// plane and the next station it would be no ground to hold (a crack
    /// beside the frame, Tenerife 2026-12-28).
    fn beside(&self, l: f32) -> f32 {
        (self.ground.iter().filter(|(_, w)| *w > 0.0))
            .map(|(x, _)| ground_over(x, l))
            .fold(f32::NEG_INFINITY, f32::max)
    }

    /// From where beside the middle the floor is drawn: the road's edge, or
    /// the middle where there is no road.
    fn edge(&self) -> f32 {
        if self.road {
            (self.at.width / 2.0) as f32 - 0.05
        } else {
            0.0
        }
    }

    /// The top of the wall beside the road on `side`, over the road: a
    /// little over the ground behind it, or no wall (just under the floor)
    /// where the ground lies lower than the road.
    fn wall_top(&self, side: f32) -> f32 {
        let h = self.at.half();
        let at = self.beside(side * h);
        let g = at.max(self.beside(side * (h + WING_WALL_T_M)));
        if g > 0.0 {
            // Higher where the ground behind it climbs steeply.
            let slope = (at - self.beside(side * h / 2.0)).max(0.0) / (h / 2.0);
            let limit = self.limit[usize::from(side > 0.0)].max(g + OVER_MIN_M);
            (g + WING_WALL_OVER_M + slope * WING_WALL_T_M).min(limit)
        } else {
            -self.drop
        }
    }
}

/// The road at sample `x` in front of a portal (its forward out of the
/// tunnel).
fn road_point(x: &AxisSample) -> AxisPoint {
    AxisPoint::from_sample(
        x,
        (x.half - tn::SIDE_M) * 2.0,
        0,
        crate::ROAD_SURFACE_LIFT_M,
    )
}

/// A portal: the frame on the lining's end, the wall over it up to the
/// ground, and in front of it the floor from the road's edges to the walls
/// that hold the ground back, as far as it lies over the road. Nothing of it
/// stands within the tube's width.
fn portal(
    m: &mut MeshArrays,
    frames: &mut Vec<Frame>,
    axis: &[AxisPoint],
    mouth: &Mouth,
    seed: u64,
) {
    let tube = roofed(mouth.kind);
    let boxed = mouth.kind == SectionKind::Box;
    // The lining's own end, turned to look out.
    let mut plane = axis_point_at(axis, mouth.s);
    if mouth.out < 0.0 {
        plane.right = -plane.right;
    }
    if tube {
        let mut mesh = MeshArrays::default();
        portal_frame(&mut mesh, &plane, mouth.s as f32, boxed);
        frames.push(Frame {
            mesh,
            road_y: plane.pos.y,
        });
    }
    let (Some(&x0), Some(&x1)) = (mouth.road.first(), mouth.road.get(1)) else {
        return;
    };
    let depth = if tube { tn::FRAME_M as f32 } else { 0.0 };
    let t = depth / (x1.s - x0.s).max(1e-6) as f32;
    let mut front = plane;
    front.pos += plane.forward() * depth;
    front.pos.y += (x1.road_y - x0.road_y) as f32 * t;
    let drop = |s: f64| APRON_DROP_M + mouth.floor_drop(s) as f32;
    let limit = |x: &AxisSample| {
        [-1.0, 1.0].map(|side| {
            let at = |t: f64| mouth.top_limit(x.at(side * (x.half + t)), x.road_y);
            at(0.0).min(at(f64::from(WING_WALL_T_M))) as f32
        })
    };
    let mut stations = vec![Station {
        limit: limit(&x0),
        s: f64::from(depth),
        at: front,
        ground: [(x0, 1.0 - t), (x1, t)],
        road: true,
        drop: drop(f64::from(depth)),
    }];
    // At least a step, so that the floor closes to the ground.
    let far = mouth.approach_m().max(if tube { 1.0 } else { 0.0 });
    stations.extend(
        mouth
            .road
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, x)| x.s <= far + 1e-9)
            .map(|(i, x)| Station {
                at: road_point(x),
                ground: [(*x, 1.0), (*x, 0.0)],
                road: i < mouth.on_road,
                drop: drop(x.s),
                limit: limit(x),
                s: x.s,
            }),
    );
    let v = GALLERY_CONCRETE * (0.9 + 0.1 * noise1(mouth.s / 7.0, seed));
    let c = [v * 1.02, v, v * 0.95, 1.0];
    let tm = TEX_REPEAT_M;
    let mut bl = Builder { m };
    // A quad between two rings of (lateral, height), textured in metres.
    let mut along = 0.0f32;
    let face = |bl: &mut Builder, a: [Vec3; 2], b: [Vec3; 2], u: [f32; 2], f: f32| {
        let across = a[0].distance(a[1]).max(b[0].distance(b[1]));
        let uv = [
            [u[0] / tm, 0.0],
            [u[0] / tm, across / tm],
            [u[1] / tm, 0.0],
            [u[1] / tm, across / tm],
        ];
        bl.quad([a[0], a[1], b[0], b[1]], uv, [scale(c, f); 4]);
    };
    // The wall over the frame, up to the ground that is cut in front of it.
    let first = &stations[0];
    let cut = mouth.approach_m() > 0.0;
    if cut {
        let half = first.at.half();
        let edge = half + WING_WALL_T_M;
        let inner = |l: f32| {
            if boxed {
                BOX_ROOF_M as f32
            } else if tube {
                tn::roof_height(f64::from(l), f64::from(half)) as f32
            } else {
                (GALLERY_ROOF_M + GALLERY_SLAB_M) as f32
            }
        };
        const N: usize = 12;
        let col = |k: usize| {
            let l = -edge + 2.0 * edge * k as f32 / N as f32;
            let foot = inner(l) + if tube { 0.1 } else { -0.1 };
            let q = first.at.at(l, 0.0);
            let y = f64::from(first.at.pos.y - crate::ROAD_SURFACE_LIFT_M);
            let limit = mouth.top_limit([f64::from(q.x), f64::from(q.z)], y) as f32;
            let ground = first.over(l);
            let top = (ground + WING_WALL_OVER_M).min(limit.max(ground + OVER_MIN_M));
            (l, foot, top.max(foot))
        };
        let back = first.at.forward() * -0.02;
        let deep = first.at.forward() * -WING_WALL_T_M;
        for k in 0..N {
            let ((l0, f0, t0), (l1, f1, t1)) = (col(k), col(k + 1));
            if t0 <= f0 && t1 <= f1 {
                continue;
            }
            let at = |l: f32, h: f32| first.at.at(l, h) + back;
            face(
                &mut bl,
                [at(l1, f1), at(l1, t1)],
                [at(l0, f0), at(l0, t0)],
                [l1 + edge, l0 + edge],
                1.0,
            );
            face(
                &mut bl,
                [at(l0, t0), at(l0, t0) + deep],
                [at(l1, t1), at(l1, t1) + deep],
                [l0 + edge, l1 + edge],
                0.9,
            );
        }
    }
    // The floor `l` beside the middle of a station.
    let floor_at = |s: &Station, l: f32| {
        let q = s.at.at(l, 0.0);
        let y = f64::from(s.at.pos.y - crate::ROAD_SURFACE_LIFT_M);
        let drop = mouth.floor_drop_at(s.s, [f64::from(q.x), f64::from(q.z)], y);
        s.at.at(l, -APRON_DROP_M - drop as f32)
    };
    // The floor under the frame, from the lining's, under the road too: the
    // road in front can begin at an angle to the lining's end.
    if tube {
        let l = plane.half();
        let (a, b) = (
            [l, -l].map(|l| plane.at(l, -APRON_DROP_M)),
            [l, -l].map(|l| floor_at(&stations[0], l)),
        );
        face(&mut bl, a, b, [0.0, depth], 0.8);
        // The step from the lining's floor down to it: open, the sky under
        // the hill showed as a thin bright line across the road.
        let edge = |l: f32| [plane.at(l, -EDGE_M), plane.at(l, 0.0)];
        face(&mut bl, edge(l), edge(-l), [l, -l], 0.12);
    }
    if matches!(mouth.beyond, SectionKind::Gallery { .. }) {
        return; // its floor and walls go on there ([`gallery_foot`])
    }
    for w in stations.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        let step = a.at.pos.distance(b.at.pos);
        let u = [along, along + step];
        along += step;
        for side in [-1.0f32, 1.0] {
            // Under the whole width where no road goes on or the road
            // leaves at an angle.
            let chord = (b.at.pos - a.at.pos).normalize_or_zero();
            let straight = chord.dot(a.at.forward()).min(chord.dot(b.at.forward())) > 0.998;
            let floor = |s: &Station| {
                let rh = if b.road && straight { s.edge() } else { 0.0 };
                let (x, y) = (side * rh, side * s.at.half());
                [floor_at(s, x.max(y)), floor_at(s, x.min(y))]
            };
            face(&mut bl, floor(a), floor(b), u, 0.8);
            // The wall: towards the road, its top, its back.
            let ring = |s: &Station| {
                let (l, top) = (s.at.half(), s.wall_top(side));
                [
                    s.at.at(side * l, -FOOT_M),
                    s.at.at(side * l, top),
                    s.at.at(side * (l + WING_WALL_T_M), top),
                    s.at.at(side * (l + WING_WALL_T_M), -FOOT_M),
                ]
            };
            let (ra, rb) = (ring(a), ring(b));
            for (k, f) in [(0, 1.0), (1, 0.95), (2, 0.9)] {
                // So wound that each face looks out of the wall.
                let (p, q) = if side < 0.0 { (k + 1, k) } else { (k, k + 1) };
                face(&mut bl, [ra[q], ra[p]], [rb[q], rb[p]], u, f);
            }
        }
    }
    // The far end: beside the road up to the ground where that is still
    // higher (it goes on there as the road's own bank), and the walls' ends.
    if let Some(e) = stations.last().filter(|_| stations.len() > 1) {
        const N: usize = 4;
        for side in [-1.0f32, 1.0] {
            let rh = e.edge();
            let l = e.at.half();
            let top = |x: f32| (e.over(side * x) + 0.05).max(-e.drop);
            let col = |k: usize| rh + (l - rh) * k as f32 / N as f32;
            let mut parts: Vec<[f32; 4]> = (0..N)
                .map(|k| [col(k), top(col(k)), col(k + 1), top(col(k + 1))])
                .collect();
            let wall = e.wall_top(side);
            parts.push([l, wall, l + WING_WALL_T_M, wall]);
            for [x, tx, y, ty] in parts {
                let (p, q) = ((side * x, tx), (side * y, ty));
                let (p, q) = if p.0 < q.0 { (p, q) } else { (q, p) };
                face(
                    &mut bl,
                    [e.at.at(p.0, -FOOT_M), e.at.at(p.0, p.1)],
                    [e.at.at(q.0, -FOOT_M), e.at.at(q.0, q.1)],
                    [0.0, q.0 - p.0],
                    0.9,
                );
            }
        }
    }
}

/// A small concrete deck under a road crossing over an open stretch in a
/// cutting (`ocw_world::tunnels::over_crossings`): a slab under the
/// crossing road's surface at `p` (its height), spanning the cutting along
/// the crossing road's direction `dir`, with an abutment at each end down
/// to the open road's level `road_y`. `road_dir`: the open road's
/// direction, `road_width` its width, `width` the crossing road's.
pub fn crossing_deck(
    m: &mut MeshArrays,
    p: Vec3,
    dir: Vec2,
    width: f32,
    road_y: f32,
    road_dir: Vec2,
    road_width: f32,
) {
    let sin = (dir.x * road_dir.y - dir.y * road_dir.x).abs().max(0.3);
    let span = (road_width + 2.0 * DECK_MARGIN_M) / sin;
    let along = Vec3::new(dir.x, 0.0, dir.y);
    let across = Vec3::new(-dir.y, 0.0, dir.x);
    let c = grey(GALLERY_CONCRETE * 0.95);
    let half_w = width / 2.0 + 0.5;
    let mut bl = Builder { m };
    // The slab, its top just under the crossing road's surface.
    bl.cuboid(
        p - Vec3::Y * (0.05 + DECK_SLAB_M / 2.0),
        along * (span / 2.0 + 0.6),
        Vec3::Y * (DECK_SLAB_M / 2.0),
        across * half_w,
        c,
    );
    // The abutments, from below the open road's level up to the slab.
    let bottom = road_y - 0.3;
    let top = p.y - 0.05 - DECK_SLAB_M;
    if top > bottom {
        for side in [-1.0f32, 1.0] {
            let at = p + along * side * (span / 2.0 + 0.3);
            bl.cuboid(
                Vec3::new(at.x, (top + bottom) / 2.0, at.z),
                along * 0.3,
                Vec3::Y * ((top - bottom) / 2.0),
                across * half_w,
                scale(c, 0.9),
            );
        }
    }
}

/// Flat concrete faces: convex, seen from both sides.
pub fn concrete_faces(faces: &[Vec<bevy::math::DVec3>]) -> MeshArrays {
    let mut m = MeshArrays::default();
    let c = grey(GALLERY_CONCRETE * 0.95);
    let mut bl = Builder { m: &mut m };
    for f in faces {
        let p: Vec<Vec3> = f.iter().map(|p| p.as_vec3()).collect();
        // (Fans of quads, the last of an odd one with two corners in one.)
        for i in (1..p.len() - 1).step_by(2) {
            let last = p[(i + 2).min(p.len() - 1)];
            bl.quad([p[i], p[0], p[i + 1], last], [[0.0; 2]; 4], [c; 4]);
        }
    }
    m
}

/// The light in a hall (factor): that between two lamps of a tube, which
/// hang on in the tubes that open into it.
const HALL_LIGHT: f32 = 0.7;

/// A hall's wall goes on under its floor and over its roof so far (m): it
/// stands a hair outside both, and no gap is left.
const HALL_FOOT_M: f32 = 0.1;

/// A hall's wall over the feet `foot`, `high` metres high, painted as a
/// tube's.
pub(crate) fn hall_wall(m: &mut MeshArrays, foot: [bevy::math::DVec3; 2], high: f64) {
    let mut bl = Builder { m };
    let [a, b] = foot.map(|p| p.as_vec3());
    let (band, long, tm) = (LIGHT_BAND_M as f32, a.distance(b), TEX_REPEAT_M);
    let dark = [0.16, 0.16, 0.17, 1.0];
    let of = |h: f32| scale(vault_colour(0.0, h, 1.0, 0.0), HALL_LIGHT);
    let line = scale(dark, HALL_LIGHT);
    let high = high as f32 + HALL_FOOT_M;
    for (lo, hi, c) in [
        (-HALL_FOOT_M, band, [of(0.0), of(band)]),
        (band, band + 0.08, [line, line]),
        (band + 0.08, high, [of(band + 0.1), of(high)]),
    ] {
        let up = |p: Vec3, h: f32| p + Vec3::Y * h;
        let v = [up(a, lo), up(a, hi), up(b, lo), up(b, hi)];
        let uv = [[0.0, lo], [0.0, hi], [long, lo], [long, hi]].map(|u| u.map(|v| v / tm));
        bl.quad(v, uv, [c[0], c[1], c[0], c[1]]);
    }
}

/// A piece of a hall's roof, or of the floor beside its square.
pub(crate) fn hall_level(m: &mut MeshArrays, t: [bevy::math::DVec3; 3], roof: bool) {
    let mut bl = Builder { m };
    let [a, b, c] = t.map(|p| p.as_vec3());
    let colour = match roof {
        true => scale(vault_colour(0.0, BOX_ROOF_M as f32, 1.0, 1.0), HALL_LIGHT),
        false => scale([0.11, 0.11, 0.115, 1.0], HALL_LIGHT),
    };
    let uv = |p: Vec3| [p.x / TEX_REPEAT_M, p.z / TEX_REPEAT_M];
    // (A quad with two corners in one, facing into the hall.)
    let v = if roof { [a, b, c, c] } else { [a, c, b, b] };
    bl.quad(v, v.map(uv), [colour; 4]);
}

/// The margin on each side of the open road under a crossing deck (m).
pub const DECK_MARGIN_M: f32 = 1.5;
/// The deck slab's thickness (m).
pub const DECK_SLAB_M: f32 = 0.7;

/// A concrete frame round the tube's mouth at `p`, whose forward looks out
/// of the tunnel, its feet below the road.
fn portal_frame(m: &mut MeshArrays, p: &AxisPoint, s: f32, boxed: bool) {
    let half = p.half();
    let mut prof = vault_profile(half, boxed);
    prof.insert(0, (-half, -FOOT_M));
    prof.push((half, -FOOT_M));
    let fwd = p.forward();
    let depth = tn::FRAME_M as f32;
    let c = grey(0.55);
    let mut bl = Builder { m };
    let rim = 0.9f32;
    for k in 0..prof.len() - 1 {
        let ((l0, h0), (l1, h1)) = (prof[k], prof[k + 1]);
        // Outer points: pushed out from the tube's centre line by `rim`
        // (laterally on the walls, up and out on the arch).
        let outer = |l: f32, h: f32| {
            let dir = Vec2::new(
                l,
                (h - WALL_M as f32).max(0.0) * (half / (CROWN_M - WALL_M) as f32),
            )
            .normalize_or_zero();
            let (ol, oh) = if h < WALL_M as f32 {
                (l + l.signum() * rim, h)
            } else {
                (l + dir.x * rim, h + dir.y * rim)
            };
            (ol, oh)
        };
        let (o0, o1) = (outer(l0, h0), outer(l1, h1));
        let front = |l: f32, h: f32| p.at(l, h) + fwd * depth;
        let back = |l: f32, h: f32| p.at(l, h);
        let uv = [
            [s / 4.0, 0.0],
            [s / 4.0, 0.25],
            [s / 4.0 + 0.25, 0.0],
            [s / 4.0 + 0.25, 0.25],
        ];
        // The face (both orders: seen from outside; double-sided material).
        bl.quad(
            [
                front(l0, h0),
                front(l1, h1),
                front(o0.0, o0.1),
                front(o1.0, o1.1),
            ],
            uv,
            [c; 4],
        );
        // The outer rim's top and the inner reveal.
        bl.quad(
            [
                back(o0.0, o0.1),
                back(o1.0, o1.1),
                front(o0.0, o0.1),
                front(o1.0, o1.1),
            ],
            uv,
            [scale(c, 0.9); 4],
        );
        bl.quad(
            [front(l0, h0), front(l1, h1), back(l0, h0), back(l1, h1)],
            uv,
            [scale(c, 0.8); 4],
        );
    }
}

/// Closes a tube's arch above a box's flat roof where the two meet.
fn bulkhead(m: &mut MeshArrays, p: &AxisPoint) {
    let half = p.half();
    let roof = BOX_ROOF_M as f32;
    let arch: Vec<(f32, f32)> = vault_profile(half, false)
        .into_iter()
        .filter(|&(_, h)| h >= roof)
        .collect();
    let mut bl = Builder { m };
    let c = grey(0.2);
    for w in arch.windows(2) {
        let ((l0, h0), (l1, h1)) = (w[0], w[1]);
        bl.quad(
            [p.at(l0, roof), p.at(l0, h0), p.at(l1, roof), p.at(l1, h1)],
            [[0.0; 2]; 4],
            [c; 4],
        );
    }
}

/// The tunnel texture: a tileable grey (RGBA8, sRGB), [`TEX_SIZE`]²:
/// shotcrete grain in several octaves, faint streaks along u (the
/// tunnel's length) and a panel joint at u = 0 every 2.5 repeats … one
/// joint per repeat of 4 m (10 m joints would need a larger texture; one
/// darker line per repeat reads as the panel rhythm). Deterministic.
pub fn tunnel_texture_pixels() -> Vec<[u8; 4]> {
    let n = TEX_SIZE as i64;
    // Tileable value noise on a lattice of `cells` per side.
    let lattice = |x: i64, y: i64, cells: i64, seed: u64| {
        hash01(x.rem_euclid(cells) * 7919 + y.rem_euclid(cells), seed)
    };
    let noise = |u: f32, v: f32, cells: i64, seed: u64| {
        let (x, y) = (u * cells as f32, v * cells as f32);
        let (xi, yi) = (x.floor() as i64, y.floor() as i64);
        let (tx, ty) = (x - xi as f32, y - yi as f32);
        let (tx, ty) = (tx * tx * (3.0 - 2.0 * tx), ty * ty * (3.0 - 2.0 * ty));
        let a = lattice(xi, yi, cells, seed);
        let b = lattice(xi + 1, yi, cells, seed);
        let c = lattice(xi, yi + 1, cells, seed);
        let d = lattice(xi + 1, yi + 1, cells, seed);
        let ab = a + (b - a) * tx;
        let cd = c + (d - c) * tx;
        ab + (cd - ab) * ty
    };
    let mut out = Vec::with_capacity((n * n) as usize);
    for y in 0..n {
        for x in 0..n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            // Grain: rough sprayed concrete.
            let g =
                0.45 * noise(u, v, 64, 1) + 0.3 * noise(u, v, 32, 2) + 0.25 * noise(u, v, 128, 3);
            // Streaks along u: noise stretched (few cells along, many across).
            let streak = {
                let (xs, ys) = (u * 2.0, v * 48.0);
                let (xi, yi) = (xs.floor() as i64, ys.floor() as i64);
                let ty = ys - yi as f32;
                let ty = ty * ty * (3.0 - 2.0 * ty);
                let tx = xs - xi as f32;
                let tx = tx * tx * (3.0 - 2.0 * tx);
                let l = |xx: i64, yy: i64| hash01(xx.rem_euclid(2) * 7919 + yy.rem_euclid(48), 4);
                let a = l(xi, yi) + (l(xi + 1, yi) - l(xi, yi)) * tx;
                let b = l(xi, yi + 1) + (l(xi + 1, yi + 1) - l(xi, yi + 1)) * tx;
                a + (b - a) * ty
            };
            // A joint: a thin darker line at u = 0 (every repeat).
            let du = (u.min(1.0 - u)) * n as f32;
            let joint = if du < 1.2 {
                0.55
            } else if du < 2.2 {
                0.85
            } else {
                1.0
            };
            let val = (0.8 + 0.2 * (g - 0.5) - 0.12 * (streak - 0.5).max(0.0) * 2.0) * joint;
            let b = (val.clamp(0.0, 1.0) * 255.0).round() as u8;
            out.push([b, b, b, 255]);
        }
    }
    out
}

/// The mip chain of a square RGBA8 image (2 × 2 box filter, down to 1 px).
pub fn mip_chain(level0: &[[u8; 4]], size: u32) -> Vec<Vec<[u8; 4]>> {
    let mut levels = vec![level0.to_vec()];
    let mut s = size as usize;
    while s > 1 {
        let prev = levels.last().expect("level");
        let h = s / 2;
        let mut next = Vec::with_capacity(h * h);
        for y in 0..h {
            for x in 0..h {
                let mut acc = [0u32; 4];
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let p = prev[(2 * y + dy) * s + 2 * x + dx];
                    for c in 0..4 {
                        acc[c] += u32::from(p[c]);
                    }
                }
                next.push(acc.map(|v| ((v + 2) / 4) as u8));
            }
        }
        levels.push(next);
        s = h;
    }
    levels
}

/// Bytes of the texture with its mips (the phone budget, spec 10).
pub fn texture_bytes() -> usize {
    mip_chain(&tunnel_texture_pixels(), TEX_SIZE)
        .iter()
        .map(|l| l.len() * 4)
        .sum()
}

/// The texture as a Bevy image (repeating, trilinear).
pub fn tunnel_image() -> Image {
    use bevy::asset::RenderAssetUsages;
    use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
    use bevy::render::render_resource::{
        Extent3d, TextureDescriptor, TextureDimension, TextureFormat, TextureUsages,
    };
    let levels = mip_chain(&tunnel_texture_pixels(), TEX_SIZE);
    let data: Vec<u8> = levels.iter().flatten().flatten().copied().collect();
    Image {
        data: Some(data),
        texture_descriptor: TextureDescriptor {
            label: Some("tunnel"),
            size: Extent3d {
                width: TEX_SIZE,
                height: TEX_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels.len() as u32,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        },
        sampler: ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            address_mode_v: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            mipmap_filter: ImageFilterMode::Linear,
            anisotropy_clamp: 4,
            ..default()
        }),
        asset_usage: RenderAssetUsages::RENDER_WORLD,
        ..default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::tunnels::Section;

    fn axis(len: f64) -> Vec<AxisPoint> {
        let n = (len / tn::STEP_M) as usize;
        (0..=n)
            .map(|i| {
                let s = i as f64 * tn::STEP_M;
                AxisPoint {
                    s,
                    pos: Vec3::new(s as f32, 100.0, 0.0),
                    right: Vec2::new(0.0, 1.0),
                    width: 7.0,
                    lanes: 0,
                }
            })
            .collect()
    }

    fn bounds(m: &MeshArrays) -> (Vec3, Vec3) {
        m.positions.iter().fold(
            (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN)),
            |(lo, hi), p| (lo.min(Vec3::from(*p)), hi.max(Vec3::from(*p))),
        )
    }

    /// A path's portal on a steep slope (way 121082551, Tenerife): the ground
    /// lies 1.1 m over the road beside the plane and 2.5 m under it a metre
    /// on. The wall at the frame's front holds back what is over the road
    /// right behind it, though it would be under it on the line between the
    /// two.
    #[test]
    fn the_wall_beside_a_portal_holds_ground_that_falls_off_in_front() {
        let x = |s: f64, over: f64| AxisSample {
            s,
            p: [s, 0.0],
            road_y: 100.0,
            dir: [1.0, 0.0],
            half: 1.9,
            cover: [-1.0f64, -0.5, 0.0, 0.5, 1.0]
                .map(|l| over - tn::roof_height(l * 1.9, 1.9) - tn::LINING_M),
            centre: over,
            side: [over; 2],
        };
        let (plane, on) = (x(0.0, 1.1), x(1.0, -2.5));
        let first = Station {
            at: road_point(&plane),
            s: 0.6,
            ground: [(plane, 0.4), (on, 0.6)],
            road: true,
            drop: 0.0,
            limit: [f32::INFINITY; 2],
        };
        assert!(first.over(1.9) < 0.0);
        assert!((first.wall_top(1.0) - (1.1 + WING_WALL_OVER_M)).abs() < 0.01);
        let next = Station {
            ground: [(on, 1.0), (plane, 0.0)],
            ..first
        };
        assert!(next.wall_top(1.0) <= 0.0, "no wall where the ground is low");
    }

    #[test]
    fn a_bored_tunnel_has_a_tube_lamps_fans_and_portals() {
        let ax = axis(600.0);
        let secs = [Section {
            from: 0.0,
            to: 600.0,
            kind: SectionKind::Bored,
        }];
        let m = tunnel_meshes(&ax, &secs, 1);
        assert!(!m.tube.indices.is_empty());
        let (lo, hi) = bounds(&m.tube);
        assert!(
            hi.y <= 100.0 + CROWN_M as f32 + 0.01 && lo.y >= 99.99,
            "{lo} {hi}"
        );
        // Lamps: dense at the entrances, sparse inside.
        let l = lamp_positions(0.0, 600.0);
        let gaps: Vec<f64> = l.windows(2).map(|w| w[1] - w[0]).collect();
        assert_eq!(gaps[0], ENTRANCE_LAMP_STEP_M);
        assert!(gaps.contains(&LAMP_STEP_M));
        assert!(!m.glow.indices.is_empty() && !m.fittings.indices.is_empty());
        // Two fan pairs' worth of fitting vertices more than a short one.
        let short = tunnel_meshes(
            &axis(300.0),
            &[Section {
                from: 0.0,
                to: 300.0,
                kind: SectionKind::Bored,
            }],
            1,
        );
        assert!(m.fittings.positions.len() > 2 * short.fittings.positions.len());
        // The portal frames are lit concrete.
        assert!(!m.lit.indices.is_empty());
    }

    #[test]
    fn a_portal_has_wing_walls_along_the_cut_in_front_of_it() {
        let secs = [
            Section {
                from: 0.0,
                to: 100.0,
                kind: SectionKind::Open,
            },
            Section {
                from: 100.0,
                to: 300.0,
                kind: SectionKind::Bored,
            },
            Section {
                from: 300.0,
                to: 400.0,
                kind: SectionKind::Open,
            },
        ];
        // The slope comes down over the road from 8 m in front of each
        // portal's plane: 3 m over the road at the plane.
        let sample = |x: f64, dir: f64, s: f64| AxisSample {
            s,
            ..tn::sample_at(
                s,
                [x, 0.0],
                [dir, 0.0],
                100.0,
                tn::half_width(7.0),
                &|x, _| {
                    let d = (98.5 - x).max(x - 301.5);
                    Some(99.7 + ((8.0 - d) * 0.41).clamp(0.0, 30.0))
                },
            )
            .unwrap()
        };
        let mouth = |s: f64, out: f64| Mouth {
            s,
            out,
            kind: SectionKind::Bored,
            beyond: SectionKind::Open,
            road: (0..=14)
                .map(|k| sample(s + out * f64::from(k), out, f64::from(k)))
                .collect(),
            on_road: 15,
            others: Vec::new(),
        };
        let mouths = [mouth(98.5, -1.0), mouth(301.5, 1.0)];
        let m = tunnel_meshes_at(&axis(400.0), &secs, 2, &mouths, &[], true);
        let half = axis(10.0)[0].half();
        // Walls beside the profile, from the frame out as far as the ground
        // lies over the road, higher than the ground: both portals and sides.
        for (lo, hi) in [(90.0f32, 98.0f32), (302.0, 310.0)] {
            for side in [-1.0f32, 1.0] {
                let wall: Vec<_> = m
                    .lit
                    .positions
                    .iter()
                    .filter(|p| p[0] >= lo && p[0] <= hi && (p[2] - side * half).abs() < 0.01)
                    .collect();
                assert!(wall.iter().any(|p| p[1] > 102.9), "{lo} {side}");
                assert!(wall.iter().any(|p| p[1] < 99.5), "{lo} {side}");
            }
        }
        // Nothing within the walls stands over the road in front.
        for p in &m.lit.positions {
            let front = p[0] < 97.8 || p[0] > 302.2;
            assert!(!front || p[2].abs() > half - 0.01 || p[1] < 100.1, "{p:?}");
        }
        // Not out on the open road.
        assert!(
            !m.lit.positions.iter().any(|p| p[0] > 10.0 && p[0] < 85.0),
            "beyond the cut"
        );
    }

    #[test]
    fn a_box_has_a_flat_roof_and_a_bulkhead_to_the_tube() {
        let ax = axis(600.0);
        let secs = [
            Section {
                from: 0.0,
                to: 300.0,
                kind: SectionKind::Bored,
            },
            Section {
                from: 300.0,
                to: 600.0,
                kind: SectionKind::Box,
            },
        ];
        let m = tunnel_meshes(&ax, &secs, 3);
        // In the box part nothing rises above its roof.
        let top = 100.0 + BOX_ROOF_M as f32 + 0.01;
        assert!(
            m.tube
                .positions
                .iter()
                .filter(|p| p[0] > 310.0)
                .all(|p| p[1] <= top)
        );
        assert!(m.tube.positions.iter().any(|p| p[0] < 290.0 && p[1] > top));
        // No fans in a box; a bulkhead closes the arch at x 300.
        assert!(
            m.fittings
                .positions
                .iter()
                .filter(|p| p[0] > 310.0)
                .all(|p| p[1] <= top)
        );
        assert!(
            m.fittings
                .positions
                .iter()
                .any(|p| (p[0] - 300.0).abs() < 0.1 && p[1] > top)
        );
        // No portal frame inside, between the two.
        assert!(m.lit.positions.iter().all(|p| p[0] < 10.0 || p[0] > 590.0));
    }

    #[test]
    fn lamps_light_the_road_under_them() {
        let lamps = lamp_positions(0.0, 300.0);
        let mid = 150.0;
        let i = lamps.partition_point(|&l| l < mid);
        let at = lamps[i];
        assert!(lamp_light(at, &lamps) > 0.99);
        assert!(lamp_light(at + LAMP_STEP_M / 2.0, &lamps) < 0.5);
    }

    #[test]
    fn a_gallery_is_open_on_the_valley_side() {
        let ax = axis(60.0);
        let secs = [Section {
            from: 0.0,
            to: 60.0,
            kind: SectionKind::Gallery { hill_right: true },
        }];
        let m = tunnel_meshes(&ax, &secs, 1);
        assert!(m.tube.indices.is_empty());
        let (lo, hi) = bounds(&m.lit);
        // The roof on top; the valley side (left, −z) only pillars and a
        // parapet below the roof: no full wall there.
        assert!(hi.y >= 100.0 + GALLERY_ROOF_M as f32);
        assert!(lo.z < -4.0 && hi.z > 4.0);
        let wall_left = m
            .lit
            .positions
            .chunks(4)
            .filter(|q| {
                q.iter().all(|p| p[2] < -4.0)
                    && q.iter().any(|p| p[1] > 103.0)
                    && q.iter().any(|p| p[1] < 101.0)
            })
            .count();
        let pillars = (60.0 / GALLERY_PILLAR_STEP_M) as usize;
        // Only the pillars' faces reach from the road to the roof on the left.
        assert!(wall_left <= pillars * 6, "{wall_left}");
    }

    #[test]
    fn the_gallery_is_light_concrete_with_soot_only_at_the_edges() {
        let secs = [Section {
            from: 0.0,
            to: 60.0,
            kind: SectionKind::Gallery { hill_right: true },
        }];
        let m = tunnel_meshes_with(&axis(60.0), &secs, 4, [true, true], true);
        // No road of its own (the package's strip), only the structure.
        let low = m.lit.positions.iter().filter(|p| p[1] < 100.1).count();
        let up = m.lit.positions.iter().filter(|p| p[1] > 105.0).count();
        assert!(up > 0);
        // The slab's top (normal up, over the roof): light, darker only in
        // the strips at its edges.
        let top: Vec<f32> = m
            .lit
            .positions
            .iter()
            .zip(&m.lit.normals)
            .zip(&m.lit.colors)
            .filter(|((p, n), _)| p[1] > 100.0 + GALLERY_ROOF_M as f32 + 0.3 && n[1].abs() > 0.9)
            .map(|(_, c)| c[1])
            .collect();
        let max = top.iter().copied().fold(0.0, f32::max);
        assert!(max > 0.65, "{max}");
        let dark = top.iter().filter(|&&c| c < max * 0.8).count();
        assert!(dark > 0 && dark < top.len() / 2, "{dark} of {}", top.len());
        // The wall reaches into the ground beside the road strip.
        assert!(m.lit.positions.iter().any(|p| p[1] < 99.9), "{low}");
    }

    #[test]
    fn every_triangle_faces_along_its_normals() {
        // A tube, a gallery and an open stretch, and a deck.
        let secs = [
            Section {
                from: 0.0,
                to: 40.0,
                kind: SectionKind::Gallery { hill_right: false },
            },
            Section {
                from: 40.0,
                to: 160.0,
                kind: SectionKind::Bored,
            },
            Section {
                from: 160.0,
                to: 200.0,
                kind: SectionKind::Open,
            },
        ];
        let mut m = tunnel_meshes(&axis(200.0), &secs, 5);
        crossing_deck(
            &mut m.lit,
            Vec3::new(180.0, 108.0, 0.0),
            Vec2::new(0.0, 1.0),
            3.0,
            100.0,
            Vec2::new(1.0, 0.0),
            7.0,
        );
        for part in [&m.tube, &m.fittings, &m.glow, &m.lit] {
            for t in part.indices.chunks(3) {
                let p = |i: u32| Vec3::from(part.positions[i as usize]);
                let w = (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0]));
                if w.length() < 1e-6 {
                    continue;
                }
                let n = Vec3::from(part.normals[t[0] as usize]);
                assert!(w.dot(n) > 0.0, "{w} {n}");
            }
        }
    }

    #[test]
    fn a_crossing_deck_spans_the_cutting_from_the_road_up_to_the_crossing_road() {
        let mut m = MeshArrays::default();
        // A path 7 m over a 7 m road, crossing at right angles.
        crossing_deck(
            &mut m,
            Vec3::new(50.0, 107.0, 0.0),
            Vec2::new(0.0, 1.0),
            3.0,
            100.0,
            Vec2::new(1.0, 0.0),
            7.0,
        );
        let (lo, hi) = bounds(&m);
        // Under the path's surface, down below the road's level.
        assert!(hi.y <= 107.0 && hi.y > 106.8, "{hi}");
        assert!(lo.y < 100.0, "{lo}");
        // Across the whole cutting (7 m + margins) along the path.
        assert!(hi.z - lo.z >= 7.0 + 2.0 * DECK_MARGIN_M, "{lo} {hi}");
        // As wide as the path and a little more.
        assert!(hi.x - lo.x >= 3.0 && hi.x - lo.x < 5.0, "{lo} {hi}");
    }

    #[test]
    fn with_the_package_drawing_the_road_an_open_section_draws_nothing() {
        let secs = [Section {
            from: 0.0,
            to: 40.0,
            kind: SectionKind::Open,
        }];
        let m = tunnel_meshes_with(&axis(40.0), &secs, 1, [true, true], true);
        assert!(m.is_empty());
    }

    #[test]
    fn an_open_section_is_road_only() {
        let m = tunnel_meshes(
            &axis(40.0),
            &[Section {
                from: 0.0,
                to: 40.0,
                kind: SectionKind::Open,
            }],
            1,
        );
        let (_, hi) = bounds(&m.lit);
        assert!(hi.y < 100.1);
        assert!(m.tube.indices.is_empty() && m.glow.indices.is_empty());
        // Regression (the Arcalís video, 2026-11-28): the open road in the
        // sun has the light asphalt of the package's roads, not the tube's
        // dark one.
        assert!(m.lit.colors.contains(&SUNLIT_ASPHALT));
        assert!(!m.lit.colors.iter().any(|c| c[0] < 0.2 && c[0] == c[1]));
    }

    #[test]
    fn the_texture_fits_the_phone_budget_and_tiles() {
        let px = tunnel_texture_pixels();
        assert_eq!(px.len(), (TEX_SIZE * TEX_SIZE) as usize);
        // 256² RGBA8 with its mips: 349,524 bytes (under 0.5 MB).
        assert_eq!(texture_bytes(), 349_524);
        // Tileable: across the seam (last row to first, last column to
        // first) the texture changes no more than between two inner rows.
        let n = TEX_SIZE as usize;
        let diff = |a: [u8; 4], b: [u8; 4]| (i32::from(a[0]) - i32::from(b[0])).abs();
        let row = |k: usize, l: usize| -> i32 {
            (0..n).map(|x| diff(px[k * n + x], px[l * n + x])).sum()
        };
        let col = |k: usize, l: usize| -> i32 {
            (0..n).map(|y| diff(px[y * n + k], px[y * n + l])).sum()
        };
        assert!(
            row(n - 1, 0) <= 2 * row(127, 128) + 3 * n as i32,
            "{} {}",
            row(n - 1, 0),
            row(127, 128)
        );
        assert!(
            col(n - 1, 0) <= 2 * col(127, 128) + 3 * n as i32,
            "{} {}",
            col(n - 1, 0),
            col(127, 128)
        );
        // Not flat: a real grain.
        let mean = px.iter().map(|p| f64::from(p[0])).sum::<f64>() / px.len() as f64;
        let var = px
            .iter()
            .map(|p| (f64::from(p[0]) - mean).powi(2))
            .sum::<f64>()
            / px.len() as f64;
        assert!(var.sqrt() > 4.0, "{}", var.sqrt());
    }

    /// The hill-side wall says how much lower its light is taken: nothing at
    /// its foot, all at its top; nothing else does.
    #[test]
    fn a_gallerys_wall_takes_its_light_from_below_the_roof() {
        for hill_right in [true, false] {
            let secs = [Section {
                from: 0.0,
                to: 100.0,
                kind: SectionKind::Gallery { hill_right },
            }];
            let lit = tunnel_meshes(&axis(100.0), &secs, 9).lit;
            let low: Vec<_> = (lit.positions.iter().zip(&lit.normals).zip(&lit.colors))
                .filter(|(_, c)| c[3] < 1.0)
                .collect();
            assert!(!low.is_empty());
            for ((p, n), c) in low {
                assert_eq!(c[3], 0.0);
                assert!((p[1] - 100.0 - GALLERY_ROOF_M as f32).abs() < 1e-3, "{p:?}");
                assert!(n[2].abs() > 0.99, "upright: {n:?}");
                assert_eq!(p[2] > 0.0, hill_right);
            }
        }
    }

    /// The pipeline warm-up's specimen has the lit parts' vertex layout.
    #[test]
    fn the_warm_up_specimen_has_the_galleries_layout() {
        let secs = [Section {
            from: 0.0,
            to: 100.0,
            kind: SectionKind::Gallery { hill_right: false },
        }];
        let lit = tunnel_meshes(&axis(100.0), &secs, 9).lit.mesh();
        let layout = |m: &Mesh| {
            m.attributes()
                .map(|(a, _)| (a.id, a.format))
                .collect::<Vec<_>>()
        };
        let specimen = crate::warmup::SPECIMENS
            .iter()
            .find(|s| s.name == "galleries")
            .map(crate::warmup::specimen_mesh)
            .unwrap();
        assert_eq!(layout(&lit), layout(&specimen));
    }

    #[test]
    fn meshes_are_deterministic() {
        let ax = axis(500.0);
        let secs = [
            Section {
                from: 0.0,
                to: 100.0,
                kind: SectionKind::Open,
            },
            Section {
                from: 100.0,
                to: 400.0,
                kind: SectionKind::Bored,
            },
            Section {
                from: 400.0,
                to: 500.0,
                kind: SectionKind::Gallery { hill_right: false },
            },
        ];
        let a = tunnel_meshes(&ax, &secs, 9);
        let b = tunnel_meshes(&ax, &secs, 9);
        assert_eq!(a.tube.positions, b.tube.positions);
        assert_eq!(a.tube.colors, b.tube.colors);
        assert_eq!(a.lit.positions, b.lit.positions);
        assert_eq!(tunnel_texture_pixels(), tunnel_texture_pixels());
    }

    // --- Lamps over the road (spec 3.2 *Tunnels*, *Lamps over the road*) ---

    /// An axis of `len` m, `width` wide with `lanes`, bending by
    /// `radius` (0: straight along +x) and climbing by `grade`.
    fn axis_of(len: f64, width: f64, lanes: u8, radius: f64, grade: f64) -> Vec<AxisPoint> {
        let step = 1.0;
        let n = (len / step) as usize;
        (0..=n)
            .map(|i| {
                let s = i as f64 * step;
                let (x, z, dir) = if radius > 0.0 {
                    // A bend round (0, −radius).
                    let a = s / radius;
                    (
                        radius * a.sin(),
                        -radius + radius * a.cos(),
                        Vec2::new(a.cos() as f32, -a.sin() as f32),
                    )
                } else {
                    (s, 0.0, Vec2::X)
                };
                AxisPoint {
                    s,
                    pos: Vec3::new(x as f32, (100.0 + grade * s) as f32, z as f32),
                    right: Vec2::new(-dir.y, dir.x),
                    width,
                    lanes,
                }
            })
            .collect()
    }

    /// A world point seen from the axis: (lateral offset from the road
    /// centre, height above the road), by the nearest axis segment.
    fn local(axis: &[AxisPoint], q: Vec3) -> (f32, f32) {
        let mut best = (f32::MAX, 0.0f32, 0.0f32);
        for w in axis.windows(2) {
            let (a, b) = (w[0], w[1]);
            let ab = b.pos.xz() - a.pos.xz();
            let t = ((q.xz() - a.pos.xz()).dot(ab) / ab.length_squared()).clamp(0.0, 1.0);
            let foot = a.pos.lerp(b.pos, t);
            let d = foot.xz().distance(q.xz());
            if d < best.0 {
                let r = a.right.lerp(b.right, t).normalize();
                best = (d, (q.xz() - foot.xz()).dot(r), q.y - foot.y);
            }
        }
        (best.1, best.2)
    }

    /// Every lamp's top face is [`LAMP_MOUNT_GAP_M`] under `ceiling` (no
    /// more, never into it) and its lateral offset one of `rows`.
    fn check_lamps(axis: &[AxisPoint], lamps: &[Lamp], rows: &[f32], ceiling: &dyn Fn(f32) -> f32) {
        assert!(!lamps.is_empty());
        for lamp in lamps {
            let (l, h) = local(axis, lamp.centre);
            assert!(
                rows.iter().any(|r| (l - r).abs() < 0.05),
                "lamp at s {} lateral {l}, rows {rows:?}",
                lamp.s
            );
            assert!(h < ceiling(l), "lamp body under the ceiling");
            for q in lamp.top_corners() {
                let (l, h) = local(axis, q);
                let gap = ceiling(l) - h;
                assert!(
                    (LAMP_MOUNT_GAP_M - 0.005..=LAMP_MOUNT_GAP_M + 0.015).contains(&gap),
                    "s {} corner lateral {l}: gap {gap}",
                    lamp.s
                );
            }
        }
    }

    fn bored(len: f64) -> [Section; 1] {
        [Section {
            from: 0.0,
            to: len,
            kind: SectionKind::Bored,
        }]
    }

    #[test]
    fn one_lane_lamps_hang_over_the_road_centre_on_the_ceiling() {
        // The lamps hung 35 % of the half width left of the crown (under a
        // cable tray): off the road's centre (2026-11-28).
        let ax = axis_of(300.0, 5.0, 1, 0.0, 0.0);
        let lamps = tunnel_lamps(&ax, &bored(300.0));
        let half = ax[0].half();
        check_lamps(&ax, &lamps, &[0.0], &|l| ceiling_height(l, half, false));
        // One per position, at the bored section's spacing.
        assert_eq!(lamps.len(), lamp_positions(0.0, 300.0).len());
        // Width alone (no lanes known): one lane below 5.5 m.
        let ax = axis_of(100.0, 5.0, 0, 0.0, 0.0);
        let lamps = tunnel_lamps(&ax, &bored(100.0));
        check_lamps(&ax, &lamps, &[0.0], &|l| ceiling_height(l, half, false));
    }

    #[test]
    fn two_lane_lamps_hang_over_each_lane_centre() {
        let ax = axis_of(300.0, 7.0, 2, 0.0, 0.0);
        let lamps = tunnel_lamps(&ax, &bored(300.0));
        let half = ax[0].half();
        check_lamps(&ax, &lamps, &[-1.75, 1.75], &|l| {
            ceiling_height(l, half, false)
        });
        assert_eq!(lamps.len(), 2 * lamp_positions(0.0, 300.0).len());
        for side in [-1.75f32, 1.75] {
            assert!(lamps.iter().any(|m| (m.lateral - side).abs() < 1e-4));
        }
        // Three lanes: three rows, the middle over the centre.
        let ax = axis_of(100.0, 10.5, 3, 0.0, 0.0);
        let half = ax[0].half();
        let lamps = tunnel_lamps(&ax, &bored(100.0));
        check_lamps(&ax, &lamps, &[-3.5, 0.0, 3.5], &|l| {
            ceiling_height(l, half, false)
        });
        // Spacing along each row as the section's.
        let row: Vec<f64> = lamps
            .iter()
            .filter(|m| m.lateral.abs() < 0.01)
            .map(|m| m.s)
            .collect();
        assert_eq!(row, lamp_positions(0.0, 100.0));
    }

    #[test]
    fn lamps_follow_the_road_through_a_bend_and_up_a_grade() {
        for (lanes, rows) in [(1u8, vec![0.0f32]), (2, vec![-1.75, 1.75])] {
            let ax = axis_of(250.0, 7.0, lanes, 60.0, 0.07);
            let half = ax[0].half();
            let lamps = tunnel_lamps(&ax, &bored(250.0));
            check_lamps(&ax, &lamps, &rows, &|l| ceiling_height(l, half, false));
        }
    }

    #[test]
    fn box_lamps_sit_under_the_flat_roof() {
        let ax = axis_of(120.0, 7.0, 2, 80.0, 0.0);
        let secs = [Section {
            from: 0.0,
            to: 120.0,
            kind: SectionKind::Box,
        }];
        let lamps = tunnel_lamps(&ax, &secs);
        check_lamps(&ax, &lamps, &[-1.75, 1.75], &|_| BOX_ROOF_M as f32);
        assert_eq!(ceiling_height(1.75, ax[0].half(), true), BOX_ROOF_M as f32);
    }

    #[test]
    fn gallery_lamps_hang_over_the_lanes_under_the_roof() {
        // The gallery's profile is lopsided (a wall on the hill side,
        // pillars on the valley side); the lamps still hang over the road.
        for hill_right in [true, false] {
            for (lanes, rows) in [(1u8, vec![0.0f32]), (2, vec![-1.75, 1.75])] {
                let ax = axis_of(90.0, 7.0, lanes, 70.0, 0.03);
                let secs = [Section {
                    from: 0.0,
                    to: 90.0,
                    kind: SectionKind::Gallery { hill_right },
                }];
                let lamps = tunnel_lamps(&ax, &secs);
                check_lamps(&ax, &lamps, &rows, &|_| GALLERY_ROOF_M as f32);
                assert_eq!(lamps.len() / rows.len(), 5, "15, 30, 45, 60, 75");
                // In the mesh.
                let m = tunnel_meshes(&ax, &secs, 4);
                assert!(m.glow.positions.len() >= lamps.len() * 24);
            }
        }
    }

    #[test]
    fn the_drawn_ceiling_is_the_vault_as_meshed() {
        let half = 4.5;
        // On the crown and at the walls' tops as the arch …
        assert!((ceiling_height(0.0, half, false) - CROWN_M as f32).abs() < 1e-4);
        assert!((ceiling_height(half, half, false) - WALL_M as f32).abs() < 1e-4);
        // … never above the true arch, a few cm under it between the
        // profile's points.
        for k in -40..=40 {
            let l = half * k as f32 / 40.0;
            let c = ceiling_height(l, half, false);
            let arch = tn::roof_height(f64::from(l), f64::from(half)) as f32;
            assert!(c <= arch + 1e-4 && c > arch - 0.1, "{l}: {c} {arch}");
        }
    }

    #[test]
    fn the_tube_marks_the_lanes_the_lamps_hang_over() {
        // A dashed line between the lanes: none on one lane, one on two.
        let lines = |lanes: u8| {
            let ax = axis_of(30.0, 7.0, lanes, 0.0, 0.0);
            let mut m = MeshArrays::default();
            let half = ax[0].half();
            road_surface(&mut m, ax[0], ax[1], half, [1.0, 1.0], true, false);
            m.positions
                .iter()
                .filter(|p| p[2].abs() < 0.1 && p[1] > 100.003)
                .count()
        };
        assert_eq!(lines(1), 0);
        assert!(lines(2) > 0);
    }

    #[test]
    fn the_lit_pools_are_strongest_under_the_lamp_rows() {
        let rows = [-1.75f32, 1.75];
        assert!((row_light(1.75, &rows, 4.5) - 1.0).abs() < 1e-6);
        assert!(row_light(0.0, &rows, 4.5) < 1.0);
        assert!((row_light(-4.5, &rows, 4.5) - row_light(4.5, &rows, 4.5)).abs() < 1e-6);
    }
}
