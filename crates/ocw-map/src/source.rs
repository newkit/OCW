//! What the navigation map draws from, in the home package's metres: the
//! loaded packages of the world set (land use and buildings are read from
//! them where they are, nothing is copied) and the joined road graph with
//! a grid index, so a map tile finds its roads without a scan.

use std::collections::HashMap;
use std::sync::Arc;

use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::package::{TileKey, WorldPackage};
use ocw_world::world_set::Frame;

/// The road index's cell (m).
pub const ROAD_CELL_M: f64 = 250.0;

/// A loaded package and its place in the home metres.
#[derive(Debug, Clone)]
pub struct SourcePackage {
    pub pkg: Arc<WorldPackage>,
    pub frame: Frame,
}

/// A road of the navigation map (home metres).
#[derive(Debug, Clone, PartialEq)]
pub struct NaviRoad {
    pub class: RoadClass,
    pub name: Option<String>,
    pub tunnel: bool,
    pub points: Vec<[f64; 2]>,
    pub min: [f64; 2],
    pub max: [f64; 2],
}

/// The map's roads with their grid index.
#[derive(Debug, Default)]
struct RoadIndex {
    roads: Vec<NaviRoad>,
    grid: HashMap<(i32, i32), Vec<u32>>,
    /// The joined graph they were made from ([`MapSource::with_graph`]):
    /// a new source on the same graph shares them.
    graph: Option<Arc<RoadGraph>>,
}

/// The map's data (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct MapSource {
    pub packages: Vec<SourcePackage>,
    roads: Arc<RoadIndex>,
}

fn cell_of(p: [f64; 2]) -> (i32, i32) {
    (
        (p[0] / ROAD_CELL_M).floor() as i32,
        (p[1] / ROAD_CELL_M).floor() as i32,
    )
}

fn box_of(points: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    points.iter().fold(
        ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        },
    )
}

impl MapSource {
    /// The map of `packages` with the roads of `graph` (home metres; the
    /// world set's joined graph). Without a graph, each package's own
    /// graph (or its tiles' road strips, version 1) is used.
    pub fn new(packages: Vec<SourcePackage>, graph: Option<&RoadGraph>) -> Self {
        let roads = Arc::new(Self::road_index(&packages, graph));
        Self { packages, roads }
    }

    /// [`Self::new`] with the joined graph shared: when `before` was made
    /// from the same graph (the same `Arc`), its roads and their index are
    /// kept and only the packages change. A streamed world (a grid zone,
    /// spec 4.7.4) brings new resident tiles every few seconds while its
    /// graph stays; copying every road point of the zone each time took
    /// 100 – 130 ms of the frame on the Black Forest north grid (the
    /// desktop's hitch once a second, 2026-12-15).
    pub fn with_graph(
        packages: Vec<SourcePackage>,
        graph: Option<Arc<RoadGraph>>,
        before: Option<&MapSource>,
    ) -> Self {
        if let (Some(g), Some(b)) = (&graph, before)
            && b.roads.graph.as_ref().is_some_and(|bg| Arc::ptr_eq(bg, g))
        {
            return Self {
                packages,
                roads: b.roads.clone(),
            };
        }
        let mut index = Self::road_index(&packages, graph.as_deref());
        index.graph = graph;
        Self {
            packages,
            roads: Arc::new(index),
        }
    }

    /// Whether `other` shares this source's roads (tests, logs).
    pub fn shares_roads(&self, other: &MapSource) -> bool {
        Arc::ptr_eq(&self.roads, &other.roads)
    }

    fn road_index(packages: &[SourcePackage], graph: Option<&RoadGraph>) -> RoadIndex {
        let mut roads = Vec::new();
        let mut push = |class, name, tunnel, points: Vec<[f64; 2]>| {
            if points.len() >= 2 {
                let (min, max) = box_of(&points);
                roads.push(NaviRoad {
                    class,
                    name,
                    tunnel,
                    points,
                    min,
                    max,
                });
            }
        };
        match graph {
            Some(g) => {
                for e in &g.edges {
                    push(e.class, e.name.clone(), e.tunnel, e.points.clone());
                }
            }
            None => {
                for sp in packages {
                    match &sp.pkg.graph {
                        Some(g) => {
                            for e in &g.edges {
                                let pts = e.points.iter().map(|p| sp.frame.apply(*p)).collect();
                                push(e.class, e.name.clone(), e.tunnel, pts);
                            }
                        }
                        None => {
                            for s in sp.pkg.tiles.values().flat_map(|t| &t.roads) {
                                let pts = s
                                    .points
                                    .iter()
                                    .map(|p| sp.frame.apply([f64::from(p[0]), f64::from(p[2])]))
                                    .collect();
                                push(s.class, None, false, pts);
                            }
                        }
                    }
                }
            }
        }
        let mut grid: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
        for (i, r) in roads.iter().enumerate() {
            let (a, b) = (cell_of(r.min), cell_of(r.max));
            for cx in a.0..=b.0 {
                for cz in a.1..=b.1 {
                    grid.entry((cx, cz)).or_default().push(i as u32);
                }
            }
        }
        RoadIndex {
            roads,
            grid,
            graph: None,
        }
    }

    /// One package alone (its own metres).
    pub fn single(pkg: Arc<WorldPackage>) -> Self {
        let graph = pkg.graph.clone();
        Self::new(
            vec![SourcePackage {
                pkg,
                frame: Frame::IDENTITY,
            }],
            graph.as_deref(),
        )
    }

    pub fn roads(&self) -> &[NaviRoad] {
        &self.roads.roads
    }

    /// The roads whose box meets `min`…`max`, each once, in index order.
    pub fn roads_in(&self, min: [f64; 2], max: [f64; 2]) -> Vec<&NaviRoad> {
        let (a, b) = (cell_of(min), cell_of(max));
        let mut ids: Vec<u32> = Vec::new();
        for cx in a.0..=b.0 {
            for cz in a.1..=b.1 {
                if let Some(v) = self.roads.grid.get(&(cx, cz)) {
                    ids.extend_from_slice(v);
                }
            }
        }
        ids.sort_unstable();
        ids.dedup();
        ids.into_iter()
            .map(|i| &self.roads.roads[i as usize])
            .filter(|r| {
                r.max[0] >= min[0] && r.min[0] <= max[0] && r.max[1] >= min[1] && r.min[1] <= max[1]
            })
            .collect()
    }

    /// The package tiles (with their package) that meet the home-metre
    /// box `min`…`max`.
    pub fn tiles_in(&self, min: [f64; 2], max: [f64; 2]) -> Vec<(&SourcePackage, TileKey)> {
        let mut out = Vec::new();
        for sp in &self.packages {
            let (a, b) = (sp.frame.invert(min), sp.frame.invert(max));
            let lo = [a[0].min(b[0]), a[1].min(b[1])];
            let hi = [a[0].max(b[0]), a[1].max(b[1])];
            let size = f64::from(sp.pkg.tile_size_m.max(1.0));
            let k0 = TileKey::containing(lo, size);
            let k1 = TileKey::containing(hi, size);
            for x in k0.x..=k1.x {
                for z in k0.z..=k1.z {
                    let k = TileKey { x, z };
                    if sp.pkg.tiles.contains_key(&k) {
                        out.push((sp, k));
                    }
                }
            }
        }
        out
    }

    /// Whether any package has a tile at home point `p`.
    pub fn has_tile_at(&self, p: [f64; 2]) -> bool {
        self.packages.iter().any(|sp| {
            let q = sp.frame.invert(p);
            let k = TileKey::containing(q, f64::from(sp.pkg.tile_size_m.max(1.0)));
            sp.pkg.tiles.contains_key(&k)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::world_set::Frame;

    /// The desktop's hitch of 2026-12-15 (Black Forest north grid, once a
    /// second): every new set of resident tiles made the map copy every
    /// road point of the zone again. On the same joined graph the roads
    /// and their index are shared; another graph builds its own.
    #[test]
    fn a_new_source_on_the_same_graph_keeps_its_roads() {
        let pkg = Arc::new(crate::fixture::package());
        let graph = pkg.graph.clone();
        let packages = || {
            vec![SourcePackage {
                pkg: pkg.clone(),
                frame: Frame::IDENTITY,
            }]
        };
        let a = MapSource::with_graph(packages(), graph.clone(), None);
        assert!(!a.roads().is_empty());
        let b = MapSource::with_graph(packages(), graph.clone(), Some(&a));
        assert!(b.shares_roads(&a), "the same graph");
        assert_eq!(b.roads(), a.roads());
        // An equal graph that is another one (a neighbour joined): built
        // again.
        let other = pkg.graph.as_deref().map(|g| Arc::new(g.clone()));
        let c = MapSource::with_graph(packages(), other, Some(&b));
        assert!(!c.shares_roads(&b));
        assert_eq!(c.roads(), a.roads());
        // No joined graph: the packages' own roads, built every time.
        let d = MapSource::with_graph(packages(), None, Some(&a));
        let e = MapSource::with_graph(packages(), None, Some(&d));
        assert!(!e.shares_roads(&d));
        assert_eq!(MapSource::new(packages(), None).roads(), e.roads());
    }
}
