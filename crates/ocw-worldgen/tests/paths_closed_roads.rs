//! Paths and closed roads at the layer the rider meets them (spec 2.2.1,
//! decisions 2026-12-17; spec 11.4.3 T4): a small world built from OSM
//! the way the world builder does it, stored in a package and read back,
//! ridden in free ride on the shared simulation the server runs (and the
//! client predicts with).
//!
//! - "take highway=path and bridleway, footpath, as well as hiking paths.
//!   do not signpost them as no bikes allowed … do not include the
//!   sidewalks or driveways": a forest path with `bicycle=no` is in the
//!   graph, a sidewalk, a crossing and steps are not.
//! - The default never leaves the road for the path; steering takes it.
//! - "closed roads should be never chosen by default, only if the user
//!   deliberately goes there in free mode": a junction whose straight on
//!   (and same-named) way is closed for bikes defaults to the open road;
//!   steering takes the closed one; a planned route detours around it.
//!
//! Made-up place and road names; no network or data needed.

use std::sync::Arc;

use ocw_core::RiderProfile;
use ocw_sim::{FreeRideStart, RiderInput, Session, TurnChoice};
use ocw_world::RoadNetwork;
use ocw_world::graph::{BikeAccess, RoadClass, RoadGraph};
use ocw_world::package::WorldPackage;
use ocw_worldgen::build::{Region, build_road_graph};
use ocw_worldgen::osm::OsmData;

/// ```text
///  1 ── Waldstrasse ── 2 ── forest path (bicycle=no, hiking) ── 3
///                       ╲                                        │
///                     Hangweg                                 Ringweg
///                         ╲                                      │
///                          4 ── Querweg ────────────────────── 6
///                           ╲                                ╱
///                     Hangweg (bicycle=no)            Bachweg
///                             ╲                         ╱
///                              5 ──────────────────────
/// ```
/// Plus a sidewalk beside the Waldstrasse, a crossing and steps – none of
/// them rideable.
const OSM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<osm version="0.6" generator="hand-made fixture">
  <node id="1" lat="46.5000" lon="9.4900"/>
  <node id="2" lat="46.5000" lon="9.5000"/>
  <node id="3" lat="46.5000" lon="9.5100"/>
  <node id="4" lat="46.4950" lon="9.5060"/>
  <node id="5" lat="46.4900" lon="9.5120"/>
  <node id="6" lat="46.4950" lon="9.5180"/>
  <node id="8" lat="46.50006" lon="9.4900"/>
  <node id="9" lat="46.50006" lon="9.4995"/>
  <node id="10" lat="46.49994" lon="9.4995"/>
  <node id="11" lat="46.50020" lon="9.4990"/>
  <way id="100">
    <nd ref="1"/><nd ref="2"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Waldstrasse"/>
  </way>
  <way id="101">
    <nd ref="2"/><nd ref="4"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Hangweg"/>
  </way>
  <way id="102">
    <nd ref="2"/><nd ref="3"/>
    <tag k="highway" v="path"/>
    <tag k="bicycle" v="no"/>
    <tag k="sac_scale" v="hiking"/>
    <tag k="surface" v="ground"/>
  </way>
  <way id="103">
    <nd ref="4"/><nd ref="5"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Hangweg"/>
    <tag k="bicycle" v="no"/>
  </way>
  <way id="104">
    <nd ref="4"/><nd ref="6"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Querweg"/>
  </way>
  <way id="105">
    <nd ref="6"/><nd ref="5"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Bachweg"/>
  </way>
  <way id="106">
    <nd ref="3"/><nd ref="6"/>
    <tag k="highway" v="unclassified"/>
    <tag k="name" v="Ringweg"/>
  </way>
  <way id="107">
    <nd ref="8"/><nd ref="9"/>
    <tag k="highway" v="footway"/>
    <tag k="footway" v="sidewalk"/>
  </way>
  <way id="108">
    <nd ref="9"/><nd ref="10"/>
    <tag k="highway" v="footway"/>
    <tag k="footway" v="crossing"/>
  </way>
  <way id="109">
    <nd ref="11"/><nd ref="9"/>
    <tag k="highway" v="steps"/>
  </way>
</osm>
"#;

fn region() -> Region {
    Region::bbox(46.480, 9.480, 46.510, 9.530)
}

/// OSM → graph → package bytes → the graph a client and the server load.
fn world() -> Arc<RoadNetwork> {
    let osm = OsmData::parse_osm_xml(OSM).unwrap();
    let (graph, stats) = build_road_graph(&osm, &region());
    assert_eq!(stats.components, 1, "{stats:?}");
    let pkg = ocw_worldgen::package::build_package(
        "Fictional Paths",
        region().center(),
        &graph,
        |_, _| 300.0,
        1000.0,
        5,
        0,
    );
    let loaded = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
    let g: RoadGraph = loaded.graph.as_deref().cloned().expect("graph");
    assert_eq!(g.edges.len(), graph.edges.len());
    Arc::new(RoadNetwork::new(g))
}

fn edge_of(net: &RoadNetwork, way: i64) -> usize {
    (0..net.graph().edges.len())
        .find(|&i| net.edge(i).osm_way == way)
        .unwrap_or_else(|| panic!("way {way} not in the graph"))
}

#[test]
fn the_graph_has_the_path_without_signs_and_no_sidewalks() {
    let net = world();
    let ways: std::collections::BTreeSet<i64> =
        net.graph().edges.iter().map(|e| e.osm_way).collect();
    assert_eq!(
        ways,
        [100, 101, 102, 103, 104, 105, 106].into(),
        "sidewalk 107, crossing 108 and steps 109 stay out"
    );
    let path = net.edge(edge_of(&net, 102));
    assert_eq!(path.class, RoadClass::Path);
    assert_eq!(path.bike, BikeAccess::Open, "no sign on a path");
    assert_eq!(
        net.edge(edge_of(&net, 103)).bike,
        BikeAccess::NoBicycles,
        "the closed road keeps its flag through the package"
    );
    let osm = OsmData::parse_osm_xml(OSM).unwrap();
    let signs = ocw_worldgen::filter::BikeSignWays::of(&osm);
    assert_eq!(signs.no.iter().copied().collect::<Vec<_>>(), [103]);
    assert!(signs.dismount.is_empty());
}

/// Free ride from the Waldstrasse eastwards with `turns` steering at the
/// junctions (by the exit's OSM way); returns the OSM ways ridden in
/// order.
fn ride(net: &Arc<RoadNetwork>, steer_to: &[i64]) -> Vec<i64> {
    let west = edge_of(net, 100);
    let e = net.edge(west);
    // Node 2 is the end nearer x = 0 + 760 m: ride towards it.
    let to_2 =
        net.graph().vertices[e.to.0 as usize][0] > net.graph().vertices[e.from.0 as usize][0];
    let len = net.geometry(west).length();
    let mut s = Session::free_ride(
        net.clone(),
        FreeRideStart {
            edge: west,
            offset_m: if to_2 { len - 200.0 } else { 200.0 },
            forward: to_2,
        },
    );
    let me = s.add_rider("Ada Rider", RiderProfile::default());
    let mut seq = 1;
    s.apply_input(
        me,
        seq,
        RiderInput {
            power_w: 300.0,
            ..Default::default()
        },
    );
    let mut ridden: Vec<i64> = Vec::new();
    let mut steered = std::collections::BTreeSet::new();
    for _ in 0..(150 * ocw_core::SIM_TICK_HZ) {
        // Steer as a rider does: a choice for the junction ahead.
        if let Some((j, _)) = s.path(me).and_then(|p| p.next_junction())
            && !steered.contains(&j.vertex.0)
            && let Some(x) = j
                .exits
                .iter()
                .find(|x| steer_to.contains(&net.edge(x.edge).osm_way))
        {
            seq += 1;
            let choice = TurnChoice {
                junction: j.vertex,
                edge: x.edge,
                forward: x.forward,
            };
            assert!(s.set_turn(me, seq, j.vertex, Some(choice)));
            steered.insert(j.vertex.0);
        }
        s.step();
        let d = s.rider_state(me).unwrap().distance;
        if let Some((edge, _, _)) = s.path(me).and_then(|p| p.locate(d)) {
            let way = net.edge(edge).osm_way;
            if ridden.last() != Some(&way) {
                ridden.push(way);
            }
        }
        if ridden.len() >= 4 {
            break;
        }
    }
    ridden
}

#[test]
fn free_ride_stays_on_the_road_by_default_and_steering_takes_the_path() {
    let net = world();
    let by_default = ride(&net, &[]);
    assert_eq!(&by_default[..3], [100, 101, 104], "{by_default:?}");
    // Steering into the forest path (bicycle=no: still rideable).
    let path = ride(&net, &[102]);
    assert_eq!(&path[..2], [100, 102], "{path:?}");
}

#[test]
fn free_ride_never_defaults_into_a_closed_road_but_a_rider_may_steer_into_it() {
    let net = world();
    // At node 4 the Hangweg goes on straight ahead, closed for bikes: by
    // default the open Querweg.
    let by_default = ride(&net, &[]);
    assert!(!by_default.contains(&103), "{by_default:?}");
    assert_eq!(by_default[2], 104, "{by_default:?}");
    // Steered: the closed stretch, ridden normally.
    let steered = ride(&net, &[103]);
    assert_eq!(&steered[..3], [100, 101, 103], "{steered:?}");
}

#[test]
fn a_planned_route_detours_around_the_closed_road() {
    use ocw_world::plan::{EdgeCosts, Profile, plan_route};
    let net = world();
    let proj = region().projection();
    // From the Hangweg just above node 4 to the Bachweg just before node 5.
    let a = proj.project(46.4960, 9.5048);
    let b = proj.project(46.4905, 9.5125);
    for profile in [
        Profile::RoadBike,
        Profile::Gravel,
        Profile::Mtb,
        Profile::Quiet,
    ] {
        let r = plan_route(&net, &EdgeCosts::new(&net, profile, None), &[a, b], "t").unwrap();
        let ways: Vec<i64> = r
            .steps
            .iter()
            .filter_map(|s| match s {
                ocw_world::Segment::Edge { edge, .. } => Some(*edge),
                _ => None,
            })
            .map(|e| net.edge(e).osm_way)
            .collect();
        assert!(!ways.contains(&103), "{profile:?}: {ways:?}");
        assert!(ways.contains(&104) && ways.contains(&105), "{ways:?}");
    }
}
