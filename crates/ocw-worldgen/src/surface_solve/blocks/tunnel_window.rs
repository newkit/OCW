//! Keep the paired lane adjustment local. Adding rows to a large block
//! changes where the iterative solve stops even on unrelated streets.
use super::{Model, Node, Owner, RowDef, State};
use crate::junction_heights::{Level, MAX_STEP_M};
use crate::surface_solve::GRADE_ALLOWANCE;
use std::collections::BTreeSet;

pub(super) fn shared(m: &Model<'_>, row: &Level) -> bool {
    [row.a.0, row.b.0]
        .into_iter()
        .all(|e| m.g.edges.get(e).is_some_and(|edge| edge.tunnel))
}

/// Nodes that were free in the original solve. Never release a stored
/// sample at a block border or change a junction plane.
#[derive(Default)]
pub(super) struct Window {
    edges: BTreeSet<usize>,
    nodes: BTreeSet<Node>,
}

impl Window {
    pub(super) fn new(m: &Model<'_>, start: &State) -> Self {
        let mut out = Self::default();
        for row in m.levels.iter().filter(|l| shared(m, l)) {
            for i in [row.a.0, row.b.0] {
                if start.edge_done[i] || m.n(i) < 2 || !out.edges.insert(i) {
                    continue;
                }
                let edge = &m.g.edges[i];
                for v in [edge.from.0 as usize, edge.to.0 as usize] {
                    let adjacent = &m.adj[v];
                    if start.vertex[v].is_some() || m.plan_of[v].is_some() || adjacent.len() > 2 {
                        continue;
                    }
                    // A fixed arm, a one-sample link or another structure
                    // needs the mouth at the height already found for it.
                    if adjacent.iter().any(|&j| {
                        j != i
                            && (start.edge_done[j]
                                || m.n(j) < 2
                                || m.g.edges[j].bridge
                                || m.g.edges[j].tunnel)
                    }) {
                        continue;
                    }
                    out.nodes.insert(Node::V(v as u32));
                    out.edges.extend(adjacent);
                }
            }
        }
        // Spread at most one allowed step over the extra percentage
        // point of grade, no further than the next junction.
        let reach = MAX_STEP_M / GRADE_ALLOWANCE;
        for &i in &out.edges {
            let e = &m.g.edges[i];
            let front = out.nodes.contains(&Node::V(e.from.0));
            let back = out.nodes.contains(&Node::V(e.to.0));
            let samples = &m.samples[i];
            for j in 1..m.n(i) - 1 {
                if start.held_s[i].get(j).is_some_and(|v| !v.is_nan()) {
                    continue;
                }
                let s = samples.arcs[j];
                if e.tunnel || front && s < reach || back && samples.len - s < reach {
                    out.nodes.insert(m.node(i, j));
                }
            }
        }
        out
    }

    pub(super) fn is_empty(&self) -> bool {
        self.nodes.is_empty()
    }

    pub(super) fn reopen(&self, m: &Model<'_>, st: &mut State) {
        for &node in &self.nodes {
            if let Node::V(v) = node {
                st.vertex[v as usize] = None;
            }
        }
        for &i in &self.edges {
            st.edge_done[i] = false;
            let held = &mut st.held_s[i];
            held.resize(m.n(i), f64::NAN);
            for (j, h) in held.iter_mut().enumerate().take(m.n(i) - 1).skip(1) {
                if !self.nodes.contains(&m.node(i, j)) && h.is_nan() {
                    *h = st.interior[i][j];
                }
            }
        }
    }
}

/// Each pass contributes work to the build profile. Report moved
/// heights and violated rows only once, on the pass that decides them.
#[derive(Clone, Copy)]
pub(super) enum Pass<'a> {
    Ordinary(&'a Window),
    Lanes(&'a Window),
}

impl Pass<'_> {
    pub(super) fn paired(self) -> bool {
        matches!(self, Self::Lanes(_))
    }

    pub(super) fn pending(self, node: Node) -> bool {
        matches!(self,Self::Ordinary(w) if !w.is_empty()&&w.nodes.contains(&node))
    }

    pub(super) fn report_owner(self, row: &RowDef) -> Owner {
        let (Self::Ordinary(w) | Self::Lanes(w)) = self;
        if w.is_empty() {
            return row.owner;
        }
        let Some(&(node, _)) = row.lin.terms.iter().find(|(n, _)| w.nodes.contains(n)) else {
            return row.owner;
        };
        if !self.paired() {
            return Owner::Vertex(u32::MAX);
        }
        // A tie or clearance can be owned by the held side. Assign
        // only its report to a node the second pass actually commits.
        match row.owner {
            Owner::Edge(e) | Owner::Held(e) | Owner::Ramp(e) if w.edges.contains(&(e as usize)) => {
                row.owner
            }
            Owner::Vertex(v) if w.nodes.contains(&Node::V(v)) => row.owner,
            _ => match node {
                Node::S(e, _) => Owner::Edge(e),
                Node::V(v) => Owner::Vertex(v),
                Node::P(..) => unreachable!(),
            },
        }
    }
}
