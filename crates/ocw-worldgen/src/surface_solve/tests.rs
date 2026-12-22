use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
use ocw_world::junction::fixtures;

use super::*;

fn grades(e: &Edge) -> Vec<f64> {
    let len = e.length_m();
    let n = e.profile.len();
    (0..n - 1)
        .map(|i| {
            let a = i as f64 * PROFILE_STEP_M;
            let b = if i + 2 == n {
                len
            } else {
                (i + 1) as f64 * PROFILE_STEP_M
            };
            (e.profile[i + 1] - e.profile[i]) / (b - a)
        })
        .collect()
}

/// The profile of `e` read outward from vertex `v`.
fn outward(g: &RoadGraph, e: usize, v: u32) -> Vec<f64> {
    let edge = &g.edges[e];
    if edge.from.0 == v {
        edge.profile.clone()
    } else {
        edge.profile.iter().rev().copied().collect()
    }
}

fn solve_default(g: &mut RoadGraph) -> Stats {
    let plan = crate::surface_plan::of_graph(g);
    surface_solve(
        g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
    )
}

#[test]
fn one_height_per_vertex_by_construction() {
    // Break the vertex heights first: every road ends somewhere else.
    let mut g = fixtures::t_junction(RoadClass::Secondary, 0.04, 0.10);
    for (k, e) in g.edges.iter_mut().enumerate() {
        e.profile[0] += 0.3 * k as f64;
        let n = e.profile.len();
        e.profile[n - 1] -= 0.2 * k as f64;
    }
    let st = solve_default(&mut g);
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let m = crate::findings::vertex_heights(&g, None);
    assert!(m.is_empty(), "{m:?}");
}

#[test]
fn t_junction_side_road_leaves_the_main_road_smoothly() {
    // A secondary road climbing 6 %, a residential side road climbing 15 %
    // straight from the vertex (the J1 slab).
    let mut g = fixtures::t_junction(RoadClass::Secondary, 0.06, 0.15);
    let before = g.clone();
    let st = solve_default(&mut g);
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    assert!(st.violated.is_empty(), "{}", st.summary());
    // The main road keeps its own profile within the cap (Q2 (b)).
    for e in 0..2 {
        for (a, b) in g.edges[e].profile.iter().zip(&before.edges[e].profile) {
            assert!((a - b).abs() <= MAIN_CAP_M + 0.002, "main moved {a} vs {b}");
        }
    }
    // Through the junction the main road's grade changes within its limit
    // (0.5 % per metre on a secondary road: 2.5 points over 5 m).
    let main_in = outward(&g, 0, 0);
    let main_out = outward(&g, 1, 0);
    let gin = (main_in[0] - main_in[1]) / 5.0;
    let gout = (main_out[1] - main_out[0]) / 5.0;
    assert!((gout - gin).abs() <= 0.025 + 1e-3, "{gin} → {gout}");
    // The side road: flat across the main road (its surface is flat
    // across), then into its grade at 1 % per metre (5 points per 5 m).
    let side = outward(&g, 2, 0);
    let gs: Vec<f64> = side.windows(2).map(|w| (w[1] - w[0]) / 5.0).collect();
    assert!(
        gs[0].abs() < 0.002,
        "on the main road's surface: {:?}",
        &gs[..4]
    );
    for w in gs.windows(2) {
        assert!((w[1] - w[0]).abs() <= 0.05 + 1e-3, "{:?}", &gs[..8]);
    }
    assert!(gs.iter().all(|g| g.abs() <= 0.31 + 1e-3));
    // It still reaches its own height at the far end within a metre.
    let end = *side.last().unwrap();
    assert!((end - 18.0).abs() < 1.0, "{end}");
}

/// R1 / R2 (spec 4.8.10 part 6, W2c (1)) at a junction without a surface:
/// a 15 % side street joining a level road (Punta de La Carretera, where
/// it ended 0.29 m off) lies on the road's surface up to where it leaves
/// its carriageway – level there, however steep its first metres get.
#[test]
fn a_side_street_meets_a_junction_without_a_surface_level() {
    let mut g = fixtures::t_junction(RoadClass::Secondary, 0.0, 0.15);
    // No surface plan: the vertex keeps its strips (W2b's leftovers).
    let st = surface_solve(&mut g, &Inputs::default(), &Options::default());
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    assert!(
        !st.violated.contains_key("on_road"),
        "the hard rows hold: {}",
        st.summary()
    );
    let main = g.edges[1].profile[0];
    // The side road (5 m samples) where it leaves the 7.5 m road: 3.75 m.
    let side = &g.edges[2];
    let at_edge = side.height_at(3.5).unwrap();
    assert!(
        (at_edge - main).abs() < 0.01,
        "side road {at_edge} vs the road {main} at its edge"
    );
    // Without the rows it stood 0.5 m above the road there.
    let free = fixtures::t_junction(RoadClass::Secondary, 0.0, 0.15);
    let before = free.edges[2].height_at(3.5).unwrap() - free.edges[1].profile[0];
    assert!(before > 0.4, "{before}");
}

/// R2: a connector between two roads 3 m apart in height over 14 m
/// becomes a steep ramp (its grade limit relaxed and listed), never a
/// step – its ends are the vertices of the roads it joins.
#[test]
fn a_too_steep_connector_is_a_steep_ramp_not_a_step() {
    let mut g = fixtures::short_link(14.0, 3.0, 90.0);
    // Its junctions without a surface plan (the planned ones hold the
    // link's ends on their surfaces the same way).
    let st = surface_solve(&mut g, &Inputs::default(), &Options::default());
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let link = &g.edges[4];
    let (h0, h1) = (link.profile[0], *link.profile.last().unwrap());
    let main0 = g.edges[1].profile[0];
    let main1 = *g.edges[2].profile.last().unwrap();
    assert!(
        (h0 - main0).abs() < 0.005 && (h1 - main1).abs() < 0.005,
        "{h0} {main0} {h1} {main1}: {}",
        st.summary()
    );
    assert!(h1 - h0 > 2.0, "the ramp climbs: {h0} → {h1}");
    assert!(
        st.relaxed.iter().any(|r| r.kind == "ramp_grade"),
        "the grade limit gave way and is listed: {:?}",
        st.relaxed
    );
}

#[test]
fn crossing_without_a_through_road_is_one_plane() {
    let mut g = fixtures::crossing([0.02, -0.05, 0.08, 0.01]);
    let st = solve_default(&mut g);
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    assert!(crate::findings::vertex_heights(&g, None).is_empty());
    for e in &g.edges {
        for w in grades(e).windows(2) {
            assert!((w[1] - w[0]).abs() <= 0.08 + 1e-3, "{w:?}");
        }
    }
}

fn line(len: f64, class: RoadClass, h: impl Fn(f64) -> f64) -> RoadGraph {
    let n = (len / PROFILE_STEP_M).ceil() as usize;
    let e = Edge {
        id: EdgeId(1),
        from: VertexId(0),
        to: VertexId(1),
        points: vec![[0.0, 0.0], [len, 0.0]],
        class,
        name: None,
        width_m: 5.0,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: 1,
        profile: (0..=n)
            .map(|k| h((k as f64 * PROFILE_STEP_M).min(len)))
            .collect(),
    };
    RoadGraph {
        vertices: vec![[0.0, 0.0], [len, 0.0]],
        edges: vec![e],
        boundary_vertices: Default::default(),
    }
}

#[test]
fn bridge_deck_is_straight() {
    // A valley of 12 m under a 60 m span.
    let mut g = line(200.0, RoadClass::Tertiary, |s| {
        if (70.0..130.0).contains(&s) {
            100.0 - 12.0 * (1.0 - ((s - 100.0) / 30.0).powi(2))
        } else {
            100.0
        }
    });
    let decks = [Deck {
        edge: 0,
        from_m: 70.0,
        to_m: 130.0,
    }];
    let st = surface_solve(
        &mut g,
        &Inputs {
            decks: &decks,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let p = &g.edges[0].profile;
    for i in 15..=25 {
        let second = p[i + 1] - 2.0 * p[i] + p[i - 1];
        assert!(second.abs() < 0.003, "sample {i}: {second}");
    }
}

#[test]
fn snapped_end_takes_the_roads_height() {
    // A path ending 2 m above the middle of a road it was snapped onto.
    let mut g = line(100.0, RoadClass::Residential, |s| 50.0 + 0.02 * s);
    g.vertices.push([50.0, 60.0]);
    let n = 12;
    g.edges.push(Edge {
        id: EdgeId(2),
        from: VertexId(2),
        to: VertexId(2),
        points: vec![[50.0, 60.0], [50.0, 0.0]],
        class: RoadClass::Path,
        name: None,
        width_m: 2.0,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: 2,
        profile: (0..=n).map(|k| 55.0 - 0.1 * k as f64).collect(),
    });
    // Its end is a vertex of its own (index 3) lying on edge 0 at 50 m.
    g.vertices.push([50.0, 0.0]);
    g.edges[1].to = VertexId(3);
    let ties = [Tie {
        vertex: 3,
        onto: 0,
        along: 50.0,
    }];
    let st = surface_solve(
        &mut g,
        &Inputs {
            ties: &ties,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let end = *g.edges[1].profile.last().unwrap();
    let road = g.edges[0].height_at(50.0).unwrap();
    assert!((end - road).abs() < 0.003, "{end} vs {road}");
}

#[test]
fn height_point_is_reached() {
    let mut g = line(300.0, RoadClass::Residential, |s| 200.0 + 0.03 * s);
    let targets = [Target {
        edge: 0,
        arc: 150.0,
        height: 205.0,
    }];
    let st = surface_solve(
        &mut g,
        &Inputs {
            targets: &targets,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let h = g.edges[0].height_at(150.0).unwrap();
    assert!((h - 205.0).abs() < 0.02, "{h}");
    // Within the road's curvature limit on the way.
    for w in grades(&g.edges[0]).windows(2) {
        assert!((w[1] - w[0]).abs() <= 0.05 + 1e-3);
    }
}

#[test]
fn source_steeper_than_the_class_is_listed() {
    let mut g = line(100.0, RoadClass::Primary, |s| 10.0 + 0.34 * s);
    let st = surface_solve(&mut g, &Inputs::default(), &Options::default());
    assert!(!st.source_steep.is_empty());
    assert!(st.source_steep.iter().all(|s| s.grade > 0.31));
    // Paths and tracks have no limit: never listed.
    for class in [RoadClass::Path, RoadClass::Track] {
        let mut g = line(100.0, class, |s| 10.0 + 0.6 * s);
        let st = surface_solve(&mut g, &Inputs::default(), &Options::default());
        assert!(st.source_steep.is_empty(), "{class:?}");
    }
}

#[test]
fn blocks_meet_and_agree_with_one_solve() {
    let (mut a, plan) = synthetic::network(12, 12, 160.0, 11);
    let mut b = a.clone();
    let inputs = Inputs {
        plan: Some(&plan),
        ..Default::default()
    };
    let sa = surface_solve(&mut a, &inputs, &Options::default());
    let sb = surface_solve(
        &mut b,
        &inputs,
        &Options {
            block_m: 700.0,
            ring_m: 300.0,
            ..Default::default()
        },
    );
    assert_eq!(sa.blocks.len(), 1);
    assert!(sb.blocks.len() >= 9, "{}", sb.blocks.len());
    // One height per vertex across the blocks' borders.
    assert!(crate::findings::vertex_heights(&b, None).is_empty());
    let reference = synthetic::network(12, 12, 160.0, 11).0;
    let mut worst: f64 = 0.0;
    let mut at = (0, 0);
    for (k, (ea, eb)) in a.edges.iter().zip(&b.edges).enumerate() {
        for (i, (x, y)) in ea.profile.iter().zip(&eb.profile).enumerate() {
            if (x - y).abs() > worst {
                worst = (x - y).abs();
                at = (k, i);
            }
        }
    }
    let (k, i) = at;
    let e = &a.edges[k];
    println!(
        "worst at edge {k} ({:?}, {} samples, from v{} {:?} to v{} {:?}) sample {i}: one solve {:.3}, blocks {:.3}, reference {:.3}",
        e.class,
        e.profile.len(),
        e.from.0,
        a.vertices[e.from.0 as usize],
        e.to.0,
        a.vertices[e.to.0 as usize],
        e.profile[i],
        b.edges[k].profile[i],
        reference.edges[k].profile[i]
    );
    println!(
        "one: {:?}\nblk: {:?}\nref: {:?}",
        e.profile, b.edges[k].profile, reference.edges[k].profile
    );
    println!(
        "blocks vs one solve: worst {worst:.4} m\n{}\n{}",
        sa.summary(),
        sb.summary()
    );
    assert!(worst < 0.25, "{worst}");
}

/// The determinism check (spec 4.8.10 W3, I17): the same network solved
/// on Linux, macOS and Windows gives the same millimetres. The hash is
/// fixed here; a machine that computes another fails.
#[test]
fn same_bits_everywhere() {
    let (mut g, plan) = synthetic::network(14, 14, 150.0, 7);
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options {
            block_m: 900.0,
            ring_m: 300.0,
            ..Default::default()
        },
    );
    let h = synthetic::profile_hash(&g);
    println!("determinism: hash {h:016x}\n{}", st.summary());
    assert_eq!(
        h, SAME_BITS_HASH,
        "this machine solves the network to other millimetres"
    );
}

/// Since v10.91 in the checkerboard block order (before: `0xa89a_29a0_fdaf_48a3`);
/// since the grade limits of 4.3 *Grade limits* (30 %, none on paths and
/// tracks; before: `0x0654_4f5c_cecf_f91a`); since paths and tracks keep
/// their own grade and change of grade as rows and get no detected gap
/// decks (before: `0x1eac_853c_d86f_ceb6`); since a short last interval
/// before a junction is held on the line of its neighbours (before:
/// `0xba18_239c_4eb6_647d`).
const SAME_BITS_HASH: u64 = 0x2898_a109_96af_8d5d;

/// A `--bbox` part: a road the context copy did not reach meets copied
/// roads at a vertex 0.8 m apart (Black Forest north's test build, 2
/// vertices) – the copied height wins and the other road ramps to it.
#[test]
fn a_part_keeps_one_height_per_vertex_after_the_context_copy() {
    let mut g = fixtures::t_junction(RoadClass::Secondary, 0.04, 0.10);
    solve_default(&mut g);
    let v = g.edges[2].from.0;
    let far_before = *g.edges[2].profile.last().unwrap();
    // The side road keeps the part's own solve, 0.8 m off.
    let at_v = |g: &RoadGraph, e: usize| outward(g, e, v)[0];
    g.edges[2].profile[0] = at_v(&g, 0) + 0.8;
    assert!(!crate::findings::vertex_heights(&g, None).is_empty());
    let moved = join_vertices(&mut g, &[true, true, false]);
    assert_eq!(moved, 1);
    assert!(crate::findings::vertex_heights(&g, None).is_empty());
    assert_eq!(at_v(&g, 2), at_v(&g, 0));
    // Its far end is where it was.
    assert_eq!(*g.edges[2].profile.last().unwrap(), far_before);
}

/// Spec 4.8.10 W2b (3): a narrow fork's surface reaches out to where its
/// arms part (3°, 5 m roads: some 100 m), both arms going over a crest on
/// it (8 % up, the top 40 m out, 8 % down at 80 m). One plane over the
/// surface holds them only by flattening the crest (the roads moved by
/// metres or its rows given up); the quadratic surface bends with them.
#[test]
fn a_narrow_fork_s_surface_bends_with_its_roads() {
    use ocw_world::junction::fixtures::{Road, graph};
    let h = 1.5f64.to_radians();
    let v = [
        [0.0, 0.0],
        [-100.0, 0.0],
        [150.0 * h.cos(), -150.0 * h.sin()],
        [150.0 * h.cos(), 150.0 * h.sin()],
    ];
    let crest = |s: f64| 0.08 * s - 0.001 * s * s;
    let base = graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |s| {
                (s - 100.0) * 0.08
            }),
            Road::straight(&v, 0, 2, RoadClass::Residential, 5.0, crest),
            Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, crest),
        ],
    );
    let plan = crate::surface_plan::of_graph(&base);
    assert_eq!(plan.junctions.len(), 1);
    assert_eq!(plan.junctions[0].kind, SurfaceKind::Quadratic);
    let solve = |plan: &SurfacePlan| {
        let mut g = base.clone();
        let st = surface_solve(
            &mut g,
            &Inputs {
                plan: Some(plan),
                ..Default::default()
            },
            &Options::default(),
        );
        assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
        st
    };
    let quad = solve(&plan);
    let mut flat = plan.clone();
    flat.junctions[0].kind = SurfaceKind::Plane;
    let plane = solve(&flat);
    eprintln!("quadratic: {}\nplane: {}", quad.summary(), plane.summary());
    // The quadratic surface keeps the roads near their own profiles and
    // breaks no limit; the plane moves them by metres.
    assert!(quad.moved_max_m < 0.3, "{}", quad.summary());
    assert!(quad.violated.is_empty(), "{:?}", quad.violated);
    assert!(plane.moved_max_m > 1.0, "{}", plane.summary());
}

/// A bridge whose deck lies 3 m over a street it crosses (I8, spec 4.8.10
/// W2b (4)): the solve keeps the street the clearance (4.5 m) under the
/// deck's structure – raising the deck and its approaches or lowering the
/// street, whichever costs less – and nothing is left short.
#[test]
fn a_bridge_3_m_over_a_street_gets_its_clearance() {
    use crate::clearance::{CLEARANCE_M, by_class, of_crossings, shortfalls};
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::plan::crossings;
    // A secondary road at 3 m: approach, a 60 m bridge, approach; a
    // residential street at 0 m crossing under the bridge's middle.
    let v = [
        [-300.0, 0.0],
        [-30.0, 0.0],
        [30.0, 0.0],
        [300.0, 0.0],
        [0.0, -300.0],
        [0.0, 300.0],
    ];
    let mut g = graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |_| 3.0),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 7.0, |_| 3.0),
            Road::straight(&v, 2, 3, RoadClass::Secondary, 7.0, |_| 3.0),
            Road::straight(&v, 4, 5, RoadClass::Residential, 5.0, |_| 0.0),
        ],
    );
    g.edges[1].bridge = true;
    let cs = crossings(&g, |_| 0);
    assert_eq!(cs.len(), 1);
    let headroom = by_class(&g);
    let rows = of_crossings(&g, &cs, &headroom);
    assert_eq!(rows.len(), 1);
    let need = rows[0].min_m;
    assert!(need > CLEARANCE_M + 1.0, "the deck's depth too: {need}");
    // Without the row the deck stays 3 m over the street: reported.
    let mut before = g.clone();
    solve_default(&mut before);
    let short = shortfalls(&before, &cs, &headroom);
    assert_eq!(short.len(), 1, "{short:?}");
    assert!(short[0].short_m() > 3.0, "{short:?}");
    // With it the clearance holds.
    let plan = crate::surface_plan::of_graph(&g);
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            clearances: &rows,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    assert!(!st.violated.contains_key("clearance"), "{}", st.summary());
    let up = g.edges[1].height_at(30.0).unwrap();
    let low = g.edges[3].height_at(300.0).unwrap();
    assert!(up - low >= need - 0.011, "{up} over {low}, needs {need}");
    assert!(shortfalls(&g, &cs, &headroom).is_empty());
    // The deck stays straight and the approaches within their grade.
    let lim = crate::profile::grade_or_inf(RoadClass::Secondary) + GRADE_ALLOWANCE;
    for e in 0..3 {
        for gr in grades(&g.edges[e]) {
            assert!(gr.abs() <= lim + 1e-3, "edge {e}: grade {gr}");
        }
    }
}

/// Q8 (c): a cycleway under a road on the level ground keeps 2.5 m of
/// headroom, not a lorry's 4.5 m – the solve digs it (and lifts the road)
/// by about 2 m less than with 4.5 m for every way, and the finding is
/// measured against the same 2.5 m.
#[test]
fn a_cycleway_under_a_road_digs_for_its_own_headroom() {
    use crate::clearance::{CLEARANCE_M, PATH_CLEARANCE_M, by_class, of_crossings, shortfalls};
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::plan::crossings;
    // A secondary road on the ground with a 20 m bridge in the middle; a
    // cycleway on the ground crossing under the bridge.
    let v = [
        [-300.0, 0.0],
        [-10.0, 0.0],
        [10.0, 0.0],
        [300.0, 0.0],
        [0.0, -300.0],
        [0.0, 300.0],
    ];
    let base = graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |_| 0.0),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 7.0, |_| 0.0),
            Road::straight(&v, 2, 3, RoadClass::Secondary, 7.0, |_| 0.0),
            Road::straight(&v, 4, 5, RoadClass::Cycleway, 2.5, |_| 0.0),
        ],
    );
    let mut base = base;
    base.edges[1].bridge = true;
    let cs = crossings(&base, |_| 0);
    assert_eq!(cs.len(), 1);
    let solve = |headroom: &[f64]| {
        let mut g = base.clone();
        let rows = of_crossings(&g, &cs, headroom);
        let plan = crate::surface_plan::of_graph(&g);
        let st = surface_solve(
            &mut g,
            &Inputs {
                plan: Some(&plan),
                clearances: &rows,
                ..Default::default()
            },
            &Options::default(),
        );
        assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
        let sep = g.edges[1].height_at(10.0).unwrap() - g.edges[3].height_at(300.0).unwrap();
        (g, rows[0].min_m, sep)
    };
    let headroom = by_class(&base);
    assert_eq!(headroom[3], PATH_CLEARANCE_M);
    let (g, need, sep) = solve(&headroom);
    let d = crate::clearance::structure_depth_m(&base, 1);
    assert!((need - (PATH_CLEARANCE_M + d)).abs() < 1e-9);
    assert!(sep >= need - 0.011, "{sep} < {need}");
    assert!(sep < need + 0.3, "no more than it needs: {sep} for {need}");
    assert!(shortfalls(&g, &cs, &headroom).is_empty());
    // With 4.5 m for every way (W2b (4)) the two part 2 m further.
    let all = vec![CLEARANCE_M; base.edges.len()];
    let (g_all, _, sep_all) = solve(&all);
    assert!(sep_all - sep > 1.9, "{sep_all} vs {sep}");
    // Measured with the cycleway's own headroom the old build is fine,
    // and this one is short against 4.5 m.
    assert!(shortfalls(&g_all, &cs, &headroom).is_empty());
    assert_eq!(shortfalls(&g, &cs, &all).len(), 1);
}

/// Two ways that cross without a shared node and meet at one height in
/// the data (Liechtenstein, 2026-12-21: "it should be either above or
/// under the big road, with enough clearance"): a cycleway bridge over a
/// primary road, then over a primary that is a bridge too, both on one
/// OSM layer (before: no upper road, no clearance row, the decks merged).
/// The solve keeps them the lower way's headroom and the upper deck's
/// depth apart – the deck's underside, and so its railings, stay the
/// headroom over the lower road – and the check finds no close crossing.
#[test]
fn a_path_bridge_crossing_a_road_at_its_height_gets_its_clearance() {
    use crate::clearance::{
        CLEARANCE_M, CloseKind, by_class, close_crossings, of_crossings, structure_depth_m,
    };
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::plan::{Separation, crossings};
    let v = [
        [-300.0, 0.0],
        [-40.0, 0.0],
        [40.0, 0.0],
        [300.0, 0.0],
        [0.0, -200.0],
        [0.0, -20.0],
        [0.0, 20.0],
        [0.0, 200.0],
    ];
    for road_bridge in [false, true] {
        // The primary at 2 m (on a bridge from -40 to 40 or on the
        // ground); the cycleway's 40 m bridge at the same 2 m (approaches
        // from 0 m) right over it.
        let mut g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 2.0),
                Road::straight(&v, 1, 2, RoadClass::Primary, 7.5, |_| 2.0),
                Road::straight(&v, 2, 3, RoadClass::Primary, 7.5, |_| 2.0),
                Road::straight(&v, 4, 5, RoadClass::Cycleway, 2.5, |s| 2.0 * s / 180.0),
                Road::straight(&v, 5, 6, RoadClass::Cycleway, 2.5, |_| 2.0),
                Road::straight(&v, 6, 7, RoadClass::Cycleway, 2.5, |s| {
                    2.0 - 2.0 * s / 180.0
                }),
            ],
        );
        g.edges[4].bridge = true;
        g.edges[1].bridge = road_bridge;
        let cs = crossings(&g, |_| 0);
        assert_eq!(cs.len(), 1, "{cs:?}");
        assert_eq!(cs[0].separation, Separation::Bridge);
        assert_eq!(cs[0].upper.is_none(), road_bridge, "{cs:?}");
        let headroom = by_class(&g);
        let before = close_crossings(&g, &cs, &headroom);
        assert_eq!(before.len(), 1, "they meet at one height: {before:?}");
        let kind = if road_bridge {
            CloseKind::SameLayer
        } else {
            CloseKind::Separated
        };
        assert_eq!(before[0].kind, kind);
        let rows = of_crossings(&g, &cs, &headroom);
        assert_eq!(rows.len(), 1, "a clearance row for both: {road_bridge}");
        let plan = crate::surface_plan::of_graph(&g);
        let st = surface_solve(
            &mut g,
            &Inputs {
                plan: Some(&plan),
                clearances: &rows,
                ..Default::default()
            },
            &Options::default(),
        );
        assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
        assert!(
            close_crossings(&g, &cs, &headroom).is_empty(),
            "{road_bridge}"
        );
        // The cycleway's deck passes over the road; over the road's own
        // bridge on one layer (a tie in the data) the heavier primary
        // passes over the cycleway's deck. The upper deck's underside
        // (where its railings stand) stays the lower way's headroom over
        // it: 4.5 m over the primary, 2.5 m over the cycleway.
        let (up, low) = (rows[0].upper, rows[0].lower);
        let want = if road_bridge { (1, 4) } else { (4, 1) };
        assert_eq!((up.0, low.0), want, "{road_bridge}");
        let top = g.edges[up.0].height_at(up.1).unwrap();
        let under = g.edges[low.0].height_at(low.1).unwrap();
        let underside = top - structure_depth_m(&g, up.0);
        assert!(
            underside - under >= headroom[low.0] - 0.011,
            "{road_bridge}: deck {top:.2}, underside {underside:.2} over {under:.2}"
        );
        assert!(!road_bridge || headroom[low.0] < CLEARANCE_M);
    }
}

/// OSM's `incline` on a bridge's ramps (Liechtenstein, Haag – Bendern,
/// 2026-12-21): two short cycleway bridges join a primary's deck at the
/// vertex between its two bridge ways (a shared node: a real junction)
/// and run down to the dyke's crest, 3 m above the deck's reference
/// height, mapped `incline=down` from the deck; the dyke's track passes
/// under the deck. Before, the deck vertex was held at its reference (a
/// main road's cap and its class weight, on no data) and the ramps
/// climbed from the road on both sides. Now every ramp falls from the
/// deck, the deck rises over the dyke with the track's headroom, and the
/// track stays on the crest.
#[test]
fn ramps_tagged_down_from_a_deck_fall_from_it() {
    use crate::clearance::{by_class, close_crossings, of_crossings};
    use ocw_world::junction::fixtures::{Road, graph};
    use ocw_world::junction::plan::crossings;
    // The primary: the border cut – bridge 400 m – bridge 300 m – ground,
    // the deck's reference at 0.5 m (the inverse-length mean of the
    // ramps' feet). The ramps: 12 m bridges from the deck vertex, then
    // 32 m on the ground up to the dyke's crest at 3.5 m; the dyke's
    // track along x = -10 at 3.5 m, under the deck.
    let v = [
        [-400.0, 0.0],
        [-80.0, 0.0],
        [0.0, 0.0],
        [300.0, 0.0],
        [600.0, 0.0],
        [0.0, 12.0],
        [-10.0, 42.0],
        [0.0, -12.0],
        [-10.0, -42.0],
        [-10.0, 300.0],
        [-10.0, -300.0],
    ];
    let base = {
        let mut g = graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 0.5),
                Road::straight(&v, 1, 2, RoadClass::Primary, 7.5, |_| 0.5),
                Road::straight(&v, 2, 3, RoadClass::Primary, 7.5, |_| 0.5),
                Road::straight(&v, 3, 4, RoadClass::Primary, 7.5, |_| 0.5),
                Road::straight(&v, 2, 5, RoadClass::Cycleway, 2.0, |s| 0.5 + s / 12.0),
                Road::straight(&v, 5, 6, RoadClass::Cycleway, 2.0, |s| 1.5 + s / 16.0),
                Road::straight(&v, 2, 7, RoadClass::Cycleway, 2.0, |s| 0.5 + s / 12.0),
                Road::straight(&v, 7, 8, RoadClass::Cycleway, 2.0, |s| 1.5 + s / 16.0),
                Road::straight(&v, 9, 6, RoadClass::Track, 3.0, |_| 3.5),
                Road::straight(&v, 6, 8, RoadClass::Track, 3.0, |_| 3.5),
                Road::straight(&v, 8, 10, RoadClass::Track, 3.0, |_| 3.5),
            ],
        );
        // As there: the deck's far west end is the region's border cut
        // (no road on the ground), its east end the abutment 300 m away.
        for e in [0, 1, 2, 4, 6] {
            g.edges[e].bridge = true;
        }
        g
    };
    let cs = crossings(&base, |_| 0);
    assert_eq!(cs.len(), 1, "the track under the deck: {cs:?}");
    let headroom = by_class(&base);
    let rows = of_crossings(&base, &cs, &headroom);
    let solve = |inclines: &[Incline], clearances: &[Clearance]| {
        let mut g = base.clone();
        let plan = crate::surface_plan::of_graph(&g);
        let st = surface_solve(
            &mut g,
            &Inputs {
                plan: Some(&plan),
                inclines,
                clearances,
                ..Default::default()
            },
            &Options::default(),
        );
        assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
        g
    };
    let deck = |g: &RoadGraph| g.edges[1].profile.last().copied().unwrap();
    let crest = |g: &RoadGraph| g.edges[5].profile.last().copied().unwrap();
    let falls = |g: &RoadGraph| {
        for e in [4, 5, 6, 7] {
            for w in g.edges[e].profile.windows(2) {
                assert!(w[1] <= w[0] + 0.011, "edge {e}: {:?}", g.edges[e].profile);
            }
        }
    };
    // Neither rows: the ramps climb from the deck to the dyke.
    let g = solve(&[], &[]);
    assert!(
        crest(&g) - deck(&g) > 1.0,
        "deck {} crest {}",
        deck(&g),
        crest(&g)
    );
    let inclines: Vec<Incline> = [4, 5, 6, 7]
        .iter()
        .map(|&edge| Incline {
            edge,
            rising: false,
        })
        .collect();
    // The tags alone: every ramp sample no higher than the one before it.
    let g = solve(&inclines, &[]);
    falls(&g);
    assert!(
        deck(&g) >= crest(&g) - 0.011,
        "deck {} crest {}",
        deck(&g),
        crest(&g)
    );
    // With the track's clearance too (as the build solves it): the deck
    // rises over the dyke, the track stays on the crest, the ramps fall.
    let g = solve(&inclines, &rows);
    falls(&g);
    assert!(close_crossings(&g, &cs, &headroom).is_empty());
    let track = g.edges[9].height_at(42.0).unwrap();
    assert!(
        (track - 3.5).abs() < 0.5,
        "the track left its crest: {track}"
    );
    assert!(crest(&g) > 3.0, "the dyke dragged down: {}", crest(&g));
    assert!(
        deck(&g) > crest(&g) + 3.0,
        "deck {} crest {}",
        deck(&g),
        crest(&g)
    );
    // The primary stays within its grade.
    let lim = crate::profile::grade_or_inf(RoadClass::Primary) + GRADE_ALLOWANCE;
    for e in 0..4 {
        for gr in grades(&g.edges[e]) {
            assert!(gr.abs() <= lim + 1e-3, "edge {e}: grade {gr}");
        }
    }
}

/// Spec 4.7.3 Q7 (C): with the blocks on fixed lines (`Options::anchor`,
/// the grid's absolute 16 km lines) a road far away – another part of a
/// larger region – changes neither the blocks nor the heights of the
/// roads here; counted from the graph's own south-west corner it moves
/// every block line and so the heights.
#[test]
fn anchored_blocks_do_not_move_with_the_graphs_extent() {
    let (a, plan) = synthetic::network(12, 12, 160.0, 11);
    let mut far = a.clone();
    let extra = line(300.0, RoadClass::Secondary, |s| 400.0 + 0.01 * s);
    let base = far.vertices.len() as u32;
    for v in &extra.vertices {
        far.vertices.push([v[0] - 6_000.0, v[1] - 6_000.0]);
    }
    for e in &extra.edges {
        let mut e = e.clone();
        e.id = EdgeId(9_999);
        e.from = VertexId(e.from.0 + base);
        e.to = VertexId(e.to.0 + base);
        for p in &mut e.points {
            *p = [p[0] - 6_000.0, p[1] - 6_000.0];
        }
        far.edges.push(e);
    }
    let inputs = Inputs {
        plan: Some(&plan),
        ..Default::default()
    };
    let solve = |g: &RoadGraph, anchor| {
        let mut g = g.clone();
        let st = surface_solve(
            &mut g,
            &inputs,
            &Options {
                block_m: 700.0,
                ring_m: 300.0,
                anchor,
                ..Default::default()
            },
        );
        (g, st)
    };
    let n = a.edges.len();
    let same = |x: &RoadGraph, y: &RoadGraph| {
        x.edges[..n]
            .iter()
            .zip(&y.edges[..n])
            .all(|(p, q)| p.profile == q.profile)
    };
    let anchor = Some([350.0, 250.0]);
    let (ga, sa) = solve(&a, anchor);
    let (gf, sf) = solve(&far, anchor);
    assert!(sa.blocks.len() >= 4, "{}", sa.blocks.len());
    assert_eq!(sf.blocks.len(), sa.blocks.len() + 1);
    let keys = |s: &Stats| s.blocks.iter().map(|b| b.block).collect::<Vec<_>>();
    assert!(keys(&sa).iter().all(|k| keys(&sf).contains(k)));
    assert!(
        same(&ga, &gf),
        "anchored blocks: the far road moved heights here"
    );
    // Counted from the corner, the same far road moves the lines.
    let (ca, _) = solve(&a, None);
    let (cf, _) = solve(&far, None);
    assert!(!same(&ca, &cf), "the corner-counted blocks did not move");
    // The grid anchor: block lines on whole 16 km of the UTM frame.
    let frame = ocw_world::geo::UtmFrame::around(49.0, 8.4);
    let [ax, az] = grid_anchor(&frame);
    assert_eq!((frame.easting0 + ax).rem_euclid(16_000.0), 0.0);
    assert_eq!((frame.northing0 - az).rem_euclid(16_000.0), 0.0);
}

/// A street grid on a hillside like Puerto de la Cruz's old town: four
/// junctions 30 m apart along a street that rises and falls 2 m with the
/// ground (a wave of 90 m), each with a street of 40 m down to a parallel
/// one – every street a connector. The plan puts the four junctions under
/// one surface (W2b's 40 m clusters).
fn hillside_town() -> (RoadGraph, crate::surface_plan::SurfacePlan) {
    use crate::surface_plan::{ArmPlan, JunctionPlan, SurfacePlan};
    use ocw_world::junction::fixtures::{Road, graph};
    let ground = |x: f64, z: f64| 2.0 * (std::f64::consts::TAU * x / 90.0).sin() + 0.08 * z;
    // 0 – 3: the junctions (top street), 4 – 7 below them, 8 – 11 the
    // streets' ends.
    let mut v: Vec<[f64; 2]> = Vec::new();
    for k in 0..4 {
        v.push([30.0 * k as f64, 0.0]);
    }
    for k in 0..4 {
        v.push([30.0 * k as f64, 40.0]);
    }
    v.extend([[-40.0, 0.0], [130.0, 0.0], [-40.0, 40.0], [130.0, 40.0]]);
    let along = move |a: [f64; 2], b: [f64; 2]| {
        let l = ((b[0] - a[0]).powi(2) + (b[1] - a[1]).powi(2)).sqrt();
        move |s: f64| {
            let t = s / l;
            ground(a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t)
        }
    };
    let mut roads = Vec::new();
    let mut street = |from: u32, to: u32| {
        let (a, b) = (v[from as usize], v[to as usize]);
        roads.push(Road::straight(
            &v,
            from,
            to,
            RoadClass::Residential,
            5.0,
            along(a, b),
        ));
    };
    // Top street: 8 – 0 – 1 – 2 – 3 – 9 (edges 0 – 4), bottom street 10 –
    // 4 – 5 – 6 – 7 – 11 (edges 5 – 9), the four cross streets (10 – 13).
    for (a, b) in [(8, 0), (0, 1), (1, 2), (2, 3), (3, 9)] {
        street(a, b);
    }
    for (a, b) in [(10, 4), (4, 5), (5, 6), (6, 7), (7, 11)] {
        street(a, b);
    }
    for k in 0..4 {
        street(k, k + 4);
    }
    let g = graph(&v, roads);
    let arm = |edge: usize, at_from: bool, dir: [f64; 2]| ArmPlan {
        edge,
        at_from,
        mouth_m: 3.0,
        dir,
    };
    let mut arms = vec![arm(0, false, [-1.0, 0.0]), arm(4, true, [1.0, 0.0])];
    for k in 0..4 {
        arms.push(arm(10 + k, true, [0.0, 1.0]));
    }
    let plan = SurfacePlan {
        junctions: vec![JunctionPlan {
            vertex: 0,
            members: vec![0, 1, 2, 3],
            inner: vec![1, 2, 3],
            arms,
            through: None,
            kind: SurfaceKind::Quadratic,
        }],
    };
    (g, plan)
}

/// The Calle Valois hump (Tenerife, 2026-12-21): one quadratic surface
/// over junctions of an old town that no quadratic fits lifted them by
/// metres, and the streets leaving it climbed to them over their last
/// metres (5.2 m over 15 m, up to 54 %). Such a surface is not held as
/// one: its junctions are solved as junctions without a surface, every
/// road stays near its own profile and within its grade.
#[test]
fn a_cluster_one_surface_cannot_fit_does_not_lift_its_streets() {
    let (mut g, plan) = hillside_town();
    let before = g.clone();
    let off = surface_fit_m(
        SurfaceKind::Quadratic,
        g.vertices[0],
        &surface_nodes(&g, &g.adjacency(), &plan.junctions[0]),
    );
    assert!(off > SURFACE_FIT_M, "one quadratic misses by {off:.2} m");
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    assert_eq!(st.uneven_surfaces.len(), 1, "{}", st.summary());
    assert_eq!(st.following_surfaces, 1);
    for (e, (a, b)) in g.edges.iter().zip(&before.edges).enumerate() {
        for (x, y) in a.profile.iter().zip(&b.profile) {
            assert!((x - y).abs() < 0.5, "edge {e} moved {x:.2} from {y:.2}");
        }
    }
    // No climb into the junctions (one surface held: up to 2 m lifted, a
    // hump of 0.4 m on 3 m); the streets' bends within a few centimetres.
    let c = crate::profile_check::check(&g);
    assert!(c.too_steep.is_empty(), "{}", c.summary());
    assert!(
        c.humps.iter().all(|h| h.value.abs() < 0.1),
        "{}",
        c.summary()
    );
}

/// A surface that one quadratic fits (the same town on an even slope)
/// is still held as one.
#[test]
fn a_cluster_one_surface_fits_is_held() {
    let (mut g, plan) = hillside_town();
    for e in &mut g.edges {
        let n = e.profile.len();
        let len = e.length_m();
        let (a, b) = (e.points[0], *e.points.last().unwrap());
        for k in 0..n {
            let t = ((k as f64 * PROFILE_STEP_M).min(len)) / len;
            let (x, z) = (a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t);
            e.profile[k] = 0.05 * x + 0.08 * z;
        }
    }
    let st = surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.uneven_surfaces.is_empty(), "{}", st.summary());
    assert_eq!(st.following_surfaces, 1);
}

#[test]
fn the_fit_is_exact_on_a_quadratic_and_misses_a_wave() {
    let q =
        |p: [f64; 2]| 3.0 + 0.1 * p[0] - 0.05 * p[1] + 0.002 * p[0] * p[0] - 0.001 * p[0] * p[1];
    let pts: Vec<([f64; 2], f64)> = (0..5)
        .flat_map(|i| (0..4).map(move |j| [10.0 * i as f64, 7.0 * j as f64]))
        .map(|p| (p, q(p)))
        .collect();
    assert!(surface_fit_m(SurfaceKind::Quadratic, [0.0, 0.0], &pts) < 1e-3);
    // A plane misses the curvature.
    assert!(surface_fit_m(SurfaceKind::Plane, [0.0, 0.0], &pts) > 0.1);
    // Nodes on one line: the cross terms stay undetermined, no failure.
    let line: Vec<([f64; 2], f64)> = (0..6)
        .map(|i| ([5.0 * i as f64, 0.0], 0.1 * i as f64))
        .collect();
    assert!(surface_fit_m(SurfaceKind::Quadratic, [0.0, 0.0], &line) < 1e-3);
    let wave: Vec<([f64; 2], f64)> = (0..10)
        .map(|i| {
            let x = 10.0 * i as f64;
            ([x, 0.0], 2.0 * (std::f64::consts::TAU * x / 90.0).sin())
        })
        .collect();
    assert!(surface_fit_m(SurfaceKind::Quadratic, [0.0, 0.0], &wave) > SURFACE_FIT_M);
}

/// The last metre before a junction (a profile's short last interval)
/// is no lever: a side road leaving at an angle lies on the through
/// road's carriageway (R1), where the through road's height comes from
/// its vertex and its sample 0.9 m before it. Pulling the side road up
/// (a height point 1 m above it, 5 m out) lifted that sample alone –
/// a hump of the through road just before the junction (Calle Valois:
/// 1.5 m above both its neighbours). It stays on the line through its
/// neighbours now.
#[test]
fn the_last_metre_before_a_junction_does_not_step() {
    use ocw_world::junction::fixtures::{Road, graph};
    let v = [[0.0, 0.0], [-40.92, 0.0], [40.0, 0.0], [-12.0, -38.0]];
    let mut g = graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 2, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, |_| 0.0),
        ],
    );
    assert!(
        (g.edges[0].length_m() - 40.0 - 0.92).abs() < 1e-9,
        "the through road's short last interval"
    );
    let targets = [Target {
        edge: 2,
        arc: 5.0,
        height: 1.0,
    }];
    let st = surface_solve(
        &mut g,
        &Inputs {
            targets: &targets,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    let p = &g.edges[0].profile;
    let n = p.len();
    // The sample 0.92 m before the vertex on the line between its
    // neighbours (5 m before it and the vertex), within what the class's
    // change of grade leaves there (½ · 1 %/m · 5 m · 0.92 m: 2.3 cm).
    let on_line = p[n - 3] + (p[n - 1] - p[n - 3]) * 5.0 / 5.92;
    assert!(
        (p[n - 2] - on_line).abs() < 0.025,
        "{:.3} vs the line's {on_line:.3}: {:?}",
        p[n - 2],
        &p[n - 4..]
    );
    let c = crate::profile_check::check(&g);
    assert!(c.humps.is_empty(), "{}: {:?}", c.summary(), c.humps);
}

/// A block that stops at the iteration limit (Tenerife: 6 of 17 blocks at
/// 8,000 iterations) keeps the last iterate: its hard rows within
/// millimetres – roads meet at their vertices (I5) – and no road steeper
/// than its class or humped by the stop, on the old-town streets of
/// [`hillside_town`]. (The limits that do give way are the elastic rows'
/// slack, not the stop.)
#[test]
fn a_block_at_the_iteration_limit_leaves_no_step() {
    let (mut g, plan) = hillside_town();
    let mut full = g.clone();
    let inputs = Inputs {
        plan: Some(&plan),
        ..Default::default()
    };
    let done = surface_solve(&mut full, &inputs, &Options::default());
    assert!(done.blocks.iter().all(|b| b.solved), "{}", done.summary());
    let needed = done.blocks.iter().map(|b| b.iterations).max().unwrap();
    let opts = Options {
        qp: qp::Settings {
            max_iter: needed / 2,
            ..Default::default()
        },
        ..Default::default()
    };
    let st = surface_solve(&mut g, &inputs, &opts);
    println!("{}\n{}", done.summary(), st.summary());
    assert!(st.blocks.iter().any(|b| !b.solved), "{}", st.summary());
    assert!(crate::findings::vertex_heights(&g, None).is_empty());
    let c = crate::profile_check::check(&g);
    assert!(c.too_steep.is_empty(), "{}", c.summary());
    assert!(
        c.humps.iter().all(|h| h.value.abs() < 0.1),
        "{}",
        c.summary()
    );
    // Within a few centimetres of the converged heights.
    for (a, b) in g.edges.iter().zip(&full.edges) {
        for (x, y) in a.profile.iter().zip(&b.profile) {
            assert!((x - y).abs() < 0.05, "{x:.3} vs {y:.3}");
        }
    }
}

// --- crossings without a junction: the smaller way dips under (2026-12-21) ---

/// A way of class `lower` crossing a road of class `upper` at right angles
/// on flat ground (0 m), without a shared node and without tags; each way
/// 600 m long (its ends 300 m out). `layer` gives the edges' OSM layers.
fn unjoined(upper: RoadClass, lower: RoadClass, lower_w: f64) -> RoadGraph {
    use ocw_world::junction::fixtures::{Road, graph};
    let v = [[-300.0, 0.0], [300.0, 0.0], [0.0, -300.0], [0.0, 300.0]];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, upper, 7.5, |_| 0.0),
            Road::straight(&v, 2, 3, lower, lower_w, |_| 0.0),
        ],
    )
}

/// Solves `g` with the clearance and dip rows of its crossings (layers by
/// `layer`); returns the rows and the stats.
fn solve_crossings(
    g: &mut RoadGraph,
    layer: impl Fn(usize) -> i8,
) -> (
    Vec<ocw_world::junction::plan::PlannedCrossing>,
    Vec<Clearance>,
    Stats,
) {
    let cs = ocw_world::junction::plan::crossings(g, layer);
    let headroom = crate::clearance::by_class(g);
    let rows = crate::clearance::of_crossings(g, &cs, &headroom);
    let plan = crate::surface_plan::of_graph(g);
    let st = surface_solve(
        g,
        &Inputs {
            plan: Some(&plan),
            clearances: &rows,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
    (cs, rows, st)
}

/// Rule 1 – 4 of 2026-12-21: a cycle path crossing a primary road without
/// a node dips under it to 2.5 m of headroom and the underpass deck, with
/// ramps of at most 6 %; the primary rises no more than its cap; nothing is
/// left short.
#[test]
fn a_cycle_path_crossing_a_primary_without_a_node_dips_under_it() {
    use crate::clearance::{PATH_CLEARANCE_M, shortfalls, underpass_depth_m};
    let mut g = unjoined(RoadClass::Primary, RoadClass::Cycleway, 2.5);
    let (cs, rows, st) = solve_crossings(&mut g, |_| 0);
    assert_eq!(cs.len(), 1);
    assert_eq!(
        cs[0].separation,
        ocw_world::junction::plan::Separation::Untagged
    );
    // Three dip rows: the crossing and both edges of the carriageway.
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(
        rows.iter()
            .all(|r| r.dip && r.upper.0 == 0 && r.lower.0 == 1)
    );
    let need = PATH_CLEARANCE_M + underpass_depth_m(&g, rows[0].upper, rows[0].lower);
    assert!((rows[0].min_m - need).abs() < 1e-9);
    assert!(need < 3.6, "a thin slab over a path: {need}");
    let up = g.edges[0].height_at(300.0).unwrap();
    let low = g.edges[1].height_at(300.0).unwrap();
    assert!(up - low >= need - 0.011, "{up} over {low}, needs {need}");
    // Under both edges of the carriageway too.
    for r in &rows {
        let l = g.edges[1].height_at(r.lower.1).unwrap();
        assert!(up - l >= need - 0.011, "{up} over {l} at {}", r.lower.1);
    }
    // Most of it from the path: the primary within its cap.
    assert!(up <= MAIN_CAP_M + 0.02, "the primary rose {up} m");
    assert!(
        low < -(need - MAIN_CAP_M - 0.05),
        "the path dipped to {low}"
    );
    // The ramps at most about 6 %.
    let steepest = grades(&g.edges[1])
        .iter()
        .fold(0.0f64, |m, x| m.max(x.abs()));
    assert!(steepest <= DIP_GRADE + 0.002, "ramp {steepest}");
    // Away from the crossing the path is back on its ground.
    assert!(g.edges[1].height_at(10.0).unwrap().abs() < 0.05);
    assert!(g.edges[1].height_at(590.0).unwrap().abs() < 0.05);
    assert!(shortfalls(&g, &cs, &crate::clearance::by_class(&g)).is_empty());
    assert!(!st.violated.contains_key("dip"), "{}", st.summary());
}

/// A track under a residential street without a node: 3.0 m of headroom.
#[test]
fn a_track_crossing_a_street_without_a_node_dips_for_3_m() {
    use crate::clearance::{TRACK_CLEARANCE_M, shortfalls, underpass_depth_m};
    let mut g = unjoined(RoadClass::Residential, RoadClass::Track, 3.0);
    let (cs, rows, _) = solve_crossings(&mut g, |_| 0);
    assert!(
        rows.iter()
            .all(|r| r.dip && r.upper.0 == 0 && r.lower.0 == 1)
    );
    let need = TRACK_CLEARANCE_M + underpass_depth_m(&g, rows[0].upper, rows[0].lower);
    assert!((rows[0].min_m - need).abs() < 1e-9);
    let sep = g.edges[0].height_at(300.0).unwrap() - g.edges[1].height_at(300.0).unwrap();
    assert!(sep >= need - 0.011, "{sep} < {need}");
    assert!(sep < need + 0.2, "{sep} for {need}");
    assert!(shortfalls(&g, &cs, &crate::clearance::by_class(&g)).is_empty());
}

/// Rule 2: OSM's own tags win over the order – a path on `layer=1`, or on
/// a bridge, passes over the primary; without tags the primary does.
#[test]
fn osm_layer_and_bridge_tags_override_the_order() {
    use crate::clearance::{by_class, of_crossings};
    use ocw_world::junction::plan::{Separation, crossings};
    let g = unjoined(RoadClass::Primary, RoadClass::Path, 2.0);
    let rows = |g: &RoadGraph, layer: &dyn Fn(usize) -> i8| {
        of_crossings(g, &crossings(g, layer), &by_class(g))
    };
    let r = rows(&g, &|_| 0);
    assert_eq!((r[0].upper.0, r[0].lower.0, r[0].dip), (0, 1, true));
    let cs = crossings(&g, |e| if e == 1 { 1 } else { 0 });
    assert_eq!(cs[0].separation, Separation::Layer);
    let r = rows(&g, &|e| if e == 1 { 1 } else { 0 });
    assert_eq!(r.len(), 1);
    assert_eq!((r[0].upper.0, r[0].lower.0, r[0].dip), (1, 0, false));
    let mut b = g.clone();
    b.edges[1].bridge = true;
    let r = rows(&b, &|_| 0);
    assert_eq!((r[0].upper.0, r[0].lower.0, r[0].dip), (1, 0, false));
    // A primary tunnel (`tunnel=yes`): the path passes over it.
    let mut t = g.clone();
    t.edges[0].tunnel = true;
    let r = rows(&t, &|_| 0);
    assert_eq!((r[0].upper.0, r[0].lower.0, r[0].dip), (1, 0, false));
    // Two ways of one group: the class inside it, then the higher.
    let gt = unjoined(RoadClass::Service, RoadClass::Residential, 5.0);
    let r = rows(&gt, &|_| 0);
    assert_eq!((r[0].upper.0, r[0].lower.0), (1, 0));
}

/// Rule 7: where the headroom cannot be reached within the ramps and the
/// cap – the path is held by junctions with main roads 15 m either side of
/// the crossing – the crossing is listed short; the ramps stay gentle and
/// the primary stays within its cap (no made-up headroom).
#[test]
fn unreachable_headroom_is_listed_not_faked() {
    use crate::clearance::{by_class, shortfalls};
    use ocw_world::junction::fixtures::{Road, graph};
    // The primary along x; the path from (0, -15) to (0, 15) between two
    // other primaries (along x at z = ±15) that it joins at its ends.
    let v = [
        [-300.0, 0.0],
        [300.0, 0.0],
        [0.0, -15.0],
        [0.0, 15.0],
        [-300.0, -15.0],
        [300.0, -15.0],
        [-300.0, 15.0],
        [300.0, 15.0],
    ];
    let mut g = graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Primary, 7.5, |_| 0.0),
            Road::straight(&v, 2, 3, RoadClass::Path, 2.0, |_| 0.0),
            Road::straight(&v, 4, 2, RoadClass::Primary, 7.5, |_| 0.0),
            Road::straight(&v, 2, 5, RoadClass::Primary, 7.5, |_| 0.0),
            Road::straight(&v, 6, 3, RoadClass::Primary, 7.5, |_| 0.0),
            Road::straight(&v, 3, 7, RoadClass::Primary, 7.5, |_| 0.0),
        ],
    );
    let (cs, rows, _) = solve_crossings(&mut g, |_| 0);
    assert!(rows.iter().any(|r| r.dip));
    let short = shortfalls(&g, &cs, &by_class(&g));
    let dip: Vec<_> = short
        .iter()
        .filter(|s| s.how == ocw_world::junction::plan::Separation::Untagged)
        .collect();
    assert_eq!(dip.len(), 1, "listed: {short:?}");
    let profiles: Vec<&Vec<f64>> = g.edges.iter().map(|e| &e.profile).collect();
    assert!(dip[0].short_m() > 1.0, "{dip:?} {profiles:?}");
    let steepest = grades(&g.edges[1])
        .iter()
        .fold(0.0f64, |m, x| m.max(x.abs()));
    assert!(
        steepest <= DIP_GRADE + 0.01,
        "no steep ramp to fake it: {steepest}"
    );
    for e in [0, 2, 3, 4, 5] {
        let most = g.edges[e]
            .profile
            .iter()
            .fold(0.0f64, |m, h| m.max(h.abs()));
        assert!(most <= MAIN_CAP_M + 0.15, "primary {e} moved up to {most}");
    }
}

/// Rule 6: a tunnel only under terrain that covers the lower way over the
/// whole width of the upper road (a 6 m embankment); a bridge deck over
/// open ground is no cover.
#[test]
fn a_tunnel_only_under_terrain_cover() {
    use crate::clearance::{DipKind, PATH_CLEARANCE_M, dip_kind};
    let g = unjoined(RoadClass::Primary, RoadClass::Cycleway, 2.5);
    let up = (0usize, 300.0);
    let low = (1usize, 300.0);
    // The primary on a 6 m embankment 20 m wide.
    let bank = |p: [f64; 2]| Some(if p[1].abs() <= 10.0 { 6.0 } else { 0.0 });
    assert_eq!(
        dip_kind(&g, up, low, PATH_CLEARANCE_M, bank),
        DipKind::Tunnel
    );
    // The primary on a deck over the open ground: an underpass.
    let mut b = g.clone();
    b.edges[0].bridge = true;
    assert_eq!(
        dip_kind(&b, up, low, PATH_CLEARANCE_M, |_| Some(0.0)),
        DipKind::Underpass
    );
    // An embankment too narrow for the carriageway: no tunnel either.
    let narrow = |p: [f64; 2]| Some(if p[1].abs() <= 2.0 { 6.0 } else { 0.0 });
    assert_eq!(
        dip_kind(&g, up, low, PATH_CLEARANCE_M, narrow),
        DipKind::Underpass
    );
    // Too low to cover the headroom and the roof.
    let low_bank = |p: [f64; 2]| Some(if p[1].abs() <= 10.0 { 2.5 } else { 0.0 });
    assert_eq!(
        dip_kind(&g, up, low, PATH_CLEARANCE_M, low_bank),
        DipKind::Underpass
    );
}

/// A path that ends on the primary (a dead end snapped onto it) meets it
/// and does not cross it: no dip; one crossing at a point of the path's
/// polyline is one crossing, not two.
#[test]
fn a_way_ending_on_a_road_meets_it_and_does_not_dip() {
    use ocw_world::junction::plan::crossings;
    let mut g = unjoined(RoadClass::Primary, RoadClass::Path, 2.0);
    g.edges[1].points = vec![[0.0, -300.0], [0.0, 0.0], [0.0, 300.0]];
    assert_eq!(crossings(&g, |_| 0).len(), 1);
    for end in [0.0, 3.0] {
        g.edges[1].points = vec![[0.0, -300.0], [0.0, end]];
        g.vertices[3] = [0.0, end];
        assert!(crossings(&g, |_| 0).is_empty(), "ends at {end}");
    }
}

/// Two paths that share a vertex and cross again 11 – 15 m from it (Andorra,
/// 42.5223,1.5752, 2026-12-21): ramps of 6 % from the shared vertex give
/// them 1.5 m at most, not the 3 m they need – no dip rows (the solve is
/// not pulled at for nothing), and the crossing is listed short.
#[test]
fn a_dip_its_ramps_cannot_reach_gets_no_rows_and_is_listed() {
    use crate::clearance::{by_class, dip_reach_m, of_crossings, shortfalls, upper_lower};
    use ocw_world::junction::fixtures::{Road, graph};
    let v = [[0.0, 0.0], [10.0, -25.0], [15.0, -7.5]];
    let road = |to: u32, points: Vec<[f64; 2]>| Road {
        from: 0,
        to,
        points,
        class: RoadClass::Path,
        width_m: 1.8,
        height: Box::new(|_| 0.0),
    };
    let mut g = graph(
        &v,
        vec![
            road(1, vec![[0.0, 0.0], [10.0, 0.0], [10.0, -25.0]]),
            road(2, vec![[0.0, 0.0], [5.0, -2.5], [15.0, -7.5]]),
        ],
    );
    let cs = ocw_world::junction::plan::crossings(&g, |_| 0);
    assert_eq!(cs.len(), 1, "{cs:?}");
    let (up, low) = upper_lower(&g, &cs[0]).expect("an order");
    let reach = dip_reach_m(&g, up, low);
    assert!(reach < 2.0, "reach {reach}");
    let headroom = by_class(&g);
    assert!(of_crossings(&g, &cs, &headroom).is_empty());
    let (_, rows, _) = solve_crossings(&mut g, |_| 0);
    assert!(rows.is_empty());
    assert_eq!(shortfalls(&g, &cs, &headroom).len(), 1);
    // Ways that share no vertex keep their dip rows.
    let far = unjoined(RoadClass::Primary, RoadClass::Cycleway, 2.5);
    let cf = ocw_world::junction::plan::crossings(&far, |_| 0);
    let (u, l) = upper_lower(&far, &cf[0]).expect("an order");
    assert!(dip_reach_m(&far, u, l).is_infinite());
    assert_eq!(of_crossings(&far, &cf, &by_class(&far)).len(), 3);
}

/// Two level streets `len` metres apart on a hillside of `grade`, joined
/// by one street straight up the hill.
fn hill_connector(len: f64, grade: f64) -> RoadGraph {
    use ocw_world::junction::fixtures::{Road, graph};
    let v = [
        [-150.0, 0.0],
        [0.0, 0.0],
        [150.0, 0.0],
        [-150.0, len],
        [0.0, len],
        [150.0, len],
    ];
    let top = grade * len;
    let street =
        |a: u32, b: u32, h: f64| Road::straight(&v, a, b, RoadClass::Residential, 5.0, move |_| h);
    graph(
        &v,
        vec![
            street(0, 1, 0.0),
            street(1, 2, 0.0),
            street(3, 4, top),
            street(4, 5, top),
            Road::straight(&v, 1, 4, RoadClass::Residential, 5.0, move |s| grade * s),
        ],
    )
}

/// Calle Bélgica (Tenerife, 2026-12-22): 78 m straight up a hillside of
/// 28 % between two streets along it. The solve held the street's change
/// of grade at what a ramp bending over its whole length needs and let its
/// grade give way: 53 % in its middle. It bends at its two ends now, where
/// the real street does, and climbs the rest at little more than the hill's
/// grade (the junction surfaces at both ends are level: 13 m of it);
/// the streets it joins stay.
#[test]
fn a_street_up_a_hillside_climbs_at_the_hills_grade() {
    for (len, grade, most) in [(78.0, 0.28, 0.40), (78.0, 0.24, 0.315), (50.0, 0.2, 0.315)] {
        let mut g = hill_connector(len, grade);
        let plan = crate::surface_plan::of_graph(&g);
        let st = surface_solve(
            &mut g,
            &Inputs {
                plan: Some(&plan),
                ..Default::default()
            },
            &Options::default(),
        );
        assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
        let steepest = grades(&g.edges[4])
            .iter()
            .fold(0.0f64, |m, x| m.max(x.abs()));
        println!("{len} m at {grade}: {steepest:.3} {:?}", g.edges[4].profile);
        assert!(
            steepest <= most,
            "{len} m at {grade}: {steepest:.3}, {:?}",
            g.edges[4].profile
        );
        // No single kink: at most what the transition's bend makes.
        let c = crate::profile_check::check(&g);
        assert!(
            c.kinks.iter().all(|k| k.value.abs() < 0.17),
            "{} {:?}",
            c.summary(),
            c.kinks
        );
        for (e, h) in [(0, 0.0), (1, 0.0), (2, grade * len), (3, grade * len)] {
            for x in &g.edges[e].profile {
                assert!((x - h).abs() < 0.4, "street {e} at {x:.2}, own {h:.2}");
            }
        }
    }
}

/// A connecting street bends faster than its class only as far as its climb
/// needs it: a gentle one bends as every street, a steep one up to 3 % per
/// metre, and only a ramp steeper than its class faster than that.
#[test]
fn a_ramp_bends_as_fast_as_its_climb_needs() {
    let c = RoadClass::Residential;
    let own = crate::profile::change_limit(c);
    assert_eq!(ramp_change(c, 80.0, 70.0, 7.0), own);
    assert_eq!(ramp_change(c, 20.0, 10.0, 0.0), own);
    assert!((ramp_change(c, 20.0, 10.0, 1.0) - 0.015).abs() < 1e-12);
    let steep = ramp_change(c, 78.0, 65.0, 13.0);
    assert!(steep > own && steep < RAMP_CHANGE_FULL, "{steep}");
    assert_eq!(ramp_change(c, 78.0, 65.0, 20.0), RAMP_CHANGE_FULL);
    assert!(ramp_change(c, 20.0, 10.0, 6.0) > RAMP_CHANGE_FULL);
    // More climb never bends slower.
    let k: Vec<f64> = (0..60)
        .map(|h| ramp_change(c, 60.0, 50.0, f64::from(h) * 0.25))
        .collect();
    assert!(k.windows(2).all(|w| w[1] >= w[0] - 1e-12), "{k:?}");
}
