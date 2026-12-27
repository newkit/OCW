//! Tunnel portals cut into the terrain (spec §3.2 "Camera and avatar",
//! §4.3).
//!
//! The terrain of a world package is a 10 m height grid that is not cut
//! at tunnels: at a portal the hillside slopes through the tunnel tube
//! ([`crate::tunnel`]) instead of forming a vertical face, so riding into
//! a tunnel the camera saw a dark-green wall of (forest-coloured) terrain
//! inside the tube instead of the tube's interior. The terrain is therefore
//! drawn with [`TerrainMaterial`]: a [`StandardMaterial`] whose fragment
//! shader (`ground.wesl`, which also draws the ground materials,
//! [`crate::ground`]) discards every terrain fragment inside the tube near
//! the rider. The tube is given as short straight [`CutPiece`]s
//! along the track where the terrain can reach into it (the portals);
//! inside the hill, where the terrain is well above the crown, there is
//! nothing to cut. [`inside`] is the CPU twin of the shader, for the tests.

use bevy::asset::embedded_asset;
use bevy::pbr::MaterialPlugin;
use bevy::prelude::*;
use ocw_world::Track;

pub use crate::ground::{TerrainMaterial, terrain_material};
use crate::tunnel::{TUBE_CROWN_M, TUBE_SIDE_M, TUBE_WALL_M};

/// At most this many pieces are cut at a time (the nearest to the rider).
pub const MAX_CUT_PIECES: usize = 64;
/// Length of a piece along the track (m); pieces overlap a little.
pub const CUT_STEP_M: f64 = 2.0;
/// Pieces are cut where the terrain beside or above the road is less than
/// this far above the tube's crown (m): there it may reach into the tube.
pub const CUT_COVER_M: f64 = 1.5;
/// The cut is this much larger than the tube (m), so no terrain is left
/// on the tube's inside.
const CUT_MARGIN_M: f64 = 0.03;

/// A tunnel's cut begins this far under the road's surface (m): just under
/// the floor in front of its portals, so no edge of the ground shows there
/// (less than [`CUT_MARGIN_M`], as the roof moves down with it).
const CUT_UNDER_M: f32 = 0.02;

/// Every piece is this much longer at each end (m), so no sliver stays
/// between two.
const PIECE_OVERLAP_M: f64 = 0.1;

/// The outline of a piece is this much wider (m), so no sliver stays
/// between two.
const OUTLINE_TOL_M: f32 = 0.02;

/// Pieces are joined where the road's height is this straight (m).
const LEVEL_M: f64 = 0.01;

/// A gallery's roof is this much higher than a box's (m; the same number in
/// `ground.wesl`).
const GALLERY_OVER_BOX_M: f32 = 0.5;

/// How high a piece is cut.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CutRoof {
    /// Under the tube's arch.
    #[default]
    Arch,
    /// Under a box's flat roof.
    Flat,
    /// Under a gallery's flat roof.
    Gallery,
    /// Everything over the road: in front of a portal, between the walls
    /// that hold the ground back ([`crate::tunnel_mesh`]).
    Sky,
}

/// One straight piece of a tunnel tube.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutPiece {
    /// The road centre in the middle of the piece.
    pub centre: Vec3,
    /// Horizontal unit direction of the road.
    pub direction: Vec2,
    /// Half the length along the road (m).
    pub half_length: f32,
    /// Half the tube's width (m).
    pub half_width: f32,
    /// Gradient of the road (rise over run).
    pub grade: f32,
    /// Its outline: the corners (along [`Self::direction`], to the side) in
    /// metres from the centre, back left and right, front left and right. At
    /// a bend its ends are those of the walls, so no wedge of ground stays
    /// on the outer side and none is cut behind the walls on the inner one.
    pub corners: [Vec2; 4],
    pub roof: CutRoof,
}

impl CutPiece {
    /// The side the corners count to.
    fn lateral(direction: Vec2) -> Vec2 {
        Vec2::new(-direction.y, direction.x)
    }

    /// The corners of a piece with square ends.
    pub fn square(half_length: f32, half_width: f32) -> [Vec2; 4] {
        [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)]
            .map(|(x, y)| Vec2::new(x * half_length, y * half_width))
    }

    /// The piece moved by a rigid frame (package metres to home metres).
    pub fn framed(&self, f: &ocw_world::world_set::Frame) -> Self {
        let q = f.apply([f64::from(self.centre.x), f64::from(self.centre.z)]);
        let d = f.turn([f64::from(self.direction.x), f64::from(self.direction.y)]);
        Self {
            centre: Vec3::new(q[0] as f32, self.centre.y, q[1] as f32),
            direction: Vec2::new(d[0] as f32, d[1] as f32),
            ..*self
        }
    }
}

/// The cut pieces (the uniform at binding 100 of the terrain material,
/// [`crate::ground::GroundExtension`]).
#[derive(Reflect, Debug, Clone, PartialEq)]
pub struct TunnelCut {
    /// x: number of pieces; y: tube wall height; z: crown height; w: a
    /// box's roof height (m).
    pub shape: Vec4,
    /// Two per piece: (centre xyz, half length), (direction xz, half
    /// width, grade). A negative half length: under a flat roof; a negative
    /// half width: open to the sky; both: under a gallery's ([`CutRoof`]).
    pub pieces: [Vec4; 2 * MAX_CUT_PIECES],
    /// Two per piece: the corners of its outline ([`CutPiece::corners`]).
    pub corners: [Vec4; 2 * MAX_CUT_PIECES],
}

impl Default for TunnelCut {
    fn default() -> Self {
        Self::new(&[])
    }
}

impl TunnelCut {
    /// The cut moved by a rigid frame (spec 4.7.5 E3 part 2).
    pub fn moved(&self, f: &ocw_world::world_set::Frame) -> Self {
        let mut out = self.clone();
        let n = (self.shape.x as usize).min(MAX_CUT_PIECES);
        for i in 0..n {
            let c = self.pieces[2 * i];
            let q = f.apply([f64::from(c.x), f64::from(c.z)]);
            out.pieces[2 * i] = Vec4::new(q[0] as f32, c.y, q[1] as f32, c.w);
            let d = self.pieces[2 * i + 1];
            let t = f.turn([f64::from(d.x), f64::from(d.y)]);
            out.pieces[2 * i + 1] = Vec4::new(t[0] as f32, t[1] as f32, d.z, d.w);
        }
        out
    }

    /// The uniform for `pieces` (at most [`MAX_CUT_PIECES`]).
    pub fn new(pieces: &[CutPiece]) -> Self {
        let mut packed = [Vec4::ZERO; 2 * MAX_CUT_PIECES];
        let mut corners = [Vec4::ZERO; 2 * MAX_CUT_PIECES];
        let n = pieces.len().min(MAX_CUT_PIECES);
        for (i, p) in pieces.iter().take(n).enumerate() {
            let (mut length, mut width) = (p.half_length, p.half_width);
            match p.roof {
                CutRoof::Arch => {}
                CutRoof::Flat => length = -length,
                CutRoof::Gallery => (length, width) = (-length, -width),
                CutRoof::Sky => width = -width,
            }
            packed[2 * i] = p.centre.extend(length);
            packed[2 * i + 1] = Vec4::new(p.direction.x, p.direction.y, width, p.grade);
            let [a, b, c, d] = p.corners;
            corners[2 * i] = Vec4::new(a.x, a.y, b.x, b.y);
            corners[2 * i + 1] = Vec4::new(c.x, c.y, d.x, d.y);
        }
        Self {
            shape: Vec4::new(
                n as f32,
                (TUBE_WALL_M + CUT_MARGIN_M) as f32,
                (TUBE_CROWN_M + CUT_MARGIN_M) as f32,
                (ocw_world::tunnels::BOX_ROOF_M + CUT_MARGIN_M) as f32,
            ),
            pieces: packed,
            corners,
        }
    }

    pub fn len(&self) -> usize {
        self.shape.x as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Whether `q` lies in the triangle `a`, `b`, `c` or at most
/// [`OUTLINE_TOL_M`] beside it; mirrors `ground.wesl`.
fn in_triangle(q: Vec2, a: Vec2, b: Vec2, c: Vec2) -> bool {
    let turn = (b - a).perp_dot(c - a);
    if turn.abs() < 1e-4 {
        return false;
    }
    let beside = |a: Vec2, b: Vec2| {
        (b - a).perp_dot(q - a) * turn.signum() >= -OUTLINE_TOL_M * (b - a).length()
    };
    beside(a, b) && beside(b, c) && beside(c, a)
}

/// Whether a terrain fragment at `p` is inside one of the tubes (and is
/// not drawn); mirrors `ground.wesl`. The tube's cross-section: walls
/// up to the wall height, then a half ellipse up to the crown, from the
/// road surface up.
pub fn inside(p: Vec3, cut: &TunnelCut) -> bool {
    let (wall, crown) = (cut.shape.y, cut.shape.z);
    (0..cut.len()).any(|i| {
        let a = cut.pieces[2 * i];
        let b = cut.pieces[2 * i + 1];
        let d = p - a.truncate();
        let dir = Vec3::new(b.x, 0.0, b.y);
        let along = d.dot(dir);
        let side = d.xz().dot(CutPiece::lateral(b.xy()));
        if along.abs() > a.w.abs() || side.abs() > b.z.abs() {
            return false;
        }
        let (back, front) = (cut.corners[2 * i], cut.corners[2 * i + 1]);
        let q = Vec2::new(along, side);
        if !in_triangle(q, back.xy(), back.zw(), front.zw())
            && !in_triangle(q, back.xy(), front.zw(), front.xy())
        {
            return false;
        }
        let lateral = side.abs() / b.z.abs();
        let h = d.y - along * b.w;
        if h <= 0.0 {
            return false;
        }
        if a.w < 0.0 {
            let more = if b.z < 0.0 { GALLERY_OVER_BOX_M } else { 0.0 };
            return h <= cut.shape.w + more;
        }
        if b.z < 0.0 {
            return true;
        }
        if h <= wall {
            return true;
        }
        let e = (h - wall) / (crown - wall);
        lateral * lateral + e * e <= 1.0
    })
}

/// The pieces to cut for the tunnels `stretches` (from, to distance, as
/// [`crate::tunnel::covered_stretches`] finds them) of `track`: every
/// [`CUT_STEP_M`] where the terrain over the road or at the tube's sides is
/// less than [`CUT_COVER_M`] above the crown, the [`MAX_CUT_PIECES`]
/// nearest to the rider at `rider_m`.
pub fn cut_pieces(
    track: &dyn Track,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    stretches: &[(f64, f64)],
    rider_m: f64,
) -> Vec<CutPiece> {
    let mut out: Vec<(f64, CutPiece)> = Vec::new();
    for &(from, to) in stretches {
        let n = ((to - from) / CUT_STEP_M).ceil().max(1.0) as usize;
        for i in 0..n {
            let d = (from + (i as f64 + 0.5) * CUT_STEP_M).min(to);
            let s = track.sample(d);
            let half = track.road_width_at(d) / 2.0 + TUBE_SIDE_M + CUT_MARGIN_M;
            let low = [-half, 0.0, half]
                .into_iter()
                .filter_map(|l| {
                    let q = s.offset_position(l);
                    ground(q[0], q[2]).map(|h| h - s.position[1])
                })
                .fold(f64::INFINITY, f64::min);
            if low >= TUBE_CROWN_M + CUT_COVER_M {
                continue;
            }
            let piece = CutPiece {
                centre: crate::to_vec3(s.position),
                direction: Vec2::new(s.direction[0] as f32, s.direction[1] as f32),
                // A little overlap, so no sliver stays between two pieces.
                half_length: (CUT_STEP_M / 2.0 + 0.1) as f32,
                half_width: half as f32,
                grade: s.grade as f32,
                corners: CutPiece::square((CUT_STEP_M / 2.0 + 0.1) as f32, half as f32),
                roof: CutRoof::Arch,
            };
            out.push(((d - rider_m).abs(), piece));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(MAX_CUT_PIECES);
    out.into_iter().map(|(_, p)| p).collect()
}

/// Pieces of a straight run are joined up to this length (m), so a long
/// gallery fits into [`MAX_CUT_PIECES`].
pub const MAX_PIECE_M: f64 = 24.0;

/// The pieces to cut for the package's tunnels near the rider at `at`
/// (each its axis samples, sections and mouths, [`ocw_world::tunnels`]):
/// where a roofed stretch's terrain beside or over the road is less than
/// [`CUT_COVER_M`] above its roof (the portals), along galleries, and in
/// front of the mouths everything over the road as far as the ground lies
/// on it (the walls of [`crate::tunnel_mesh`] stand round that cut);
/// straight runs joined up to [`MAX_PIECE_M`], the nearest
/// [`MAX_CUT_PIECES`] to the rider.
pub fn structure_cut_pieces<'a>(
    structures: impl Iterator<
        Item = (
            &'a [ocw_world::tunnels::AxisSample],
            &'a [ocw_world::tunnels::Section],
            &'a [ocw_world::tunnels::mouth::Mouth],
        ),
    >,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    at: [f64; 2],
) -> Vec<CutPiece> {
    use ocw_world::tunnels::{AxisSample, BOX_ROOF_M, COLLAR_M, FRAME_M, SectionKind};
    let mut out: Vec<CutPiece> = Vec::new();
    for (samples, sections, mouths) in structures {
        let kind = |s: f64| {
            sections
                .iter()
                .find(|k| s >= k.from - 1e-6 && s <= k.to + 1e-6)
                .map_or(SectionKind::Open, |k| k.kind)
        };
        let low_cover = |x: &AxisSample, roof: f64| {
            let low = [-x.half, 0.0, x.half]
                .into_iter()
                .filter_map(|l| {
                    let q = x.at(l);
                    ground(q[0], q[1]).map(|h| h - x.road_y)
                })
                .fold(f64::INFINITY, f64::min);
            low < roof + CUT_COVER_M
        };
        let wanted = |x: &AxisSample| match kind(x.s) {
            SectionKind::Gallery { .. } => Some(CutRoof::Gallery),
            SectionKind::Box => low_cover(x, BOX_ROOF_M).then_some(CutRoof::Flat),
            SectionKind::Open => None,
            SectionKind::Bored => low_cover(x, TUBE_CROWN_M).then_some(CutRoof::Arch),
        };
        pieces_along(samples, &wanted, &mut out);
        for m in mouths {
            // The tube's collar, beyond its stretch, and the frame, which
            // stands in front of the edge where the way ends at the portal.
            let roof = match m.kind {
                SectionKind::Bored => Some(CutRoof::Arch),
                SectionKind::Box => Some(CutRoof::Flat),
                _ => None,
            };
            let depth = if roof.is_some() { FRAME_M } else { 0.0 };
            if let Some(roof) = roof
                && samples.len() >= 2
            {
                let total = samples[samples.len() - 1].s;
                let (a, b) = (m.s - m.out * COLLAR_M, m.s);
                let (a, b) = (a.min(b).max(0.0), a.max(b).min(total));
                if b > a {
                    out.push(piece(&lerp(samples, a), &lerp(samples, b), roof));
                }
                if m.road.len() >= 2 {
                    let mut end = front(m, depth);
                    end.road_y -= m.floor_drop(depth);
                    out.push(piece(&m.road[0], &end, roof));
                }
            }
            // The road in front of it, open to the sky.
            let far = m.approach_m();
            if far <= depth || m.road.len() < 2 {
                continue;
            }
            // (The last piece's overlap ends where the walls do.)
            let mut road = vec![front(m, depth)];
            road.extend(
                m.road
                    .iter()
                    .filter(|x| x.s > depth + 1e-6 && x.s < far - PIECE_OVERLAP_M),
            );
            road.push(lerp(&m.road, (far - PIECE_OVERLAP_M).max(depth + 0.05)));
            for x in &mut road {
                x.road_y -= m.floor_drop(x.s);
            }
            pieces_along(&road, &|_| Some(CutRoof::Sky), &mut out);
        }
    }
    nearest_pieces(out.into_iter(), at)
}

/// The frame's front, `depth` straight out of the portal's plane, as
/// [`crate::tunnel_mesh`] builds it.
fn front(m: &ocw_world::tunnels::mouth::Mouth, depth: f64) -> ocw_world::tunnels::AxisSample {
    let x = m.road[0];
    ocw_world::tunnels::AxisSample {
        s: depth,
        p: [x.p[0] + x.dir[0] * depth, x.p[1] + x.dir[1] * depth],
        road_y: lerp(&m.road, depth).road_y,
        ..x
    }
}

/// The point of `samples` at `s` (interpolated).
fn lerp(samples: &[ocw_world::tunnels::AxisSample], s: f64) -> ocw_world::tunnels::AxisSample {
    let i = samples
        .partition_point(|x| x.s < s)
        .clamp(1, samples.len() - 1);
    let (a, b) = (samples[i - 1], samples[i]);
    let t = ((s - a.s) / (b.s - a.s).max(1e-9)).clamp(0.0, 1.0);
    let mix = |a: f64, b: f64| a + (b - a) * t;
    let dir = [mix(a.dir[0], b.dir[0]), mix(a.dir[1], b.dir[1])];
    let l = dir[0].hypot(dir[1]).max(1e-6);
    ocw_world::tunnels::AxisSample {
        s,
        p: [mix(a.p[0], b.p[0]), mix(a.p[1], b.p[1])],
        road_y: mix(a.road_y, b.road_y),
        dir: [dir[0] / l, dir[1] / l],
        half: a.half.max(b.half),
        ..a
    }
}

/// The straight piece from `a` to `b`, its ends along those samples' own
/// sides (as the walls stand).
fn piece(
    a: &ocw_world::tunnels::AxisSample,
    b: &ocw_world::tunnels::AxisSample,
    roof: CutRoof,
) -> CutPiece {
    let len = (b.p[0] - a.p[0]).hypot(b.p[1] - a.p[1]).max(1e-6);
    let direction = [(b.p[0] - a.p[0]) / len, (b.p[1] - a.p[1]) / len];
    let centre = [(a.p[0] + b.p[0]) / 2.0, (a.p[1] + b.p[1]) / 2.0];
    let corner = |x: &ocw_world::tunnels::AxisSample, side: f64, out: f64| {
        let q = x.at(side * (x.half + CUT_MARGIN_M));
        // (A little longer, so the next piece overlaps.)
        let d = [
            q[0] - centre[0] + out * PIECE_OVERLAP_M * direction[0],
            q[1] - centre[1] + out * PIECE_OVERLAP_M * direction[1],
        ];
        Vec2::new(
            (d[0] * direction[0] + d[1] * direction[1]) as f32,
            (d[1] * direction[0] - d[0] * direction[1]) as f32,
        )
    };
    let corners = [
        corner(a, -1.0, -1.0),
        corner(a, 1.0, -1.0),
        corner(b, -1.0, 1.0),
        corner(b, 1.0, 1.0),
    ];
    let most = corners.iter().fold(Vec2::ZERO, |m, c| m.max(c.abs()));
    // Where the road leaves a line at an angle, the piece's corners lie far
    // along its short middle: the slope between the two would lift the cut
    // off the floor there. Level then, at the lower end.
    let turned = [a.dir, b.dir]
        .iter()
        .any(|d| d[0] * direction[0] + d[1] * direction[1] < 0.98);
    let (y, grade) = if turned {
        (a.road_y.min(b.road_y), 0.0)
    } else {
        ((a.road_y + b.road_y) / 2.0, (b.road_y - a.road_y) / len)
    };
    // At a gentler bend on a gradient the road's sides lie lower at a slanted
    // end than the slope says there: down to the lowest corner, or a few
    // centimetres of ground stay on the road (Andorra, 2026-12-26: 2 - 4 cm
    // in the portal of way 6242756).
    let lift = (corners.iter().zip([a, a, b, b]))
        .map(|(c, x)| y + grade * f64::from(c.x) - x.road_y)
        .fold(0.0, f64::max);
    let overlap = PIECE_OVERLAP_M * grade.abs();
    let y = y - (lift - overlap).max(0.0);
    CutPiece {
        centre: Vec3::new(
            centre[0] as f32,
            y as f32 + crate::ROAD_SURFACE_LIFT_M - CUT_UNDER_M,
            centre[1] as f32,
        ),
        direction: Vec2::new(direction[0] as f32, direction[1] as f32),
        half_length: most.x,
        half_width: most.y,
        grade: grade as f32,
        corners,
        roof,
    }
}

/// Pieces along `samples` where `wanted` says how high, straight runs
/// joined.
fn pieces_along(
    samples: &[ocw_world::tunnels::AxisSample],
    wanted: &dyn Fn(&ocw_world::tunnels::AxisSample) -> Option<CutRoof>,
    out: &mut Vec<CutPiece>,
) {
    let roofs: Vec<Option<CutRoof>> = samples.iter().map(wanted).collect();
    let step = |i: usize| roofs[i].or(roofs[i + 1]);
    let mut i = 0;
    while i + 1 < samples.len() {
        let Some(roof) = step(i) else {
            i += 1;
            continue;
        };
        // Extend while straight and wanted.
        let a = samples[i];
        // The road between lies on the line: the ground is cut from there up.
        let level = |to: usize| {
            let b = samples[to];
            samples[i..to].iter().all(|x| {
                let t = (x.s - a.s) / (b.s - a.s).max(1e-9);
                (a.road_y + (b.road_y - a.road_y) * t - x.road_y).abs() < LEVEL_M
            })
        };
        let mut j = i + 1;
        while j + 1 < samples.len()
            && step(j) == Some(roof)
            && samples[j + 1].s - a.s <= MAX_PIECE_M
            && a.dir[0] * samples[j + 1].dir[0] + a.dir[1] * samples[j + 1].dir[1] > 0.9998
            && level(j + 1)
        {
            j += 1;
        }
        out.push(piece(&a, &samples[j], roof));
        i = j;
    }
}

/// The [`MAX_CUT_PIECES`] of `pieces` nearest to `at` (x, z).
pub fn nearest_pieces(pieces: impl Iterator<Item = CutPiece>, at: [f64; 2]) -> Vec<CutPiece> {
    let mut out: Vec<(f64, CutPiece)> = pieces
        .map(|p| {
            let d = (f64::from(p.centre.x) - at[0]).hypot(f64::from(p.centre.z) - at[1]);
            (d, p)
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.truncate(MAX_CUT_PIECES);
    out.into_iter().map(|(_, p)| p).collect()
}

pub struct TunnelCutPlugin;

impl Plugin for TunnelCutPlugin {
    fn build(&self, app: &mut App) {
        embedded_asset!(app, "ground.wesl");
        app.add_plugins(MaterialPlugin::<TerrainMaterial>::default())
            .add_systems(
                PostUpdate,
                update_cuts.run_if(resource_exists::<crate::tunnel::Tunnels>),
            );
    }
}

/// Hands the current cut to every terrain material (also to ones created
/// after the last change).
fn update_cuts(
    tunnels: Res<crate::tunnel::Tunnels>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    let cut = &tunnels.cut;
    let stale: Vec<_> = materials
        .iter()
        .filter(|(_, m)| m.extension.cut() != *cut)
        .map(|(id, _)| id)
        .collect();
    for id in stale {
        if let Some(mut m) = materials.get_mut(id) {
            m.extension.set_cut(cut);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::Route;

    /// A straight road along +x at 100 m, 6 m wide.
    fn road() -> Route {
        let pts = (0..=400)
            .map(|i| [f64::from(i) * 5.0, 100.0, 0.0])
            .collect();
        Route::from_points("flat", "Flat", pts, false, 6.0).unwrap()
    }

    /// A hill rising at 30 % from x = 800 (the entry portal), conformed
    /// terrain before it.
    fn slope(x: f64, _z: f64) -> Option<f64> {
        Some(if x < 800.0 {
            99.7
        } else {
            100.0 + (x - 800.0) * 0.3
        })
    }

    /// Regression (scene `tunnel-video`): at the Steg tunnel's entry the
    /// hillside – a 10 m terrain grid – sloped through the tube and showed
    /// as a dark-green wall inside it. The terrain inside the tube is cut
    /// away at the portal; beside, above and below the tube it stays.
    #[test]
    fn the_terrain_inside_the_tube_is_cut_at_the_portal() {
        let r = road();
        let stretches = crate::tunnel::covered_stretches(&r, &slope, 0.0, 2000.0);
        assert_eq!(stretches.len(), 1, "{stretches:?}");
        let pieces = cut_pieces(&r, &slope, &stretches, 790.0);
        assert!(!pieces.is_empty());
        // Only near the portal: deep in the hill the terrain is far above.
        let cover_at = |x: f32| (x - 800.0) * 0.3;
        assert!(
            pieces.iter().all(|p| cover_at(p.centre.x - p.half_length)
                < (TUBE_CROWN_M + CUT_COVER_M) as f32 + 1.0),
            "{pieces:?}"
        );
        let cut = TunnelCut::new(&pieces);
        let half = (3.0 + TUBE_SIDE_M) as f32;
        // The hillside where it runs through the tube: cut.
        for x in [802.0f32, 805.0, 810.0, 815.0] {
            let h = cover_at(x);
            for z in [-half + 0.2, 0.0, half - 0.2] {
                let p = Vec3::new(x, 100.0 + h, z);
                if h < TUBE_WALL_M as f32 {
                    assert!(inside(p, &cut), "{p}");
                }
            }
        }
        // Beside the tube, under the road and above the crown: kept.
        assert!(!inside(Vec3::new(805.0, 101.0, half + 0.5), &cut));
        assert!(!inside(Vec3::new(805.0, 99.9, 0.0), &cut));
        assert!(!inside(
            Vec3::new(805.0, 100.0 + TUBE_CROWN_M as f32 + 0.2, 0.0),
            &cut
        ));
        // In the arch's corner (above the wall, near the side): kept.
        assert!(!inside(
            Vec3::new(805.0, 100.0 + TUBE_CROWN_M as f32 - 0.1, half - 0.1),
            &cut
        ));
        // No tunnel, nothing cut.
        assert!(cut_pieces(&r, &slope, &[], 790.0).is_empty());
        assert!(!inside(Vec3::new(805.0, 101.0, 0.0), &TunnelCut::default()));
    }

    /// Regression (the Arcalís portal, 2026-11-28): the mound's slope in
    /// front of a portal reached into the tube's profile where the camera
    /// follows the rider in, and hid the rider for half a second. The
    /// ground is cut in front of the portal too, open to the sky as far as it
    /// lies over the road, not further out.
    #[test]
    fn the_mound_in_front_of_a_portal_is_cut_where_the_camera_follows() {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, VertexId};
        use ocw_world::tunnels::{Section, SectionKind};
        let e = Edge {
            id: EdgeId(1),
            from: VertexId(0),
            to: VertexId(1),
            points: vec![[0.0, 0.0], [300.0, 0.0]],
            class: RoadClass::Secondary,
            name: None,
            width_m: 6.0,
            bridge: false,
            tunnel: true,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 7,
            profile: vec![100.0; 61],
        };
        // Laid under the road, the mound rising at 1:1.5 from x 92 to the
        // portal at 100, the hill beyond.
        let ground = |x: f64, _z: f64| {
            Some(if x < 92.0 {
                99.7
            } else {
                (100.0 + (x - 92.0) / 1.5).max(99.7)
            })
        };
        let samples = ocw_world::tunnels::probe(&e, &ground);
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
        ];
        let g = ocw_world::graph::RoadGraph {
            vertices: vec![[0.0, 0.0], [300.0, 0.0]],
            edges: vec![e.clone()],
            boundary_vertices: Default::default(),
        };
        let mouths = ocw_world::tunnels::mouth::mouths(&g, &e, &secs, [None; 2], None, &ground);
        let pieces = structure_cut_pieces(
            std::iter::once((&samples[..], &secs[..], &mouths[..])),
            &ground,
            [97.0, 0.0],
        );
        let cut = TunnelCut::new(&pieces);
        // The slope 3 m in front of the portal, 2 m over the road: cut.
        assert!(inside(Vec3::new(97.0, 102.0, 0.0), &cut), "{pieces:?}");
        // … and nothing of the hill stays hanging over the road there.
        assert!(inside(Vec3::new(97.0, 112.0, 0.0), &cut), "{pieces:?}");
        assert!(!inside(Vec3::new(97.0, 102.0, 4.2), &cut), "{pieces:?}");
        // Over the tube the hill stays.
        assert!(!inside(Vec3::new(104.0, 107.0, 0.0), &cut), "{pieces:?}");
        // 20 m out on the open road: nothing cut.
        assert!(!inside(Vec3::new(80.0, 101.0, 0.0), &cut));
    }

    /// Round a bend no wedge of ground is left on the outer side of a
    /// gallery (Tenerife, 2026-12-26: way 23322059, 1.6 m high on its road).
    #[test]
    fn no_wedge_of_ground_is_left_at_a_bend() {
        use ocw_world::tunnels::{AxisSample, Section, SectionKind};
        let turn = 20.0f64.to_radians();
        let out = [turn.cos(), turn.sin()];
        // 20 m along x, then 20 m turned; every 2 m.
        let samples: Vec<AxisSample> = (0..=20)
            .map(|i| {
                let s = f64::from(i) * 2.0;
                let (p, dir) = if s < 20.0 {
                    ([s, 0.0], [1.0, 0.0])
                } else {
                    let t = s - 20.0;
                    ([20.0 + out[0] * t, out[1] * t], out)
                };
                AxisSample {
                    s,
                    p,
                    road_y: 100.0,
                    dir,
                    half: 4.0,
                    cover: [0.0; 5],
                    centre: 1.0,
                    side: [1.0; 2],
                }
            })
            .collect();
        let secs = [Section {
            from: 0.0,
            to: 40.0,
            kind: SectionKind::Gallery { hill_right: true },
        }];
        let pieces = structure_cut_pieces(
            std::iter::once((&samples[..], &secs[..], &[][..])),
            &|_, _| Some(101.0),
            [20.0, 0.0],
        );
        let cut = TunnelCut::new(&pieces);
        // The outer side (left) at the bend, all round the turn.
        for k in 0..=10 {
            let a = turn * f64::from(k) / 10.0;
            let p = [20.0 + 3.8 * a.sin(), -3.8 * a.cos()].map(|v| v as f32);
            assert!(
                inside(Vec3::new(p[0], 101.0, p[1]), &cut),
                "{k}: {pieces:?}"
            );
        }
        assert!(!inside(Vec3::new(20.0, 101.0, -4.5), &cut));
        assert!(!inside(Vec3::new(-0.5, 101.0, 0.0), &cut));
    }

    /// On a climbing bend the ground is cut down to the road on both of its
    /// sides, whose rows turn with the road (Andorra, 2026-12-26: way
    /// 6242756, 2 – 4 cm of ground left in the portal).
    #[test]
    fn the_cut_reaches_down_to_the_road_on_a_climbing_bend() {
        use ocw_world::tunnels::{AxisSample, Section, SectionKind};
        let (turn, grade) = (10.0f64.to_radians(), 0.15);
        let out = [turn.cos(), turn.sin()];
        let samples: Vec<AxisSample> = (0..=20)
            .map(|i| {
                let s = f64::from(i) * 2.0;
                let (p, dir) = if s < 20.0 {
                    ([s, 0.0], [1.0, 0.0])
                } else {
                    let t = s - 20.0;
                    ([20.0 + out[0] * t, out[1] * t], out)
                };
                AxisSample {
                    s,
                    p,
                    road_y: 100.0 + s * grade,
                    dir,
                    half: 4.0,
                    cover: [0.0; 5],
                    centre: 1.0,
                    side: [1.0; 2],
                }
            })
            .collect();
        let secs = [Section {
            from: 0.0,
            to: 40.0,
            kind: SectionKind::Bored,
        }];
        let pieces = structure_cut_pieces(
            std::iter::once((&samples[..], &secs[..], &[][..])),
            &|_, _| Some(101.0),
            [20.0, 0.0],
        );
        let cut = TunnelCut::new(&pieces);
        // The road between its rows, as it is drawn: 2 cm over it is cut.
        let lift = f64::from(crate::ROAD_SURFACE_LIFT_M);
        for w in samples.windows(2).skip(6).take(8) {
            for l in [-3.0, -1.5, 0.0, 1.5, 3.0] {
                for t in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let (a, b) = (w[0].at(l), w[1].at(l));
                    let y = w[0].road_y + (w[1].road_y - w[0].road_y) * t;
                    let q = Vec3::new(
                        (a[0] + (b[0] - a[0]) * t) as f32,
                        (y + lift + 0.02) as f32,
                        (a[1] + (b[1] - a[1]) * t) as f32,
                    );
                    assert!(inside(q, &cut), "s {} side {l} at {t}", w[0].s);
                }
            }
        }
    }

    /// The cut starts at the road in a dip too: one long piece's straight
    /// floor lies over the road there and left the ground under it on the
    /// road (Andorra, 2026-12-26: way 6242756, up to 8 cm).
    #[test]
    fn the_cut_follows_the_road_through_a_dip() {
        use ocw_world::tunnels::{AxisSample, Section, SectionKind};
        // 40 m through a dip, 0.1 % of gradient per metre.
        let y = |s: f64| 100.0 + (s - 20.0) * (s - 20.0) * 0.0005;
        let samples: Vec<AxisSample> = (0..=20)
            .map(|i| {
                let s = f64::from(i) * 2.0;
                AxisSample {
                    s,
                    p: [s, 0.0],
                    road_y: y(s),
                    dir: [1.0, 0.0],
                    half: 4.0,
                    cover: [0.0; 5],
                    centre: 1.0,
                    side: [1.0; 2],
                }
            })
            .collect();
        let secs = [Section {
            from: 0.0,
            to: 40.0,
            kind: SectionKind::Bored,
        }];
        let ground = |_: f64, _: f64| Some(101.0);
        let pieces = structure_cut_pieces(
            std::iter::once((&samples[..], &secs[..], &[][..])),
            &ground,
            [20.0, 0.0],
        );
        let cut = TunnelCut::new(&pieces);
        let lift = f64::from(crate::ROAD_SURFACE_LIFT_M);
        for s in 1..40 {
            let s = f64::from(s);
            let q = Vec3::new(s as f32, (y(s) + lift + 0.015) as f32, 0.0);
            assert!(inside(q, &cut), "{s}: {pieces:?}");
        }
    }

    #[test]
    fn the_cut_follows_the_road_gradient_and_keeps_the_nearest_pieces() {
        // A 10 % climb along +x: the cut is measured from the road surface
        // at each point, not from the piece's middle.
        let pts = (0..=200)
            .map(|i| [f64::from(i) * 5.0, f64::from(i) * 0.5, 0.0])
            .collect();
        let r = Route::from_points("climb", "Climb", pts, false, 6.0).unwrap();
        let piece = CutPiece {
            centre: Vec3::new(500.0, 50.0, 0.0),
            direction: Vec2::X,
            half_length: 1.1,
            half_width: 4.0,
            grade: 0.1,
            corners: CutPiece::square(1.1, 4.0),
            roof: CutRoof::Arch,
        };
        let cut = TunnelCut::new(&[piece]);
        assert!(inside(Vec3::new(501.0, 50.1 + 0.2, 0.0), &cut));
        assert!(!inside(Vec3::new(501.0, 50.1 - 0.05, 0.0), &cut));
        // A slanted front end reaches further on its one side.
        let mut corners = piece.corners;
        corners[3].x += 2.0;
        let bent = TunnelCut::new(&[CutPiece {
            half_length: 3.1,
            corners,
            ..piece
        }]);
        for (z, far) in [(3.0, true), (-3.0, false)] {
            let p = Vec3::new(502.0, 50.6, z);
            assert!(!inside(p, &cut));
            assert_eq!(inside(p, &bent), far, "{z}");
        }
        // Many tunnels: at most MAX_CUT_PIECES, the nearest.
        let low = |_: f64, _: f64| Some(-10.0);
        let all = cut_pieces(&r, &low, &[(0.0, 1000.0)], 500.0);
        assert_eq!(all.len(), MAX_CUT_PIECES);
        assert!(all.iter().all(|p| (p.centre.x - 500.0).abs() < 70.0));
    }

    #[test]
    fn every_terrain_material_gets_the_cut() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<TerrainMaterial>()
            .init_resource::<crate::tunnel::Tunnels>()
            .add_systems(Update, update_cuts);
        let a = app
            .world_mut()
            .resource_mut::<Assets<TerrainMaterial>>()
            .add(terrain_material(
                StandardMaterial::default(),
                &TunnelCut::default(),
            ));
        let piece = CutPiece {
            centre: Vec3::ZERO,
            direction: Vec2::X,
            half_length: 1.0,
            half_width: 4.0,
            grade: 0.0,
            corners: CutPiece::square(1.0, 4.0),
            roof: CutRoof::Arch,
        };
        app.world_mut().resource_mut::<crate::tunnel::Tunnels>().cut = TunnelCut::new(&[piece]);
        app.update();
        let mats = app.world().resource::<Assets<TerrainMaterial>>();
        assert_eq!(mats.get(&a).unwrap().extension.cut().len(), 1);
    }
}
