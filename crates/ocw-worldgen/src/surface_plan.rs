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
//! [`from_junction_set`] reads the junction surfaces of a
//! [`JunctionSet`] (`ocw_world::junction`, section `JNCT`): since W2 these
//! are J1 – J9's and the road surface plan's
//! (`ocw_world::junction::plan`: every junction that needs a surface gets
//! one where J1 – J9 give none, `Patch::by_plan`), so the solve takes
//! every planned surface. The plan's own listing
//! (`ocw_world::junction::plan::SurfacePlan`) also gives each surface's
//! height model; a quadratic one (clusters, forks with mouths beyond
//! 25 m) is solved as a plane here until the solve takes its six unknowns.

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
    /// A quadratic surface (six unknowns: the vertex height, two slopes
    /// and three curvatures; spec 4.8.10 W2b): a surface that follows its
    /// roads – a cluster, or one whose mouths lie beyond 25 m (a narrow
    /// fork) – bends with them where one plane would tilt it.
    Quadratic,
}

impl SurfaceKind {
    /// The unknowns besides the vertex height.
    pub fn unknowns(self) -> usize {
        match self {
            Self::Plane => 2,
            Self::Quadratic => 5,
        }
    }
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
    let junctions = (0..g.vertices.len())
        .filter_map(|v| js.own_patch(g, v).map(junction_plan))
        .collect();
    SurfacePlan { junctions }
}

/// [`from_junction_set`] block by block ([`JunctionSet::for_each_block`]):
/// the set forgets its patches after each block (spec 4.7 *The roads pass
/// keeps no junction meshes*). The same plan.
pub fn from_junction_set_by_blocks(
    g: &RoadGraph,
    js: &mut JunctionSet,
    block_m: f64,
) -> SurfacePlan {
    let mut found = Vec::new();
    js.for_each_block(g, block_m, |js, v| {
        if let Some(p) = js.own_patch(g, v) {
            found.push((v, junction_plan(p)));
        }
    });
    found.sort_by_key(|f| f.0);
    SurfacePlan {
        junctions: found.into_iter().map(|f| f.1).collect(),
    }
}

fn junction_plan(p: &ocw_world::junction::Patch) -> JunctionPlan {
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
    JunctionPlan {
        vertex: p.vertex,
        members,
        inner: p.inner.clone(),
        arms,
        through: p.through,
        kind: if p.follows() {
            SurfaceKind::Quadratic
        } else {
            SurfaceKind::Plane
        },
    }
}

/// The plan of `g` from its junctions as the world builder makes them
/// ([`crate::junctions::junction_set`]).
pub fn of_graph(g: &RoadGraph) -> SurfacePlan {
    from_junction_set_by_blocks(
        g,
        &mut crate::junctions::junction_set(g),
        ocw_world::junction::PASS_BLOCK_M,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, graph};

    /// The road surface plan's surfaces (W2) reach the solve: a junction
    /// of ten roads (more arms than J1 – J9 take) is in the plan.
    #[test]
    fn the_plan_s_surfaces_feed_the_solve() {
        let mut v = vec![[0.0, 0.0]];
        for k in 0..10 {
            let a = (k as f64 * 36.0).to_radians();
            v.push([80.0 * a.cos(), 80.0 * a.sin()]);
        }
        let roads: Vec<Road> = (0..10)
            .map(|k| Road::straight(&v, 0, k + 1, RoadClass::Residential, 4.0, |s| s * 0.02))
            .collect();
        let g = graph(&v, roads);
        let js = JunctionSet::new(&g);
        assert!(js.is_plan(&g, 0));
        let plan = from_junction_set(&g, &js);
        assert_eq!(plan.junctions.len(), 1);
        assert_eq!(plan.junctions[0].arms.len(), 10);
        assert_eq!(plan.by_vertex(g.vertices.len())[0], Some(0));
    }
}
