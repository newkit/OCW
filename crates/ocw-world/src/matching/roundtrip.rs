//! Library routes round-trip (spec 2.7 *The route library*): a route's
//! GPX as `world-builder route-index` exports it ([`route_gpx`]), matched
//! back onto the same graph with the default parameters, gives the same
//! edges ([`round_trip`]). The export writes a point at most every 10 m
//! along each edge step (and at both ends of every step) and the off-road
//! parts' own points, with the road's height, to 9 decimals of a degree;
//! the matcher keeps one-way roads as the route rides them
//! ([`super::MatchParams::oneway_factor`]) and every point where the track
//! turns back (a U-turn's place).
//!
//! Consumers that have the route's edge list (the `ocw-graph-route` text,
//! the root's `edges_sha256`) on the same grid version use it and never
//! re-match; the GPX is for other apps and for other versions.

use crate::geo::Projection;
use crate::gpx::{Gpx, GpxPoint};
use crate::graph_route::{GraphRoute, RoutePlan, RouteStep};
use crate::network::RoadNetwork;
use crate::path::Segment;

/// Largest spacing of the exported points along an edge (m).
pub const GPX_STEP_M: f64 = 10.0;
/// Decimals of a degree in the exported points (about 0.1 mm: a route
/// that starts or ends inside an edge matches back onto the same
/// centimetres).
pub const GPX_DECIMALS: usize = 9;

/// A route on `net` as a GPX track: a point at most every
/// [`GPX_STEP_M`] along each edge step (and at every step's ends) with
/// the road's height, the off-road parts' points as stored.
pub fn route_gpx(plan: &RoutePlan, net: &RoadNetwork, proj: &Projection, name: &str) -> String {
    let mut pts: Vec<GpxPoint> = Vec::new();
    let mut last: Option<[f64; 3]> = None;
    let mut push = |p: [f64; 3], pts: &mut Vec<GpxPoint>| {
        if last.is_some_and(|l| (l[0] - p[0]).hypot(l[2] - p[2]) < 0.01) {
            return;
        }
        last = Some(p);
        let (lat, lon) = proj.unproject([p[0], p[2]]);
        pts.push(GpxPoint {
            lat,
            lon,
            ele: Some(p[1]),
        });
    };
    for s in &plan.steps {
        match *s {
            Segment::Edge { edge, from_m, to_m } => {
                let g = net.geometry(edge);
                let n = ((to_m - from_m).abs() / GPX_STEP_M).ceil().max(1.0) as usize;
                for k in 0..=n {
                    let d = from_m + (to_m - from_m) * k as f64 / n as f64;
                    push(g.point_at(d), &mut pts);
                }
            }
            Segment::Track(t) => {
                if let Some(t) = plan.track(t) {
                    for p in &t.points {
                        push(*p, &mut pts);
                    }
                }
            }
            Segment::Turnaround(_) => {}
        }
    }
    Gpx::to_text_with(name, &pts, GPX_DECIMALS)
}

/// The edges a route rides, without the metres: each edge step's stable
/// id and direction, the U-turns, the off-road parts and the loop flag.
pub fn edge_sequence(r: &GraphRoute) -> Vec<String> {
    let mut out: Vec<String> = r
        .steps
        .iter()
        .map(|s| match s {
            RouteStep::Edge { id, from_m, to_m } => {
                format!("{}{}", id.0, if to_m >= from_m { '+' } else { '-' })
            }
            RouteStep::Turnaround => "turn".into(),
            RouteStep::Track(_) => "track".into(),
        })
        .collect();
    if r.is_loop {
        out.push("loop".into());
    }
    out
}

/// A route's GPX matched back onto its graph.
#[derive(Debug, Clone)]
pub struct RoundTrip {
    /// The route the GPX matched to.
    pub matched: GraphRoute,
    /// The matcher's summary.
    pub summary: String,
    /// The same [`crate::grid::routes::edges_fingerprint`] (the same edges
    /// and metres, the same off-road parts).
    pub same_sha: bool,
    /// The same [`edge_sequence`].
    pub same_edges: bool,
}

impl RoundTrip {
    /// Where the matched route first leaves the route's edges (step index
    /// of each), if it does.
    pub fn first_difference(&self, route: &GraphRoute) -> Option<(usize, String, String)> {
        let (a, b) = (edge_sequence(route), edge_sequence(&self.matched));
        let n = a.len().max(b.len());
        (0..n).find_map(|k| {
            let (x, y) = (a.get(k), b.get(k));
            (x != y).then(|| {
                (
                    k,
                    x.cloned().unwrap_or_else(|| "(end)".into()),
                    y.cloned().unwrap_or_else(|| "(end)".into()),
                )
            })
        })
    }
}

/// Exports `route` as GPX ([`route_gpx`], projected with `proj`) and
/// matches it back onto `net` with the default parameters and the route's
/// off-road rule.
pub fn round_trip(
    route: &GraphRoute,
    net: &RoadNetwork,
    proj: &Projection,
) -> Result<RoundTrip, String> {
    let plan = route.resolve(net).map_err(|e| e.to_string())?;
    let text = route_gpx(&plan, net, proj, &route.name);
    let gpx = Gpx::parse(&text)?;
    let params = super::MatchParams::default().with_rule(route.off_road);
    let report =
        super::match_gpx(net, &gpx, *proj, &route.name, &params).map_err(|e| e.to_string())?;
    let matched = GraphRoute::from_plan(&report.plan, net);
    let fp = crate::grid::routes::edges_fingerprint;
    Ok(RoundTrip {
        same_sha: fp(&matched) == fp(route),
        same_edges: edge_sequence(&matched) == edge_sequence(route),
        summary: report.summary(),
        matched,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{EdgeId, Oneway};
    use crate::graph_route::{TrackPoint, TrackStep};
    use crate::network::tests::graph;

    /// A made-up valley: a straight road (1000) into a hairpin (1001)
    /// whose way back runs 30 m beside it, a one-way road (1002, only
    /// north to south) with a legal two-way detour 25 m west of it
    /// (1003 – 1005), a tunnel (1006) under a crossing road (1007), and a
    /// field between the tunnel's end and a last road (1008).
    fn valley() -> RoadNetwork {
        let mut g = graph(
            &[
                [0.0, 0.0],
                [600.0, 0.0],
                [400.0, 30.0],
                [400.0, 330.0],
                [375.0, 30.0],
                [375.0, 330.0],
                [1000.0, 330.0],
                [700.0, 100.0],
                [700.0, 600.0],
                [1000.0, 700.0],
                [1400.0, 700.0],
            ],
            &[
                (0, 1),
                (1, 2),
                (2, 3),
                (2, 4),
                (4, 5),
                (5, 3),
                (3, 6),
                (7, 8),
                (9, 10),
            ],
        );
        g.edges[1].points = vec![
            [600.0, 0.0],
            [900.0, 0.0],
            [910.0, 15.0],
            [900.0, 30.0],
            [400.0, 30.0],
        ];
        g.edges[2].oneway = Oneway::Backward;
        g.edges[6].tunnel = true;
        RoadNetwork::new(g)
    }

    fn edge(net: &RoadNetwork, id: u64, from_m: f64, to_m: Option<f64>) -> RouteStep {
        let i = net.edge_index(EdgeId(id)).expect("edge");
        RouteStep::Edge {
            id: EdgeId(id),
            from_m,
            to_m: to_m.unwrap_or_else(|| net.geometry(i).length()),
        }
    }

    fn route(name: &str, steps: Vec<RouteStep>) -> GraphRoute {
        GraphRoute {
            name: name.into(),
            steps,
            is_loop: false,
            off_road: Default::default(),
        }
    }

    fn proj() -> Projection {
        Projection::local(47.0, 9.0)
    }

    /// Up the hairpin, south against the one-way road, through the tunnel.
    fn hairpin_oneway_tunnel(n: &RoadNetwork) -> GraphRoute {
        route(
            "Hairpin, one-way and tunnel",
            vec![
                edge(n, 1000, 0.0, None),
                edge(n, 1001, 0.0, None),
                edge(n, 1002, 0.0, None),
                edge(n, 1006, 0.0, None),
            ],
        )
    }

    /// Every library route's GPX matches back onto the same edges, and
    /// the road-only ones onto the same metres (the same `edges_sha256`):
    /// a hairpin beside the road it came on, a one-way road ridden against
    /// its direction beside a legal detour, a tunnel under a crossing, a
    /// U-turn inside an edge with both ends inside it, an off-road part.
    #[test]
    fn library_routes_round_trip_through_their_gpx() {
        let n = valley();
        let p = proj();
        let field = route(
            "Through the field",
            vec![
                edge(&n, 1006, 0.0, None),
                RouteStep::Track(TrackStep {
                    points: [[1060.0, 400.0], [1100.0, 515.0], [1060.0, 620.0]]
                        .iter()
                        .map(|q| TrackPoint {
                            x: q[0],
                            z: q[1],
                            y: None,
                            surface: None,
                        })
                        .collect(),
                    from_edge: Some((EdgeId(1006), 600.0)),
                    to_edge: Some((EdgeId(1008), 0.0)),
                    trunks: Vec::new(),
                }),
                edge(&n, 1008, 0.0, Some(400.0)),
            ],
        );
        let out_and_back = route(
            "Out and back",
            vec![
                edge(&n, 1000, 100.37, Some(523.81)),
                RouteStep::Turnaround,
                edge(&n, 1000, 523.81, Some(250.55)),
            ],
        );
        let oneway = hairpin_oneway_tunnel(&n);
        for r in [&oneway, &out_and_back] {
            let rt = round_trip(r, &n, &p).unwrap();
            assert!(
                rt.same_sha,
                "{}: {:?}\n{}\n{}",
                r.name,
                rt.first_difference(r),
                r.to_text(None),
                rt.matched.to_text(None)
            );
        }
        let rt = round_trip(&field, &n, &p).unwrap();
        assert!(
            rt.same_edges,
            "{:?}\n{}",
            rt.first_difference(&field),
            rt.summary
        );
        // The one-way road is ridden as the route rides it, and said so.
        let rt = round_trip(&oneway, &n, &p).unwrap();
        assert!(
            rt.summary.contains("against a one-way road: 300 m"),
            "{}",
            rt.summary
        );
    }

    /// The cause of the three library routes that did not match back
    /// (Tenerife, Andorra, 2026-12-16): they ride one-way roads against
    /// their direction, and a matcher that never does broke there ("the
    /// roads of this world do not connect the track").
    #[test]
    fn a_matcher_that_never_rides_against_a_one_way_road_breaks_there() {
        let n = valley();
        let p = proj();
        let r = hairpin_oneway_tunnel(&n);
        let plan = r.resolve(&n).unwrap();
        let gpx = Gpx::parse(&route_gpx(&plan, &n, &p, &r.name)).unwrap();
        let strict = super::super::MatchParams {
            oneway_factor: f64::INFINITY,
            ..Default::default()
        };
        let m = super::super::match_gpx(&n, &gpx, p, &r.name, &strict);
        // Without the one-way road the detour 25 m west is taken, or the
        // track breaks: never the route's edges.
        if let Ok(m) = m {
            let back = GraphRoute::from_plan(&m.plan, &n);
            assert_ne!(edge_sequence(&back), edge_sequence(&r));
        }
    }

    /// The export: a point at most every 10 m, the ends exact.
    #[test]
    fn the_gpx_has_a_point_every_ten_metres() {
        let n = valley();
        let p = proj();
        let r = hairpin_oneway_tunnel(&n);
        let plan = r.resolve(&n).unwrap();
        let text = route_gpx(&plan, &n, &p, &r.name);
        assert!(text.contains("<name>Hairpin, one-way and tunnel</name>"));
        let gpx = Gpx::parse(&text).unwrap();
        let pts: Vec<[f64; 2]> = gpx.points.iter().map(|q| p.project(q.lat, q.lon)).collect();
        assert!(
            pts.windows(2)
                .all(|w| (w[0][0] - w[1][0]).hypot(w[0][1] - w[1][1]) <= 10.0 + 1e-3)
        );
        let (a, b) = (pts[0], *pts.last().unwrap());
        assert!(a[0].hypot(a[1]) < 1e-4, "{a:?}");
        assert!((b[0] - 1000.0).hypot(b[1] - 330.0) < 1e-4, "{b:?}");
    }
}
