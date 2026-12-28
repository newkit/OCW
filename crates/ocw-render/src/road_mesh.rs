//! Road strip meshes (spec §4.4, §4.6 step 6, §14 Phase 8 T5): the
//! carriageway with its marking code, kerbs and sidewalks in towns, the
//! shoulder that blends the road edge into the terrain, retaining walls
//! where the terrain falls away, and the overlays of the crossings, stop
//! and give-way lines.
//!
//! Every vertex carries what `road.wesl` needs:
//! - `uv` = (across, along) in metres: across from the road's centre (+
//!   right of the strip's direction), along the road edge's arc length
//!   (dashes, wear and textures run on across tiles);
//! - `uv_b.x` = layer + 8 · [`Kind`] + 64 · extra (cycle lanes, track),
//!   `uv_b.y` = the strip's lines code ([`MarkCode::lines_code`]); an
//!   overlay's `uv_b.y` is its crossing kind + 4 · half;
//! - the colour: rgb the far colour, alpha the road's half width.
//!
//! **Road edge (the "slab" fix):** the road surface is drawn
//! [`crate::ROAD_SURFACE_LIFT_M`] above the profile and the terrain is
//! settled at least 5 cm below it (§4.8.3), so on flat ground a vertical
//! edge face showed as a light slab edge above the terrain (Las Cañadas).
//! Now a short lip (3 cm) leads to a sloping **shoulder** – a verge of the
//! shoulder material – that ends just under the terrain surface 0.4 m to
//! 2.7 m beside the road, depending on how far the ground lies below the
//! edge (1 : 1.5); a skirt below its outer edge closes any gap. Where the
//! ground lies more than 1.5 m below the edge (the upper leg of a
//! hairpin, a road above another), a retaining wall goes down to the
//! ground as before. Riders still stand on the strip surface (spec 2.47).

use bevy::prelude::*;
use ocw_world::RoadSurface;
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::{CrossingKind, KERB_LAYER, MarkCode, MarkingStyle, SIDEWALK_LAYER};

use crate::package::MeshArrays;

/// Plain skirt depth below the road surface where there is no terrain.
pub const EDGE_DEPTH_M: f32 = 2.0;
/// Deepest retaining wall drawn under a road edge (m).
pub const MAX_WALL_M: f32 = 40.0;
pub use ocw_world::road_dress::{
    SHOULDER_MAX_DROP_M, SHOULDER_MIN_M, SHOULDER_SINK_M, SHOULDER_SLOPE, SHOULDER_STEP_M,
    VERGE_WIDEN,
};
/// The skirt hangs this far below the shoulder's outer edge.
pub const SKIRT_M: f32 = 0.3;
/// Overlays (crossings) lie this far above the road surface.
pub const OVERLAY_LIFT_M: f32 = 0.012;
/// Overlays reach this far beyond their painted length (the filtered
/// edges of the paint).
pub const OVERLAY_MARGIN_M: f32 = 0.25;
use ocw_world::road_dress::SIDEWALK_FALL;

/// What a vertex belongs to (`uv_b.x / 8 % 8` in the shader).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    Surface = 0,
    /// Lip, skirts and retaining walls.
    Wall = 1,
    Shoulder = 2,
    Kerb = 3,
    Sidewalk = 4,
    /// A transverse marking overlay.
    Crossing = 5,
}

/// The first extra texture coordinate of a vertex.
pub fn code_b(layer: u8, kind: Kind, extra: u32) -> f32 {
    (u32::from(layer) + 8 * kind as u32 + 64 * extra) as f32
}

/// The wear's fade on a junction surface (spec 4.6 *Wear on junction
/// surfaces*) travels as a negative fraction of `uv_b.x`: `code_b(…) −
/// WEAR_FADE_CODE · (1 − weight)`; `road.wesl` keeps `weight` of the grass,
/// the ruts and the tyre tracks. The rounded code is unchanged (the dead
/// ends' fade, `crate::road_ends`, uses the positive fraction).
pub const WEAR_FADE_CODE: f32 = 0.4;

/// The wear a `uv_b.x` keeps (1 all – 0 none), as `road.wesl` reads it.
pub fn decode_wear(x: f32) -> f32 {
    1.0 - ((x.round() - x) / WEAR_FADE_CODE).clamp(0.0, 1.0)
}

/// Decodes [`code_b`]: (layer, kind, extra).
pub fn decode_b(x: f32) -> (u8, u8, u32) {
    let c = x.round() as u32;
    ((c & 7) as u8, (c >> 3 & 7) as u8, c >> 6)
}

fn lin(r: f32, g: f32, b: f32) -> [f32; 3] {
    [r * r, g * g, b * b]
}

/// Flat colours of the road parts where no material library gives their
/// means (linear).
pub const EDGE_COLOUR: [f32; 3] = [0.2025, 0.1849, 0.1444];
pub const SIDEWALK_COLOUR: [f32; 3] = [0.25, 0.24, 0.22];
pub const KERB_COLOUR: [f32; 3] = [0.36, 0.35, 0.33];

/// The shoulder beside a road edge at `top` (the edge of the drawn
/// surface) going out along `out`: one profile for every drop (spec 4.8.3
/// *Road edge into the terrain*, decision 2026-12-18) – a verge sloping
/// down to the ground, at most [`SHOULDER_MAX_DROP_M`] deep at its widest,
/// then a wall (the skirt below its outer edge) for whatever drop is left.
/// The width and both heights change smoothly with the drop: no point
/// turns from a verge into a wall (the old saw teeth where the drop
/// hovered near 1.5 m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shoulder {
    /// Horizontal width (m).
    pub width: f32,
    /// Height of its outer edge.
    pub outer_y: f32,
    /// Bottom of the skirt or wall below the outer edge.
    pub bottom_y: f32,
}

impl Shoulder {
    /// How high the wall below the outer edge stands above the ground
    /// there (m; 0 where the verge reaches the ground).
    pub fn wall_m(&self) -> f32 {
        (self.outer_y - (self.bottom_y + SKIRT_M)).max(0.0)
    }
}

/// The shoulder at a road edge: `ground` is the terrain surface height at
/// (x, z) (`None` beyond the package's tiles), `narrow` keeps it at its
/// narrowest (junction zones, where other roads come in).
pub fn shoulder(
    top: Vec3,
    out: Vec3,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    narrow: bool,
) -> Shoulder {
    shoulder_blend(top, out, ground, if narrow { 1.0 } else { 0.0 })
}

/// [`shoulder`] between its own width (`narrow` 0) and its narrowest (1).
pub fn shoulder_blend(
    top: Vec3,
    out: Vec3,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    narrow: f32,
) -> Shoulder {
    shoulder_sized(top, out, ground, narrow, None)
}

/// [`shoulder_blend`], or `width` wide where given (narrower than its
/// own: the verge slopes steeper, at most as deep).
pub fn shoulder_sized(
    top: Vec3,
    out: Vec3,
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    narrow: f32,
    width: Option<f32>,
) -> Shoulder {
    let at = |d: f32| {
        let o = top + out * d;
        ground(o.x, o.z)
    };
    let Some(v) = ocw_world::road_dress::verge(top.y, at, narrow, width) else {
        return Shoulder {
            width: SHOULDER_MIN_M,
            outer_y: top.y - SHOULDER_STEP_M - 0.1,
            bottom_y: top.y - EDGE_DEPTH_M,
        };
    };
    let (width, outer_y, g) = (v.width, v.outer_y, v.ground_y);
    let bottom_y = (outer_y.min(g) - SKIRT_M)
        .max(top.y - MAX_WALL_M)
        .min(outer_y - SKIRT_M);
    Shoulder {
        width,
        outer_y,
        bottom_y,
    }
}

/// The carriageways a road's side dress is cut back at (spec 4.8.3 *Road
/// edge into the terrain*), and the surface being drawn (left out).
#[derive(Clone, Copy)]
pub struct Clip<'a> {
    pub ways: &'a crate::carriageways::Carriageways,
    pub own: crate::carriageways::Owner,
}

/// How the strips of a tile are drawn: the colours of the library's road
/// layers (by layer, linear; the far colour), the terrain, the bridge
/// decks.
pub struct RoadContext<'a> {
    pub colours: Option<&'a [[f32; 3]]>,
    pub ground: &'a dyn Fn(f32, f32) -> Option<f32>,
    /// Whether a point of a road edge lies on a bridge deck (no shoulder,
    /// no skirt, no sidewalk: the deck has its own sides).
    pub deck: &'a dyn Fn([f32; 3]) -> bool,
    pub style: &'a MarkingStyle,
    /// The dead ends near the tile (x, z): the road graph's vertices where
    /// one road ends, not cut by the region's border
    /// ([`crate::road_ends::tile_dead_ends`]). A strip ending there gets a
    /// round cap, an unpaved one fades into the ground (spec 4.4 *Dead
    /// ends*, step 1).
    pub dead_ends: &'a [[f32; 2]],
    /// The other carriageways of the tile: a verge or wall that would
    /// reach over one ends at its edge (`None`: [`road_meshes`] takes its
    /// strips').
    pub clip: Option<Clip<'a>>,
    /// The ways passing under the tile's roads (spec 4.8.6 *Rule: a way
    /// under a road stays open*): over them the road is a deck – its edge
    /// the deck's face, no verge and no wall down into the opening.
    pub passages: Option<&'a crate::passages::TilePassages>,
}

impl RoadContext<'_> {
    pub(crate) fn colour(&self, layer: u8, fallback: [f32; 3]) -> [f32; 3] {
        self.colours
            .and_then(|c| c.get(usize::from(layer)))
            .copied()
            .unwrap_or(fallback)
    }
}

/// The road meshes of a tile: surfaces with kerbs, sidewalks, shoulders
/// and walls (opaque), and the transverse marking overlays (blended).
#[derive(Default)]
pub struct RoadMeshes {
    pub roads: MeshArrays,
    pub overlays: MeshArrays,
    /// The roads as drawn from afar ([`far_road_mesh`]; only the tiles'
    /// meshes have them, `package::tile_road_meshes`).
    pub far: MeshArrays,
}

pub use ocw_world::junction::MAX_MITRE;

/// The direction to the right at point `i` of a strip and its mitre
/// ([`ocw_world::junction::mitred_right`]; spec 4.4 *Road surface without
/// holes*: without it a bend of 40° drew the road 6 % narrower at the
/// point and the outside of a sharp vertex was open between the quads).
fn mitred_right(p: &[Vec3], i: usize) -> (Vec3, f32) {
    let pts: Vec<[f32; 3]> = p[i.saturating_sub(1)..(i + 2).min(p.len())]
        .iter()
        .map(|q| q.to_array())
        .collect();
    let (r, mitre) = ocw_world::junction::mitred_right(&pts, i.min(1));
    (Vec3::new(r[0], 0.0, r[1]), mitre)
}

/// Whether the turn at point `i` is sharper than a mitre can keep the
/// road's width round ([`MAX_MITRE`]): its outer corner gets a round fan
/// ([`outer_fan`]). The turn's outer side: −1 left, +1 right.
fn sharp_turn(p: &[Vec3], i: usize) -> Option<f32> {
    if i == 0 || i + 1 >= p.len() {
        return None;
    }
    let d0 = (p[i] - p[i - 1]).with_y(0.0).normalize_or_zero();
    let d1 = (p[i + 1] - p[i]).with_y(0.0).normalize_or_zero();
    if d0 == Vec3::ZERO || d1 == Vec3::ZERO {
        return None;
    }
    let b = (d0 + d1).normalize_or_zero();
    if b != Vec3::ZERO && b.dot(d0) >= 1.0 / MAX_MITRE {
        return None;
    }
    // Turning right (towards +z when heading +x) leaves the outside left.
    let turn = d0.x * d1.z - d0.z * d1.x;
    Some(if turn > 0.0 { -1.0 } else { 1.0 })
}

/// The look of a carriageway's vertices (for the fans at its corners).
#[derive(Clone, Copy)]
pub(crate) struct SurfaceLook {
    pub far: [f32; 3],
    pub half: f32,
    pub b: [f32; 2],
}

/// A round fan of carriageway round `c` from corner `a` to corner `b`
/// through direction `via` (the outside of a sharp turn, or between two strips meeting
/// at an angle; spec 4.4 *Road surface without holes*): the wedge between
/// two square row ends, which was open. `u_rim` is the corners' across
/// coordinate (± the half width), `v` the along coordinate there. Every
/// triangle faces up.
fn outer_fan(
    m: &mut MeshArrays,
    c: Vec3,
    [a, b]: [Vec3; 2],
    via: Vec3,
    look: SurfaceLook,
    u_rim: f32,
    v: f32,
) {
    let (va, vb) = ((a - c).with_y(0.0), (b - c).with_y(0.0));
    let (ra, rb) = (va.length(), vb.length());
    if ra < 1e-3 || rb < 1e-3 {
        return;
    }
    let (aa, ab) = (va.z.atan2(va.x), vb.z.atan2(vb.x));
    let mut span = ab - aa;
    while span > std::f32::consts::PI {
        span -= std::f32::consts::TAU;
    }
    while span < -std::f32::consts::PI {
        span += std::f32::consts::TAU;
    }
    if span.abs() < 1e-3 {
        return;
    }
    // Round the side `via` points to (a turn back has both ways open).
    let mid = aa + span / 2.0;
    if Vec3::new(mid.cos(), 0.0, mid.sin()).dot(via) < 0.0 {
        span -= std::f32::consts::TAU * span.signum();
    }
    let pieces = (span.abs() / 15f32.to_radians()).ceil().max(1.0) as u32;
    let base = m.positions.len() as u32;
    let code = |m: &mut MeshArrays, q: Vec3, uv: [f32; 2]| {
        vertex(m, q, Vec3::Y, look.far, look.half, uv, look.b);
    };
    // Polar road coordinates: across grows with the radius (tyre tracks
    // and wear run round the bend), along with the arc (no rings of the
    // surface's noise).
    code(m, c, [0.0, v]);
    for k in 0..=pieces {
        let t = k as f32 / pieces as f32;
        let ang = aa + span * t;
        let r = ra + (rb - ra) * t;
        let y = a.y + (b.y - a.y) * t;
        let q = Vec3::new(c.x + r * ang.cos(), y, c.z + r * ang.sin());
        code(m, q, [u_rim, v + (span * t).abs() * r]);
    }
    for k in 0..pieces {
        let (i, j) = (base + 1 + k, base + 2 + k);
        let (pc, pi, pj) = (
            Vec3::from(m.positions[base as usize]),
            Vec3::from(m.positions[i as usize]),
            Vec3::from(m.positions[j as usize]),
        );
        // Up-facing: negative 2D cross product in (x, z).
        let d = (pi.xz() - pc.xz()).perp_dot(pj.xz() - pc.xz());
        if d < 0.0 {
            m.indices.extend([base, i, j]);
        } else {
            m.indices.extend([base, j, i]);
        }
    }
}

/// One end of a drawn carriageway: where strips meet at a way split
/// without a junction surface, the wedge between their square ends on the
/// outside of the bend gets a fan ([`joint_fans`]).
#[derive(Clone, Copy)]
pub(crate) struct StripEnd {
    /// The end point (drawn, lifted).
    pub at: Vec3,
    /// The end row [left, right] (drawn, lifted).
    pub row: [Vec3; 2],
    /// Horizontal direction out of the strip at this end.
    pub out: Vec3,
    look: SurfaceLook,
    v: f32,
}

/// Strip ends nearer than this horizontally (and within
/// [`JOINT_DY_M`] in height) meet (m).
pub const JOINT_M: f32 = 0.05;
/// See [`JOINT_M`] (m).
pub const JOINT_DY_M: f32 = 0.5;

/// The fans between strips that meet end to end at an angle (a way
/// split; at a junction without a surface the two that go on straightest; spec 4.4 *Road surface
/// without holes*: the wedge on the outside of the bend between their
/// square ends was a hole – 13,000 of Andorra's hole samples).
fn joint_fans(m: &mut MeshArrays, ends: &[StripEnd]) {
    let key = |p: Vec3| ((p.x / 1.0).floor() as i64, (p.z / 1.0).floor() as i64);
    let mut grid: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::new();
    for (i, e) in ends.iter().enumerate() {
        grid.entry(key(e.at)).or_default().push(i);
    }
    for (i, a) in ends.iter().enumerate() {
        let (cx, cz) = key(a.at);
        let mut others = Vec::new();
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                    let b = &ends[j];
                    if j != i
                        && b.at.xz().distance(a.at.xz()) < JOINT_M
                        && (b.at.y - a.at.y).abs() < JOINT_DY_M
                    {
                        others.push(j);
                    }
                }
            }
        }
        // Two ends at a point; with more (a junction without a surface),
        // the end that goes on straightest from this one, if this one is
        // its straightest too. Each pair once.
        let best = |a: &StripEnd, others: &[usize]| {
            others
                .iter()
                .copied()
                .min_by(|&x, &y| a.out.dot(ends[x].out).total_cmp(&a.out.dot(ends[y].out)))
        };
        let Some(j) = best(a, &others) else {
            continue;
        };
        if others.len() > 1 {
            let back: Vec<usize> = others
                .iter()
                .copied()
                .filter(|&k| k != j)
                .chain(std::iter::once(i))
                .collect();
            if best(&ends[j], &back) != Some(i) {
                continue;
            }
        }
        if j < i {
            continue;
        }
        let b = &ends[j];
        // Arriving along a (against its out direction) and leaving along b.
        let (din, dout) = (a.out, -b.out);
        let turn = din.x * dout.z - din.z * dout.x;
        if turn.abs() < 1e-3 && din.dot(dout) > 0.0 {
            continue;
        }
        // The outside: left of the way on a right turn.
        let outer = Vec3::new(din.z, 0.0, -din.x) * if turn > 0.0 { 1.0 } else { -1.0 };
        let outer_b = Vec3::new(dout.z, 0.0, -dout.x) * if turn > 0.0 { 1.0 } else { -1.0 };
        let pick = |row: [Vec3; 2], c: Vec3, n: Vec3| {
            if (row[0] - c).dot(n) >= (row[1] - c).dot(n) {
                (row[0], -1.0)
            } else {
                (row[1], 1.0)
            }
        };
        let (ca, ua) = pick(a.row, a.at, outer);
        let (cb, _) = pick(b.row, b.at, outer_b);
        if ca.xz().distance(cb.xz()) < 0.01 {
            continue;
        }
        let look = if a.look.half <= b.look.half {
            a.look
        } else {
            b.look
        };
        let via = (din - dout).normalize_or_zero();
        outer_fan(m, a.at, [ca, cb], via, look, ua * look.half, a.v);
    }
}

/// Whether two strip ends are one joint.
fn ends_meet(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).hypot(a[2] - b[2]) < JOINT_M && (a[1] - b[1]).abs() < JOINT_DY_M
}

/// The strips of `roads` ending where one of `open` (a tunnel's open
/// stretch, with its edge) ends: what [`open_joints`] joins them to.
pub(crate) fn meeting(open: &[(usize, RoadStrip)], roads: &[RoadStrip]) -> Vec<RoadStrip> {
    let ends = |s: &RoadStrip| [s.points.first().copied(), s.points.last().copied()];
    let joints: Vec<[f32; 3]> = open.iter().flat_map(|o| ends(&o.1)).flatten().collect();
    let at = |p: [f32; 3]| joints.iter().any(|&j| ends_meet(j, p));
    roads
        .iter()
        .filter(|s| ends(s).into_iter().flatten().any(at))
        .cloned()
        .collect()
}

/// The fans ([`joint_fans`]) between the strips `open` of the tunnels'
/// open stretches, meshed on their own, and the strips `near` of the tile
/// they go on in ([`meeting`]), where just these two meet: the wedge at a bend there
/// showed the ground as a thin line across the road (Ordino, 2026-12-23).
pub(crate) fn open_joints(
    m: &mut MeshArrays,
    open: &[RoadStrip],
    near: &[RoadStrip],
    ctx: &RoadContext<'_>,
) {
    let mut scratch = MeshArrays::default();
    let mut of = |s: &RoadStrip| -> Vec<StripEnd> {
        strip_mesh(
            &mut scratch,
            s,
            ctx,
            &Default::default(),
            None,
            None,
            [false; 2],
        )
        .into_iter()
        .flatten()
        .collect()
    };
    let a: Vec<StripEnd> = open.iter().flat_map(&mut of).collect();
    let b: Vec<StripEnd> = near.iter().flat_map(&mut of).collect();
    for e in &a {
        let at = |x: &&StripEnd| ends_meet(e.at.to_array(), x.at.to_array());
        let other: Vec<&StripEnd> = b.iter().filter(at).collect();
        if let [o] = other[..]
            && a.iter().filter(at).count() == 1
        {
            joint_fans(m, &[*e, *o]);
        }
    }
}

/// Whether a carriageway quad between rows `i` and `i + 1` has a triangle
/// facing down (wound clockwise seen from above: culled, a hole).
fn quad_flipped(e: &[[Vec3; 2]], i: usize) -> bool {
    let (l0, r0) = (e[i][0].xz(), e[i][1].xz());
    let (l1, r1) = (e[i + 1][0].xz(), e[i + 1][1].xz());
    // Up-facing triangles have a negative 2D cross product in (x, z)
    // (`road_holes::tri_at`).
    (r0 - l0).perp_dot(l1 - l0) > 1e-6 || (r1 - r0).perp_dot(l1 - r0) > 1e-6
}

/// Removes the folds of a carriageway's edges (spec 4.4 *Road surface
/// without holes*; Andorra, 2026-11-28): on the inside of a bend tighter
/// than the road's half width – a hairpin of a wide road, a sharp vertex
/// of a coarsely mapped one – the edge offset from the centreline runs
/// backwards, the quads there turn over and the renderer culls them: the
/// road had a hole on the inside of the turn. The inner edge's points of
/// such quads are joined into one pivot (their mean; a strip's end point
/// stays where it is, the next strip or junction surface goes on from
/// it), round which the outer edge fans: every triangle faces up and the
/// road keeps its full width round the outside.
pub(crate) fn unfold_edges(edges: &mut [[Vec3; 2]], p: &[Vec3]) {
    let n = edges.len();
    if n < 2 || p.len() != n {
        return;
    }
    let orig = edges.to_vec();
    // Per side, the range of points each point is joined with.
    let mut lo: [Vec<usize>; 2] = [(0..n).collect(), (0..n).collect()];
    let mut hi = lo.clone();
    for _ in 0..n {
        let Some(i) = (0..n - 1).find(|&i| quad_flipped(edges, i)) else {
            return;
        };
        // The inner side: the edge that gains least along the centreline.
        let c = (p[i + 1] - p[i]).with_y(0.0);
        let gain = |k: usize| (edges[i + 1][k] - edges[i][k]).with_y(0.0).dot(c);
        let k = if gain(0) <= gain(1) { 0 } else { 1 };
        let (a, b) = (lo[k][i], hi[k][i + 1]);
        if a == lo[k][i + 1] && b == hi[k][i] {
            // Already one pivot and still turned over: nothing more to do.
            return;
        }
        let pivot = if a == 0 {
            orig[0][k]
        } else if b == n - 1 {
            orig[n - 1][k]
        } else {
            (a..=b).map(|j| orig[j][k]).sum::<Vec3>() / (b - a + 1) as f32
        };
        for j in a..=b {
            lo[k][j] = a;
            hi[k][j] = b;
            edges[j][k] = pivot;
        }
    }
}

/// Pushes one vertex.
pub(crate) fn vertex(
    m: &mut MeshArrays,
    p: Vec3,
    n: Vec3,
    colour: [f32; 3],
    half: f32,
    uv: [f32; 2],
    b: [f32; 2],
) {
    m.positions.push(p.to_array());
    m.normals.push(n.to_array());
    m.colors.push([colour[0], colour[1], colour[2], half]);
    m.uvs.push(uv);
    m.uvs_b.push(b);
}

/// The far roads' simplification (spec 14I, the `headset` quality): a
/// strip's points are kept where the road leaves a straight line between
/// the kept ones by more than this (m, across or up).
pub const FAR_ROAD_TOLERANCE_M: f32 = 2.0;
/// … and at least every this many metres (the shading of long straights).
pub const FAR_ROAD_MAX_STEP_M: f32 = 150.0;
/// The far roads lie this far above the drawn surface's height: between
/// the kept points the simplified line may dip under the terrain (it is
/// settled only 5 cm below the road), at 1 km or more nobody sees the lift.
pub const FAR_ROAD_LIFT_M: f32 = 0.3;

/// The points of a line kept within `tol` (Douglas–Peucker in 3D) and at
/// most `max_step` apart: indices, the first and the last always.
pub fn simplified(p: &[Vec3], tol: f32, max_step: f32) -> Vec<usize> {
    let n = p.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (p[a], p[b]);
        let d = pb - pa;
        let len2 = d.length_squared();
        let mut worst = (0.0f32, a);
        for (i, q) in p.iter().enumerate().take(b).skip(a + 1) {
            let t = if len2 > 0.0 {
                ((*q - pa).dot(d) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let e = (*q - (pa + d * t)).length();
            if e > worst.0 {
                worst = (e, i);
            }
        }
        if worst.0 > tol || len2 > max_step * max_step {
            let m = if worst.0 > 0.0 { worst.1 } else { (a + b) / 2 };
            keep[m] = true;
            stack.push((a, m));
            stack.push((m, b));
        }
    }
    (0..n).filter(|&i| keep[i]).collect()
}

/// The roads of a tile as drawn from afar (spec 14I, the `headset`
/// quality's road level of detail, `quality::QualityPreset::road_near_m`):
/// the carriageway alone – no shoulders, kerbs, walls, skirts or
/// overlays – along the strips' points simplified within
/// [`FAR_ROAD_TOLERANCE_M`], with the same vertex data as the near mesh
/// (the road material draws both). A few per cent of the near mesh's
/// triangles.
///
/// `narrowed`: per strip its points and edges where a wall stands beside it
/// (spec 4.8.6; [`ocw_world::junction::JunctionSet::narrowed`]): the same
/// edges as near, so the road does not change its width with the distance.
pub fn far_road_mesh(
    strips: &[RoadStrip],
    narrowed: &[Option<ocw_world::junction::Shaped>],
    ctx: &RoadContext<'_>,
) -> MeshArrays {
    far_road_mesh_owned(strips, narrowed, ctx).0
}

/// [`far_road_mesh`] and each triangle's strip.
pub fn far_road_mesh_owned(
    strips: &[RoadStrip],
    narrowed: &[Option<ocw_world::junction::Shaped>],
    ctx: &RoadContext<'_>,
) -> (MeshArrays, Vec<u32>) {
    let mut own: Vec<u32> = Vec::new();
    let mut m = MeshArrays::default();
    let lift = Vec3::Y * (crate::ROAD_SURFACE_LIFT_M + FAR_ROAD_LIFT_M);
    for (si, s) in strips.iter().enumerate() {
        if s.points.len() < 2 {
            continue;
        }
        let shaped = narrowed.get(si).and_then(Option::as_ref);
        let points = shaped.map_or(&s.points, |sh| &sh.points);
        let up = |q: &[f32; 3]| Vec3::from(*q) + lift;
        let all: Vec<Vec3> = points.iter().map(up).collect();
        let mut kept = simplified(&all, FAR_ROAD_TOLERANCE_M, FAR_ROAD_MAX_STEP_M);
        if let Some(sh) = shaped {
            for k in 0..2 {
                let edge: Vec<Vec3> = sh.rows.iter().map(|r| up(&r[k])).collect();
                kept.extend(simplified(&edge, FAR_ROAD_TOLERANCE_M, FAR_ROAD_MAX_STEP_M));
            }
            kept.sort_unstable();
            kept.dedup();
        }
        let p: Vec<Vec3> = kept.iter().map(|&i| all[i]).collect();
        let half = s.width_m / 2.0;
        let layer = s.surface.code();
        let code = MarkCode::of(&s.dress, s.class, s.surface, &s.condition);
        let b = [
            code_b(layer, Kind::Surface, code.extra_code()),
            code.lines_code() as f32,
        ];
        let far = ctx.colour(layer, {
            let c = crate::package::road_colour(s.class, s.surface);
            [c[0], c[1], c[2]]
        });
        let base = m.positions.len() as u32;
        let mut along = s.dress.start_m;
        for i in 0..p.len() {
            if i > 0 {
                along += (p[i] - p[i - 1]).length();
            }
            let (r, mitre) = mitred_right(&p, i);
            for (k, side) in [-half, half].into_iter().enumerate() {
                let at = match shaped {
                    Some(sh) => up(&sh.rows[kept[i]][k]),
                    None => p[i] + r * side * mitre,
                };
                vertex(&mut m, at, Vec3::Y, far, half, [side, along], b);
            }
        }
        for i in 0..p.len() as u32 - 1 {
            let (l0, r0, l1, r1) = (
                base + 2 * i,
                base + 2 * i + 1,
                base + 2 * i + 2,
                base + 2 * i + 3,
            );
            m.indices.extend([l0, r0, l1, r0, r1, l1]);
            own.extend([si as u32; 2]);
        }
    }
    (m, own)
}

/// Quads between two vertex rows of `n` vertices each, starting at `a` and
/// `b` (row k: a + k, b + k); `both`: also the back faces.
fn ribbon(m: &mut MeshArrays, a: u32, b: u32, n: u32, both: bool) {
    for k in 0..n.saturating_sub(1) {
        let (a0, a1, b0, b1) = (a + k, a + k + 1, b + k, b + k + 1);
        m.indices.extend([a0, b0, a1, b0, b1, a1]);
        if both {
            m.indices.extend([a0, a1, b0, b0, a1, b1]);
        }
    }
}

/// The layer of a strip's shoulder: gravel beside paved roads, the road's
/// own material beside unpaved ones.
fn shoulder_layer(surface: RoadSurface) -> u8 {
    match surface {
        RoadSurface::Asphalt | RoadSurface::WornAsphalt | RoadSurface::Paving => {
            RoadSurface::Gravel.code()
        }
        s => s.code(),
    }
}

/// The road meshes of `strips` (a tile's, in its local metres).
/// Where two sidewalks meet at a junction the corner is rounded
/// (`road_corners`): the strips' sidewalks end square at the arc.
pub fn road_meshes(strips: &[RoadStrip], ctx: &RoadContext<'_>) -> RoadMeshes {
    road_meshes_rows(strips, &[], ctx)
}

/// [`road_meshes`] with the carriageway edges of some strips given (strips
/// shaped for a junction surface, `crate::junction_mesh`): those are drawn
/// along their rows and get no sidewalk corner of `road_corners` (the
/// junction surface's outline has its own).
pub fn road_meshes_rows(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
    ctx: &RoadContext<'_>,
) -> RoadMeshes {
    road_meshes_bands(strips, rows, &[], ctx)
}

/// The kerb of a band drawn for a path along a road without a sidewalk
/// of its own (m; J7). 0 while kerbs are off
/// (`road_dress::KERBS_ENABLED`, spec 4.8.10 W2d).
pub const BAND_KERB_M: f32 = ocw_world::road_dress::kerb_used_const(0.08);

/// [`road_meshes_rows`] with the bands of the paths along some strips
/// (J7, §4.8.8 Rule): per point how far beyond the strip's edges [left,
/// right] its sidewalk reaches, at least.
pub fn road_meshes_bands(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
    bands: &[Option<&[[f32; 2]]>],
    ctx: &RoadContext<'_>,
) -> RoadMeshes {
    meshes_owned(strips, rows, bands, ctx, None)
}

/// No strip: a triangle of the fans and corners between strips
/// ([`road_meshes_owned`]).
pub const NO_STRIP: u32 = u32::MAX;

/// [`road_meshes_bands`] with the strip each triangle comes from: per
/// triangle of `roads` and of `overlays` the index of its strip in
/// `strips`, [`NO_STRIP`] for the joint fans and sidewalk corners between
/// strips (spec 4.8.10 W2c (0): the road rules' detectors,
/// `crate::road_rules`).
pub fn road_meshes_owned(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
    bands: &[Option<&[[f32; 2]]>],
    ctx: &RoadContext<'_>,
) -> (RoadMeshes, [Vec<u32>; 2]) {
    let mut owners = [Vec::new(), Vec::new()];
    let m = meshes_owned(strips, rows, bands, ctx, Some(&mut owners));
    (m, owners)
}

/// Records `who` for the triangles added since the last call.
fn own(out: &RoadMeshes, owners: &mut Option<&mut [Vec<u32>; 2]>, who: u32) {
    if let Some(o) = owners.as_deref_mut() {
        for (k, m) in [&out.roads, &out.overlays].into_iter().enumerate() {
            o[k].resize(m.indices.len() / 3, who);
        }
    }
}

fn meshes_owned(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
    bands: &[Option<&[[f32; 2]]>],
    ctx: &RoadContext<'_>,
    mut owners: Option<&mut [Vec<u32>; 2]>,
) -> RoadMeshes {
    let mut out = RoadMeshes::default();
    // The other carriageways the side dress is cut back at (spec 4.8.3):
    // the caller's, or these strips'.
    let own_ways;
    // (The first strip's number among them: its caller's, if it has one.)
    let first = ctx
        .clip
        .map_or(0, |c| if c.own == NO_STRIP { 0 } else { c.own });
    let ways = match ctx.clip {
        Some(c) => c.ways,
        None => {
            own_ways = strip_carriageways(strips, rows);
            &own_ways
        }
    };
    let shaped = |i: usize| rows.get(i).copied().flatten().is_some();
    let mut corners = crate::road_corners::corners(strips);
    corners.retain(|c| c.ends.iter().all(|e| !shaped(e.0)));
    let trims = crate::road_corners::trims(&corners, strips.len());
    let mut ends: Vec<StripEnd> = Vec::with_capacity(2 * strips.len());
    for (i, (s, trim)) in strips.iter().zip(&trims).enumerate() {
        let r = rows.get(i).copied().flatten();
        let band = bands
            .get(i)
            .copied()
            .flatten()
            .filter(|b| b.len() == s.points.len());
        let cut;
        let (sm, r, band) = if r.is_none() && trim.iter().flatten().any(Option::is_some) {
            cut = crate::road_corners::with_cuts(s, trim);
            let band = band.filter(|b| b.len() == cut.points.len());
            (&cut, None, band)
        } else {
            (s, r, band)
        };
        // Dead ends (spec 4.4 *Dead ends*, step 1): a round cap; an
        // unpaved road fades into the ground over its last metres.
        let dead = crate::road_ends::strip_dead_ends(ctx.dead_ends, &sm.points);
        let caps = [dead[0].is_some(), dead[1].is_some()];
        let fade = caps.iter().any(|&c| c) && crate::road_ends::fades(sm.surface);
        let dense;
        let (sm, r, band) = if fade {
            dense = crate::road_ends::densify(sm, r, band, caps);
            (&dense.0, dense.1.as_deref(), dense.2.as_deref())
        } else {
            (sm, r, band)
        };
        let base = out.roads.positions.len();
        let ctx = &RoadContext {
            clip: Some(Clip {
                ways,
                own: first + i as u32,
            }),
            ..*ctx
        };
        ends.extend(
            strip_mesh(&mut out.roads, sm, ctx, trim, r, band, caps)
                .into_iter()
                .flatten(),
        );
        if fade {
            let points: Vec<[f32; 2]> = dead.iter().flatten().copied().collect();
            crate::road_ends::apply_fade(&mut out.roads, base, &points);
        }
        crossing_overlays(&mut out.overlays, s, ctx, r);
        own(&out, &mut owners, i as u32);
    }
    joint_fans(&mut out.roads, &ends);
    for c in &corners {
        crate::road_corners::corner_mesh(&mut out.roads, c, strips, ctx);
    }
    own(&out, &mut owners, NO_STRIP);
    out
}

/// The carriageway edges of a strip: per point [left, right] (drawn
/// heights, before the lift).
pub type Rows = [[[f32; 3]; 2]];

/// A strip's carriageway edges as drawn (lifted): per point [left,
/// right], along `rows` where given.
pub(crate) fn strip_edges(s: &RoadStrip, rows: Option<&Rows>) -> Vec<[Vec3; 2]> {
    let lift = Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
    let p: Vec<Vec3> = s.points.iter().map(|q| Vec3::from(*q) + lift).collect();
    let n = p.len();
    let half = s.width_m / 2.0;
    let mut edges: Vec<[Vec3; 2]> = match rows {
        Some(r) if r.len() == n => r
            .iter()
            .map(|e| [Vec3::from(e[0]) + lift, Vec3::from(e[1]) + lift])
            .collect(),
        _ => (0..n)
            .map(|i| {
                let (r, mitre) = mitred_right(&p, i);
                [p[i] - r * half * mitre, p[i] + r * half * mitre]
            })
            .collect(),
    };
    unfold_edges(&mut edges, &p);
    edges
}

/// The carriageways of `strips` (owners: their indices), for cutting
/// back the side dress ([`Clip`]).
pub fn strip_carriageways(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
) -> crate::carriageways::Carriageways {
    let mut c = crate::carriageways::Carriageways::default();
    for (i, s) in strips.iter().enumerate() {
        if s.points.len() >= 2 {
            c.add_edges(&strip_edges(s, rows.get(i).copied().flatten()), i as u32);
        }
    }
    c
}

/// Where a carriageway changes its width by more than this between two rows
/// (m), its quad is laid in [`WEDGE_COLUMNS`] columns: the lane lines would
/// run in a zigzag over two triangles.
const WEDGE_M: f32 = 0.05;
const WEDGE_COLUMNS: u32 = 8;

/// The carriageway quad between the row whose left vertex is `a` and the
/// next one, in columns.
fn wedge(m: &mut MeshArrays, a: u32) {
    let first = m.positions.len() as u32;
    for row in [a, a + 2] {
        for k in 0..=WEDGE_COLUMNS {
            let t = k as f32 / WEDGE_COLUMNS as f32;
            let code = m.uvs_b[row as usize][0];
            let l = recoded(m, row, code) as usize;
            let r = row as usize + 1;
            for q in 0..3 {
                m.positions[l][q] += (m.positions[r][q] - m.positions[l][q]) * t;
            }
            for q in 0..2 {
                m.uvs[l][q] += (m.uvs[r][q] - m.uvs[l][q]) * t;
            }
        }
    }
    for k in 0..WEDGE_COLUMNS {
        let (l0, l1) = (first + k, first + WEDGE_COLUMNS + 1 + k);
        m.indices.extend([l0, l0 + 1, l1, l0 + 1, l1 + 1, l1]);
    }
}

fn strip_mesh(
    m: &mut MeshArrays,
    s: &RoadStrip,
    ctx: &RoadContext<'_>,
    trim: &[[Option<f32>; 2]; 2],
    rows: Option<&Rows>,
    band: Option<&[[f32; 2]]>,
    caps: [bool; 2],
) -> Option<[StripEnd; 2]> {
    let lift = Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
    let p: Vec<Vec3> = s.points.iter().map(|q| Vec3::from(*q) + lift).collect();
    let n = p.len();
    if n < 2 {
        return None;
    }
    let half = s.width_m / 2.0;
    let layer = s.surface.code();
    let code = MarkCode::of(&s.dress, s.class, s.surface, &s.condition);
    let lines = code.lines_code() as f32;
    let extra = code.extra_code();
    let far = ctx.colour(layer, {
        let c = crate::package::road_colour(s.class, s.surface);
        [c[0], c[1], c[2]]
    });
    // Arc length along the drawn points from the edge's start.
    let mut along = vec![s.dress.start_m; n];
    let mut local = vec![0.0f32; n];
    for i in 1..n {
        local[i] = local[i - 1] + (p[i] - p[i - 1]).length();
        along[i] = s.dress.start_m + local[i];
    }
    // The carriageway's edges and the direction to the right.
    let edges = strip_edges(s, rows);
    let rights: Vec<Vec3> = edges
        .iter()
        .map(|e| (e[1] - e[0]).with_y(0.0).normalize_or_zero())
        .collect();
    // The carriageway.
    let base = m.positions.len() as u32;
    for i in 0..n {
        for (k, side) in [-half, half].into_iter().enumerate() {
            vertex(
                m,
                edges[i][k],
                Vec3::Y,
                far,
                half,
                [side, along[i]],
                [code_b(layer, Kind::Surface, extra), lines],
            );
        }
    }
    for i in 0..n as u32 - 1 {
        let q = [edges[i as usize], edges[i as usize + 1]];
        if rows.is_some()
            && ((q[1][1] - q[1][0]).length() - (q[0][1] - q[0][0]).length()).abs() > WEDGE_M
        {
            wedge(m, base + 2 * i);
            continue;
        }
        let (l0, r0, l1, r1) = (
            base + 2 * i,
            base + 2 * i + 1,
            base + 2 * i + 2,
            base + 2 * i + 3,
        );
        m.indices.extend([l0, r0, l1, r0, r1, l1]);
    }
    let surface = SurfaceLook {
        far,
        half,
        b: [code_b(layer, Kind::Surface, extra), lines],
    };
    // The outside of turns too sharp for a mitre: a round corner.
    for i in 1..n - 1 {
        let Some(side) = sharp_turn(&p, i) else {
            continue;
        };
        let d0 = (p[i] - p[i - 1]).with_y(0.0).normalize_or_zero();
        let d1 = (p[i + 1] - p[i]).with_y(0.0).normalize_or_zero();
        let r0 = Vec3::new(-d0.z, 0.0, d0.x) * side * half;
        let r1 = Vec3::new(-d1.z, 0.0, d1.x) * side * half;
        let via = (d0 - d1).normalize_or_zero();
        outer_fan(
            m,
            p[i],
            [p[i] + r0, p[i] + r1],
            via,
            surface,
            side * half,
            along[i],
        );
    }
    let end = |i: usize, inner: usize| StripEnd {
        at: p[i],
        row: edges[i],
        out: (p[i] - p[inner]).with_y(0.0).normalize_or_zero(),
        look: surface,
        v: along[i],
    };
    let strip_ends = [end(0, 1), end(n - 1, n - 2)];
    let look = DressLook::of(s, ctx);
    // Per side, the sidewalk width and kerb height at [start, end] (the
    // dead ends' caps go on from them).
    let mut end_kerbs = [[(0.0f32, 0.0f32); 2]; 2];
    let mut sidewalks = [false; 2];
    for (si, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        // A path along the road (J7): its sidewalk reaches the path's far
        // edge there (not in a junction zone without a junction surface).
        let band_at = |i: usize| -> f32 {
            band.map_or(0.0, |b| {
                if s.dress.in_junction(local[i]) {
                    0.0
                } else {
                    b[i][si]
                }
            })
        };
        let banded = (0..n).any(|i| band_at(i) > 0.0);
        // No sidewalk of the road's own while sidewalks are off (spec 4.8.10
        // W2d, `road_dress::SIDEWALKS_ENABLED`); a path's band stays.
        let sidewalk = s.dress.sidewalk(si) > 0.0 || banded;
        let edge: Vec<Vec3> = edges.iter().map(|e| e[si]).collect();
        // Out square to the edge line (J6, §4.8.8 Rule): a row past a
        // junction's mouth may lie askew to it where the road bends there,
        // and a verge out along such a row reached back over the corner's
        // verge (the V at Letzanaweg). The end rows keep the row's
        // direction (the next tile's strip, the junction surface's corner
        // verge go on from there).
        let out: Vec<Vec3> = (0..n)
            .map(|i| {
                let r = rights[i] * side;
                if i == 0 || i == n - 1 {
                    return r;
                }
                let d = (edge[i + 1] - edge[i - 1]).with_y(0.0).normalize_or_zero();
                let nrm = Vec3::new(-d.z, 0.0, d.x);
                let nrm = if nrm.dot(r) < 0.0 { -nrm } else { nrm };
                if nrm.length_squared() < 0.25 { r } else { nrm }
            })
            .collect();
        let decks: Vec<bool> = edge
            .iter()
            .map(|top| (ctx.deck)([top.x, top.y - crate::ROAD_SURFACE_LIFT_M, top.z]))
            .collect();
        let kerbs: Vec<(f32, f32)> = (0..n)
            .map(|i| {
                if sidewalk && !decks[i] {
                    let (w, k) = if s.dress.sidewalk(si) > 0.0 {
                        crate::road_corners::kerb_trimmed(
                            &s.dress,
                            si,
                            local[i],
                            local[n - 1],
                            &trim[si],
                        )
                    } else {
                        (0.0, 0.0)
                    };
                    let b = band_at(i);
                    if b > w {
                        let k = if s.dress.kerb_m > 0.0 {
                            ocw_world::road_dress::kerb_used(s.dress.kerb_m)
                        } else {
                            BAND_KERB_M
                        };
                        (b, k)
                    } else {
                        (w, k)
                    }
                } else {
                    (0.0, 0.0)
                }
            })
            .collect();
        // Narrow in junction zones (without a junction surface); at a
        // junction surface's mouth its own width, as the corner's verge
        // has there (§4.8.8 Rule, J5).
        let narrow: Vec<f32> = local
            .iter()
            .map(|&l| if s.dress.in_junction(l) { 1.0 } else { 0.0 })
            .collect();
        end_kerbs[si] = [kerbs[0], kerbs[n - 1]];
        sidewalks[si] = sidewalk;
        side_dress(
            m,
            &SideDress {
                side,
                half,
                sidewalk,
                edge: &edge,
                out: &out,
                along: &along,
                kerbs: &kerbs,
                decks: &decks,
                narrow: &narrow,
                corner: false,
            },
            &look,
            ctx,
        );
    }
    // The round caps at dead ends: the carriageway without its lines,
    // the kerb, sidewalk and verge round it.
    let cap_look = SurfaceLook {
        b: [
            code_b(layer, Kind::Surface, code.plain_extra_code()),
            (code.lines_code() & !crate::road_ends::MARKING_BITS) as f32,
        ],
        ..surface
    };
    for (k, e) in strip_ends.iter().enumerate() {
        if !caps[k] {
            continue;
        }
        let inner = if k == 0 { 1 } else { n - 2 };
        let i = if k == 0 { 0 } else { n - 1 };
        let run = (p[i] - p[inner]).with_y(0.0).length();
        let grade = if run > 1e-3 {
            (p[i].y - p[inner].y) / run
        } else {
            0.0
        };
        let end = crate::road_ends::CapEnd {
            at: e.at,
            row: e.row,
            out: e.out,
            grade,
            v: e.v,
            dv: if k == 0 { -1.0 } else { 1.0 },
        };
        let kerbs = [end_kerbs[0][k], end_kerbs[1][k]];
        crate::road_ends::cap_mesh(
            m,
            &end,
            cap_look,
            ctx,
            &look,
            kerbs,
            sidewalks[0] || sidewalks[1],
        );
    }
    Some(strip_ends)
}

/// The materials of a road's edge parts.
pub(crate) struct DressLook {
    pub shoulder_layer: u8,
    pub shoulder_colour: [f32; 3],
    pub wall_colour: [f32; 3],
    pub sidewalk_layer: u8,
    pub sidewalk_colour: [f32; 3],
    pub kerb_colour: [f32; 3],
}

impl DressLook {
    pub(crate) fn of(s: &RoadStrip, ctx: &RoadContext<'_>) -> Self {
        let sidewalk_layer = if s.dress.sidewalk_asphalt {
            RoadSurface::Asphalt.code()
        } else {
            SIDEWALK_LAYER
        };
        Self {
            shoulder_layer: shoulder_layer(s.surface),
            shoulder_colour: ctx.colour(shoulder_layer(s.surface), lin(0.55, 0.5, 0.42)),
            wall_colour: ctx.colour(KERB_LAYER, EDGE_COLOUR),
            sidewalk_layer,
            sidewalk_colour: ctx.colour(sidewalk_layer, SIDEWALK_COLOUR),
            kerb_colour: ctx.colour(KERB_LAYER, KERB_COLOUR),
        }
    }
}

/// One side of a road edge, as polylines of `n` points.
pub(crate) struct SideDress<'a> {
    /// −1: a strip's left side, +1 its right (winding and the sign of u).
    pub side: f32,
    pub half: f32,
    /// Draw a kerb and sidewalk (where `kerbs` gives them a width).
    pub sidewalk: bool,
    /// The carriageway's edge (drawn) and the outward direction.
    pub edge: &'a [Vec3],
    pub out: &'a [Vec3],
    pub along: &'a [f32],
    /// Sidewalk width and kerb height per point.
    pub kerbs: &'a [(f32, f32)],
    pub decks: &'a [bool],
    /// How far to keep the shoulder at its narrowest (1: junction zones;
    /// 0: its own width).
    pub narrow: &'a [f32],
    /// A junction surface's corner (J5, J6): the verge out to its own
    /// smooth outer edge ([`corner_outer`]; its ends as they are, where the
    /// arms' verges go on).
    pub corner: bool,
}

/// The kerb, sidewalk, lip, shoulder and skirt (or retaining wall) beside a
/// carriageway edge – over a way passing under it the deck's face instead
/// ([`RoadContext::passages`]).
pub(crate) fn side_dress(
    m: &mut MeshArrays,
    d: &SideDress<'_>,
    look: &DressLook,
    ctx: &RoadContext<'_>,
) {
    let runs = ctx.passages.and_then(|t| t.split(d, ctx.deck, ctx.ground));
    let Some(runs) = runs else {
        side_dress_run(m, d, look, ctx, [false; 2]);
        return;
    };
    for r in &runs {
        if r.over {
            crate::passages::deck_face(m, d, r, look);
        } else if let Some(ends) = side_dress_run(m, &r.dress(d), look, ctx, r.ends()) {
            crate::passages::end_caps(m, d, r, &ends, look);
        }
    }
}

/// Beside an opening the bank of the road above comes down to the ground
/// over this length along the road (m) …
const BANK_M: f32 = 6.0;
/// … at most this steep out from the road (rise over run; what is left
/// stays a wall).
const BANK_GRADE: f32 = 0.9;

/// A verge lying on a road it starts level with stays this far under it (m).
const UNDER_ROAD_M: f32 = 0.05;
/// A road this far below or more is passed over, not beside (m).
const LEDGE_MOST_M: f32 = ocw_world::passages::MIN_GAP_M as f32 + 0.1;
/// The wall's face stands this far off the lower road's edge (m): between
/// its rows it does not reach onto that road.
const LEDGE_OFF_M: f32 = 0.04;
/// The least a wall between two roads is thick (m).
const LEDGE_MIN_M: f32 = 0.02;
/// A strip between two roads up to this wide is their wall's top (m) …
const LEDGE_M: f32 = 0.45;
/// … and from this width on a verge (between: something of both; m).
const LEDGE_VERGE_M: f32 = 1.2;
/// A step up to this high is a sloping kerb (m) …
const LEDGE_KERB_M: f32 = 0.4;
/// … and from this height on a wall (m).
const LEDGE_WALL_M: f32 = 0.6;

/// Where a wall's top turns into a verge it does so over this length (m) …
const LEDGE_RAMP_M: f32 = 8.0;
/// … and only where the strip is a verge's width for at least this long (m)
/// or goes on as one: a short wide spot between two roads stays a wall.
const LEDGE_LONG_M: f32 = 12.0;

/// How far `x` is from `a` to `b` (0 – 1).
fn share(x: f32, a: f32, b: f32) -> f32 {
    ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// The strips between two roads (their widths row by row, `None`: no lower
/// road beside that row; `s`: the metres along them) where the lower road's
/// edge jumps away by more than it runs on: that is another edge of it, past
/// its corner. The strip ends at the near one there, or it would lie across
/// the corner.
fn off_corners(widths: &[Option<f32>], s: &[f32]) -> Vec<Option<f32>> {
    let near = |i: usize, w: f32, j: Option<usize>| -> f32 {
        let next = j.and_then(|j| Some((j, (*widths.get(j)?)?)));
        match next {
            Some((j, n)) if w > n + (s[i] - s[j]).abs() => n,
            _ => w,
        }
    };
    widths
        .iter()
        .enumerate()
        .map(|(i, w)| w.map(|w| near(i, w, i.checked_sub(1)).min(near(i, w, Some(i + 1)))))
        .collect()
}

/// How much of a verge the strips between two roads are, row by row, from
/// their widths (`None`: no lower road beside that row) and the metres `s`
/// along them.
fn verge_share(widths: &[Option<f32>], s: &[f32]) -> Vec<f32> {
    let mut v: Vec<f32> = widths
        .iter()
        .map(|w| w.map_or(1.0, |w| share(w, LEDGE_M, LEDGE_VERGE_M)))
        .collect();
    // Short wide spots, from narrow row to narrow row.
    let mut i = 0;
    while i < v.len() {
        let wide = |k: usize| widths[k].is_some() && v[k] > 0.0;
        if !wide(i) {
            i += 1;
            continue;
        }
        let from = i;
        while i < v.len() && wide(i) {
            i += 1;
        }
        // Past the lower road's end, or the strip's, the verge goes on.
        let goes_on = |end: usize, next: Option<&Option<f32>>| {
            v[end] >= 1.0 && next.is_none_or(Option::is_none)
        };
        let open = goes_on(from, from.checked_sub(1).and_then(|k| widths.get(k)))
            || goes_on(i - 1, widths.get(i));
        let full: f32 = (from + 1..i)
            .filter(|&k| v[k] >= 1.0 && v[k - 1] >= 1.0)
            .map(|k| s[k] - s[k - 1])
            .sum();
        if !open && full < LEDGE_LONG_M {
            v[from..i].fill(0.0);
        }
    }
    let mut ease = |i: usize, j: usize| {
        if widths[i].is_some() && widths[j].is_some() {
            v[i] = v[i].min(v[j] + (s[i] - s[j]).abs() / LEDGE_RAMP_M);
        }
    };
    for i in 1..widths.len() {
        ease(i, i - 1);
    }
    for i in (1..widths.len()).rev() {
        ease(i - 1, i);
    }
    v
}

/// The shoulder `sh` of a road edge at height `top`, ending at the edge of
/// a road `low` beside it: its foot goes down past that edge, whatever the
/// ground does; a narrow one is the wall itself – level on top, straight
/// down at the lower road – or for a small step a kerb sloping down to it.
/// `verge`: how much of it stays a verge (0 – 1, [`verge_share`]). Whether
/// it is a wall's or kerb's top.
fn ledge(sh: &mut Shoulder, top: f32, low: f32, verge: f32) -> bool {
    let lip = top - SHOULDER_STEP_M;
    let wall = low + (lip - low) * share(top - low, LEDGE_KERB_M, LEDGE_WALL_M);
    if sh.width < LEDGE_MIN_M {
        // No room beside the road: straight down at its edge.
        sh.width = LEDGE_MIN_M;
        sh.outer_y = lip;
        sh.bottom_y = low - SKIRT_M;
        return true;
    }
    sh.outer_y = (wall + (sh.outer_y.max(low) - wall) * verge).min(lip);
    sh.bottom_y = sh.bottom_y.min(low - SKIRT_M);
    verge <= 0.0
}

/// Where a stretch of side dress ends: the edge's top, the verge's outer
/// edge and the foot of the skirt or wall below it.
pub(crate) type DressEnd = [Vec3; 3];

/// [`side_dress`] of one stretch; its two ends.
///
/// `banks`: whether an opening ends the stretch at its first / last point:
/// its verge slopes down to the ground there, the opening's wall with it.
fn side_dress_run(
    m: &mut MeshArrays,
    d: &SideDress<'_>,
    look: &DressLook,
    ctx: &RoadContext<'_>,
    banks: [bool; 2],
) -> Option<[DressEnd; 2]> {
    let n = d.edge.len();
    if n < 2 {
        return None;
    }
    let (side, half) = (d.side, d.half);
    // Per point: the edge top beyond the sidewalk (where the shoulder
    // starts).
    let tops: Vec<Vec3> = (0..n)
        .map(|i| {
            let (w, k) = d.kerbs[i];
            d.edge[i] + d.out[i] * w + Vec3::Y * (k + w * SIDEWALK_FALL)
        })
        .collect();
    if d.sidewalk {
        // Kerb face (towards the road), then the sidewalk surface; the
        // shader paints the kerb stones' top on its first centimetres.
        // No face where there is no kerb (all while kerbs are off,
        // `road_dress::KERBS_ENABLED`, spec 4.8.10 W2d: the sidewalk lies
        // flush at the road edge).
        let kerbed = d.kerbs.iter().any(|k| k.1 > 0.0);
        let kb = m.positions.len() as u32;
        for i in (0..n).filter(|_| kerbed) {
            let k = d.kerbs[i].1;
            for (y, u) in [(0.0, side * half), (k, side * (half - k))] {
                vertex(
                    m,
                    d.edge[i] + Vec3::Y * y,
                    -d.out[i],
                    look.kerb_colour,
                    half,
                    [u, d.along[i]],
                    [code_b(KERB_LAYER, Kind::Kerb, 0), 0.0],
                );
            }
        }
        // Bottom row then top row, interleaved: rows by stride 2.
        for i in (0..n as u32 - 1).filter(|_| kerbed) {
            let (b0, t0, b1, t1) = (kb + 2 * i, kb + 2 * i + 1, kb + 2 * i + 2, kb + 2 * i + 3);
            if side > 0.0 {
                m.indices.extend([b0, t0, b1, t0, t1, b1]);
            } else {
                m.indices.extend([b0, b1, t0, t0, b1, t1]);
            }
        }
        let sb = m.positions.len() as u32;
        for (i, top) in tops.iter().enumerate() {
            let (w, k) = d.kerbs[i];
            let edge = d.edge[i] + Vec3::Y * k;
            for (q, u) in [(edge, side * half), (*top, side * (half + w))] {
                vertex(
                    m,
                    q,
                    Vec3::Y,
                    look.sidewalk_colour,
                    half,
                    [u, d.along[i]],
                    [code_b(look.sidewalk_layer, Kind::Sidewalk, 0), 0.0],
                );
            }
        }
        for i in 0..n as u32 - 1 {
            let (a0, b0, a1, b1) = (sb + 2 * i, sb + 2 * i + 1, sb + 2 * i + 2, sb + 2 * i + 3);
            if side > 0.0 {
                m.indices.extend([a0, b0, a1, b0, b1, a1]);
            } else {
                m.indices.extend([a0, a1, b0, b0, a1, b1]);
            }
        }
    }
    // Lip, shoulder and skirt (nothing on a bridge deck).
    let rows = m.positions.len() as u32;
    let mut shoulders: Vec<Shoulder> = (0..n)
        .map(|i| {
            let top = tops[i];
            if d.decks[i] {
                Shoulder {
                    width: 0.0,
                    outer_y: top.y,
                    bottom_y: top.y,
                }
            } else {
                shoulder_blend(top, d.out[i], ctx.ground, d.narrow[i])
            }
        })
        .collect();
    // Along a strip the verge widens by at most VERGE_WIDEN per metre from
    // a narrower point (J6, §4.8.8 Rule): where the ground drops away just
    // past a junction's mouth the verge no longer jumps from the corner's
    // width to several metres within a row (a V of grass between the two
    // outer edges at Letzanaweg). Its end points stay (a junction's corner
    // verge and the next tile's strip go on from them); walls and decks
    // keep theirs.
    if !d.corner && n >= 3 {
        let mut w: Vec<f32> = shoulders.iter().map(|s| s.width).collect();
        let free_at: Vec<bool> = (0..n).map(|i| !d.decks[i]).collect();
        let free = |i: usize| free_at[i];
        for i in 1..n - 1 {
            if free(i) && free(i - 1) {
                let l = (tops[i] - tops[i - 1]).with_y(0.0).length();
                w[i] = w[i].min(w[i - 1] + VERGE_WIDEN * l);
            }
        }
        for i in (1..n - 1).rev() {
            if free(i) && free(i + 1) {
                let l = (tops[i + 1] - tops[i]).with_y(0.0).length();
                w[i] = w[i].min(w[i + 1] + VERGE_WIDEN * l);
            }
        }
        for i in 1..n - 1 {
            if free(i) && w[i] < shoulders[i].width - 1e-4 {
                shoulders[i] = shoulder_sized(tops[i], d.out[i], ctx.ground, 0.0, Some(w[i]));
            }
        }
    }
    // The outward direction per point: a corner's verge (J6) goes out to
    // its own smooth outer edge, not square to the carriageway's edge.
    let mut outs: Vec<Vec3> = d.out.to_vec();
    // A strip's too (J6): the outer edge on the inner side of a tight
    // bend – a strip turning right past a junction's mouth – folds or
    // zigzags otherwise (a V of grass at Letzanaweg). Not on a bridge.
    if n >= 3 && (d.corner || !d.decks.iter().any(|&x| x)) {
        let outer = corner_outer(&tops, d.out, &shoulders, d.corner);
        for i in 1..n - 1 {
            if d.decks[i] {
                continue;
            }
            let v = (outer[i] - Vec2::new(tops[i].x, tops[i].z)).extend(0.0);
            let v = Vec3::new(v.x, 0.0, v.y);
            let w = v.length();
            if w < 1e-3 {
                continue;
            }
            outs[i] = v / w;
            shoulders[i] = shoulder_sized(tops[i], outs[i], ctx.ground, 0.0, Some(w));
        }
    }
    // Cut back at other carriageways (spec 4.8.3, decision 2026-12-18): a
    // verge or wall reaching over another road ends at its edge – where
    // that road lies lower, on a wall (or a kerb) whose foot is that
    // road's edge (spec 4.8.6 *Rule: the wall stands beside the lower
    // road*).
    let mut ledges = vec![false; n];
    let mut beside = vec![false; n];
    let mut lips: Vec<f32> = tops.iter().map(|t| t.y - SHOULDER_STEP_M).collect();
    if let Some(c) = ctx.clip {
        // Per row: how far the shoulder may reach, and the lower road it
        // ends at (how far out, its height).
        let mut reach = vec![0.0f32; n];
        let mut lower: Vec<Option<(f32, f32)>> = vec![None; n];
        for i in 0..n {
            let sh = shoulders[i];
            if d.decks[i] || sh.width <= 0.0 {
                continue;
            }
            let lip = tops[i].y - SHOULDER_STEP_M;
            let dress_y = |t: f32| lip + (sh.outer_y - lip) * (t / sh.width).min(1.0);
            reach[i] = c.ways.reach(c.own, tops[i], outs[i], sh.width, &dress_y);
            // Something else may end it before (a road at its own height).
            let far = sh.width.max(LEDGE_VERGE_M);
            let most = if reach[i] < sh.width - 1e-3 {
                (reach[i] + LEDGE_OFF_M).max(LEDGE_M)
            } else {
                far
            };
            lower[i] = c
                .ways
                .lower_edge(c.own, tops[i], outs[i], far, LEDGE_MOST_M)
                .filter(|e| e.0 <= most)
                .map(|(w, low)| ((w - LEDGE_OFF_M).max(0.0), low));
        }
        let mut s = vec![0.0f32; n];
        for i in 1..n {
            s[i] = s[i - 1] + (tops[i] - tops[i - 1]).with_y(0.0).length();
        }
        let widths: Vec<Option<f32>> = lower.iter().map(|l| l.map(|l| l.0)).collect();
        let widths = off_corners(&widths, &s);
        let verges = verge_share(&widths, &s);
        for i in 0..n {
            let sh = shoulders[i];
            if d.decks[i] || sh.width <= 0.0 {
                continue;
            }
            if let (Some(w), Some((_, low))) = (widths[i], lower[i]) {
                beside[i] = true;
                shoulders[i] = shoulder_sized(tops[i], outs[i], ctx.ground, 0.0, Some(w));
                ledges[i] = ledge(&mut shoulders[i], tops[i].y, low, verges[i]);
            } else if reach[i] < sh.width - 1e-3 {
                shoulders[i] = shoulder_sized(tops[i], outs[i], ctx.ground, 0.0, Some(reach[i]));
            }
            // Starting level on another road it stays under that road,
            // wherever the ground lies.
            let sh = &mut shoulders[i];
            if !ledges[i]
                && let Some(h) = c.ways.level_height(c.own, tops[i], outs[i], sh.width)
            {
                lips[i] = lips[i].min(h - UNDER_ROAD_M);
                sh.outer_y = sh.outer_y.min(h - UNDER_ROAD_M);
                sh.bottom_y = sh.bottom_y.min(sh.outer_y - SKIRT_M);
            }
        }
    }
    // Where the lower road ends (or turns away) between two rows, the row
    // past its end is no wider than the one beside it: the bank would cut
    // across that road's corner.
    let by: Vec<Option<f32>> = (0..n)
        .map(|i| beside[i].then_some(shoulders[i].width))
        .collect();
    for i in 1..n - 1 {
        let next = [by[i - 1], by[i + 1]]
            .into_iter()
            .flatten()
            .reduce(f32::min);
        if let Some(w) = next.filter(|&w| !beside[i] && !d.decks[i] && w < shoulders[i].width) {
            shoulders[i] = shoulder_sized(tops[i], outs[i], ctx.ground, 0.0, Some(w));
        }
    }
    // Cut back at the opening of a way passing under the road (spec 4.8.6
    // *Rule: a way under a road stays open*): the wall stands beside it.
    if let Some(t) = ctx.passages {
        for i in 0..n {
            let sh = shoulders[i];
            if d.decks[i] || sh.width <= 0.0 || ledges[i] {
                continue;
            }
            let w = t.reach(tops[i], outs[i], sh.width, ctx.ground);
            if w < sh.width - 1e-3 {
                shoulders[i] = shoulder_sized(tops[i], outs[i], ctx.ground, 0.0, Some(w));
            }
        }
    }
    // Between two rows the verge or wall runs straight on, over the corner
    // of a lane that bends there (a path round a square's edge, Tenerife
    // 125676009) or comes nearer (a twin tunnel's, 24331330): both rows end
    // where it would lie on it.
    if ctx.passages.is_some() || ctx.clip.is_some() {
        for i in 0..n - 1 {
            if d.decks[i] || d.decks[i + 1] {
                continue;
            }
            let (a, b) = (shoulders[i].width, shoulders[i + 1].width);
            let mut most = f32::INFINITY;
            for f in [0.25, 0.5, 0.75] {
                let w = a + (b - a) * f;
                let out = outs[i].lerp(outs[i + 1], f).normalize_or_zero();
                if w > LEDGE_OFF_M && out != Vec3::ZERO {
                    let top = tops[i].lerp(tops[i + 1], f);
                    let mut free = ctx.passages.map_or(w, |t| t.reach(top, out, w, ctx.ground));
                    if let Some(c) = ctx.clip.filter(|_| !ledges[i] && !ledges[i + 1]) {
                        let lip = top.y - SHOULDER_STEP_M;
                        let y = shoulders[i].outer_y.lerp(shoulders[i + 1].outer_y, f);
                        let dress = |t: f32| lip + (y - lip) * (t / w).min(1.0);
                        free = free.min(c.ways.reach(c.own, top, out, w, &dress));
                    }
                    if free < w - LEDGE_OFF_M {
                        most = most.min(free);
                    }
                }
            }
            for j in [i, i + 1] {
                if most >= shoulders[j].width {
                    continue;
                }
                if ledges[j] {
                    shoulders[j].width = most.max(LEDGE_MIN_M);
                } else {
                    shoulders[j] = shoulder_sized(tops[j], outs[j], ctx.ground, 0.0, Some(most));
                }
            }
        }
    }
    if banks != [false; 2] {
        let mut s = vec![0.0f32; n];
        for i in 1..n {
            s[i] = s[i - 1] + (tops[i] - tops[i - 1]).with_y(0.0).length();
        }
        // As far as the stretch goes: the next piece goes on from its end.
        let len = BANK_M.min(if banks == [true; 2] {
            s[n - 1] / 2.0
        } else {
            s[n - 1]
        });
        for i in 0..n {
            let sh = &mut shoulders[i];
            let ground = sh.bottom_y + SKIRT_M;
            if d.decks[i] || len < 0.1 || ground >= sh.outer_y {
                continue;
            }
            let lip = tops[i].y - SHOULDER_STEP_M;
            let low = ground.max(lip - sh.width * BANK_GRADE).min(sh.outer_y);
            let near = [(banks[0], s[i]), (banks[1], s[n - 1] - s[i])]
                .into_iter()
                .filter(|b| b.0)
                .map(|b| b.1 / len)
                .fold(1.0, f32::min);
            sh.outer_y = low + (sh.outer_y - low) * near;
            sh.bottom_y = sh.bottom_y.min(sh.outer_y - SKIRT_M);
        }
    }
    let d = &SideDress { out: &outs, ..*d };
    let e0 = side * half;
    let lip_of = |i: usize| {
        if d.decks[i] { tops[i].y } else { lips[i] }
    };
    // Row 0: top; row 1: lip; row 2: shoulder outer; row 3: skirt bottom.
    for row in 0..4 {
        for i in 0..n {
            let out = d.out[i];
            let top = tops[i];
            let sh = shoulders[i];
            let lip = lip_of(i);
            let e = e0 + side * d.kerbs[i].0;
            let outer = top + out * sh.width;
            let (q, u, kind, layer, colour, normal) = match row {
                0 => (top, e, Kind::Wall, KERB_LAYER, look.wall_colour, out),
                1 => (
                    top.with_y(lip),
                    e + side * 0.03,
                    Kind::Wall,
                    KERB_LAYER,
                    look.wall_colour,
                    out,
                ),
                2 => {
                    let n = (out * (lip - sh.outer_y) + Vec3::Y * sh.width.max(1e-3)).normalize();
                    (
                        outer.with_y(sh.outer_y),
                        e + side * sh.width,
                        Kind::Shoulder,
                        look.shoulder_layer,
                        look.shoulder_colour,
                        n,
                    )
                }
                _ => (
                    outer.with_y(sh.bottom_y),
                    e + side * (sh.width + sh.outer_y - sh.bottom_y),
                    Kind::Wall,
                    KERB_LAYER,
                    look.wall_colour,
                    out,
                ),
            };
            vertex(
                m,
                q,
                normal,
                colour,
                half,
                [u, d.along[i]],
                [code_b(layer, kind, 0), 0.0],
            );
        }
    }
    // The lip faces out; the shoulder up; the skirt both ways (seen from
    // below a hairpin's upper leg too). Inner-edge vertices of the shoulder
    // are the lip's bottom row with the wall kind: the shoulder gets its
    // own copy for its material.
    let nn = n as u32;
    let (r0, r1, r2, r3) = (rows, rows + nn, rows + 2 * nn, rows + 3 * nn);
    let face = |m: &mut MeshArrays, a: u32, b: u32, both: bool| {
        if side > 0.0 {
            ribbon(m, a, b, nn, both);
        } else {
            ribbon(m, b, a, nn, both);
        }
    };
    face(m, r0, r1, false);
    // The shoulder's inner row in its own material.
    let si_row = m.positions.len() as u32;
    for i in 0..n {
        let top = tops[i];
        let sh = shoulders[i];
        let lip = lip_of(i);
        let out = d.out[i];
        let nrm = (out * (lip - sh.outer_y) + Vec3::Y * sh.width.max(1e-3)).normalize();
        let e = e0 + side * (d.kerbs[i].0 + 0.03);
        vertex(
            m,
            top.with_y(lip),
            nrm,
            look.shoulder_colour,
            half,
            [e, d.along[i]],
            [code_b(look.shoulder_layer, Kind::Shoulder, 0), 0.0],
        );
    }
    // No triangle mixes vertex codes (bug 2026-12-18: the dead-end fade
    // reads the fraction of the interpolated `uv_b.x`, so a triangle
    // joining a wall-coded and a shoulder-coded corner was cut open by
    // the fade's noise, and its kind changed inside it). The verge is
    // shoulder-coded at every point (one profile, decision 2026-12-18);
    // the skirt or wall hangs from a wall-coded copy of its outer row.
    let wall_code = code_b(KERB_LAYER, Kind::Wall, 0);
    let r2w = m.positions.len() as u32;
    for i in 0..nn {
        recoded(m, r2 + i, wall_code);
    }
    if ledges.contains(&true) {
        // The top of a wall between two roads is the wall's own.
        let coping = m.positions.len() as u32;
        for row in [si_row, r2] {
            for i in 0..nn {
                let v = recoded(m, row + i, wall_code) as usize;
                let c = look.wall_colour;
                m.colors[v] = [c[0], c[1], c[2], m.colors[v][3]];
            }
        }
        for i in 0..nn - 1 {
            let (a, b) = if ledges[i as usize] && ledges[i as usize + 1] {
                (coping + i, coping + nn + i)
            } else {
                (si_row + i, r2 + i)
            };
            if side > 0.0 {
                ribbon(m, a, b, 2, false);
            } else {
                ribbon(m, b, a, 2, false);
            }
        }
    } else {
        face(m, si_row, r2, false);
    }
    face(m, r2w, r3, true);
    Some([0, n - 1].map(|i| {
        let outer = tops[i] + outs[i] * shoulders[i].width;
        [
            tops[i],
            outer.with_y(shoulders[i].outer_y),
            outer.with_y(shoulders[i].bottom_y),
        ]
    }))
}

/// A copy of vertex `v` of `m` with the code `code` (its index).
fn recoded(m: &mut MeshArrays, v: u32, code: f32) -> u32 {
    let i = v as usize;
    let at = m.positions.len() as u32;
    m.positions.push(m.positions[i]);
    m.normals.push(m.normals[i]);
    m.colors.push(m.colors[i]);
    m.uvs.push(m.uvs[i]);
    m.uvs_b.push([code, m.uvs_b[i][1]]);
    at
}

/// The outer edge of a junction corner's verge bends at most as a curve
/// of this radius would (m; §4.8.8 Rule, J6), measured over pieces of
/// [`CORNER_VERGE_PIECE_M`], where the corner leaves room: round a corner
/// of a smaller radius it does not follow the carriageway's edge at the
/// verge's width (a fold, or the V of J5 where the width was cut to fit)
/// but runs as its own curve.
pub const CORNER_VERGE_RADIUS_M: f32 = 1.5;
/// Bends of a corner verge's outer edge are measured over pieces this long
/// (m), as the side lint measures the carriageway's.
pub const CORNER_VERGE_PIECE_M: f32 = 0.3;

/// A cubic Bézier from `a` leaving along `ua` to `b` arriving along `ub`
/// with handles `ha`, `hb`, at `t`.
fn bezier2(a: Vec2, ua: Vec2, b: Vec2, ub: Vec2, ha: f32, hb: f32, t: f32) -> Vec2 {
    let (c1, c2) = (a + ua * ha, b - ub * hb);
    let s = 1.0 - t;
    a * (s * s * s) + c1 * (3.0 * s * s * t) + c2 * (3.0 * s * t * t) + b * (t * t * t)
}

/// The point `s` along polyline `p` (lengths `cum`), straight on along
/// `ends` (the direction arriving at its first point, leaving its last)
/// past its ends.
fn along2(p: &[Vec2], cum: &[f32], ends: [Vec2; 2], s: f32) -> Vec2 {
    let n = p.len();
    let total = cum[n - 1];
    if s <= 0.0 {
        return p[0] + ends[0] * s;
    }
    if s >= total {
        return p[n - 1] + ends[1] * (s - total);
    }
    let k = cum.partition_point(|&c| c < s).clamp(1, n - 1);
    let l = (cum[k] - cum[k - 1]).max(1e-6);
    p[k - 1].lerp(p[k], (s - cum[k - 1]) / l)
}

fn lengths2(p: &[Vec2]) -> Vec<f32> {
    let mut cum = vec![0.0f32; p.len()];
    for i in 1..p.len() {
        cum[i] = cum[i - 1] + p[i].distance(p[i - 1]);
    }
    cum
}

/// The bend of polyline `p` at arc length `s` over pieces of
/// [`CORNER_VERGE_PIECE_M`] each way (radians).
fn bend2(p: &[Vec2], cum: &[f32], ends: [Vec2; 2], s: f32) -> f32 {
    let h = CORNER_VERGE_PIECE_M;
    let (p0, p1, p2) = (
        along2(p, cum, ends, s - h),
        along2(p, cum, ends, s),
        along2(p, cum, ends, s + h),
    );
    let (a, b) = (p1 - p0, p2 - p1);
    if a.length() < 1e-5 || b.length() < 1e-5 {
        return std::f32::consts::PI;
    }
    a.angle_to(b).abs()
}

/// The worst bend along polyline `p` (every 10 cm).
fn worst_bend2(p: &[Vec2], ends: [Vec2; 2]) -> f32 {
    let cum = lengths2(p);
    let total = cum[cum.len() - 1];
    let mut worst = 0.0f32;
    let mut s = 0.0;
    while s <= total + 1e-4 {
        worst = worst.max(bend2(p, &cum, ends, s));
        s += 0.1;
    }
    worst
}

/// The outer edge of a junction corner's verge (J6), a point per point of
/// the corner's edge (`tops`): each point's own width (by the ground's
/// drop) smoothed along the corner, the offset line's loops cut out where
/// the corner turns tighter than the verge is wide, and the stretches that
/// still bend more than [`CORNER_VERGE_RADIUS_M`] allows replaced by a
/// cubic curve tangent to the line on both sides (reaching farther along
/// it until it bends little enough, at most to the corner's ends) – its
/// two ends kept where the arms' verges end and leaving them along the
/// corner's first and last pieces, so it runs on from the arms' verges'
/// outer edges without a step or a V; never nearer the edge than the
/// narrowest verge.
fn corner_outer(tops: &[Vec3], out: &[Vec3], sh: &[Shoulder], corner: bool) -> Vec<Vec2> {
    let n = tops.len();
    let xz = |v: Vec3| Vec2::new(v.x, v.z);
    let inner: Vec<Vec2> = tops.iter().map(|t| xz(*t)).collect();
    let cum = lengths2(&inner);
    // The widths smoothed along the corner, the ends kept.
    let mut w: Vec<f32> = (0..n).map(|i| sh[i].width).collect();
    ocw_world::road_dress::smooth_verge(&cum, &mut w);
    let mut q: Vec<Vec2> = (0..n)
        .map(|i| inner[i] + Vec2::new(out[i].x, out[i].z) * w[i])
        .collect();
    // Loops cut out: where two pieces cross, the points between go to the
    // crossing.
    let cross = |a: Vec2, b: Vec2, c: Vec2, d: Vec2| -> Option<Vec2> {
        let (r, s) = (b - a, d - c);
        let den = r.perp_dot(s);
        if den.abs() < 1e-9 {
            return None;
        }
        let t = (c - a).perp_dot(s) / den;
        let u = (c - a).perp_dot(r) / den;
        ((1e-4..=1.0 - 1e-4).contains(&t) && (1e-4..=1.0 - 1e-4).contains(&u)).then(|| a + r * t)
    };
    'cut: loop {
        for i in 0..n - 1 {
            // (Loops of an offset line are local: within 40 points.)
            for j in (i + 2)..(n - 1).min(i + 40) {
                if let Some(x) = cross(q[i], q[i + 1], q[j], q[j + 1]) {
                    for p in &mut q[i + 1..=j] {
                        *p = x;
                    }
                    continue 'cut;
                }
            }
        }
        break;
    }
    // Along the arms past the ends (the arms' verges go on so).
    let t_in = (inner[0] - inner[1]).normalize_or_zero();
    let t_out = (inner[n - 1] - inner[n - 2]).normalize_or_zero();
    let ends = [-t_in, t_out];
    // The two arms' verges cross beyond the mouths (a verge wider than a
    // short corner leaves room for): they cover the corner's outside, the
    // corner's verge runs straight from the one's outer end to the
    // other's, under them.
    if corner {
        let (a, b) = (q[0], q[n - 1]);
        let den = t_in.perp_dot(t_out);
        if den.abs() > 1e-6 {
            let s = (b - a).perp_dot(t_out) / den;
            let u = (b - a).perp_dot(t_in) / den;
            if s > 0.0 && u > 0.0 {
                let total = cum[n - 1].max(1e-6);
                return (0..n).map(|i| a.lerp(b, cum[i] / total)).collect();
            }
        }
    }
    let limit = 2.0 * (CORNER_VERGE_PIECE_M / (2.0 * CORNER_VERGE_RADIUS_M)).asin();
    let qcum = lengths2(&q);
    let tight: Vec<usize> = (0..n)
        .filter(|&k| bend2(&q, &qcum, ends, qcum[k]) > limit * 1.02)
        .collect();
    let mut res = q.clone();
    if tight.is_empty() {
        return res;
    }
    // Neighbouring tight points (at most two apart) make one stretch.
    let mut regions: Vec<[usize; 2]> = Vec::new();
    for &k in &tight {
        match regions.last_mut() {
            Some(r) if k <= r[1] + 2 => r[1] = k,
            _ => regions.push([k, k]),
        }
    }
    // The point `metres` (of the corner's edge) before / after `k`.
    let reach = |k: usize, fwd: bool, metres: f32| -> usize {
        let mut j = k;
        loop {
            let nj = if fwd { j + 1 } else { j.wrapping_sub(1) };
            if nj >= n {
                return j;
            }
            j = nj;
            if (cum[j] - cum[k]).abs() >= metres {
                return j;
            }
        }
    };
    let dir_before = |k: usize| -> Vec2 {
        (0..k)
            .rev()
            .map(|j| q[k] - q[j])
            .find(|d| d.length() > 1e-5)
            .map_or(-t_in, |d| d.normalize())
    };
    let dir_after = |k: usize| -> Vec2 {
        (k + 1..n)
            .map(|j| q[j] - q[k])
            .find(|d| d.length() > 1e-5)
            .map_or(t_out, |d| d.normalize())
    };
    const HANDLES: [f32; 5] = [0.15, 0.3, 0.45, 0.65, 0.9];
    let mut done_to = 0usize;
    for [a0, b0] in regions {
        if b0 < done_to {
            continue;
        }
        // (worst bend, a, b, ua, ub, handles)
        let mut best: Option<(f32, usize, usize, Vec2, Vec2, [f32; 2])> = None;
        for grow in 0..30 {
            let m = CORNER_VERGE_PIECE_M + 0.75 * grow as f32;
            let (a, b) = (reach(a0, false, m).max(done_to), reach(b0, true, m));
            let (pa, pb) = (q[a], q[b]);
            let ua = if a > 0 { dir_before(a) } else { -t_in };
            let ub = if b < n - 1 { dir_after(b) } else { t_out };
            let chord = pa.distance(pb);
            if chord > 1e-3 {
                for ka in HANDLES {
                    for kb in HANDLES {
                        let h = [ka * chord, kb * chord];
                        let pts: Vec<Vec2> = (0..=24)
                            .map(|i| bezier2(pa, ua, pb, ub, h[0], h[1], i as f32 / 24.0))
                            .collect();
                        let wb = worst_bend2(&pts, [ua, ub]);
                        if best.is_none_or(|x| wb < x.0 - 1e-6) {
                            best = Some((wb, a, b, ua, ub, h));
                        }
                    }
                }
            }
            if best.is_some_and(|x| x.0 <= limit * 1.02) || (a == 0 && b == n - 1) {
                break;
            }
        }
        let Some((_, a, b, ua, ub, h)) = best else {
            continue;
        };
        let l = (cum[b] - cum[a]).max(1e-6);
        for (k, r) in res.iter_mut().enumerate().take(b).skip(a + 1) {
            let f = (cum[k] - cum[a]) / l;
            *r = bezier2(q[a], ua, q[b], ub, h[0], h[1], f);
        }
        done_to = b;
    }
    // Never nearer the edge than the narrowest verge.
    for i in 1..n - 1 {
        let o = Vec2::new(out[i].x, out[i].z);
        let v = res[i] - inner[i];
        let d = v.dot(o);
        if d < SHOULDER_MIN_M {
            res[i] += o * (SHOULDER_MIN_M - d);
        }
    }
    res
}

/// A point at arc length `s` along a strip (with its cumulative lengths):
/// position and horizontal direction.
fn at_along(p: &[Vec3], cum: &[f32], s: f32) -> (Vec3, Vec3) {
    let n = p.len();
    let k = cum.partition_point(|&c| c <= s).clamp(1, n - 1);
    let (a, b) = (p[k - 1], p[k]);
    let l = (cum[k] - cum[k - 1]).max(1e-6);
    let t = ((s - cum[k - 1]) / l).clamp(-1.0, 2.0);
    (a + (b - a) * t, (b - a).with_y(0.0).normalize_or_zero())
}

/// The overlays of a strip's crossings: short ribbons on the road surface
/// over the painted length (plus a margin), uv = (across, metres from the
/// start of the painted length).
fn crossing_overlays(
    m: &mut MeshArrays,
    s: &RoadStrip,
    ctx: &RoadContext<'_>,
    rows: Option<&Rows>,
) {
    if s.dress.crossings.is_empty()
        || !matches!(s.surface, RoadSurface::Asphalt | RoadSurface::WornAsphalt)
    {
        return;
    }
    let p: Vec<Vec3> = s
        .points
        .iter()
        .map(|q| Vec3::from(*q) + Vec3::Y * (crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M))
        .collect();
    if p.len() < 2 {
        return;
    }
    let mut cum = vec![0.0f32; p.len()];
    for i in 1..p.len() {
        cum[i] = cum[i - 1] + (p[i] - p[i - 1]).length();
    }
    let half = s.width_m / 2.0;
    for c in &s.dress.crossings {
        let len = ctx.style.crossing_length_m(c.kind);
        let start = c.along_m - len / 2.0;
        let steps = ((len + 2.0 * OVERLAY_MARGIN_M) / 1.0).ceil().max(1.0) as usize;
        let base = m.positions.len() as u32;
        let colour = if c.kind == CrossingKind::Zebra {
            ctx.style.crossing_colour
        } else {
            ctx.style.line_colour
        };
        let lift = Vec3::Y * (crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M);
        for j in 0..=steps {
            let t = -OVERLAY_MARGIN_M + (len + 2.0 * OVERLAY_MARGIN_M) * j as f32 / steps as f32;
            let (q, d) = at_along(&p, &cum, start + t);
            let right = Vec3::new(-d.z, 0.0, d.x);
            // On a shaped strip the overlay lies on its rows (not flat
            // across).
            let edges = rows.filter(|r| r.len() == p.len()).map(|r| {
                let a = start + t;
                let k = cum.partition_point(|&c| c <= a).clamp(1, p.len() - 1);
                let seg = (cum[k] - cum[k - 1]).max(1e-6);
                let f = ((a - cum[k - 1]) / seg).clamp(0.0, 1.0);
                let e =
                    |side: usize| Vec3::from(r[k - 1][side]).lerp(Vec3::from(r[k][side]), f) + lift;
                [e(0), e(1)]
            });
            for (k, side) in [-half, half].into_iter().enumerate() {
                vertex(
                    m,
                    edges.map_or(q + right * side, |e| e[k]),
                    Vec3::Y,
                    colour,
                    half,
                    [side, t],
                    [
                        code_b(0, Kind::Crossing, 0),
                        f32::from(c.kind as u8 + 4 * c.half as u8),
                    ],
                );
            }
        }
        for j in 0..steps as u32 {
            let (l0, r0, l1, r1) = (
                base + 2 * j,
                base + 2 * j + 1,
                base + 2 * j + 2,
                base + 2 * j + 3,
            );
            m.indices.extend([l0, r0, l1, r0, r1, l1]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::RoadDress;
    use ocw_world::graph::RoadClass;
    use ocw_world::road_dress::{CentreLine, Crossing, Half};

    fn strip(class: RoadClass, width: f32, y: f32, dress: RoadDress) -> RoadStrip {
        RoadStrip {
            class,
            width_m: width,
            points: (0..11).map(|i| [i as f32 * 10.0, y, 50.0]).collect(),
            surface: RoadSurface::Asphalt,
            dress,
            lit: ocw_world::RoadLit::Unknown,
            condition: Default::default(),
        }
    }

    fn style() -> MarkingStyle {
        MarkingStyle::default()
    }

    fn flat(h: f32) -> impl Fn(f32, f32) -> Option<f32> {
        move |_, _| Some(h)
    }

    fn meshes(strips: &[RoadStrip], ground: &dyn Fn(f32, f32) -> Option<f32>) -> RoadMeshes {
        let st = style();
        road_meshes(
            strips,
            &RoadContext {
                colours: None,
                ground,
                deck: &|_| false,
                style: &st,
                dead_ends: &[],
                clip: None,
                passages: None,
            },
        )
    }

    /// Where the lower road jogs sideways, the wall's top does not lie across
    /// its corner (a path beside a main road on Tenerife, 2026-12-24).
    #[test]
    fn a_walls_top_ends_at_the_near_edge_of_a_corner() {
        let s: Vec<f32> = (0..6).map(|i| i as f32).collect();
        let w = [
            Some(0.28),
            Some(0.27),
            Some(0.25),
            Some(1.43),
            None,
            Some(2.4),
        ];
        let cut = off_corners(&w, &s);
        assert_eq!(cut, [w[0], w[1], w[2], Some(0.25), None, w[5]]);
        // A road turning away gently is followed.
        let w: Vec<Option<f32>> = (0..6).map(|i| Some(0.3 + 0.5 * i as f32)).collect();
        assert_eq!(off_corners(&w, &s), w);
    }

    /// A short wide spot between two roads stays a wall; a long one turns
    /// into a verge gently; rows without a lower road do not matter.
    #[test]
    fn a_walls_top_turns_into_a_verge_gently() {
        let s: Vec<f32> = (0..40).map(|i| i as f32).collect();
        let mut w = vec![Some(0.3); 40];
        w[3..10].copy_from_slice(&[0.5, 0.8, 1.3, 1.25, 0.9, 0.8, 0.6].map(Some));
        w[20..40].fill(Some(2.0));
        w[39] = None;
        let v = verge_share(&w, &s);
        assert!(v[..20].iter().all(|&v| v == 0.0), "{v:?}");
        assert!(v[35] == 1.0, "{v:?}");
        for i in 0..38 {
            assert!(
                (v[i + 1] - v[i]).abs() <= 1.0 / LEDGE_RAMP_M + 1e-6,
                "{v:?}"
            );
        }
    }

    /// Where a road narrows at a wall the lane lines run straight, not in a
    /// zigzag over two triangles per row (Andorra la Vella, 2026-12-24).
    #[test]
    fn lane_lines_run_straight_where_the_road_narrows() {
        let mut m = MeshArrays::default();
        // 7 m wide, then 6 m a metre on (the left edge moves in).
        for (x, left) in [(0.0, -3.5f32), (1.0, -2.5)] {
            for (z, u) in [(left, -3.5f32), (3.5, 3.5)] {
                vertex(
                    &mut m,
                    Vec3::new(x, 0.0, z),
                    Vec3::Y,
                    [1.0; 3],
                    3.5,
                    [u, x],
                    [0.0; 2],
                );
            }
        }
        wedge(&mut m, 0);
        let mut seen = 0;
        for t in m.indices.as_chunks::<3>().0 {
            // The triangle's middle: its u against the row's there.
            let mean =
                |f: &dyn Fn(usize) -> f32| t.iter().map(|&i| f(i as usize)).sum::<f32>() / 3.0;
            let (x, z) = (mean(&|i| m.positions[i][0]), mean(&|i| m.positions[i][2]));
            let left = -3.5 + x;
            let u = -3.5 + 7.0 * (z - left) / (3.5 - left);
            assert!((mean(&|i| m.uvs[i][0]) - u).abs() < 0.04, "{x} {z}");
            seen += 1;
        }
        assert_eq!(seen, 2 * WEDGE_COLUMNS);
    }

    /// The defect "road above the ground" (Las Cañadas): on a flat plain
    /// with the terrain settled 8 cm below the drawn surface, nothing of
    /// the road edge stands above the terrain beyond the lip: the shoulder
    /// slopes from 3 cm below the surface to under the terrain, and no
    /// vertical face shows more than the lip.
    #[test]
    fn the_road_edge_blends_into_flat_terrain() {
        let road_y = 100.0f32;
        let terrain = road_y + crate::ROAD_SURFACE_LIFT_M - 0.08;
        let g = flat(terrain);
        let s = strip(
            RoadClass::Secondary,
            6.0,
            road_y,
            RoadDress::of_class(RoadClass::Secondary, 6.0),
        );
        let m = meshes(&[s], &g).roads;
        let top = road_y + crate::ROAD_SURFACE_LIFT_M;
        for (q, b) in m.positions.iter().zip(&m.uvs_b) {
            let (_, kind, _) = decode_b(b[0]);
            let beside = (q[2] - 50.0).abs() > 3.0 + 1e-3;
            if beside {
                // Beyond the edge every vertex is at most the lip above the
                // terrain, the shoulders' outer rows under it.
                assert!(q[1] <= top + 1e-4, "{q:?}");
                if kind == Kind::Shoulder as u8 && (q[2] - 50.0).abs() > 3.05 {
                    assert!(q[1] < terrain, "outer shoulder under the ground: {q:?}");
                }
            }
        }
        // The shoulder: 0.4 m + 1.5 × the drop.
        let sh = shoulder(Vec3::new(0.0, top, 53.0), Vec3::Z, &g, false);
        assert!((sh.width - (SHOULDER_MIN_M + SHOULDER_SLOPE * 0.08)).abs() < 1e-4);
        assert!((sh.outer_y - (terrain - SHOULDER_SINK_M)).abs() < 1e-4);
        assert!(sh.wall_m() == 0.0 && sh.bottom_y < sh.outer_y);
        // The tallest vertical face above the terrain is the lip (3 cm):
        // the old 2 m edge face stood 8 cm above the plain along the road.
        let above: f32 = m
            .positions
            .iter()
            .zip(&m.uvs_b)
            .filter(|(_, b)| decode_b(b[0]).1 == Kind::Wall as u8)
            .map(|(q, _)| q[1] - terrain)
            .fold(f32::MIN, f32::max);
        assert!(above <= 0.08 + 1e-4, "{above}");
        let walls_above = m
            .positions
            .iter()
            .zip(&m.uvs_b)
            .filter(|(q, b)| {
                decode_b(b[0]).1 == Kind::Wall as u8 && q[1] > top - SHOULDER_STEP_M + 1e-4
            })
            .count();
        // Only the lip's top row (11 points × 2 sides) is above the lip.
        assert_eq!(walls_above, 22);
    }

    /// Ground that drops 3 m (a wall) and 0.5 m (a verge) by turns along
    /// [`strip`]'s points (every 10 m), below the drawn surface over
    /// `road_y`.
    fn saw_ground(road_y: f32) -> impl Fn(f32, f32) -> Option<f32> {
        let top = road_y + crate::ROAD_SURFACE_LIFT_M;
        move |x, _| {
            let wall = (x / 10.0).round() as i32 % 2 == 0;
            Some(top - if wall { 3.0 } else { 0.5 })
        }
    }

    /// The side dress beside [`saw_ground`] with and without a sidewalk:
    /// walls and verges by turns.
    fn saw_meshes() -> Vec<RoadMeshes> {
        let g = saw_ground(100.0);
        let plain = strip(
            RoadClass::Secondary,
            6.0,
            100.0,
            RoadDress::of_class(RoadClass::Secondary, 6.0),
        );
        let mut walked = plain.clone();
        walked.dress.sidewalk_m = [2.0, 2.0];
        walked.dress.town = true;
        let m = [meshes(&[plain], &g), meshes(&[walked], &g)];
        for m in &m {
            // Both kinds stand at the outer row: verges (shoulder) and walls
            // reaching down past the 3 m drop.
            assert!(
                m.roads
                    .uvs_b
                    .iter()
                    .any(|b| decode_b(b[0]).1 == Kind::Shoulder as u8)
            );
            assert!(m.roads.positions.iter().any(|q| q[1] < 100.0 - 3.0));
        }
        m.into()
    }

    /// Bug 2026-12-18 (see-through holes in the walls and verges beside
    /// raised roads): every column of the side dress had its own point's
    /// code, so the ledge and skirt triangles between a wall and a verge
    /// (and every verge's skirt) mixed codes, and the shader's dead-end fade
    /// – the fraction of the interpolated code – cut them open. No road
    /// triangle mixes codes.
    #[test]
    fn side_dress_triangles_never_mix_vertex_codes() {
        for m in saw_meshes() {
            for (what, a) in [("roads", &m.roads), ("overlays", &m.overlays)] {
                let mixed = crate::road_holes::mixed_code_triangles(a);
                assert!(
                    mixed.is_empty(),
                    "{what}: {} triangles of mixed codes, the first at {:?}",
                    mixed.len(),
                    mixed.first()
                );
            }
        }
    }

    /// The same as the shader sees it (`road.wesl`: the fade from the
    /// fraction of the interpolated `uv_b.x`, the kind from its rounded
    /// value): inside every triangle of the side dress away from dead ends
    /// no pixel can be discarded and the kind is its corners'.
    #[test]
    fn the_shaders_fade_never_cuts_the_side_dress() {
        use crate::road_ends::fade_can_discard;
        for m in saw_meshes() {
            let a = &m.roads;
            for t in a.indices.as_chunks::<3>().0 {
                let x = t.map(|i| a.uvs_b[i as usize][0]);
                let kind = decode_b(x[0]).1;
                const N: u32 = 6;
                for i in 0..=N {
                    for j in 0..=N - i {
                        let (w0, w1) = (i as f32 / N as f32, j as f32 / N as f32);
                        let v = x[0] * w0 + x[1] * w1 + x[2] * (1.0 - w0 - w1);
                        assert!(
                            !fade_can_discard(v, 1.5),
                            "discard at {v} in a triangle of codes {x:?}"
                        );
                        assert_eq!(decode_b(v).1, kind, "{x:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn deep_drops_get_walls_and_rising_ground_a_flat_verge() {
        // The ground 5 m below: the widest verge, 1.5 m deep, then a wall
        // down to below the ground (one profile, decision 2026-12-18).
        let sh = shoulder(Vec3::new(0.0, 10.0, 0.0), Vec3::X, &flat(5.0), false);
        let widest = SHOULDER_MIN_M + SHOULDER_SLOPE * SHOULDER_MAX_DROP_M;
        assert!((sh.width - widest).abs() < 1e-4);
        assert!((sh.outer_y - (10.0 - SHOULDER_MAX_DROP_M - SHOULDER_SINK_M)).abs() < 1e-4);
        assert!((sh.bottom_y - (5.0 - SKIRT_M)).abs() < 1e-4);
        assert!((sh.wall_m() - (sh.outer_y - 5.0)).abs() < 1e-4);
        // A cutting (ground above the road): the narrowest verge at the lip.
        let cut = shoulder(Vec3::new(0.0, 10.0, 0.0), Vec3::X, &flat(11.0), false);
        assert_eq!(cut.width, SHOULDER_MIN_M);
        assert!((cut.outer_y - (10.0 - SHOULDER_STEP_M)).abs() < 1e-5);
        // No terrain: a plain skirt.
        let none = shoulder(Vec3::new(0.0, 10.0, 0.0), Vec3::X, &|_, _| None, false);
        assert!((none.bottom_y - (10.0 - EDGE_DEPTH_M)).abs() < 1e-5);
        // In a junction zone the verge stays narrow.
        let j = shoulder(Vec3::new(0.0, 10.0, 0.0), Vec3::X, &flat(9.0), true);
        assert_eq!(j.width, SHOULDER_MIN_M);
    }

    /// Per side and point of a straight strip along x at z = 50 (half
    /// width `half`): the verge's outer edge (distance beyond the
    /// carriageway's edge, height) and the lowest wall vertex below it.
    fn outline(m: &MeshArrays, half: f32, side: f32) -> Vec<(f32, f32, f32)> {
        let mut cols: std::collections::BTreeMap<i32, (f32, f32, f32)> = Default::default();
        for (q, b) in m.positions.iter().zip(&m.uvs_b) {
            let d = (q[2] - 50.0) * side - half;
            if d < 0.05 {
                continue;
            }
            let c = cols
                .entry((q[0] * 10.0).round() as i32)
                .or_insert((0.0, 0.0, f32::MAX));
            let kind = decode_b(b[0]).1;
            if kind == Kind::Shoulder as u8 && d > c.0 {
                (c.0, c.1) = (d, q[1]);
            }
            if kind == Kind::Wall as u8 {
                c.2 = c.2.min(q[1]);
            }
        }
        cols.into_values().collect()
    }

    /// Decision 2026-12-18 (spec 4.8.3): one profile for every drop. Where
    /// the ground's drop hovers round the old 1.5 m threshold (1.45 m and
    /// 1.55 m by turns, every 10 m) the outer edge, its height and the
    /// wall's foot change by no more than the ground does – the old dress
    /// turned from a 2.6 m verge into a 0.4 m wall and back (saw teeth).
    #[test]
    fn the_profile_is_continuous_where_the_drop_hovers_near_the_old_threshold() {
        let top = 100.0 + crate::ROAD_SURFACE_LIFT_M;
        let g = move |x: f32, _: f32| {
            let deep = (x / 10.0).round() as i32 % 2 == 0;
            Some(top - if deep { 1.55 } else { 1.45 })
        };
        let s = strip(
            RoadClass::Secondary,
            6.0,
            100.0,
            RoadDress::of_class(RoadClass::Secondary, 6.0),
        );
        let m = meshes(&[s], &g);
        assert!(crate::road_holes::mixed_code_triangles(&m.roads).is_empty());
        for side in [-1.0, 1.0] {
            let cols = outline(&m.roads, 3.0, side);
            assert_eq!(cols.len(), 11, "{cols:?}");
            for w in cols.windows(2) {
                let ((w0, y0, b0), (w1, y1, b1)) = (w[0], w[1]);
                assert!((w1 - w0).abs() < 0.2, "outer edge steps: {cols:?}");
                assert!((y1 - y0).abs() < 0.15, "outer height steps: {cols:?}");
                assert!((b1 - b0).abs() < 0.15, "wall foot steps: {cols:?}");
            }
        }
    }

    /// Decision 2026-12-18 (spec 4.8.3): a path 1.3 m above a main road
    /// beside it (centres 6 m apart, 1.5 m of ground between their edges)
    /// drew its verge over the main road's lanes; it ends at the main
    /// road's edge now. The main road's own dress keeps its width.
    #[test]
    fn a_verge_is_cut_back_at_another_roads_carriageway() {
        let mut main = strip(
            RoadClass::Primary,
            7.0,
            100.0,
            RoadDress::of_class(RoadClass::Primary, 7.0),
        );
        main.points.iter_mut().for_each(|p| p[2] = 50.0);
        let mut path = strip(
            RoadClass::Path,
            2.0,
            101.3,
            RoadDress::of_class(RoadClass::Path, 2.0),
        );
        path.points.iter_mut().for_each(|p| p[2] = 56.0);
        let g = flat(100.0);
        let st = style();
        let ctx = RoadContext {
            colours: None,
            ground: &g,
            deck: &|_| false,
            style: &st,
            dead_ends: &[],
            clip: None,
            passages: None,
        };
        let strips = [main, path];
        let (m, own) = road_meshes_owned(&strips, &[], &[], &ctx);
        let a = &m.roads;
        let main_edge = 50.0 + 3.5;
        let mut path_dress = 0;
        for (t, &o) in a.indices.as_chunks::<3>().0.iter().zip(&own[0]) {
            let kinds = t.map(|i| decode_b(a.uvs_b[i as usize][0]).1);
            if o != 1 || kinds[0] == Kind::Surface as u8 {
                continue;
            }
            path_dress += 1;
            for i in t {
                let q = a.positions[*i as usize];
                assert!(
                    q[2] >= main_edge - 1e-3,
                    "path dress over the main road: {q:?}"
                );
            }
        }
        assert!(path_dress > 0);
        assert!(crate::road_holes::mixed_code_triangles(a).is_empty());
        // Without the main road the path's verge reaches past its edge.
        let alone = meshes(std::slice::from_ref(&strips[1]), &g).roads;
        assert!(alone.positions.iter().any(|q| q[2] < main_edge - 0.5));
    }

    #[test]
    #[ignore = "kerbs off until W2d (spec 4.8.10)"]
    fn kerbs_and_sidewalks_stand_beside_the_road() {
        let dress = RoadDress {
            sidewalk_m: [2.0, 0.0],
            ..RoadDress::of_class(RoadClass::Residential, 6.0)
        };
        let g = flat(0.0);
        let m = meshes(&[strip(RoadClass::Residential, 6.0, 0.05, dress)], &g).roads;
        let top = 0.05 + crate::ROAD_SURFACE_LIFT_M;
        let left = 50.0 - 3.0; // −right of +x is −z
        let sidewalk: Vec<&[f32; 3]> = m
            .positions
            .iter()
            .zip(&m.uvs_b)
            .filter(|(_, b)| decode_b(b[0]).1 == Kind::Sidewalk as u8)
            .map(|(q, _)| q)
            .collect();
        assert_eq!(sidewalk.len(), 22);
        // On the left (z < 47), 12 cm above the road, 2 m wide, falling 2 %
        // towards the road.
        for q in &sidewalk {
            assert!(q[2] <= left + 1e-4 && q[2] >= left - 2.0 - 1e-4, "{q:?}");
            assert!(
                q[1] >= top + 0.12 - 1e-4 && q[1] <= top + 0.12 + 0.04 + 1e-4,
                "{q:?}"
            );
        }
        // The kerb face faces the road (+z on the left side).
        let kerb: Vec<usize> = (0..m.positions.len())
            .filter(|&i| decode_b(m.uvs_b[i][0]).1 == Kind::Kerb as u8)
            .collect();
        assert_eq!(kerb.len(), 22);
        assert!(kerb.iter().all(|&i| m.normals[i][2] > 0.99));
        // The riding surface itself is unchanged: the carriageway's
        // vertices stay at the surface height, within the road width.
        for (q, b) in m.positions.iter().zip(&m.uvs_b) {
            if decode_b(b[0]).1 == Kind::Surface as u8 {
                assert!((q[1] - top).abs() < 1e-5 && (q[2] - 50.0).abs() <= 3.0 + 1e-4);
            }
        }
        // No sidewalk on the right: the shoulder starts at the road edge.
        assert!(m.positions.iter().all(|q| q[1] <= top + 0.2));
    }

    #[test]
    fn surface_vertices_carry_the_marking_code_and_the_arc_length() {
        let dress = RoadDress {
            start_m: 500.0,
            ..RoadDress::of_class(RoadClass::Primary, 7.5)
        };
        let m = meshes(
            &[strip(RoadClass::Primary, 7.5, 0.0, dress.clone())],
            &flat(-1.0),
        )
        .roads;
        let code = MarkCode::of(
            &dress,
            RoadClass::Primary,
            RoadSurface::Asphalt,
            &Default::default(),
        );
        assert_eq!(code.centre, CentreLine::Dashed);
        let surf: Vec<usize> = (0..m.positions.len())
            .filter(|&i| decode_b(m.uvs_b[i][0]).1 == Kind::Surface as u8)
            .collect();
        assert_eq!(surf.len(), 22);
        for &i in &surf {
            assert_eq!(m.uvs_b[i][1], code.lines_code() as f32);
            assert_eq!(m.colors[i][3], 3.75, "half width in the alpha");
        }
        assert_eq!(m.uvs[surf[0]][1], 500.0);
        assert!((m.uvs[surf[21]][1] - 600.0).abs() < 1e-3);
        // Codes survive the float round trip.
        let (layer, kind, extra) = decode_b(code_b(6, Kind::Crossing, 21));
        assert_eq!((layer, kind, extra), (6, Kind::Crossing as u8, 21));
        let (_, _, extra) = decode_b(code_b(1, Kind::Surface, 255));
        assert_eq!(extra, 255, "the wear grade's bits survive too");
        // The wear grade rides along in the extra bits.
        let (_, _, extra) = decode_b(m.uvs_b[surf[0]][0]);
        assert_eq!(MarkCode::decode(0, extra).wear, code.wear);
        assert!(code.wear > 0);
    }

    /// Road damage is drawn only (spec §4.6, *Road look*): a worn minor
    /// road and a kept-up main road on the same line have the same
    /// geometry – the ridden surface does not change with the wear grade.
    #[test]
    fn the_wear_grade_changes_no_geometry() {
        let dress = RoadDress::of_class(RoadClass::Primary, 6.0);
        let main = strip(RoadClass::Primary, 6.0, 0.0, dress.clone());
        let mut worn = strip(RoadClass::Primary, 6.0, 0.0, dress.clone());
        worn.class = RoadClass::Unclassified;
        worn.surface = RoadSurface::WornAsphalt;
        worn.condition.smoothness = ocw_world::road_condition::Smoothness::VeryBad;
        let (a, b) = (
            meshes(std::slice::from_ref(&main), &flat(-0.1)).roads,
            meshes(std::slice::from_ref(&worn), &flat(-0.1)).roads,
        );
        let ga = MarkCode::of(&main.dress, main.class, main.surface, &main.condition).wear;
        let gb = MarkCode::of(&worn.dress, worn.class, worn.surface, &worn.condition).wear;
        assert!(gb > ga + 2, "{ga} {gb}");
        assert_eq!(a.positions, b.positions);
        assert_eq!(a.normals, b.normals);
        assert_eq!(a.indices, b.indices);
        assert_eq!(a.uvs, b.uvs);
    }

    #[test]
    fn crossings_become_overlays_over_their_painted_length() {
        let st = style();
        let dress = RoadDress {
            crossings: vec![Crossing {
                along_m: 40.0,
                kind: CrossingKind::Zebra,
                half: Half::Both,
            }],
            ..RoadDress::of_class(RoadClass::Residential, 6.0)
        };
        let m = meshes(
            &[strip(RoadClass::Residential, 6.0, 0.0, dress)],
            &flat(-1.0),
        )
        .overlays;
        assert!(!m.indices.is_empty());
        let xs: Vec<f32> = m.positions.iter().map(|q| q[0]).collect();
        let (lo, hi) = (
            xs.iter().copied().fold(f32::MAX, f32::min),
            xs.iter().copied().fold(f32::MIN, f32::max),
        );
        let len = st.zebra_length_m;
        assert!(
            (lo - (40.0 - len / 2.0 - OVERLAY_MARGIN_M)).abs() < 1e-3,
            "{lo}"
        );
        assert!(
            (hi - (40.0 + len / 2.0 + OVERLAY_MARGIN_M)).abs() < 1e-3,
            "{hi}"
        );
        // Just above the road surface, across its full width.
        assert!(
            m.positions
                .iter()
                .all(|q| (q[1] - (crate::ROAD_SURFACE_LIFT_M + OVERLAY_LIFT_M)).abs() < 1e-5)
        );
        assert!(
            m.uvs_b
                .iter()
                .all(|b| decode_b(b[0]).1 == Kind::Crossing as u8 && b[1] == 0.0)
        );
        // Not on cobbles.
        let mut cobbles = strip(RoadClass::Residential, 6.0, 0.0, RoadDress::default());
        cobbles.surface = RoadSurface::Paving;
        cobbles.dress.crossings = vec![Crossing {
            along_m: 40.0,
            kind: CrossingKind::Zebra,
            half: Half::Both,
        }];
        assert!(meshes(&[cobbles], &flat(-1.0)).overlays.indices.is_empty());
    }

    /// The headset quality's far roads (spec 14I): a winding road on a
    /// slope keeps within the tolerance of its points, the straight ends
    /// at most a step apart, and the far mesh is the carriageway alone –
    /// a small share of the near mesh's triangles, its vertices coded as
    /// road surface.
    #[test]
    fn far_roads_are_the_simplified_carriageway() {
        // A straight line: the ends and a point every step.
        let line: Vec<Vec3> = (0..=100)
            .map(|i| Vec3::new(i as f32 * 5.0, 0.0, 0.0))
            .collect();
        let kept = simplified(&line, FAR_ROAD_TOLERANCE_M, FAR_ROAD_MAX_STEP_M);
        assert_eq!(kept.first(), Some(&0));
        assert_eq!(kept.last(), Some(&100));
        assert!(
            kept.windows(2)
                .all(|w| line[w[1]].distance(line[w[0]]) <= FAR_ROAD_MAX_STEP_M)
        );
        assert!(kept.len() <= 6, "{kept:?}");
        // A hairpin road climbing a slope: every dropped point lies within
        // the tolerance of the kept line.
        let pts: Vec<[f32; 3]> = (0..400)
            .map(|i| {
                let a = i as f32 * 0.05;
                [a.cos() * 60.0 + i as f32, i as f32 * 0.1, a.sin() * 60.0]
            })
            .collect();
        let v: Vec<Vec3> = pts.iter().map(|q| Vec3::from(*q)).collect();
        let kept = simplified(&v, FAR_ROAD_TOLERANCE_M, FAR_ROAD_MAX_STEP_M);
        assert!(kept.len() < v.len() / 3, "{} of {}", kept.len(), v.len());
        for w in kept.windows(2) {
            let (a, b) = (v[w[0]], v[w[1]]);
            for q in &v[w[0]..=w[1]] {
                let d = b - a;
                let t = ((*q - a).dot(d) / d.length_squared()).clamp(0.0, 1.0);
                assert!((*q - (a + d * t)).length() <= FAR_ROAD_TOLERANCE_M + 1e-3);
            }
        }
        let mut s = strip(RoadClass::Secondary, 6.0, 100.0, RoadDress::default());
        s.points = pts;
        let st = style();
        let ground = flat(90.0);
        let ctx = RoadContext {
            colours: None,
            ground: &ground,
            deck: &|_| false,
            style: &st,
            dead_ends: &[],
            clip: None,
            passages: None,
        };
        let near = road_meshes(std::slice::from_ref(&s), &ctx).roads;
        let far = far_road_mesh(std::slice::from_ref(&s), &[], &ctx);
        assert_eq!(
            far.indices.len() / 6,
            kept.len() - 1,
            "two triangles a segment"
        );
        assert!(
            far.indices.len() * 20 < near.indices.len(),
            "far {} near {}",
            far.indices.len() / 3,
            near.indices.len() / 3
        );
        assert!(
            far.uvs_b
                .iter()
                .all(|b| decode_b(b[0]).1 == Kind::Surface as u8)
        );
        assert_eq!(far.positions.len(), far.colors.len());
        assert_eq!(far.positions.len(), far.uvs.len());
        // Lifted above the strip's points.
        let lowest = far
            .positions
            .iter()
            .map(|p| p[1])
            .fold(f32::INFINITY, f32::min);
        assert!(lowest >= FAR_ROAD_LIFT_M - 1e-3, "{lowest}");
    }
}
