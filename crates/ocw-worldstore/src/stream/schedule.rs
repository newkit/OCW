//! What a streamed world loads ahead of the rider (spec 4.7.4 *Prefetch*,
//! S-1): besides the near radius around the rider (3 km,
//! [`super::resident::Residency::fetch_radius`]), the **corridor** of
//! every tile within [`CORRIDOR_M`] of the road ahead – on a route the
//! route itself, in free ride **every exit of the next junctions**, the
//! road graph followed from the rider along each branch for at least
//! [`AHEAD_MIN_M`] or [`AHEAD_S`] at the current speed, whichever is
//! longer. The tiles come nearest along the road first, so the ride never
//! reaches a tile that is still on its way. Pure (no files, threads or
//! clocks): the apps give the rider's position, track and speed.

use std::collections::{BTreeSet, BinaryHeap};

use ocw_world::RoadNetwork;
use ocw_world::package::TileKey;

/// Tiles within this distance of the road ahead are loaded (m).
pub const CORRIDOR_M: f64 = 2000.0;
/// The road ahead reaches at least this far (m) …
pub const AHEAD_MIN_M: f64 = 5000.0;
/// … or this many seconds at the current speed, whichever is longer.
pub const AHEAD_S: f64 = 600.0;
/// The points along the road ahead are this far apart (m).
pub const STEP_M: f64 = 250.0;
/// At most this many points for a junction fan (a dense city's net).
pub const MAX_FAN_POINTS: usize = 4000;

/// A ride starts only with the ground within this distance of its start (m):
/// the first view and the road of the first seconds, whichever way it goes.
pub const FIRST_GROUND_M: f64 = 250.0;
/// A tile of it that did not come (the network, the server) is asked for
/// again this long (s); then the ride starts without it and says so.
pub const FIRST_GROUND_WAIT_S: f64 = 30.0;

/// How far ahead the road is followed at `speed_mps` (m).
pub fn ahead_m(speed_mps: f64) -> f64 {
    AHEAD_MIN_M.max(speed_mps.max(0.0) * AHEAD_S)
}

/// The tiles (of `tile_size_m`) within `corridor_m` of the `points`
/// (package metres, in the order the rider meets them): each tile once,
/// in the order of the first point that reaches it, nearest to that point
/// first.
pub fn corridor_tiles(points: &[[f64; 2]], corridor_m: f64, tile_size_m: f64) -> Vec<TileKey> {
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    let r = (corridor_m / tile_size_m).ceil() as i32;
    for p in points {
        let c = TileKey::containing(*p, tile_size_m);
        let mut near: Vec<(f64, TileKey)> = Vec::new();
        for dz in -r..=r {
            for dx in -r..=r {
                let k = TileKey {
                    x: c.x + dx,
                    z: c.z + dz,
                };
                let d = box_distance(k, tile_size_m, *p);
                if d <= corridor_m && !seen.contains(&k) {
                    near.push((d, k));
                }
            }
        }
        // The tile under the point first (a point on a tile's edge is 0 m
        // from its neighbour too).
        near.sort_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then((a.1 != c).cmp(&(b.1 != c)))
                .then(a.1.cmp(&b.1))
        });
        for (_, k) in near {
            seen.insert(k);
            out.push(k);
        }
    }
    out
}

/// Distance from `p` to the square of tile `k` (0 inside).
pub(super) fn box_distance(k: TileKey, size: f64, p: [f64; 2]) -> f64 {
    let o = k.origin(size);
    let dx = (o[0] - p[0]).max(p[0] - (o[0] + size)).max(0.0);
    let dz = (o[1] - p[1]).max(p[1] - (o[1] + size)).max(0.0);
    dx.hypot(dz)
}

/// Points every `step_m` along the road graph from the rider on edge
/// `edge` at `offset_m`, riding `forward` (along the edge's direction or
/// against it), out to `reach_m` along every branch: at each junction on
/// the way every exit is followed (the junction fan of spec 4.7.4
/// *Prefetch* 3). Nearest along the road first; one-ways are ignored (a
/// rider may turn there in free ride's wild mode, and the tiles are the
/// same). At most [`MAX_FAN_POINTS`].
pub fn junction_fan(
    net: &RoadNetwork,
    edge: usize,
    offset_m: f64,
    forward: bool,
    reach_m: f64,
    step_m: f64,
) -> Vec<[f64; 2]> {
    let step = step_m.max(10.0);
    let mut out: Vec<[f64; 2]> = Vec::new();
    // The roads' own centrelines: the dense geometry with its heights stays
    // once made, 8 MB for the roads ahead in the Black Forest (spec 10G
    // *Where a phone's memory goes*).
    let point = |e: usize, s: f64| net.edge(e).point_at(s);
    // The rest of the rider's edge.
    let len = net.edge(edge).length_m();
    let rest = if forward { len - offset_m } else { offset_m }.max(0.0);
    let mut s = 0.0;
    while s <= rest.min(reach_m) {
        let at = if forward { offset_m + s } else { offset_m - s };
        out.push(point(edge, at.clamp(0.0, len)));
        s += step;
    }
    if rest >= reach_m {
        return out;
    }
    // Then every branch, shortest distance first (Dijkstra over the
    // vertices; each edge walked once).
    #[derive(PartialEq)]
    struct Node(f64, ocw_world::graph::VertexId);
    impl Eq for Node {}
    impl PartialOrd for Node {
        fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
            Some(self.cmp(o))
        }
    }
    impl Ord for Node {
        fn cmp(&self, o: &Self) -> std::cmp::Ordering {
            // A min-heap by distance.
            o.0.total_cmp(&self.0).then(o.1.0.cmp(&self.1.0))
        }
    }
    let mut heap = BinaryHeap::new();
    heap.push(Node(rest, net.end_vertex(edge, forward)));
    let mut walked: BTreeSet<usize> = [edge].into();
    let mut done: BTreeSet<u32> = BTreeSet::new();
    while let Some(Node(d, v)) = heap.pop() {
        if !done.insert(v.0) || out.len() >= MAX_FAN_POINTS {
            continue;
        }
        for &e in net.edges_at(v) {
            if !walked.insert(e) {
                continue;
            }
            let fwd = net.start_vertex(e, true) == v;
            let len = net.edge(e).length_m();
            let mut s = step - (d % step);
            while s <= len && d + s <= reach_m {
                let at = if fwd { s } else { len - s };
                out.push(point(e, at));
                s += step;
            }
            if d + len < reach_m {
                heap.push(Node(d + len, net.end_vertex(e, fwd)));
            }
        }
    }
    out.truncate(MAX_FAN_POINTS);
    out
}

/// Points every `step_m` along a track from `from_m` to `from_m +
/// reach_m` (a route ridden: `sample(distance)` gives the point; a
/// route's end ends them).
pub fn track_ahead(
    sample: impl Fn(f64) -> [f64; 2],
    from_m: f64,
    reach_m: f64,
    length_m: Option<f64>,
    step_m: f64,
) -> Vec<[f64; 2]> {
    let end = length_m.map_or(from_m + reach_m, |l| l.min(from_m + reach_m));
    let step = step_m.max(10.0);
    let mut out = Vec::new();
    let mut d = from_m;
    while d <= end {
        out.push(sample(d));
        d += step;
    }
    out
}

/// The chunks of `corridor` (tiles in riding order, [`corridor_tiles`] of
/// a whole route) for the disk cache, nearest first (spec 4.7.4
/// *Prefetch* 3: a route's whole corridor streams into the cache behind
/// the tiles the ride asks for, so a ride whose network drops later rides
/// on in it). Shared by both apps.
pub fn prefetch_chunks(
    corridor: &[TileKey],
    chunks: &std::collections::BTreeMap<TileKey, usize>,
) -> Vec<usize> {
    corridor
        .iter()
        .filter_map(|k| chunks.get(k).copied())
        .collect()
}

/// A ride starts when the corridor of this much road ahead is on the
/// device (spec 4.7.4 Q6 (b): the first 5 km, then stream; m).
pub const START_AHEAD_M: f64 = 5000.0;

/// The points of `points` (a route, nearest first) up to `reach_m` along
/// them: the first 5 km whose corridor a ride waits for (4.7.4 Q6).
pub fn first_m(points: &[[f64; 2]], reach_m: f64) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    let mut along = 0.0;
    for (i, p) in points.iter().enumerate() {
        if along > reach_m {
            break;
        }
        out.push(*p);
        if let Some(q) = points.get(i + 1) {
            along += (q[0] - p[0]).hypot(q[1] - p[1]);
        }
    }
    out
}

/// How far along a track from `from_m` every tile under the road is on
/// the device (`cached` says it of a tile; spec 4.7.4 *When the network
/// drops mid-ride*: "Offline – the world is cached for 8.4 km ahead"):
/// the distance to the first point whose tile is not, at most `max_m`
/// (or to `length_m`, the track's end).
pub fn cached_ahead_m(
    sample: impl Fn(f64) -> [f64; 2],
    from_m: f64,
    max_m: f64,
    length_m: Option<f64>,
    tile_size_m: f64,
    cached: impl Fn(TileKey) -> bool,
) -> f64 {
    let end = length_m.map_or(from_m + max_m, |l| l.min(from_m + max_m));
    let step = (tile_size_m / 10.0).clamp(10.0, STEP_M);
    let mut d = from_m;
    while d <= end {
        if !cached(TileKey::containing(sample(d), tile_size_m)) {
            return (d - from_m).max(0.0);
        }
        d += step;
    }
    (end - from_m).max(0.0)
}

/// The radius around `centre` (m) within which every tile is on the
/// device (free ride's "cached for 3.0 km around you"): whole rings of
/// tiles, at most `max_rings`.
pub fn cached_radius_m(
    centre: [f64; 2],
    tile_size_m: f64,
    max_rings: i32,
    cached: impl Fn(TileKey) -> bool,
) -> f64 {
    let c = TileKey::containing(centre, tile_size_m);
    let mut ok_rings = -1;
    'rings: for r in 0..=max_rings {
        for dz in -r..=r {
            for dx in -r..=r {
                if dx.abs().max(dz.abs()) != r {
                    continue;
                }
                if !cached(TileKey {
                    x: c.x + dx,
                    z: c.z + dz,
                }) {
                    break 'rings;
                }
            }
        }
        ok_rings = r;
    }
    if ok_rings < 0 {
        return 0.0;
    }
    // From the rider to the nearest edge of the cached square.
    let o = c.origin(tile_size_m);
    let inner = [
        centre[0] - o[0],
        o[0] + tile_size_m - centre[0],
        centre[1] - o[1],
        o[1] + tile_size_m - centre[1],
    ]
    .into_iter()
    .fold(f64::INFINITY, f64::min);
    inner + f64::from(ok_rings) * tile_size_m
}

/// The HUD's offline note (spec 4.7.4): the cached distance along the
/// route, or in free ride the radius cached at full detail.
pub fn offline_note(ahead_m: Option<f64>, radius_m: Option<f64>) -> String {
    let km = |m: f64| (m / 100.0).floor() / 10.0;
    match (ahead_m, radius_m) {
        (Some(a), _) => format!("Offline – the world is cached for {:.1} km ahead", km(a)),
        (None, Some(r)) => format!(
            "Offline – the world is cached for {:.1} km around you",
            km(r)
        ),
        (None, None) => "Offline – riding on what is cached".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};

    pub(crate) fn key(x: i32, z: i32) -> TileKey {
        TileKey { x, z }
    }

    fn edge(id: u64, from: u32, to: u32, pts: &[[f64; 2]]) -> Edge {
        Edge {
            id: EdgeId(id),
            from: VertexId(from),
            to: VertexId(to),
            points: pts.to_vec(),
            class: RoadClass::Secondary,
            name: None,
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

    /// A road east from x 0 to 3 km, then a Y: one branch north-east to
    /// (9 km, -6 km), one south-east to (9 km, 6 km); and a side road
    /// back west from the start (behind the rider).
    pub(crate) fn y_junction() -> RoadNetwork {
        let g = RoadGraph {
            vertices: vec![
                [0.0, 0.0],
                [3000.0, 0.0],
                [9000.0, -6000.0],
                [9000.0, 6000.0],
                [-4000.0, 0.0],
            ],
            edges: vec![
                edge(1, 0, 1, &[[0.0, 0.0], [3000.0, 0.0]]),
                edge(2, 1, 2, &[[3000.0, 0.0], [9000.0, -6000.0]]),
                edge(3, 3, 1, &[[9000.0, 6000.0], [3000.0, 0.0]]),
                edge(4, 4, 0, &[[-4000.0, 0.0], [0.0, 0.0]]),
            ],
            ..RoadGraph::default()
        };
        RoadNetwork::new(g)
    }

    #[test]
    fn the_route_corridor_is_prefetched_in_riding_order() {
        let pts: Vec<[f64; 2]> = (0..=10).map(|i| [i as f64 * 500.0, 500.0]).collect();
        let tiles = corridor_tiles(&pts, CORRIDOR_M, 1000.0);
        // A package with every second column.
        let chunks: std::collections::BTreeMap<TileKey, usize> = tiles
            .iter()
            .filter(|k| k.x % 2 == 0)
            .enumerate()
            .map(|(i, k)| (*k, 100 + i))
            .collect();
        let want = prefetch_chunks(&tiles, &chunks);
        assert_eq!(want.len(), chunks.len());
        // Nearest the start first: the first chunk is of column -2 or 0.
        let first = chunks.iter().find(|(_, i)| **i == want[0]).unwrap().0;
        assert!(first.x <= 0, "{first:?}");
    }

    #[test]
    fn the_cached_distance_and_radius_and_the_note() {
        // A road east along z = 500; tiles of columns 0 … 4 are cached.
        let cached = |k: TileKey| (0..=4).contains(&k.x) && (-3..=3).contains(&k.z);
        let along = |d: f64| [d, 500.0];
        let a = cached_ahead_m(along, 1200.0, 50_000.0, None, 1000.0, cached);
        // Column 5 starts at x 5000: 3.8 km ahead of x 1200.
        assert!((a - 3800.0).abs() <= 100.0, "{a}");
        // The track's end comes first.
        assert_eq!(
            cached_ahead_m(along, 1200.0, 50_000.0, Some(2000.0), 1000.0, cached),
            800.0
        );
        // Free ride at (2500, 500): rings 0 … 2 cached (columns 0 … 4),
        // ring 3 is not – 2 km plus 0.5 km to the edge of the centre tile.
        let r = cached_radius_m([2500.0, 500.0], 1000.0, 6, cached);
        assert!((r - 2500.0).abs() < 1e-9, "{r}");
        assert_eq!(cached_radius_m([9500.0, 500.0], 1000.0, 6, cached), 0.0);
        assert_eq!(
            offline_note(Some(8_460.0), None),
            "Offline – the world is cached for 8.4 km ahead"
        );
        assert_eq!(
            offline_note(None, Some(2_500.0)),
            "Offline – the world is cached for 2.5 km around you"
        );
        // The first 5 km of a route.
        let pts: Vec<[f64; 2]> = (0..=40).map(|i| [i as f64 * 250.0, 0.0]).collect();
        let f = first_m(&pts, START_AHEAD_M);
        assert_eq!(f.last().unwrap()[0], 5000.0);
    }

    #[test]
    fn the_corridor_takes_every_tile_within_two_km_of_the_road_in_riding_order() {
        // A straight road east along z = 500 (the middle of row 0).
        let pts: Vec<[f64; 2]> = (0..=10).map(|i| [i as f64 * 500.0, 500.0]).collect();
        let tiles = corridor_tiles(&pts, CORRIDOR_M, 1000.0);
        // Rows -2 … 2 are within 2 km of z = 500 (row 3 starts 2.5 km
        // away) from column -2 (1 km before the road's start) to 6;
        // beyond the road's end (x 5000) the corridor is round: column 7
        // (2 km on) only in row 0.
        let set: BTreeSet<TileKey> = tiles.iter().copied().collect();
        assert_eq!(set.len(), tiles.len(), "each tile once");
        for z in -2..=2 {
            for x in -2..=6 {
                assert!(set.contains(&key(x, z)), "{x},{z}");
            }
        }
        assert!(set.contains(&key(7, 0)) && !set.contains(&key(7, 1)));
        assert!(!set.contains(&key(0, 3)) && !set.contains(&key(8, 0)));
        assert_eq!(set.len(), 9 * 5 + 1);
        // The rider's own tile first, the far end last.
        assert_eq!(tiles[0], key(0, 0));
        let pos = |k| tiles.iter().position(|t| *t == k).unwrap();
        assert!(pos(key(1, 0)) < pos(key(4, 0)));
        assert!(pos(key(4, 0)) < pos(key(7, 0)));
    }

    #[test]
    fn the_junction_fan_follows_every_exit_ahead_and_nothing_behind() {
        let net = y_junction();
        // At 1 km along the first edge, riding east; 8 km ahead.
        let pts = junction_fan(&net, 0, 1000.0, true, 8000.0, STEP_M);
        let tiles: BTreeSet<TileKey> = corridor_tiles(&pts, 0.0, 1000.0).into_iter().collect();
        // Both branches of the Y are followed …
        assert!(pts.iter().any(|p| p[1] < -3000.0), "north-east branch");
        assert!(pts.iter().any(|p| p[1] > 3000.0), "south-east branch");
        // … to 8 km along the road (2 km before the junction, then 6 km
        // of each 8.5 km branch), not to their ends.
        assert!(pts.iter().all(|p| p[0] < 7300.0), "{pts:?}");
        // Nothing behind the rider: the side road west stays out.
        assert!(pts.iter().all(|p| p[0] >= 1000.0 - 1e-6));
        assert!(!tiles.contains(&key(-1, 0)));
        // Nearest first: the rider's point leads.
        assert_eq!(pts[0], [1000.0, 0.0]);
        // Riding west instead: the side road, not the Y.
        // It leaves no dense geometry of the roads ahead behind (8 MB in the
        // Black Forest, spec 10G *Where a phone's memory goes*).
        assert_eq!(net.geometry_made(), 0);
        let back = junction_fan(&net, 0, 1000.0, false, 3000.0, STEP_M);
        assert!(
            back.iter()
                .all(|p| p[0] <= 1000.0 + 1e-6 && p[0] >= -2000.0 - 1e-6)
        );
        assert!(back.iter().any(|p| p[0] < -1500.0));
    }

    #[test]
    fn the_road_ahead_is_five_km_or_ten_minutes() {
        assert_eq!(ahead_m(0.0), 5000.0);
        assert_eq!(ahead_m(5.0), 5000.0);
        // 40 km/h: 6.7 km; downhill at 70 km/h: 11.7 km.
        assert!((ahead_m(40.0 / 3.6) - 6666.7).abs() < 1.0);
        assert!((ahead_m(70.0 / 3.6) - 11666.7).abs() < 1.0);
        let pts = track_ahead(|d| [d, 0.0], 1000.0, 5000.0, Some(4000.0), 1000.0);
        assert_eq!(
            pts,
            [[1000.0, 0.0], [2000.0, 0.0], [3000.0, 0.0], [4000.0, 0.0]]
        );
    }
}
