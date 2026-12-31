//! The road graph in 8 km blocks by vertex key (`OCWBLK03`, spec 4.7.5
//! E1): a block names its vertices by a **stable key** and its edges by
//! their stable ids, and nothing in it depends on the rest of the zone –
//! no whole-zone vertex index, edge index or fingerprint (the
//! whole numbering of `OCWBLK02`). A road changed in one block changes
//! that block's file and no other (and its neighbour's only where a road
//! crossing their border changed).
//!
//! - **Vertex keys** ([`graph_keys`]): a vertex's key is a hash of its UTM
//!   position in millimetres ([`vertex_key`], with [`KEY_FLAG`] – never an
//!   OSM node id); two vertices at the same millimetre get the second a
//!   salted key, in the order of their roads' ids. A point where the cut
//!   splits an edge at a block line is keyed by the edge's id and its
//!   position ([`cut_key`]) – the same formulas as the roads pass's border
//!   contracts (`ocw_worldgen::road_blocks`).
//! - **A block** ([`cut_graph_keyed`]): the edges whose pieces lie in it
//!   (an edge crossing a block line is cut there, as the 16 km cut does;
//!   a roads file built with `--block-km 8` is already cut, so nothing is
//!   cut and every edge keeps its id), its own vertices (owned: their
//!   position is in the block) and copies of the far ends of its edges
//!   (not owned), all with their key and their **degree in the zone's
//!   graph** – a part of the blocks knows a vertex is complete when it
//!   holds that many roads there, else the vertex is a frontier (the road
//!   goes on in a block not loaded). Vertices are stored by growing key,
//!   edges by growing id: the bytes do not depend on the order of the
//!   zone's graph.
//! - **The block's records** – junction rules, places, mini-roundabouts –
//!   name vertices and edges by an index into the block's **key table**:
//!   the block's vertices, then the keys of vertices in other blocks they
//!   name ([`KeyedInfo::extra_keys`]); likewise edges by the block's edges,
//!   then other edges' ids ([`KeyedInfo::extra_ids`]). A part maps each
//!   index through the key or id to its own numbering
//!   ([`super::part::GraphPart`]).

use std::collections::{BTreeMap, HashMap};

use super::cut::{BlockGraph, CutInfo, piece_id, piece_profile, pieces};
use super::{BLOCK_TILES, GridBlock};
use crate::geo::UtmFrame;
use crate::graph::{Edge, EdgeId, RoadGraph, VertexId, fnv1a};
use crate::graph_route::{GraphRoute, RouteStep};
use crate::junction::section::{JunctionIndex, MiniRoundabouts, StoredRule};
use crate::package::Bytes;
use crate::tunnels::{Section, TunnelSections};

/// The flag bit of every hashed vertex key (W2: a key made from a
/// position never equals an OSM node id).
pub const KEY_FLAG: u64 = 1 << 63;
/// The cut record's layout of an `OCWBLK03` block.
pub const KEYED_LAYOUT: u32 = 2;
/// [`KeyedInfo::flags`]: the vertex's position lies in this block (its
/// junction records are this block's).
pub const OWNED: u8 = 1;
/// [`KeyedInfo::flags`]: the road leaves the built region there.
pub const REGION_BOUNDARY: u8 = 2;

fn mm(x: f64) -> i64 {
    (x * 1000.0).round() as i64
}

/// The key of a vertex at UTM (E, N) metres (by its position in mm).
pub fn vertex_key(e: f64, n: f64) -> u64 {
    let mut b = Vec::with_capacity(20);
    b.extend(b"vtx");
    b.extend(mm(e).to_le_bytes());
    b.extend(mm(n).to_le_bytes());
    fnv1a(&b) | KEY_FLAG
}

/// The key of the point where edge `id` is cut at UTM (E, N) metres.
pub fn cut_key(id: EdgeId, e: f64, n: f64) -> u64 {
    let mut b = Vec::with_capacity(28);
    b.extend(b"cut");
    b.extend(id.0.to_le_bytes());
    b.extend(mm(e).to_le_bytes());
    b.extend(mm(n).to_le_bytes());
    fnv1a(&b) | KEY_FLAG
}

fn salted(key: u64, n: u32) -> u64 {
    let mut b = Vec::with_capacity(15);
    b.extend(key.to_le_bytes());
    b.extend(b"dup");
    b.extend(n.to_le_bytes());
    fnv1a(&b) | KEY_FLAG
}

/// Each vertex's key in `frame` ([`vertex_key`]; a second vertex at the
/// same millimetre gets a salted key, in the order of the ids of its
/// roads, then of its index).
pub fn graph_keys(g: &RoadGraph, frame: &UtmFrame) -> Vec<u64> {
    let mut keys: Vec<u64> = g
        .vertices
        .iter()
        .map(|p| vertex_key(frame.easting0 + p[0], frame.northing0 - p[1]))
        .collect();
    let mut by: HashMap<u64, Vec<usize>> = HashMap::new();
    for (v, &k) in keys.iter().enumerate() {
        by.entry(k).or_default().push(v);
    }
    let mut dups: Vec<Vec<usize>> = by.into_values().filter(|v| v.len() > 1).collect();
    if dups.is_empty() {
        return keys;
    }
    dups.sort();
    let adj = g.adjacency();
    for group in dups {
        let mut order: Vec<(Vec<u64>, usize)> = group
            .iter()
            .map(|&v| {
                let mut ids: Vec<u64> = adj[v].iter().map(|&e| g.edges[e].id.0).collect();
                ids.sort_unstable();
                (ids, v)
            })
            .collect();
        order.sort();
        for (n, (_, v)) in order.into_iter().enumerate().skip(1) {
            keys[v] = salted(keys[v], n as u32);
        }
    }
    keys
}

/// An `OCWBLK03` block's numbering (its cut record, layout 2).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct KeyedInfo {
    /// Per local vertex: its key, its degree in the zone's graph and its
    /// flags ([`OWNED`], [`REGION_BOUNDARY`]).
    pub keys: Vec<u64>,
    pub degree: Vec<u16>,
    pub flags: Vec<u8>,
    /// Per local edge: the zone's edge it is (or is a piece of) by id, the
    /// piece and the number of pieces (1 of 1: the edge whole).
    pub pieces: Vec<(u64, u16, u16)>,
    /// Vertices of other blocks the block's records name (key table
    /// entries after the block's own vertices).
    pub extra_keys: Vec<u64>,
    /// Edges of other blocks the block's records name (by id, after the
    /// block's own edges).
    pub extra_ids: Vec<u64>,
}

impl KeyedInfo {
    /// The key of key-table entry `i`.
    pub fn table_key(&self, i: u32) -> Option<u64> {
        let i = i as usize;
        match self.keys.get(i) {
            Some(&k) => Some(k),
            None => self.extra_keys.get(i - self.keys.len()).copied(),
        }
    }

    /// The edge id of id-table entry `i` of a block with graph `g`.
    pub fn table_id(&self, g: &RoadGraph, i: u32) -> Option<u64> {
        let i = i as usize;
        match g.edges.get(i) {
            Some(e) => Some(e.id.0),
            None => self.extra_ids.get(i - g.edges.len()).copied(),
        }
    }
}

/// Writes the cut record of an `OCWBLK03` block:
///
/// ```text
/// layout version u32 (2)
/// block name: u16 length + UTF-8 ("32N/456/5400/8")
/// local vertices: count u32, per vertex its key u64, its degree in the
///   zone's graph u16 and flags u8 (1 owned, 2 region boundary)
/// local edges: count u32, per edge the zone's edge id u64, piece u16,
///   pieces u16
/// extra keys: count u32 + keys u64 (vertices of other blocks the
///   block's records name)
/// extra ids: count u32 + ids u64 (edges of other blocks they name)
/// ```
pub fn write_keyed(block: &GridBlock, k: &KeyedInfo, b: &mut Vec<u8>) {
    b.extend(KEYED_LAYOUT.to_le_bytes());
    let name = block.name();
    b.extend((name.len() as u16).to_le_bytes());
    b.extend(name.as_bytes());
    b.extend((k.keys.len() as u32).to_le_bytes());
    for i in 0..k.keys.len() {
        b.extend(k.keys[i].to_le_bytes());
        b.extend(k.degree[i].to_le_bytes());
        b.push(k.flags[i]);
    }
    b.extend((k.pieces.len() as u32).to_le_bytes());
    for &(id, p, n) in &k.pieces {
        b.extend(id.to_le_bytes());
        b.extend(p.to_le_bytes());
        b.extend(n.to_le_bytes());
    }
    b.extend((k.extra_keys.len() as u32).to_le_bytes());
    for x in &k.extra_keys {
        b.extend(x.to_le_bytes());
    }
    b.extend((k.extra_ids.len() as u32).to_le_bytes());
    for x in &k.extra_ids {
        b.extend(x.to_le_bytes());
    }
}

/// Reads [`write_keyed`]'s payload after its layout version.
pub(crate) fn read_keyed(r: &mut Bytes<'_>) -> Result<CutInfo, String> {
    let len = usize::from(u16::from_le_bytes(r.arr()?));
    let name = String::from_utf8(r.take(len)?.to_vec()).map_err(|e| e.to_string())?;
    let block = GridBlock::parse(&name).ok_or_else(|| format!("{name}: not a block name"))?;
    let n = r.u32()? as usize;
    let mut k = KeyedInfo {
        keys: Vec::with_capacity(n.min(1 << 20)),
        degree: Vec::with_capacity(n.min(1 << 20)),
        flags: Vec::with_capacity(n.min(1 << 20)),
        ..Default::default()
    };
    for _ in 0..n {
        k.keys.push(r.u64()?);
        k.degree.push(u16::from_le_bytes(r.arr()?));
        k.flags.push(r.u8()?);
    }
    let n = r.u32()? as usize;
    k.pieces.reserve(n.min(1 << 20));
    for _ in 0..n {
        k.pieces.push((
            r.u64()?,
            u16::from_le_bytes(r.arr()?),
            u16::from_le_bytes(r.arr()?),
        ));
    }
    let n = r.u32()? as usize;
    k.extra_keys = (0..n).map(|_| r.u64()).collect::<Result<_, _>>()?;
    let n = r.u32()? as usize;
    k.extra_ids = (0..n).map(|_| r.u64()).collect::<Result<_, _>>()?;
    r.finish("graph block")?;
    Ok(CutInfo {
        block,
        vertex_count: 0,
        edge_count: 0,
        fingerprint: 0,
        vertices: Vec::new(),
        edges: Vec::new(),
        whole_edges: Vec::new(),
        whole_vertices: Vec::new(),
        whole: RoadGraph::default(),
        routes: Vec::new(),
        keyed: Some(k),
    })
}

/// What [`cut_graph_keyed`] gives besides the blocks: each vertex's key
/// and the ids of each edge's pieces (one: the edge whole, its own id) –
/// to put the package's records into the blocks' key tables.
#[derive(Debug, Clone, Default)]
pub struct KeyedCut {
    pub keys: Vec<u64>,
    pub pieces: Vec<Vec<EdgeId>>,
    /// Per zone edge: where each of its pieces starts (metres along it).
    pub starts: Vec<Vec<f64>>,
    /// Edges cut at a block line here (a roads file not built with
    /// `--block-km 8`).
    pub edges_cut: usize,
}

/// TUNL stores distances as f32, while the block cut uses f64. A boundary
/// which rounds to the cut belongs exactly there. Otherwise a tiny extra
/// section can grow a full tunnel collar on the other side of the cut.
fn piece_sections(sections: &[Section], start: f64, end: f64, len: f64) -> Option<Vec<Section>> {
    let local = |s: f64| {
        if s <= start {
            0.0
        } else if s >= end {
            len
        } else if s as f32 == start as f32 {
            0.0
        } else if s as f32 == end as f32 {
            len
        } else {
            s - start
        }
    };
    // A key tells the renderer that the road surface is already drawn.
    // If a regional build only sampled part of this piece, leave the
    // whole piece to the terrain fallback instead of suppressing its floor.
    let mut out = Vec::new();
    let mut covered = 0.0_f64;
    for s in sections {
        if !s.from.is_finite() || !s.to.is_finite() {
            return None;
        }
        let (from, to) = (local(s.from), local(s.to));
        if to as f32 <= from as f32 {
            continue;
        }
        if from as f32 != covered as f32 {
            return None;
        }
        out.push(Section {
            from: covered,
            to,
            kind: s.kind,
        });
        covered = to;
    }
    (!out.is_empty() && covered as f32 == len as f32).then_some(out)
}

impl KeyedCut {
    /// The id the zone's edge `e` has in the blocks near its vertex
    /// `near` (the piece at that end; else its first piece).
    pub fn edge_id(&self, g: &RoadGraph, e: u32, near: Option<u32>) -> Option<u64> {
        let ps = self.pieces.get(e as usize)?;
        let edge = &g.edges[e as usize];
        let at = match near {
            Some(v) if edge.to.0 == v && edge.from.0 != v => ps.len() - 1,
            _ => 0,
        };
        ps.get(at).map(|id| id.0)
    }

    /// A keyed block keeps its road pieces when the rider loads the next
    /// block. Store the tunnel sections under the id the rider looks up,
    /// measuring both ends from the start of that piece.
    pub(super) fn tunnel_sections(
        &self,
        source: &TunnelSections,
        by_id: &BTreeMap<EdgeId, usize>,
        local: &RoadGraph,
        info: &KeyedInfo,
    ) -> TunnelSections {
        let mut out = TunnelSections::default();
        for (edge, &(id, k, n)) in local.edges.iter().zip(&info.pieces) {
            let Some(sections) = source.edges.get(&id) else {
                continue;
            };
            if n == 1 {
                out.edges.insert(edge.id.0, sections.clone());
                continue;
            }
            let starts = &self.starts[by_id[&EdgeId(id)]];
            let start = starts[usize::from(k)];
            let len = edge.length_m();
            let end = starts
                .get(usize::from(k) + 1)
                .copied()
                .unwrap_or(start + len);
            if let Some(clipped) = piece_sections(sections, start, end, len) {
                out.edges.insert(edge.id.0, clipped);
            }
        }
        out
    }

    /// `r` on the cut graph: each step along an edge cut here becomes the
    /// steps along its pieces (in the step's direction), so a route stored
    /// by the zone's ids rides the keyed blocks (spec 4.7.5 E1). Steps on
    /// edges not cut, U-turns and off-road parts stay as they are.
    pub fn split_route(&self, g: &RoadGraph, r: &GraphRoute) -> GraphRoute {
        let by_id: HashMap<EdgeId, usize> =
            g.edges.iter().enumerate().map(|(i, e)| (e.id, i)).collect();
        let mut steps = Vec::with_capacity(r.steps.len());
        for s in &r.steps {
            let RouteStep::Edge { id, from_m, to_m } = *s else {
                steps.push(s.clone());
                continue;
            };
            let Some(&e) = by_id.get(&id) else {
                steps.push(s.clone());
                continue;
            };
            let (ids, starts) = (&self.pieces[e], &self.starts[e]);
            if ids.len() <= 1 {
                steps.push(s.clone());
                continue;
            }
            let total = g.edges[e].length_m();
            let (lo, hi) = (from_m.min(to_m), from_m.max(to_m));
            let mut seg = Vec::new();
            for k in 0..ids.len() {
                let a = starts[k];
                let b = starts.get(k + 1).copied().unwrap_or(total);
                let (x, y) = (lo.max(a), hi.min(b));
                if y > x + 1e-9 {
                    let len = b - a;
                    seg.push((ids[k], (x - a).clamp(0.0, len), (y - a).clamp(0.0, len)));
                }
            }
            if seg.is_empty() {
                // A step of no length: on the piece holding it.
                let k = starts.iter().rposition(|&a| a <= lo).unwrap_or(0);
                let a = starts[k];
                seg.push((ids[k], from_m - a, to_m - a));
                steps.extend(seg.into_iter().map(|(id, f, t)| RouteStep::Edge {
                    id,
                    from_m: f,
                    to_m: t,
                }));
                continue;
            }
            if from_m > to_m {
                seg.reverse();
                for x in &mut seg {
                    std::mem::swap(&mut x.1, &mut x.2);
                }
            }
            steps.extend(seg.into_iter().map(|(id, f, t)| RouteStep::Edge {
                id,
                from_m: f,
                to_m: t,
            }));
        }
        GraphRoute { steps, ..r.clone() }
    }
}

/// An edge of a block with its ends as keys and its piece record (whole
/// id, piece number, piece count).
type KeyedEdge = (Edge, u64, u64, (u64, u16, u16));

struct Acc {
    /// Key → (position, degree, flags).
    verts: BTreeMap<u64, ([f64; 2], u16, u8)>,
    /// Edges with their ends as keys, and the piece record.
    edges: Vec<KeyedEdge>,
}

/// `g` cut into the 8 km blocks of `frame` with every vertex keyed (see
/// the module).
pub fn cut_graph_keyed(
    g: &RoadGraph,
    frame: &UtmFrame,
) -> (BTreeMap<GridBlock, BlockGraph>, KeyedCut) {
    let size = BLOCK_TILES;
    let keys = graph_keys(g, frame);
    let mut degree = vec![0u16; g.vertices.len()];
    for e in &g.edges {
        degree[e.from.0 as usize] = degree[e.from.0 as usize].saturating_add(1);
        if e.to != e.from {
            degree[e.to.0 as usize] = degree[e.to.0 as usize].saturating_add(1);
        }
    }
    let boundary = |v: VertexId| {
        if g.boundary_vertices.contains(&v) {
            REGION_BOUNDARY
        } else {
            0
        }
    };
    let new = || Acc {
        verts: BTreeMap::new(),
        edges: Vec::new(),
    };
    let mut acc: BTreeMap<GridBlock, Acc> = BTreeMap::new();
    for (i, &p) in g.vertices.iter().enumerate() {
        let b = GridBlock::at_size(frame, p, size);
        acc.entry(b).or_insert_with(new).verts.insert(
            keys[i],
            (p, degree[i], OWNED | boundary(VertexId(i as u32))),
        );
    }
    let abs = |p: [f64; 2]| (frame.easting0 + p[0], frame.northing0 - p[1]);
    let mut out_pieces = Vec::with_capacity(g.edges.len());
    let mut out_starts = Vec::with_capacity(g.edges.len());
    let mut edges_cut = 0;
    for e in &g.edges {
        let ps = pieces(frame, e, size);
        let n = ps.len();
        if n > 1 {
            edges_cut += 1;
        }
        let total = e.length_m();
        let mut ids = Vec::with_capacity(n);
        for (k, piece) in ps.iter().enumerate() {
            let a = acc.entry(piece.block).or_insert_with(new);
            let mut end = |at_start: bool| -> u64 {
                let real = if at_start { k == 0 } else { k == n - 1 };
                if real {
                    let v = if at_start { e.from } else { e.to };
                    let key = keys[v.0 as usize];
                    a.verts.entry(key).or_insert((
                        g.vertices[v.0 as usize],
                        degree[v.0 as usize],
                        boundary(v),
                    ));
                    return key;
                }
                let p = if at_start {
                    piece.points[0]
                } else {
                    *piece.points.last().expect("two points")
                };
                let (pe, pn) = abs(p);
                let key = cut_key(e.id, pe, pn);
                a.verts.entry(key).or_insert((p, 2, 0));
                key
            };
            let from = end(true);
            let to = end(false);
            let (id, edge) = if n == 1 {
                (e.id, e.clone())
            } else {
                let len: f64 = piece
                    .points
                    .windows(2)
                    .map(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]))
                    .sum();
                let id = piece_id(e.id, k as u16);
                (
                    id,
                    Edge {
                        id,
                        from: VertexId(0),
                        to: VertexId(0),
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
                        boundary: e.boundary,
                        oneway: e.oneway,
                        bike: e.bike,
                        osm_way: e.osm_way,
                        profile: piece_profile(e, piece.start_m, len),
                    },
                )
            };
            ids.push(id);
            a.edges.push((edge, from, to, (e.id.0, k as u16, n as u16)));
        }
        out_pieces.push(ids);
        out_starts.push(ps.iter().map(|p| p.start_m).collect());
    }
    let mut out = BTreeMap::new();
    for (block, a) in acc {
        let mut graph = RoadGraph::default();
        let mut info = KeyedInfo::default();
        let mut local: HashMap<u64, u32> = HashMap::with_capacity(a.verts.len());
        for (key, (p, deg, flags)) in a.verts {
            let v = graph.vertices.len() as u32;
            local.insert(key, v);
            graph.vertices.push(p);
            // A block read alone ends at every copy of another block's
            // vertex, as at the region's border.
            if flags & OWNED == 0 || flags & REGION_BOUNDARY != 0 {
                graph.boundary_vertices.insert(VertexId(v));
            }
            info.keys.push(key);
            info.degree.push(deg);
            info.flags.push(flags);
        }
        let mut edges = a.edges;
        edges.sort_by_key(|x| x.0.id.0);
        for (mut e, f, t, piece) in edges {
            e.from = VertexId(local[&f]);
            e.to = VertexId(local[&t]);
            graph.edges.push(e);
            info.pieces.push(piece);
        }
        out.insert(
            block,
            BlockGraph {
                graph,
                info: CutInfo {
                    block,
                    vertex_count: 0,
                    edge_count: 0,
                    fingerprint: 0,
                    vertices: Vec::new(),
                    edges: Vec::new(),
                    whole_edges: Vec::new(),
                    whole_vertices: Vec::new(),
                    whole: RoadGraph::default(),
                    routes: Vec::new(),
                    keyed: Some(info),
                },
            },
        );
    }
    (
        out,
        KeyedCut {
            keys,
            pieces: out_pieces,
            starts: out_starts,
            edges_cut,
        },
    )
}

/// Where each zone edge lies in the 8 km blocks: its pieces' ids and
/// blocks (one piece, its own id, for an edge not crossing a line) – what
/// a tile file names its strips' edges by (`RDGI`, spec 4.7.5 E1).
#[derive(Debug, Clone, Default)]
pub struct PieceTable {
    pub ids: Vec<Vec<EdgeId>>,
    pub blocks: Vec<Vec<GridBlock>>,
}

impl PieceTable {
    /// The table of `g` in `frame`.
    pub fn of(g: &RoadGraph, frame: &UtmFrame) -> Self {
        let mut t = Self::default();
        for e in &g.edges {
            let ps = pieces(frame, e, BLOCK_TILES);
            let n = ps.len();
            t.ids.push(
                (0..n)
                    .map(|k| {
                        if n == 1 {
                            e.id
                        } else {
                            piece_id(e.id, k as u16)
                        }
                    })
                    .collect(),
            );
            t.blocks.push(ps.iter().map(|p| p.block).collect());
        }
        t
    }

    /// The id zone edge `e` has in `block` (its first piece there; its
    /// first piece when none lies there).
    pub fn id_in(&self, e: usize, block: GridBlock) -> Option<EdgeId> {
        let ids = self.ids.get(e)?;
        let k = self.blocks[e].iter().position(|&b| b == block).unwrap_or(0);
        ids.get(k).copied()
    }
}

/// The key and id tables of one block while its records are put in.
pub(crate) struct Tables<'a> {
    pub info: &'a mut KeyedInfo,
    vertex_ix: HashMap<u64, u32>,
    edge_ix: HashMap<u64, u32>,
    edges: u32,
}

impl<'a> Tables<'a> {
    pub fn new(info: &'a mut KeyedInfo, g: &RoadGraph) -> Self {
        let mut vertex_ix: HashMap<u64, u32> = info
            .keys
            .iter()
            .enumerate()
            .map(|(i, &k)| (k, i as u32))
            .collect();
        let nv = info.keys.len() as u32;
        for (i, &k) in info.extra_keys.iter().enumerate() {
            vertex_ix.insert(k, nv + i as u32);
        }
        let mut edge_ix: HashMap<u64, u32> = g
            .edges
            .iter()
            .enumerate()
            .map(|(i, e)| (e.id.0, i as u32))
            .collect();
        let ne = g.edges.len() as u32;
        for (i, &id) in info.extra_ids.iter().enumerate() {
            edge_ix.insert(id, ne + i as u32);
        }
        Self {
            info,
            vertex_ix,
            edge_ix,
            edges: ne,
        }
    }

    /// The table index of the vertex keyed `key` (added if new).
    pub fn vertex(&mut self, key: u64) -> u32 {
        if let Some(&i) = self.vertex_ix.get(&key) {
            return i;
        }
        let i = (self.info.keys.len() + self.info.extra_keys.len()) as u32;
        self.info.extra_keys.push(key);
        self.vertex_ix.insert(key, i);
        i
    }

    /// The table index of the edge `id` (added if new).
    pub fn edge(&mut self, id: u64) -> u32 {
        if let Some(&i) = self.edge_ix.get(&id) {
            return i;
        }
        let i = self.edges + self.info.extra_ids.len() as u32;
        self.info.extra_ids.push(id);
        self.edge_ix.insert(id, i);
        i
    }

    /// The vertex count of the key table.
    pub fn vertex_count(&self) -> u32 {
        (self.info.keys.len() + self.info.extra_keys.len()) as u32
    }
}

/// `ix`'s rules and places mapped through `fv` (vertices) and `fe`
/// (edges, with the rule's vertex as the end to look from); a record that
/// names something `fv` / `fe` do not know is left out.
pub fn map_index(
    ix: &JunctionIndex,
    keep_rule: impl Fn(u32) -> bool,
    keep_place: impl Fn(&crate::junction::place::StoredPlace) -> bool,
    mut fv: impl FnMut(u32) -> Option<u32>,
    mut fe: impl FnMut(u32, Option<u32>) -> Option<u32>,
) -> (
    Vec<(u32, StoredRule)>,
    Vec<crate::junction::place::StoredPlace>,
) {
    let mut rules = Vec::new();
    for r in ix.rules.iter() {
        let (w, rule) = &*r;
        if !keep_rule(*w) {
            continue;
        }
        let Some(lv) = fv(*w) else { continue };
        let near = Some(*w);
        let mapped = match rule {
            StoredRule::Mitre => Some(StoredRule::Mitre),
            StoredRule::Member(m) => fv(*m).map(StoredRule::Member),
            StoredRule::Patch(p) => (|| {
                let mut p = p.clone();
                for a in &mut p.arms {
                    a.edge = fe(a.edge, near)?;
                }
                p.members = p
                    .members
                    .iter()
                    .map(|&m| fv(m))
                    .collect::<Option<Vec<u32>>>()?;
                p.inner = p
                    .inner
                    .iter()
                    .map(|&e| fe(e, near))
                    .collect::<Option<Vec<u32>>>()?;
                p.run_on = p
                    .run_on
                    .iter()
                    .map(|&m| fv(m))
                    .collect::<Option<Vec<u32>>>()?;
                p.run_on.sort_unstable();
                Some(StoredRule::Patch(p))
            })(),
        };
        if let Some(r) = mapped {
            rules.push((lv, r));
        }
    }
    let mut places = Vec::new();
    for place in ix.places.iter() {
        if !keep_place(&place) {
            continue;
        }
        let mapped = (|| {
            let mut p = place.clone().into_owned();
            for m in &mut p.members {
                m.edge = fe(m.edge, None)?;
            }
            for m in &mut p.mouths {
                m.edges = m
                    .edges
                    .iter()
                    .map(|&e| fe(e, None))
                    .collect::<Option<Vec<u32>>>()?;
            }
            for s in &mut p.sides {
                s.edge = fe(s.edge, None)?;
            }
            p.surfaces = p
                .surfaces
                .iter()
                .map(|&v| fv(v))
                .collect::<Option<Vec<u32>>>()?;
            Some(p)
        })();
        places.extend(mapped);
    }
    rules.sort_by_key(|r| r.0);
    rules.dedup_by_key(|r| r.0);
    (rules, places)
}

/// The block's share of the zone's junction rules (`ix`, whole
/// numbering) and mini-roundabouts in the block's key table: the rules of
/// its owned vertices and the places `keep_place` gives it.
pub(crate) fn block_records(
    g: &RoadGraph,
    cut: &KeyedCut,
    t: &mut Tables<'_>,
    owned: &impl Fn(u32) -> bool,
    ix: Option<&JunctionIndex>,
    keep_place: impl Fn(&crate::junction::place::StoredPlace) -> bool,
    minis: Option<&MiniRoundabouts>,
) -> (Option<JunctionIndex>, Option<MiniRoundabouts>) {
    let cell = std::cell::RefCell::new(&mut *t);
    let index = ix.map(|ix| {
        let (rules, places) = map_index(
            ix,
            owned,
            keep_place,
            |w| {
                cut.keys
                    .get(w as usize)
                    .map(|&k| cell.borrow_mut().vertex(k))
            },
            |e, near| cut.edge_id(g, e, near).map(|id| cell.borrow_mut().edge(id)),
        );
        JunctionIndex {
            flags: ix.flags,
            fingerprint: 0,
            vertex_count: 0,
            rules: rules.into(),
            places: places.into(),
        }
    });
    let minis = minis.map(|m| {
        let mut vertices: Vec<u32> = m
            .vertices
            .iter()
            .copied()
            .filter(|&v| owned(v))
            .filter_map(|v| {
                cut.keys
                    .get(v as usize)
                    .map(|&k| cell.borrow_mut().vertex(k))
            })
            .collect();
        vertices.sort_unstable();
        vertices.dedup();
        MiniRoundabouts {
            vertex_count: 0,
            vertices,
        }
    });
    let t = cell.into_inner();
    let count = t.vertex_count();
    (
        index.map(|mut i| {
            i.vertex_count = count;
            i
        }),
        minis.map(|mut m| {
            m.vertex_count = count;
            m
        }),
    )
}

/// The identity of a zone's road blocks (what Hello and Welcome compare
/// for a ride on `OCWBLK03` blocks, spec 4.7.5 E1): FNV-1a 64 over each
/// block's name and SHA-256, by name. The same on the server and every
/// client of one version, whichever blocks each holds.
pub fn blocks_identity<'a>(blocks: impl IntoIterator<Item = (&'a str, &'a [u8; 32])>) -> u64 {
    let mut list: Vec<(&str, &[u8; 32])> = blocks.into_iter().collect();
    list.sort();
    let mut b = Vec::with_capacity(list.len() * 56);
    b.extend(b"ocw-road-blocks-3");
    for (name, sha) in list {
        b.extend((name.len() as u16).to_le_bytes());
        b.extend(name.as_bytes());
        b.extend(sha);
    }
    fnv1a(&b)
}
