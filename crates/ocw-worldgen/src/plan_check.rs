//! The plan check (spec 4.8.10 B1, milestone W2): what the road surface
//! plan guarantees, measured on a package's graph and its junction
//! surfaces – run by the lint with the junctions (`Parts::junctions`), so
//! after the junction stage of every build and by `world-builder quality`.
//!
//! - **I4, every junction that needs a surface has one:** the lint's
//!   `junction.no_surface.*` ([`ocw_world::junction::plan::SurfacePlan`];
//!   a failing safety class since W2).
//! - **No two junction surfaces on each other** (`plan.surface_overlap`,
//!   m² of overlap above [`OVERLAP_M2`]): the plan's surfaces and the
//!   rules' meet only at the strips between them.
//! - **Crossings without a shared vertex grade-separated** – by `bridge`,
//!   `tunnel` or OSM `layer` ([`ocw_world::junction::plan::crossings`]);
//!   the others are reported (`crossing.untagged`: one road drawn through
//!   the other, a data error; I8). The OSM layers come from the extracts
//!   when the build or `quality` has them ([`keep_layers`]); without, only
//!   bridges and tunnels separate.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use ocw_world::graph::RoadGraph;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::plan::{PlannedCrossing, Separation, crossings};

use crate::osm::{OsmError, par_elements};

/// Overlaps of two junction surfaces above this area are findings (m²; as
/// the lint's z-fighting, `junctions::ZFIGHT_M2`).
pub const OVERLAP_M2: f64 = 0.5;
/// The overlap is sampled on a grid this fine (m).
const SAMPLE_M: f64 = 0.25;

/// The OSM `layer` of every highway way that has one (not 0), by way id.
pub type Layers = HashMap<i64, i8>;

static LAYERS: RwLock<Option<Arc<Layers>>> = RwLock::new(None);

/// The layers of the highway ways of an extract.
pub fn read_layers(path: &Path) -> Result<Vec<(i64, i8)>, OsmError> {
    par_elements(path, |el, out| {
        if let osmpbf::Element::Way(w) = el {
            let mut highway = false;
            let mut layer: Option<i8> = None;
            for (k, v) in w.tags() {
                match k {
                    "highway" => highway = true,
                    "layer" => layer = v.trim().parse::<i8>().ok(),
                    _ => {}
                }
            }
            if highway && let Some(l) = layer.filter(|&l| l != 0) {
                out.push((w.id(), l));
            }
        }
    })
}

/// [`read_layers`] of several extracts.
pub fn read_layers_all(paths: &[PathBuf]) -> Result<Layers, String> {
    let mut out = Layers::new();
    for p in paths {
        out.extend(read_layers(p).map_err(|e| format!("{}: {e}", p.display()))?);
    }
    Ok(out)
}

/// The layers the plan checks from now on use (`None` forgets them).
pub fn keep_layers(layers: Option<Layers>) {
    if let Ok(mut l) = LAYERS.write() {
        *l = layers.map(Arc::new);
    }
}

fn layers() -> Option<Arc<Layers>> {
    LAYERS.read().ok().and_then(|l| l.clone())
}

/// The OSM layer of every edge of `g` whose way has one in `layers`, for
/// the package (section `RLYR`: the lamp check's levels, spec 4.6 *Street
/// lamps*, v9.10).
pub fn road_layers_for(g: &RoadGraph, layers: &Layers) -> ocw_world::road_layers::RoadLayers {
    ocw_world::road_layers::RoadLayers {
        edges: g
            .edges
            .iter()
            .filter_map(|e| {
                let l = *layers.get(&e.osm_way)?;
                (l != 0).then_some((e.id.0, l))
            })
            .collect(),
    }
}

/// [`road_layers_for`] with the layers [`keep_layers`] holds (`None`
/// without them, or when no edge has a layer).
pub fn kept_road_layers(g: &RoadGraph) -> Option<ocw_world::road_layers::RoadLayers> {
    let l = layers()?;
    Some(road_layers_for(g, &l)).filter(|r| !r.is_empty())
}

/// Every crossing of two edges of `g` without a shared vertex, separated
/// by the layers [`keep_layers`] holds (none: by bridges and tunnels only).
pub fn plan_crossings(g: &RoadGraph) -> Vec<PlannedCrossing> {
    let layers = layers();
    crossings(g, |e| {
        layers
            .as_ref()
            .and_then(|l| l.get(&g.edges[e].osm_way).copied())
            .unwrap_or(0)
    })
}

/// Two junction surfaces lying on each other.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceOverlap {
    /// The vertices the two surfaces are stored at.
    pub vertices: [u32; 2],
    /// Where (the middle of the overlap) and how much (m²).
    pub at: [f64; 2],
    pub area_m2: f64,
}

/// The junction surfaces of `js` (made for `g`) that lie on each other
/// by more than [`OVERLAP_M2`], sampled every [`SAMPLE_M`].
pub fn surface_overlaps(g: &RoadGraph, js: &JunctionSet) -> Vec<SurfaceOverlap> {
    let patches: Vec<&ocw_world::junction::Patch> = (0..g.vertices.len())
        .filter_map(|v| js.own_patch(g, v))
        .collect();
    let cell = |v: f64| (v / 50.0).floor() as i64;
    let mut grid: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (i, p) in patches.iter().enumerate() {
        for x in cell(p.min[0])..=cell(p.max[0]) {
            for z in cell(p.min[1])..=cell(p.max[1]) {
                grid.entry((x, z)).or_default().push(i);
            }
        }
    }
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for list in grid.values() {
        for (k, &a) in list.iter().enumerate() {
            for &b in &list[k + 1..] {
                let (a, b) = (a.min(b), a.max(b));
                let (pa, pb) = (patches[a], patches[b]);
                if pa.min[0] <= pb.max[0]
                    && pb.min[0] <= pa.max[0]
                    && pa.min[1] <= pb.max[1]
                    && pb.min[1] <= pa.max[1]
                {
                    pairs.push((a, b));
                }
            }
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    let mut out = Vec::new();
    for (a, b) in pairs {
        let (pa, pb) = (patches[a], patches[b]);
        let lo = [pa.min[0].max(pb.min[0]), pa.min[1].max(pb.min[1])];
        let hi = [pa.max[0].min(pb.max[0]), pa.max[1].min(pb.max[1])];
        let (mut n, mut sx, mut sz) = (0usize, 0.0, 0.0);
        let mut x = lo[0] + SAMPLE_M / 2.0;
        while x < hi[0] {
            let mut z = lo[1] + SAMPLE_M / 2.0;
            while z < hi[1] {
                if pa.height_at([x, z]).is_some() && pb.height_at([x, z]).is_some() {
                    n += 1;
                    sx += x;
                    sz += z;
                }
                z += SAMPLE_M;
            }
            x += SAMPLE_M;
        }
        let area = n as f64 * SAMPLE_M * SAMPLE_M;
        if area > OVERLAP_M2 {
            out.push(SurfaceOverlap {
                vertices: [pa.vertex, pb.vertex],
                at: [sx / n as f64, sz / n as f64],
                area_m2: area,
            });
        }
    }
    out.sort_by_key(|o| o.vertices);
    out
}

/// The counts of the crossings by how they are separated (bridge,
/// tunnel, layer, untagged).
pub fn crossing_counts(c: &[PlannedCrossing]) -> [usize; 4] {
    let mut n = [0; 4];
    for x in c {
        n[match x.separation {
            Separation::Bridge => 0,
            Separation::Tunnel => 1,
            Separation::Layer => 2,
            Separation::Untagged => 3,
        }] += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, crossing, graph};

    #[test]
    fn the_edges_layers_go_into_the_package_by_edge_id() {
        let g = crossing([0.0, 0.02, -0.03, 0.05]);
        let way = g.edges[0].osm_way;
        let layers = Layers::from([(way, -1)]);
        let r = road_layers_for(&g, &layers);
        let n = g.edges.iter().filter(|e| e.osm_way == way).count();
        assert_eq!(r.edges.len(), n);
        assert_eq!(r.edges.get(&g.edges[0].id.0), Some(&-1));
        assert!(r.edges.values().all(|&l| l == -1));
        assert!(road_layers_for(&g, &Layers::new()).is_empty());
    }

    #[test]
    fn the_plan_separates_crossings_by_their_layers() {
        let v = [[-50.0, 0.0], [50.0, 0.0], [0.0, -50.0], [0.0, 50.0]];
        let g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.0, |_| 10.0),
                Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 10.0),
            ],
        );
        keep_layers(None);
        assert_eq!(crossing_counts(&plan_crossings(&g)), [0, 0, 0, 1]);
        keep_layers(Some(Layers::from([(g.edges[0].osm_way, 1)])));
        let c = plan_crossings(&g);
        keep_layers(None);
        assert_eq!(crossing_counts(&c), [0, 0, 1, 0]);
        assert_eq!(c[0].upper, Some(0));
    }

    #[test]
    fn neighbouring_surfaces_do_not_overlap() {
        let g = crossing([0.0, 0.02, -0.03, 0.05]);
        let js = JunctionSet::new(&g);
        assert!(surface_overlaps(&g, &js).is_empty());
        // Two crossings 6 m apart: their surfaces (no cluster: each its
        // own) would reach over each other without the mouth caps.
        let v = [
            [0.0, 0.0],
            [6.0, 0.0],
            [-60.0, 0.0],
            [66.0, 0.0],
            [0.0, -60.0],
            [0.0, 60.0],
            [6.0, -60.0],
            [6.0, 60.0],
        ];
        let roads = vec![
            Road::straight(&v, 2, 0, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 1, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 1, 3, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 4, 0, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 5, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 6, 1, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 1, 7, RoadClass::Residential, 5.0, |_| 0.0),
        ];
        let g = graph(&v, roads);
        let js = JunctionSet::new(&g);
        let o = surface_overlaps(&g, &js);
        assert!(o.is_empty(), "{o:?}");
    }
}
