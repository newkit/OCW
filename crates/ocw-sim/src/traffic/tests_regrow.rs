//! Tests of the traffic on a network that grows and drops blocks
//! ([`super::regrow`], spec 4.7.5 *Road traffic on a lean network*).

use std::collections::BTreeMap;

use ocw_world::geo::{UtmFrame, UtmZone};
use ocw_world::graph::{RoadClass, RoadGraph, VertexId};
use ocw_world::grid::GridBlock;
use ocw_world::grid::cut::BlockGraph;
use ocw_world::grid::keyed::cut_graph_keyed;
use ocw_world::grid::part::GraphPart;
use ocw_world::{RoadNetwork, WorldPackage};

use super::demand::{DemandTime, TrafficLevel};
use super::regrow::{BubbleGrid, EdgeCells, Shares, bounds_of, thinned};
use super::rules::{ClassRules, VehicleClass};
use super::tests::{cfg, graph, grid};
use super::*;

fn peak() -> DemandTime {
    DemandTime {
        weekday: 2,
        seconds: 17 * 3600 + 1800,
        month: 6,
        holiday: false,
    }
}

fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Three 8 km blocks in a row: a secondary road, a side street 400 m
/// beside it and a link every kilometre (none on a block line).
fn strip() -> (Vec<GridBlock>, BTreeMap<GridBlock, BlockGraph>) {
    let n = 24u32;
    let mut v = Vec::new();
    for z in [4000.0, 4400.0] {
        for i in 0..n {
            v.push([500.0 + 1000.0 * f64::from(i), z]);
        }
    }
    let mut e = Vec::new();
    for i in 0..n {
        if i + 1 < n {
            e.push((i, i + 1, RoadClass::Secondary));
            e.push((n + i, n + i + 1, RoadClass::Tertiary));
        }
        e.push((i, n + i, RoadClass::Tertiary));
    }
    let frame = UtmFrame {
        zone: UtmZone::new(32, false).unwrap(),
        easting0: 448_000.0,
        northing0: 5_344_000.0,
    };
    let (blocks, _) = cut_graph_keyed(&graph(&v, &e), &frame);
    let names: Vec<GridBlock> = blocks.keys().copied().collect();
    assert_eq!(names.len(), 3, "{names:?}");
    (names, blocks)
}

/// The network on `part`, grown from `old`.
fn net_of(part: &GraphPart, old: Option<&RoadNetwork>) -> RoadNetwork {
    let g = part.graph();
    let numbering = Some(std::sync::Arc::new(part.numbering().clone()));
    match old {
        None => RoadNetwork::new(g).with_wire_numbering(numbering),
        Some(o) => o.regrown(g, &empty()).with_wire_numbering(numbering),
    }
}

fn empty() -> WorldPackage {
    WorldPackage {
        name: "Ada Strip".into(),
        origin: (47.0, 9.0),
        tile_size_m: 1000.0,
        samples: 2,
        tiles: Default::default(),
        graph: None,
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}

fn add(part: &mut GraphPart, blocks: &BTreeMap<GridBlock, BlockGraph>, b: &GridBlock) {
    assert!(part.add(*b, &blocks[b], None).unwrap());
    part.set_identity(0x7AFF);
}

/// A rider rides from the first block into the third while the blocks come
/// 3 km ahead and go 9 km behind: always cars around, none appears or
/// vanishes in sight, every one on a live road, and cars that were on
/// their way when a block came drive into it.
#[test]
fn traffic_goes_on_over_blocks_that_come_and_go() {
    let (names, blocks) = strip();
    let mut part = GraphPart::new();
    add(&mut part, &blocks, &names[0]);
    let mut net = net_of(&part, None);
    let mut sim = TrafficSim::new(&net, Box::new(ClassRules), cfg(3, 20, TrafficLevel::Busy));
    let mut x = 4000.0;
    let mut last: BTreeMap<u32, [f64; 2]> = BTreeMap::new();
    let (mut changes, mut crossed, mut fewest) = (0, 0, usize::MAX);
    let time = peak();
    for tick in 0..25_000u32 {
        x += 30.0 * 0.02;
        let mut touched = false;
        for (i, b) in names.iter().enumerate() {
            let (lo, hi) = (8000.0 * i as f64, 8000.0 * (i + 1) as f64);
            if !part.has(b) && x > lo - 3000.0 && x < hi {
                add(&mut part, &blocks, b);
                touched = true;
            } else if part.has(b) && x > hi + 9000.0 {
                assert!(part.drop_block(b).unwrap());
                touched = true;
            }
        }
        if touched {
            let next = net_of(&part, Some(&net));
            let changed = next.changed_edges(&net);
            assert!(!changed.is_empty());
            assert_eq!(sim.network_changed(&next, &changed), 0, "nobody left");
            net = next;
            changes += 1;
        }
        let me = [x, 4000.0];
        let bubble = Bubble {
            center: me,
            radius: 1500.0,
        };
        sim.step(&net, &[bubble], &[], &time);
        let now: BTreeMap<u32, [f64; 2]> = sim.views(&net).iter().map(|v| (v.id, v.xz)).collect();
        if tick > 0 {
            for (id, p) in &now {
                match last.get(id) {
                    None => assert!(dist(*p, me) > 590.0, "{id} appeared at {p:?}, rider {x}"),
                    Some(o) => {
                        assert!(dist(*o, *p) < 6.0, "{id} jumped {o:?} -> {p:?}");
                        for line in [8000.0, 16000.0] {
                            crossed += usize::from((o[0] < line) != (p[0] < line));
                        }
                    }
                }
            }
            for (id, o) in &last {
                assert!(
                    now.contains_key(id) || dist(*o, me) > 590.0,
                    "{id} vanished at {o:?}, rider {x}"
                );
            }
        }
        for v in &sim.vehicles {
            for st in &v.f.route[v.pos.step..] {
                assert!(!net.edge(st.edge as usize).is_tombstone());
            }
        }
        fewest = fewest.min(now.len());
        last = now;
    }
    assert!(changes >= 3, "two blocks came, one went: {changes}");
    assert!(fewest >= 5, "at one time only {fewest} vehicles");
    assert!(
        crossed > 5,
        "over the block lines: {crossed}, fewest {fewest}"
    );
}

/// Beside a rider at a dead end nothing comes out of nowhere and nothing
/// is swallowed: a car that comes to its end turns round.
#[test]
fn nothing_vanishes_at_a_dead_end_in_sight() {
    let net = RoadNetwork::new(graph(
        &[[0.0, 0.0], [2500.0, 0.0], [0.0, 2500.0], [-2500.0, 0.0]],
        &[
            (0, 1, RoadClass::Secondary),
            (0, 2, RoadClass::Secondary),
            (0, 3, RoadClass::Secondary),
        ],
    ));
    let mut sim = TrafficSim::new(&net, Box::new(ClassRules), cfg(5, 20, TrafficLevel::Busy));
    let me = [2300.0, 0.0];
    let bubble = Bubble {
        center: me,
        radius: 1500.0,
    };
    let time = peak();
    let mut last: BTreeMap<u32, [f64; 2]> = BTreeMap::new();
    for tick in 0..30_000u32 {
        sim.step(&net, &[bubble], &[], &time);
        let now: BTreeMap<u32, [f64; 2]> = sim.views(&net).iter().map(|v| (v.id, v.xz)).collect();
        if tick > 0 {
            for (id, p) in now.iter().filter(|(id, _)| !last.contains_key(id)) {
                assert!(dist(*p, me) > 590.0, "{id} appeared at {p:?}");
            }
            for (id, o) in last.iter().filter(|(id, _)| !now.contains_key(id)) {
                assert!(dist(*o, me) > 590.0, "{id} vanished at {o:?}");
            }
        }
        last = now;
    }
    assert!(!last.is_empty());
}

/// The bounded way is the quickest way where that is short enough, and
/// nothing where it is not.
#[test]
fn short_way_is_the_shortest_route_nearby() {
    let net = RoadNetwork::new(grid(12, 150.0));
    let rules: Vec<_> = (0..net.graph().edges.len())
        .map(|e| rules::class_rule(&net, e))
        .collect();
    let from = (0, true);
    for to in [3u32, 14, 27, 40, 143] {
        let long = routing::shortest_route(&net, &rules, VehicleClass::Bus, from, VertexId(to));
        let short = routing::short_way(&net, &rules, VehicleClass::Bus, from, VertexId(to), 900.0);
        let want = long.map(|r| r[1..].to_vec());
        let m: f64 = want
            .iter()
            .flatten()
            .map(|&(e, _)| net.edge(e).length_m())
            .sum();
        if want.is_some() && m < 600.0 {
            assert_eq!(short, want, "to {to}");
        }
        if m > 900.0 {
            assert_eq!(short, None, "to {to}: {m} m");
        }
    }
}

/// The cells find the roads and the bubbles a scan of all finds, also
/// after a road went and came back.
#[test]
fn cells_find_what_a_scan_finds() {
    let g: RoadGraph = grid(30, 170.0);
    let bounds: Vec<[f64; 4]> = g.edges.iter().map(bounds_of).collect();
    let mut cells = EdgeCells::default();
    for (e, b) in bounds.iter().enumerate() {
        cells.add(e as u32, b);
    }
    cells.remove(100, &bounds[100]);
    cells.add(100, &bounds[100]);
    let bubbles: Vec<Bubble> = (0..12)
        .map(|i| Bubble {
            center: [f64::from(i) * 431.0 - 300.0, f64::from(i * i % 7) * 700.0],
            radius: 400.0 + 50.0 * f64::from(i % 3),
        })
        .collect();
    let scan: Vec<u32> = (0..bounds.len() as u32)
        .filter(|&e| {
            let b = bounds[e as usize];
            bubbles.iter().any(|bb| {
                let dx = bb.center[0].clamp(b[0], b[2]) - bb.center[0];
                let dz = bb.center[1].clamp(b[1], b[3]) - bb.center[1];
                dx * dx + dz * dz <= bb.radius * bb.radius
            })
        })
        .collect();
    assert_eq!(cells.near(&bubbles, &bounds), scan);
    let by = BubbleGrid::new(bubbles.clone(), 150.0);
    for i in 0..2000 {
        let p = [
            f64::from(i % 50) * 117.0 - 900.0,
            f64::from(i / 50) * 131.0 - 900.0,
        ];
        for m in [-75.0, 0.0, 75.0, 150.0] {
            assert_eq!(
                by.inside(p, m),
                routing::inside(&bubbles, p, m),
                "{p:?} {m}"
            );
        }
    }
    // A road wholly inside is: each of its points.
    let mut all = 0;
    for (e, b) in g.edges.iter().zip(&bounds) {
        if by.holds(b) == super::bus::Within::All {
            all += 1;
            assert!(e.points.iter().all(|p| routing::inside(&bubbles, *p, 0.0)));
        }
    }
    assert!(all > 100, "{all}");
    // A bunch of fifty has a few bubbles, and covers what fifty did.
    let bunch: Vec<Bubble> = (0..50)
        .map(|i| Bubble {
            center: [f64::from(i) * 4.0, 0.0],
            radius: 1500.0,
        })
        .collect();
    assert!(thinned(&bunch).len() <= 3, "{}", thinned(&bunch).len());
}

/// Two groups far apart, one of them in a big town: the town may not take
/// the vehicles the other's few roads ask for.
#[test]
fn riders_far_apart_share_the_vehicles() {
    let at = |x: f64| Bubble {
        center: [x, 0.0],
        radius: 1500.0,
    };
    let bubbles = [at(0.0), at(1000.0), at(80_000.0)];
    let mut s = Shares::new(&bubbles);
    assert_eq!(s.groups(), 2);
    let max = 100;
    let mut total = 0;
    while s.room(Some(0), total, max) {
        s.add(Some(0));
        total += 1;
    }
    assert_eq!(total, 50, "half is kept for the other group");
    for _ in 0..20 {
        assert!(s.room(Some(2), total, max));
        s.add(Some(2));
        total += 1;
    }
    let mut more = 0;
    while s.room(Some(1), total, max) {
        s.add(Some(1));
        total += 1;
        more += 1;
    }
    assert_eq!(more, 0, "the rest of its share stays free");
    // One group alone: all of them.
    let one = Shares::new(&bubbles[..2]);
    assert!(one.room(Some(0), max - 1, max));
    assert!(!one.room(Some(0), max, max));
}

/// Buses drive on when a block comes: the lines are joined anew over the
/// next ticks, longer by the new block's roads, the buses keep their ids
/// and go on over the block line.
#[test]
fn buses_stay_on_their_lines_when_a_block_comes() {
    use ocw_world::graph::EdgeId;
    use ocw_world::traffic::{
        BusRoute, BusStop, Country, EdgeRules as WorldEdge, Side, TrafficData,
    };
    let (names, blocks) = strip();
    let mut part = GraphPart::new();
    add(&mut part, &blocks, &names[0]);
    // The main road's roads (the strip makes three a kilometre).
    let road = |i: u32| EdgeId(5000 + 3 * u64::from(i));
    let mut data = TrafficData {
        country: Country::Li,
        ..Default::default()
    };
    for b in blocks.values() {
        for e in &b.graph.edges {
            data.edges
                .insert(e.id, WorldEdge::implied(e.class, Country::Li, false));
        }
    }
    let stops: Vec<u32> = [1, 3, 5, 9, 11, 13].to_vec();
    for &i in &stops {
        data.stops.push(BusStop {
            osm_node: 9000 + i64::from(i),
            pos: [1000.0 * i as f32 + 1000.0, 4000.0],
            name: format!("Ada Square {i}"),
            edge: Some(road(i)),
            along_m: 500.0,
            side: Side::Right,
        });
    }
    for k in 0..4 {
        data.bus_routes.push(BusRoute {
            osm_relation: 700 + k,
            reference: format!("{}", 7 + k),
            name: "Bus: West => East".into(),
            legs: (0..23).map(|i| (road(i), true)).collect(),
            stops: (0..stops.len() as u32).collect(),
        });
    }
    data.sort();
    let mut net = net_of(&part, None).with_traffic(Some(std::sync::Arc::new(data)), Country::Li);
    let mut sim = TrafficSim::new(
        &net,
        super::world::rules_for(&net),
        cfg(3, 100, TrafficLevel::Normal),
    );
    let bubble = Bubble {
        center: [7300.0, 4000.0],
        radius: 1500.0,
    };
    let length = |s: &TrafficSim| s.lines.iter().map(|l| l.length).fold(0.0, f64::max);
    let run = |s: &mut TrafficSim, net: &RoadNetwork, from: u32, n: u32| {
        let mut over = 0;
        for t in from..from + n {
            let time = DemandTime::weekday_at(12.0).plus_seconds(t / 10);
            s.step(net, &[bubble], &[], &time);
            over += s
                .views(net)
                .iter()
                .filter(|v| v.class == VehicleClass::Bus && v.xz[0] > 8050.0)
                .count();
        }
        over
    };
    // Until a bus is on its way in the first block.
    let mut t = 0;
    let on_line = |s: &TrafficSim| -> Vec<u32> {
        s.vehicles
            .iter()
            .filter(|v| v.bus.is_some())
            .map(|v| v.f.id)
            .collect()
    };
    while on_line(&sim).is_empty() {
        assert_eq!(run(&mut sim, &net, t, 50), 0, "no land there yet");
        t += 50;
        assert!(
            t < 36_000,
            "no bus in an hour: {:?}, lines {:?}, spans {:?}, {} vehicles, seen {:?}",
            sim.line_counts,
            sim.lines
                .iter()
                .map(|l| (l.length, l.stops.len(), l.base_min, l.steps.len()))
                .collect::<Vec<_>>(),
            sim.bus_spans,
            sim.vehicles.len(),
            sim.bus_seen,
        );
    }
    let (ids, before) = (on_line(&sim), length(&sim));
    add(&mut part, &blocks, &names[1]);
    let next = net_of(&part, Some(&net));
    let changed = next.changed_edges(&net);
    assert_eq!(sim.network_changed(&next, &changed), 0);
    net = next;
    let mut over = run(&mut sim, &net, t, 10);
    assert!(length(&sim) > before + 4000.0, "the line goes on");
    let now = on_line(&sim);
    assert!(ids.iter().all(|id| now.contains(id)), "{ids:?} {now:?}");
    over += run(&mut sim, &net, t + 10, 3000);
    assert!(over > 0, "a bus drove into the new block");
}
