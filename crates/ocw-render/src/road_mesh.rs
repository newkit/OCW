//! Road strip meshes (spec §4.4, §4.6 step 6, §14 Phase 8 T5): the
//! carriageway with its marking code, kerbs and sidewalks in towns, the
//! shoulder that blends the road edge into the terrain, retaining walls
//! where the terrain falls away, and the overlays of the crossings, stop
//! and give-way lines.
//!
//! Every vertex carries what `road.wesl` needs:
//! - `uv` = (across, along) in metres: across from the road's centre (+
//!   right of the strip's direction), along the road edge's arc length
//!   (dashes, wear and textures run on across tiles); on a verge its
//!   place on the ground (spec 4.6 step 6 *Texture in bends*);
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
use crate::road_far::{SideRows, StripRows};
use ocw_world::junction::rank::Rank;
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
    /// The roads as drawn from afar ([`crate::road_far`]; only the tiles'
    /// meshes have them, `package::tile_road_meshes`).
    pub far: MeshArrays,
    /// Where the strips lie in `roads` until the seams are stitched (what
    /// `far` is made from).
    pub(crate) rows: Vec<StripRows>,
    /// How far along their road the triangles lie whose texture was laid
    /// anew ([`edge_along`], [`lay_square`]).
    pub(crate) passed: Passed,
}

/// Index ranges of a road mesh, ascending, and how far along its road each
/// lies (m): where the texture's along coordinate does not say it. A road
/// over itself keeps the stretch passed first (`one_surface::settle`), and
/// the next tile counts by the road, not by the texture.
pub(crate) type Passed = Vec<(std::ops::Range<usize>, f32)>;

impl RoadMeshes {
    /// Makes `far` from `roads`: before anything moves or cuts triangles of
    /// `roads` (`one_surface::settle`, `road_seams::stitch`). `own`: per
    /// triangle of `roads` its owner, an index into `ranks`; returns those of
    /// `far`'s.
    pub(crate) fn make_far(&mut self, own: &[u32], ranks: &[Rank]) -> Vec<u32> {
        let (far, own) = crate::road_far::far_mesh(&self.roads, &self.rows, own, ranks);
        self.far = far;
        self.rows = Vec::new();
        own
    }

    /// `m`'s roads and overlays after these.
    pub(crate) fn append(&mut self, m: Self) {
        let (v, i) = (self.roads.positions.len(), self.roads.indices.len());
        self.rows
            .extend(m.rows.into_iter().map(|r| r.moved(v as u32, i)));
        self.passed.extend(
            (m.passed.into_iter()).map(|(span, along)| (span.start + i..span.end + i, along)),
        );
        self.roads.append(m.roads);
        self.overlays.append(m.overlays);
        self.far.append(m.far);
    }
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
    // surface's noise). The centre has a vertex per piece, with the along
    // coordinate of the piece's middle: with one for all, the far pieces
    // of a wide fan were sheared over the whole arc's length.
    let mut arc = 0.0;
    let mut last = a.with_y(0.0);
    for k in 0..=pieces {
        let t = k as f32 / pieces as f32;
        let ang = aa + span * t;
        let r = ra + (rb - ra) * t;
        let y = a.y + (b.y - a.y) * t;
        let q = Vec3::new(c.x + r * ang.cos(), y, c.z + r * ang.sin());
        // The rim's own length: where the road's width changes at the
        // corner it runs out as well as round.
        arc += last.distance(q.with_y(0.0));
        last = q.with_y(0.0);
        code(m, q, [u_rim, v + arc]);
    }
    let painted = {
        let extra = decode_b(look.b[0]).2;
        MarkCode::decode(look.b[1] as u32, extra).painted()
    };
    for k in 0..pieces {
        let (i, j) = (base + k, base + k + 1);
        let mid = 0.5 * (m.uvs[i as usize][1] + m.uvs[j as usize][1]);
        let centre = m.positions.len() as u32;
        code(m, c, [0.0, mid]);
        let (pc, pi, pj) = (
            Vec3::from(m.positions[centre as usize]),
            Vec3::from(m.positions[i as usize]),
            Vec3::from(m.positions[j as usize]),
        );
        // Up-facing: negative 2D cross product in (x, z).
        let d = (pi.xz() - pc.xz()).perp_dot(pj.xz() - pc.xz());
        if d < 0.0 {
            m.indices.extend([centre, i, j]);
        } else {
            m.indices.extend([centre, j, i]);
        }
        // The rim lies further out than the road is wide, or the ground is
        // steep.
        if !painted {
            let rim = (pj - pi).with_y(0.0);
            let from = m.indices.len() - 3;
            lay_flat(m, from..from + 3, [f64::from(rim.x), f64::from(rim.z)]);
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
            (&mut Vec::new(), &mut Vec::new()),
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

/// The look of the carriageway of `s`, without a round end's.
fn strip_look(s: &RoadStrip, ctx: &RoadContext<'_>) -> SurfaceLook {
    let layer = s.surface.code();
    let code = MarkCode::of(&s.dress, s.class, s.surface, &s.condition);
    let c = crate::package::road_colour(s.class, s.surface);
    SurfaceLook {
        far: ctx.colour(layer, [c[0], c[1], c[2]]),
        half: s.width_m / 2.0,
        b: [
            code_b(layer, Kind::Surface, code.extra_code()),
            code.lines_code() as f32,
        ],
    }
}

/// The carriageway of `s` drawn on beyond its end row `row` ([left, right],
/// as shaped; `last`: its last one) up to `far` (from left to right, the
/// first and last at the corners): what lies open between it and the
/// surface it joins.
pub(crate) fn end_fill(
    m: &mut MeshArrays,
    s: &RoadStrip,
    last: bool,
    row: [[f32; 3]; 2],
    far: &[Vec3],
    ctx: &RoadContext<'_>,
) {
    let look = strip_look(s, ctx);
    let lift = Vec3::Y * crate::ROAD_SURFACE_LIFT_M;
    let [l, r] = row.map(|q| Vec3::from(q) + lift);
    let length: f32 = (s.points.windows(2))
        .map(|w| Vec3::from(w[0]).distance(Vec3::from(w[1])))
        .sum();
    let (v, dv) = if last {
        (s.dress.start_m + length, 1.0)
    } else {
        (s.dress.start_m, -1.0)
    };
    let base = m.positions.len() as u32;
    for (k, f) in far.iter().enumerate() {
        let t = k as f32 / (far.len() - 1).max(1) as f32;
        let near = l.lerp(r, t);
        let f = *f + lift;
        let u = look.half * (2.0 * t - 1.0);
        for (q, d) in [(near, 0.0), (f, f.xz().distance(near.xz()))] {
            vertex(m, q, Vec3::Y, look.far, look.half, [u, v + dv * d], look.b);
        }
    }
    for k in 0..far.len() as u32 - 1 {
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| base + 2 * k + i);
        for t in [[a, b, c], [b, d, c]] {
            let p = t.map(|i| Vec3::from(m.positions[i as usize]).xz());
            let turn = (p[1] - p[0]).perp_dot(p[2] - p[0]);
            // Up-facing: negative 2D cross product in (x, z).
            if turn < -1e-6 {
                m.indices.extend(t);
            } else if turn > 1e-6 {
                m.indices.extend([t[0], t[2], t[1]]);
            }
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
            own_ways = strip_carriageways(strips, rows, 0);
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
            strip_mesh(
                &mut out.roads,
                (&mut out.rows, &mut out.passed),
                sm,
                ctx,
                trim,
                r,
                band,
                caps,
            )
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

/// Carriageway stretched more than this many times gets its texture laid
/// anew (spec 4.6 step 6 *Texture in bends*).
pub(crate) const STRETCH_MOST: f32 = 2.0;

/// How far a triangle stretches its texture at worst: metres of road
/// drawn with one metre of the texture (`None`: a sliver, less than 1 cm
/// wide).
pub(crate) fn stretched(p: [Vec3; 3], uv: [[f32; 2]; 3]) -> Option<f32> {
    let q = uv.map(Vec2::from);
    let (e1, e2) = (p[1] - p[0], p[2] - p[0]);
    let nrm = e1.cross(e2);
    let longest = e1.length().max(e2.length()).max(p[1].distance(p[2]));
    if nrm.length() < 0.01 * longest || longest <= 0.0 {
        return None;
    }
    // The texture coordinates' gradient in the triangle's plane, and
    // its smaller singular value.
    let x = e1.normalize();
    let y = nrm.normalize().cross(x);
    let gx = (q[1] - q[0]) / e1.length();
    let gy = (q[2] - q[0] - gx * e2.dot(x)) / e2.dot(y);
    let (tr, det) = (gx.length_squared() + gy.length_squared(), gx.perp_dot(gy));
    let least = (tr / 2.0 - (tr * tr / 4.0 - det * det).max(0.0).sqrt()).max(0.0);
    Some(1.0 / least.sqrt().max(1e-6))
}

/// The texture coordinates of the triangle `p` laid down in its own plane,
/// a metre per metre: `mid` at its middle, the along coordinate growing
/// along `dir` (x, z). For the triangles of junction surfaces and places
/// that the frame of the road's line would stretch ([`STRETCH_MOST`]):
/// outside a bend within the line, where many points have the same nearest
/// point on it, and on the steep ground between two roads.
pub(crate) fn laid_flat(p: [Vec3; 3], mid: [f64; 2], dir: [f64; 2]) -> [[f32; 2]; 3] {
    let mut nrm = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
    if nrm.y < 0.0 {
        nrm = -nrm;
    }
    let ahead = Vec3::new(dir[0] as f32, 0.0, dir[1] as f32).normalize_or(Vec3::X);
    let v = (ahead - nrm * nrm.dot(ahead)).normalize_or(Vec3::Y);
    let u = v.cross(nrm);
    let c = (p[0] + p[1] + p[2]) / 3.0;
    p.map(|q| {
        [
            (mid[0] + f64::from((q - c).dot(u))) as f32,
            (mid[1] + f64::from((q - c).dot(v))) as f32,
        ]
    })
}

/// The corners and texture coordinates of the triangle at `m.indices[k..]`.
fn triangle(m: &MeshArrays, k: usize) -> ([Vec3; 3], [[f32; 2]; 3]) {
    let t: [usize; 3] = std::array::from_fn(|c| m.indices[k + c] as usize);
    (t.map(|i| Vec3::from(m.positions[i])), t.map(|i| m.uvs[i]))
}

/// Whether that triangle stretches its texture ([`STRETCH_MOST`]).
fn streaked(m: &MeshArrays, k: usize) -> bool {
    let (p, uv) = triangle(m, k);
    stretched(p, uv).is_some_and(|s| s > STRETCH_MOST)
}

/// Lays the stretched ones of the triangles `span` of `m` down in their own
/// plane ([`laid_flat`]), along `dir` (x, z). Only where no lines are
/// painted: the across coordinate changes.
pub(crate) fn lay_flat(m: &mut MeshArrays, span: std::ops::Range<usize>, dir: [f64; 2]) {
    for k in span.step_by(3) {
        if !streaked(m, k) {
            continue;
        }
        let (p, uv) = triangle(m, k);
        let mid = [0, 1].map(|c| f64::from(uv[0][c] + uv[1][c] + uv[2][c]) / 3.0);
        for (c, uv) in laid_flat(p, mid, dir).into_iter().enumerate() {
            let i = m.indices[k + c];
            let j = recoded(m, i, m.uvs_b[i as usize][0]);
            m.uvs[j as usize] = uv;
            m.indices[k + c] = j;
        }
    }
}

/// Lays the texture of the carriageway between two rows (the triangles
/// `span` of `m`) square to the road where one of them stretches it
/// ([`STRETCH_MOST`]): the along coordinate of every point is that of the
/// centre line beside it – `at` with `along`, going on along `dir`. The
/// rows of a sharp bend lie askew to the road, and with one along
/// coordinate for a whole row the texture was sheared. The across
/// coordinate stays: painted lines keep their place across the road. Along
/// it the dashes of edge and lane lines may begin elsewhere there, by as far
/// as the row lies askew (the centre line's only where a row's middle is not
/// on it). What is
/// stretched across as well – a path nearly as steep as a wall where it
/// meets a higher road, a row far wider than its road – is laid down in its
/// own plane ([`laid_flat`]), where the road has no painted lines.
fn lay_square(
    m: &mut MeshArrays,
    span: std::ops::Range<usize>,
    at: Vec3,
    along: f32,
    dir: Vec3,
    painted: bool,
) {
    if dir == Vec3::ZERO || !span.clone().step_by(3).any(|k| streaked(m, k)) {
        return;
    }
    let mut made: Vec<(u32, u32)> = Vec::new();
    for k in span.clone() {
        let i = m.indices[k];
        let j = made.iter().find(|x| x.0 == i).map(|x| x.1);
        m.indices[k] = j.unwrap_or_else(|| {
            let j = recoded(m, i, m.uvs_b[i as usize][0]);
            m.uvs[j as usize][1] = along + (Vec3::from(m.positions[i as usize]) - at).dot(dir);
            made.push((i, j));
            j
        });
    }
    if !painted {
        lay_flat(m, span, [f64::from(dir.x), f64::from(dir.z)]);
    }
}

/// The least texture a metre of a road's edge gets (m) before it is laid
/// anew ([`edge_along`]) …
pub(crate) const EDGE_LEAST: f32 = 0.5;
/// … and what it gets then where the strip has room for it.
const EDGE_WANTED: f32 = 0.6;

/// The along texture coordinate of one edge of a strip (spec 4.6 step 6
/// *Texture in bends*): the centre line's length `along`, but where the
/// edge runs much longer than the centre line – round the outside of a
/// bend, most of all between two points a few centimetres apart whose rows
/// point different ways – the stretch of rows round that place shares its
/// length evenly. With the centre line's length alone, 1.4 cm of cobbles
/// were drawn over 1 m of road there (Vaduz, 2026-12-25). The strip's ends
/// keep theirs: the next strip or junction surface goes on from them.
pub(crate) fn edge_along(edge: &[Vec3], along: &[f32]) -> Vec<f32> {
    let n = edge.len();
    let mut v = along.to_vec();
    let mut cum = vec![0.0f32; n];
    for i in 1..n {
        cum[i] = cum[i - 1] + edge[i].distance(edge[i - 1]);
    }
    let share = |v: &[f32], a: usize, b: usize| (v[b] - v[a]) / (cum[b] - cum[a]).max(1e-6);
    for i in 1..n {
        if cum[i] - cum[i - 1] < 1e-3 || share(&v, i - 1, i) >= EDGE_LEAST {
            continue;
        }
        let (mut a, mut b) = (i - 1, i);
        while share(&v, a, b) < EDGE_WANTED && (a > 0 || b + 1 < n) {
            // The nearer row first.
            let before = (a > 0).then(|| cum[a] - cum[a - 1]);
            let after = (b + 1 < n).then(|| cum[b + 1] - cum[b]);
            match (before, after) {
                (Some(l), Some(r)) if l <= r => a -= 1,
                (Some(_), None) => a -= 1,
                _ => b += 1,
            }
        }
        let (va, each) = (v[a], share(&v, a, b));
        for k in a + 1..b {
            v[k] = va + each * (cum[k] - cum[a]);
        }
    }
    v
}

/// The carriageways of `strips` (owners: their indices), for cutting
/// back the side dress ([`Clip`]); with room for `more` triangles.
pub fn strip_carriageways(
    strips: &[RoadStrip],
    rows: &[Option<&Rows>],
    more: usize,
) -> crate::carriageways::Carriageways {
    let mut c = crate::carriageways::Carriageways::default();
    c.reserve(more + strips.iter().map(|s| 2 * s.points.len()).sum::<usize>());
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

#[allow(clippy::too_many_arguments)]
fn strip_mesh(
    m: &mut MeshArrays,
    (laid, passed): (&mut Vec<StripRows>, &mut Passed),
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
    let alongs = [0, 1].map(|k| {
        let edge: Vec<Vec3> = edges.iter().map(|e| e[k]).collect();
        edge_along(&edge, &along)
    });
    // The carriageway.
    let base = m.positions.len() as u32;
    let surface_from = m.indices.len();
    let mut note = |m: &MeshArrays, from: usize, i: u32| {
        let span = from..m.indices.len();
        let by_texture = |k: usize| {
            let (_, uv) = triangle(m, k);
            uv[0][1].min(uv[1][1]).min(uv[2][1])
        };
        let at = along[i as usize];
        if (span.clone().step_by(3)).any(|k| (by_texture(k) - at).abs() > 5e-4) {
            passed.push((span, at));
        }
    };
    for i in 0..n {
        for (k, side) in [-half, half].into_iter().enumerate() {
            vertex(
                m,
                edges[i][k],
                Vec3::Y,
                far,
                half,
                [side, alongs[k][i]],
                [code_b(layer, Kind::Surface, extra), lines],
            );
        }
    }
    for i in 0..n as u32 - 1 {
        let q = [edges[i as usize], edges[i as usize + 1]];
        let from = m.indices.len();
        let ahead = (p[i as usize + 1] - p[i as usize]).normalize_or_zero();
        let square = |m: &mut MeshArrays| {
            let span = from..m.indices.len();
            lay_square(
                m,
                span,
                p[i as usize],
                along[i as usize],
                ahead,
                code.painted(),
            );
        };
        if rows.is_some()
            && ((q[1][1] - q[1][0]).length() - (q[0][1] - q[0][0]).length()).abs() > WEDGE_M
        {
            wedge(m, base + 2 * i);
            square(m);
            note(m, from, i);
            continue;
        }
        let (l0, r0, l1, r1) = (
            base + 2 * i,
            base + 2 * i + 1,
            base + 2 * i + 2,
            base + 2 * i + 3,
        );
        m.indices.extend([l0, r0, l1, r0, r1, l1]);
        square(m);
        note(m, from, i);
    }
    let surface_span = surface_from..m.indices.len();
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
    let mut sides = Vec::with_capacity(2);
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
        let from = m.indices.len();
        let rows = side_dress(
            m,
            &SideDress {
                side,
                half,
                sidewalk,
                edge: &edge,
                out: &out,
                along: &alongs[si],
                kerbs: &kerbs,
                decks: &decks,
                narrow: &narrow,
                corner: false,
            },
            &look,
            ctx,
        );
        sides.push((rows, from..m.indices.len()));
    }
    if let [(Some(l), ls), (Some(r), rs)] = &sides[..] {
        laid.push(StripRows {
            n: n as u32,
            surface: base,
            sides: [l.clone(), r.clone()],
            spans: [surface_span, ls.clone(), rs.clone()],
        });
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
/// ([`RoadContext::passages`]); where its rows lie in `m` (`None`: nothing
/// drawn, or in stretches beside an opening – such a strip's far mesh is
/// simplified as the surfaces between the strips are, `crate::road_far`).
pub(crate) fn side_dress(
    m: &mut MeshArrays,
    d: &SideDress<'_>,
    look: &DressLook,
    ctx: &RoadContext<'_>,
) -> Option<SideRows> {
    let runs = ctx.passages.and_then(|t| t.split(d, ctx.deck, ctx.ground));
    let Some(runs) = runs else {
        return side_dress_run(m, d, look, ctx, [false; 2]).map(|(_, rows)| rows);
    };
    for r in &runs {
        if r.over {
            crate::passages::deck_face(m, d, r, look);
        } else if let Some((ends, _)) = side_dress_run(m, &r.dress(d), look, ctx, r.ends()) {
            crate::passages::end_caps(m, d, r, &ends, look);
        }
    }
    None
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

/// [`side_dress`] of one stretch; its two ends and where its rows lie.
///
/// `banks`: whether an opening ends the stretch at its first / last point:
/// its verge slopes down to the ground there, the opening's wall with it.
fn side_dress_run(
    m: &mut MeshArrays,
    d: &SideDress<'_>,
    look: &DressLook,
    ctx: &RoadContext<'_>,
    banks: [bool; 2],
) -> Option<([DressEnd; 2], SideRows)> {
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
    let mut walk = None;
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
        walk = Some(sb);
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
            let n = (out * (lip - sh.outer_y) + Vec3::Y * sh.width.max(1e-3)).normalize();
            let (q, u, kind, layer, colour, normal) = match row {
                // The step down to the verge is a part of it: in the walls'
                // brown it was a thin dark line along every road without
                // kerbs. (Lit as the verge is, whichever way it faces.)
                0 => (
                    top,
                    e,
                    Kind::Wall,
                    look.shoulder_layer,
                    look.shoulder_colour,
                    n,
                ),
                1 => (
                    top.with_y(lip),
                    e + side * 0.03,
                    Kind::Wall,
                    look.shoulder_layer,
                    look.shoulder_colour,
                    n,
                ),
                2 => (
                    outer.with_y(sh.outer_y),
                    e + side * sh.width,
                    Kind::Shoulder,
                    look.shoulder_layer,
                    look.shoulder_colour,
                    n,
                ),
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
    let wall_code = code_b(KERB_LAYER, Kind::Wall, 0);
    if ledges.contains(&true) {
        // Beside the top of a wall between two roads it is the wall's.
        let first = m.positions.len() as u32;
        for row in [r0, r1] {
            for i in 0..nn {
                let v = recoded(m, row + i, wall_code) as usize;
                let c = look.wall_colour;
                m.colors[v] = [c[0], c[1], c[2], m.colors[v][3]];
                m.normals[v] = d.out[i as usize].to_array();
            }
        }
        for i in 0..nn - 1 {
            let (a, b) = if ledges[i as usize] || ledges[i as usize + 1] {
                (first + i, first + nn + i)
            } else {
                (r0 + i, r1 + i)
            };
            if side > 0.0 {
                ribbon(m, a, b, 2, false);
            } else {
                ribbon(m, b, a, 2, false);
            }
        }
    } else {
        face(m, r0, r1, false);
    }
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
    // Where a wall stands out of the ground it is one of stone or concrete
    // (`road_walls`), with the points beside it, which end its quads.
    let stands = |i: usize| !d.decks[i] && shoulders[i].wall_m() > crate::road_walls::STANDS_M;
    let masonry: Vec<bool> = (0..n)
        .map(|i| (i.saturating_sub(1)..(i + 2).min(n)).any(stands))
        .collect();
    let mark = |i: u32, below: f32| {
        if masonry[i as usize] {
            crate::road_walls::wall(below)
        } else {
            0.0
        }
    };
    let r2w = m.positions.len() as u32;
    for i in 0..nn {
        let sh = shoulders[i as usize];
        let v = recoded(m, r2 + i, wall_code) as usize;
        m.uvs_b[v][1] = mark(i, 0.0);
        m.uvs_b[(r3 + i) as usize][1] = mark(i, sh.outer_y - sh.bottom_y);
    }
    let mut coping = None;
    let verge_from = m.indices.len();
    if ledges.contains(&true) {
        // The top of a wall between two roads is the wall's own.
        let top = m.positions.len() as u32;
        for row in [si_row, r2] {
            for i in 0..nn {
                let v = recoded(m, row + i, wall_code) as usize;
                let c = look.wall_colour;
                m.colors[v] = [c[0], c[1], c[2], m.colors[v][3]];
                m.uvs_b[v][1] = mark(i, 0.0);
            }
        }
        for i in 0..nn - 1 {
            let (a, b) = if ledges[i as usize] && ledges[i as usize + 1] {
                (top + i, top + nn + i)
            } else {
                (si_row + i, r2 + i)
            };
            if side > 0.0 {
                ribbon(m, a, b, 2, false);
            } else {
                ribbon(m, b, a, 2, false);
            }
        }
        coping = Some((top, ledges));
    } else {
        face(m, si_row, r2, false);
    }
    let verge_to = m.indices.len();
    face(m, r2w, r3, true);
    // The verge's texture lies on the ground, not along the edge. (Last:
    // the walls' copies of its rows keep the edge's coordinates.)
    let origin = ground_origin(tops[0]);
    for v in (si_row..si_row + nn).chain(r2..r2 + nn) {
        let v = v as usize;
        m.uvs[v] = ground_uv(m.positions[v], origin);
    }
    lay_steep(m, verge_from..verge_to);
    let ends = [0, n - 1].map(|i| {
        let outer = tops[i] + outs[i] * shoulders[i].width;
        [
            tops[i],
            outer.with_y(shoulders[i].outer_y),
            outer.with_y(shoulders[i].bottom_y),
        ]
    });
    let rows = SideRows {
        top: r0,
        verge: [si_row, r2],
        coping,
        wall: [r2w, r3],
        walk,
    };
    Some((ends, rows))
}

/// The pictures of the verges' layers (gravel, earth; `shoulder_layer`)
/// repeat a whole number of times over this length (m; `materials.toml`):
/// moved by it, they lie as before.
const TEXTURE_REPEAT_M: f32 = 6.0;

/// The verge's texture coordinates (spec 4.6 step 6 *Texture in bends*):
/// its place on the ground, a metre per metre, from `origin`
/// ([`ground_origin`]). In the road's own coordinates – across, and along
/// the carriageway's edge – the outer edge got the inner edge's length:
/// where it runs longer (a verge round a notch or a sharp corner, a
/// junction's island) the gravel was one long streak (2026-12-25). Gravel
/// and earth have no direction, and so every verge runs on into the next
/// one, at junctions, places, dead ends and tiles alike.
fn ground_uv(p: [f32; 3], origin: Vec2) -> [f32; 2] {
    [p[0] - origin.x, p[2] - origin.y]
}

/// Verge triangles steeper than this (the normal's height; 53°) are nearly
/// walls – a verge cut short at another road or an opening, or falling away
/// along the road ([`lay_steep`]).
const STEEP: f32 = 0.6;

/// Lays the texture of the steep ones among the verge triangles `span`
/// (indices of `m`) down their own slope: from above it would be stretched
/// down it ([`ground_uv`]). Each is turned flat round the level line through
/// its highest corner, so it goes on there from the ground above it.
/// (Triangles of a wall's top between two roads are left alone.)
fn lay_steep(m: &mut MeshArrays, span: std::ops::Range<usize>) {
    for at in span.step_by(3) {
        let t: [u32; 3] = std::array::from_fn(|k| m.indices[at + k]);
        let code = m.uvs_b[t[0] as usize][0];
        if decode_b(code).1 != Kind::Shoulder as u8 {
            continue;
        }
        let p = t.map(|i| Vec3::from(m.positions[i as usize]));
        let mut nrm = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        if nrm.y < 0.0 {
            nrm = -nrm;
        }
        if nrm == Vec3::ZERO || nrm.y >= STEEP {
            continue;
        }
        // The way down, level; a metre of drop needs this much more texture.
        let down = Vec2::new(nrm.x, nrm.z).normalize_or_zero();
        let more = (1.0 - nrm.y) / (1.0 - nrm.y * nrm.y).sqrt();
        let top = p[0].y.max(p[1].y).max(p[2].y);
        for (k, q) in p.iter().enumerate() {
            let v = recoded(m, t[k], code);
            let uv = Vec2::from(m.uvs[v as usize]) + down * (top - q.y) * more;
            m.uvs[v as usize] = uv.to_array();
            m.indices[at + k] = v;
        }
    }
}

/// Where the ground coordinates of a verge at `p` count from: near it (far
/// out in a world the coordinates would be too coarse for the fine stones),
/// a whole number of repeats away from every other verge's origin.
fn ground_origin(p: Vec3) -> Vec2 {
    (Vec2::new(p.x, p.z) / TEXTURE_REPEAT_M).round() * TEXTURE_REPEAT_M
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

/// [`stretched`] of a triangle of `m`.
#[cfg(test)]
pub(crate) fn stretch(m: &MeshArrays, t: &[u32; 3]) -> Option<f32> {
    stretched(
        t.map(|i| Vec3::from(m.positions[i as usize])),
        t.map(|i| m.uvs[i as usize]),
    )
}

/// The worst [`stretch`] of `m`'s verges, and their area (m²).
#[cfg(test)]
pub(crate) fn verge_stretch(m: &MeshArrays) -> (f32, f32) {
    let (mut worst, mut area) = (0.0f32, 0.0);
    for t in m.indices.as_chunks::<3>().0 {
        if decode_b(m.uvs_b[t[0] as usize][0]).1 != Kind::Shoulder as u8 {
            continue;
        }
        if let Some(s) = stretch(m, t) {
            let q = t.map(|i| Vec3::from(m.positions[i as usize]));
            worst = worst.max(s);
            area += (q[1] - q[0]).cross(q[2] - q[0]).length() / 2.0;
        }
    }
    (worst, area)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::RoadDress;
    use ocw_world::graph::RoadClass;
    use ocw_world::road_dress::{CentreLine, Crossing, Half};

    /// A bend below Vaduz, two of its points 1.5 cm apart.
    const VADUZ: [[f32; 3]; 13] = [
        [-5.164, 559.751, 12.510],
        [-4.808, 560.008, 9.282],
        [-4.665, 560.113, 7.984],
        [-3.498, 560.408, 4.479],
        [-3.213, 560.481, 3.625],
        [-0.894, 560.812, 0.244],
        [-0.673, 560.845, -0.078],
        [2.508, 561.227, -3.414],
        [2.518, 561.228, -3.425],
        [6.714, 561.594, -4.414],
        [7.382, 561.651, -4.327],
        [11.205, 561.983, -3.825],
        [12.163, 562.082, -3.198],
    ];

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

    /// The cobbled street below Vaduz castle (2026-12-25): two points of
    /// its centre line lie 1.4 cm apart in a bend, their rows 10° and more
    /// apart, so that the road's outer edge ran on by 1 m between them with
    /// 1.4 cm of the texture – a streak of smeared cobbles across the road.
    /// And a hairpin tighter than its road is wide.
    #[test]
    fn no_carriageway_triangle_stretches_its_texture() {
        let hairpin: Vec<[f32; 3]> = std::iter::once([-12.0, 0.0, -3.0])
            .chain((0..=8).map(|k| {
                let a = std::f32::consts::PI * k as f32 / 8.0;
                [3.0 * a.sin(), 0.0, -3.0 * a.cos()]
            }))
            .chain([[-12.0, 0.0, 3.0]])
            .collect();
        for (name, points) in [("vaduz", VADUZ.to_vec()), ("hairpin", hairpin)] {
            let mut s = strip(RoadClass::Secondary, 6.5, 0.0, RoadDress::default());
            s.points = points;
            let m = meshes(&[s.clone()], &|_, _| None).roads;
            let worst = m
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 == Kind::Surface as u8)
                .filter_map(|t| stretch(&m, t))
                .fold(0.0, f32::max);
            println!("{name}: stretched {worst:.2} times at worst");
            assert!(
                worst < 2.5,
                "{name}: the texture is stretched {worst} times"
            );
            // The strip's ends keep the centre line's length: the next
            // strip goes on from them.
            let n = s.points.len();
            let len: f32 = s
                .points
                .windows(2)
                .map(|w| Vec3::from(w[0]).distance(w[1].into()))
                .sum();
            for (v, want) in [(0, 0.0), (1, 0.0), (2 * n - 2, len), (2 * n - 1, len)] {
                let got = m.uvs[v][1] - s.dress.start_m;
                assert!((got - want).abs() < 1e-3, "{name} {v}: {got} vs {want}");
            }
        }
    }

    /// The round corner between two strips: also where the road gets wider
    /// at the corner (a trunk road in Andorra), where its rim lies further
    /// out than the narrower road reaches, and right round a turn back. With
    /// painted lines nothing is laid flat afterwards: there the centre
    /// vertex of each piece alone keeps the far pieces from being sheared,
    /// and every corner keeps its place across the road.
    #[test]
    fn no_round_corner_stretches_its_texture() {
        let lines = MarkCode {
            lanes: [1, 1],
            centre: CentreLine::Dashed,
            edge_lines: true,
            ..Default::default()
        };
        assert!(lines.painted() && !MarkCode::default().painted());
        for (ra, rb, half, turn, code) in [
            (3.75, 3.75, 3.75, 0.8f32, MarkCode::default()),
            (3.75, 3.75, 3.75, 3.1, MarkCode::default()),
            (1.75, 3.75, 3.75, 0.05, MarkCode::default()),
            (2.5, 2.5, 0.9, 0.7, MarkCode::default()),
            (3.75, 3.75, 3.75, 0.8, lines),
            (3.75, 3.75, 3.75, 2.0, lines),
            (3.75, 3.75, 3.75, 3.1, lines),
            // The rim further out than the lines' road is wide: left
            // stretched rather than moving a line.
            (2.5, 2.5, 0.9, 0.7, lines),
        ] {
            let mut m = MeshArrays::default();
            let at = |r: f32, a: f32| Vec3::new(r * a.cos(), 0.0, r * a.sin());
            let look = SurfaceLook {
                far: [1.0; 3],
                half,
                b: [
                    code_b(0, Kind::Surface, code.extra_code()),
                    code.lines_code() as f32,
                ],
            };
            let via = at(1.0, turn / 2.0);
            let rim = [at(ra, 0.0), at(rb, turn)];
            outer_fan(&mut m, Vec3::ZERO, rim, via, look, half, 100.0);
            let worst = (m.indices.as_chunks::<3>().0.iter())
                .filter_map(|t| stretch(&m, t))
                .fold(0.0, f32::max);
            let painted = code.painted();
            println!("{ra} to {rb} m, {turn}, painted {painted}: stretched {worst:.2} times");
            let kept = painted && ra > half;
            assert!(
                kept || (0.9..2.01).contains(&worst),
                "{ra} {rb} {turn} {painted} {worst}"
            );
            if painted {
                assert!(m.uvs.iter().all(|uv| uv[0] == 0.0 || uv[0] == half));
            }
        }
    }

    /// The round end of a path in a steep slope lies on the ground there:
    /// its texture goes up the slope.
    #[test]
    fn a_dead_end_on_a_slope_does_not_stretch_its_texture() {
        let mut s = strip(RoadClass::Path, 1.8, 0.0, RoadDress::default());
        s.surface = RoadSurface::Gravel;
        let st = style();
        for rise in [0.0, 1.0, 4.0f32] {
            let ground = |_: f32, z: f32| Some(rise * (z - 50.0) - 0.1);
            let ctx = RoadContext {
                colours: None,
                ground: &ground,
                deck: &|_| false,
                style: &st,
                dead_ends: &[[100.0, 50.0]],
                clip: None,
                passages: None,
            };
            let m = road_meshes(std::slice::from_ref(&s), &ctx).roads;
            let worst = (m.indices.as_chunks::<3>().0.iter())
                .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 == Kind::Surface as u8)
                .filter_map(|t| stretch(&m, t))
                .fold(0.0, f32::max);
            println!("rising {rise}: stretched {worst:.2} times");
            assert!(worst < 2.01, "{rise}: {worst}");
        }
    }

    /// Where no edge is stretched the texture stays as it was: the centre
    /// line's length at both edges of every row.
    #[test]
    fn a_gentle_bend_keeps_the_centre_lines_length_at_both_edges() {
        let p: Vec<Vec3> = (0..20)
            .map(|k| {
                let a = k as f32 * 0.1;
                Vec3::new(20.0 * a.sin(), 0.0, 20.0 * a.cos())
            })
            .collect();
        let along: Vec<f32> = (0..20).map(|k| 7.0 + 2.0 * k as f32).collect();
        for r in [16.0, 24.0] {
            let edge: Vec<Vec3> = p.iter().map(|q| *q * (r / 20.0)).collect();
            assert_eq!(edge_along(&edge, &along), along);
        }
    }

    /// A verge's texture is stretched nowhere (2026-12-25): outside a
    /// hairpin and a kink its outer edge runs much longer than the
    /// carriageway's; and it runs on without a step into the next strip's
    /// and round a dead end.
    #[test]
    fn no_verge_triangle_stretches_its_texture() {
        let hairpin: Vec<[f32; 3]> = std::iter::once([988.0, 0.0, -3.0])
            .chain((0..=8).map(|k| {
                let a = std::f32::consts::PI * k as f32 / 8.0;
                [1000.0 + 3.0 * a.sin(), 0.0, -3.0 * a.cos()]
            }))
            .chain([[988.0, 0.0, 3.0]])
            .collect();
        let kink = vec![[988.0, 0.0, 3.0], [980.0, 0.0, 3.0], [975.0, 0.0, 12.0]];
        let strips = [hairpin, kink].map(|points| RoadStrip {
            points,
            ..strip(RoadClass::Residential, 5.0, 0.0, RoadDress::default())
        });
        // The ground 1 m below: the verge 1.9 m wide.
        let ground = |_: f32, _: f32| Some(-1.0f32);
        let st = style();
        let m = road_meshes(
            &strips,
            &RoadContext {
                colours: None,
                ground: &ground,
                deck: &|_| false,
                style: &st,
                dead_ends: &[[975.0, 12.0]],
                clip: None,
                passages: None,
            },
        )
        .roads;
        let (worst, area) = verge_stretch(&m);
        println!("stretched {worst:.2} times at worst on {area:.0} m²");
        assert!(area > 50.0, "{area} m² of verge");
        assert!(worst < 2.0, "the texture is stretched {worst} times");
        // Where the strips meet, and at the dead end's row, the verges on
        // both sides show the same spot of the picture.
        let along = Vec2::new(-5.0, 9.0).normalize();
        let at_joint = |p: [f32; 3]| {
            (p[0] - 988.0).abs() < 1e-2 && p[2] > 0.0
                || (Vec2::new(p[0], p[2]) - Vec2::new(975.0, 12.0))
                    .dot(along)
                    .abs()
                    < 1e-2
        };
        let joint: Vec<usize> = (0..m.positions.len())
            .filter(|&i| decode_b(m.uvs_b[i][0]).1 == Kind::Shoulder as u8)
            .filter(|&i| at_joint(m.positions[i]))
            .collect();
        let mut met = 0;
        for (k, &i) in joint.iter().enumerate() {
            assert!(Vec2::from(m.uvs[i]).length() < 60.0, "near its origin");
            for &j in &joint[..k] {
                let (p, q) = (m.positions[i], m.positions[j]);
                if Vec3::from(p).distance(q.into()) < 1e-2 {
                    let d = (Vec2::from(m.uvs[i]) - Vec2::from(m.uvs[j])) / TEXTURE_REPEAT_M;
                    assert!((d - d.round()).length() < 5e-3, "{p:?}: a step of {d}");
                    met += 1;
                }
            }
        }
        // Two edges each side of two rows.
        assert!(met >= 8, "{met} points where two verges meet");
    }

    /// A verge cut short beside a lower road is nearly a wall, and where the
    /// ground falls away along the road it is steep that way: its texture
    /// goes down it a metre per metre.
    #[test]
    fn a_steep_verge_does_not_stretch_its_texture() {
        for (w, y) in [(0.2, -1.5), (0.02, -1.2), (0.6, -0.9), (1.9, -1.0f32)] {
            let mut m = MeshArrays::default();
            // The lip, then the outer edge; at the far end 1 m lower.
            for (x, z, y) in [
                (0.0, 0.0, 0.0),
                (4.0, 0.0, 0.0),
                (4.5, 0.0, -1.0),
                (0.0, w, y),
                (4.0, w, y),
                (4.5, w, y - 1.0),
            ] {
                let p = Vec3::new(x, y, z);
                let uv = ground_uv(p.to_array(), Vec2::ZERO);
                let b = [code_b(2, Kind::Shoulder, 0), 0.0];
                vertex(&mut m, p, Vec3::Y, [1.0; 3], 2.5, uv, b);
            }
            ribbon(&mut m, 0, 3, 3, false);
            let end = m.indices.len();
            lay_steep(&mut m, 0..end);
            let worst = verge_stretch(&m).0;
            assert!((0.99..1.7).contains(&worst), "{w} m wide: {worst}");
        }
    }

    /// Moving a verge's texture by [`TEXTURE_REPEAT_M`] changes nothing.
    #[test]
    fn the_verges_layers_repeat_evenly() {
        let all = ocw_assets::materials::MaterialManifest::shipped().unwrap();
        for s in RoadSurface::ALL {
            let id = ocw_assets::materials::ROAD_IDS[shoulder_layer(s) as usize];
            let size = all.get(id).unwrap().size_m;
            let n = TEXTURE_REPEAT_M / size;
            assert!((n - n.round()).abs() < 1e-4, "{id}: {size} m");
        }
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

    /// The step from the carriageway down to its verge has the verge's
    /// colour, layer and light: it was a thin dark brown line along every
    /// gravel road (2026-12-28).
    #[test]
    fn the_step_down_to_the_verge_is_no_dark_line() {
        let g = |_: f32, _: f32| Some(99.9);
        let dress = RoadDress::of_class(RoadClass::Track, 4.0);
        let mut s = strip(RoadClass::Track, 4.0, 100.0, dress);
        s.surface = RoadSurface::Gravel;
        let m = meshes(&[s], &g).roads;
        let look = |v: usize| {
            let n = m.normals[v].map(|c| (c * 1e4).round());
            (decode_b(m.uvs_b[v][0]).0, m.colors[v], n)
        };
        let top = 100.0 + crate::ROAD_SURFACE_LIFT_M;
        let kind = |v: usize| decode_b(m.uvs_b[v][0]).1;
        let verge = (0..m.positions.len())
            .find(|&v| kind(v) == Kind::Shoulder as u8 && m.positions[v][2] > 50.0)
            .map(look)
            .unwrap();
        let mut steps = 0;
        for t in m.indices.as_chunks::<3>().0 {
            let v = t.map(|i| i as usize);
            let high = v.iter().all(|&v| m.positions[v][1] > top - 0.035);
            if kind(v[0]) == Kind::Wall as u8 && high && m.positions[v[0]][2] > 50.0 {
                assert_eq!(v.map(look), [verge; 3]);
                steps += 1;
            }
        }
        assert_eq!(steps, 20);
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

    /// Where a bend lays the texture anew the mesh still says how far along
    /// the road each triangle lies (`one_surface::settle` and the next tile
    /// count by it); a straight road needs no word.
    #[test]
    fn a_bend_with_its_own_texture_keeps_its_distance_along_the_road() {
        let straight = strip(RoadClass::Service, 3.5, 5.0, RoadDress::default());
        assert!(
            meshes(std::slice::from_ref(&straight), &flat(4.0))
                .passed
                .is_empty()
        );
        let bend = RoadStrip {
            width_m: 6.5,
            points: VADUZ.to_vec(),
            ..straight.clone()
        };
        let along: Vec<f32> = (bend.points.windows(2))
            .scan(bend.dress.start_m, |s, w| {
                let at = *s;
                *s += Vec3::from(w[0]).distance(Vec3::from(w[1]));
                Some(at)
            })
            .collect();
        // Behind another strip's mesh the ranges move with it.
        let mut m = meshes(&[straight], &flat(4.0));
        let before = m.roads.indices.len();
        m.append(meshes(&[bend], &flat(4.0)));
        assert!(!m.passed.is_empty());
        for (span, at) in &m.passed {
            assert!(span.start >= before && span.len() % 3 == 0);
            assert!(along.iter().any(|a| (a - at).abs() < 1e-3), "{at}");
            for &i in &m.roads.indices[span.clone()] {
                assert_eq!(
                    decode_b(m.roads.uvs_b[i as usize][0]).1,
                    Kind::Surface as u8
                );
            }
        }
    }
}
