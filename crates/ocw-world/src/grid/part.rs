//! A part of a grid zone's road graph: the graph blocks near a rider,
//! joined, and how the protocol names its vertices (spec 4.7.4 *The
//! browser's lean grid ride*, 4.7.5 E1).
//!
//! **`OCWBLK03` blocks (spec 4.7.5 E1): by vertex key.** Every block
//! names its vertices by a stable key and its edges by id
//! ([`super::keyed`]); the part numbers them in the order the blocks came
//! (a block added later appends its own, so every index made before stays
//! valid and the ride's paths keep riding) and joins a vertex two blocks
//! hold by its key. A vertex is complete when the part holds as many roads
//! there as the zone's graph has (the block records each vertex's
//! degree); until then it is a *frontier* vertex and counts as a boundary
//! vertex (the road goes on in a block not loaded). A turn intent names the
//! junction's key, the network names the zone's road blocks by
//! [`super::keyed::blocks_identity`] (set by the loader:
//! [`GraphPart::set_identity`]), and the blocks' stored junction rules and
//! places (in each block's key table) are mapped onto the part
//! ([`GraphPart::junctions`]). The game server joins all of a zone's
//! blocks the same way ([`super::assemble`]), so both name every junction
//! alike whichever blocks each holds.
//!
//! **Dropping blocks (spec 4.7.5 E2): slots.** A keyed part also drops
//! blocks ([`GraphPart::drop_block`]) – the blocks behind a rider on a
//! long ride – and keeps every index it gave out: a dropped road's slot
//! becomes a *tombstone* (no points, no profile, both ends at one sink
//! vertex no live road touches; [`crate::graph::Edge::is_tombstone`]), a
//! vertex no loaded block holds any more is retired with its key, and a
//! block that comes back takes its roads' and vertices' old slots again (by
//! id and key). So a path, a plan or a junction index made before a drop
//! names the same road after it; a slot is never given to another road.
//! [`GraphPart::generation`] counts the changes; [`GraphPart::stats`]
//! says what is live and what the tombstones cost (the memory bound:
//! [`BlockFeed`](super::feed::BlockFeed) keeps the number of loaded blocks
//! down, a tombstone costs about 0.2 kB).
//!
//! **`OCWBLK02` blocks (16 km, read until the old grids are gone – spec
//! 4.7.5 Q1 (b)): the whole graph's numbering.** A game server rides the
//! whole zone graph ([`super::cut::heal`]): its junctions are vertex
//! indices of that graph and its paths stable edge ids. The part keeps for
//! each vertex and edge its index in the whole graph: a turn intent names
//! the whole graph's vertex, the network the whole graph's fingerprint;
//! each block brings the edges cut at its border whole (their far ends
//! included), whose far ends are the frontier until their block comes.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use super::GridBlock;
use super::cut::{BlockGraph, CUT_POINT};
use crate::graph::{RoadGraph, VertexId};
use crate::junction::place::StoredPlace;
use crate::junction::records::{NO_NAME, Names};
use crate::junction::section::{JunctionData, JunctionIndex, MiniRoundabouts, StoredRule};

/// How the protocol names a part's vertices and edges (spec 4.7.4 *The
/// browser's lean grid ride*, 4.7.5 E1): by vertex key for `OCWBLK03`
/// blocks ([`Self::keyed`]), else by the whole zone graph's indices
/// (`OCWBLK02`); and the identity Hello and Welcome compare.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WireNumbering {
    /// `OCWBLK03`: the zone's road blocks' identity
    /// ([`super::keyed::blocks_identity`]); `OCWBLK02`: the whole graph's
    /// [`RoadGraph::fingerprint`].
    pub fingerprint: u64,
    /// The part's vertices are named by key (`OCWBLK03`).
    pub keyed: bool,
    /// `OCWBLK02`: the whole graph's size (0 for a keyed part).
    pub vertex_count: u32,
    pub edge_count: u32,
    /// `OCWBLK02`: local vertex → whole vertex.
    pub vertices: Vec<u32>,
    /// `OCWBLK02`: local edge → whole edge.
    pub edges: Vec<u32>,
    vertex_of: HashMap<u32, u32>,
    edge_of: HashMap<u32, u32>,
    /// `OCWBLK03`: local vertex → key.
    pub keys: Vec<u64>,
    key_of: HashMap<u64, u32>,
    /// The part's frontier ([`GraphPart::frontier`], local vertices): the
    /// boundary vertices that are only a block's cut – the road goes on in
    /// a block not loaded – not the edge of the built world (spec 4.7.5
    /// E5, [`crate::network::RoadNetwork::at_built_edge`]).
    pub frontier: BTreeSet<u32>,
}

impl WireNumbering {
    /// The whole graph's index of local vertex `v` (`OCWBLK02`; `u32::MAX`
    /// for a keyed part: the wire names its key, [`Self::vertex_key`]).
    pub fn wire_vertex(&self, v: VertexId) -> u32 {
        self.vertices.get(v.0 as usize).copied().unwrap_or(u32::MAX)
    }

    /// The local vertex of the whole graph's vertex `w` (`None`: not in
    /// this part, or a keyed part).
    pub fn local_vertex(&self, w: u32) -> Option<VertexId> {
        self.vertex_of.get(&w).map(|&v| VertexId(v))
    }

    /// The key of local vertex `v` (a keyed part).
    pub fn vertex_key(&self, v: VertexId) -> Option<u64> {
        self.keys.get(v.0 as usize).copied()
    }

    /// The local vertex keyed `k` (`None`: not in this part).
    pub fn vertex_of_key(&self, k: u64) -> Option<VertexId> {
        self.key_of.get(&k).map(|&v| VertexId(v))
    }

    /// The local edge of the whole graph's edge `w` (`None`: not in this
    /// part, or a keyed part – its edges are named by id).
    pub fn local_edge(&self, w: u32) -> Option<usize> {
        self.edge_of.get(&w).map(|&e| e as usize)
    }

    /// The whole graph's index of local edge `e`.
    pub fn wire_edge(&self, e: usize) -> u32 {
        self.edges.get(e).copied().unwrap_or(u32::MAX)
    }

    /// Whether local vertex `v` is only a block's cut ([`Self::frontier`]).
    pub fn is_frontier(&self, v: VertexId) -> bool {
        self.frontier.contains(&v.0)
    }
}

/// One block's stored junction records and, for a keyed block, its key
/// and id tables (what its indices name).
#[derive(Debug, Clone)]
struct BlockRecords {
    block: GridBlock,
    data: Arc<JunctionData>,
    tables: Option<(Vec<u64>, Vec<u64>)>,
}

/// Keyed: the vertex and edge slots a loaded block holds, and the keys it
/// owns (what [`GraphPart::drop_block`] gives back).
#[derive(Debug, Clone, Default)]
struct Held {
    vertices: Vec<u32>,
    edges: Vec<u32>,
    owned: Vec<u64>,
    /// Its pieces of roads cut at a block line: (the whole road's id, the
    /// piece, the number of pieces).
    cut: Vec<(u64, u16, u16)>,
}

/// What a part holds (spec 4.7.5 E2: the resident-block counter).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PartStats {
    /// Blocks loaded now, added and dropped so far.
    pub blocks: usize,
    pub added: u64,
    pub dropped: u64,
    /// Live vertices and edges, and the slots (live and tombstones).
    pub live_vertices: usize,
    pub live_edges: usize,
    pub vertex_slots: usize,
    pub edge_slots: usize,
    /// About the bytes of the live roads (points, profiles, names) and of
    /// the tombstones.
    pub live_bytes: u64,
    pub tombstone_bytes: u64,
}

/// A part of a zone's graph, grown block by block (see the module).
#[derive(Debug, Clone, Default)]
pub struct GraphPart {
    /// Shared with the ride's package and network ([`Self::graph`]): one
    /// copy while nothing changes. A block added or dropped copies it once
    /// (the ride keeps the graph it is on until the new network is there).
    graph: Arc<RoadGraph>,
    numbering: WireNumbering,
    /// `OCWBLK02`: whole vertices owned by a loaded block (their every
    /// edge is here).
    owned: BTreeSet<u32>,
    /// The blocks' own boundary vertices (local; keyed: the region's).
    boundary: BTreeSet<VertexId>,
    blocks: BTreeSet<GridBlock>,
    /// The stored junction rules of each block.
    junctions: Vec<BlockRecords>,
    /// Keyed: each vertex's degree in the zone's graph, and the part's.
    degree: Vec<u16>,
    have: Vec<u16>,
    /// Keyed: the edges by id.
    edge_by_id: HashMap<u64, u32>,
    /// Keyed: vertex keys owned by a loaded block.
    owned_keys: BTreeSet<u64>,
    /// Keyed (spec 4.7.5 E2): per loaded block its slots; per vertex and
    /// edge slot how many loaded blocks hold it (0: retired / tombstone).
    held: std::collections::BTreeMap<GridBlock, Held>,
    vertex_refs: Vec<u16>,
    edge_refs: Vec<u16>,
    /// Retired vertex keys and dropped edge ids → their slots (a block
    /// coming back takes them again).
    retired_vertices: HashMap<u64, u32>,
    retired_edges: HashMap<u64, u32>,
    /// The sink vertex every tombstone points at (made at the first drop).
    sink: Option<u32>,
    generation: u64,
    added: u64,
    dropped: u64,
    /// Every block loaded so far (its places, tunnels … are in the base
    /// once: a block coming back is not absorbed again).
    ever: BTreeSet<GridBlock>,
}

impl GraphPart {
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether block `b` was loaded before (and its package parts
    /// absorbed into the ride's base: spec 4.7.5 E2, a block back after a
    /// drop brings only its roads again).
    pub fn was_loaded(&self, b: &GridBlock) -> bool {
        self.ever.contains(b)
    }

    /// The blocks in this part.
    pub fn blocks(&self) -> &BTreeSet<GridBlock> {
        &self.blocks
    }

    pub fn has(&self, b: &GridBlock) -> bool {
        self.blocks.contains(b)
    }

    /// Vertices and edges so far (local).
    pub fn size(&self) -> (usize, usize) {
        (self.graph.vertices.len(), self.graph.edges.len())
    }

    /// Whether whole vertex `w` is owned by a loaded block (`OCWBLK02`;
    /// its junction records came with it; a frontier vertex's are in a
    /// block not loaded).
    pub fn owns(&self, w: u32) -> bool {
        self.owned.contains(&w)
    }

    /// Whether the vertex keyed `k` is owned by a loaded block (keyed).
    pub fn owns_key(&self, k: u64) -> bool {
        self.owned_keys.contains(&k)
    }

    /// How the wire names this part's vertices.
    pub fn numbering(&self) -> &WireNumbering {
        &self.numbering
    }

    /// The part's edge with the stable id `id` (keyed), and where it starts
    /// and ends (x, z).
    pub fn edge_ends(&self, id: crate::graph::EdgeId) -> Option<[[f64; 2]; 2]> {
        let e = &self.graph.edges[*self.edge_by_id.get(&id.0)? as usize];
        let at = |v: VertexId| self.graph.vertices.get(v.0 as usize).copied();
        Some([at(e.from)?, at(e.to)?])
    }

    /// Whether the part's blocks are keyed (`OCWBLK03`).
    pub fn is_keyed(&self) -> bool {
        self.numbering.keyed
    }

    /// Sets the identity of a keyed part's zone (the loader's
    /// [`super::keyed::blocks_identity`] of the zone's blocks).
    pub fn set_identity(&mut self, fingerprint: u64) {
        if self.numbering.keyed {
            self.numbering.fingerprint = fingerprint;
        }
    }

    /// Whether the part holds the whole graph (every vertex and edge;
    /// keyed: every vertex complete).
    pub fn is_whole(&self) -> bool {
        if self.numbering.keyed {
            return !self.blocks.is_empty() && self.frontier().is_empty();
        }
        !self.blocks.is_empty()
            && self.graph.vertices.len() == self.numbering.vertex_count as usize
            && self.graph.edges.len() == self.numbering.edge_count as usize
            && self.owned.len() == self.numbering.vertex_count as usize
    }

    /// Adds block `b`'s graph and its stored junction rules `junctions`
    /// (whole numbering, as the block holds them); `false` when the block
    /// was there already. Fails for a block of another graph.
    pub fn add(
        &mut self,
        block: GridBlock,
        b: &BlockGraph,
        junctions: Option<Arc<JunctionData>>,
    ) -> Result<bool, String> {
        let added = self.add_block(block, b, junctions)?;
        if added {
            // The network tells a block's cut from the edge of the built
            // world by it (spec 4.7.5 E5).
            self.numbering.frontier = self.frontier().into_iter().map(|v| v.0).collect();
            self.mark_boundary();
        }
        Ok(added)
    }

    /// The graph's boundary vertices: the blocks' own and the frontier.
    fn mark_boundary(&mut self) {
        let mut b = self.boundary.clone();
        b.extend(self.frontier());
        Arc::make_mut(&mut self.graph).boundary_vertices = b;
    }

    fn add_block(
        &mut self,
        block: GridBlock,
        b: &BlockGraph,
        junctions: Option<Arc<JunctionData>>,
    ) -> Result<bool, String> {
        let i = &b.info;
        if self.blocks.contains(&block) {
            return Ok(false);
        }
        if !self.blocks.is_empty() && self.numbering.keyed != i.keyed.is_some() {
            return Err(format!(
                "block {}: of another block format than the blocks before",
                block.name()
            ));
        }
        if let Some(k) = &i.keyed {
            return self.add_keyed(block, &b.graph, k, junctions);
        }
        if self.blocks.is_empty() {
            self.numbering.fingerprint = i.fingerprint;
            self.numbering.vertex_count = i.vertex_count;
            self.numbering.edge_count = i.edge_count;
        } else if (i.vertex_count, i.edge_count, i.fingerprint)
            != (
                self.numbering.vertex_count,
                self.numbering.edge_count,
                self.numbering.fingerprint,
            )
        {
            return Err(format!(
                "block {}: cut from another road graph than the blocks before",
                block.name()
            ));
        }
        if i.vertices.len() != b.graph.vertices.len() || i.edges.len() != b.graph.edges.len() {
            return Err(format!(
                "block {}: its cut record does not fit its graph",
                block.name()
            ));
        }
        // The block's own vertices (its every edge comes with it).
        for (lv, &w) in i.vertices.iter().enumerate() {
            if w == CUT_POINT {
                continue;
            }
            if w >= i.vertex_count {
                return Err(format!("block {}: vertex {w} out of range", block.name()));
            }
            let v = self.vertex(w, b.graph.vertices[lv]);
            self.owned.insert(w);
            if b.graph.boundary_vertices.contains(&VertexId(lv as u32)) {
                self.boundary.insert(v);
            }
        }
        // Its whole edges …
        for (le, &(we, _, n)) in i.edges.iter().enumerate() {
            let e = &b.graph.edges[le];
            let (f, t) = (i.vertices[e.from.0 as usize], i.vertices[e.to.0 as usize]);
            if n != 1 || f == CUT_POINT || t == CUT_POINT {
                continue;
            }
            if self.numbering.edge_of.contains_key(&we) {
                continue;
            }
            let mut whole = e.clone();
            whole.from = self.vertex(f, b.graph.vertices[e.from.0 as usize]);
            whole.to = self.vertex(t, b.graph.vertices[e.to.0 as usize]);
            self.push_edge(we, whole);
        }
        // … and the edges cut at its border, whole (their far ends too).
        for (k, &we) in i.whole_edges.iter().enumerate() {
            if self.numbering.edge_of.contains_key(&we) {
                continue;
            }
            let Some(e) = i.whole.edges.get(k) else {
                return Err(format!("block {}: cut edge {k} missing", block.name()));
            };
            let at = |lv: VertexId| -> Result<(u32, [f64; 2]), String> {
                let w = *i
                    .whole_vertices
                    .get(lv.0 as usize)
                    .ok_or_else(|| format!("block {}: cut edge end missing", block.name()))?;
                Ok((w, i.whole.vertices[lv.0 as usize]))
            };
            let (wf, pf) = at(e.from)?;
            let (wt, pt) = at(e.to)?;
            let mut whole = e.clone();
            whole.from = self.vertex(wf, pf);
            whole.to = self.vertex(wt, pt);
            self.push_edge(we, whole);
        }
        self.blocks.insert(block);
        self.ever.insert(block);
        self.generation += 1;
        self.added += 1;
        if let Some(data) = junctions {
            self.junctions.push(BlockRecords {
                block,
                data,
                tables: None,
            });
        }
        Ok(true)
    }

    /// [`Self::add`] for an `OCWBLK03` block: its vertices joined by key,
    /// its edges appended.
    fn add_keyed(
        &mut self,
        block: GridBlock,
        g: &RoadGraph,
        k: &super::keyed::KeyedInfo,
        junctions: Option<Arc<JunctionData>>,
    ) -> Result<bool, String> {
        let n = g.vertices.len();
        if k.keys.len() != n || k.degree.len() != n || k.flags.len() != n {
            return Err(format!(
                "block {}: its cut record does not fit its graph",
                block.name()
            ));
        }
        if k.pieces.len() != g.edges.len() {
            return Err(format!(
                "block {}: its cut record does not fit its edges",
                block.name()
            ));
        }
        if self.blocks.is_empty() {
            self.numbering.keyed = true;
        }
        // Room for exactly what is new: grown by pushing, the lists end up
        // to twice as long as they are full, for the whole ride (spec 10G
        // *Where a phone's memory goes*).
        {
            let new_v = (k.keys.iter())
                .filter(|&key| {
                    !self.numbering.key_of.contains_key(key)
                        && !self.retired_vertices.contains_key(key)
                })
                .count();
            let new_e = (g.edges.iter())
                .filter(|e| {
                    !self.edge_by_id.contains_key(&e.id.0)
                        && !self.retired_edges.contains_key(&e.id.0)
                })
                .count();
            let graph = Arc::make_mut(&mut self.graph);
            graph.vertices.reserve_exact(new_v);
            graph.edges.reserve_exact(new_e);
            self.numbering.keys.reserve_exact(new_v);
            self.degree.reserve_exact(new_v);
            self.have.reserve_exact(new_v);
            self.vertex_refs.reserve_exact(new_v);
            self.edge_refs.reserve_exact(new_e);
        }
        let mut held = Held {
            cut: k.pieces.iter().copied().filter(|p| p.2 > 1).collect(),
            ..Held::default()
        };
        let mut local = Vec::with_capacity(n);
        for lv in 0..n {
            let key = k.keys[lv];
            let v = match self.numbering.key_of.get(&key) {
                Some(&v) => v,
                None => {
                    let v = match self.retired_vertices.remove(&key) {
                        // Back in its old slot (spec 4.7.5 E2).
                        Some(v) => {
                            Arc::make_mut(&mut self.graph).vertices[v as usize] = g.vertices[lv];
                            v
                        }
                        None => {
                            let v = self.graph.vertices.len() as u32;
                            Arc::make_mut(&mut self.graph).vertices.push(g.vertices[lv]);
                            self.numbering.keys.push(key);
                            self.degree.push(0);
                            self.have.push(0);
                            self.vertex_refs.push(0);
                            v
                        }
                    };
                    self.numbering.key_of.insert(key, v);
                    v
                }
            };
            self.vertex_refs[v as usize] += 1;
            held.vertices.push(v);
            let d = &mut self.degree[v as usize];
            *d = (*d).max(k.degree[lv]);
            if k.flags[lv] & super::keyed::REGION_BOUNDARY != 0 {
                self.boundary.insert(VertexId(v));
            }
            if k.flags[lv] & super::keyed::OWNED != 0 {
                self.owned_keys.insert(key);
                held.owned.push(key);
            }
            local.push(v);
        }
        for e in &g.edges {
            if let Some(&i) = self.edge_by_id.get(&e.id.0) {
                self.edge_refs[i as usize] += 1;
                held.edges.push(i);
                continue;
            }
            let mut edge = e.clone();
            edge.from = VertexId(local[e.from.0 as usize]);
            edge.to = VertexId(local[e.to.0 as usize]);
            self.have[edge.from.0 as usize] += 1;
            if edge.to != edge.from {
                self.have[edge.to.0 as usize] += 1;
            }
            let i = match self.retired_edges.remove(&e.id.0) {
                Some(i) => {
                    Arc::make_mut(&mut self.graph).edges[i as usize] = edge;
                    i
                }
                None => {
                    Arc::make_mut(&mut self.graph).edges.push(edge);
                    self.edge_refs.push(0);
                    (self.graph.edges.len() - 1) as u32
                }
            };
            self.edge_refs[i as usize] += 1;
            self.edge_by_id.insert(e.id.0, i);
            held.edges.push(i);
        }
        self.blocks.insert(block);
        self.ever.insert(block);
        self.held.insert(block, held);
        self.generation += 1;
        self.added += 1;
        if let Some(data) = junctions {
            let mut keys = k.keys.clone();
            keys.extend(&k.extra_keys);
            let mut ids: Vec<u64> = g.edges.iter().map(|e| e.id.0).collect();
            ids.extend(&k.extra_ids);
            self.junctions.push(BlockRecords {
                block,
                data,
                tables: Some((keys, ids)),
            });
        }
        Ok(true)
    }

    /// Drops block `b` (spec 4.7.5 E2: a block behind the rider): its
    /// roads no other loaded block holds become tombstones, its vertices no
    /// other block holds are retired, its junction records go; every other
    /// index stays (see the module). `false` when it was not loaded. Only
    /// keyed (`OCWBLK03`) parts drop blocks.
    pub fn drop_block(&mut self, b: &GridBlock) -> Result<bool, String> {
        if !self.blocks.contains(b) {
            return Ok(false);
        }
        if !self.numbering.keyed {
            return Err(format!(
                "block {}: only OCWBLK03 parts drop blocks",
                b.name()
            ));
        }
        let held = self.held.remove(b).unwrap_or_default();
        self.blocks.remove(b);
        let sink = self.sink();
        for &i in &held.edges {
            let r = &mut self.edge_refs[i as usize];
            *r = r.saturating_sub(1);
            if *r > 0 {
                continue;
            }
            let e = &mut Arc::make_mut(&mut self.graph).edges[i as usize];
            let (f, t) = (e.from, e.to);
            let id = e.id;
            *e = crate::graph::Edge::tombstone(id, sink);
            self.have[f.0 as usize] = self.have[f.0 as usize].saturating_sub(1);
            if t != f {
                self.have[t.0 as usize] = self.have[t.0 as usize].saturating_sub(1);
            }
            self.edge_by_id.remove(&id.0);
            self.retired_edges.insert(id.0, i);
        }
        for &v in &held.vertices {
            let r = &mut self.vertex_refs[v as usize];
            *r = r.saturating_sub(1);
            if *r > 0 {
                continue;
            }
            let key = self.numbering.keys[v as usize];
            self.numbering.key_of.remove(&key);
            self.retired_vertices.insert(key, v);
            self.boundary.remove(&VertexId(v));
            self.degree[v as usize] = 0;
            self.have[v as usize] = 0;
        }
        for k in &held.owned {
            // Owned by exactly one block.
            self.owned_keys.remove(k);
        }
        self.junctions.retain(|r| r.block != *b);
        self.generation += 1;
        self.dropped += 1;
        self.mark_boundary();
        Ok(true)
    }

    /// The sink vertex of the tombstones (made once, held for good: no
    /// key, no road, never a frontier).
    fn sink(&mut self) -> VertexId {
        if let Some(v) = self.sink {
            return VertexId(v);
        }
        let v = self.graph.vertices.len() as u32;
        Arc::make_mut(&mut self.graph).vertices.push([0.0, 0.0]);
        self.numbering.keys.push(0);
        self.degree.push(0);
        self.have.push(0);
        self.vertex_refs.push(u16::MAX);
        self.sink = Some(v);
        VertexId(v)
    }

    /// Counts every add and drop (a network made at an older generation
    /// misses blocks or holds dropped ones).
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The loaded blocks holding any of the edges `edges` (local indices;
    /// the blocks a ride's paths are on, which must not be dropped).
    pub fn blocks_of_edges(&self, edges: impl IntoIterator<Item = usize>) -> BTreeSet<GridBlock> {
        let want: BTreeSet<u32> = edges.into_iter().map(|e| e as u32).collect();
        self.held
            .iter()
            .filter(|(_, h)| h.edges.iter().any(|e| want.contains(e)))
            .map(|(b, _)| *b)
            .collect()
    }

    /// What the part holds now ([`PartStats`]).
    pub fn stats(&self) -> PartStats {
        let mut st = PartStats {
            blocks: self.blocks.len(),
            added: self.added,
            dropped: self.dropped,
            vertex_slots: self.graph.vertices.len(),
            edge_slots: self.graph.edges.len(),
            ..PartStats::default()
        };
        let slot = std::mem::size_of::<crate::graph::Edge>() as u64;
        for e in &self.graph.edges {
            if e.is_tombstone() {
                st.tombstone_bytes += slot;
            } else {
                st.live_edges += 1;
                st.live_bytes += slot
                    + 16 * e.points.len() as u64
                    + 8 * e.profile.len() as u64
                    + e.name.as_ref().map_or(0, |n| n.len() as u64);
            }
        }
        let vslot = 16 + 8 + 2 * 3;
        st.live_vertices = if self.numbering.keyed {
            self.numbering.key_of.len()
        } else {
            self.graph.vertices.len()
        };
        st.live_bytes += vslot * st.live_vertices as u64;
        st.tombstone_bytes += vslot * (st.vertex_slots - st.live_vertices) as u64;
        st
    }

    /// The local vertex of whole vertex `w` at `at`, added if new.
    fn vertex(&mut self, w: u32, at: [f64; 2]) -> VertexId {
        if let Some(&v) = self.numbering.vertex_of.get(&w) {
            return VertexId(v);
        }
        let v = self.graph.vertices.len() as u32;
        Arc::make_mut(&mut self.graph).vertices.push(at);
        self.numbering.vertices.push(w);
        self.numbering.vertex_of.insert(w, v);
        VertexId(v)
    }

    fn push_edge(&mut self, w: u32, e: crate::graph::Edge) {
        let n = self.graph.edges.len() as u32;
        Arc::make_mut(&mut self.graph).edges.push(e);
        self.numbering.edges.push(w);
        self.numbering.edge_of.insert(w, n);
    }

    /// The far ends of the cut edges, in blocks not loaded yet (local;
    /// keyed: the vertices with fewer roads here than in the zone).
    pub fn frontier(&self) -> BTreeSet<VertexId> {
        if self.numbering.keyed {
            return (0..self.have.len())
                .filter(|&v| self.have[v] < self.degree[v])
                .map(|v| VertexId(v as u32))
                .collect();
        }
        self.numbering
            .vertices
            .iter()
            .enumerate()
            .filter(|(_, w)| !self.owned.contains(w))
            .map(|(v, _)| VertexId(v as u32))
            .collect()
    }

    /// The part's graph: its vertices and edges in local numbering, the
    /// blocks' boundary vertices and the frontier as boundary vertices.
    pub fn graph(&self) -> Arc<RoadGraph> {
        self.graph.clone()
    }

    /// The blocks' stored junction rules, places and mini-roundabouts
    /// remapped onto the part's graph `g` (made by [`GraphPart::graph`];
    /// `fingerprint` its [`RoadGraph::fingerprint`]): a record that names
    /// a vertex or edge not in the part is left out (its junction is then
    /// made from the roads, as for a graph without rules). The strip edges
    /// come with the tiles.
    pub fn junctions(&self, g: &RoadGraph, fingerprint: u64) -> Option<JunctionData> {
        let wire = self
            .numbering
            .keyed
            .then(|| Arc::new(self.numbering.clone()));
        if self.junctions.is_empty() {
            // A keyed part names its junctions by key even without rules.
            return wire.map(|w| JunctionData {
                wire: Some(w),
                ..Default::default()
            });
        }
        let n = &self.numbering;
        let mut index: Option<JunctionIndex> = None;
        let mut minis: Vec<u32> = Vec::new();
        let mut any_minis = false;
        // The records name roads as they were before the cut at the block
        // lines: put right here ([`super::refit`]).
        let cut = super::refit::CutEdges::new(
            g,
            &self.edge_by_id,
            self.held.values().flat_map(|h| h.cut.iter().copied()),
        );
        for rec in &self.junctions {
            let j = &rec.data;
            // Index → the part's vertex and edge: through the block's key
            // and id tables (keyed), else the whole numbering.
            let fv = |w: u32| -> Option<u32> {
                match &rec.tables {
                    Some((keys, _)) => n.key_of.get(keys.get(w as usize)?).copied(),
                    None => n.vertex_of.get(&w).copied(),
                }
            };
            let fe = |w: u32, _near: Option<u32>| n.edge_of.get(&w).copied();
            if let Some(ix) = &j.index {
                // The block's records as they are, with the part's names
                // beside them (spec 10G *Where a phone's memory goes*); those
                // on a cut road put right and held decoded.
                let (rules, places) = match &rec.tables {
                    Some((keys, ids)) => {
                        let id = |w: u32| ids.get(w as usize).copied();
                        let rule =
                            |r: &(u32, StoredRule)| Some((fv(r.0)?, cut.rule(&r.1, id, fv)?));
                        let place = |p: &StoredPlace| {
                            let mut q = cut.place(p, id)?;
                            q.surfaces =
                                p.surfaces.iter().map(|&v| fv(v)).collect::<Option<_>>()?;
                            Some(q)
                        };
                        // A cut road has no name: what names one is `rule`'s
                        // and `place`'s.
                        let names = Arc::new(Names {
                            vertices: (0..keys.len() as u32)
                                .map(|w| fv(w).unwrap_or(NO_NAME))
                                .collect(),
                            edges: ids
                                .iter()
                                .map(|i| match self.edge_by_id.get(i) {
                                    Some(&e) if !cut.is_cut(*i) => e,
                                    _ => NO_NAME,
                                })
                                .collect(),
                        });
                        (
                            ix.rules.renamed_or(&names, rule),
                            ix.places.renamed_or(&names, place),
                        )
                    }
                    None => {
                        let (r, p) = super::keyed::map_index(ix, |_| true, |_| true, fv, fe);
                        (r.into(), p.into())
                    }
                };
                match index.as_mut() {
                    Some(i) => {
                        i.rules.append(rules);
                        i.places.append(places);
                    }
                    None => {
                        index = Some(JunctionIndex {
                            flags: ix.flags,
                            fingerprint,
                            vertex_count: g.vertices.len() as u32,
                            rules,
                            places,
                        });
                    }
                }
            }
            if let Some(m) = &j.mini_roundabouts {
                any_minis = true;
                minis.extend(m.vertices.iter().filter_map(|&w| fv(w)));
            }
        }
        if let Some(i) = index.as_mut() {
            i.rules.sort(true);
        }
        minis.sort_unstable();
        minis.dedup();
        let count = g.vertices.len() as u32;
        Some(JunctionData {
            index: index.map(Arc::new),
            strip_edges: None,
            mini_roundabouts: any_minis.then_some(MiniRoundabouts {
                vertex_count: count,
                vertices: minis,
            }),
            wire,
        })
    }
}
