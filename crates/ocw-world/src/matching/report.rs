//! One call from a GPX file to everything a route planner shows about it
//! (spec 2.7, 4.4 *Matching a track*): [`match_gpx_report`] parses the
//! GPX, matches it onto a road network ([`super::match_gpx`]) and returns
//! a [`RouteMatch`]: the stored route as text, the share of the track that
//! lies on the matched roads (by length), the parts away from the roads as
//! polylines (latitude / longitude and the package's metres), the U-turns
//! and the lengths.
//!
//! Pure and wasm-safe (no Bevy, no threads, no files): the browser's route
//! planner, `ocw-studio` and the server's room control call the same code.

use crate::geo::Projection;
use crate::gpx::Gpx;
use crate::graph_route::GraphRoute;
use crate::network::RoadNetwork;

use super::{MatchError, MatchParams, MatchReport, match_gpx};

/// A part of the GPS track away from the matched roads.
#[derive(Debug, Clone, PartialEq)]
pub struct OffRoadPart {
    /// First and last GPS point (index in the GPX) that are away from the
    /// roads.
    pub first: usize,
    pub last: usize,
    /// The polyline from the last GPS point before the part to the first
    /// one after it (where the track leaves and rejoins the roads; the
    /// part's own points only where it is at the track's start or end).
    pub lat_lon: Vec<(f64, f64)>,
    /// The same points in the package's local metres (x east, z south).
    pub points_m: Vec<[f64; 2]>,
    /// The GPX elevation of each point, where the file has one (m).
    pub ele_m: Vec<Option<f64>>,
    /// Length of the polyline (m).
    pub length_m: f64,
    /// Largest distance of a point to the matched road (m); infinite where
    /// no road was within the matcher's search radius.
    pub max_distance_m: f64,
}

/// What [`match_gpx_report`] found.
#[derive(Debug, Clone)]
pub struct RouteMatch {
    /// The matcher's full report (the [`crate::RoutePlan`] on the network).
    pub report: MatchReport,
    /// The stored route as text (`ocw-graph-route 1`,
    /// [`GraphRoute::to_text`]), with the package line when one was given;
    /// off-road parts of at least [`super::TRACK_MIN_M`] inside the track
    /// are its `track` steps (spec 2.2.1, M7).
    pub text: String,
    /// The share of the GPS track's length on the matched roads (0 – 100):
    /// 100 minus the off-road parts' share.
    pub matched_pct: f64,
    /// The parts away from the roads, in track order.
    pub off_road: Vec<OffRoadPart>,
    /// U-turns in the matched route.
    pub uturns: usize,
    /// Length of the matched route on the roads (m, one lap).
    pub route_length_m: f64,
    /// Length of the GPS track (m).
    pub gps_length_m: f64,
    /// Length of all off-road parts together (m).
    pub off_road_length_m: f64,
}

/// Matches the GPX text `gpx_text` onto `net` (projected with `proj`, the
/// package's projection) with the default [`MatchParams`] and reports it
/// (see the module). `package` (name and graph fingerprint,
/// [`crate::graph::RoadGraph::fingerprint`]) goes into the text's
/// `package` line.
///
/// Errors: a GPX that does not parse ([`MatchError::Gpx`]) and every
/// [`MatchError`] of the matcher.
pub fn match_gpx_report(
    net: &RoadNetwork,
    proj: Projection,
    gpx_text: &str,
    name: &str,
    package: Option<(&str, u64)>,
) -> Result<RouteMatch, MatchError> {
    let gpx = Gpx::parse(gpx_text).map_err(MatchError::Gpx)?;
    match_gpx_report_with(net, proj, &gpx, name, package, &MatchParams::default())
}

/// [`match_gpx_report`] for a parsed GPX and own parameters.
pub fn match_gpx_report_with(
    net: &RoadNetwork,
    proj: Projection,
    gpx: &Gpx,
    name: &str,
    package: Option<(&str, u64)>,
    params: &MatchParams,
) -> Result<RouteMatch, MatchError> {
    let report = match_gpx(net, gpx, proj, name, params)?;
    let n = gpx.points.len();
    let off_road: Vec<OffRoadPart> = report
        .off_road
        .iter()
        .map(|o| {
            let a = o.first.saturating_sub(1);
            let b = (o.last + 1).min(n.saturating_sub(1));
            let pts = &gpx.points[a..=b.max(a)];
            let lat_lon: Vec<(f64, f64)> = pts.iter().map(|p| (p.lat, p.lon)).collect();
            let points_m: Vec<[f64; 2]> = pts.iter().map(|p| proj.project(p.lat, p.lon)).collect();
            let length_m = pts
                .windows(2)
                .map(|w| crate::gpx::haversine_m(w[0].lat, w[0].lon, w[1].lat, w[1].lon))
                .sum();
            OffRoadPart {
                first: o.first,
                last: o.last,
                ele_m: pts.iter().map(|p| p.ele).collect(),
                lat_lon,
                points_m,
                length_m,
                max_distance_m: o.max_distance_m,
            }
        })
        .collect();
    let off_road_length_m: f64 = off_road.iter().map(|o| o.length_m).sum();
    let gps_length_m = report.gps_length_m;
    let matched_pct = if gps_length_m > 0.0 {
        (100.0 * (1.0 - off_road_length_m / gps_length_m)).clamp(0.0, 100.0)
    } else {
        100.0
    };
    let text = GraphRoute::from_plan(&report.plan, net).to_text(package);
    Ok(RouteMatch {
        text,
        matched_pct,
        off_road,
        uturns: report.uturns,
        route_length_m: report.plan.length_m(),
        gps_length_m,
        off_road_length_m,
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpx::GpxPoint;
    use crate::network::tests::graph;

    /// Two roads in a line, 0 – 400 m and 400 – 800 m along x, and a third
    /// from the middle north (z = −300).
    fn net() -> RoadNetwork {
        RoadNetwork::new(graph(
            &[[0.0, 0.0], [400.0, 0.0], [800.0, 0.0], [400.0, -300.0]],
            &[(0, 1), (1, 2), (1, 3)],
        ))
    }

    fn proj() -> Projection {
        Projection::local(47.1, 9.5)
    }

    /// A GPX through local points every 10 m.
    fn gpx_of(line: &[[f64; 2]], ele: bool) -> String {
        let proj = proj();
        let mut pts = Vec::new();
        for w in line.windows(2) {
            let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
            let k = (len / 10.0).ceil() as usize;
            for i in 0..k {
                let t = i as f64 / k as f64;
                let (lat, lon) = proj.unproject([
                    w[0][0] + (w[1][0] - w[0][0]) * t,
                    w[0][1] + (w[1][1] - w[0][1]) * t,
                ]);
                pts.push(GpxPoint {
                    lat,
                    lon,
                    ele: ele.then_some(500.0 + pts.len() as f64 * 0.1),
                });
            }
        }
        let last = *line.last().unwrap();
        let (lat, lon) = proj.unproject(last);
        pts.push(GpxPoint {
            lat,
            lon,
            ele: ele.then_some(510.0),
        });
        Gpx::to_text("test", &pts)
    }

    #[test]
    fn a_track_on_the_roads_is_matched_whole() {
        let n = net();
        let r = match_gpx_report(
            &n,
            proj(),
            &gpx_of(&[[0.0, 0.0], [800.0, 0.0]], false),
            "Ada's line",
            Some(("Test Land", 0x1234)),
        )
        .unwrap();
        assert!(r.off_road.is_empty(), "{}", r.report.summary());
        assert!((r.matched_pct - 100.0).abs() < 1e-9);
        assert_eq!(r.uturns, 0);
        assert!(
            (r.route_length_m - 800.0).abs() < 2.0,
            "{}",
            r.route_length_m
        );
        assert!((r.gps_length_m - 800.0).abs() < 2.0, "{}", r.gps_length_m);
        assert!(r.text.starts_with("ocw-graph-route 1\nname Ada's line\n"));
        assert!(r.text.contains("package Test_Land 0000000000001234"));
        // The text is the route: it parses and resolves to the same plan.
        let (back, _) = GraphRoute::parse(&r.text).unwrap();
        assert_eq!(
            back.resolve(&n).unwrap().steps.len(),
            r.report.plan.steps.len()
        );
    }

    #[test]
    fn off_road_parts_come_as_polylines_with_their_share() {
        let n = net();
        // Along the line, but from 200 to 600 m a bow 120 m south of it.
        let line = [
            [0.0, 0.0],
            [200.0, 0.0],
            [250.0, 120.0],
            [550.0, 120.0],
            [600.0, 0.0],
            [800.0, 0.0],
        ];
        let r = match_gpx_report(&n, proj(), &gpx_of(&line, true), "Bea's bow", None).unwrap();
        assert_eq!(r.off_road.len(), 1, "{}", r.report.summary());
        let o = &r.off_road[0];
        assert_eq!(o.lat_lon.len(), o.points_m.len());
        assert_eq!(o.ele_m.len(), o.points_m.len());
        assert!(o.ele_m.iter().all(Option::is_some));
        // It reaches out to the bow (120 m south).
        assert!(o.points_m.iter().any(|p| p[1] > 110.0), "{:?}", o.points_m);
        // Its ends are where the track left and rejoined the road (within
        // the matcher's off-road distance of it).
        let ends = [o.points_m[0], *o.points_m.last().unwrap()];
        assert!(ends.iter().all(|p| p[1] < 45.0), "{ends:?}");
        // The polyline in metres is the projection of its lat / lon.
        let (lat, lon) = o.lat_lon[3];
        let p = proj().project(lat, lon);
        assert!((p[0] - o.points_m[3][0]).abs() < 1e-6);
        assert!(o.length_m > 300.0 && o.length_m < 560.0, "{}", o.length_m);
        assert!((r.off_road_length_m - o.length_m).abs() < 1e-9);
        let want = 100.0 * (1.0 - o.length_m / r.gps_length_m);
        assert!((r.matched_pct - want).abs() < 1e-9);
        assert!(
            r.matched_pct > 20.0 && r.matched_pct < 80.0,
            "{}",
            r.matched_pct
        );
        assert!(r.text.contains("edge "));
        // The bow is the route's off-road part (spec 2.2.1, M7).
        assert!(r.text.contains("\ntrack from "), "{}", r.text);
        assert_eq!(r.report.plan.tracks.len(), 1);
        assert!(!r.text.contains("package"));
    }

    #[test]
    fn u_turns_are_counted() {
        let n = net();
        // Out along the north road and back.
        let line = [
            [0.0, 0.0],
            [400.0, 0.0],
            [400.0, -250.0],
            [400.0, 0.0],
            [800.0, 0.0],
        ];
        let r = match_gpx_report(&n, proj(), &gpx_of(&line, false), "out-back", None).unwrap();
        assert_eq!(r.uturns, 1, "{}", r.report.summary());
        assert!(r.text.contains("\nturn\n"));
        assert!(
            (r.route_length_m - 1300.0).abs() < 20.0,
            "{}",
            r.route_length_m
        );
    }

    #[test]
    fn errors_are_the_matchers() {
        let n = net();
        assert!(matches!(
            match_gpx_report(&n, proj(), "not xml", "x", None),
            Err(MatchError::Gpx(_))
        ));
        let far = gpx_of(&[[50_000.0, 0.0], [50_800.0, 0.0]], false);
        assert_eq!(
            match_gpx_report(&n, proj(), &far, "x", None).unwrap_err(),
            MatchError::NoRoadNearby
        );
    }
}
