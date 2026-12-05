//! A world built in UTM (spec 4.7.3 KP, 4.7.4 Q1 (a)), in memory: a small
//! made-up road net around Karlsruhe is built by the world builder's
//! pipeline with `--projection utm`, packaged and read back. The package
//! records UTM 32N and its false origin, every road point is where its OSM
//! node is on the globe (to a millimetre), and road lengths in the
//! package's metres match the map (the ellipsoid) to better than 0.1 % –
//! the local rule of the Black Forest set (origin 47.92 N) is 1.9 % long
//! there. No files are written.

use ocw_world::WorldPackage;
use ocw_world::geo::{Projection, ProjectionKind, ellipsoid_distance_m};
use ocw_world::graph::RoadGraph;
use ocw_worldgen::build::{ProjectionChoice, Region, build_road_graph};
use ocw_worldgen::dem::{Dem, HgtTile};
use ocw_worldgen::osm::OsmData;
use ocw_worldgen::profile::add_profiles;

/// Made-up roads (not real map data): an east–west road of about 6.5 km
/// with gentle bends ("Ada-Allee", way 1), a north–south road ("Bea-Weg",
/// way 2) crossing it at node 105, and a diagonal ("Cleo-Steige", way 3).
fn nodes() -> Vec<(i64, f64, f64)> {
    let mut v = Vec::new();
    for i in 0..10 {
        let lon = 8.385 + 0.01 * f64::from(i);
        let lat = 49.0094 + if i % 2 == 0 { 0.0 } else { 0.0012 };
        v.push((100 + i64::from(i), lat, lon));
    }
    // Bea-Weg through node 105 (49.0094, 8.435).
    for (k, lat) in [48.995, 49.002, 49.0175, 49.025].iter().enumerate() {
        v.push((200 + k as i64, *lat, 8.435 + 0.0015 * k as f64));
    }
    // Cleo-Steige from node 109 to the north-west.
    for k in 0..4 {
        v.push((
            300 + k,
            49.0094 + 0.004 * (k + 1) as f64,
            8.475 - 0.006 * (k + 1) as f64,
        ));
    }
    v
}

fn ways() -> Vec<(i64, &'static str, Vec<i64>)> {
    vec![
        (1, "Ada-Allee", (100..110).collect()),
        (2, "Bea-Weg", vec![200, 201, 105, 202, 203]),
        (3, "Cleo-Steige", vec![109, 300, 301, 302, 303]),
    ]
}

fn osm_xml() -> String {
    let mut s = String::from("<osm version=\"0.6\" generator=\"made-up fixture\">\n");
    for (id, lat, lon) in nodes() {
        s.push_str(&format!(
            "  <node id=\"{id}\" lat=\"{lat:.7}\" lon=\"{lon:.7}\"/>\n"
        ));
    }
    for (id, name, nds) in ways() {
        s.push_str(&format!("  <way id=\"{id}\">\n"));
        for n in nds {
            s.push_str(&format!("    <nd ref=\"{n}\"/>\n"));
        }
        s.push_str(&format!(
            "    <tag k=\"highway\" v=\"secondary\"/>\n    <tag k=\"name\" v=\"{name}\"/>\n  </way>\n"
        ));
    }
    s.push_str("</osm>\n");
    s
}

/// A flat DEM tile N49E008 (2 × 2 samples at 115 m).
fn dem() -> Dem {
    let bytes: Vec<u8> = (0..4).flat_map(|_| 115i16.to_be_bytes()).collect();
    Dem::from_hgt(vec![HgtTile::from_bytes(49, 8, &bytes).unwrap()])
}

fn region(kind: ProjectionChoice, origin: (f64, f64)) -> Region {
    Region {
        origin: Some(origin),
        kind,
        ..Region::bbox(48.98, 8.36, 49.04, 8.50)
    }
}

/// The builder's pipeline (OSM → graph → profiles → package), as
/// `world-builder package` runs it: the header origin is the projection's,
/// a UTM package gets its `PROJ` section.
fn build(region: &Region) -> (RoadGraph, WorldPackage) {
    let osm = OsmData::parse_osm_xml(&osm_xml()).unwrap();
    let proj = region.projection();
    let (mut graph, _) = build_road_graph(&osm, region);
    let dem = dem();
    add_profiles(&mut graph, &dem, &proj);
    let mut pkg = ocw_worldgen::package::build_package(
        "UTM test",
        proj.origin(),
        &graph,
        |_, _| 115.0,
        1000.0,
        11,
        0,
    );
    pkg.set_projection(proj);
    (graph, pkg)
}

/// The length of way `id` on the map: the ellipsoid's, node to node.
fn map_length(id: i64) -> f64 {
    let at: std::collections::HashMap<i64, (f64, f64)> = nodes()
        .into_iter()
        .map(|(i, lat, lon)| (i, (lat, lon)))
        .collect();
    let (_, _, nds) = ways().into_iter().find(|w| w.0 == id).unwrap();
    nds.windows(2)
        .map(|w| ellipsoid_distance_m(at[&w[0]], at[&w[1]]))
        .sum()
}

/// The length of way `id` in the package's metres.
fn built_length(g: &RoadGraph, id: i64) -> f64 {
    g.edges
        .iter()
        .filter(|e| e.osm_way == id)
        .map(|e| e.length_m())
        .sum()
}

#[test]
fn a_world_built_in_utm_records_it_and_reads_back() {
    let (_, pkg) = build(&region(ProjectionChoice::Utm(None), (49.01, 8.42)));
    let p = pkg.projection();
    let Projection::Utm(u) = p else {
        panic!("{}", p.describe())
    };
    assert_eq!(u.zone.label(), "32N");
    assert_eq!((u.easting0 % 1000.0, u.northing0 % 1000.0), (0.0, 0.0));
    assert_eq!(pkg.origin, p.origin());
    let bytes = pkg.to_bytes();
    let back = WorldPackage::from_bytes(&bytes).unwrap();
    assert_eq!(back.projection(), p);
    assert_eq!(back.origin, pkg.origin);
    assert!(
        ocw_world::package::section_sizes(&bytes)
            .iter()
            .any(|(t, _)| t == ocw_world::geo::PROJECTION_TAG)
    );
    // The world list reads it without loading the package.
    let s = ocw_world::summary::summarize(std::io::Cursor::new(bytes)).unwrap();
    assert_eq!(s.projection(), p);
    // A zone given (`--projection utm:32N`) is the same here.
    let (_, again) = build(&region(
        ProjectionChoice::parse("utm:32N").unwrap(),
        (49.01, 8.42),
    ));
    assert_eq!(again.projection(), p);
    // The local rule (the default) writes no section, as before KP.
    let (_, local) = build(&region(ProjectionChoice::Local, (49.01, 8.42)));
    assert_eq!(local.projection, None);
    assert_eq!(local.projection().kind(), ProjectionKind::Local);
    assert!(
        !ocw_world::package::section_sizes(&local.to_bytes())
            .iter()
            .any(|(t, _)| t == ocw_world::geo::PROJECTION_TAG)
    );
}

#[test]
fn utm_road_points_are_on_their_nodes_and_lengths_match_the_map() {
    let (graph, pkg) = build(&region(ProjectionChoice::Utm(None), (49.01, 8.42)));
    let p = pkg.projection();
    let nodes = nodes();
    // Every OSM node of the roads is a road point, to a millimetre.
    for (id, lat, lon) in &nodes {
        let q = p.project(*lat, *lon);
        let nearest = graph
            .edges
            .iter()
            .flat_map(|e| e.points.iter())
            .map(|r| (r[0] - q[0]).hypot(r[1] - q[1]))
            .fold(f64::INFINITY, f64::min);
        assert!(nearest < 1e-3, "node {id}: {nearest} m");
        let (la, lo) = p.unproject(q);
        assert!((la - lat).abs() < 1e-9 && (lo - lon).abs() < 1e-9);
    }
    // Lengths against the map: better than 0.1 % (UTM 32N's scale here
    // is 0.9996 – 0.9997).
    for way in [1, 2, 3] {
        let (map, built) = (map_length(way), built_length(&graph, way));
        let err = (built - map) / map;
        assert!(
            err.abs() < 1e-3,
            "way {way}: {built:.1} m vs map {map:.1} m ({err:+.5})"
        );
        assert!(err < 0.0 && err > -5e-4, "way {way}: {err:+.5}");
    }
    // The Black Forest set's local rule (origin 47.92 N 7.96 E): the
    // east–west road is 1.9 % long – what KP removes.
    let (old, _) = build(&region(ProjectionChoice::Local, (47.92, 7.96)));
    let err = (built_length(&old, 1) - map_length(1)) / map_length(1);
    assert!(err > 0.015, "{err:+.5}");
}
