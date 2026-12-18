//! Tests of the block-local road graph (spec 4.7.5 E1, 11.4).

use super::*;
use crate::surface_solve::{self as ss, Inputs, Options, synthetic};
use ocw_world::graph::{Oneway, RoadClass};

fn lines(block_m: f64) -> Lines {
    Lines {
        zone: None,
        e0: 0.0,
        n0: 0.0,
        block_m,
    }
}

fn road(
    id: u64,
    from: u32,
    to: u32,
    points: Vec<[f64; 2]>,
    class: RoadClass,
    h: impl Fn([f64; 2]) -> f64,
) -> Edge {
    let pts = crate::profile::resample(&points, PROFILE_STEP_M);
    Edge {
        id: EdgeId(id),
        from: VertexId(from),
        to: VertexId(to),
        profile: pts.iter().map(|&p| h(p)).collect(),
        points,
        class,
        name: None,
        width_m: 5.0,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        osm_way: id as i64,
        bike: ocw_world::graph::BikeAccess::Open,
    }
}

/// A hilly road from x = −300 to x = 300 (one edge crossing x = 0).
fn crossing_road(class: RoadClass) -> RoadGraph {
    let pts = vec![
        [-300.0, 110.0],
        [-100.0, 130.0],
        [100.0, 80.0],
        [300.0, 105.0],
    ];
    let h = |p: [f64; 2]| 200.0 + 12.0 * (p[0] / 90.0).sin() + 0.02 * p[0];
    RoadGraph {
        vertices: vec![pts[0], pts[3]],
        edges: vec![road(7, 0, 1, pts, class, h)],
        boundary_vertices: Default::default(),
    }
}

fn opts(threads: usize) -> Options {
    Options {
        threads,
        ..Options::default()
    }
}

fn solve_local(g: &mut RoadGraph, li: &LocalInput, threads: usize) -> ss::Stats {
    solve_local_with(g, li, opts(threads))
}

fn solve_local_with(g: &mut RoadGraph, li: &LocalInput, opt: Options) -> ss::Stats {
    let plan = synthetic::plan_of(g);
    let inputs = Inputs {
        plan: Some(&plan),
        local: Some(li),
        ..Default::default()
    };
    ss::surface_solve(g, &inputs, &opt)
}

/// Grade of `e` leaving `v`, to its first sample at least 2.5 m away (the
/// base of a contract's grade), and that distance.
fn grade_step(g: &RoadGraph, e: usize, v: u32) -> (f64, f64) {
    let edge = &g.edges[e];
    let p = &edge.profile;
    let (n, len) = (p.len(), edge.length_m());
    let arc = |i: usize| {
        if i + 1 == n {
            len
        } else {
            (i as f64 * PROFILE_STEP_M).min(len)
        }
    };
    let from = edge.from.0 == v;
    let at = |k: usize| if from { k } else { n - 1 - k };
    let d = |k: usize| if from { arc(k) } else { len - arc(n - 1 - k) };
    let mut k = 1;
    while k + 1 < n && d(k) < 2.5 {
        k += 1;
    }
    let ds = d(k).max(1e-9);
    ((p[at(k)] - p[at(0)]) / ds, ds)
}

fn grade_out(g: &RoadGraph, e: usize, v: u32) -> f64 {
    grade_step(g, e, v).0
}

/// At every cut vertex: one height, and the grade continues across – the
/// kink over the shorter first step at most `tol_m` (the solve's 1 cm),
/// or `tol_m` + [`RELAX_M`] where the contract was relaxed; inside a pair
/// solved together (`joint`) only the height.
fn assert_meets(
    g: &RoadGraph,
    cut: &Cut,
    relaxed: &BTreeSet<u64>,
    joint: &BTreeSet<u64>,
    tol_m: f64,
) {
    let adj = g.adjacency();
    assert!(!cut.keys.is_empty());
    for (&v, key) in &cut.keys {
        let es = &adj[v as usize];
        assert_eq!(es.len(), 2, "a cut vertex joins two pieces");
        let h = |e: usize| {
            let edge = &g.edges[e];
            if edge.from.0 == v {
                edge.profile[0]
            } else {
                *edge.profile.last().expect("profile")
            }
        };
        assert_eq!(h(es[0]), h(es[1]), "step at cut vertex {v}");
        // Leaving one way is arriving the other: the grades add to 0.
        if joint.contains(key) {
            continue;
        }
        let (a, b) = (grade_step(g, es[0], v), grade_step(g, es[1], v));
        let kink = (a.0 + b.0).abs() * a.1.min(b.1);
        let allowed = tol_m + if relaxed.contains(key) { RELAX_M } else { 0.0 };
        assert!(
            kink <= allowed,
            "grade kink {:.4} ({kink:.3} m over {:.1} m) at cut vertex {v}",
            a.0 + b.0,
            a.1.min(b.1)
        );
    }
}

#[test]
fn cut_vertices_are_identical_from_both_sides_and_from_any_box() {
    let g0 = crossing_road(RoadClass::Tertiary);
    let mut a = g0.clone();
    let ca = cut_at_lines(&mut a, &lines(500.0));
    // The same road in a build whose false origin lies 3 km east and 2 km
    // north (another box): local metres shifted by whole kilometres.
    let mut b = g0.clone();
    for p in b.vertices.iter_mut() {
        *p = [p[0] - 3000.0, p[1] + 2000.0];
    }
    for e in b.edges.iter_mut() {
        for p in e.points.iter_mut() {
            *p = [p[0] - 3000.0, p[1] + 2000.0];
        }
    }
    let lb = Lines {
        e0: 3000.0,
        n0: 2000.0,
        ..lines(500.0)
    };
    let cb = cut_at_lines(&mut b, &lb);
    assert_eq!(a.edges.len(), 2);
    assert_eq!(ca.keys.len(), 1);
    let ka: Vec<u64> = ca.keys.values().copied().collect();
    let kb: Vec<u64> = cb.keys.values().copied().collect();
    assert_eq!(ka, kb, "the same keys from both builds");
    assert!(ka[0] & KEY_FLAG != 0);
    let (&v, _) = ca.keys.iter().next().expect("cut");
    // Exactly on the line, and both pieces end there.
    assert_eq!(a.vertices[v as usize][0], 0.0);
    assert_eq!(a.edges[0].to.0, v);
    assert_eq!(a.edges[1].from.0, v);
    assert_eq!(lines(500.0).block_of(a.edges[0].points[1]), (0, -1));
    assert_eq!(lines(500.0).block_of(a.edges[1].points[1]), (0, 0));
    // A second cut finds nothing more (the grid's 16 km cut neither).
    let mut again = a.clone();
    assert_eq!(cut_at_lines(&mut again, &lines(500.0)).edges_cut(), 0);
    assert_eq!(again.edges, a.edges);
    // The profile pieces continue the edge's.
    let whole = &g0.edges[0];
    let (piece, arc) = ca.remap(0, 350.0);
    assert_eq!(piece, 1);
    let start = 350.0 - arc;
    assert_eq!(ca.pieces[&0][1], (1, start));
    let d = (a.edges[1].profile[3] - whole.height_at(start + 15.0).unwrap()).abs();
    assert!(d < 1e-9, "{d}");
}

#[test]
fn roads_across_block_lines_meet_with_no_step_and_continuous_grade() {
    let (mut g, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let cut = cut_at_lines(&mut g, &l);
    assert!(cut.keys.len() > 20, "{}", cut.keys.len());
    let li = LocalInput::new(l, &cut);
    let st = solve_local(&mut g, &li, 1);
    let r = st.local.clone().expect("local report");
    assert!(r.blocks >= 16, "{}", r.blocks);
    assert!(r.pinned_run > 20, "{}", r.summary());
    assert!(r.failed_disk.is_empty());
    // Every road a block's solve held: no step, the grade carried on.
    // A pair solved together meets as one solve does (its curvature rows
    // across the line, which may give way); every other border holds its
    // contract.
    assert!(r.joint.len() <= 2, "{}", r.summary());
    let adj = g.adjacency();
    let mid = |e: usize| {
        let edge = &g.edges[e];
        l.block_of(ss::point_along(&edge.points, edge.length_m() / 2.0))
    };
    let relaxed: BTreeSet<u64> = r.relaxed.iter().map(|x| x.0).collect();
    let mut joint = BTreeSet::new();
    for (v, k) in &cut.keys {
        let es = &adj[*v as usize];
        let pair = (mid(es[0]).min(mid(es[1])), mid(es[0]).max(mid(es[1])));
        if r.joint.contains(&pair) {
            joint.insert(*k);
        }
    }
    assert!(joint.len() <= 8, "{joint:?}");
    assert_meets(&g, &cut, &relaxed, &joint, 0.012);
    assert!(
        r.height_residual_max_m <= RELAX_M + 0.011,
        "{}",
        r.summary()
    );
}

#[test]
fn a_block_built_later_meets_its_published_neighbour() {
    let mut g = crossing_road(RoadClass::Tertiary);
    let l = lines(500.0);
    let cut = cut_at_lines(&mut g, &l);
    let (west, east) = ((0, -1), (0, 0));
    // Build 1: the west block alone, its contracts written.
    let mut li = LocalInput::new(l, &cut);
    li.only = Some([west].into());
    let mut g1 = g.clone();
    let r1 = solve_local(&mut g1, &li, 1).local.expect("report");
    assert_eq!(r1.book.by_key.len(), 1);
    assert_eq!(r1.new_crossings.len(), 1, "the east is not built yet");
    let text = r1.book.block_text(&l, west);
    // Build 2, later: the east block alone with the published contracts.
    let mut book = ContractBook::default();
    book.parse_block(&l, &text).expect("contracts");
    assert_eq!(book, r1.book);
    let mut li2 = LocalInput::new(l, &cut);
    li2.only = Some([east].into());
    li2.book = book;
    let mut g2 = g.clone();
    let r2 = solve_local(&mut g2, &li2, 1).local.expect("report");
    assert_eq!(r2.pinned_disk, 1, "{}", r2.summary());
    assert!(
        r2.relaxed.is_empty() && r2.failed_disk.is_empty(),
        "{}",
        r2.summary()
    );
    // The two builds put together, as a rider rides them.
    let mut joined = g1.clone();
    joined.edges[1] = g2.edges[1].clone();
    assert_meets(&joined, &cut, &BTreeSet::new(), &BTreeSet::new(), 0.012);
    // The rider's layer: the riding line across the border (every 5 m)
    // has no height jump and its grade changes smoothly.
    let pts = crate::route::path_points(&joined, &[(0, true), (1, true)]);
    let grades: Vec<f64> = pts
        .windows(2)
        .map(|w| {
            let d = (w[1][0] - w[0][0]).hypot(w[1][2] - w[0][2]).max(1e-9);
            (w[1][1] - w[0][1]) / d
        })
        .collect();
    for g in &grades {
        assert!(g.abs() < 0.25, "a jump in the riding line: grade {g}");
    }
    let near = |x: f64| x.abs() < 30.0;
    for (k, w) in grades.windows(2).enumerate() {
        if near(pts[k + 1][0]) {
            assert!(
                (w[1] - w[0]).abs() < 0.02,
                "grade kink {} → {} at x {}",
                w[0],
                w[1],
                pts[k + 1][0]
            );
        }
    }
    // Build 3: the west block rebuilt alone against its own published
    // contract (the east follows it): it holds its side of it.
    let mut li3 = LocalInput::new(l, &cut);
    li3.only = Some([west].into());
    li3.book = r1.book.clone();
    let mut g3 = g.clone();
    let r3 = solve_local(&mut g3, &li3, 1).local.expect("report");
    assert_eq!(r3.pinned_disk, 1, "{}", r3.summary());
    let mut again = g2.clone();
    again.edges[0] = g3.edges[0].clone();
    assert_meets(&again, &cut, &BTreeSet::new(), &BTreeSet::new(), 0.012);
}

#[test]
fn a_contract_that_cannot_hold_is_relaxed_then_solved_jointly() {
    // A track climbing 24 % meets a primary road (16 % at most) at a
    // vertex on the line: the primary cannot take the track's grade.
    let v = vec![[-200.0, 0.0], [0.0, 0.0], [200.0, 0.0]];
    let mut g = RoadGraph {
        vertices: v.clone(),
        edges: vec![
            road(1, 0, 1, vec![v[0], v[1]], RoadClass::Track, |p| {
                100.0 + 0.24 * (p[0] + 200.0)
            }),
            road(2, 1, 2, vec![v[1], v[2]], RoadClass::Primary, |_| 148.0),
        ],
        boundary_vertices: Default::default(),
    };
    let l = lines(500.0);
    let cut = cut_at_lines(&mut g, &l);
    assert_eq!(cut.edges_cut(), 0);
    let li = LocalInput::new(l, &cut);
    // With its context ring the west block sees the primary ahead and sets
    // a contract it can take.
    let mut gr = g.clone();
    let r = solve_local(&mut gr, &li, 1).local.expect("report");
    assert!(
        r.relaxed.is_empty() && r.joint.is_empty(),
        "{}",
        r.summary()
    );
    assert!(grade_out(&gr, 1, 1).abs() < 0.17);
    // Without it (ring 0) the track's own grade is the contract.
    let mut gl = g.clone();
    let blind = Options {
        ring_m: 0.0,
        ..opts(1)
    };
    let r = solve_local_with(&mut gl, &li, blind).local.expect("report");
    assert_eq!(r.border_vertices, 1);
    assert_eq!(r.relaxed.len(), 1, "{}", r.summary());
    assert_eq!(r.joint, vec![((0, -1), (0, 0))], "{}", r.summary());
    // Solved together, the two roads meet with one height and a grade the
    // primary can take.
    assert_eq!(gl.edges[0].profile.last(), gl.edges[1].profile.first());
    let gp = grade_out(&gl, 1, 1);
    assert!(gp.abs() < 0.17, "{gp}");
    // From disk, the same failure is reported for the neighbour's rebuild.
    let mut west = LocalInput::new(l, &cut);
    west.only = Some([(0, -1)].into());
    let mut g1 = g.clone();
    let book = solve_local(&mut g1, &west, 1).local.expect("west").book;
    let mut east = LocalInput::new(l, &cut);
    east.only = Some([(0, 0)].into());
    east.book = book;
    let mut g2 = g.clone();
    let r2 = solve_local(&mut g2, &east, 1).local.expect("east");
    assert_eq!(r2.failed_disk.len(), 1, "{}", r2.summary());
    assert!(r2.joint.is_empty());
    // Relaxed, the shared height still holds (the step is absorbed in the
    // first 5 m of the follower).
    assert_eq!(
        g2.edges[1].profile[0],
        g1.edges[0].profile.last().copied().unwrap()
    );
}

#[test]
fn a_small_mismatch_is_relaxed_within_5_cm() {
    let mut g = crossing_road(RoadClass::Primary);
    let l = lines(500.0);
    let cut = cut_at_lines(&mut g, &l);
    let mut west = LocalInput::new(l, &cut);
    west.only = Some([(0, -1)].into());
    let mut g1 = g.clone();
    let mut book = solve_local(&mut g1, &west, 1).local.expect("west").book;
    // A contract from an older build whose grade (16.5 %) is a little
    // steeper than a primary may be (15 % + 1 %): 2.5 cm too much over
    // the first 5 m – it holds once relaxed.
    for c in book.by_key.values_mut() {
        c.grade = Some(0.165);
    }
    let mut east = LocalInput::new(l, &cut);
    east.only = Some([(0, 0)].into());
    east.book = book;
    let mut g2 = g.clone();
    let r = solve_local(&mut g2, &east, 1).local.expect("east");
    assert_eq!(r.pinned_disk, 1);
    assert_eq!(r.relaxed.len(), 1, "{}", r.summary());
    assert!(r.failed_disk.is_empty(), "{}", r.summary());
    assert!(r.grade_residual_max_m <= RELAX_M + 0.011, "{}", r.summary());
}

#[test]
fn the_local_solve_gives_the_same_bits_for_any_thread_count() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 9);
    let l = lines(500.0);
    let run = |threads: usize| {
        let mut g = g0.clone();
        let cut = cut_at_lines(&mut g, &l);
        let li = LocalInput::new(l, &cut);
        let r = solve_local(&mut g, &li, threads).local.expect("report");
        let text: String = r
            .book
            .blocks()
            .iter()
            .map(|&b| r.book.block_text(&l, b))
            .collect();
        let mut bytes = Vec::new();
        ocw_world::package::write_graph(&g, &mut bytes);
        (bytes, text)
    };
    let a = run(1);
    assert_eq!(a, run(1), "same input, same bytes");
    for t in [2, 5] {
        assert_eq!(a, run(t), "{t} threads");
    }
}

#[test]
fn contract_files_round_trip_and_carry_the_absolute_position() {
    let l = Lines {
        zone: UtmZone::parse("32N"),
        e0: 455_000.0,
        n0: 5_405_000.0,
        block_m: BLOCK_M,
    };
    assert_eq!(l.name(l.block_of([1500.0, 100.0])), "32N/456/5400/8");
    assert_eq!(l.parse("32N/456/5400/8"), Some(l.block_of([1500.0, 100.0])));
    assert_eq!(l.parse("32N/456/5400/16"), None);
    let b = l.block_of([1500.0, 100.0]);
    let mut book = ContractBook::default();
    book.by_key.insert(
        KEY_FLAG | 5,
        Contract {
            key: KEY_FLAG | 5,
            at: [456_000.0, 5_404_321.123],
            height: 412.345,
            grade: Some(-0.031_25),
            set_by: b,
        },
    );
    let dir = std::env::temp_dir().join(format!("ocw-contracts-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(book.write_blocks(&dir, &l).expect("write"), 1);
    assert!(ContractBook::block_file(&dir, &l, b).ends_with("32N/456_5400_8.contracts"));
    let back = ContractBook::read_dir(&dir, &l).expect("read");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(back, book);
}

#[test]
fn an_edge_id_clash_is_resalted_the_same_way_in_every_build() {
    let l = lines(8000.0);
    let mk = |order_swapped: bool| {
        let a = road(
            42,
            0,
            1,
            vec![[0.0, 0.0], [100.0, 0.0]],
            RoadClass::Residential,
            |_| 0.0,
        );
        let mut b = road(
            42,
            2,
            3,
            vec![[0.0, -50.0], [100.0, -50.0]],
            RoadClass::Residential,
            |_| 0.0,
        );
        b.osm_way = 99;
        let edges = if order_swapped {
            vec![b, a]
        } else {
            vec![a, b]
        };
        RoadGraph {
            vertices: vec![[0.0, 0.0], [100.0, 0.0], [0.0, -50.0], [100.0, -50.0]],
            edges,
            boundary_vertices: Default::default(),
        }
    };
    let ids = |g: &RoadGraph| -> BTreeMap<i64, u64> {
        g.edges.iter().map(|e| (e.osm_way, e.id.0)).collect()
    };
    let mut g1 = mk(false);
    let mut ix = IdIndex::default();
    let (r1, changed) = check_ids(&mut g1, &l, &mut ix);
    assert_eq!(r1.resalted.len(), 1);
    assert_eq!(changed.len(), 1);
    let resalted = ids(&g1);
    assert_ne!(resalted[&42], resalted[&99]);
    // The edges in another order: the same ids.
    let mut g2 = mk(true);
    check_ids(&mut g2, &l, &mut IdIndex::default());
    assert_eq!(ids(&g2), resalted);
    // A later build with only the re-salted road, against the index: it
    // gets the same id again, and the index does not change.
    let mut g3 = mk(false);
    g3.edges.remove(0);
    g3.edges[0].from = VertexId(0);
    g3.edges[0].to = VertexId(1);
    let (r3, changed3) = check_ids(&mut g3, &l, &mut ix);
    assert_eq!(g3.edges[0].id.0, resalted[&99]);
    assert_eq!(r3.resalted.len(), 1);
    assert!(changed3.is_empty());
    // The index survives its files.
    let dir = std::env::temp_dir().join(format!("ocw-ids-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    ix.write_squares(&dir, &changed).expect("write");
    let back = IdIndex::read_dir(&dir).expect("read");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(back, ix);
}
