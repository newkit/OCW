//! A part of a grid zone's road graph: the graph blocks near a rider,
//! joined with the numbering of the whole graph kept at the edges of the
//! protocol (spec 4.7.4 *The browser's lean grid ride*).
//!
//! A game server rides the whole zone graph ([`super::cut::heal`]): its
//! junctions are vertex indices of that graph and its paths stable edge
//! ids. A browser holds only the blocks around its rider – the Black
//! Forest north's 42 blocks are 413 MB, two of them 30 MB – so its graph is
//! a part: [`GraphPart`] numbers its vertices and edges in the order the
//! blocks came (a block added later appends its own, so every index made
//! before stays valid and the ride's paths keep riding), and keeps for
//! each one its index in the whole graph ([`WholeNumbering`]): a turn
//! intent names the whole graph's vertex, the network names the whole
//! graph's fingerprint (the cut record of every block carries it), and the
//! stored junction rules and places of the blocks (whole numbering) are
//! remapped onto the part ([`GraphPart::junctions`]).
//!
//! Each block brings its own vertices and edges and the edges cut at its
//! border whole (their far ends included), so every edge at a vertex of a
//! loaded block is there. The far ends of the cut edges lie in blocks not
//! loaded yet: they are the part's *frontier* and count as boundary
//! vertices (the road goes on in another region) until their block comes.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use super::GridBlock;
use super::cut::{BlockGraph, CUT_POINT};
use crate::graph::{RoadGraph, VertexId};
use crate::junction::section::{JunctionData, JunctionIndex, MiniRoundabouts, StoredRule};

/// Each local vertex's and edge's index in the whole graph a part was cut
/// from, and that graph's fingerprint (spec 4.7.4 *The browser's lean grid
/// ride*): what the protocol speaks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct WholeNumbering {
    /// The whole graph's [`RoadGraph::fingerprint`] and size.
    pub fingerprint: u64,
    pub vertex_count: u32,
    pub edge_count: u32,
    /// Local vertex → whole vertex.
    pub vertices: Vec<u32>,
    /// Local edge → whole edge.
    pub edges: Vec<u32>,
    vertex_of: HashMap<u32, u32>,
    edge_of: HashMap<u32, u32>,
}

impl WholeNumbering {
    /// The whole graph's index of local vertex `v`.
    pub fn wire_vertex(&self, v: VertexId) -> u32 {
        self.vertices.get(v.0 as usize).copied().unwrap_or(u32::MAX)
    }

    /// The local vertex of the whole graph's vertex `w` (`None`: not in
    /// this part).
    pub fn local_vertex(&self, w: u32) -> Option<VertexId> {
        self.vertex_of.get(&w).map(|&v| VertexId(v))
    }

    /// The local edge of the whole graph's edge `w` (`None`: not in this
    /// part).
    pub fn local_edge(&self, w: u32) -> Option<usize> {
        self.edge_of.get(&w).map(|&e| e as usize)
    }

    /// The whole graph's index of local edge `e`.
    pub fn wire_edge(&self, e: usize) -> u32 {
        self.edges.get(e).copied().unwrap_or(u32::MAX)
    }
}

/// A part of a zone's graph, grown block by block (see the module).
#[derive(Debug, Clone, Default)]
pub struct GraphPart {
    graph: RoadGraph,
    numbering: WholeNumbering,
    /// Whole vertices owned by a loaded block (their every edge is here).
    owned: BTreeSet<u32>,
    /// The blocks' own boundary vertices (local).
    boundary: BTreeSet<VertexId>,
    blocks: BTreeSet<GridBlock>,
    /// The stored junction rules of each block (whole numbering).
    junctions: Vec<Arc<JunctionData>>,
}

impl GraphPart {
    pub fn new() -> Self {
        Self::default()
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

    /// Whether whole vertex `w` is owned by a loaded block (its junction
    /// records came with it; a frontier vertex's are in a block not
    /// loaded).
    pub fn owns(&self, w: u32) -> bool {
        self.owned.contains(&w)
    }

    /// The whole graph's numbering of this part.
    pub fn numbering(&self) -> &WholeNumbering {
        &self.numbering
    }

    /// Whether the part holds the whole graph (every vertex and edge).
    pub fn is_whole(&self) -> bool {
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
        let i = &b.info;
        if self.blocks.contains(&block) {
            return Ok(false);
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
        if let Some(j) = junctions {
            self.junctions.push(j);
        }
        Ok(true)
    }

    /// The local vertex of whole vertex `w` at `at`, added if new.
    fn vertex(&mut self, w: u32, at: [f64; 2]) -> VertexId {
        if let Some(&v) = self.numbering.vertex_of.get(&w) {
            return VertexId(v);
        }
        let v = self.graph.vertices.len() as u32;
        self.graph.vertices.push(at);
        self.numbering.vertices.push(w);
        self.numbering.vertex_of.insert(w, v);
        VertexId(v)
    }

    fn push_edge(&mut self, w: u32, e: crate::graph::Edge) {
        let n = self.graph.edges.len() as u32;
        self.graph.edges.push(e);
        self.numbering.edges.push(w);
        self.numbering.edge_of.insert(w, n);
    }

    /// The far ends of the cut edges, in blocks not loaded yet (local).
    pub fn frontier(&self) -> BTreeSet<VertexId> {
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
    pub fn graph(&self) -> RoadGraph {
        let mut g = self.graph.clone();
        g.boundary_vertices = self.boundary.clone();
        g.boundary_vertices.extend(self.frontier());
        g
    }

    /// The blocks' stored junction rules, places and mini-roundabouts
    /// remapped onto the part's graph `g` (made by [`GraphPart::graph`];
    /// `fingerprint` its [`RoadGraph::fingerprint`]): a record that names
    /// a vertex or edge not in the part is left out (its junction is then
    /// made from the roads, as for a graph without rules). The strip edges
    /// come with the tiles.
    pub fn junctions(&self, g: &RoadGraph, fingerprint: u64) -> Option<JunctionData> {
        if self.junctions.is_empty() {
            return None;
        }
        let n = &self.numbering;
        let v = |w: u32| n.vertex_of.get(&w).copied();
        let e = |w: u32| n.edge_of.get(&w).copied();
        let vs = |ws: &[u32]| ws.iter().map(|&w| v(w)).collect::<Option<Vec<u32>>>();
        let es = |ws: &[u32]| ws.iter().map(|&w| e(w)).collect::<Option<Vec<u32>>>();
        let mut rules: Vec<(u32, StoredRule)> = Vec::new();
        let mut places = Vec::new();
        let mut minis: Vec<u32> = Vec::new();
        let mut flags = None;
        let mut any_index = false;
        let mut any_minis = false;
        for j in &self.junctions {
            if let Some(ix) = &j.index {
                any_index = true;
                flags.get_or_insert(ix.flags);
                for (w, rule) in &ix.rules {
                    let Some(lv) = v(*w) else { continue };
                    let mapped = match rule {
                        StoredRule::Mitre => Some(StoredRule::Mitre),
                        StoredRule::Member(m) => v(*m).map(StoredRule::Member),
                        StoredRule::Patch(p) => (|| {
                            let mut p = p.clone();
                            for a in &mut p.arms {
                                a.edge = e(a.edge)?;
                            }
                            p.members = vs(&p.members)?;
                            p.inner = es(&p.inner)?;
                            p.run_on = vs(&p.run_on)?;
                            p.run_on.sort_unstable();
                            Some(StoredRule::Patch(p))
                        })(),
                    };
                    if let Some(r) = mapped {
                        rules.push((lv, r));
                    }
                }
                for place in &ix.places {
                    let mapped = (|| {
                        let mut p = place.clone();
                        for m in &mut p.members {
                            m.edge = e(m.edge)?;
                        }
                        for m in &mut p.mouths {
                            m.edges = es(&m.edges)?;
                        }
                        for s in &mut p.sides {
                            s.edge = e(s.edge)?;
                        }
                        p.surfaces = vs(&p.surfaces)?;
                        Some(p)
                    })();
                    places.extend(mapped);
                }
            }
            if let Some(m) = &j.mini_roundabouts {
                any_minis = true;
                minis.extend(m.vertices.iter().filter_map(|&w| v(w)));
            }
        }
        rules.sort_by_key(|r| r.0);
        rules.dedup_by_key(|r| r.0);
        minis.sort_unstable();
        minis.dedup();
        let count = g.vertices.len() as u32;
        Some(JunctionData {
            index: any_index.then(|| {
                Arc::new(JunctionIndex {
                    flags: flags.unwrap_or(0),
                    fingerprint,
                    vertex_count: count,
                    rules,
                    places,
                })
            }),
            strip_edges: None,
            mini_roundabouts: any_minis.then_some(MiniRoundabouts {
                vertex_count: count,
                vertices: minis,
            }),
        })
    }
}
