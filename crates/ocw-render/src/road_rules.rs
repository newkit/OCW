//! The road rules' detectors (spec 4.8.10 part 6, R1 – R10; part 7, I18 –
//! I23; stage W2c (0) "count first"): what both apps draw of the roads,
//! measured against the rules decided on 2026-12-07 from four pictures.
//!
//! Each tile is meshed as the renderer meshes it (`junction_mesh::
//! shape_tile`, the strips by [`crate::road_mesh::road_meshes_owned`], each
//! junction surface by `patch_mesh`) – but with every triangle tagged with
//! **who** drew it ([`Who`]: a road edge's strips, a junction surface, a
//! loose strip, the fans and corners between strips) and **what** it is
//! (carriageway, kerb, sidewalk, crossing overlay). The detectors then probe
//! that tagged surface from above:
//!
//! - **I18 `road.overlap`** (R3, R6): a strip's carriageway sample lying on
//!   another road's drawn carriageway (another edge's strip, or a junction
//!   surface the strip is not an arm of) within [`ON_DY_M`]; the same road
//!   going on at a joint of two strips is not counted. Area (m²).
//! - **I19 `junction.mouth_step`, `road.end_step`** (R1, R2): at each end
//!   of a strip the drawn height just past its end row (the junction
//!   surface or road it meets, within [`STEP_REACH_M`]) against its own
//!   surface carried on along its grade, the probes [`STEP_PROBE_M`] on
//!   each side of the row; above [`STEP_MIN_M`] a step (m).
//! - **I20 `kerb.on_road`, `sidewalk.on_road`, `island.open`** (R7): kerb
//!   and sidewalk triangles over another piece's carriageway (m²); the edge
//!   of every island (a junction surface's hole) without a kerb along it
//!   (m of open edge). **`kerb.end`** (W2c (3)): a kerb that ends in the
//!   open – standing at full height where the road surface beside it goes
//!   on (a mouth whose joining road has no kerb, a place's kerb against a
//!   strip's), not lowered to the road and not the same road going on at
//!   a joint ([`kerb_ends`]; value: the kerb's height there, m).
//! - **I21 `surface.outline.spike`, `.notch`** (R8): a junction surface's
//!   outline corner (off its mouth lines) turning more than [`SPIKE_DEG`];
//!   an outline between two arms' mouths shorter than [`NOTCH_M`].
//! - **I22 `marking.on_foreign_road`, `crossing.cut`** (R5, R9): a strip's
//!   painted lines (centre and edge lines) lying on another road's surface
//!   (m); a crossing whose painted area is not on its own strip's surface
//!   or is covered by another piece (more than [`CUT_SHARE`]; m²). Since
//!   W2c (4) the places' lines and zebras too: a member's line on another
//!   road or inside a member's carriageway it gives way to, a zebra on a
//!   place cut off where the place's surface ends (at a mouth row, past
//!   the outline). **`crossing.twin`** (W2c (4)): two zebras painted
//!   within [`TWIN_ZEBRA_M`] of each other on touching carriageways (the
//!   members of one place) whose roads run within [`TWIN_ZEBRA_DEG`] – one
//!   footway's crossing painted twice (value: their distance, m).
//! - **I23 `occupancy.barrier_on_road`, `.barrier_on_sidewalk`** (R10): a
//!   fence, wall, hedge or guard rail (section `OBST`) over a drawn
//!   carriageway or sidewalk (m).
//! - **I24 `road.sliver`** (R11, W2c (2); [`sliver`]): ground narrower
//!   than 1 m between drawn road surfaces at one height (m²).
//! - **I16 / I14 across a UTM-zone border `road.holes.zone_border`** (R4):
//!   a road that ends in one package and goes on in its neighbour of the
//!   other zone ([`zone_border`]): the gap between the two drawn ends (m),
//!   or the step where they meet.
//!
//! Report only in W2c (0): `world-builder road-rules` and `quality` list
//! them as pending safety classes; step (7) makes them gates.

use std::collections::{BTreeSet, HashMap};

use bevy::math::{Vec2, Vec3, Vec3Swizzles};
#[cfg(not(target_arch = "wasm32"))]
use ocw_world::junction::ledge::Stretch;
use ocw_world::obstacles::ObstacleKind;
use ocw_world::package::{RoadStrip, TileKey};
use ocw_world::road_dress::CentreLine;
use ocw_world::{RoadSurface, WorldPackage};

use crate::junction_mesh::{Owner, PackageJunctions};
use crate::package::MeshArrays;
use crate::place_mesh::{LineSample, PlaceCrossing, TWIN_ZEBRA_DEG, TWIN_ZEBRA_M};
use crate::road_holes::tri_at;
use crate::road_mesh::{Kind, NO_STRIP, RoadContext, Rows, decode_b};

#[cfg(not(target_arch = "wasm32"))]
pub mod clear;
#[cfg(not(target_arch = "wasm32"))]
pub mod drawn;
pub mod sliver;
pub use sliver::{SLIVER_M, slivers};

/// Samples this far apart (m).
pub const STEP_M: f32 = 0.25;
/// Samples keep this far inside a carriageway's edges (m).
pub const EDGE_MARGIN_M: f32 = 0.2;
/// A piece lies on another's surface within this height (m).
pub const ON_DY_M: f32 = 1.0;
/// A step at a strip's end above this is a finding (m; I19: 2 cm).
pub const STEP_MIN_M: f32 = 0.02;
/// I19's probes straddle the joining line this far on each side (m): the
/// strip's own surface carried on across it against the surface it meets
/// – a jump in height there, not a change of grade (W2c (1): with 0.1 m a
/// sharp change of grade at the line, as on the inside of a bend just
/// past a mouth, read as a step of 2 – 5 cm).
pub const STEP_PROBE_M: f32 = 0.02;
/// The surface a strip's end meets lies within this height of it (m;
/// farther: a road passing over or under).
pub const STEP_REACH_M: f32 = 3.0;
/// Overlaps, kerbs and sidewalks on a road, cut crossings: places up to
/// this area are not counted (m²; four samples).
pub const AREA_MIN_M2: f32 = 0.25;
/// Lines (markings, barriers, open island edges): places up to this length
/// are not counted (m).
pub const LENGTH_MIN_M: f32 = 1.0;
/// Samples nearer than this make one place (m).
pub const SPOT_M: f32 = 3.0;
/// An outline corner off the mouth lines turning more than this is a spike
/// (°; R8: the kerb corners are rounded, J5 – J9's radii).
pub const SPIKE_DEG: f32 = 60.0;
/// The outline between two arms' mouths shorter than this is a notch (m).
pub const NOTCH_M: f32 = 1.0;
/// A crossing with more than this share of its painted area off its own
/// surface or covered is cut.
pub const CUT_SHARE: f32 = 0.1;
/// A barrier stands on a drawn piece within this height of its foot (m).
pub const BARRIER_DY_M: f32 = 1.5;
/// How far past a road's end in one zone the other zone's road is looked
/// for (m).
pub const ZONE_REACH_M: f32 = 30.0;
/// Two roads meeting at a zone border: their end rows' corners at most
/// this far apart (m; W2c (6): one shared seam line, not two rows at an
/// angle with a wedge of ground between them).
pub const ZONE_ROW_TOL_M: f32 = 0.05;
/// The strip of the other zone that ends this close to a road's end is
/// the one it meets there (m; the builder draws a cut road 0.5 m past its
/// cut).
pub const ZONE_END_REACH_M: f32 = 1.5;
/// A kerb ending at this height or more is not lowered (m; a dropped kerb
/// comes down to the road, `road_dress::LOWERED_KERB_M` = 4 cm, W2c (3)).
pub const KERB_END_MIN_M: f32 = 0.05;
/// Kerb columns (a kerb face's bottom-to-top edge) nearer than this are
/// one: the kerbs of two pieces meeting there (m).
const KERB_JOIN_M: f32 = 0.1;
/// A kerb lower than this is none (m; a side without a sidewalk draws its
/// kerb flat).
const KERB_NONE_M: f32 = 0.01;
/// Strip ends nearer than this are joined (m).
const JOINT_M: f32 = 0.05;
/// Grid cell of the index (m).
const CELL_M: f32 = 2.0;

/// Who drew a triangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Who {
    /// The strips of a road graph edge.
    Edge(u32),
    /// The junction surface of a vertex (a cluster's first member).
    Patch(u32),
    /// A strip matched to no edge: (tile x, tile z, strip).
    Loose(i32, i32, u32),
    /// The fans and sidewalk corners between strips.
    Joint,
    /// A stored place's surface and outline dress (spec 4.8.10 W2c (2b-4)),
    /// by its index in the package's places.
    Place(u32),
    /// A bridge's structure (deck, railings, …), by the graph edge it
    /// carries (its index).
    Bridge(u32),
}

impl Who {
    /// The graph edge, if it is one.
    pub fn edge(self) -> Option<usize> {
        match self {
            Who::Edge(e) => Some(e as usize),
            _ => None,
        }
    }

    fn is_road(self) -> bool {
        matches!(self, Who::Edge(_) | Who::Loose(..))
    }
}

/// One drawn triangle with who drew it and what it is.
#[derive(Debug, Clone, Copy)]
pub struct Tri {
    pub v: [Vec3; 3],
    pub who: Who,
    /// [`Kind`] as `u8`.
    pub kind: u8,
}

/// The drawn road triangles of a tile, by grid cell, with their owners.
#[derive(Default)]
pub struct Tagged {
    tris: Vec<Tri>,
    cells: HashMap<(i32, i32), Vec<u32>>,
    /// The arm edges of each junction surface drawn here.
    pub arms: HashMap<u32, Vec<usize>>,
    /// The member edges of each place drawn here.
    pub places: HashMap<u32, Vec<usize>>,
    /// The zebras painted here (strips' and places'; W2c (4)).
    pub zebras: Vec<DrawnZebra>,
}

/// A zebra as painted (a strip's or a place's), for `crossing.twin`.
#[derive(Debug, Clone)]
pub struct DrawnZebra {
    pub who: Who,
    pub at: Vec3,
    /// The road's direction there (unit, x / z).
    pub dir: Vec2,
    /// The edges it is painted across …
    pub edges: Vec<usize>,
    /// … and the places they are members of.
    pub places: Vec<u32>,
}

fn cell(v: f32) -> i32 {
    (v / CELL_M).floor() as i32
}

impl Tagged {
    pub fn len(&self) -> usize {
        self.tris.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tris.is_empty()
    }

    /// Adds one triangle.
    pub fn push(&mut self, t: Tri) {
        let v = t.v;
        let i = self.tris.len() as u32;
        self.tris.push(t);
        let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
        for cx in cell(lo.x)..=cell(hi.x) {
            for cz in cell(lo.z)..=cell(hi.z) {
                self.cells.entry((cx, cz)).or_default().push(i);
            }
        }
    }

    /// Adds every triangle of `m`, the `i`-th drawn by `who(i)`.
    pub fn add(&mut self, m: &MeshArrays, who: impl Fn(usize) -> Who) {
        for (ti, t) in m.indices.as_chunks::<3>().0.iter().enumerate() {
            let v = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
            let kind = m
                .uvs_b
                .get(t[0] as usize)
                .map_or(Kind::Surface as u8, |b| decode_b(b[0]).1);
            let i = self.tris.len() as u32;
            self.tris.push(Tri {
                v,
                who: who(ti),
                kind,
            });
            let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
            for cx in cell(lo.x)..=cell(hi.x) {
                for cz in cell(lo.z)..=cell(hi.z) {
                    self.cells.entry((cx, cz)).or_default().push(i);
                }
            }
        }
    }

    /// Every up-facing (drawn) triangle over `p`: `f(triangle, its height
    /// there)`.
    pub fn each_at(&self, p: Vec2, mut f: impl FnMut(&Tri, f32)) {
        let Some(c) = self.cells.get(&(cell(p.x), cell(p.y))) else {
            return;
        };
        for &i in c {
            let t = &self.tris[i as usize];
            if let Some((h, true)) = tri_at(&t.v, p) {
                f(t, h);
            }
        }
    }

    /// Every triangle whose grid cells meet the box `lo` – `hi`, once.
    pub fn tris_in(&self, lo: Vec2, hi: Vec2, mut f: impl FnMut(&Tri)) {
        let mut ids: Vec<u32> = Vec::new();
        for cx in cell(lo.x)..=cell(hi.x) {
            for cz in cell(lo.y)..=cell(hi.y) {
                if let Some(c) = self.cells.get(&(cx, cz)) {
                    ids.extend_from_slice(c);
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        for i in ids {
            f(&self.tris[i as usize]);
        }
    }

    /// The triangles of kind `kind`.
    pub fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Tri> {
        self.tris.iter().filter(move |t| t.kind == kind as u8)
    }
}

/// A tile and its neighbours, probed as one.
pub struct Near<'a>(pub Vec<&'a Tagged>);

impl Near<'_> {
    pub fn each_at(&self, p: Vec2, mut f: impl FnMut(&Tri, f32)) {
        for t in &self.0 {
            t.each_at(p, &mut f);
        }
    }

    /// [`Tagged::tris_in`] over every tile.
    pub fn tris_in(&self, lo: Vec2, hi: Vec2, mut f: impl FnMut(&Tri)) {
        for t in &self.0 {
            t.tris_in(lo, hi, &mut f);
        }
    }

    /// Whether `v` is an arm edge of junction surface `p`.
    pub fn is_arm(&self, p: u32, e: Option<usize>) -> bool {
        let Some(e) = e else { return false };
        self.0
            .iter()
            .any(|t| t.arms.get(&p).is_some_and(|a| a.contains(&e)))
    }

    /// Whether `e` is a member edge of place `p`.
    pub fn is_member(&self, p: u32, e: Option<usize>) -> bool {
        let Some(e) = e else { return false };
        self.0
            .iter()
            .any(|t| t.places.get(&p).is_some_and(|a| a.contains(&e)))
    }

    /// The drawn carriageway height of `who` at `p` nearest to `y` within
    /// `tol`.
    pub fn height_of(&self, who: Who, p: Vec2, y: f32, tol: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        self.each_at(p, |t, h| {
            if t.who == who
                && t.kind == Kind::Surface as u8
                && (h - y).abs() <= tol
                && best.is_none_or(|b| (h - y).abs() < (b - y).abs())
            {
                best = Some(h);
            }
        });
        best
    }
}

/// A strip as drawn (shaped for its junctions).
#[derive(Debug, Clone)]
pub struct DrawnStrip {
    pub who: Who,
    pub strip: RoadStrip,
    /// Its carriageway edges per point [left, right], where shaped.
    pub rows: Option<Vec<[[f32; 3]; 2]>>,
}

/// A junction surface's (or a place's) outline as drawn.
#[derive(Debug, Clone)]
pub struct Outline {
    /// Its surface: a junction surface ([`Who::Patch`]) or a place.
    pub who: Who,
    pub vertex: u32,
    /// (x, z) and the arm whose mouth line it lies on.
    pub points: Vec<([f64; 2], Option<usize>)>,
    /// The islands (holes), (x, z) loops.
    pub holes: Vec<Vec<[f64; 2]>>,
    /// The surface's height at its centre (m).
    pub y: f64,
}

/// A tile's roads as drawn, tagged.
#[derive(Default)]
pub struct TileRoads {
    pub strips: Vec<DrawnStrip>,
    /// The junction surfaces this tile draws.
    pub outlines: Vec<Outline>,
    pub index: Tagged,
    /// The places' painted lines, sampled (W2c (4)) …
    pub place_lines: Vec<(Who, LineSample)>,
    /// … and the crossings painted on places.
    pub place_crossings: Vec<PlaceCrossing>,
}

impl TileRoads {
    /// The heights of the drawn carriageway (strips, junction surfaces,
    /// places) over (x, z), without the road lift; for tests and tools
    /// outside Bevy.
    pub fn carriageway_heights(&self, x: f32, z: f32) -> Vec<f32> {
        let mut out = Vec::new();
        self.index.each_at(Vec2::new(x, z), |t, h| {
            if t.kind == Kind::Surface as u8 {
                out.push(h - crate::ROAD_SURFACE_LIFT_M);
            }
        });
        out
    }
}

/// Meshes tile `key` of `pkg` as the renderer does, tagged
/// ([`TileRoads`]).
pub fn tile_roads(pkg: &WorldPackage, pj: Option<&PackageJunctions>, key: TileKey) -> TileRoads {
    let mut out = TileRoads::default();
    let Some(tile) = pkg.tiles.get(&key) else {
        return out;
    };
    let style = crate::road_style::style_for(pkg.time_zone.as_deref());
    let ground = |x: f32, z: f32| {
        pkg.surface_height(f64::from(x), f64::from(z))
            .map(|h| h as f32)
    };
    let near = crate::bridges::bridges_near(pkg, key);
    let deck = |p: [f32; 3]| crate::bridges::on_deck(&near, p);
    let passages = pj.and_then(|pj| crate::passages::TilePassages::of_tile(pkg, pj, key));
    let ctx = RoadContext {
        colours: None,
        ground: &ground,
        deck: &deck,
        style,
        dead_ends: &[],
        clip: None,
        passages: passages.as_ref(),
    };
    let loose = |i: usize| Who::Loose(key.x, key.z, i as u32);
    match (pj, pkg.graph.as_ref()) {
        (Some(pj), Some(g)) => {
            let t = crate::junction_mesh::shape_tile(
                g,
                pj,
                key,
                f64::from(pkg.tile_size_m),
                &tile.roads,
                style,
            );
            out = shaped_roads(g, pj, t, &ctx, key);
        }
        _ => {
            let (m, own) = crate::road_mesh::road_meshes_owned(&tile.roads, &[], &[], &ctx);
            for (k, mesh) in [&m.roads, &m.overlays].into_iter().enumerate() {
                let o = &own[k];
                out.index.add(mesh, |ti| match o.get(ti).copied() {
                    Some(NO_STRIP) | None => Who::Joint,
                    Some(s) => loose(s as usize),
                });
            }
            out.strips = tile
                .roads
                .iter()
                .enumerate()
                .map(|(i, s)| DrawnStrip {
                    who: loose(i),
                    strip: s.clone(),
                    rows: None,
                })
                .collect();
            let zs = strip_zebras(&out.strips, |_| Default::default());
            out.index.zebras.extend(zs);
        }
    }
    out
}

/// A shaped tile's roads as drawn, tagged ([`tile_roads`] after
/// `shape_tile`; also for tests on fixtures).
pub fn shaped_roads(
    g: &ocw_world::graph::RoadGraph,
    pj: &PackageJunctions,
    t: crate::junction_mesh::ShapedTile<'_>,
    ctx: &RoadContext<'_>,
    key: TileKey,
) -> TileRoads {
    let mut out = TileRoads::default();
    let loose = |i: usize| Who::Loose(key.x, key.z, i as u32);
    let rows: Vec<Option<&Rows>> = t.rows.iter().map(|r| r.as_deref()).collect();
    let bands: Vec<Option<&[[f32; 2]]>> = t.bands.iter().map(|b| b.as_deref()).collect();
    // Cut back at each other as drawn (spec 4.8.3).
    let (ways, first_patch, first_place) = crate::junction_mesh::tile_carriageways(&t, &rows);
    let with = |own: u32| RoadContext {
        clip: Some(crate::road_mesh::Clip { ways: &ways, own }),
        ..*ctx
    };
    let (m, own) = crate::road_mesh::road_meshes_owned(&t.strips, &rows, &bands, &with(u32::MAX));
    let who: Vec<Who> = t
        .owners
        .iter()
        .enumerate()
        .map(|(i, o)| match *o {
            Owner::Edge(e) => Who::Edge(e as u32),
            Owner::Patch(v) => Who::Patch(v),
            Owner::Strip(_) => loose(i),
        })
        .collect();
    for (k, mesh) in [&m.roads, &m.overlays].into_iter().enumerate() {
        let o = &own[k];
        out.index.add(mesh, |ti| match o.get(ti).copied() {
            Some(NO_STRIP) | None => Who::Joint,
            Some(s) => who.get(s as usize).copied().unwrap_or(Who::Joint),
        });
    }
    for (k, (p, looks)) in t.patches.iter().enumerate() {
        let mut pm = MeshArrays::default();
        crate::junction_mesh::patch_mesh(&mut pm, p, looks, &with(first_patch + k as u32));
        out.index.add(&pm, |_| Who::Patch(p.vertex));
        out.index
            .arms
            .insert(p.vertex, p.arms.iter().map(|a| a.edge).collect());
        out.outlines.push(Outline {
            who: Who::Patch(p.vertex),
            vertex: p.vertex,
            points: p
                .outline
                .iter()
                .map(|o| ([o.p[0], o.p[2]], o.mouth))
                .collect(),
            holes: p.holes.clone(),
            y: p.centre[1],
        });
    }
    // The places drawn here (W2c (2b-4)): their surface and the
    // dress along their outline; their rings as outlines (I21)
    // and their kerbed islands (I20).
    for (k, d) in t.places.iter().enumerate() {
        let who = Who::Place(d.index as u32);
        let mut pm = MeshArrays::default();
        crate::place_mesh::place_mesh(&mut pm, g, d, ctx);
        crate::place_mesh::place_outline(&mut pm, g, d, &with(first_place + k as u32));
        out.index.add(&pm, |_| who);
        out.index.places.insert(
            d.index as u32,
            d.rec.members.iter().map(|m| m.edge as usize).collect(),
        );
        let y_at = |q: [f64; 2]| d.surface.height_at(q);
        let mean_y = |pts: &[[f64; 2]]| {
            let hs: Vec<f64> = pts.iter().filter_map(|&q| y_at(q)).collect();
            if hs.is_empty() {
                d.rec.heights.first().map_or(0.0, |&h| f64::from(h))
            } else {
                hs.iter().sum::<f64>() / hs.len() as f64
            }
        };
        for ring in &d.rec.outer {
            let n = ring.pts.len();
            let mouth = |k: usize| match ring.tags.get(k) {
                Some(ocw_world::junction::place::PieceTag::Mouth(m)) => Some(*m as usize),
                _ => None,
            };
            let points: Vec<([f64; 2], Option<usize>)> = (0..n)
                .map(|k| {
                    let q = d.rec.at(ring.pts[k]);
                    (q, mouth(k).or_else(|| mouth((k + n - 1) % n)))
                })
                .collect();
            let pts: Vec<[f64; 2]> = points.iter().map(|x| x.0).collect();
            out.outlines.push(Outline {
                who,
                vertex: d.index as u32,
                y: mean_y(&pts),
                points,
                holes: Vec::new(),
            });
        }
        for hole in &d.rec.holes {
            let pts: Vec<[f64; 2]> = hole.pts.iter().map(|&q| d.rec.at(q)).collect();
            out.outlines.push(Outline {
                who,
                vertex: d.index as u32,
                y: mean_y(&pts),
                points: Vec::new(),
                holes: vec![pts],
            });
        }
        out.place_lines.extend(
            crate::place_mesh::place_line_samples(g, d)
                .into_iter()
                .map(|l| (who, l)),
        );
    }
    // The openings of the ways passing under (spec 4.8.6).
    if let Some(p) = ctx.passages {
        let mut pm = MeshArrays::default();
        crate::passages::opening_mesh(&mut pm, p, &ways, ctx);
        out.index.add(&pm, |_| Who::Joint);
    }
    for c in &t.crossings {
        if c.kind != ocw_world::road_dress::CrossingKind::Zebra {
            continue;
        }
        // Where it crosses its road's centre line (a single zebra's middle
        // moves towards a flared side), a twin's middle.
        let at = match g.edges.get(c.edge) {
            Some(e) if c.merged == 1 && e.points.len() > 1 => {
                let cum = ocw_world::junction::cumulative_lengths(&e.points);
                ocw_world::junction::frame_at(&e.points, &cum, c.s).0
            }
            _ => [c.at[0], c.at[1]],
        };
        let y = c.surface.height_at(at).unwrap_or(0.0) as f32;
        out.index.zebras.push(DrawnZebra {
            who: Who::Place(c.place as u32),
            at: Vec3::new(at[0] as f32, y, at[1] as f32),
            dir: Vec2::new(c.dir[0] as f32, c.dir[1] as f32),
            edges: c.edges(),
            places: vec![c.place as u32],
        });
    }
    out.place_crossings = t.crossings.clone();
    out.strips = t
        .strips
        .into_iter()
        .zip(t.rows)
        .zip(who)
        .map(|((strip, rows), who)| DrawnStrip { who, strip, rows })
        .collect();
    let places_of = |e: usize| -> Vec<u32> {
        let mut v: Vec<u32> = pj
            .set
            .place_runs(g, e)
            .iter()
            .map(|r| r.place as u32)
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let zs = strip_zebras(&out.strips, |w| {
        w.edge()
            .map(|e| (vec![e], places_of(e)))
            .unwrap_or_default()
    });
    out.index.zebras.extend(zs);
    out
}

/// The zebras the strips paint (on asphalt), with the edges and places
/// `of` gives their owner.
fn strip_zebras(
    strips: &[DrawnStrip],
    of: impl Fn(Who) -> (Vec<usize>, Vec<u32>),
) -> Vec<DrawnZebra> {
    let mut out = Vec::new();
    for s in strips {
        let p = &s.strip.points;
        if p.len() < 2
            || !matches!(
                s.strip.surface,
                RoadSurface::Asphalt | RoadSurface::WornAsphalt
            )
        {
            continue;
        }
        let mut cum = vec![0.0f32; p.len()];
        for i in 1..p.len() {
            cum[i] = cum[i - 1] + Vec3::from(p[i]).xz().distance(Vec3::from(p[i - 1]).xz());
        }
        for cr in &s.strip.dress.crossings {
            if cr.kind != ocw_world::road_dress::CrossingKind::Zebra {
                continue;
            }
            let i = cum
                .partition_point(|&x| x <= cr.along_m)
                .clamp(1, p.len() - 1);
            let dir = (Vec3::from(p[i]).xz() - Vec3::from(p[i - 1]).xz()).normalize_or_zero();
            let (edges, places) = of(s.who);
            out.push(DrawnZebra {
                who: s.who,
                at: Vec3::from(cr_point(s, &cum, cr.along_m)),
                dir,
                edges,
                places,
            });
        }
    }
    out
}

/// One place where a rule is broken.
#[derive(Debug, Clone)]
pub struct RuleFinding {
    /// The lint key (`road.overlap`, …).
    pub key: &'static str,
    /// Package metres (x, height, z) of its first sample.
    pub at: [f64; 3],
    /// How bad, in the class's unit (m², m, °).
    pub value: f32,
    /// Samples in the place.
    pub samples: usize,
    pub tile: TileKey,
    pub who: Who,
    /// The other piece (the road it lies on, the surface it meets).
    pub other: Option<Who>,
    pub note: String,
}

/// Every key the detectors report, in the order of part 7.
pub const KEYS: [&str; 16] = [
    "road.overlap",
    "junction.mouth_step",
    "road.end_step",
    "kerb.on_road",
    "sidewalk.on_road",
    "island.open",
    "kerb.end",
    "surface.outline.spike",
    "surface.outline.notch",
    "marking.on_foreign_road",
    "crossing.cut",
    "crossing.twin",
    "occupancy.barrier_on_road",
    "occupancy.barrier_on_sidewalk",
    "road.holes.zone_border",
    "road.sliver",
];

/// The kerb classes of I20 (R7, W2c (3)): not measured nor reported while
/// kerbs are off (`road_dress::KERBS_ENABLED`, decision 2026-12-17; they
/// come back with spec 4.8.10 W2d).
pub const KERB_KEYS: [&str; 3] = ["kerb.on_road", "island.open", "kerb.end"];

/// The sidewalk classes of I20: not measured nor reported while sidewalks
/// are off (`road_dress::SIDEWALKS_ENABLED`, decision 2026-12-17; they come
/// back with spec 4.8.10 W2d). `occupancy.barrier_on_sidewalk` stays: it
/// also guards the bands of the paths beside a road (J7), rideable ways.
pub const SIDEWALK_KEYS: [&str; 1] = ["sidewalk.on_road"];

/// The keys the detectors report: [`KEYS`] without [`KERB_KEYS`] while
/// kerbs are off and without [`SIDEWALK_KEYS`] while sidewalks are off.
pub fn reported_keys() -> impl Iterator<Item = &'static str> {
    KEYS.into_iter()
        .filter(|k| ocw_world::road_dress::KERBS_ENABLED || !KERB_KEYS.contains(k))
        .filter(|k| ocw_world::road_dress::SIDEWALKS_ENABLED || !SIDEWALK_KEYS.contains(k))
}

/// One sample of a detector: where, who, the other piece.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Hit {
    at: Vec3,
    who: Who,
    other: Option<Who>,
}

/// Hits near each other as places: (first hit, count), the largest first.
fn group(hits: &[Hit]) -> Vec<(Hit, usize)> {
    // Chained: a hit joins every place with a hit of the same piece within
    // SPOT_M (a long overlap or a barrier is one place).
    let mut parent: Vec<usize> = (0..hits.len()).collect();
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut grid: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    let g = |v: f32| (v / SPOT_M).floor() as i32;
    for (i, h) in hits.iter().enumerate() {
        let (cx, cz) = (g(h.at.x), g(h.at.z));
        for dx in -1..=1 {
            for dz in -1..=1 {
                for &j in grid.get(&(cx + dx, cz + dz)).into_iter().flatten() {
                    if hits[j].who == h.who && hits[j].at.xz().distance(h.at.xz()) < SPOT_M {
                        let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                        if a != b {
                            parent[a.max(b)] = a.min(b);
                        }
                    }
                }
            }
        }
        grid.entry((cx, cz)).or_default().push(i);
    }
    let mut by_root: HashMap<usize, usize> = HashMap::new();
    let mut out: Vec<(Hit, usize)> = Vec::new();
    for i in 0..hits.len() {
        let r = root(&mut parent, i);
        match by_root.get(&r) {
            Some(&k) => out[k].1 += 1,
            None => {
                by_root.insert(r, out.len());
                out.push((hits[r], 1));
            }
        }
    }
    out.sort_by_key(|o| std::cmp::Reverse(o.1));
    out
}

/// The 2-strip joints of a neighbourhood (the same road going on from one
/// strip to the next): per pair of pieces their joint points.
#[derive(Default)]
pub struct Joints(HashMap<(Who, Who), Vec<Vec2>>);

impl Joints {
    pub fn new<'a>(strips: impl Iterator<Item = &'a DrawnStrip>) -> Self {
        let mut ends: HashMap<(i64, i64), Vec<(Who, Vec2)>> = HashMap::new();
        let q = |v: f32| (v / JOINT_M).round() as i64;
        for s in strips {
            let p = &s.strip.points;
            if p.len() < 2 {
                continue;
            }
            for e in [p[0], p[p.len() - 1]] {
                let v = Vec2::new(e[0], e[2]);
                ends.entry((q(v.x), q(v.y))).or_default().push((s.who, v));
            }
        }
        let mut out: HashMap<(Who, Who), Vec<Vec2>> = HashMap::new();
        for v in ends.values() {
            let whos: BTreeSet<Who> = v.iter().map(|e| e.0).collect();
            if v.len() == 2 && whos.len() == 2 {
                let (a, b) = (v[0].0.min(v[1].0), v[0].0.max(v[1].0));
                out.entry((a, b)).or_default().push(v[0].1);
            }
        }
        Self(out)
    }

    /// Whether `a` and `b` are the same road going on at a joint within
    /// `r` of `p`.
    pub fn going_on(&self, a: Who, b: Who, p: Vec2, r: f32) -> bool {
        self.0
            .get(&(a.min(b), a.max(b)))
            .is_some_and(|js| js.iter().any(|j| j.distance(p) <= r))
    }
}

/// The carriageway point of `s` at segment `i`, fraction `t`, `u` m right
/// of its centre (on its rows where shaped), with the centre's height.
fn strip_point(s: &DrawnStrip, i: usize, t: f32, u: f32) -> (Vec2, f32) {
    let p = &s.strip.points;
    let (a, b) = (Vec3::from(p[i]), Vec3::from(p[i + 1]));
    let c = a.lerp(b, t);
    let half = s.strip.width_m / 2.0;
    if let Some(r) = s.rows.as_ref().filter(|r| r.len() == p.len()) {
        let l = Vec3::from(r[i][0]).lerp(Vec3::from(r[i + 1][0]), t);
        let rr = Vec3::from(r[i][1]).lerp(Vec3::from(r[i + 1][1]), t);
        let w = ((u + half) / (2.0 * half)).clamp(0.0, 1.0);
        let q = l.lerp(rr, w);
        return (q.xz(), q.y);
    }
    let d = (b - a).xz().normalize_or_zero();
    let right = Vec2::new(-d.y, d.x);
    (c.xz() + right * u, c.y)
}

/// Samples on `s`'s carriageway every [`STEP_M`] along and across, inside
/// its edges and ends: `f(point with the strip's drawn height, along from
/// the strip's start, across)`.
fn carriageway_samples(s: &DrawnStrip, mut f: impl FnMut(Vec3, f32, f32)) {
    let p = &s.strip.points;
    if p.len() < 2 {
        return;
    }
    let half = s.strip.width_m / 2.0 - EDGE_MARGIN_M;
    if half <= 0.0 {
        return;
    }
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let across = (2.0 * half / STEP_M).ceil().max(1.0) as i32;
    let mut along0 = 0.0;
    for i in 0..p.len() - 1 {
        let len = Vec3::from(p[i]).xz().distance(Vec3::from(p[i + 1]).xz());
        if len < 1e-4 {
            continue;
        }
        let steps = (len / STEP_M).ceil().max(1.0) as i32;
        let t0 = if i == 0 { 0.05 / len } else { 0.0 };
        let t1 = if i == p.len() - 2 {
            1.0 - 0.05 / len
        } else {
            1.0
        };
        for k in 0..=steps {
            let t = t0 + (t1 - t0) * k as f32 / steps as f32;
            for j in 0..=across {
                let u = -half + 2.0 * half * j as f32 / across as f32;
                let (q, y) = strip_point(s, i, t, u);
                f(Vec3::new(q.x, y + lift, q.y), along0 + t * len, u);
            }
        }
        along0 += len;
    }
}

/// The detectors' context: the tile's own roads, its neighbourhood, which
/// points belong to the tile.
pub struct Ctx<'a> {
    pub own: &'a TileRoads,
    pub near: Near<'a>,
    pub joints: &'a Joints,
    pub keep: &'a dyn Fn(Vec3) -> bool,
    pub key: TileKey,
}

impl Ctx<'_> {
    fn finding(
        &self,
        key: &'static str,
        h: Hit,
        n: usize,
        value: f32,
        note: String,
    ) -> RuleFinding {
        RuleFinding {
            key,
            at: [f64::from(h.at.x), f64::from(h.at.y), f64::from(h.at.z)],
            value,
            samples: n,
            tile: self.key,
            who: h.who,
            other: h.other,
            note,
        }
    }

    /// Whether a sample of `me` at `p` may count against piece `other`:
    /// another road, or a junction surface `me` is not an arm of; not the
    /// same road going on at a joint.
    fn foreign(&self, me: Who, other: Who, p: Vec2, reach: f32) -> bool {
        if other == me || other == Who::Joint {
            return false;
        }
        match (me, other) {
            (_, Who::Patch(v)) => !self.near.is_arm(v, me.edge()),
            (_, Who::Place(i)) => !self.near.is_member(i, me.edge()),
            (Who::Place(i), _) => !self.near.is_member(i, other.edge()),
            _ => !self.joints.going_on(me, other, p, reach),
        }
    }
}

/// I18: strips lying on other roads' surfaces.
pub fn overlaps(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    let mut hits = Vec::new();
    for s in &c.own.strips {
        let me = s.who;
        let reach = s.strip.width_m * 2.0;
        carriageway_samples(s, |q, _, _| {
            if !(c.keep)(q) {
                return;
            }
            let mut other = None;
            c.near.each_at(q.xz(), |t, h| {
                if other.is_some()
                    || t.kind != Kind::Surface as u8
                    || (h - q.y).abs() > ON_DY_M
                    // Each overlap between two strips once (from the
                    // lower `Who`); a junction surface has no samples.
                    || (t.who.is_road() && t.who < me)
                {
                    return;
                }
                if c.foreign(me, t.who, q.xz(), reach) {
                    other = Some(t.who);
                }
            });
            if other.is_some() {
                hits.push(Hit {
                    at: q,
                    who: me,
                    other,
                });
            }
        });
    }
    for (h, n) in group(&hits) {
        let area = n as f32 * STEP_M * STEP_M;
        if area > AREA_MIN_M2 {
            out.push(c.finding(
                "road.overlap",
                h,
                n,
                area,
                format!("{:?} on {:?}", h.who, h.other.unwrap_or(Who::Joint)),
            ));
        }
    }
}

/// I19: steps where a strip's end meets another surface.
pub fn end_steps(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    let lift = crate::ROAD_SURFACE_LIFT_M;
    for s in &c.own.strips {
        let p = &s.strip.points;
        let n = p.len();
        if n < 2 {
            continue;
        }
        let half = s.strip.width_m / 2.0 - 0.3;
        if half <= 0.0 {
            continue;
        }
        for end in 0..2 {
            let (i, t, e, inner) = if end == 0 {
                (0, 0.0, Vec3::from(p[0]), Vec3::from(p[1]))
            } else {
                (n - 2, 1.0, Vec3::from(p[n - 1]), Vec3::from(p[n - 2]))
            };
            if !(c.keep)(e) {
                continue;
            }
            let out_dir = (e - inner).xz().normalize_or_zero();
            if out_dir == Vec2::ZERO {
                continue;
            }
            let k = (2.0 * half / 0.5).ceil().max(1.0) as i32;
            let mut worst: Option<(f32, Who, Vec3)> = None;
            for j in 0..=k {
                let u = -half + 2.0 * half * j as f32 / k as f32;
                let (q, y) = strip_point(s, i, t, u);
                let y = y + lift;
                let (Some(h1), Some(h2)) = (
                    c.near
                        .height_of(s.who, q - out_dir * STEP_PROBE_M, y, ON_DY_M),
                    c.near
                        .height_of(s.who, q - out_dir * (STEP_PROBE_M + 0.5), y, ON_DY_M),
                ) else {
                    continue;
                };
                let want = h1 + (h1 - h2) / 0.5 * (2.0 * STEP_PROBE_M);
                let at = q + out_dir * STEP_PROBE_M;
                let mut best: Option<(f32, Who)> = None;
                c.near.each_at(at, |tri, h| {
                    if tri.kind != Kind::Surface as u8 || tri.who == s.who {
                        return;
                    }
                    let d = (h - want).abs();
                    if d <= STEP_REACH_M && best.is_none_or(|b| d < b.0) {
                        best = Some((d, tri.who));
                    }
                });
                if let Some((d, who)) = best
                    && worst.is_none_or(|w| d > w.0)
                {
                    worst = Some((d, who, Vec3::new(at.x, want, at.y)));
                }
            }
            if let Some((d, other, at)) = worst
                && d > STEP_MIN_M
            {
                let key = if matches!(other, Who::Patch(_) | Who::Place(_)) {
                    "junction.mouth_step"
                } else {
                    "road.end_step"
                };
                out.push(c.finding(
                    key,
                    Hit {
                        at,
                        who: s.who,
                        other: Some(other),
                    },
                    1,
                    d,
                    format!("{:?} ends {d:.2} m off {other:?}", s.who),
                ));
            }
        }
    }
}

/// Points on a triangle's footprint every [`STEP_M`] (and its centroid).
fn tri_samples(t: &[Vec3; 3], mut f: impl FnMut(Vec2, f32)) {
    // Barycentric, as dense as the longest edge needs (kerbs are long and
    // thin, some of them upright).
    let longest = [(0, 1), (1, 2), (2, 0)]
        .iter()
        .map(|&(a, b)| t[a].distance(t[b]))
        .fold(0.0f32, f32::max);
    let n = (longest / STEP_M).ceil().clamp(1.0, 400.0) as i32;
    for i in 0..=n {
        for j in 0..=n - i {
            let (u, v) = (i as f32 / n as f32, j as f32 / n as f32);
            let q = t[0] + (t[1] - t[0]) * u + (t[2] - t[0]) * v;
            f(q.xz(), q.y);
        }
    }
}

/// I20: kerbs and sidewalks over another piece's carriageway, and islands
/// without a closed kerb.
///
/// While kerbs are off (`road_dress::KERBS_ENABLED`, spec 4.8.10 W2d) no
/// kerb class: no kerb is drawn, no island needs one; while sidewalks are
/// off (`road_dress::SIDEWALKS_ENABLED`) no `sidewalk.on_road` either.
pub fn kerbs(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    let kerbs_on = ocw_world::road_dress::KERBS_ENABLED;
    let sidewalks_on = ocw_world::road_dress::SIDEWALKS_ENABLED;
    for (kind, key) in [
        (Kind::Kerb, "kerb.on_road"),
        (Kind::Sidewalk, "sidewalk.on_road"),
    ] {
        if (!kerbs_on && kind == Kind::Kerb) || (!sidewalks_on && kind == Kind::Sidewalk) {
            continue;
        }
        let mut hits = Vec::new();
        let mut seen: std::collections::HashSet<(i32, i32)> = Default::default();
        for t in c.own.index.of_kind(kind) {
            tri_samples(&t.v, |p, y| {
                let q = Vec3::new(p.x, y, p.y);
                if !(c.keep)(q) {
                    return;
                }
                let mut other = None;
                c.near.each_at(p, |r, h| {
                    if other.is_none()
                        && r.kind == Kind::Surface as u8
                        && (h - y).abs() <= ON_DY_M
                        && c.foreign(t.who, r.who, p, 8.0)
                        && t.who != Who::Joint
                    {
                        other = Some(r.who);
                    }
                });
                // One sample per grid point (triangles of one kerb share
                // their edges).
                let g = ((p.x / STEP_M).round() as i32, (p.y / STEP_M).round() as i32);
                if other.is_some() && seen.insert(g) {
                    hits.push(Hit {
                        at: q,
                        who: t.who,
                        other,
                    });
                }
            });
        }
        for (h, n) in group(&hits) {
            let area = n as f32 * STEP_M * STEP_M;
            if area > AREA_MIN_M2 {
                out.push(c.finding(
                    key,
                    h,
                    n,
                    area,
                    format!("{:?} over {:?}", h.who, h.other.unwrap_or(Who::Joint)),
                ));
            }
        }
    }
    // Islands: a kerb along every edge.
    if !kerbs_on {
        return;
    }
    for o in &c.own.outlines {
        for hole in &o.holes {
            let (open, first, total) = open_edge(&c.near, hole, o.y as f32);
            if open > LENGTH_MIN_M
                && let Some(at) = first
            {
                out.push(c.finding(
                    "island.open",
                    Hit {
                        at,
                        who: o.who,
                        other: None,
                    },
                    1,
                    open,
                    format!("{open:.1} of {total:.1} m of the island's edge without a kerb"),
                ));
            }
        }
    }
}

/// A kerb ending in the open ([`kerb_ends_in`]).
#[derive(Debug, Clone, Copy)]
pub struct KerbEnd {
    /// The end's foot (x, road height, z).
    pub at: Vec3,
    /// Its height there (m).
    pub height: f32,
    /// The piece whose kerb ends …
    pub who: Who,
    /// … and the road surface going on beside where it would go on.
    pub beside: Who,
}

/// The kerbs' ends in the open (I20 `kerb.end`, R7 *kerbs run through*;
/// W2c (3)): every drawn kerb (its faces, [`Kind::Kerb`]) as columns –
/// the face's bottom-to-top edges, those of different pieces within
/// [`KERB_JOIN_M`] one – chained along the kerb; a chain's end standing
/// [`KERB_END_MIN_M`] or more (not lowered) where the carriageway beside
/// the kerb goes on past it (0.6 m on, 0.5 m in) is an end in the open,
/// unless that carriageway is the same road going on at a joint of two
/// strips (`joint`: a mapped end – the sidewalk tags change there).
/// Only ends for which `keep` holds.
pub fn kerb_ends_in(
    near: &Near<'_>,
    keep: &dyn Fn(Vec3) -> bool,
    joint: &dyn Fn(Who, Who, Vec2) -> bool,
) -> Vec<KerbEnd> {
    // The kerb faces around the kept ones.
    let mut faces: Vec<Tri> = Vec::new();
    let (mut lo, mut hi) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for t in &near.0 {
        for tri in t.of_kind(Kind::Kerb) {
            faces.push(*tri);
            if tri.v.iter().any(|v| keep(*v)) {
                for v in tri.v {
                    lo = lo.min(v.xz());
                    hi = hi.max(v.xz());
                }
            }
        }
    }
    if !lo.x.is_finite() {
        return Vec::new();
    }
    let (lo, hi) = (lo - Vec2::splat(5.0), hi + Vec2::splat(5.0));
    faces.retain(|t| {
        t.v.iter()
            .any(|v| v.x >= lo.x && v.z >= lo.y && v.x <= hi.x && v.z <= hi.y)
    });
    // Columns: (x, z), bottom, top, who; by a 2 cm key.
    struct Col {
        p: Vec2,
        lo: f32,
        hi: f32,
        who: Who,
    }
    let mut cols: Vec<Col> = Vec::new();
    let mut by_key: HashMap<(i64, i64), usize> = HashMap::new();
    let mut links: Vec<(usize, usize)> = Vec::new();
    let key = |p: Vec2| ((p.x / 0.02).round() as i64, (p.y / 0.02).round() as i64);
    for t in &faces {
        let mut ids: Vec<usize> = Vec::with_capacity(3);
        for v in t.v {
            let k = key(v.xz());
            let i = *by_key.entry(k).or_insert_with(|| {
                cols.push(Col {
                    p: v.xz(),
                    lo: v.y,
                    hi: v.y,
                    who: t.who,
                });
                cols.len() - 1
            });
            cols[i].lo = cols[i].lo.min(v.y);
            cols[i].hi = cols[i].hi.max(v.y);
            if !ids.contains(&i) {
                ids.push(i);
            }
        }
        for a in 0..ids.len() {
            for b in a + 1..ids.len() {
                links.push((ids[a], ids[b]));
            }
        }
    }
    // Columns of different pieces within KERB_JOIN_M (and at one height)
    // are one.
    fn root(p: &mut [usize], mut i: usize) -> usize {
        while p[i] != i {
            p[i] = p[p[i]];
            i = p[i];
        }
        i
    }
    let mut parent: Vec<usize> = (0..cols.len()).collect();
    let cell = |p: Vec2| {
        (
            (p.x / KERB_JOIN_M).floor() as i64,
            (p.y / KERB_JOIN_M).floor() as i64,
        )
    };
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, c) in cols.iter().enumerate() {
        grid.entry(cell(c.p)).or_default().push(i);
    }
    for i in 0..cols.len() {
        let (cx, cz) = cell(cols[i].p);
        for dx in -1..=1 {
            for dz in -1..=1 {
                let Some(v) = grid.get(&(cx + dx, cz + dz)) else {
                    continue;
                };
                for &j in v {
                    if j > i
                        && cols[i].p.distance(cols[j].p) <= KERB_JOIN_M
                        && (cols[i].lo - cols[j].lo).abs() <= 0.3
                    {
                        let (a, b) = (root(&mut parent, i), root(&mut parent, j));
                        if a != b {
                            parent[b] = a;
                        }
                    }
                }
            }
        }
    }
    let n = cols.len();
    let roots: Vec<usize> = (0..n).map(|i| root(&mut parent, i)).collect();
    // Per root: bottom, top, its point (the first column's), neighbours.
    let mut bottom = vec![f32::INFINITY; n];
    let mut top = vec![f32::NEG_INFINITY; n];
    for (i, c) in cols.iter().enumerate() {
        let r = roots[i];
        bottom[r] = bottom[r].min(c.lo);
        top[r] = top[r].max(c.hi);
    }
    let height = |r: usize| top[r] - bottom[r];
    let mut nb: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    for &(a, b) in &links {
        let (ra, rb) = (roots[a], roots[b]);
        if ra == rb || height(ra) < KERB_NONE_M || height(rb) < KERB_NONE_M {
            continue;
        }
        nb.entry(ra).or_default().insert(rb);
        nb.entry(rb).or_default().insert(ra);
    }
    let mut out = Vec::new();
    for (&r, next) in &nb {
        if next.len() != 1 || height(r) < KERB_END_MIN_M {
            continue;
        }
        let c = &cols[r];
        let foot = Vec3::new(c.p.x, bottom[r], c.p.y);
        if !keep(foot) {
            continue;
        }
        // An end lying on another kerb line (one piece's kerb ending
        // against the side of another's that runs on) is a joint.
        let covered = faces.iter().any(|t| {
            let ids = t.v.map(|v| by_key.get(&key(v.xz())).map(|&i| roots[i]));
            if ids.contains(&Some(r)) || tri_height(t) < KERB_NONE_M {
                return false;
            }
            let lo = t.v.iter().map(|v| v.y).fold(f32::INFINITY, f32::min);
            (lo - bottom[r]).abs() <= 0.3
                && [(0, 1), (1, 2), (2, 0)]
                    .into_iter()
                    .any(|(a, b)| seg_dist(c.p, t.v[a].xz(), t.v[b].xz()) <= KERB_JOIN_M)
        });
        if covered {
            continue;
        }
        let prev = cols[*next.iter().next().expect("one")].p;
        let d = (c.p - prev).normalize_or_zero();
        if d == Vec2::ZERO {
            continue;
        }
        let nrm = Vec2::new(-d.y, d.x);
        let road = |q: Vec2| {
            let mut who = None;
            near.each_at(q, |t, h| {
                if who.is_none() && t.kind == Kind::Surface as u8 && (h - bottom[r]).abs() <= 0.3 {
                    who = Some(t.who);
                }
            });
            who
        };
        // The carriageway's side of the kerb (just before its end) …
        let Some(side) = [1.0f32, -1.0]
            .into_iter()
            .find(|s| road(c.p - d * 0.3 + nrm * (0.5 * s)).is_some())
        else {
            continue;
        };
        // … going on past it.
        let Some(beside) = road(c.p + d * 0.6 + nrm * (0.5 * side)) else {
            continue;
        };
        if joint(c.who, beside, c.p) {
            continue;
        }
        out.push(KerbEnd {
            at: foot,
            height: height(r),
            who: c.who,
            beside,
        });
    }
    out.sort_by(|a, b| {
        (a.at.x, a.at.z)
            .partial_cmp(&(b.at.x, b.at.z))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    out
}

/// I20 `kerb.end` (W2c (3)): the tile's kerbs ending in the open
/// ([`kerb_ends_in`]).
/// Nothing while kerbs are off (`road_dress::KERBS_ENABLED`, spec 4.8.10
/// W2d).
pub fn kerb_ends(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    if !ocw_world::road_dress::KERBS_ENABLED {
        return;
    }
    let joint = |a: Who, b: Who, p: Vec2| a != b && c.joints.going_on(a, b, p, 1.0);
    for e in kerb_ends_in(&c.near, c.keep, &joint) {
        out.push(c.finding(
            "kerb.end",
            Hit {
                at: e.at,
                who: e.who,
                other: Some(e.beside),
            },
            1,
            e.height,
            format!(
                "{:?}'s kerb ends {:.2} m high beside {:?}",
                e.who, e.height, e.beside
            ),
        ));
    }
}

/// A triangle's height from its lowest to its highest corner (m).
fn tri_height(t: &Tri) -> f32 {
    let (lo, hi) =
        t.v.iter()
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                (a.min(v.y), b.max(v.y))
            });
    hi - lo
}

/// The horizontal distance from `p` to the segment `a`–`b` (m).
fn seg_dist(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let l2 = ab.length_squared();
    let q = if l2 < 1e-12 {
        a
    } else {
        a + ab * ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
    };
    q.distance(p)
}

/// Whether an upright kerb face ([`Kind::Kerb`], at least
/// [`KERB_NONE_M`] high) stands within `r` of `p` (its foot within
/// [`STEP_REACH_M`] of `y`).
fn kerb_face_near(near: &Near<'_>, p: Vec2, r: f32, y: f32) -> bool {
    let mut found = false;
    near.tris_in(p - Vec2::splat(r), p + Vec2::splat(r), |t| {
        if found || t.kind != Kind::Kerb as u8 {
            return;
        }
        let (lo, hi) =
            t.v.iter()
                .fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), v| {
                    (a.min(v.y), b.max(v.y))
                });
        if hi - lo < KERB_NONE_M || (lo - y).abs() > STEP_REACH_M {
            return;
        }
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            let (a, b) = (t.v[a].xz(), t.v[b].xz());
            let ab = b - a;
            let l2 = ab.length_squared();
            let q = if l2 < 1e-12 {
                a
            } else {
                a + ab * ((p - a).dot(ab) / l2).clamp(0.0, 1.0)
            };
            if q.distance(p) <= r {
                found = true;
                return;
            }
        }
    });
    found
}

/// How much of a closed loop has no kerb along it (m), its first open
/// point and the loop's length.
pub fn open_edge(near: &Near<'_>, hole: &[[f64; 2]], y: f32) -> (f32, Option<Vec3>, f32) {
    let n = hole.len();
    let (mut open, mut first, mut total) = (0.0f32, None, 0.0f32);
    if n < 3 {
        return (0.0, None, 0.0);
    }
    for i in 0..n {
        let a = Vec2::new(hole[i][0] as f32, hole[i][1] as f32);
        let b = Vec2::new(hole[(i + 1) % n][0] as f32, hole[(i + 1) % n][1] as f32);
        let len = a.distance(b);
        if len < 1e-3 {
            continue;
        }
        total += len;
        let d = (b - a) / len;
        let nrm = Vec2::new(-d.y, d.x);
        let steps = (len / 0.5).ceil() as i32;
        for k in 0..steps {
            let p = a + d * (len * (k as f32 + 0.5) / steps as f32);
            let mut kerb = false;
            for off in [0.0, 0.15, -0.15, 0.3, -0.3] {
                near.each_at(p + nrm * off, |t, h| {
                    if t.kind == Kind::Kerb as u8 && (h - y).abs() <= STEP_REACH_M {
                        kerb = true;
                    }
                });
            }
            // The drawn kerbs are upright faces (no footprint from above):
            // one standing within 0.3 m of the edge (W2c (3); before, every
            // island read as open).
            if !kerb {
                kerb = kerb_face_near(near, p, 0.3, y);
            }
            if !kerb {
                open += len / steps as f32;
                if first.is_none() {
                    first = Some(Vec3::new(p.x, y, p.y));
                }
            }
        }
    }
    (open, first, total)
}

/// Outline points with their size (turn in °, length in m).
pub type Faults = Vec<(usize, f32)>;

/// An outline's spikes and notches: (point index, turn in degrees) and
/// (point index, length between the two arms' mouths in m).
pub fn outline_faults(points: &[([f64; 2], Option<usize>)]) -> (Faults, Faults) {
    let n = points.len();
    let (mut spikes, mut notches) = (Vec::new(), Vec::new());
    if n < 3 {
        return (spikes, notches);
    }
    let p = |i: usize| Vec2::new(points[i % n].0[0] as f32, points[i % n].0[1] as f32);
    // The previous and next points at least 1 cm away.
    let step = |i: usize, dir: isize| -> Option<usize> {
        for k in 1..n {
            let j = (i as isize + dir * k as isize).rem_euclid(n as isize) as usize;
            if p(j).distance(p(i)) > 0.01 {
                return Some(j);
            }
        }
        None
    };
    for (i, pt) in points.iter().enumerate() {
        if pt.1.is_some() {
            continue;
        }
        let (Some(a), Some(c)) = (step(i, -1), step(i, 1)) else {
            continue;
        };
        let (u, v) = (p(i) - p(a), p(c) - p(i));
        let turn = u.angle_to(v).to_degrees().abs();
        if turn > SPIKE_DEG {
            spikes.push((i, turn));
        }
    }
    // Between two arms' mouths: from the last point on one arm's mouth to
    // the first on the next arm's.
    for i in 0..n {
        let (Some(a), next) = (points[i].1, points[(i + 1) % n].1) else {
            continue;
        };
        if next == Some(a) {
            continue;
        }
        let mut len = 0.0f32;
        let mut j = i;
        loop {
            let k = (j + 1) % n;
            len += p(j).distance(p(k));
            if points[k].1.is_some() || k == i {
                if points[k].1.is_some_and(|b| b != a) && len < NOTCH_M {
                    notches.push((i, len));
                }
                break;
            }
            j = k;
        }
    }
    (spikes, notches)
}

/// I21: the junction surfaces' outlines.
pub fn outlines(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    for o in &c.own.outlines {
        let (spikes, notches) = outline_faults(&o.points);
        let at = |i: usize| {
            let q = o.points[i].0;
            Vec3::new(q[0] as f32, o.y as f32, q[1] as f32)
        };
        let who = o.who;
        let hit = |i| Hit {
            at: at(i),
            who,
            other: None,
        };
        for (i, turn) in spikes {
            out.push(c.finding(
                "surface.outline.spike",
                hit(i),
                1,
                turn,
                format!("outline corner turning {turn:.0}° off the mouths"),
            ));
        }
        for (i, len) in notches {
            out.push(c.finding(
                "surface.outline.notch",
                hit(i),
                1,
                len,
                format!("{len:.2} m of outline between two arms"),
            ));
        }
    }
}

/// Where a strip paints lines across (m from its centre; R5).
pub fn line_offsets(s: &RoadStrip) -> Vec<f32> {
    let mut v = Vec::new();
    if !matches!(s.surface, RoadSurface::Asphalt | RoadSurface::WornAsphalt) {
        return v;
    }
    let half = s.width_m / 2.0;
    if s.dress.centre != CentreLine::None {
        v.push(0.0);
    }
    if s.dress.edge_lines && half > 1.0 {
        v.extend([-(half - 0.3), half - 0.3]);
    }
    v
}

/// I22: lines on another road; crossings cut.
pub fn markings(
    c: &Ctx<'_>,
    style: &ocw_world::road_dress::MarkingStyle,
    out: &mut Vec<RuleFinding>,
) {
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let mut hits = Vec::new();
    for s in &c.own.strips {
        let p = &s.strip.points;
        if p.len() < 2 {
            continue;
        }
        let reach = s.strip.width_m * 2.0;
        for u in line_offsets(&s.strip) {
            for i in 0..p.len() - 1 {
                let len = Vec3::from(p[i]).xz().distance(Vec3::from(p[i + 1]).xz());
                let steps = (len / STEP_M).ceil() as i32;
                for k in 0..steps {
                    let t = (k as f32 + 0.5) / steps as f32;
                    let (q, y) = strip_point(s, i, t, u);
                    let y = y + lift;
                    let at = Vec3::new(q.x, y, q.y);
                    if !(c.keep)(at) {
                        continue;
                    }
                    let mut other = None;
                    c.near.each_at(q, |r, h| {
                        if other.is_none()
                            && r.kind == Kind::Surface as u8
                            && (h - y).abs() <= ON_DY_M
                            && c.foreign(s.who, r.who, q, reach)
                        {
                            other = Some(r.who);
                        }
                    });
                    if other.is_some() {
                        hits.push(Hit {
                            at,
                            who: s.who,
                            other,
                        });
                    }
                }
            }
        }
    }
    // The places' lines (W2c (4)): on another road, or inside a member's
    // carriageway they give way to.
    for (who, l) in &c.own.place_lines {
        if !(c.keep)(l.at) {
            continue;
        }
        let q = l.at.xz();
        let y = l.at.y + lift;
        let mut other = None;
        if l.gives_way {
            other = Some(*who);
        } else {
            c.near.each_at(q, |r, h| {
                if other.is_none()
                    && r.kind == Kind::Surface as u8
                    && (h - y).abs() <= ON_DY_M
                    && c.foreign(*who, r.who, q, 0.0)
                {
                    other = Some(r.who);
                }
            });
        }
        if other.is_some() {
            hits.push(Hit {
                at: l.at,
                who: *who,
                other,
            });
        }
    }
    for (h, n) in group(&hits) {
        let len = n as f32 * STEP_M;
        if len > LENGTH_MIN_M {
            out.push(c.finding(
                "marking.on_foreign_road",
                h,
                n,
                len,
                format!(
                    "lines of {:?} on {:?}",
                    h.who,
                    h.other.unwrap_or(Who::Joint)
                ),
            ));
        }
    }
    // Crossings.
    for s in &c.own.strips {
        if s.strip.dress.crossings.is_empty()
            || !matches!(
                s.strip.surface,
                RoadSurface::Asphalt | RoadSurface::WornAsphalt
            )
        {
            continue;
        }
        let p = &s.strip.points;
        let mut cum = vec![0.0f32; p.len()];
        for i in 1..p.len() {
            cum[i] = cum[i - 1] + Vec3::from(p[i]).xz().distance(Vec3::from(p[i - 1]).xz());
        }
        let half = s.strip.width_m / 2.0 - EDGE_MARGIN_M;
        if half <= 0.0 || p.len() < 2 {
            continue;
        }
        for cr in &s.strip.dress.crossings {
            let len = style.crossing_length_m(cr.kind);
            let (a0, a1) = (cr.along_m - len / 2.0, cr.along_m + len / 2.0);
            let (mut all, mut bad) = (0usize, 0usize);
            let mut first = None;
            let steps = ((a1 - a0) / STEP_M).ceil().max(1.0) as i32;
            let across = (2.0 * half / STEP_M).ceil().max(1.0) as i32;
            for k in 0..=steps {
                let a = a0 + (a1 - a0) * k as f32 / steps as f32;
                // Past the strip's ends: on the line through its end
                // segment (the overlay is drawn there too).
                let i = cum.partition_point(|&x| x <= a).clamp(1, p.len() - 1) - 1;
                let seg = (cum[i + 1] - cum[i]).max(1e-6);
                let t = (a - cum[i]) / seg;
                for j in 0..=across {
                    let u = -half + 2.0 * half * j as f32 / across as f32;
                    let (q, y) = strip_point(s, i, t, u);
                    let y = y + lift;
                    let at = Vec3::new(q.x, y, q.y);
                    all += 1;
                    let own = c.near.height_of(s.who, q, y, 0.3);
                    let mut covered = false;
                    if let Some(h0) = own {
                        c.near.each_at(q, |r, h| {
                            if r.who != s.who
                                && r.kind == Kind::Surface as u8
                                && h > h0 + STEP_MIN_M
                                && h < h0 + ON_DY_M
                            {
                                covered = true;
                            }
                        });
                    }
                    if own.is_none() || covered {
                        bad += 1;
                        first.get_or_insert(at);
                    }
                }
            }
            if let Some(at) = first
                && (c.keep)(Vec3::from(cr_point(s, &cum, cr.along_m)))
                && all > 0
                && bad as f32 > CUT_SHARE * all as f32
            {
                let area = bad as f32 * STEP_M * STEP_M;
                out.push(c.finding(
                    "crossing.cut",
                    Hit {
                        at,
                        who: s.who,
                        other: None,
                    },
                    bad,
                    area,
                    format!(
                        "{:?} crossing: {:.0} % of it off its strip or covered",
                        cr.kind,
                        100.0 * bad as f32 / all as f32
                    ),
                ));
            }
        }
    }
}

/// I22 on places (W2c (4)): a zebra painted on a place whose painted area
/// (its cells, as `place_mesh::place_crossings` lays them) is cut off where
/// the place's surface ends – at a mouth row, past the outline – or is
/// covered by another piece, more than [`CUT_SHARE`] of it.
pub fn place_crossings_cut(
    c: &Ctx<'_>,
    style: &ocw_world::road_dress::MarkingStyle,
    out: &mut Vec<RuleFinding>,
) {
    let margin = f64::from(crate::road_mesh::OVERLAY_MARGIN_M);
    for cr in &c.own.place_crossings {
        let at = [cr.at[0], cr.at[1]];
        let Some(y0) = cr.surface.height_at(at) else {
            continue;
        };
        if !(c.keep)(Vec3::new(at[0] as f32, y0 as f32, at[1] as f32)) {
            continue;
        }
        let len = f64::from(style.crossing_length_m(cr.kind)) + 2.0 * margin;
        let r = [-cr.dir[1], cr.dir[0]];
        let steps = (len / f64::from(STEP_M)).ceil().max(1.0) as i32;
        let across = (2.0 * cr.half / f64::from(STEP_M)).ceil().max(1.0) as i32;
        let (mut all, mut bad) = (0usize, 0usize);
        let mut first = None;
        for k in 0..=steps {
            let t = -0.5 * len + len * f64::from(k) / f64::from(steps);
            for j in 0..=across {
                let u = -cr.half + 2.0 * cr.half * f64::from(j) / f64::from(across);
                let q = [
                    at[0] + cr.dir[0] * t + r[0] * u,
                    at[1] + cr.dir[1] * t + r[1] * u,
                ];
                all += 1;
                let p = Vec2::new(q[0] as f32, q[1] as f32);
                let own = cr
                    .surface
                    .height_at(q)
                    .map(|h| h as f32 + crate::ROAD_SURFACE_LIFT_M);
                let mut covered = false;
                if let Some(h0) = own {
                    c.near.each_at(p, |t, h| {
                        if t.who != Who::Place(cr.place as u32)
                            && t.kind == Kind::Surface as u8
                            && h > h0 + STEP_MIN_M
                            && h < h0 + ON_DY_M
                        {
                            covered = true;
                        }
                    });
                }
                if own.is_none() || covered {
                    bad += 1;
                    first.get_or_insert(Vec3::new(p.x, own.unwrap_or(y0 as f32), p.y));
                }
            }
        }
        if let Some(at) = first
            && bad as f32 > CUT_SHARE * all as f32
        {
            out.push(c.finding(
                "crossing.cut",
                Hit {
                    at,
                    who: Who::Place(cr.place as u32),
                    other: None,
                },
                bad,
                bad as f32 * STEP_M * STEP_M,
                format!(
                    "{:?} crossing of edge {} on place {}: {:.0} % of it off the place or covered",
                    cr.kind,
                    cr.edge,
                    cr.place,
                    100.0 * bad as f32 / all as f32
                ),
            ));
        }
    }
}

/// `crossing.twin` (W2c (4)): two zebras painted within [`TWIN_ZEBRA_M`]
/// on touching carriageways (no edge in common, members of one place) of
/// roads running within [`TWIN_ZEBRA_DEG`]; each pair once, in the tile of
/// the first by position.
pub fn twin_zebras(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    let cos = TWIN_ZEBRA_DEG.to_radians().cos() as f32;
    let first = |a: &DrawnZebra, b: &DrawnZebra| (a.at.x, a.at.z) < (b.at.x, b.at.z);
    for a in &c.own.index.zebras {
        if !(c.keep)(a.at) || a.edges.is_empty() {
            continue;
        }
        for t in &c.near.0 {
            for b in &t.zebras {
                if !first(a, b)
                    || b.edges.iter().any(|e| a.edges.contains(e))
                    || !b.places.iter().any(|p| a.places.contains(p))
                    || a.dir.dot(b.dir).abs() < cos
                {
                    continue;
                }
                let d = a.at.xz().distance(b.at.xz());
                if d > TWIN_ZEBRA_M as f32 {
                    continue;
                }
                out.push(c.finding(
                    "crossing.twin",
                    Hit {
                        at: a.at,
                        who: a.who,
                        other: Some(b.who),
                    },
                    2,
                    d,
                    format!(
                        "zebras of edges {:?} and {:?} {d:.1} m apart, painted as two",
                        a.edges, b.edges
                    ),
                ));
            }
        }
    }
}

fn cr_point(s: &DrawnStrip, cum: &[f32], a: f32) -> [f32; 3] {
    let p = &s.strip.points;
    let i = cum.partition_point(|&x| x <= a).clamp(1, p.len() - 1) - 1;
    let t = ((a - cum[i]) / (cum[i + 1] - cum[i]).max(1e-6)).clamp(0.0, 1.0);
    Vec3::from(p[i]).lerp(Vec3::from(p[i + 1]), t).to_array()
}

/// The line obstacles R10 keeps off the roads.
pub fn is_barrier(k: ObstacleKind) -> bool {
    matches!(
        k,
        ObstacleKind::Fence | ObstacleKind::Wall | ObstacleKind::Hedge | ObstacleKind::GuardRail
    )
}

/// I23: barriers over a carriageway or sidewalk. `lines`: the tile's line
/// obstacles; `ground`: the drawn ground's height.
pub fn barriers(
    c: &Ctx<'_>,
    lines: &[ocw_world::obstacles::LineObstacle],
    ground: &dyn Fn(f32, f32) -> Option<f32>,
    out: &mut Vec<RuleFinding>,
) {
    let mut hits: [Vec<Hit>; 2] = [Vec::new(), Vec::new()];
    for (li, l) in lines.iter().enumerate() {
        if !is_barrier(l.kind) {
            continue;
        }
        let who = Who::Loose(c.key.x, c.key.z, li as u32);
        for w in l.points.windows(2) {
            let (a, b) = (Vec2::from(w[0]), Vec2::from(w[1]));
            let len = a.distance(b);
            let steps = (len / STEP_M).ceil() as i32;
            for k in 0..steps {
                let p = a.lerp(b, (k as f32 + 0.5) / steps.max(1) as f32);
                let Some(y) = ground(p.x, p.y) else { continue };
                let q = Vec3::new(p.x, y, p.y);
                if !(c.keep)(q) {
                    continue;
                }
                let (mut road, mut walk) = (None, None);
                c.near.each_at(p, |t, h| {
                    if (h - y).abs() > BARRIER_DY_M {
                        return;
                    }
                    if t.kind == Kind::Surface as u8 {
                        road.get_or_insert(t.who);
                    } else if t.kind == Kind::Sidewalk as u8 {
                        walk.get_or_insert(t.who);
                    }
                });
                if road.is_some() {
                    hits[0].push(Hit {
                        at: q,
                        who,
                        other: road,
                    });
                } else if walk.is_some() {
                    hits[1].push(Hit {
                        at: q,
                        who,
                        other: walk,
                    });
                }
            }
        }
    }
    for (k, key) in [
        (0, "occupancy.barrier_on_road"),
        (1, "occupancy.barrier_on_sidewalk"),
    ] {
        for (h, n) in group(&hits[k]) {
            let len = n as f32 * STEP_M;
            if len > LENGTH_MIN_M {
                let kind = match h.who {
                    Who::Loose(_, _, i) => lines[i as usize].kind.label(),
                    _ => "barrier",
                };
                out.push(c.finding(
                    key,
                    h,
                    n,
                    len,
                    format!(
                        "{len:.1} m of {kind} over {:?}",
                        h.other.unwrap_or(Who::Joint)
                    ),
                ));
            }
        }
    }
}

/// A road dress's wall stands on a road from this height above its
/// surface (m; lower: the lip of a road meeting another a little higher,
/// a step, I19) …
pub const WALL_MIN_UP_M: f32 = 0.15;
/// … up to this height (m; higher: over the rider's head).
pub const WALL_MAX_UP_M: f32 = 2.0;
/// … at least this far inside the surface, all round (m).
pub const WALL_INSIDE_M: f32 = 0.3;
/// Another road's surface at most this far under a wall point (and above
/// the surface the wall stands on) covers it: the wall is hidden between
/// two road surfaces, the upper one is ridden (m).
pub const WALL_COVER_M: f32 = 0.05;

/// The decision of 2026-12-20 (no wall, railing or pillar on a rideable
/// road surface; `world-builder walls-check`): the road dress's walls –
/// lips, skirts and retaining walls (`Kind::Wall`) of the strips, the
/// junction surfaces and the places – standing on another piece's drawn
/// carriageway (a road, a junction surface it is no arm of, a place it is
/// no member of): a wall point [`WALL_MIN_UP_M`] to [`WALL_MAX_UP_M`]
/// above the surface, [`WALL_INSIDE_M`] inside it all round, and not
/// covered by another road's surface (one lying from [`WALL_COVER_M`]
/// under the wall point up to [`WALL_MAX_UP_M`] above the surface it
/// stands on: then the wall is hidden under the upper road). Value: the
/// wall's length on the road, m (0.25 m grid cells in plan).
pub fn walls(c: &Ctx<'_>, out: &mut Vec<RuleFinding>) {
    let mut hits = Vec::new();
    let mut ups: Vec<f32> = Vec::new();
    let mut seen: std::collections::HashSet<(i32, i32)> = Default::default();
    let dirs = [Vec2::X, -Vec2::X, Vec2::Y, -Vec2::Y];
    for t in c.own.index.of_kind(Kind::Wall) {
        tri_samples(&t.v, |p, y| {
            let q = Vec3::new(p.x, y, p.y);
            if !(c.keep)(q) {
                return;
            }
            let g = ((p.x / STEP_M).round() as i32, (p.y / STEP_M).round() as i32);
            if seen.contains(&g) {
                return;
            }
            // The surface the wall point stands on.
            let mut floor: Option<(Who, f32)> = None;
            c.near.each_at(p, |r, h| {
                let up = y - h;
                if floor.is_none()
                    && r.kind == Kind::Surface as u8
                    && (WALL_MIN_UP_M..=WALL_MAX_UP_M).contains(&up)
                    && c.foreign(t.who, r.who, p, 8.0)
                {
                    let mut inside = true;
                    for d in dirs {
                        let mut on = false;
                        c.near.each_at(p + d * WALL_INSIDE_M, |r2, h2| {
                            on |= r2.kind == Kind::Surface as u8 && (h2 - h).abs() < 0.5;
                        });
                        inside &= on;
                    }
                    if inside {
                        floor = Some((r.who, h));
                    }
                }
            });
            let Some((other, h)) = floor else { return };
            // Covered by another road's surface: hidden.
            let mut covered = false;
            c.near.each_at(p, |r, h2| {
                covered |= r.kind == Kind::Surface as u8
                    && r.who != t.who
                    && h2 >= y - WALL_COVER_M
                    && h2 <= h + WALL_MAX_UP_M;
            });
            if covered {
                return;
            }
            seen.insert(g);
            ups.push(y - h);
            hits.push(Hit {
                at: q,
                who: t.who,
                other: Some(other),
            });
        });
    }
    for (h, n) in group(&hits) {
        out.push(c.finding(
            "wall.on_road",
            h,
            n,
            n as f32 * STEP_M,
            format!(
                "wall of {:?} on {:?}, {:.2} m above it",
                h.who,
                h.other.unwrap_or(Who::Joint),
                hits.iter()
                    .position(|x| x.at == h.at)
                    .map_or(0.0, |i| ups[i])
            ),
        ));
    }
}

/// A face lies on a road surface from this far under it (m; nearer than
/// this it shows through or flickers – coplanar – and above it it covers
/// the road) …
pub const CONCRETE_UNDER_M: f32 = 0.02;
/// … up to this far above it (m; higher: a bridge over the road).
pub const CONCRETE_MAX_UP_M: f32 = 2.0;

/// The decision of 2026-12-21 (no concrete on a road surface: "it does
/// not look right if the concrete of the walls is visible on the road
/// surface"): the faces seen from above that are not road – the up-facing
/// triangles of the bridges drawn here (`bridges`, [`Who::Bridge`]: deck
/// tops, kerbs) and the road dress's verges, walls, kerbs and sidewalks
/// (of a piece other than the road's own, as [`walls`]) – lying on a
/// drawn carriageway: from [`CONCRETE_UNDER_M`] under it (coplanar) up to
/// [`CONCRETE_MAX_UP_M`] above it, and not hidden under another road
/// surface lying above the face. Key `concrete.on_road` (value: m² on
/// the road, 0.25 m grid cells in plan); the note names the part.
pub fn concrete(c: &Ctx<'_>, bridges: &[(Who, &MeshArrays)], out: &mut Vec<RuleFinding>) {
    let mut hits: Vec<Hit> = Vec::new();
    let mut parts: Vec<&'static str> = Vec::new();
    let mut seen: std::collections::HashSet<(i32, i32)> = Default::default();
    let mut probe = |t: &[Vec3; 3], who: Who, part: &'static str| {
        // Only faces seen from above.
        if !tri_at(t, (t[0].xz() + t[1].xz() + t[2].xz()) / 3.0).is_some_and(|(_, up)| up) {
            return;
        }
        tri_samples(t, |p, y| {
            let q = Vec3::new(p.x, y, p.y);
            if !(c.keep)(q) {
                return;
            }
            let g = ((p.x / STEP_M).round() as i32, (p.y / STEP_M).round() as i32);
            if seen.contains(&g) {
                return;
            }
            let mut on: Option<Who> = None;
            let mut covered = false;
            c.near.each_at(p, |r, h| {
                if r.kind != Kind::Surface as u8 {
                    return;
                }
                let up = y - h;
                if up < -CONCRETE_UNDER_M {
                    covered = true;
                } else if up <= CONCRETE_MAX_UP_M
                    && on.is_none()
                    && (matches!(who, Who::Bridge(_)) || c.foreign(who, r.who, p, 8.0))
                {
                    on = Some(r.who);
                }
            });
            let Some(other) = on else { return };
            if covered {
                return;
            }
            seen.insert(g);
            hits.push(Hit {
                at: q,
                who,
                other: Some(other),
            });
            parts.push(part);
        });
    };
    for (who, m) in bridges {
        for t in m.indices.as_chunks::<3>().0 {
            let v = [0, 1, 2].map(|k| Vec3::from(m.positions[t[k] as usize]));
            probe(&v, *who, "bridge deck");
        }
    }
    for t in &c.own.index.tris {
        let part = match t.kind {
            k if k == Kind::Wall as u8 => "wall",
            k if k == Kind::Shoulder as u8 => "verge",
            k if k == Kind::Kerb as u8 => "kerb",
            k if k == Kind::Sidewalk as u8 => "sidewalk",
            _ => continue,
        };
        probe(&t.v, t.who, part);
    }
    for (h, n) in group(&hits) {
        let area = n as f32 * STEP_M * STEP_M;
        if area <= AREA_MIN_M2 {
            continue;
        }
        let part = hits
            .iter()
            .position(|x| x.at == h.at)
            .map_or("face", |i| parts[i]);
        out.push(c.finding(
            "concrete.on_road",
            h,
            n,
            area,
            format!(
                "{area:.2} m² of {part} of {:?} on {:?}",
                h.who,
                h.other.unwrap_or(Who::Joint)
            ),
        ));
    }
}

/// The road rules measured on a package ([`measure_package`]).
#[derive(Debug, Default)]
pub struct RuleReport {
    pub tiles: usize,
    /// Km of strips probed.
    pub km: f64,
    pub findings: Vec<RuleFinding>,
}

impl RuleReport {
    /// Findings and their summed size per reported key
    /// ([`reported_keys`]), in [`KEYS`] order.
    pub fn counts(&self) -> Vec<(&'static str, usize, f64)> {
        reported_keys()
            .map(|k| {
                let f = self.findings.iter().filter(|f| f.key == k);
                let (n, s) = f.fold((0, 0.0), |(n, s), f| (n + 1, s + f64::from(f.value)));
                (k, n, s)
            })
            .collect()
    }
}

/// Runs `f` on every item on up to `workers` threads, results in order.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn on_cores<T: Sync, R: Send>(
    items: &[T],
    workers: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if items.len() < 2 || workers < 2 {
        return items.iter().map(f).collect();
    }
    // Each worker takes the next item: a town's tiles beside each other were
    // one worker's before, and the others waited for it.
    let next = std::sync::atomic::AtomicUsize::new(0);
    let mut all: Vec<(usize, R)> = std::thread::scope(|s| {
        let work = || {
            let mut out = Vec::new();
            loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(x) = items.get(i) else { break };
                out.push((i, f(x)));
            }
            out
        };
        let hs: Vec<_> = (0..workers.min(items.len()))
            .map(|_| s.spawn(work))
            .collect();
        hs.into_iter()
            .flat_map(|h| h.join().expect("road rules worker"))
            .collect()
    });
    all.sort_unstable_by_key(|x| x.0);
    all.into_iter().map(|x| x.1).collect()
}

#[cfg(not(target_arch = "wasm32"))]
fn around(k: TileKey) -> impl Iterator<Item = TileKey> {
    (-1..=1).flat_map(move |dz| {
        (-1..=1).map(move |dx| TileKey {
            x: k.x + dx,
            z: k.z + dz,
        })
    })
}

/// Measures the road rules on `pkg` as both apps draw it (all tiles, or
/// `tiles`); with `across`, the packages of the neighbouring UTM zones
/// ([`zone_border`]). Rows of tiles are meshed and probed on all cores; the
/// result does not depend on their number.
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_package(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
    across: &[&WorldPackage],
) -> RuleReport {
    let style = crate::road_style::style_for(pkg.time_zone.as_deref());
    let ground = |x: f32, z: f32| {
        pkg.surface_height(f64::from(x), f64::from(z))
            .map(|h| h as f32)
    };
    let size = f64::from(pkg.tile_size_m);
    let mut out = measure_with(pkg, tiles, |c: &Ctx<'_>, _, f: &mut Vec<RuleFinding>| {
        let k = &c.key;
        let o = k.origin(size);
        overlaps(c, f);
        end_steps(c, f);
        kerbs(c, f);
        kerb_ends(c, f);
        outlines(c, f);
        markings(c, style, f);
        place_crossings_cut(c, style, f);
        twin_zebras(c, f);
        slivers(c, Vec2::new(o[0] as f32, o[1] as f32), size as f32, f);
        if let Some(t) = pkg.obstacles.as_ref().and_then(|o| o.tiles.get(k)) {
            barriers(c, &t.lines, &ground, f);
        }
    });
    for b in across {
        out.findings.extend(zone_border(pkg, b, tiles));
    }
    out
}

/// The road dress's walls on a road surface ([`walls`], `wall.on_road`;
/// decision 2026-12-20, `world-builder walls-check`) measured on `pkg` as
/// both apps draw it (all tiles, or `tiles`).
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_walls(pkg: &WorldPackage, tiles: Option<&BTreeSet<TileKey>>) -> RuleReport {
    let mut l = measure_each(pkg, &[Sweep::walls(tiles)]);
    l.pop().unwrap_or_default()
}

/// The faces that are not road – bridge decks as drawn (settled,
/// [`crate::bridges::tile_bridge_arrays`]) and the road dress – lying on
/// a road surface ([`concrete`], `concrete.on_road`; decision 2026-12-21,
/// `world-builder walls-check`), measured on `pkg` as both apps draw it.
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_concrete(pkg: &WorldPackage, tiles: Option<&BTreeSet<TileKey>>) -> RuleReport {
    let mut l = measure_each(pkg, &[concrete_sweep(pkg, tiles)]);
    l.pop().unwrap_or_default()
}

/// [`measure_concrete`] as one of several sweeps.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn concrete_sweep<'a>(
    pkg: &'a WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> Sweep<'a> {
    let raw = std::env::var_os("OCW_CONCRETE_RAW_DECKS").is_some();
    // A bridge's edge (its id) as the graph's index.
    let edge_index: HashMap<u64, u32> = pkg
        .graph
        .as_deref()
        .map(|g| {
            g.edges
                .iter()
                .enumerate()
                .map(|(i, e)| (e.id.0, i as u32))
                .collect()
        })
        .unwrap_or_default();
    Sweep::new(tiles, move |c: &Ctx<'_>, pj, f: &mut Vec<RuleFinding>| {
        let own = crate::bridges::own_bridges(pkg, c.key, None);
        let strips = crate::bridges::strips_around(pkg, c.key);
        let surfaces = match (pj, pkg.graph.as_deref()) {
            (Some(pj), Some(g)) if !own.is_empty() => {
                crate::bridges::deck_surfaces(g, pj, c.key, &strips)
            }
            _ => Default::default(),
        };
        let meshes: Vec<(Who, MeshArrays)> = own
            .iter()
            .map(|b| {
                // `OCW_CONCRETE_RAW_DECKS`: the decks as stored, unsettled
                // (the count before the settling, for comparisons).
                let s = if raw {
                    None
                } else {
                    crate::bridges::settled_deck(
                        b,
                        &surfaces,
                        &crate::bridges::own_strips(b, &strips),
                    )
                };
                (
                    Who::Bridge(edge_index.get(&b.edge.0).copied().unwrap_or(u32::MAX)),
                    crate::bridges::bridge_arrays(&[s.as_ref().unwrap_or(b)]),
                )
            })
            .collect();
        let refs: Vec<(Who, &MeshArrays)> = meshes.iter().map(|(w, m)| (*w, m)).collect();
        concrete(c, &refs, f)
    })
}

/// A detector run on each tile: its context, the package's junctions, the
/// findings.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) type Detect<'a> =
    dyn Fn(&Ctx<'_>, Option<&PackageJunctions>, &mut Vec<RuleFinding>) + Sync + 'a;

/// One detector of a common sweep ([`measure_each`]) and its tiles (`None`:
/// all).
#[cfg(not(target_arch = "wasm32"))]
pub struct Sweep<'a> {
    tiles: Option<BTreeSet<TileKey>>,
    detect: Box<Detect<'a>>,
}

#[cfg(not(target_arch = "wasm32"))]
impl<'a> Sweep<'a> {
    pub(crate) fn new(
        tiles: Option<&BTreeSet<TileKey>>,
        detect: impl Fn(&Ctx<'_>, Option<&PackageJunctions>, &mut Vec<RuleFinding>) + Sync + 'a,
    ) -> Self {
        Self {
            tiles: tiles.cloned(),
            detect: Box::new(detect),
        }
    }

    /// The walls of the road dress on a road ([`measure_walls`]).
    pub fn walls(tiles: Option<&BTreeSet<TileKey>>) -> Self {
        Self::new(tiles, |c, _, f| walls(c, f))
    }

    fn has(&self, k: &TileKey) -> bool {
        self.tiles.as_ref().is_none_or(|t| t.contains(k))
    }
}

/// What [`measure_all`] found.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default)]
pub struct AllRules {
    /// `passages::measure_passages` and `portal_rules::measure_portals`.
    pub passages: (RuleReport, usize),
    pub portals: (RuleReport, usize),
    /// [`measure_walls`], [`measure_concrete`].
    pub walls: RuleReport,
    pub concrete: RuleReport,
    /// [`clear::measure_clear`].
    pub clear: RuleReport,
    /// The roads beside higher ones, of the edges beginning in a tile
    /// ([`JunctionSet::ledge_stretches`]).
    ///
    /// [`JunctionSet::ledge_stretches`]: ocw_world::junction::JunctionSet::ledge_stretches
    pub beside: Vec<Stretch>,
}

/// The stretches of the roads beside higher ones, tile by tile: what they
/// need of the junctions stays there, and for a whole region that is
/// gigabytes (Black Forest north, 2026-12-27).
#[cfg(not(target_arch = "wasm32"))]
fn beside_sweep<'a>(
    pkg: &'a WorldPackage,
    out: &'a std::sync::Mutex<Vec<Stretch>>,
) -> Option<Sweep<'a>> {
    let g = pkg.graph.as_deref()?;
    let size = f64::from(pkg.tile_size_m);
    let mut edges: HashMap<TileKey, Vec<usize>> = HashMap::new();
    for (i, e) in g.edges.iter().enumerate() {
        if let Some(p) = e.points.first() {
            edges
                .entry(TileKey::containing(*p, size))
                .or_default()
                .push(i);
        }
    }
    Some(Sweep::new(None, move |c, pj, _| {
        let (Some(pj), Some(l)) = (pj, edges.get(&c.key)) else {
            return;
        };
        let found: Vec<Stretch> = (l.iter())
            .flat_map(|&ei| pj.set.ledge_stretches_of(g, ei))
            .collect();
        out.lock().expect("a sweep's worker").extend(found);
    }))
}

/// The checks of `world-builder walls-check` in one sweep: the tiles are
/// meshed once instead of once for each (Tenerife, 2026-12-27: the checks
/// at the end of the build took 77 minutes).
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_all(pkg: &WorldPackage) -> AllRules {
    sweep_log("begin");
    let passages = crate::passages::PassageSweep::new(pkg, None);
    sweep_log("passages found");
    let portals = crate::portal_rules::portal_sweep(pkg, None);
    let count = portals.as_ref().map_or(0, |p| p.1);
    let beside = std::sync::Mutex::default();
    let mut sweeps = vec![
        Sweep::walls(None),
        concrete_sweep(pkg, None),
        clear::clear_sweep(pkg, None),
    ];
    let has_beside = beside_sweep(pkg, &beside).map(|s| sweeps.push(s)).is_some();
    let has_portals = portals.is_some();
    sweeps.extend(portals.map(|p| p.0));
    let rest = passages.map(|(s, rest)| {
        sweeps.push(s);
        rest
    });
    sweep_log("prepared");
    let mut l = measure_each(pkg, &sweeps);
    sweep_log("swept");
    let passages = rest.map_or_else(Default::default, |r| {
        r.finish(pkg, None, l.pop().unwrap_or_default())
    });
    let portals = if has_portals {
        (l.pop().unwrap_or_default(), count)
    } else {
        Default::default()
    };
    if has_beside {
        l.pop();
    }
    let clear = clear::sorted(l.pop().unwrap_or_default());
    let concrete = l.pop().unwrap_or_default();
    AllRules {
        passages,
        portals,
        walls: l.pop().unwrap_or_default(),
        concrete,
        clear,
        beside: {
            drop(sweeps);
            let mut b = beside.into_inner().expect("a sweep's worker");
            b.sort_by_key(|s| s.lower);
            b
        },
    }
}

/// With `OCW_SWEEP_LOG` set: the time and the memory in use at each stage of
/// a sweep (Linux), to find what a large package needs.
#[cfg(not(target_arch = "wasm32"))]
pub fn sweep_log(what: &str) {
    if std::env::var_os("OCW_SWEEP_LOG").is_none() {
        return;
    }
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(std::time::Instant::now).elapsed();
    let mb = std::fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|s| s.split(' ').nth(1)?.parse::<u64>().ok())
        .map_or(0, |pages| pages * 4096 / 1_000_000);
    eprintln!("sweep {:.0} s, {mb} MB: {what}", t.as_secs_f64());
}

/// Meshes `pkg`'s tiles as both apps draw them, some rows at a time on all
/// cores, and runs each of `sweeps` on its tiles with their neighbours.
#[cfg(not(target_arch = "wasm32"))]
pub fn measure_each(pkg: &WorldPackage, sweeps: &[Sweep<'_>]) -> Vec<RuleReport> {
    measure_by(pkg, drawn::BATCH_TILES, sweeps)
}

/// [`measure_each`] with one detector.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn measure_with<'a>(
    pkg: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
    detect: impl Fn(&Ctx<'_>, Option<&PackageJunctions>, &mut Vec<RuleFinding>) + Sync + 'a,
) -> RuleReport {
    let mut l = measure_each(pkg, &[Sweep::new(tiles, detect)]);
    l.pop().unwrap_or_default()
}

/// So many tiles are meshed at once at least (whole rows), for each core.
#[cfg(not(target_arch = "wasm32"))]
const TILES_PER_CORE: usize = 4;
/// … but no more than this and a row: they are all in memory (a machine with
/// 32 cores had 220 of Black Forest north's, 5 GB).
#[cfg(not(target_arch = "wasm32"))]
const TILES_AT_ONCE: usize = 64;

/// [`measure_each`] with new junctions after every `batch` tiles (whole
/// rows).
#[cfg(not(target_arch = "wasm32"))]
fn measure_by(pkg: &WorldPackage, batch: usize, sweeps: &[Sweep<'_>]) -> Vec<RuleReport> {
    let size = f64::from(pkg.tile_size_m);
    let mut keys: Vec<TileKey> = (pkg.tiles.keys().copied())
        .filter(|k| sweeps.iter().any(|s| s.has(k)))
        .collect();
    keys.sort_by_key(|k| (k.z, k.x));
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut out: Vec<RuleReport> = sweeps.iter().map(|_| RuleReport::default()).collect();
    let mut meshed: HashMap<TileKey, TileRoads> = HashMap::new();
    let mut pj = PackageJunctions::new(pkg);
    let mut swept = 0;
    let mut from = 0;
    let total = keys.len();
    while from < keys.len() {
        // Whole rows, enough of them for all cores.
        let least = from
            + (TILES_PER_CORE * workers)
                .min(TILES_AT_ONCE)
                .min(batch)
                .max(1)
            - 1;
        let last = keys[least.min(keys.len() - 1)].z;
        let to = from + keys[from..].partition_point(|k| k.z <= last);
        let keys = &keys[from..to];
        from = to;
        meshed.retain(|k, _| k.z >= keys[0].z - 1);
        sweep_log(&format!("row {} ({from} of {total} tiles)", keys[0].z));
        if swept >= batch {
            // (The old one goes first.)
            drop(pj.take());
            pj = PackageJunctions::new(pkg);
            swept = 0;
        }
        swept += keys.len();
        let mut need: Vec<TileKey> = keys
            .iter()
            .flat_map(|k| around(*k))
            .filter(|k| !meshed.contains_key(k) && pkg.tiles.contains_key(k))
            .collect();
        need.sort_by_key(|k| (k.z, k.x));
        need.dedup();
        for (k, m) in on_cores(&need, workers, |k| (*k, tile_roads(pkg, pj.as_ref(), *k))) {
            meshed.insert(k, m);
        }
        let probe = |k: &TileKey| -> (f64, Vec<Vec<RuleFinding>>) {
            let Some(own) = meshed.get(k) else {
                return (0.0, sweeps.iter().map(|_| Vec::new()).collect());
            };
            let hood: Vec<&TileRoads> = around(*k).filter_map(|n| meshed.get(&n)).collect();
            let joints = Joints::new(hood.iter().flat_map(|t| t.strips.iter()));
            let o = k.origin(size);
            let keep = |q: Vec3| {
                let (x, z) = (f64::from(q.x) - o[0], f64::from(q.z) - o[1]);
                (0.0..size).contains(&x) && (0.0..size).contains(&z)
            };
            let c = Ctx {
                own,
                near: Near(hood.iter().map(|t| &t.index).collect()),
                joints: &joints,
                keep: &keep,
                key: *k,
            };
            let found = (sweeps.iter())
                .map(|s| {
                    let mut f = Vec::new();
                    if s.has(k) {
                        (s.detect)(&c, pj.as_ref(), &mut f);
                    }
                    f
                })
                .collect();
            let km = own
                .strips
                .iter()
                .map(|s| {
                    s.strip
                        .points
                        .windows(2)
                        .map(|w| f64::from(Vec3::from(w[0]).distance(Vec3::from(w[1]))))
                        .sum::<f64>()
                })
                .sum::<f64>()
                / 1000.0;
            (km, found)
        };
        for (k, (km, found)) in keys.iter().zip(on_cores(keys, workers, probe)) {
            for ((s, r), f) in sweeps.iter().zip(&mut out).zip(found) {
                if s.has(k) {
                    r.km += km;
                    r.tiles += 1;
                    r.findings.extend(f);
                }
            }
        }
    }
    out
}

/// The roads of `b` (another zone's package) as drawn near the tiles
/// `keys` of `a`, in `a`'s frame (their points converted through latitude
/// / longitude, heights as they are): the tiles of `b` whose middle falls
/// within one tile of one of `keys` (W2c (6): the barrier cut and the
/// rules see the other zone's roads at the border).
#[cfg(not(target_arch = "wasm32"))]
pub fn across_roads(a: &WorldPackage, b: &WorldPackage, keys: &[TileKey]) -> Tagged {
    let (pa, pb) = (a.projection(), b.projection());
    let (sa, sb) = (f64::from(a.tile_size_m), f64::from(b.tile_size_m));
    let want: BTreeSet<TileKey> = keys.iter().copied().collect();
    let to_a = |p: [f64; 2]| {
        let (lat, lon) = pb.unproject(p);
        pa.project(lat, lon)
    };
    let jb = PackageJunctions::new(b);
    let mut out = Tagged::default();
    for k in b.tiles.keys() {
        let o = k.origin(sb);
        let mid = to_a([o[0] + sb / 2.0, o[1] + sb / 2.0]);
        let ka = TileKey::containing(mid, sa);
        if !around(ka).any(|n| want.contains(&n)) {
            continue;
        }
        let t = tile_roads(b, jb.as_ref(), *k);
        for tri in &t.index.tris {
            let v = tri.v.map(|q| {
                let p = to_a([f64::from(q.x), f64::from(q.z)]);
                Vec3::new(p[0] as f32, q.y, p[1] as f32)
            });
            out.push(Tri { v, ..*tri });
        }
    }
    out
}

/// R4 across a UTM-zone border: every strip of `a` that ends where `a`
/// draws nothing more of it (a dead end in `a`) is followed up to
/// [`ZONE_REACH_M`] on into `b` (its points converted into `b`'s frame
/// through latitude / longitude); where `b` draws a road there, the gap
/// between the two (m) – or, where they meet, the step – is a
/// `road.holes.zone_border` finding of `a`.
#[cfg(not(target_arch = "wasm32"))]
pub fn zone_border(
    a: &WorldPackage,
    b: &WorldPackage,
    tiles: Option<&BTreeSet<TileKey>>,
) -> Vec<RuleFinding> {
    let (pa, pb) = (a.projection(), b.projection());
    let (sa, sb) = (f64::from(a.tile_size_m), f64::from(b.tile_size_m));
    let ja = PackageJunctions::new(a);
    let jb = PackageJunctions::new(b);
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let mut out = Vec::new();
    let mut a_tiles: HashMap<TileKey, TileRoads> = HashMap::new();
    let mut b_tiles: HashMap<TileKey, TileRoads> = HashMap::new();
    let to_b = |p: Vec2| -> Vec2 {
        let (lat, lon) = pa.unproject([f64::from(p.x), f64::from(p.y)]);
        let q = pb.project(lat, lon);
        Vec2::new(q[0] as f32, q[1] as f32)
    };
    // The tiles of `a` whose roads come within reach of `b`'s tiles.
    let mut keys: Vec<TileKey> = a
        .tiles
        .keys()
        .filter(|k| tiles.is_none_or(|t| t.contains(k)))
        .filter(|k| {
            let o = k.origin(sa);
            let corners = [
                [o[0], o[1]],
                [o[0] + sa, o[1]],
                [o[0], o[1] + sa],
                [o[0] + sa, o[1] + sa],
                [o[0] + sa / 2.0, o[1] + sa / 2.0],
            ];
            corners.iter().any(|c| {
                let q = to_b(Vec2::new(c[0] as f32, c[1] as f32));
                around(TileKey::containing([f64::from(q.x), f64::from(q.y)], sb))
                    .any(|n| b.tiles.contains_key(&n))
            })
        })
        .copied()
        .collect();
    keys.sort_by_key(|k| (k.z, k.x));
    for k in keys {
        for n in around(k) {
            if a.tiles.contains_key(&n) && !a_tiles.contains_key(&n) {
                a_tiles.insert(n, tile_roads(a, ja.as_ref(), n));
            }
        }
        let near_a = Near(
            around(k)
                .filter_map(|n| a_tiles.get(&n))
                .map(|t| &t.index)
                .collect(),
        );
        let Some(own) = a_tiles.get(&k) else { continue };
        let o = k.origin(sa);
        let in_tile = |q: Vec3| {
            let (x, z) = (f64::from(q.x) - o[0], f64::from(q.z) - o[1]);
            (0.0..sa).contains(&x) && (0.0..sa).contains(&z)
        };
        let mut found = Vec::new();
        for s in &own.strips {
            let p = &s.strip.points;
            let n = p.len();
            if n < 2 {
                continue;
            }
            for end in 0..2 {
                let (e, inner) = if end == 0 {
                    (Vec3::from(p[0]), Vec3::from(p[1]))
                } else {
                    (Vec3::from(p[n - 1]), Vec3::from(p[n - 2]))
                };
                if !in_tile(e) {
                    continue;
                }
                let dir = (e - inner).xz().normalize_or_zero();
                let y = e.y + lift;
                // The road's own grade at its end, carried on past it.
                let run = (e - inner).xz().length();
                let slope = if run > 1e-3 {
                    (e.y - inner.y) / run
                } else {
                    0.0
                };
                // Goes on in `a` (another strip, a junction surface, the
                // same road in the next tile)?
                let mut goes_on = false;
                near_a.each_at(e.xz() + dir * 0.3, |t, h| {
                    if t.kind == Kind::Surface as u8 && (h - y).abs() <= STEP_REACH_M {
                        goes_on = true;
                    }
                });
                if goes_on {
                    continue;
                }
                // Followed on into `b`.
                let steps = (ZONE_REACH_M / STEP_M) as i32;
                let mut hit: Option<(f32, f32)> = None;
                for i in 0..=steps {
                    let d = i as f32 * STEP_M;
                    let q = to_b(e.xz() + dir * (d - 0.1));
                    let tk = TileKey::containing([f64::from(q.x), f64::from(q.y)], sb);
                    if !b.tiles.contains_key(&tk) {
                        continue;
                    }
                    for nk in around(tk) {
                        if b.tiles.contains_key(&nk) && !b_tiles.contains_key(&nk) {
                            b_tiles.insert(nk, tile_roads(b, jb.as_ref(), nk));
                        }
                    }
                    let near_b = Near(
                        around(tk)
                            .filter_map(|n| b_tiles.get(&n))
                            .map(|t| &t.index)
                            .collect(),
                    );
                    let ye = y + slope * (d - 0.1);
                    let mut best: Option<f32> = None;
                    near_b.each_at(q, |t, h| {
                        if t.kind == Kind::Surface as u8
                            && (h - ye).abs() <= STEP_REACH_M
                            && best.is_none_or(|b| (h - ye).abs() < (b - ye).abs())
                        {
                            best = Some(h);
                        }
                    });
                    if let Some(h) = best {
                        hit = Some((d, h - ye));
                        break;
                    }
                }
                let Some((gap, dh)) = hit else { continue };
                let step = dh.abs();
                // The end rows (W2c (6)): the corners of a's end row
                // against those of the strip of b that ends there.
                let wedge = if gap <= STEP_M {
                    let q = to_b(e.xz());
                    // a's direction in b's metres.
                    let db = (to_b(e.xz() + dir) - q).normalize_or_zero();
                    let nb = Vec2::new(-db.y, db.x);
                    let right = Vec2::new(-dir.y, dir.x) * (s.strip.width_m / 2.0);
                    let ca = [to_b(e.xz() - right), to_b(e.xz() + right)];
                    let mut best: Option<f32> = None;
                    for t in b_tiles.values() {
                        for o in &t.strips {
                            let p = &o.strip.points;
                            let m = p.len();
                            if m < 2 {
                                continue;
                            }
                            for (end, inner) in [(p[0], p[1]), (p[m - 1], p[m - 2])] {
                                let (be, bi) = (Vec3::from(end).xz(), Vec3::from(inner).xz());
                                if be.distance(q) > ZONE_END_REACH_M {
                                    continue;
                                }
                                let d = (be - bi).normalize_or_zero();
                                let r = Vec2::new(-d.y, d.x) * (o.strip.width_m / 2.0);
                                let cb = [be - r, be + r];
                                // Each corner of a's row to the nearest of
                                // b's: across the road it may lie off
                                // (`lat`), along it the two corners must
                                // be equally far off (else the rows stand
                                // at an angle: a wedge).
                                let off: Vec<Vec2> = ca
                                    .iter()
                                    .map(|c| {
                                        let k = if c.distance(cb[0]) <= c.distance(cb[1]) {
                                            cb[0]
                                        } else {
                                            cb[1]
                                        };
                                        k - *c
                                    })
                                    .collect();
                                let lat = off.iter().map(|v| v.dot(nb).abs()).fold(0.0, f32::max);
                                let skew = (off[0].dot(db) - off[1].dot(db)).abs();
                                let w = lat.max(skew);
                                best = Some(best.map_or(w, |b: f32| b.min(w)));
                            }
                        }
                    }
                    best.unwrap_or(0.0)
                } else {
                    0.0
                };
                if gap > STEP_M || step > STEP_MIN_M || wedge > ZONE_ROW_TOL_M {
                    let at = Vec3::new(e.x, y, e.z);
                    found.push(RuleFinding {
                        key: "road.holes.zone_border",
                        at: [f64::from(at.x), f64::from(at.y), f64::from(at.z)],
                        value: gap,
                        samples: 1,
                        tile: k,
                        who: s.who,
                        other: None,
                        note: format!(
                            "the road stops {gap:.2} m short of its other zone's ({:.1} m² open), {step:.2} m step there, end rows {wedge:.2} m apart at the edges",
                            gap * s.strip.width_m
                        ),
                    });
                }
            }
        }
        out.extend(found);
        a_tiles.retain(|t, _| t.z >= k.z - 1);
    }
    out
}

#[cfg(test)]
mod ledge_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Picture (4): an island whose edge has a kerb on three sides only.
    #[test]
    fn an_island_with_a_side_without_kerb_is_open() {
        let mut m = MeshArrays::default();
        let code = crate::road_mesh::code_b(0, Kind::Kerb, 0);
        let band = |m: &mut MeshArrays, a: Vec2, b: Vec2| {
            let d = (b - a).normalize();
            let n = Vec2::new(-d.y, d.x) * 0.1;
            let base = m.positions.len() as u32;
            for q in [a - n, a + n, b + n, b - n] {
                m.positions.push([q.x, 0.1, q.y]);
                m.uvs_b.push([code, 0.0]);
            }
            // Both windings: one of them faces up.
            m.indices
                .extend([0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2].map(|i| base + i));
        };
        let sq = [
            Vec2::new(0.0, 0.0),
            Vec2::new(10.0, 0.0),
            Vec2::new(10.0, 10.0),
            Vec2::new(0.0, 10.0),
        ];
        for k in 0..3 {
            band(&mut m, sq[k], sq[k + 1]);
        }
        let mut t = Tagged::default();
        t.add(&m, |_| Who::Patch(1));
        let hole: Vec<[f64; 2]> = sq
            .iter()
            .map(|p| [f64::from(p.x), f64::from(p.y)])
            .collect();
        let (open, first, total) = open_edge(&Near(vec![&t]), &hole, 0.0);
        assert!((total - 40.0).abs() < 1e-3, "{total}");
        assert!((open - 10.0).abs() < 0.6, "{open}");
        assert!(first.is_some_and(|p| p.x < 0.5 && p.z > 0.0), "{first:?}");
        // Closed all round: none open.
        band(&mut m, sq[3], sq[0]);
        let mut t = Tagged::default();
        t.add(&m, |_| Who::Patch(1));
        let (open, _, _) = open_edge(&Near(vec![&t]), &hole, 0.0);
        assert!(open < 0.6, "{open}");
    }

    /// A road 20 m long along x (z −3 … 3) with a kerb along its z = 3
    /// edge from x = 0 to `len`, `k(x)` high.
    fn kerbed_road(len: f32, k: impl Fn(f32) -> f32) -> Tagged {
        let mut m = MeshArrays::default();
        let surf = crate::road_mesh::code_b(0, Kind::Surface, 0);
        let kerb = crate::road_mesh::code_b(0, Kind::Kerb, 0);
        let base = m.positions.len() as u32;
        for q in [[0.0, -3.0], [20.0, -3.0], [20.0, 3.0], [0.0, 3.0]] {
            m.positions.push([q[0], 0.0, q[1]]);
            m.uvs_b.push([surf, 0.0]);
        }
        m.indices
            .extend([0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2].map(|i| base + i));
        let n = (len / 0.5).round() as u32;
        let kb = m.positions.len() as u32;
        for i in 0..=n {
            let x = len * i as f32 / n as f32;
            for y in [0.0, k(x)] {
                m.positions.push([x, y, 3.0]);
                m.uvs_b.push([kerb, 0.0]);
            }
        }
        for i in 0..n {
            let (b0, t0, b1, t1) = (kb + 2 * i, kb + 2 * i + 1, kb + 2 * i + 2, kb + 2 * i + 3);
            m.indices.extend([b0, t0, b1, t0, t1, b1]);
        }
        let mut t = Tagged::default();
        t.add(&m, |_| Who::Edge(1));
        t
    }

    fn ends_of(t: &Tagged) -> Vec<KerbEnd> {
        kerb_ends_in(&Near(vec![t]), &|_| true, &|_, _, _| false)
    }

    /// R7 *kerbs run through* (W2c (3)): a kerb stopping at full height
    /// halfway along its road is one end in the open; one lowered to the
    /// road over its last 2 m, or one running to the road's end, none.
    #[test]
    fn a_kerb_ending_beside_the_road_is_an_open_end() {
        let e = ends_of(&kerbed_road(10.0, |_| 0.12));
        assert_eq!(e.len(), 1, "{e:?}");
        assert!((e[0].at.x - 10.0).abs() < 0.05, "{e:?}");
        assert!((e[0].height - 0.12).abs() < 1e-4);
        let dropped = ends_of(&kerbed_road(10.0, |x| {
            0.12 * ((10.0 - x) / 2.0).clamp(0.0, 1.0)
        }));
        assert!(dropped.is_empty(), "{dropped:?}");
        let through = ends_of(&kerbed_road(20.0, |_| 0.12));
        assert!(through.is_empty(), "{through:?}");
    }

    /// `crossing.twin` (W2c (4)): two zebras 4 m apart on touching,
    /// nearly parallel carriageways (members of one place, 17° apart, as
    /// Tenerife edges 44664 / 51655) are one footway's crossing painted
    /// twice; the arm meeting at a right angle, a place's other edge 8 m
    /// off and a road of another place are not.
    #[test]
    fn two_zebras_of_touching_carriageways_are_twins() {
        let z = |e: usize, x: f32, zz: f32, deg: f32, place: u32| DrawnZebra {
            who: Who::Edge(e as u32),
            at: Vec3::new(x, 0.0, zz),
            dir: Vec2::new(deg.to_radians().cos(), deg.to_radians().sin()),
            edges: vec![e],
            places: vec![place],
        };
        let mut roads = TileRoads::default();
        roads.index.zebras = vec![
            z(1, 10.0, 10.0, 0.0, 7),
            z(2, 10.5, 14.0, 17.0, 7),
            z(3, 14.0, 12.0, 90.0, 7),
            z(4, 10.0, 18.0, 0.0, 7),
            z(5, 9.0, 12.0, 0.0, 8),
        ];
        let joints = Joints::new(std::iter::empty());
        let c = Ctx {
            own: &roads,
            near: Near(vec![&roads.index]),
            joints: &joints,
            keep: &|_| true,
            key: TileKey { x: 0, z: 0 },
        };
        let mut f = Vec::new();
        twin_zebras(&c, &mut f);
        assert_eq!(f.len(), 2, "{f:#?}");
        assert!(f.iter().all(|f| f.key == "crossing.twin"));
        // 1 – 2 (4 m, 17°) and 2 – 4 (4 m apart, 17°); not 1 – 4 (8 m).
        let pairs: Vec<(Who, Option<Who>)> = f.iter().map(|f| (f.who, f.other)).collect();
        assert!(
            pairs.contains(&(Who::Edge(1), Some(Who::Edge(2)))),
            "{pairs:?}"
        );
        assert!(
            pairs.contains(&(Who::Edge(4), Some(Who::Edge(2))))
                || pairs.contains(&(Who::Edge(2), Some(Who::Edge(4)))),
            "{pairs:?}"
        );
        assert!((f[0].value - 4.03).abs() < 0.05, "{}", f[0].value);
    }

    /// A flat square surface `who` from (0, 0) to (`size`, `size`) at `y`.
    fn surface(t: &mut Tagged, who: Who, size: f32, y: f32) {
        let v = |x: f32, z: f32| Vec3::new(x, y, z);
        // Up-facing (counter-clockwise seen from above: +y).
        for tri in [
            [v(0.0, 0.0), v(0.0, size), v(size, size)],
            [v(0.0, 0.0), v(size, size), v(size, 0.0)],
        ] {
            t.push(Tri {
                v: tri,
                who,
                kind: Kind::Surface as u8,
            });
        }
    }

    /// The walls of `t` on a road (`wall.on_road`).
    fn walls_of(t: &Tagged) -> Vec<RuleFinding> {
        let mut index = Tagged::default();
        for tri in &t.tris {
            index.push(*tri);
        }
        let roads = TileRoads {
            index,
            ..Default::default()
        };
        let joints = Joints::new(std::iter::empty());
        let c = Ctx {
            own: &roads,
            near: Near(vec![&roads.index]),
            joints: &joints,
            keep: &|_| true,
            key: TileKey { x: 0, z: 0 },
        };
        let mut f = Vec::new();
        walls(&c, &mut f);
        f
    }

    /// Decision 2026-12-20 (no wall on a road surface, `walls-check`): a
    /// road's retaining wall standing 0.2 – 1.2 m high across another
    /// road's carriageway is a wall on the road; the same wall under a
    /// third road's surface (hidden between the two, the upper one ridden)
    /// is not; nor one lower than 0.15 m (a step) or on its own road's
    /// surface.
    #[test]
    fn a_wall_on_a_road_counts_unless_another_road_covers_it() {
        let wall = |t: &mut Tagged, who: Who, lo: f32, hi: f32| {
            let (a, b) = (Vec3::new(5.0, lo, 2.0), Vec3::new(5.0, lo, 8.0));
            let (c, d) = (Vec3::new(5.0, hi, 8.0), Vec3::new(5.0, hi, 2.0));
            for tri in [[a, b, c], [a, c, d]] {
                t.push(Tri {
                    v: tri,
                    who,
                    kind: Kind::Wall as u8,
                });
            }
        };
        let mut t = Tagged::default();
        surface(&mut t, Who::Edge(1), 10.0, 0.0);
        wall(&mut t, Who::Edge(0), 0.2, 1.2);
        let f = walls_of(&t);
        assert_eq!(f.len(), 1, "{f:#?}");
        assert_eq!(f[0].key, "wall.on_road");
        assert_eq!((f[0].who, f[0].other), (Who::Edge(0), Some(Who::Edge(1))));
        assert!((f[0].value - 6.0).abs() < 0.6, "{}", f[0].value);
        // Covered by a third road's surface at the wall's top.
        let mut covered = Tagged::default();
        surface(&mut covered, Who::Edge(1), 10.0, 0.0);
        wall(&mut covered, Who::Edge(0), 0.2, 1.2);
        surface(&mut covered, Who::Edge(2), 10.0, 1.2);
        assert!(walls_of(&covered).is_empty());
        // A step, not a wall: 0.1 m high.
        let mut step = Tagged::default();
        surface(&mut step, Who::Edge(1), 10.0, 0.0);
        wall(&mut step, Who::Edge(0), 0.0, 0.1);
        assert!(walls_of(&step).is_empty());
        // Its own road's surface.
        let mut own = Tagged::default();
        surface(&mut own, Who::Edge(0), 10.0, 0.0);
        wall(&mut own, Who::Edge(0), 0.2, 1.2);
        assert!(walls_of(&own).is_empty());
    }

    #[test]
    fn outline_spikes_and_notches() {
        // A square 10 m (its corners on mouth lines) with a spike out of
        // its top side and two arms whose mouths are 0.5 m apart on the
        // right.
        let pts: Vec<([f64; 2], Option<usize>)> = vec![
            ([0.0, 0.0], Some(0)),
            ([4.0, 0.0], Some(0)),
            ([10.0, 0.0], Some(1)),
            ([10.0, 4.0], Some(1)),
            ([10.0, 4.5], Some(2)),
            ([10.0, 10.0], Some(2)),
            ([5.5, 10.0], None),
            ([5.0, 14.0], None),
            ([4.5, 10.0], None),
            ([0.0, 10.0], Some(3)),
        ];
        let (spikes, notches) = outline_faults(&pts);
        assert!(spikes.iter().any(|s| s.0 == 7 && s.1 > 150.0), "{spikes:?}");
        assert_eq!(notches.len(), 1, "{notches:?}");
        assert_eq!(notches[0].0, 3);
        assert!((notches[0].1 - 0.5).abs() < 1e-4);
        // A rounded outline: no spike, no notch.
        let round: Vec<([f64; 2], Option<usize>)> = (0..36)
            .map(|k| {
                let a = f64::from(k) * 10f64.to_radians();
                ([10.0 * a.cos(), 10.0 * a.sin()], None)
            })
            .collect();
        let (s, n) = outline_faults(&round);
        assert!(s.is_empty() && n.is_empty());
    }
}
