//! A package cut on the grid (spec 4.7.4 S-3a, migration step 3): its road
//! graph into 16 × 16 km graph blocks, its package-wide parts to the blocks
//! of their area, its tiles into grid tiles; and the blocks' graphs joined
//! back.
//!
//! **The graph in blocks** (4.4 *cut ends*, 2.2.2): an edge whose points
//! all lie in one block stays whole in it; an edge that crosses a block's
//! border is cut into pieces, each with a **boundary vertex at the exact
//! crossing** and a **stable id with the cut marker** ([`piece_id`]: the
//! edge's id, "grid" and the piece's number – the same in every build of
//! the same edge), its profile resampled from the edge's. A vertex
//! belongs to the block its position lies in. Each block records what its
//! graph was cut from ([`CutInfo`]: the whole graph's size and fingerprint,
//! each local vertex's and edge's index there, and the cut edges whole), so
//! the blocks of a whole area join back into **exactly the graph they were
//! cut from** ([`join_blocks`]: the same vertices, edges, ids, profiles and
//! fingerprint – the stored junctions (`JNCT`, `RDGE`, `JMRB`) and routes
//! fit it as they are); a part of the blocks joins like neighbouring
//! packages, by [`crate::border::join_graphs`] at the cut ends.
//!
//! **What goes where** ([`cut_package`]): per tile everything kept per tile
//! today ([`WorldPackage::cut`]) and its strip edges (`RDGE`); per block
//! the graph block, the junction rules and mini-roundabouts of its
//! vertices, the routes that start in it, the places and landmarks in it,
//! the traffic rules of the edges that start in it, the tunnel sections
//! and road layers of its own edges (by piece on an 8 km grid),
//! and – kept whole for now with the block where most of them lie – the
//! bus network (its lines run across blocks and number their stops) and
//! the aerodromes (runways number theirs). Package constants (projection,
//! time zone, palette, the built region) go with every block.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use super::{GridBlock, GridTile};
use crate::border::{Placed, join_graphs, match_border};
use crate::geo::{Projection, UtmFrame};
use crate::graph::{Edge, EdgeId, PROFILE_STEP_M, RoadGraph, VertexId, fnv1a};
use crate::graph_route::{GraphRoute, RouteStep};
use crate::junction::section::{JunctionData, JunctionIndex, MiniRoundabouts, StripEdges};
use crate::package::{Bytes, TileKey, WorldPackage, read_graph, write_graph};
use crate::places::Places;
use crate::traffic::TrafficData;

/// Section tag of a block's cut record ([`CutInfo`]).
pub const CUT_TAG: &[u8; 4] = b"GBLK";
const CUT_VERSION: u32 = 1;
/// A local vertex that is a cut point (no vertex of the whole graph).
pub const CUT_POINT: u32 = u32::MAX;

/// Which part of the whole graph a block's graph is.
#[derive(Debug, Clone, PartialEq)]
pub struct CutInfo {
    pub block: GridBlock,
    /// The whole graph's vertex and edge counts and fingerprint.
    pub vertex_count: u32,
    pub edge_count: u32,
    pub fingerprint: u64,
    /// Each local vertex's index in the whole graph ([`CUT_POINT`]: a cut
    /// point on the block's border).
    pub vertices: Vec<u32>,
    /// Each local edge: its edge in the whole graph, the piece's number
    /// and the number of pieces it was cut into (1 of 1: whole, unless
    /// its end lies in another block).
    pub edges: Vec<(u32, u16, u16)>,
    /// The whole graph's edges cut at this block's border, whole: their
    /// indices and a graph of them (its vertices the edges' ends, whose
    /// indices in the whole graph are `whole_vertices`).
    pub whole_edges: Vec<u32>,
    pub whole_vertices: Vec<u32>,
    pub whole: RoadGraph,
    /// The package's routes this block holds (they start in it): their
    /// places in the package's list, so the joined list keeps its order.
    pub routes: Vec<u32>,
    /// An `OCWBLK03` block's own numbering by vertex key (spec 4.7.5 E1):
    /// then the whole-graph fields above are empty (counts and fingerprint
    /// 0) – nothing in the block depends on the rest of the zone.
    pub keyed: Option<super::keyed::KeyedInfo>,
}

/// A block's graph and its cut record.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockGraph {
    pub graph: RoadGraph,
    pub info: CutInfo,
}

/// The stable id of piece `k` of edge `id` cut at a block border.
pub fn piece_id(id: EdgeId, k: u16) -> EdgeId {
    let mut b = Vec::with_capacity(14);
    b.extend(id.0.to_le_bytes());
    b.extend(b"grid");
    b.extend(k.to_le_bytes());
    EdgeId(fnv1a(&b))
}

/// The crossings of segment a → b with the lines of blocks of side `size`
/// km, as parameters in (0, 1), sorted.
fn crossings(frame: &UtmFrame, a: [f64; 2], b: [f64; 2], size: i32) -> Vec<f64> {
    let mut ts = Vec::new();
    let side = super::TILE_M * f64::from(size);
    // Easting lines: E = k · side, x = E − E0.
    let line = |u0: f64, u1: f64, ts: &mut Vec<f64>| {
        let (lo, hi) = (u0.min(u1), u0.max(u1));
        let mut k = (lo / side).floor() + 1.0;
        while k * side < hi {
            let t = (k * side - u0) / (u1 - u0);
            if t > 0.0 && t < 1.0 {
                ts.push(t);
            }
            k += 1.0;
        }
    };
    line(frame.easting0 + a[0], frame.easting0 + b[0], &mut ts);
    line(frame.northing0 - a[1], frame.northing0 - b[1], &mut ts);
    ts.sort_by(f64::total_cmp);
    ts.dedup();
    ts
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// One piece of an edge: its block, points and where it starts along the
/// edge.
pub(crate) struct Piece {
    pub block: GridBlock,
    pub points: Vec<[f64; 2]>,
    pub start_m: f64,
}

/// `e` cut at the lines of blocks of side `size` km into pieces, each in
/// one block.
pub(crate) fn pieces(frame: &UtmFrame, e: &Edge, size: i32) -> Vec<Piece> {
    let mut out: Vec<Piece> = Vec::new();
    let mut along = 0.0;
    for w in e.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut ts = vec![0.0];
        ts.extend(crossings(frame, a, b, size));
        ts.push(1.0);
        for s in ts.windows(2) {
            let (p, q) = (lerp(a, b, s[0]), lerp(a, b, s[1]));
            let block = GridBlock::at_size(frame, lerp(a, b, (s[0] + s[1]) / 2.0), size);
            let p = if s[0] == 0.0 { a } else { p };
            let q = if s[1] == 1.0 { b } else { q };
            match out.last_mut() {
                Some(piece) if piece.block == block => piece.points.push(q),
                _ => out.push(Piece {
                    block,
                    points: vec![p, q],
                    start_m: along + dist(a, p),
                }),
            }
        }
        along += dist(a, b);
    }
    if out.is_empty() {
        // A degenerate edge (one point twice): where its start lies.
        out.push(Piece {
            block: GridBlock::at_size(frame, e.points[0], size),
            points: e.points.clone(),
            start_m: 0.0,
        });
    }
    out
}

/// The edge's profile from `start` for `len` metres, resampled every
/// [`PROFILE_STEP_M`] with the last sample at the end.
pub(crate) fn piece_profile(e: &Edge, start: f64, len: f64) -> Vec<f64> {
    if e.profile.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut s = 0.0;
    while s < len - 1e-9 {
        out.push(e.height_at(start + s).unwrap_or(0.0));
        s += PROFILE_STEP_M;
    }
    out.push(e.height_at(start + len).unwrap_or(0.0));
    out
}

/// The graph cut into the 16 km blocks of `frame` with the whole graph's
/// numbering (`OCWBLK02`, spec 4.7.4 *The road graph in blocks*; read
/// until the old grids are gone – new grids are cut by
/// [`super::keyed::cut_graph_keyed`]). Every vertex goes to the block of
/// its position, every edge whole or in pieces to the blocks it runs
/// through.
pub fn cut_graph(g: &RoadGraph, frame: &UtmFrame) -> BTreeMap<GridBlock, BlockGraph> {
    let size = super::LEGACY_BLOCK_TILES;
    let fingerprint = g.fingerprint();
    let mut out: BTreeMap<GridBlock, BlockGraph> = BTreeMap::new();
    let mut local: BTreeMap<GridBlock, BTreeMap<u32, VertexId>> = BTreeMap::new();
    let new_block = |block: GridBlock| BlockGraph {
        graph: RoadGraph::default(),
        info: CutInfo {
            block,
            vertex_count: g.vertices.len() as u32,
            edge_count: g.edges.len() as u32,
            fingerprint,
            vertices: Vec::new(),
            edges: Vec::new(),
            whole_edges: Vec::new(),
            whole_vertices: Vec::new(),
            whole: RoadGraph::default(),
            routes: Vec::new(),
            keyed: None,
        },
    };
    let vertex_block: Vec<GridBlock> = g
        .vertices
        .iter()
        .map(|&p| GridBlock::at_size(frame, p, size))
        .collect();
    // Every vertex in the block of its position, in growing order.
    for (i, &p) in g.vertices.iter().enumerate() {
        let b = out
            .entry(vertex_block[i])
            .or_insert_with(|| new_block(vertex_block[i]));
        let v = VertexId(b.graph.vertices.len() as u32);
        b.graph.vertices.push(p);
        b.info.vertices.push(i as u32);
        if g.boundary_vertices.contains(&VertexId(i as u32)) {
            b.graph.boundary_vertices.insert(v);
        }
        local
            .entry(vertex_block[i])
            .or_default()
            .insert(i as u32, v);
    }
    for (ei, e) in g.edges.iter().enumerate() {
        let ps = pieces(frame, e, size);
        let n = ps.len();
        let total = e.length_m();
        let cut = n > 1
            || ps[0].block != vertex_block[e.from.0 as usize]
            || ps[0].block != vertex_block[e.to.0 as usize];
        if !cut {
            let block = ps[0].block;
            let b = out.get_mut(&block).expect("the vertex's block");
            let map = &local[&block];
            let mut whole = e.clone();
            whole.from = map[&e.from.0];
            whole.to = map[&e.to.0];
            b.graph.edges.push(whole);
            b.info.edges.push((ei as u32, 0, 1));
            continue;
        }
        let mut touched = BTreeSet::new();
        for (k, piece) in ps.iter().enumerate() {
            let b = out
                .entry(piece.block)
                .or_insert_with(|| new_block(piece.block));
            touched.insert(piece.block);
            let len: f64 = piece.points.windows(2).map(|w| dist(w[0], w[1])).sum();
            let end = |at_start: bool, b: &mut BlockGraph| -> VertexId {
                let global = if at_start { e.from } else { e.to };
                let own = (if at_start { k == 0 } else { k == n - 1 })
                    && vertex_block[global.0 as usize] == piece.block;
                if own {
                    return local[&piece.block][&global.0];
                }
                // A cut point: a boundary vertex of its own.
                let p = if at_start {
                    piece.points[0]
                } else {
                    *piece.points.last().expect("two points")
                };
                let v = VertexId(b.graph.vertices.len() as u32);
                b.graph.vertices.push(p);
                b.info.vertices.push(CUT_POINT);
                b.graph.boundary_vertices.insert(v);
                v
            };
            let from = end(true, b);
            let to = end(false, b);
            b.graph.edges.push(Edge {
                id: piece_id(e.id, k as u16),
                from,
                to,
                points: piece.points.clone(),
                class: e.class,
                name: e.name.clone(),
                width_m: e.width_m,
                bridge: e.bridge,
                tunnel: e.tunnel,
                dead_end_m: e
                    .dead_end_m
                    .map(|d| (d - piece.start_m).max(0.0))
                    .filter(|_| piece.start_m < total),
                boundary: true,
                oneway: e.oneway,
                bike: e.bike,
                osm_way: e.osm_way,
                profile: piece_profile(e, piece.start_m, len),
            });
            b.info.edges.push((ei as u32, k as u16, n as u16));
        }
        // The cut edge whole, in every block that has a piece of it.
        for block in touched {
            let b = out.get_mut(&block).expect("touched");
            let add = |v: VertexId, info: &mut CutInfo| -> VertexId {
                let at = info.whole_vertices.iter().position(|&x| x == v.0);
                VertexId(match at {
                    Some(i) => i as u32,
                    None => {
                        info.whole_vertices.push(v.0);
                        info.whole.vertices.push(g.vertices[v.0 as usize]);
                        info.whole_vertices.len() as u32 - 1
                    }
                })
            };
            let mut whole = e.clone();
            whole.from = add(e.from, &mut b.info);
            whole.to = add(e.to, &mut b.info);
            b.info.whole.edges.push(whole);
            b.info.whole_edges.push(ei as u32);
        }
    }
    out
}

/// The whole graph from the blocks of the whole area, exactly as it was cut
/// ([`cut_graph`]); `None` when an edge or vertex is missing (a part of the
/// area: [`join_blocks`] joins it at the cut ends) or the blocks are of
/// different graphs.
pub fn heal(blocks: &[&BlockGraph]) -> Option<RoadGraph> {
    let first = &blocks.first()?.info;
    let (nv, ne) = (first.vertex_count as usize, first.edge_count as usize);
    let mut vertices: Vec<Option<[f64; 2]>> = vec![None; nv];
    let mut edges: Vec<Option<Edge>> = vec![None; ne];
    let mut boundary = BTreeSet::new();
    for b in blocks {
        let i = &b.info;
        if (i.vertex_count, i.edge_count, i.fingerprint)
            != (first.vertex_count, first.edge_count, first.fingerprint)
        {
            return None;
        }
        for (lv, &gv) in i.vertices.iter().enumerate() {
            if gv == CUT_POINT {
                continue;
            }
            *vertices.get_mut(gv as usize)? = Some(b.graph.vertices[lv]);
            if b.graph.boundary_vertices.contains(&VertexId(lv as u32)) {
                boundary.insert(VertexId(gv));
            }
        }
        let global = |lv: VertexId| i.vertices[lv.0 as usize];
        for (le, &(ge, _, n)) in i.edges.iter().enumerate() {
            let e = &b.graph.edges[le];
            let (f, t) = (global(e.from), global(e.to));
            if n == 1 && f != CUT_POINT && t != CUT_POINT && edges[ge as usize].is_none() {
                let mut whole = e.clone();
                whole.from = VertexId(f);
                whole.to = VertexId(t);
                *edges.get_mut(ge as usize)? = Some(whole);
            }
        }
        for (k, &ge) in i.whole_edges.iter().enumerate() {
            let mut whole = i.whole.edges[k].clone();
            whole.from = VertexId(i.whole_vertices[whole.from.0 as usize]);
            whole.to = VertexId(i.whole_vertices[whole.to.0 as usize]);
            *edges.get_mut(ge as usize)? = Some(whole);
        }
    }
    let g = RoadGraph {
        vertices: vertices.into_iter().collect::<Option<Vec<_>>>()?,
        edges: edges.into_iter().collect::<Option<Vec<_>>>()?,
        boundary_vertices: boundary,
    };
    (g.fingerprint() == first.fingerprint).then_some(g)
}

/// The blocks' graphs as one: exactly the graph they were cut from when
/// they cover its area ([`heal`]), else joined at their cut ends like
/// neighbouring packages (`join_graphs`: the cut points paired by place
/// and road, the pieces kept with their ids; the routes and stored
/// junctions of the whole graph do not fit such a part).
pub fn join_blocks(blocks: &[&BlockGraph], projection: Projection) -> Option<RoadGraph> {
    if let Some(g) = heal(blocks) {
        return Some(g);
    }
    let mut it = blocks.iter();
    let mut g = it.next()?.graph.clone();
    for b in it {
        let a = Placed {
            graph: &g,
            projection,
        };
        let other = Placed {
            graph: &b.graph,
            projection,
        };
        let links = match_border(a, other);
        g = join_graphs(a, other, &links);
    }
    Some(g)
}

/// The cut record as a section payload:
///
/// ```text
/// layout version u32 (1)
/// block name: u16 length + UTF-8 ("32N/448/5424/16")
/// whole graph: vertex count u32, edge count u32, fingerprint u64
/// local vertices: count u32, per vertex its whole-graph index u32
///   (u32::MAX: a cut point)
/// local edges: count u32, per edge its whole-graph index u32, piece u16,
///   pieces u16
/// cut edges whole: count u32 + their indices u32; their ends: count u32
///   + indices u32; then their graph: length u64 + a `GRPH` payload
/// routes: count u32 + each one's place in the package's list u32
/// ```
///
/// An `OCWBLK03` block's record is [`super::keyed::write_keyed`]'s
/// (layout 2).
pub fn write_cut(i: &CutInfo, b: &mut Vec<u8>) {
    if let Some(k) = &i.keyed {
        super::keyed::write_keyed(&i.block, k, b);
        return;
    }
    b.extend(CUT_VERSION.to_le_bytes());
    let name = i.block.name();
    b.extend((name.len() as u16).to_le_bytes());
    b.extend(name.as_bytes());
    b.extend(i.vertex_count.to_le_bytes());
    b.extend(i.edge_count.to_le_bytes());
    b.extend(i.fingerprint.to_le_bytes());
    b.extend((i.vertices.len() as u32).to_le_bytes());
    for v in &i.vertices {
        b.extend(v.to_le_bytes());
    }
    b.extend((i.edges.len() as u32).to_le_bytes());
    for (e, k, n) in &i.edges {
        b.extend(e.to_le_bytes());
        b.extend(k.to_le_bytes());
        b.extend(n.to_le_bytes());
    }
    b.extend((i.whole_edges.len() as u32).to_le_bytes());
    for e in &i.whole_edges {
        b.extend(e.to_le_bytes());
    }
    b.extend((i.whole_vertices.len() as u32).to_le_bytes());
    for v in &i.whole_vertices {
        b.extend(v.to_le_bytes());
    }
    let mut g = Vec::new();
    write_graph(&i.whole, &mut g);
    b.extend((g.len() as u64).to_le_bytes());
    b.extend(g);
    b.extend((i.routes.len() as u32).to_le_bytes());
    for r in &i.routes {
        b.extend(r.to_le_bytes());
    }
}

/// Reads [`write_cut`]'s payload.
pub fn read_cut(bytes: &[u8]) -> Result<CutInfo, String> {
    let mut r = Bytes::new(bytes);
    let v = r.u32()?;
    if v == super::keyed::KEYED_LAYOUT {
        return super::keyed::read_keyed(&mut r);
    }
    if v != CUT_VERSION {
        return Err(super::format::NeedsUpdate::newer(format!("graph block layout {v}")).into());
    }
    let len = usize::from(u16::from_le_bytes(r.arr()?));
    let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?;
    let block = GridBlock::parse(&name).ok_or_else(|| format!("{name}: not a block name"))?;
    let (vertex_count, edge_count, fingerprint) = (r.u32()?, r.u32()?, r.u64()?);
    let n = r.u32()? as usize;
    let vertices = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let n = r.u32()? as usize;
    let mut edges = Vec::with_capacity(n.min(1 << 20));
    for _ in 0..n {
        edges.push((
            r.u32()?,
            u16::from_le_bytes(r.arr()?),
            u16::from_le_bytes(r.arr()?),
        ));
    }
    let n = r.u32()? as usize;
    let whole_edges = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let n = r.u32()? as usize;
    let whole_vertices = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    let len = usize::try_from(r.u64()?).map_err(|_| "graph too large")?;
    let whole = read_graph(r.take(len)?)?;
    let n = r.u32()? as usize;
    let routes = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>, _>>()?;
    r.finish("graph block")?;
    if whole.edges.len() != whole_edges.len() || whole.vertices.len() != whole_vertices.len() {
        return Err("graph block: the cut edges do not match their indices".into());
    }
    Ok(CutInfo {
        block,
        vertex_count,
        edge_count,
        fingerprint,
        vertices,
        edges,
        whole_edges,
        whole_vertices,
        whole,
        routes,
        keyed: None,
    })
}

/// A package's part for one block: the block's package (its tiles' parts,
/// the graph block and the package-wide parts of its area) and its cut
/// record.
#[derive(Debug, Clone)]
pub struct BlockPart {
    pub block: GridBlock,
    /// The block's graph and its share of the package-wide parts – the
    /// road network, junction rules, places, routes, traffic, tunnels and
    /// the package constants; no tiles and nothing of a single tile (spec
    /// 4.7.4 Q11 (a): a tile's details live only in its tile file).
    /// With `details` (S-3a's transition, [`cut_package_with_details`]):
    /// also the block's tiles with their per-tile parts.
    pub package: WorldPackage,
    pub info: CutInfo,
    /// The package's tiles in the block.
    pub tiles: u32,
    /// The block carries its tiles' details (`OCWBLK01`, before Q11).
    pub details: bool,
    /// The block file's format.
    pub format: BlockFormat,
}

/// `p` without anything of a single tile: no tiles, land use, buildings,
/// bridges, roof colours, seasons, forest, vegetation, water lines,
/// obstacles or strip edges (spec 4.7.4 Q11 (a): a graph block keeps the
/// road network and the area's facts; the tiles carry their details).
pub fn without_tile_details(p: &mut WorldPackage) {
    p.tiles.clear();
    p.landuse = None;
    p.buildings = None;
    p.bridges = None;
    p.look.roofs = None;
    p.look.seasons = None;
    p.look.ortho = None;
    p.look.forest = None;
    p.look.vegetation = None;
    p.look.water_lines = None;
    p.look.water_detail.clear();
    p.obstacles = None;
    if let Some(j) = p.junctions.as_mut()
        && j.strip_edges.is_some()
    {
        Arc::make_mut(j).strip_edges = None;
    }
}

/// The UTM frame of a package on the grid, or why it is not.
pub fn grid_frame(pkg: &WorldPackage) -> Result<UtmFrame, String> {
    match pkg.projection() {
        Projection::Utm(u) if super::on_grid(&u) && pkg.tile_size_m == super::TILE_M as f32 => {
            Ok(u)
        }
        Projection::Utm(_) => Err(format!(
            "{}: its UTM origin or tile size is not on the grid's kilometre lines",
            pkg.name
        )),
        Projection::Local(_) => Err(format!(
            "{}: built with the local rule (no PROJ section); the grid needs a UTM build (world-builder package --projection utm)",
            pkg.name
        )),
    }
}

/// How a grid's graph blocks are cut and written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockFormat {
    /// `OCWBLK01`: 16 km blocks with their tiles' details (before spec
    /// 4.7.4 Q11; comparisons and the tests of older grids).
    V1Details,
    /// `OCWBLK02`: 16 km blocks in the whole zone graph's numbering
    /// (before spec 4.7.5 E1; read until the old grids are gone).
    V2Whole,
    /// `OCWBLK03`: 8 km blocks by vertex key (spec 4.7.5 E1).
    V3Keyed,
}

impl BlockFormat {
    /// The block side (km).
    pub fn block_km(self) -> i32 {
        match self {
            Self::V3Keyed => super::BLOCK_TILES,
            _ => super::LEGACY_BLOCK_TILES,
        }
    }
}

/// `pkg` cut on the grid: one part per 8 km graph block by vertex key
/// (`OCWBLK03`, spec 4.7.5 E1), the blocks without the tiles' details
/// (4.7.4 Q11 (a)). Needs a UTM package whose origin lies on the kilometre
/// lines.
pub fn cut_package(pkg: &WorldPackage) -> Result<Vec<BlockPart>, String> {
    cut_package_as(pkg, BlockFormat::V3Keyed)
}

/// [`cut_package`] as before spec 4.7.5 E1: 16 km blocks in the whole
/// graph's numbering (`OCWBLK02`) – for the tests of the grids served
/// today and comparisons.
pub fn cut_package_v2(pkg: &WorldPackage) -> Result<Vec<BlockPart>, String> {
    cut_package_as(pkg, BlockFormat::V2Whole)
}

/// [`cut_package`] as before spec 4.7.4 Q11: every block also carries the
/// per-tile parts of its tiles (`OCWBLK01`) – for comparisons (`grid
/// --measure`'s *before*) and for the tests of older grids.
pub fn cut_package_with_details(pkg: &WorldPackage) -> Result<Vec<BlockPart>, String> {
    cut_package_as(pkg, BlockFormat::V1Details)
}

/// [`cut_package`] in `format`.
pub fn cut_package_as(pkg: &WorldPackage, format: BlockFormat) -> Result<Vec<BlockPart>, String> {
    let keys: BTreeSet<TileKey> = pkg.tiles.keys().copied().collect();
    cut_package_on(pkg, &keys, format)
}

/// [`cut_package`] of a package whose tiles are elsewhere (spec 4.7.3 Q7
/// (C): a region built in pieces, [`super::pieces`]): `pkg` holds the
/// whole graph and the package-wide parts, `keys` are the region's tiles –
/// the blocks are those of the whole package with these tiles.
pub fn cut_package_on(
    pkg: &WorldPackage,
    keys: &BTreeSet<TileKey>,
    format: BlockFormat,
) -> Result<Vec<BlockPart>, String> {
    let frame = grid_frame(pkg)?;
    let empty = RoadGraph::default();
    let g = pkg.graph.as_deref().unwrap_or(&empty);
    let size = format.block_km();
    let details = format == BlockFormat::V1Details;
    let (mut graphs, keyed) = match format {
        BlockFormat::V3Keyed => {
            let (b, k) = super::keyed::cut_graph_keyed(g, &frame);
            (b, Some(k))
        }
        _ => (cut_graph(g, &frame), None),
    };
    // Every block with a tile, even without roads.
    let mut tiles: BTreeMap<GridBlock, BTreeSet<TileKey>> = BTreeMap::new();
    for &k in keys {
        let t = GridTile::of_key(&frame, k).expect("on the grid");
        tiles.entry(t.block_of(size)).or_default().insert(k);
    }
    let blocks: BTreeSet<GridBlock> = graphs.keys().chain(tiles.keys()).copied().collect();
    let at = |p: [f64; 2]| GridBlock::at_size(&frame, p, size);
    let edge_block: Vec<GridBlock> = g
        .edges
        .iter()
        .map(|e| at(g.vertices[e.from.0 as usize]))
        .collect();
    let by_id: BTreeMap<EdgeId, usize> =
        g.edges.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
    let id_block = |id: EdgeId| by_id.get(&id).map(|&i| edge_block[i]);
    let vertex_block = |v: u32| g.vertices.get(v as usize).map(|&p| at(p));
    // The route's start.
    let route_block = |r: &GraphRoute| {
        r.steps.iter().find_map(|s| match s {
            RouteStep::Edge { id, from_m, .. } => {
                let e = &g.edges[*by_id.get(id)?];
                Some(at(point_along(e, *from_m)))
            }
            RouteStep::Turnaround | RouteStep::Track(_) => None,
        })
    };
    // The bus network and the aerodromes whole, with the block most of
    // their places lie in.
    let majority = |pts: Vec<[f64; 2]>| -> Option<GridBlock> {
        let mut n: BTreeMap<GridBlock, usize> = BTreeMap::new();
        for p in pts {
            *n.entry(at(p)).or_default() += 1;
        }
        n.into_iter()
            .max_by_key(|&(b, c)| (c, std::cmp::Reverse(b)))
            .map(|(b, _)| b)
    };
    let bus_block = pkg.traffic.as_ref().and_then(|t| {
        majority(
            t.stops
                .iter()
                .map(|s| [f64::from(s.pos[0]), f64::from(s.pos[1])])
                .chain(
                    t.parking
                        .iter()
                        .map(|p| [f64::from(p.pos[0]), f64::from(p.pos[1])]),
                )
                .collect(),
        )
    });
    let proj = pkg.projection();
    let aero_block = pkg.aero.as_ref().and_then(|a| {
        majority(
            a.aerodromes
                .iter()
                .map(|d| proj.project(d.lat_lon.0, d.lat_lon.1))
                .chain(
                    a.helipads
                        .iter()
                        .map(|h| [f64::from(h.pos[0]), f64::from(h.pos[1])]),
                )
                .chain(
                    a.runways
                        .iter()
                        .map(|r| [f64::from(r.ends[0][0]), f64::from(r.ends[0][1])]),
                )
                .collect(),
        )
    });
    let mut out = Vec::new();
    for block in blocks {
        let keep = tiles.remove(&block).unwrap_or_default();
        let bg = graphs.remove(&block).unwrap_or_else(|| BlockGraph {
            graph: RoadGraph::default(),
            info: CutInfo {
                block,
                vertex_count: if keyed.is_some() {
                    0
                } else {
                    g.vertices.len() as u32
                },
                edge_count: if keyed.is_some() {
                    0
                } else {
                    g.edges.len() as u32
                },
                fingerprint: if keyed.is_some() { 0 } else { g.fingerprint() },
                vertices: Vec::new(),
                edges: Vec::new(),
                whole_edges: Vec::new(),
                whole_vertices: Vec::new(),
                whole: RoadGraph::default(),
                routes: Vec::new(),
                keyed: keyed.as_ref().map(|_| Default::default()),
            },
        });
        let mut p = pkg.cut(&keep);
        p.graph = pkg.graph.as_ref().map(|_| Arc::new(bg.graph.clone()));
        let mut info = bg.info;
        // A route that starts nowhere (no edge of the graph) goes with the
        // first block.
        let first = out.is_empty();
        let (mine, idx): (Vec<GraphRoute>, Vec<u32>) = pkg
            .routes
            .iter()
            .enumerate()
            .filter(|(_, r)| match route_block(r) {
                Some(b) => b == block,
                None => first,
            })
            .map(|(i, r)| {
                // On keyed blocks a route rides the pieces of the edges cut
                // at the 8 km lines (spec 4.7.5 E1).
                let r = match &keyed {
                    Some(k) => k.split_route(g, r),
                    None => r.clone(),
                };
                (r, i as u32)
            })
            .unzip();
        p.routes = mine;
        // A keyed block names no place in the zone's list (its bytes do
        // not depend on routes elsewhere): the joined list is by name.
        info.routes = if keyed.is_some() { Vec::new() } else { idx };
        p.places = pkg.places.as_ref().map(|pl| {
            let mine = |pos: [f32; 2]| at([f64::from(pos[0]), f64::from(pos[1])]) == block;
            Places {
                places: pl.places.iter().filter(|x| mine(x.pos)).cloned().collect(),
                landmarks: pl
                    .landmarks
                    .iter()
                    .filter(|x| mine(x.pos))
                    .cloned()
                    .collect(),
            }
        });
        p.junctions = match (&keyed, pkg.junctions.as_ref()) {
            (Some(cut), Some(j)) => {
                // The block's records in its key table (spec 4.7.5 E1).
                let k = info.keyed.as_mut().expect("a keyed block");
                let mut t = super::keyed::Tables::new(k, &bg.graph);
                let owned = |v: u32| vertex_block(v) == Some(block);
                let (index, minis) = super::keyed::block_records(
                    g,
                    cut,
                    &mut t,
                    &owned,
                    j.index.as_deref(),
                    |pl| at(pl.centre) == block,
                    j.mini_roundabouts.as_ref(),
                );
                Some(Arc::new(JunctionData {
                    index: index.map(Arc::new),
                    strip_edges: None,
                    mini_roundabouts: minis,
                    wire: None,
                }))
            }
            _ => pkg.junctions.as_ref().map(|j| {
                Arc::new(JunctionData {
                    index: j.index.as_ref().map(|i| {
                        Arc::new(JunctionIndex {
                            flags: i.flags,
                            fingerprint: i.fingerprint,
                            vertex_count: i.vertex_count,
                            rules: i
                                .rules
                                .iter()
                                .filter(|r| vertex_block(r.0) == Some(block))
                                .map(std::borrow::Cow::into_owned)
                                .collect::<Vec<_>>()
                                .into(),
                            // A place goes with the block of its centre.
                            places: i
                                .places
                                .iter()
                                .filter(|pl| at(pl.centre) == block)
                                .map(std::borrow::Cow::into_owned)
                                .collect::<Vec<_>>()
                                .into(),
                        })
                    }),
                    strip_edges: j.strip_edges.as_ref().map(|s| StripEdges {
                        fingerprint: s.fingerprint,
                        tiles: s
                            .tiles
                            .iter()
                            .filter(|(k, _)| keep.contains(k))
                            .map(|(k, v)| (*k, v.clone()))
                            .collect(),
                    }),
                    mini_roundabouts: j.mini_roundabouts.as_ref().map(|m| MiniRoundabouts {
                        vertex_count: m.vertex_count,
                        vertices: m
                            .vertices
                            .iter()
                            .copied()
                            .filter(|&v| vertex_block(v) == Some(block))
                            .collect(),
                    }),
                    wire: None,
                })
            }),
        };
        p.traffic = pkg.traffic.as_ref().map(|t| {
            let bus = bus_block == Some(block);
            Arc::new(TrafficData {
                country: t.country,
                edges: t
                    .edges
                    .iter()
                    .filter(|(id, _)| id_block(**id).unwrap_or(block) == block)
                    .map(|(k, v)| (*k, *v))
                    .collect(),
                controls: t
                    .controls
                    .iter()
                    .filter(|c| id_block(c.edge).unwrap_or(block) == block)
                    .cloned()
                    .collect(),
                stops: if bus { t.stops.clone() } else { Vec::new() },
                bus_routes: if bus {
                    t.bus_routes.clone()
                } else {
                    Vec::new()
                },
                parking: if bus { t.parking.clone() } else { Vec::new() },
                blocks: Default::default(),
            })
        });
        p.aero = pkg.aero.clone().filter(|_| aero_block == Some(block));
        if let Some(cut) = &keyed {
            let k = info.keyed.as_ref().expect("a keyed block");
            p.look.tunnels = pkg
                .look
                .tunnels
                .as_ref()
                .map(|t| cut.tunnel_sections(t, &by_id, &bg.graph, k));
            p.look.road_layers = pkg
                .look
                .road_layers
                .as_ref()
                .map(|l| crate::road_layers::RoadLayers {
                    edges: bg
                        .graph
                        .edges
                        .iter()
                        .zip(&k.pieces)
                        .filter_map(|(e, (id, _, _))| l.edges.get(id).map(|&layer| (e.id.0, layer)))
                        .collect(),
                })
                .filter(|l| !l.is_empty());
        } else {
            // Earlier readers reassemble the original edge before using
            // this data. Its original id and distances remain correct.
            p.look.tunnels = pkg
                .look
                .tunnels
                .as_ref()
                .map(|t| crate::tunnels::TunnelSections {
                    edges: t
                        .edges
                        .iter()
                        .filter(|(id, _)| id_block(EdgeId(**id)).unwrap_or(block) == block)
                        .map(|(k, v)| (*k, v.clone()))
                        .collect(),
                });
            p.look.road_layers = pkg
                .look
                .road_layers
                .as_ref()
                .map(|l| crate::road_layers::RoadLayers {
                    edges: l
                        .edges
                        .iter()
                        .filter(|(id, _)| id_block(EdgeId(**id)).unwrap_or(block) == block)
                        .map(|(k, v)| (*k, *v))
                        .collect(),
                })
                .filter(|l| !l.is_empty());
        }
        // The orthophotos go with each tile ([`super::files`]).
        p.look.ortho = None;
        if !details {
            without_tile_details(&mut p);
        }
        out.push(BlockPart {
            block,
            package: p,
            info,
            tiles: keep.len() as u32,
            details,
            format,
        });
    }
    Ok(out)
}

/// The point `d` metres along `e` from its start.
fn point_along(e: &Edge, d: f64) -> [f64; 2] {
    let mut left = d.max(0.0);
    for w in e.points.windows(2) {
        let l = dist(w[0], w[1]);
        if left <= l && l > 0.0 {
            return lerp(w[0], w[1], left / l);
        }
        left -= l;
    }
    *e.points.last().expect("an edge has points")
}

/// One tile of `pkg` as it goes into its `.ocwtile` (spec 4.7.4 *What a
/// tile holds*): the tile with every per-tile part ([`WorldPackage::cut`]),
/// its strip edges (`RDGE`) and the projection (`PROJ`); nothing
/// package-wide. The orthophotos go beside it ([`tile_ortho`]).
pub fn tile_package(pkg: &WorldPackage, key: TileKey) -> WorldPackage {
    let keep = BTreeSet::from([key]);
    let mut p = pkg.cut(&keep);
    p.graph = None;
    p.routes = Vec::new();
    p.places = None;
    p.traffic = None;
    p.aero = None;
    p.region = None;
    p.time_zone = None;
    p.look.palette = None;
    p.look.tunnels = None;
    p.look.road_layers = None;
    p.look.ortho = None;
    p.junctions = pkg.junctions.as_ref().and_then(|j| {
        let s = j.strip_edges.as_ref()?;
        let tiles: BTreeMap<TileKey, Vec<u32>> = s
            .tiles
            .get(&key)
            .map(|v| (key, v.clone()))
            .into_iter()
            .collect();
        (!tiles.is_empty()).then(|| {
            Arc::new(JunctionData {
                index: None,
                strip_edges: Some(StripEdges {
                    fingerprint: s.fingerprint,
                    tiles,
                }),
                mini_roundabouts: None,
                wire: None,
            })
        })
    });
    p
}

/// The tile's part of the orthophoto corridor (`ORTC` with this tile
/// only), if it has one.
pub fn tile_ortho(pkg: &WorldPackage, key: TileKey) -> Option<crate::ortho::OrthoCorridor> {
    let c = pkg.look.ortho.as_ref()?;
    let t = c.tiles.get(&key)?;
    Some(crate::ortho::OrthoCorridor {
        tiles: BTreeMap::from([(key, t.clone())]),
        ..c.clone()
    })
}
