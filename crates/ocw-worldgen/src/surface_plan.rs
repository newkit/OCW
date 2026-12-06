//! The junction surfaces the height solve needs (spec 4.8.10 B1 → B3): the
//! interface between the road surface model's plan (W2: every junction a
//! surface) and the joint height solve (W3, [`crate::surface_solve`]).
//!
//! The solve needs only the horizontal plan of each junction surface:
//! which vertices it covers, the edges inside it, its arms with the
//! distance of their mouths from their own vertex, and the main road's two
//! arms where there is a clear through road (4.8.8 Q1). Its height – a
//! plane through the vertex – is an unknown of the solve.
//!
//! Until W2's stored surfaces land, [`from_junction_set`] reads today's
//! junction surfaces (`ocw_world::junction`, section `JNCT`); W2 fills the
//! same [`SurfacePlan`] from its own outlines.

use ocw_world::graph::RoadGraph;
use ocw_world::junction::JunctionSet;

/// One arm of a junction surface.
#[derive(Debug, Clone, PartialEq)]
pub struct ArmPlan {
    pub edge: usize,
    /// The edge's `from` end lies at the surface (else its `to` end).
    pub at_from: bool,
    /// The mouth: metres from the arm's own vertex along the edge.
    pub mouth_m: f64,
    /// Outward unit direction from the vertex (x, z).
    pub dir: [f64; 2],
}

/// The shape of a junction surface's height field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceKind {
    /// One plane (three unknowns: the vertex height and two slopes).
    Plane,
}

/// One junction surface.
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionPlan {
    /// The vertex whose height the surface passes through.
    pub vertex: u32,
    /// Every vertex the surface covers (a cluster's members), `vertex`
    /// first.
    pub members: Vec<u32>,
    /// The edges inside the surface (a cluster's short edges).
    pub inner: Vec<usize>,
    pub arms: Vec<ArmPlan>,
    /// The main road's two arms (indices into `arms`), where there is a
    /// clear through road.
    pub through: Option<[usize; 2]>,
    pub kind: SurfaceKind,
}

/// Every junction surface of a graph.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SurfacePlan {
    pub junctions: Vec<JunctionPlan>,
}

impl SurfacePlan {
    /// Per vertex: the junction whose surface covers it.
    pub fn by_vertex(&self, vertices: usize) -> Vec<Option<u32>> {
        let mut out = vec![None; vertices];
        for (j, p) in self.junctions.iter().enumerate() {
            for &m in &p.members {
                if let Some(o) = out.get_mut(m as usize) {
                    o.get_or_insert(j as u32);
                }
            }
        }
        out
    }
}

/// Today's junction surfaces (`ocw_world::junction`) as a plan: every
/// patch once, at its first member.
pub fn from_junction_set(g: &RoadGraph, js: &JunctionSet) -> SurfacePlan {
    let mut junctions = Vec::new();
    for v in 0..g.vertices.len() {
        let Some(p) = js.own_patch(g, v) else {
            continue;
        };
        let mut members = vec![p.vertex];
        members.extend(p.members.iter().copied().filter(|&m| m != p.vertex));
        let arms = p
            .arms
            .iter()
            .map(|a| ArmPlan {
                edge: a.edge,
                at_from: a.at_from,
                mouth_m: a.mouth_m,
                dir: a.dir,
            })
            .collect();
        junctions.push(JunctionPlan {
            vertex: p.vertex,
            members,
            inner: p.inner.clone(),
            arms,
            through: p.through,
            kind: SurfaceKind::Plane,
        });
    }
    SurfacePlan { junctions }
}

/// The plan of `g` from its junctions as the world builder makes them
/// ([`crate::junctions::junction_set`]).
pub fn of_graph(g: &RoadGraph) -> SurfacePlan {
    from_junction_set(g, &crate::junctions::junction_set(g))
}
