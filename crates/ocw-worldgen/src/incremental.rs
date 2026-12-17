//! The dirty-tile rule of the incremental world build (spec 4.7.4 S-3d,
//! step 2): which 1 km tiles a set of OSM changes can change.
//!
//! A tile is **dirty** when
//! 1. it lies within [`DirtyRule::context_m`] (1 km) of a changed object –
//!    a tile is built with its context, the roads and ground up to 1 km
//!    beyond it ([`DirtyReason::Near`]);
//! 2. a **through-road** whose profile the change touches runs within
//!    [`DirtyRule::road_reach_m`] of it: a road's heights are smoothed along
//!    the whole road ([`crate::chains::through_chains`], spec 4.3), so a
//!    change anywhere on it – its own geometry or class, a road joining it,
//!    a bridge, a stream crossing it – can move it everywhere, and the
//!    ground beside it follows ([`DirtyReason::Road`]); a road is touched
//!    when it passes within [`DirtyRule::touch_m`] of a change, in the old
//!    or the new graph;
//! 3. it lies within [`DirtyRule::relax_m`] (200 m) of a junction of such a
//!    road: the junction heights are relaxed again across all roads, and
//!    the end correction of a road fades out over 200 m
//!    ([`crate::profile::limit_grade_locally`], [`DirtyReason::Junction`]).
//!
//! A builder change dirties every tile ([`DirtyRule::everything`]); a new
//! DEM or imagery dirties the tiles it covers (an area shape over its
//! extent). Pure geometry on the package's metres; unit-tested here, the
//! world builder's `grid-update` applies it and checks it against a full
//! rebuild.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use ocw_world::graph::RoadGraph;
use ocw_world::package::TileKey;

/// The distances of the rule (m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirtyRule {
    /// The build's context around a tile.
    pub context_m: f64,
    /// A road whose geometry passes this close to a change is touched.
    pub touch_m: f64,
    /// The tiles of a touched road: those within this distance of its
    /// centreline (its strip and the conformed ground beside it).
    pub road_reach_m: f64,
    /// Around each junction of a touched road.
    pub relax_m: f64,
}

impl Default for DirtyRule {
    fn default() -> Self {
        Self {
            context_m: 1000.0,
            touch_m: 30.0,
            road_reach_m: 150.0,
            relax_m: 200.0,
        }
    }
}

/// Why a tile is dirty (the first reason found, in this order).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DirtyReason {
    /// Within the context of a changed object.
    Near,
    /// On a touched through-road.
    Road,
    /// Near a junction of a touched road.
    Junction,
    /// Everything: a builder change.
    All,
}

impl DirtyReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Near => "near a change",
            Self::Road => "on a touched road",
            Self::Junction => "near its junctions",
            Self::All => "builder change",
        }
    }
}

/// A piece of changed geometry in the package's metres.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// A polyline (one point: a point).
    Line(Vec<[f64; 2]>),
    /// Everything in the box of these points.
    Area(Vec<[f64; 2]>),
}

/// The rule's answer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dirty {
    pub tiles: BTreeMap<TileKey, DirtyReason>,
    /// Through-roads touched (in the old and the new graph, counted apart).
    pub roads: usize,
    /// Their length (km, both graphs).
    pub road_km: f64,
}

impl Dirty {
    pub fn count(&self, r: DirtyReason) -> usize {
        self.tiles.values().filter(|&&x| x == r).count()
    }
}

/// A primitive of the changes: a segment or a box.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Prim {
    Seg([f64; 2], [f64; 2]),
    Rect([f64; 2], [f64; 2]),
}

fn bbox(pts: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    let mut lo = [f64::INFINITY; 2];
    let mut hi = [f64::NEG_INFINITY; 2];
    for p in pts {
        lo = [lo[0].min(p[0]), lo[1].min(p[1])];
        hi = [hi[0].max(p[0]), hi[1].max(p[1])];
    }
    (lo, hi)
}

fn prims(changes: &[Change]) -> Vec<Prim> {
    let mut out = Vec::new();
    for c in changes {
        match c {
            Change::Line(l) if l.len() == 1 => out.push(Prim::Seg(l[0], l[0])),
            Change::Line(l) => out.extend(l.windows(2).map(|w| Prim::Seg(w[0], w[1]))),
            Change::Area(a) if !a.is_empty() => {
                let (lo, hi) = bbox(a);
                out.push(Prim::Rect(lo, hi));
            }
            Change::Area(_) => {}
        }
    }
    out
}

impl Prim {
    fn bounds(&self) -> ([f64; 2], [f64; 2]) {
        match *self {
            Prim::Seg(a, b) => bbox(&[a, b]),
            Prim::Rect(lo, hi) => (lo, hi),
        }
    }
}

fn dist2_point_seg(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let d = [b[0] - a[0], b[1] - a[1]];
    let l2 = d[0] * d[0] + d[1] * d[1];
    let t = if l2 > 0.0 {
        (((p[0] - a[0]) * d[0] + (p[1] - a[1]) * d[1]) / l2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let q = [a[0] + d[0] * t - p[0], a[1] + d[1] * t - p[1]];
    q[0] * q[0] + q[1] * q[1]
}

fn cross(o: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (d1, d2) = (cross(c, d, a), cross(c, d, b));
    let (d3, d4) = (cross(a, b, c), cross(a, b, d));
    (d1 > 0.0) != (d2 > 0.0) && (d3 > 0.0) != (d4 > 0.0) && d1 != 0.0 && d3 != 0.0
}

/// Distance between two segments.
pub fn seg_seg_dist(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> f64 {
    if segments_cross(a, b, c, d) {
        return 0.0;
    }
    dist2_point_seg(a, c, d)
        .min(dist2_point_seg(b, c, d))
        .min(dist2_point_seg(c, a, b))
        .min(dist2_point_seg(d, a, b))
        .sqrt()
}

fn inside(p: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> bool {
    p[0] >= lo[0] && p[0] <= hi[0] && p[1] >= lo[1] && p[1] <= hi[1]
}

/// Distance between a segment and a box (0 when they meet).
pub fn seg_rect_dist(a: [f64; 2], b: [f64; 2], lo: [f64; 2], hi: [f64; 2]) -> f64 {
    if inside(a, lo, hi) || inside(b, lo, hi) {
        return 0.0;
    }
    let c = [
        [lo[0], lo[1]],
        [hi[0], lo[1]],
        [hi[0], hi[1]],
        [lo[0], hi[1]],
    ];
    (0..4)
        .map(|i| seg_seg_dist(a, b, c[i], c[(i + 1) % 4]))
        .fold(f64::INFINITY, f64::min)
}

fn rect_rect_dist(alo: [f64; 2], ahi: [f64; 2], blo: [f64; 2], bhi: [f64; 2]) -> f64 {
    let dx = (blo[0] - ahi[0]).max(alo[0] - bhi[0]).max(0.0);
    let dz = (blo[1] - ahi[1]).max(alo[1] - bhi[1]).max(0.0);
    (dx * dx + dz * dz).sqrt()
}

fn prim_seg_dist(p: &Prim, a: [f64; 2], b: [f64; 2]) -> f64 {
    match *p {
        Prim::Seg(c, d) => seg_seg_dist(a, b, c, d),
        Prim::Rect(lo, hi) => seg_rect_dist(a, b, lo, hi),
    }
}

fn prim_rect_dist(p: &Prim, lo: [f64; 2], hi: [f64; 2]) -> f64 {
    match *p {
        Prim::Seg(a, b) => seg_rect_dist(a, b, lo, hi),
        Prim::Rect(a, b) => rect_rect_dist(a, b, lo, hi),
    }
}

/// The tiles (of size `tile_m`) within `r` of a primitive.
fn tiles_near(p: &Prim, r: f64, tile_m: f64, mut f: impl FnMut(TileKey)) {
    let (lo, hi) = p.bounds();
    let k0 = TileKey::containing([lo[0] - r, lo[1] - r], tile_m);
    let k1 = TileKey::containing([hi[0] + r, hi[1] + r], tile_m);
    for z in k0.z..=k1.z {
        for x in k0.x..=k1.x {
            let k = TileKey { x, z };
            let o = k.origin(tile_m);
            if prim_rect_dist(p, o, [o[0] + tile_m, o[1] + tile_m]) <= r {
                f(k);
            }
        }
    }
}

/// A bucket index of primitives on a square grid.
struct Buckets {
    cell: f64,
    map: HashMap<(i64, i64), Vec<usize>>,
}

impl Buckets {
    fn new(prims: &[Prim], cell: f64, pad: f64) -> Self {
        let mut map: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
        for (i, p) in prims.iter().enumerate() {
            let (lo, hi) = p.bounds();
            let (x0, z0) = (
                ((lo[0] - pad) / cell).floor() as i64,
                ((lo[1] - pad) / cell).floor() as i64,
            );
            let (x1, z1) = (
                ((hi[0] + pad) / cell).floor() as i64,
                ((hi[1] + pad) / cell).floor() as i64,
            );
            // A huge box: every cell would be too many; it is found by the
            // linear list below instead.
            if (x1 - x0 + 1) * (z1 - z0 + 1) > 4096 {
                map.entry((i64::MIN, i64::MIN)).or_default().push(i);
                continue;
            }
            for z in z0..=z1 {
                for x in x0..=x1 {
                    map.entry((x, z)).or_default().push(i);
                }
            }
        }
        Self { cell, map }
    }

    fn near(&self, a: [f64; 2], b: [f64; 2], mut f: impl FnMut(usize) -> bool) -> bool {
        let (lo, hi) = bbox(&[a, b]);
        if let Some(v) = self.map.get(&(i64::MIN, i64::MIN))
            && v.iter().any(|&i| f(i))
        {
            return true;
        }
        let (x0, z0) = (
            (lo[0] / self.cell).floor() as i64,
            (lo[1] / self.cell).floor() as i64,
        );
        let (x1, z1) = (
            (hi[0] / self.cell).floor() as i64,
            (hi[1] / self.cell).floor() as i64,
        );
        if (x1 - x0 + 1) * (z1 - z0 + 1) > 4096 {
            return self.map.values().flatten().any(|&i| f(i));
        }
        for z in z0..=z1 {
            for x in x0..=x1 {
                if let Some(v) = self.map.get(&(x, z))
                    && v.iter().any(|&i| f(i))
                {
                    return true;
                }
            }
        }
        false
    }
}

/// The dirty tiles of `changes` with the road graphs before and after
/// (both in the same metres; either may be missing). `road_changes` are
/// the changes that can move a road's heights (roads, water, bridges, …;
/// [`crate::osm_changes::touches_roads`]): only they touch through-roads.
pub fn dirty_tiles(
    changes: &[Change],
    road_changes: &[Change],
    graphs: &[&RoadGraph],
    tile_m: f64,
    rule: &DirtyRule,
) -> Dirty {
    let mut out = Dirty::default();
    let prims = prims(changes);
    let mark = |tiles: &mut BTreeMap<TileKey, DirtyReason>, k: TileKey, r: DirtyReason| {
        tiles.entry(k).or_insert(r);
    };
    // 1. The context of every change.
    for p in &prims {
        tiles_near(p, rule.context_m, tile_m, |k| {
            mark(&mut out.tiles, k, DirtyReason::Near)
        });
    }
    let prims = self::prims(road_changes);
    if prims.is_empty() {
        return out;
    }
    let buckets = Buckets::new(&prims, 500.0, rule.touch_m);
    // 2. and 3. The touched through-roads, their tiles and junctions.
    let mut road_tiles: BTreeSet<TileKey> = BTreeSet::new();
    let mut junction_tiles: BTreeSet<TileKey> = BTreeSet::new();
    for g in graphs {
        let touched: Vec<bool> = g
            .edges
            .iter()
            .map(|e| {
                e.points.windows(2).any(|w| {
                    buckets.near(w[0], w[1], |i| {
                        prim_seg_dist(&prims[i], w[0], w[1]) <= rule.touch_m
                    })
                }) || (e.points.len() == 1
                    && buckets.near(e.points[0], e.points[0], |i| {
                        prim_seg_dist(&prims[i], e.points[0], e.points[0]) <= rule.touch_m
                    }))
            })
            .collect();
        if !touched.iter().any(|&t| t) {
            continue;
        }
        for chain in crate::chains::through_chains(g, |_| true) {
            if !chain.iter().any(|&(e, _)| touched[e]) {
                continue;
            }
            out.roads += 1;
            for &(e, _) in &chain {
                let edge = &g.edges[e];
                out.road_km += edge.length_m() / 1000.0;
                for w in edge.points.windows(2) {
                    tiles_near(&Prim::Seg(w[0], w[1]), rule.road_reach_m, tile_m, |k| {
                        road_tiles.insert(k);
                    });
                }
            }
            for v in crate::chains::chain_vertices(g, &chain) {
                let p = g.vertices[v as usize];
                tiles_near(&Prim::Seg(p, p), rule.relax_m, tile_m, |k| {
                    junction_tiles.insert(k);
                });
            }
        }
    }
    for k in road_tiles {
        mark(&mut out.tiles, k, DirtyReason::Road);
    }
    for k in junction_tiles {
        mark(&mut out.tiles, k, DirtyReason::Junction);
    }
    out
}

/// Every tile of `tiles` dirty (a change of the builder itself: a full
/// rebuild).
pub fn everything(tiles: impl IntoIterator<Item = TileKey>) -> Dirty {
    Dirty {
        tiles: tiles.into_iter().map(|k| (k, DirtyReason::All)).collect(),
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, VertexId};

    fn edge(id: u64, from: u32, to: u32, points: Vec<[f64; 2]>) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points,
            class: RoadClass::Secondary,
            name: Some("Made-up Road".into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: Vec::new(),
        }
    }

    /// A straight road from x = 0 to 12 km at z = 5.5 km, split into three
    /// edges, and a side road going north from x = 6 km.
    fn graph() -> RoadGraph {
        RoadGraph {
            vertices: vec![
                [0.0, 5500.0],
                [4000.0, 5500.0],
                [8000.0, 5500.0],
                [12000.0, 5500.0],
                [6000.0, 5500.0],
                [6000.0, 2500.0],
            ],
            edges: vec![
                edge(1, 0, 1, vec![[0.0, 5500.0], [4000.0, 5500.0]]),
                edge(2, 1, 4, vec![[4000.0, 5500.0], [6000.0, 5500.0]]),
                edge(5, 4, 2, vec![[6000.0, 5500.0], [8000.0, 5500.0]]),
                edge(3, 2, 3, vec![[8000.0, 5500.0], [12000.0, 5500.0]]),
                edge(4, 4, 5, vec![[6000.0, 5500.0], [6000.0, 2500.0]]),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn distances() {
        assert_eq!(
            seg_seg_dist([0.0, 0.0], [2.0, 2.0], [0.0, 2.0], [2.0, 0.0]),
            0.0
        );
        assert!((seg_seg_dist([0.0, 0.0], [1.0, 0.0], [0.0, 3.0], [1.0, 3.0]) - 3.0).abs() < 1e-9);
        assert_eq!(
            seg_rect_dist([5.0, 5.0], [6.0, 6.0], [0.0, 0.0], [10.0, 10.0]),
            0.0
        );
        assert_eq!(
            seg_rect_dist([-5.0, 5.0], [15.0, 5.0], [0.0, 0.0], [10.0, 10.0]),
            0.0
        );
        assert!(
            (seg_rect_dist([13.0, 0.0], [13.0, 10.0], [0.0, 0.0], [10.0, 10.0]) - 3.0).abs() < 1e-9
        );
        assert!(
            (rect_rect_dist([0.0, 0.0], [1.0, 1.0], [4.0, 5.0], [6.0, 6.0]) - 5.0).abs() < 1e-9
        );
    }

    #[test]
    fn a_point_change_dirties_the_tiles_within_one_km() {
        let rule = DirtyRule::default();
        // In the middle of tile (20, 20): the 3 x 3 tiles around, the
        // ring's corners too (their nearest corner is 0.5 * sqrt 2 km away).
        let d = dirty_tiles(
            &[Change::Line(vec![[20500.0, 20500.0]])],
            &[Change::Line(vec![[20500.0, 20500.0]])],
            &[],
            1000.0,
            &rule,
        );
        assert_eq!(d.tiles.len(), 9, "{:?}", d.tiles.keys());
        assert!(d.tiles.values().all(|&r| r == DirtyReason::Near));
        // Near a tile corner: tiles within 1 km of the point, not more.
        let p = [20100.0, 20100.0];
        let d = dirty_tiles(
            &[Change::Line(vec![p])],
            &[Change::Line(vec![p])],
            &[],
            1000.0,
            &rule,
        );
        for k in d.tiles.keys() {
            let o = k.origin(1000.0);
            let dist = rect_rect_dist(p, p, o, [o[0] + 1000.0, o[1] + 1000.0]);
            assert!(dist <= 1000.0);
        }
        // Exactly the tiles within the distance (brute force).
        let mut want = BTreeSet::new();
        for z in 15..26 {
            for x in 15..26 {
                let k = TileKey { x, z };
                let o = k.origin(1000.0);
                if rect_rect_dist(p, p, o, [o[0] + 1000.0, o[1] + 1000.0]) <= 1000.0 {
                    want.insert(k);
                }
            }
        }
        assert_eq!(d.tiles.keys().copied().collect::<BTreeSet<_>>(), want);
        // No changes: nothing dirty.
        assert!(
            dirty_tiles(&[], &[], &[&graph()], 1000.0, &rule)
                .tiles
                .is_empty()
        );
    }

    #[test]
    fn an_area_change_dirties_its_inside_and_context() {
        let a = Change::Area(vec![
            [10200.0, 10200.0],
            [14800.0, 12800.0],
            [12000.0, 11000.0],
        ]);
        let c = [a];
        let d = dirty_tiles(&c, &c, &[], 1000.0, &DirtyRule::default());
        // Inside: x 10..=14, z 10..=12; with 1 km: x 9..=15, z 9..=13.
        assert!(d.tiles.contains_key(&TileKey { x: 12, z: 11 }));
        assert!(d.tiles.contains_key(&TileKey { x: 9, z: 9 }));
        assert!(d.tiles.contains_key(&TileKey { x: 15, z: 13 }));
        assert!(!d.tiles.contains_key(&TileKey { x: 16, z: 11 }));
        assert_eq!(d.tiles.len(), 7 * 5);
    }

    #[test]
    fn a_change_on_a_road_dirties_the_whole_through_road_and_its_junctions() {
        let g = graph();
        let rule = DirtyRule::default();
        // A change right on the main road at x = 1 km.
        let d = dirty_tiles(
            &[Change::Line(vec![[1000.0, 5500.0]])],
            &[Change::Line(vec![[1000.0, 5500.0]])],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!(d.roads, 1, "the three edges are one through-road");
        // Every tile along the road, out to x = 12 km.
        for x in 0..12 {
            assert!(d.tiles.contains_key(&TileKey { x, z: 5 }), "x {x}");
        }
        assert_eq!(d.tiles[&TileKey { x: 9, z: 5 }], DirtyReason::Road);
        // Within 150 m of the road at z = 5.5 km: only row 5.
        assert!(!d.tiles.contains_key(&TileKey { x: 9, z: 4 }));
        assert!(!d.tiles.contains_key(&TileKey { x: 9, z: 6 }));
        // The side road is another through-road, not touched; but its
        // junction with the main road dirties 200 m around it (row 5 only:
        // the junction is 500 m from the rows' borders).
        assert!(!d.tiles.contains_key(&TileKey { x: 6, z: 3 }));
        // A change far from any road: only its context.
        let d = dirty_tiles(
            &[Change::Line(vec![[20500.0, 20500.0]])],
            &[Change::Line(vec![[20500.0, 20500.0]])],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!((d.roads, d.tiles.len()), (0, 9));
        // A change 25 m beside the road touches it; 40 m does not.
        let d = dirty_tiles(
            &[Change::Line(vec![[11000.0, 5525.0]])],
            &[Change::Line(vec![[11000.0, 5525.0]])],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!(d.roads, 1);
        let d = dirty_tiles(
            &[Change::Line(vec![[11000.0, 5540.0]])],
            &[Change::Line(vec![[11000.0, 5540.0]])],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!(d.roads, 0);
        // A shop on the road (no road tags): only its context.
        let d = dirty_tiles(
            &[Change::Line(vec![[1500.0, 5500.0]])],
            &[],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!((d.roads, d.tiles.len()), (0, 9));
    }

    #[test]
    fn junctions_of_a_touched_road_dirty_two_hundred_metres_around() {
        // The junction on a tile border: the 200 m reach the tile beyond.
        let mut g = graph();
        for v in &mut g.vertices {
            if v[1] == 5500.0 {
                v[1] = 5950.0;
            }
        }
        for e in &mut g.edges {
            for p in &mut e.points {
                if p[1] == 5500.0 {
                    p[1] = 5950.0;
                }
            }
        }
        let rule = DirtyRule {
            road_reach_m: 10.0,
            ..DirtyRule::default()
        };
        // Touch the side road at its north end.
        let d = dirty_tiles(
            &[Change::Line(vec![[6000.0, 2500.0]])],
            &[Change::Line(vec![[6000.0, 2500.0]])],
            &[&g],
            1000.0,
            &rule,
        );
        assert_eq!(d.roads, 1);
        // The junction at (6000, 5950) is 50 m from row 6: dirty by it.
        assert_eq!(
            d.tiles.get(&TileKey { x: 5, z: 6 }),
            Some(&DirtyReason::Junction)
        );
        assert_eq!(
            d.tiles.get(&TileKey { x: 6, z: 6 }),
            Some(&DirtyReason::Junction)
        );
        // Not along the main road further on.
        assert!(!d.tiles.contains_key(&TileKey { x: 9, z: 6 }));
    }

    #[test]
    fn the_old_and_the_new_graph_both_count() {
        // The road was deleted: only the old graph has it.
        let g = graph();
        let empty = RoadGraph::default();
        let c = [Change::Line(vec![[2000.0, 5500.0], [3000.0, 5500.0]])];
        let d = dirty_tiles(&c, &c, &[&g, &empty], 1000.0, &DirtyRule::default());
        assert_eq!(d.roads, 1);
        assert!(d.tiles.contains_key(&TileKey { x: 11, z: 5 }));
        assert!(
            everything([TileKey { x: 1, z: 1 }]).tiles[&TileKey { x: 1, z: 1 }] == DirtyReason::All
        );
    }
}
