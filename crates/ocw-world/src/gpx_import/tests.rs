//! The shared GPX import core (spec 2.7 *GPX routes for hosted rides*):
//! stripping, limits, the cut at the world's edge, the trim near home,
//! the off-road steps in the route text and the rematch. Made-up tracks
//! only.

use super::*;
use crate::graph::RoadGraph;
use crate::network::tests::graph;

fn proj() -> Projection {
    Projection::local(47.15, 9.52)
}

/// A road along x from 0 to 3000 m: its first 600 m a residential street
/// (`home` true) or all of it a secondary road.
fn net(home: bool) -> RoadNetwork {
    let mut g: RoadGraph = graph(
        &[[0.0, 0.0], [600.0, 0.0], [3000.0, 0.0]],
        &[(0, 1), (1, 2)],
    );
    for (i, e) in g.edges.iter_mut().enumerate() {
        e.class = if home && i == 0 {
            RoadClass::Residential
        } else {
            RoadClass::Secondary
        };
    }
    RoadNetwork::new(g)
}

/// Points every `step` m along the local polyline `line`.
fn points(line: &[[f64; 2]], step: f64) -> Vec<GpxPoint> {
    let p = proj();
    let mut out = Vec::new();
    for w in line.windows(2) {
        let len = (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]);
        let k = (len / step).ceil().max(1.0) as usize;
        for i in 0..k {
            let t = i as f64 / k as f64;
            let (lat, lon) = p.unproject([
                w[0][0] + (w[1][0] - w[0][0]) * t,
                w[0][1] + (w[1][1] - w[0][1]) * t,
            ]);
            out.push(GpxPoint {
                lat,
                lon,
                ele: Some(450.0 + out.len() as f64 * 0.05),
            });
        }
    }
    let (lat, lon) = p.unproject(*line.last().unwrap());
    out.push(GpxPoint {
        lat,
        lon,
        ele: Some(470.0),
    });
    out
}

fn gpx(line: &[[f64; 2]]) -> String {
    Gpx::to_text("Ada's evening loop", &points(line, 10.0))
}

fn everywhere(_: f64, _: f64) -> bool {
    true
}

fn view<'a>(net: &'a RoadNetwork, inside: &'a dyn Fn(f64, f64) -> bool) -> WorldView<'a> {
    WorldView {
        net,
        projection: proj(),
        package: Some(("Made-up Valley", net.fingerprint())),
        inside,
        places: &[],
        residential_area: None,
    }
}

#[test]
fn the_kept_gpx_is_stripped_to_the_track() {
    let text = r#"<?xml version="1.0"?>
<gpx version="1.1" creator="Some watch" xmlns:gpxtpx="http://www.garmin.com/xmlschemas/TrackPointExtension/v1">
  <metadata><name>Bea's file</name><time>2026-12-01T07:00:00Z</time><author><name>Bea Climber</name></author></metadata>
  <wpt lat="47.2" lon="9.5"><name>Bea's home</name></wpt>
  <trk><name>Morning ride</name><trkseg>
    <trkpt lat="47.15" lon="9.52"><ele>450</ele><time>2026-12-01T07:00:00Z</time>
      <extensions><gpxtpx:TrackPointExtension><gpxtpx:hr>131</gpxtpx:hr><gpxtpx:cad>88</gpxtpx:cad></gpxtpx:TrackPointExtension></extensions></trkpt>
    <trkpt lat="47.151" lon="9.521"><ele>452</ele><time>2026-12-01T07:00:30Z</time>
      <extensions><gpxtpx:TrackPointExtension><gpxtpx:hr>135</gpxtpx:hr></gpxtpx:TrackPointExtension></extensions></trkpt>
  </trkseg></trk>
</gpx>"#;
    let p = prepare(text, &ImportOptions::default()).unwrap();
    for gone in [
        "time",
        "hr>",
        "cad",
        "extensions",
        "wpt",
        "Bea",
        "metadata",
        "Some watch",
    ] {
        assert!(!p.kept_gpx.contains(gone), "{gone} kept: {}", p.kept_gpx);
    }
    assert!(p.kept_gpx.contains("<name>Morning ride</name>"));
    assert!(
        p.kept_gpx.contains("<ele>452.0</ele>"),
        "the geometry stays"
    );
    assert_eq!(Gpx::parse(&p.kept_gpx).unwrap().points.len(), 2);
    // The user's own name for it.
    let named = ImportOptions {
        name: Some("Ada's crossing".into()),
        ..ImportOptions::default()
    };
    let p = prepare(text, &named).unwrap();
    assert_eq!(p.name, "Ada's crossing");
    assert!(
        p.kept_gpx.contains("<name>Ada's crossing</name>"),
        "{}",
        p.kept_gpx
    );
}

#[test]
fn the_limits_refuse_long_tracks_and_thin_dense_ones() {
    // 310 km: refused, naming the limit.
    let long = Gpx::to_text("Far", &points(&[[0.0, 0.0], [310_000.0, 0.0]], 1000.0));
    let e = prepare(&long, &ImportOptions::default()).unwrap_err();
    assert!(e.contains("310 km") && e.contains("at most 300 km"), "{e}");
    // 60 000 points along gentle curves: thinned under the limit, the shape kept.
    let dense: Vec<GpxPoint> = (0..60_000)
        .map(|i| {
            let x = f64::from(i) * 2.0;
            let (lat, lon) = proj().unproject([x, 300.0 * (x / 4000.0).sin()]);
            GpxPoint {
                lat,
                lon,
                ele: None,
            }
        })
        .collect();
    let p = prepare(&Gpx::to_text("Dense", &dense), &ImportOptions::default()).unwrap();
    let t = p.thinned.expect("thinned");
    assert_eq!(t.from, 60_000);
    assert!(t.to <= MAX_POINTS && t.to == p.gpx.points.len(), "{t:?}");
    assert!(t.tolerance_m <= THIN_MAX_TOLERANCE_M);
    let near =
        |a: &GpxPoint, b: &GpxPoint| (a.lat - b.lat).abs() < 1e-6 && (a.lon - b.lon).abs() < 1e-6;
    assert!(near(&p.gpx.points[0], &dense[0]), "the ends kept");
    assert!(near(p.gpx.points.last().unwrap(), dense.last().unwrap()));
    // The kept GPX is every point (G6: matched again from all of them).
    assert_eq!(Gpx::parse(&p.kept_gpx).unwrap().points.len(), 60_000);
    // 52 000 points zig-zagging 5.5 m (287 km): thinning within 5 m would
    // lose the shape.
    let zig: Vec<GpxPoint> = (0..52_000)
        .map(|i| {
            let (lat, lon) =
                proj().unproject([f64::from(i) * 0.5, if i % 2 == 0 { 0.0 } else { 5.5 }]);
            GpxPoint {
                lat,
                lon,
                ele: None,
            }
        })
        .collect();
    let e = prepare(&Gpx::to_text("Zig", &zig), &ImportOptions::default()).unwrap_err();
    assert!(
        e.contains("52000 points") && e.contains("more than 50000"),
        "{e}"
    );
}

#[test]
fn a_track_leaving_the_built_world_is_cut_where_it_leaves() {
    let n = net(false);
    // The built world ends at x = 2000 m; the track rides to 3000.
    let p = proj();
    let inside = move |lat: f64, lon: f64| p.project(lat, lon)[0] < 2000.0;
    let prep = prepare(
        &gpx(&[[0.0, 0.0], [3000.0, 0.0]]),
        &ImportOptions::default(),
    )
    .unwrap();
    let imp = import_on_network(&prep, &view(&n, &inside), &ImportOptions::default()).unwrap();
    let cut = imp.cut.clone().expect("cut");
    assert_eq!(cut.start_cut_m, 0.0);
    assert!((cut.leaves_at_m - 1990.0).abs() < 15.0, "{cut:?}");
    assert!((cut.end_cut_m - 1010.0).abs() < 15.0, "{cut:?}");
    assert!((imp.length_m() - 1990.0).abs() < 25.0, "{}", imp.length_m());
    let s = imp.summary();
    assert!(
        s.contains("leaves the built world after 2.0 km near 47.")
            && s.contains("the last 1.0 km are not built yet"),
        "{s}"
    );
    // With a place there, the report names it.
    let place = crate::places::Place {
        kind: crate::places::PlaceKind::Village,
        rank: 3,
        pos: [1900.0, -200.0],
        name: "Madeupdorf".into(),
        names: Vec::new(),
        population: None,
        capital: None,
        area: false,
        element: crate::places::OsmElement::Node,
        osm_id: 1,
    };
    let places = [place];
    let mut v = view(&n, &inside);
    v.places = &places;
    let imp = import_on_network(&prep, &v, &ImportOptions::default()).unwrap();
    assert!(
        imp.summary().contains("near Madeupdorf;"),
        "{}",
        imp.summary()
    );
    // Entirely outside: refused.
    let nowhere = |_: f64, _: f64| false;
    let e = import_on_network(&prep, &view(&n, &nowhere), &ImportOptions::default()).unwrap_err();
    assert!(e.contains("entirely outside"), "{e}");
}

#[test]
fn an_end_on_a_residential_street_is_trimmed_and_others_are_not() {
    let prep = prepare(
        &gpx(&[[0.0, 0.0], [3000.0, 0.0]]),
        &ImportOptions::default(),
    )
    .unwrap();
    // The start on a residential street: 500 m off it.
    let n = net(true);
    let imp = import_on_network(&prep, &view(&n, &everywhere), &ImportOptions::default()).unwrap();
    assert_eq!(imp.trimmed.start_m, HOME_TRIM_M);
    assert_eq!(imp.trimmed.end_m, 0.0);
    assert!((imp.length_m() - 2500.0).abs() < 25.0, "{}", imp.length_m());
    assert!(
        imp.summary()
            .contains("trimmed near home: the start by 500 m"),
        "{}",
        imp.summary()
    );
    // The route starts 500 m along the road.
    let start = imp.matched.report.plan.start_point(&n);
    assert!((start[0] - 500.0).abs() < 15.0, "{start:?}");
    // The option off: nothing trimmed.
    let off = ImportOptions {
        trim_near_home: false,
        ..ImportOptions::default()
    };
    let imp = import_on_network(&prep, &view(&n, &everywhere), &off).unwrap();
    assert!(!imp.trimmed.any());
    assert!((imp.length_m() - 3000.0).abs() < 25.0);
    // No residential street at either end: nothing trimmed.
    let n = net(false);
    let imp = import_on_network(&prep, &view(&n, &everywhere), &ImportOptions::default()).unwrap();
    assert!(!imp.trimmed.any(), "{:?}", imp.trimmed);
    assert!(!imp.summary().contains("trimmed"));
    // A residential area the caller knows (land use) at the end.
    let area = |at: [f64; 2]| at[0] > 2900.0;
    let mut v = view(&n, &everywhere);
    v.residential_area = Some(&area);
    let imp = import_on_network(&prep, &v, &ImportOptions::default()).unwrap();
    assert_eq!((imp.trimmed.start_m, imp.trimmed.end_m), (0.0, HOME_TRIM_M));
}

#[test]
fn off_road_parts_stay_track_steps_of_the_route_text() {
    let n = net(false);
    // A bow 150 m south of the road between 1000 and 2000 m.
    let line = [
        [0.0, 0.0],
        [1000.0, 0.0],
        [1050.0, 150.0],
        [1950.0, 150.0],
        [2000.0, 0.0],
        [3000.0, 0.0],
    ];
    let prep = prepare(&gpx(&line), &ImportOptions::default()).unwrap();
    let imp = import_on_network(&prep, &view(&n, &everywhere), &ImportOptions::default()).unwrap();
    assert!(
        imp.route_text.contains("\ntrack from "),
        "{}",
        imp.route_text
    );
    assert!(imp.route_text.contains("\npoint "), "{}", imp.route_text);
    assert!(
        imp.matched.matched_pct < 80.0,
        "{}",
        imp.matched.matched_pct
    );
    let (r, _) = GraphRoute::parse(&imp.route_text).unwrap();
    assert!(r.has_tracks());
    assert!(r.resolve(&n).is_ok());
    // The preview polyline covers the route.
    assert!(imp.preview.len() > 100, "{}", imp.preview.len());
    // Its off-road points are marked (the preview map draws them in
    // another colour): the bow's, and only those.
    assert_eq!(imp.preview_offroad.len(), imp.preview.len());
    let off: Vec<[f64; 2]> = imp
        .preview
        .iter()
        .zip(&imp.preview_offroad)
        .filter(|(_, o)| **o)
        .map(|(&(lat, lon), _)| proj().project(lat, lon))
        .collect();
    assert!(off.len() > 10, "{}", off.len());
    assert!(
        off.iter().all(|p| p[0] > 950.0 && p[0] < 2050.0),
        "off-road points outside the bow: {off:?}"
    );
    assert!(imp.preview_offroad.first() == Some(&false));
    assert!(imp.preview_offroad.last() == Some(&false));
    assert_eq!(imp.off_road_parts(), 1);
    assert!(imp.off_road_m() > 500.0, "{}", imp.off_road_m());
}

#[test]
fn a_renamed_import_renames_its_route_text_and_a_shared_copy_drops_the_kept_gpx() {
    let n = net(false);
    let line = [[0.0, 0.0], [3000.0, 0.0]];
    let prep = prepare(&gpx(&line), &ImportOptions::default()).unwrap();
    let mut imp =
        import_on_network(&prep, &view(&n, &everywhere), &ImportOptions::default()).unwrap();
    imp.rename("  Bea's dawn loop ");
    assert_eq!(imp.name, "Bea's dawn loop");
    let (r, _) = GraphRoute::parse(&imp.route_text).unwrap();
    assert_eq!(r.name, "Bea's dawn loop");
    assert_eq!(imp.route_text.matches("\nname ").count(), 1);
    // A blank name changes nothing.
    imp.rename(" ");
    assert_eq!(imp.name, "Bea's dawn loop");
    // A text without a name line gets one after its first line.
    assert_eq!(
        rename_route_text("ocw-graph-route 1\nedge 1 0.00 5.00\n", "Ada"),
        "ocw-graph-route 1\nname Ada\nedge 1 0.00 5.00\n"
    );
    // The shared copy (G1, G5): the world line stays, the kept GPX's goes.
    let origin = RouteOrigin {
        gpx_file: "Bea's dawn loop.source.gpx".into(),
        world: "grid/32n/made-up".into(),
        version: "2026.12.15".into(),
        fingerprint: 0xabc,
        trim_near_home: true,
        gap: GapChoice::RideOn,
    };
    let file = origin.put_into(&imp.route_text);
    let shared = shared_route_text(&file);
    assert!(!shared.contains("# gpx-source"), "{shared}");
    assert_eq!(
        origin_world(&shared),
        Some(("grid/32n/made-up".into(), "2026.12.15".into(), 0xabc))
    );
    // A copy without the GPX line has no origin to match it again from.
    assert_eq!(RouteOrigin::read(&shared), None);
    let (back, _) = GraphRoute::parse(&shared).unwrap();
    assert_eq!(back.name, "Bea's dawn loop");
}

#[test]
fn a_route_is_matched_again_when_its_world_has_a_new_version() {
    let n = net(false);
    let prep = prepare(
        &gpx(&[[0.0, 0.0], [3000.0, 0.0]]),
        &ImportOptions::default(),
    )
    .unwrap();
    let imp = import_on_network(&prep, &view(&n, &everywhere), &ImportOptions::default()).unwrap();
    let origin = RouteOrigin {
        gpx_file: "Ada_s_evening_loop.source.gpx".into(),
        world: "grid/32n/made-up-valley".into(),
        version: "2026.12.14".into(),
        fingerprint: n.fingerprint(),
        trim_near_home: true,
        gap: GapChoice::RideOn,
    };
    let text = origin.put_into(&imp.route_text);
    assert!(
        text.starts_with("ocw-graph-route 1\n# gpx-source "),
        "{text}"
    );
    assert_eq!(RouteOrigin::read(&text), Some(origin.clone()));
    // Every app still reads the route.
    let (r, pkg) = GraphRoute::parse(&text).unwrap();
    assert_eq!(pkg.unwrap().1, n.fingerprint());
    assert!(r.resolve(&n).is_ok());
    assert!(!origin.needs_rematch(Some("2026.12.14"), n.fingerprint()));
    assert!(!origin.needs_rematch(None, n.fingerprint()));
    // The new version: the road was rebuilt (new edge ids, split in three).
    let mut g = graph(
        &[[0.0, 0.0], [1500.0, 2.0], [2200.0, 0.0], [3000.0, 0.0]],
        &[(0, 1), (1, 2), (2, 3)],
    );
    for e in &mut g.edges {
        e.id = crate::graph::EdgeId(e.id.0 + 500);
        e.class = RoadClass::Secondary;
    }
    let n2 = RoadNetwork::new(g);
    assert!(origin.needs_rematch(Some("2026.12.20"), n2.fingerprint()));
    assert!(
        origin.needs_rematch(Some("2026.12.20"), n.fingerprint()),
        "a new version"
    );
    assert!(
        r.resolve(&n2).is_err(),
        "the old route does not fit the new roads"
    );
    let (new_text, again) = rematch(
        &prep.kept_gpx,
        &origin,
        OffRoadRule::default(),
        &view(&n2, &everywhere),
        "2026.12.20",
    )
    .unwrap();
    let o2 = RouteOrigin::read(&new_text).unwrap();
    assert_eq!(o2.version, "2026.12.20");
    assert_eq!(o2.fingerprint, n2.fingerprint());
    assert_eq!(o2.gpx_file, origin.gpx_file);
    let (r2, _) = GraphRoute::parse(&new_text).unwrap();
    assert!((r2.resolve(&n2).unwrap().length_m() - 3000.0).abs() < 25.0);
    assert!((again.length_m() - 3000.0).abs() < 25.0);
    // Writing the origin again replaces the old lines.
    assert_eq!(new_text.matches("# gpx-source").count(), 1);
}

/// Spec 4.7.5 W3 (a), E5: a track that leaves the built world and comes
/// back rides on after the gap where the built roads join its sides (the
/// road under the gap is built, the track's points there are not).
#[test]
fn a_track_with_a_gap_rides_on_where_the_built_roads_join_its_sides() {
    let n = net(false);
    let p = proj();
    // Not built: x 1200 – 1800 m.
    let inside = move |lat: f64, lon: f64| {
        let x = p.project(lat, lon)[0];
        !(1200.0..1800.0).contains(&x)
    };
    let opts = ImportOptions {
        trim_near_home: false,
        ..ImportOptions::default()
    };
    let prep = prepare(&gpx(&[[0.0, 0.0], [3000.0, 0.0]]), &opts).unwrap();
    let (runs, cut) = coverage_cut(&prep.gpx.points, &inside).unwrap();
    assert_eq!(runs.len(), 2);
    assert_eq!(cut.gaps.len(), 1);
    let g = &cut.gaps[0];
    assert!((g.length_m() - 610.0).abs() < 25.0, "{g:?}");
    assert!(g.points.len() >= 60, "the gap's points for the map");
    let imp = import_on_network(&prep, &view(&n, &inside), &opts).unwrap();
    let cut = imp.cut.clone().expect("a gap");
    assert!(cut.gaps[0].bridged, "{cut:?}");
    assert_eq!(cut.end_cut_m, 0.0);
    // The whole road is ridden.
    assert!((imp.length_m() - 3000.0).abs() < 30.0, "{}", imp.length_m());
    let s = imp.summary();
    assert!(
        s.contains("leaves the built world after 1.2 km")
            && s.contains("comes back after 1.8 km")
            && s.contains("ridden on the built roads"),
        "{s}"
    );
    assert_eq!(cut.outside().len(), 1, "the gap on the map");
    // A short stretch outside (under 100 m) is no gap.
    let corner = move |lat: f64, lon: f64| {
        let x = p.project(lat, lon)[0];
        !(1200.0..1250.0).contains(&x)
    };
    let (runs, cut) = coverage_cut(&prep.gpx.points, &corner).unwrap();
    assert_eq!((runs.len(), cut.gaps.len()), (1, 0));
    assert!(!cut.cut());
}

/// Spec 4.7.5 W3 (a): where no built road joins the two sides of a gap,
/// the route ends where the track leaves and the rest is cut.
#[test]
fn a_gap_no_built_road_joins_ends_the_route() {
    let mut g: RoadGraph = graph(
        &[[0.0, 0.0], [1200.0, 0.0], [1800.0, 0.0], [3000.0, 0.0]],
        &[(0, 1), (2, 3)],
    );
    for e in &mut g.edges {
        e.class = RoadClass::Secondary;
    }
    let n = RoadNetwork::new(g);
    let p = proj();
    let inside = move |lat: f64, lon: f64| {
        let x = p.project(lat, lon)[0];
        !(1200.0..1800.0).contains(&x)
    };
    let opts = ImportOptions {
        trim_near_home: false,
        ..ImportOptions::default()
    };
    let prep = prepare(&gpx(&[[0.0, 0.0], [3000.0, 0.0]]), &opts).unwrap();
    let imp = import_on_network(&prep, &view(&n, &inside), &opts).unwrap();
    let cut = imp.cut.clone().expect("a gap");
    assert!(!cut.gaps[0].bridged, "{cut:?}");
    assert!(imp.length_m() < 1250.0, "{}", imp.length_m());
    assert!((cut.end_cut_m - 1810.0).abs() < 30.0, "{cut:?}");
    let s = imp.summary();
    assert!(
        s.contains("no built road joins the two: the route ends there"),
        "{s}"
    );
    // The map shows the rest of the track as not ridden.
    let out = cut.outside();
    assert_eq!(out.len(), 1);
    assert!(out[0].len() > 150, "{}", out[0].len());
}

/// Spec 4.7.5 E5: around a region's roads its land is built without
/// roads (2 km of margin tiles); a track leaving through it is cut where
/// the roads end, not where the tiles end – before, the 2 km without a
/// road broke the match.
#[test]
fn the_built_world_ends_where_its_roads_end_on_the_margin() {
    let n = net(false);
    let p = proj();
    // Tiles up to x = 5000 m, the road to 3000 m; the track to 6000 m.
    let inside = move |lat: f64, lon: f64| p.project(lat, lon)[0] < 5000.0;
    let opts = ImportOptions {
        trim_near_home: false,
        ..ImportOptions::default()
    };
    let prep = prepare(&gpx(&[[0.0, 0.0], [6000.0, 0.0]]), &opts).unwrap();
    let (runs, _) = coverage_cut(&prep.gpx.points, &inside).unwrap();
    assert!(runs[0].end > 490, "the tiles reach 5 km: {runs:?}");
    let imp = import_on_network(&prep, &view(&n, &inside), &opts).unwrap();
    let cut = imp.cut.clone().expect("cut");
    assert!((cut.leaves_at_m - 3040.0).abs() < 30.0, "{cut:?}");
    // The road and the last metres off it, to the last point near it.
    assert!((imp.length_m() - 3040.0).abs() < 30.0, "{}", imp.length_m());
}

/// Spec 4.7.5 E5: a track that starts and ends outside the built world
/// and has no gap is reported in one line (the menu page's room).
#[test]
fn a_track_built_only_in_its_middle_is_reported_in_one_line() {
    let cut = CoverageCut {
        start_cut_m: 12_400.0,
        end_cut_m: 58_900.0,
        enters_at_m: 12_400.0,
        leaves_at_m: 241_000.0,
        enters_near: "Madeupberg".into(),
        leaves_near: "Fictown".into(),
        ..Default::default()
    };
    assert_eq!(
        cut.lines(),
        vec![
            "built from 12 km near Madeupberg to 241 km near Fictown; the first 12 km and the last 59 km are not built yet"
                .to_string()
        ]
    );
}

/// Spec 4.7.5 Q5 (c): the host is asked what a track that leaves the
/// built world and comes back rides – ride on over the built roads, end
/// the route at the gap, or one of its parts only; the report says what
/// was chosen, the route file keeps the answer for a rematch.
#[test]
fn the_hosts_answer_for_a_gap_decides_what_is_ridden() {
    let n = net(false);
    let p = proj();
    let inside = move |lat: f64, lon: f64| {
        let x = p.project(lat, lon)[0];
        !(1200.0..1800.0).contains(&x)
    };
    let prep = prepare(
        &gpx(&[[0.0, 0.0], [3000.0, 0.0]]),
        &ImportOptions::default(),
    )
    .unwrap();
    let with = |gap: GapChoice| {
        let opts = ImportOptions {
            trim_near_home: false,
            gap,
            ..ImportOptions::default()
        };
        import_on_network(&prep, &view(&n, &inside), &opts).unwrap()
    };
    let ends = |imp: &GpxImport| {
        let x = |q: (f64, f64)| p.project(q.0, q.1)[0];
        (
            x(*imp.preview.first().unwrap()),
            x(*imp.preview.last().unwrap()),
        )
    };
    // (a) Ride on: the whole road; the two parts are offered.
    let on = with(GapChoice::RideOn);
    let cut = on.cut.clone().unwrap();
    assert_eq!(cut.parts.len(), 2);
    assert_eq!(cut.parts[0].span(), "0 – 1.2 km");
    assert_eq!(cut.parts[1].span(), "1.8 – 3.0 km");
    assert!((on.length_m() - 3000.0).abs() < 30.0, "{}", on.length_m());
    // (b) End at the gap: up to where the track leaves.
    let end = with(GapChoice::EndAtGap);
    let (a, b) = ends(&end);
    assert!(a < 20.0 && (1150.0..1220.0).contains(&b), "{a} – {b}");
    let cut = end.cut.clone().unwrap();
    assert_eq!(cut.choice, GapChoice::EndAtGap);
    assert!(!cut.gaps[0].bridged);
    let s = end.summary();
    assert!(
        s.contains("as chosen, the route ends there and the last 1.8 km are cut"),
        "{s}"
    );
    assert_eq!(cut.outside().len(), 1, "the rest dashed");
    // (c) One part: the second, from where the track comes back.
    let second = with(GapChoice::Part(1));
    let (a, b) = ends(&second);
    assert!((1780.0..1850.0).contains(&a) && b > 2970.0, "{a} – {b}");
    assert!(
        (second.length_m() - 1200.0).abs() < 40.0,
        "{}",
        second.length_m()
    );
    let cut = second.cut.clone().unwrap();
    assert!(cut.gaps.is_empty());
    let s = second.summary();
    assert!(
        s.contains("part 2 of 2 in the built world chosen: from 1.8 km near")
            && s.contains("the first 1.8 km are not ridden"),
        "{s}"
    );
    assert_eq!(cut.outside().len(), 1, "the first part and the gap dashed");
    // The first part; a number past the last rides the last.
    let (_, b) = ends(&with(GapChoice::Part(0)));
    assert!((1150.0..1220.0).contains(&b), "{b}");
    let (a, _) = ends(&with(GapChoice::Part(7)));
    assert!(a > 1780.0, "{a}");
    // Without a gap the answer changes nothing.
    let whole = import_on_network(
        &prep,
        &view(&n, &everywhere),
        &ImportOptions {
            trim_near_home: false,
            gap: GapChoice::EndAtGap,
            ..ImportOptions::default()
        },
    )
    .unwrap();
    assert!(whole.cut.is_none());
    assert!((whole.length_m() - 3000.0).abs() < 30.0);
    // The answer in the route file and back (a rematch keeps it).
    let origin = RouteOrigin {
        gpx_file: "Ada_s_evening_loop.source.gpx".into(),
        world: "grid/32n/made-up-valley".into(),
        version: "2026.12.14".into(),
        fingerprint: n.fingerprint(),
        trim_near_home: false,
        gap: GapChoice::Part(1),
    };
    let text = origin.put_into(&second.route_text);
    assert!(text.contains("\n# gpx-gap part 2\n"), "{text}");
    assert_eq!(RouteOrigin::read(&text), Some(origin.clone()));
    assert_eq!(gap_of(&shared_route_text(&text)), GapChoice::Part(1));
    let (again, imp) = rematch(
        &prep.kept_gpx,
        &origin,
        OffRoadRule::default(),
        &view(&n, &inside),
        "2026.12.20",
    )
    .unwrap();
    assert_eq!(imp.gap, GapChoice::Part(1));
    assert!((imp.length_m() - 1200.0).abs() < 40.0);
    assert!(again.contains("\n# gpx-gap part 2\n"));
    // Ride on is the default and is not written.
    let plain = RouteOrigin {
        gap: GapChoice::RideOn,
        ..origin
    };
    assert!(!plain.put_into(&on.route_text).contains("gpx-gap"));
}

/// The answers' words, steps and labels (the row and the console lines).
#[test]
fn gap_choices_step_through_ride_on_end_and_the_parts() {
    assert!(GapChoice::all(1).is_empty(), "no gap, no question");
    assert_eq!(
        GapChoice::all(2),
        [
            GapChoice::RideOn,
            GapChoice::EndAtGap,
            GapChoice::Part(0),
            GapChoice::Part(1)
        ]
    );
    for c in GapChoice::all(3) {
        assert_eq!(GapChoice::parse(&c.word()), Some(c));
    }
    assert_eq!(GapChoice::parse("part0"), None);
    assert_eq!(GapChoice::parse("3"), Some(GapChoice::Part(2)));
    assert_eq!(GapChoice::RideOn.step(2, true), GapChoice::EndAtGap);
    assert_eq!(GapChoice::RideOn.step(2, false), GapChoice::Part(1));
    assert_eq!(GapChoice::Part(1).step(2, true), GapChoice::RideOn);
    assert_eq!(GapChoice::Part(1).label(3), "part 2 of 3");
    assert_eq!(GapChoice::EndAtGap.label(3), "end at the gap");
}
