//! The junctions stored in a package (spec §4.7 *Junction sections*,
//! §4.8.8 J2): two optional, additive sections. Older readers skip their
//! tags; a newer layout, or one made for another road graph, is ignored
//! and the junctions are computed from the graph as before (J1), with the
//! same result.
//!
//! **`JNCT` – the junction rules and patch outlines**, so the loader
//! searches nothing (which vertices have a patch or a mitre, the arms'
//! mouths, the outline points):
//!
//! ```text
//! layout version: u8 (6 since W2c (2b-3): layout 5 followed by the
//!   places, `super::place`, written only when there are places; 5 since J9: clusters no star-shaped outline holds
//!   drawn as one simple polygon, mouths out to the room a far end without
//!   a junction surface leaves; 4 since J8: a junction's arm runs on past a plain
//!   way split that squeezed it, the mouths lie out for their corners'
//!   radius along the real edge lines; 3 since J7: paths along a road are drawn as a band
//!   of its side and take no part in the junctions; 2 since J3: the side
//!   roads' corners, 4.8.8 Q6 (d), change the drawn surface and clusters
//!   came; older layouts are ignored)
//! flags: u8 (bit 0: the profiles are reconciled with the patches and the
//!   terrain is settled under them in the package – J2; the renderer then
//!   leaves the terrain as it is)
//! graph fingerprint: u64 (RoadGraph::fingerprint of the GRPH section)
//! vertex count: u32
//! rule count: u32, then per rule (by growing vertex):
//!   record length: u16 (the bytes after it; readers skip unknown bytes
//!     at a record's end)
//!   vertex: u32
//!   kind: u8 (0 patch, 1 mitre, 2 cluster patch, 3 cluster member;
//!     records of unknown kinds are skipped)
//!   patch and cluster patch:
//!     arm count: u8, per arm (by polar angle): edge u32, flags u8 (bit 0:
//!       the edge's `from` end is here), mouth m: f64 (from its vertex),
//!       along: f64 (the strip's along coordinate at the mouth)
//!     outline count: u16, per point: dx, dz f32 (from the patch's centre:
//!       the vertex, a cluster's centroid), mouth arm u8 (255: none)
//!   cluster patch (J3, at its first vertex) also: member count u8,
//!     members u32 (growing, the first this record's; J8: a junction
//!     whose arms run on past way splits first, then those splits),
//!     inner edge count u8, inner edges u32 (inside the patch, no strip),
//!     run-on count u8, the members that are such way splits u32 (J8; the
//!     patch's centre is the centroid of the other members)
//!   cluster member: the first member u32 (its patch is that one's)
//!   patch and cluster patch, last (W2, spec 4.8.10; older readers skip
//!     it): plan u8 (bit 0: the road surface plan made this surface where
//!     J1 – J9 gave the junction none – an outline that need only be a
//!     simple polygon, meshed by constrained triangulation)
//!   patch and cluster patch, after that (W2b, spec 4.8.10; written only
//!     where the surface has holes, older readers skip it): the marker
//!     u8 `H`, hole count u8,
//!     per hole: point count u16, per point dx, dz f32 (from the patch's
//!     centre, counter-clockwise) – a roundabout's central island
//! ```
//!
//! Flags bit 1 (W2): made with the road surface plan – every junction that
//! needs a surface has one. Layout 5 stays: the plan's surfaces are
//! records like the others (their arms and outline), so readers of layout 5
//! draw and ride them as they are.
//!
//! Vertices without a record have no junction surface (the overlapping
//! strips of before). Mitres store only their kind: they are cheap.
//!
//! **`RDGE` – the edge of every road strip**, replacing the renderer's
//! geometric matching:
//!
//! ```text
//! layout version: u8 (1)
//! graph fingerprint: u64
//! tile count: u32, then per tile (by key): x, z i32, strip count u32,
//!   per strip in the tile's order: edge index u32 (u32::MAX: none)
//! ```
//!
//! A tile whose strip count differs from the tile's strips is ignored
//! (matched by geometry).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use super::records::{Names, Rules, StoredPlaces};
use super::{JunctionSet, VertexRule};
use crate::graph::RoadGraph;
use crate::package::{Bytes, TileKey};

pub const JUNCTIONS_TAG: &[u8; 4] = b"JNCT";
pub const STRIP_EDGES_TAG: &[u8; 4] = b"RDGE";
/// 5 (J9, 4.8.8 Rule): a cluster no star-shaped outline holds is one
/// patch with a simple outline, an arm whose edge's far end has no junction
/// surface may take the room it leaves (a layout 4 section has their own
/// patches and the mouths at their shares). 4 (J8, 4.8.8 Rule): a junction's arm runs on past a plain way split
/// that squeezed it (a cluster patch's record lists those splits) and the
/// mouths lie out for their corners' radius (a layout 3 section has the
/// squeezed mouths). 3 (J7, 4.8.8 Rule): paths along a road take no part in the junctions
/// (a layout 2 section has their mouths, where the renderer now draws a
/// band of the road's side). 2 (J3, 4.8.8 Q6 (d)): the side roads' corners
/// change the drawn surface (a layout 1 section was made for J2's) and
/// clusters (kinds 2 and 3).
const JUNCTIONS_VERSION: u8 = 5;
/// 6 (W2c (2b-3), spec 4.8.10): layout 5 and the places after the rules
/// ([`super::place`]); written only when there are places, so a package
/// without them stays layout 5 for older readers.
const JUNCTIONS_VERSION_PLACES: u8 = 6;
const STRIP_EDGES_VERSION: u8 = 1;
/// `JNCT` flag: profiles reconciled, terrain settled (J2).
pub const FLAG_SETTLED: u8 = 1;
/// `JNCT` flag: made with the road surface plan (spec 4.8.10 W2) – every
/// junction that needs a surface has one; a vertex without a record needs
/// none (a straight way split) or the plan check listed it.
pub const FLAG_PLAN: u8 = 2;
/// The marker before a patch record's holes (W2b).
const HOLES_MARK: u8 = b'H';
/// The marker before a patch record's painted islands (W2c (2)), after
/// its holes.
const PAINTED_MARK: u8 = b'P';

/// One arm of a stored patch.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredArm {
    pub edge: u32,
    pub at_from: bool,
    pub mouth_m: f64,
    pub along: f64,
}

/// One outline point of a stored patch.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StoredPoint {
    /// Offset from the vertex (x, z).
    pub d: [f32; 2],
    /// On the mouth of this arm.
    pub mouth: Option<u8>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredPatch {
    pub arms: Vec<StoredArm>,
    pub outline: Vec<StoredPoint>,
    /// A cluster's vertices (its first is the record's) and the edges
    /// inside it (J3); empty for one vertex.
    pub members: Vec<u32>,
    pub inner: Vec<u32>,
    /// The members that are way splits its arms run on past (J8; growing).
    pub run_on: Vec<u32>,
    /// Made by the road surface plan (spec 4.8.10 W2) where J1 – J9 gave
    /// the junction none (the record's trailing `plan` byte).
    pub by_plan: bool,
    /// Holes in the surface (W2b: a roundabout's central island), each a
    /// loop of offsets from the patch's centre (counter-clockwise).
    pub holes: Vec<Vec<[f32; 2]>>,
    /// Painted islands (spec 4.8.10 R11, W2c (2)): islands narrower than a
    /// metre, paved over (loops of offsets from the patch's centre).
    pub painted: Vec<Vec<[f32; 2]>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum StoredRule {
    Patch(StoredPatch),
    Mitre,
    /// A cluster's other vertex: the patch is that of its first member.
    Member(u32),
}

/// The stored junction rules (section `JNCT`).
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionIndex {
    pub flags: u8,
    pub fingerprint: u64,
    pub vertex_count: u32,
    /// By growing vertex.
    pub rules: Rules,
    /// The places (spec 4.8.10 W2c (2b-3); layout 6, empty in layout 5).
    pub places: StoredPlaces,
}

impl JunctionIndex {
    /// The rules of every vertex of `g` as `set` makes them (`set` made for
    /// `g`), with `flags`.
    pub fn of_set(g: &RoadGraph, set: &JunctionSet, flags: u8) -> Self {
        let rules = (0..g.vertices.len())
            .filter_map(|v| Some((v as u32, stored_rule(v, set.rule(g, v)?))))
            .collect();
        Self::with_rules(g, flags, rules)
    }

    /// [`JunctionIndex::of_set`] block by block
    /// ([`JunctionSet::for_each_block`]): the set forgets its patches after
    /// each block, so the region's junctions never sit in memory at once
    /// (spec 4.7 *The roads pass keeps no junction meshes*). The same index.
    pub fn of_set_by_blocks(g: &RoadGraph, set: &mut JunctionSet, flags: u8, block_m: f64) -> Self {
        let mut rules = Vec::new();
        set.for_each_block(g, block_m, |set, v| {
            if let Some(rule) = set.rule(g, v) {
                rules.push((v as u32, stored_rule(v, rule)));
            }
        });
        rules.sort_by_key(|r| r.0);
        Self::with_rules(g, flags, rules)
    }

    fn with_rules(g: &RoadGraph, flags: u8, rules: Vec<(u32, StoredRule)>) -> Self {
        Self {
            flags,
            fingerprint: g.fingerprint(),
            vertex_count: g.vertices.len() as u32,
            rules: rules.into(),
            places: Default::default(),
        }
    }

    /// Made for this graph.
    pub fn fits(&self, g: &RoadGraph) -> bool {
        self.vertex_count as usize == g.vertices.len() && self.fingerprint == g.fingerprint()
    }

    /// The rule stored for vertex `v` (`None`: no junction surface).
    pub fn get(&self, v: u32) -> Option<Cow<'_, StoredRule>> {
        Some(match self.rules.find(v)? {
            Cow::Borrowed(r) => Cow::Borrowed(&r.1),
            Cow::Owned(r) => Cow::Owned(r.1),
        })
    }

    /// The profiles are reconciled and the terrain settled (J2).
    pub fn settled(&self) -> bool {
        self.flags & FLAG_SETTLED != 0
    }

    /// Made with the road surface plan (spec 4.8.10 W2).
    pub fn planned(&self) -> bool {
        self.flags & FLAG_PLAN != 0
    }

    pub fn patches(&self) -> usize {
        self.rules
            .iter()
            .filter(|r| matches!(&r.1, StoredRule::Patch(_)))
            .count()
    }
}

/// The stored form of vertex `v`'s rule.
fn stored_rule(v: usize, rule: &VertexRule) -> StoredRule {
    match rule {
        VertexRule::Mitre(_) => StoredRule::Mitre,
        VertexRule::Patch(p) if !p.is_at(v) => StoredRule::Member(p.vertex),
        VertexRule::Patch(p) => {
            // Offsets from the patch's centre (a cluster's centroid).
            let c = [p.centre[0], p.centre[2]];
            let cluster = p.members.len() > 1;
            StoredRule::Patch(StoredPatch {
                members: if cluster {
                    p.members.clone()
                } else {
                    Vec::new()
                },
                inner: p.inner.iter().map(|&e| e as u32).collect(),
                run_on: p.run_on.clone(),
                arms: p
                    .arms
                    .iter()
                    .map(|a| StoredArm {
                        edge: a.edge as u32,
                        at_from: a.at_from,
                        mouth_m: a.mouth_m,
                        along: a.along,
                    })
                    .collect(),
                outline: p
                    .outline
                    .iter()
                    .map(|o| StoredPoint {
                        d: [(o.p[0] - c[0]) as f32, (o.p[2] - c[1]) as f32],
                        mouth: o.mouth.map(|m| m as u8),
                    })
                    .collect(),
                by_plan: p.by_plan,
                holes: p
                    .holes
                    .iter()
                    .map(|h| {
                        h.iter()
                            .map(|q| [(q[0] - c[0]) as f32, (q[1] - c[1]) as f32])
                            .collect()
                    })
                    .collect(),
                painted: p
                    .painted
                    .iter()
                    .map(|h| {
                        h.iter()
                            .map(|q| [(q[0] - c[0]) as f32, (q[1] - c[1]) as f32])
                            .collect()
                    })
                    .collect(),
            })
        }
    }
}

/// The edge of each road strip, per tile (section `RDGE`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StripEdges {
    pub fingerprint: u64,
    pub tiles: BTreeMap<TileKey, Vec<u32>>,
}

/// No edge.
pub const NO_EDGE: u32 = u32::MAX;

impl StripEdges {
    /// The edges of tile `key`'s strips if stored for `count` strips.
    pub fn tile(&self, key: TileKey, count: usize) -> Option<&[u32]> {
        self.tiles
            .get(&key)
            .filter(|v| v.len() == count)
            .map(Vec::as_slice)
    }
}

/// Both junction sections of a package (`None` fields: not there, or of a
/// layout this reader does not know).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JunctionData {
    pub index: Option<Arc<JunctionIndex>>,
    pub strip_edges: Option<StripEdges>,
    /// Section `JMRB` (J3): the vertices OSM tags `highway=mini_roundabout`.
    pub mini_roundabouts: Option<MiniRoundabouts>,
    /// Not a section: the vertex keys of the graph these records were
    /// joined onto from `OCWBLK03` blocks (spec 4.7.5 E1) – what the wire
    /// names its junctions by; [`crate::RoadNetwork::with_package_junctions`]
    /// gives them to the network. `None` for a package or an `OCWBLK02` zone.
    pub wire: Option<Arc<crate::grid::part::WireNumbering>>,
}

pub const MINI_ROUNDABOUTS_TAG: &[u8; 4] = b"JMRB";
const MINI_ROUNDABOUTS_VERSION: u8 = 1;

/// The mini-roundabouts of a package (section `JMRB`, J3; 4.8.8 *Built
/// (J3)*): the graph vertices OSM tags `highway=mini_roundabout`, where
/// the renderer paints a disc on the junction surface. Small, so streamed
/// with the base too.
///
/// ```text
/// layout version: u8 (1)
/// vertex count: u32 (of the graph it was made for)
/// count: u32, then the vertices u32 (growing)
/// ```
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MiniRoundabouts {
    pub vertex_count: u32,
    pub vertices: Vec<u32>,
}

impl MiniRoundabouts {
    /// Made for `g` (its vertices; the profiles may have changed since).
    pub fn fits(&self, g: &RoadGraph) -> bool {
        self.vertex_count as usize == g.vertices.len()
    }

    pub fn contains(&self, v: u32) -> bool {
        self.vertices.binary_search(&v).is_ok()
    }
}

pub fn write_mini_roundabouts(m: &MiniRoundabouts, b: &mut Vec<u8>) {
    b.push(MINI_ROUNDABOUTS_VERSION);
    b.extend(m.vertex_count.to_le_bytes());
    b.extend((m.vertices.len() as u32).to_le_bytes());
    for v in &m.vertices {
        b.extend(v.to_le_bytes());
    }
}

pub fn read_mini_roundabouts(payload: &[u8]) -> Result<MiniRoundabouts, String> {
    let mut r = Bytes::new(payload);
    let version = r.u8()?;
    if version != MINI_ROUNDABOUTS_VERSION {
        return Err(format!("mini-roundabouts layout {version} not supported"));
    }
    let vertex_count = r.u32()?;
    let n = r.u32()? as usize;
    let mut vertices = Vec::with_capacity(n.min(payload.len() / 4));
    for _ in 0..n {
        vertices.push(r.u32()?);
    }
    if vertices.windows(2).any(|w| w[1] <= w[0]) {
        return Err("mini-roundabouts out of order".into());
    }
    r.finish("mini-roundabouts section")?;
    Ok(MiniRoundabouts {
        vertex_count,
        vertices,
    })
}

impl JunctionData {
    /// The index if it was made for `g`.
    pub fn index_for(&self, g: &RoadGraph) -> Option<Arc<JunctionIndex>> {
        self.index.clone().filter(|i| i.fits(g))
    }

    /// The mini-roundabouts if they were made for `g`.
    pub fn mini_roundabouts_for(&self, g: &RoadGraph) -> Option<&MiniRoundabouts> {
        self.mini_roundabouts.as_ref().filter(|m| m.fits(g))
    }

    /// The strip edges if they were made for `g`.
    pub fn strip_edges_for(&self, g: &RoadGraph) -> Option<&StripEdges> {
        self.strip_edges
            .as_ref()
            .filter(|s| s.fingerprint == g.fingerprint())
    }
}

/// Strips are matched to an edge whose polyline passes this close (m).
const MATCH_M: f64 = 0.2;
/// Grid cell for the matching (m).
const CELL_M: f64 = 20.0;
/// A tile's strips reach this far into the next tile (one point, ≤ 5 m).
pub const TILE_REACH_M: f64 = 6.0;

/// The edges that may have strips in each tile of `size` metres (by their
/// bounding box, tunnels left out: they have no strips).
pub fn tile_edges(g: &RoadGraph, size: f64) -> std::collections::HashMap<TileKey, Vec<u32>> {
    edges_by_tile(g, size, false)
}

/// The tunnel edges near each tile: their open and gallery stretches are
/// drawn as road there ([`crate::tunnels::surface_strips_of`]).
pub fn tunnel_tiles(g: &RoadGraph, size: f64) -> std::collections::HashMap<TileKey, Vec<u32>> {
    edges_by_tile(g, size, true)
}

fn edges_by_tile(
    g: &RoadGraph,
    size: f64,
    tunnels: bool,
) -> std::collections::HashMap<TileKey, Vec<u32>> {
    let mut out: std::collections::HashMap<TileKey, Vec<u32>> = Default::default();
    for (ei, e) in g.edges.iter().enumerate() {
        if e.tunnel != tunnels || e.points.is_empty() {
            continue;
        }
        let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
        for p in &e.points {
            lo = [lo[0].min(p[0]), lo[1].min(p[1])];
            hi = [hi[0].max(p[0]), hi[1].max(p[1])];
        }
        let a = TileKey::containing([lo[0] - TILE_REACH_M, lo[1] - TILE_REACH_M], size);
        let b = TileKey::containing([hi[0] + TILE_REACH_M, hi[1] + TILE_REACH_M], size);
        for x in a.x..=b.x {
            for z in a.z..=b.z {
                out.entry(TileKey { x, z }).or_default().push(ei as u32);
            }
        }
    }
    out
}

/// The middle of a strip's middle segment.
fn strip_middle(s: &crate::package::RoadStrip) -> Option<[f64; 2]> {
    let m = s.points.len().checked_sub(2)? / 2;
    let (a, b) = (s.points[m], s.points[m + 1]);
    Some([f64::from(a[0] + b[0]) / 2.0, f64::from(a[2] + b[2]) / 2.0])
}

/// The distance of `p` from the segment `a` – `b`.
fn dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let l2 = ab[0] * ab[0] + ab[1] * ab[1];
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    super::len(a[0] + ab[0] * t - p[0], a[1] + ab[1] * t - p[1])
}

/// The strips' stored edges, each that its strip does not lie on matched
/// anew: a road that leaves a grid block and comes back is two edges there,
/// and the tile files of the published grids name the first for both.
pub fn checked_strips(
    g: &RoadGraph,
    edges: &[u32],
    strips: &[crate::package::RoadStrip],
    stored: &[u32],
) -> Vec<Option<usize>> {
    strips
        .iter()
        .zip(stored)
        .map(|(s, &e)| {
            let e = (e != NO_EDGE && (e as usize) < g.edges.len()).then_some(e as usize)?;
            let on = strip_middle(s).is_none_or(|p| {
                let mut w = g.edges[e].points.windows(2);
                w.any(|w| dist(p, w[0], w[1]) < MATCH_M)
            });
            if on {
                return Some(e);
            }
            match_strips(g, edges, std::slice::from_ref(s))[0].or(Some(e))
        })
        .collect()
}

/// The edge of each strip among `edges` (`None`: unmatched): the edge whose
/// polyline passes within [`MATCH_M`] of the strip's middle (its points lie
/// on the edge's polyline).
pub fn match_strips(
    g: &RoadGraph,
    edges: &[u32],
    strips: &[crate::package::RoadStrip],
) -> Vec<Option<usize>> {
    let k = |x: f64| (x / CELL_M).floor() as i32;
    let mut grid: std::collections::HashMap<(i32, i32), Vec<(u32, u32)>> = Default::default();
    for &ei in edges {
        let e = &g.edges[ei as usize];
        for (si, w) in e.points.windows(2).enumerate() {
            let (lo, hi) = (
                [w[0][0].min(w[1][0]), w[0][1].min(w[1][1])],
                [w[0][0].max(w[1][0]), w[0][1].max(w[1][1])],
            );
            for x in k(lo[0])..=k(hi[0]) {
                for z in k(lo[1])..=k(hi[1]) {
                    grid.entry((x, z)).or_default().push((ei, si as u32));
                }
            }
        }
    }
    strips
        .iter()
        .map(|s| {
            let mid = strip_middle(s)?;
            let mut best: Option<(usize, f64)> = None;
            for &(ei, si) in grid.get(&(k(mid[0]), k(mid[1]))).into_iter().flatten() {
                let w = &g.edges[ei as usize].points[si as usize..si as usize + 2];
                let d = dist(mid, w[0], w[1]);
                if best.is_none_or(|b| d < b.1) {
                    best = Some((ei as usize, d));
                }
            }
            best.filter(|b| b.1 < MATCH_M).map(|b| b.0)
        })
        .collect()
}

/// The edge of every strip of `pkg`'s tiles, matched by geometry (what the
/// renderer did before `RDGE`), for the graph `g`.
pub fn strip_edges_of(pkg: &crate::package::WorldPackage, g: &RoadGraph) -> StripEdges {
    let by_tile = tile_edges(g, f64::from(pkg.tile_size_m));
    let tiles = pkg
        .tiles
        .iter()
        .map(|(key, t)| {
            let edges = by_tile.get(key).map_or(&[][..], Vec::as_slice);
            let m = match_strips(g, edges, &t.roads)
                .into_iter()
                .map(|e| e.map_or(NO_EDGE, |e| e as u32))
                .collect();
            (*key, m)
        })
        .collect();
    StripEdges {
        fingerprint: g.fingerprint(),
        tiles,
    }
}

pub fn write_junctions(i: &JunctionIndex, b: &mut Vec<u8>) {
    b.push(if i.places.is_empty() {
        JUNCTIONS_VERSION
    } else {
        JUNCTIONS_VERSION_PLACES
    });
    b.push(i.flags);
    b.extend(i.fingerprint.to_le_bytes());
    b.extend(i.vertex_count.to_le_bytes());
    b.extend((i.rules.len() as u32).to_le_bytes());
    for rule in i.rules.iter() {
        let (v, rule) = &*rule;
        let mut r = Vec::new();
        r.extend(v.to_le_bytes());
        match rule {
            StoredRule::Mitre => r.push(1),
            StoredRule::Member(first) => {
                r.push(3);
                r.extend(first.to_le_bytes());
            }
            StoredRule::Patch(p) => {
                r.push(if p.members.len() > 1 { 2 } else { 0 });
                r.push(p.arms.len() as u8);
                for a in &p.arms {
                    r.extend(a.edge.to_le_bytes());
                    r.push(u8::from(a.at_from));
                    r.extend(a.mouth_m.to_le_bytes());
                    r.extend(a.along.to_le_bytes());
                }
                r.extend((p.outline.len() as u16).to_le_bytes());
                for o in &p.outline {
                    r.extend(o.d[0].to_le_bytes());
                    r.extend(o.d[1].to_le_bytes());
                    r.push(o.mouth.unwrap_or(255));
                }
                if p.members.len() > 1 {
                    r.push(p.members.len() as u8);
                    for m in &p.members {
                        r.extend(m.to_le_bytes());
                    }
                    r.push(p.inner.len() as u8);
                    for e in &p.inner {
                        r.extend(e.to_le_bytes());
                    }
                    r.push(p.run_on.len() as u8);
                    for w in &p.run_on {
                        r.extend(w.to_le_bytes());
                    }
                }
                // W2's field (older readers skip it): bit 0 the plan made it.
                r.push(u8::from(p.by_plan));
                // W2b's (older readers skip it): the holes; W2c (2)'s
                // after them (written with the holes' block, empty or
                // not): the painted islands.
                let loops = |r: &mut Vec<u8>, mark: u8, l: &[Vec<[f32; 2]>]| {
                    r.push(mark);
                    r.push(l.len() as u8);
                    for h in l {
                        r.extend((h.len() as u16).to_le_bytes());
                        for q in h {
                            r.extend(q[0].to_le_bytes());
                            r.extend(q[1].to_le_bytes());
                        }
                    }
                };
                if !p.holes.is_empty() || !p.painted.is_empty() {
                    loops(&mut r, HOLES_MARK, &p.holes);
                }
                if !p.painted.is_empty() {
                    loops(&mut r, PAINTED_MARK, &p.painted);
                }
            }
        }
        b.extend((r.len() as u16).to_le_bytes());
        b.extend(r);
    }
    if !i.places.is_empty() {
        super::place::write_places(&i.places, b);
    }
}

pub fn read_junctions(payload: &[u8]) -> Result<JunctionIndex, String> {
    let mut r = Bytes::new(payload);
    let version = r.u8()?;
    if version != JUNCTIONS_VERSION && version != JUNCTIONS_VERSION_PLACES {
        return Err(format!("junctions layout {version} not supported"));
    }
    let flags = r.u8()?;
    let fingerprint = r.u64()?;
    let vertex_count = r.u32()?;
    let count = r.u32()? as usize;
    // Each record is decoded once to check it; kept are the bytes (spec
    // 10G *Where a phone's memory goes*).
    let mut rules = Vec::with_capacity(count.min(payload.len() / 6 + 1));
    let mut last: Option<u32> = None;
    for _ in 0..count {
        let len = u16::from_le_bytes(r.arr()?);
        let at = r.position() as u32;
        let rec = r.take(usize::from(len))?;
        let v = Bytes::new(rec).u32()?;
        if last.is_some_and(|l| v <= l) {
            return Err("junction records out of order".into());
        }
        last = Some(v);
        if read_rule(rec)?.is_some() {
            rules.push((at, u32::from(len)));
        }
    }
    let places = if version == JUNCTIONS_VERSION_PLACES {
        super::place::read_places(&mut r)?
    } else {
        Vec::new()
    };
    r.finish("junctions section")?;
    let bytes = Arc::new(payload.to_vec());
    Ok(JunctionIndex {
        flags,
        fingerprint,
        vertex_count,
        rules: Rules::packed(bytes.clone(), rules),
        places: StoredPlaces::packed(bytes, places),
    })
}

/// The rule in the record `rec` (without its length), with its vertex;
/// `None`: of a kind from a newer builder.
pub(super) fn read_rule(rec: &[u8]) -> Result<Option<(u32, StoredRule)>, String> {
    let mut q = Bytes::new(rec);
    let v = q.u32()?;
    let rule = match q.u8()? {
        1 => StoredRule::Mitre,
        3 => StoredRule::Member(q.u32()?),
        kind @ (0 | 2) => {
            let n = q.u8()? as usize;
            let mut arms = Vec::with_capacity(n);
            for _ in 0..n {
                arms.push(StoredArm {
                    edge: q.u32()?,
                    at_from: q.u8()? & 1 != 0,
                    mouth_m: q.f64()?,
                    along: q.f64()?,
                });
            }
            let m = u16::from_le_bytes(q.arr()?) as usize;
            let mut outline = Vec::with_capacity(m);
            for _ in 0..m {
                let d = [q.f32()?, q.f32()?];
                let mouth = match q.u8()? {
                    255 => None,
                    k if (k as usize) < n => Some(k),
                    _ => return Err("junction outline names no arm".into()),
                };
                outline.push(StoredPoint { d, mouth });
            }
            let (mut members, mut inner, mut run_on) = (Vec::new(), Vec::new(), Vec::new());
            if kind == 2 {
                for _ in 0..q.u8()? {
                    members.push(q.u32()?);
                }
                for _ in 0..q.u8()? {
                    inner.push(q.u32()?);
                }
                for _ in 0..q.u8()? {
                    run_on.push(q.u32()?);
                }
                if members.first() != Some(&v) {
                    return Err("junction cluster without its vertex".into());
                }
            }
            // W2 (spec 4.8.10): the trailing `plan` byte, where written.
            let by_plan = q.u8().is_ok_and(|b| b & 1 != 0);
            // W2b: the holes, where written (after their marker; bytes
            // of a newer builder that do not read as holes are skipped).
            let mut loops = |mark: u8| -> Result<Vec<Vec<[f32; 2]>>, String> {
                if q.u8()? != mark {
                    return Err(String::new());
                }
                let mut holes = Vec::new();
                for _ in 0..q.u8()? {
                    let k = u16::from_le_bytes(q.arr()?) as usize;
                    let mut h = Vec::with_capacity(k);
                    for _ in 0..k {
                        h.push([q.f32()?, q.f32()?]);
                    }
                    holes.push(h);
                }
                Ok(holes)
            };
            let holes = loops(HOLES_MARK).unwrap_or_default();
            // W2c (2): the painted islands, after the holes.
            let painted = loops(PAINTED_MARK).unwrap_or_default();
            StoredRule::Patch(StoredPatch {
                arms,
                outline,
                members,
                inner,
                run_on,
                by_plan,
                holes,
                painted,
            })
        }
        // A kind from a newer builder: no surface here.
        _ => return Ok(None),
    };
    // Fields of newer builders after these are skipped.
    Ok(Some((v, rule)))
}

/// The bytes of an arm and of an outline point in a record.
const ARM_BYTES: usize = 21;
const POINT_BYTES: usize = 9;

/// The vertex of the rule in the record `rec` (one [`read_rule`] reads),
/// renamed; `None` when the rule names a vertex or an edge `names` does
/// not have.
pub(super) fn rule_named(rec: &[u8], names: Option<&Names>) -> Option<u32> {
    let mut q = Bytes::new(rec);
    let v = q.u32().ok()?;
    let Some(n) = names else { return Some(v) };
    match q.u8().ok()? {
        3 => {
            n.vertex(q.u32().ok()?)?;
        }
        kind @ (0 | 2) => {
            for _ in 0..q.u8().ok()? {
                n.edge(Bytes::new(q.take(ARM_BYTES).ok()?).u32().ok()?)?;
            }
            let m = usize::from(u16::from_le_bytes(q.arr().ok()?));
            q.take(m * POINT_BYTES).ok()?;
            if kind == 2 {
                for _ in 0..q.u8().ok()? {
                    n.vertex(q.u32().ok()?)?;
                }
                for _ in 0..q.u8().ok()? {
                    n.edge(q.u32().ok()?)?;
                }
                for _ in 0..q.u8().ok()? {
                    n.vertex(q.u32().ok()?)?;
                }
            }
        }
        _ => {}
    }
    n.vertex(v)
}

pub fn write_strip_edges(s: &StripEdges, b: &mut Vec<u8>) {
    b.push(STRIP_EDGES_VERSION);
    b.extend(s.fingerprint.to_le_bytes());
    b.extend((s.tiles.len() as u32).to_le_bytes());
    for (key, edges) in &s.tiles {
        b.extend(key.x.to_le_bytes());
        b.extend(key.z.to_le_bytes());
        b.extend((edges.len() as u32).to_le_bytes());
        for e in edges {
            b.extend(e.to_le_bytes());
        }
    }
}

pub fn read_strip_edges(payload: &[u8]) -> Result<StripEdges, String> {
    let mut r = Bytes::new(payload);
    let version = r.u8()?;
    if version != STRIP_EDGES_VERSION {
        return Err(format!("strip edges layout {version} not supported"));
    }
    let fingerprint = r.u64()?;
    let n = r.u32()? as usize;
    let mut tiles = BTreeMap::new();
    for _ in 0..n {
        let key = TileKey {
            x: r.i32()?,
            z: r.i32()?,
        };
        let m = r.u32()? as usize;
        let mut edges = Vec::with_capacity(m.min(payload.len() / 4));
        for _ in 0..m {
            edges.push(r.u32()?);
        }
        tiles.insert(key, edges);
    }
    r.finish("strip edges section")?;
    Ok(StripEdges { fingerprint, tiles })
}

#[cfg(test)]
mod tests;
