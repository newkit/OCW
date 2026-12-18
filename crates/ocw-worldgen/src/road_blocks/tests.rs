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

/// One `world-builder roads --block-km 8 --contracts DIR` run in the
/// default mode ([`Mode::Auto`]) on `g0`, as the command does it: the cut,
/// the block states and contracts read from `dir`, the solve, the files of
/// the blocks it solved written. The solved graph and the report.
fn auto_run(g0: &RoadGraph, l: Lines, dir: &Path) -> (RoadGraph, LocalReport) {
    let mut g = g0.clone();
    let cut = cut_at_lines(&mut g, &l);
    let mut li = LocalInput::new(l, &cut);
    li.mode = Mode::Auto;
    li.book = ContractBook::read_dir(dir, &l).unwrap_or_default();
    li.states = StateBook::read_dir(dir, &l).unwrap_or_default();
    li.sigs = g.edges.iter().map(|e| edge_signature(&l, e)).collect();
    let r = solve_local(&mut g, &li, 3).local.expect("report");
    let states = StateBook::of_graph(&g, &r.edge_blocks, &li.sigs, &r.written);
    r.book.write_only(dir, &l, &r.written).expect("contracts");
    states.write_blocks(dir, &l, &r.written).expect("states");
    (g, r)
}

/// Every file under `dir` by its relative path.
fn files_of(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p);
            } else {
                let rel = p.strip_prefix(dir).unwrap().to_string_lossy().into_owned();
                out.insert(rel, std::fs::read(&p).unwrap());
            }
        }
    }
    out
}

/// Spec 4.7.5 E1 *First build*: a region with nothing on disk is solved
/// whole – its heights are those of the solve without blocks, bit for bit
/// – and its border contracts and block states are written from that
/// solution; a second run with nothing changed solves nothing and changes
/// no file.
#[test]
fn a_first_build_is_the_whole_solve_and_writes_its_contracts() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let dir = tempfile::tempdir().unwrap();
    let (g, r) = auto_run(&g0, l, dir.path());
    assert_eq!(r.mode, "fresh", "{}", r.summary());
    // The whole solve of the same cut graph, without blocks.
    let mut whole = g0.clone();
    cut_at_lines(&mut whole, &l);
    let plan = synthetic::plan_of(&whole);
    ss::surface_solve(
        &mut whole,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &opts(3),
    );
    let mut max = 0.0f64;
    for (a, b) in g.edges.iter().zip(&whole.edges) {
        assert_eq!(a.profile.len(), b.profile.len());
        for (x, y) in a.profile.iter().zip(&b.profile) {
            max = max.max((x - y).abs());
        }
    }
    assert_eq!(max, 0.0, "the first build is the whole solve");
    // Contracts at the border vertices, states of every block with roads.
    assert!(r.book.by_key.len() > 20, "{}", r.book.by_key.len());
    let files = files_of(dir.path());
    let states = files.keys().filter(|f| f.ends_with(".roads")).count();
    let contracts = files.keys().filter(|f| f.ends_with(".contracts")).count();
    assert_eq!(states, r.written.len());
    assert!(
        contracts >= 9 && contracts <= states,
        "{contracts} of {states}"
    );
    // A contract holds the solved height where it is.
    let adj = g.adjacency();
    let cut = cut_at_lines(&mut g0.clone(), &l);
    for (&v, k) in &cut.keys {
        let c = &r.book.by_key[k];
        let e = adj[v as usize][0];
        let edge = &g.edges[e];
        let h = if edge.from.0 == v {
            edge.profile[0]
        } else {
            *edge.profile.last().unwrap()
        };
        assert!((c.height - h).abs() < 0.0006, "{} vs {h}", c.height);
    }
    // Nothing changed: no block dirty, the same heights, no file changed.
    let (g2, r2) = auto_run(&g0, l, dir.path());
    assert_eq!(r2.mode, "rebuild");
    assert!(r2.dirty.is_empty(), "{:?}", r2.dirty);
    assert!(r2.solved_edges.is_empty());
    assert_eq!(files_of(dir.path()), files);
    for (a, b) in g2.edges.iter().zip(&g.edges) {
        let mm = |p: &[f64]| {
            p.iter()
                .map(|&h| (h * 1000.0).round() as i64)
                .collect::<Vec<_>>()
        };
        assert_eq!(mm(&a.profile), mm(&b.profile), "edge {}", a.id.0);
    }
}

/// Spec 4.7.5 E1 *Dirty blocks*: one road changed (its terrain profile)
/// inside one block: only that block is solved again, against the
/// contracts of its neighbours; every other block's heights and files stay
/// byte for byte, and the changed block still meets its neighbours at the
/// border with no step.
#[test]
fn a_road_changed_rebuilds_only_its_block() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let dir = tempfile::tempdir().unwrap();
    let (g1, r1) = auto_run(&g0, l, dir.path());
    assert_eq!(r1.mode, "fresh");
    let before = files_of(dir.path());
    // A road wholly inside one block, away from its borders (and from any
    // junction surface reaching over a border).
    let inside = |e: &Edge| {
        let b = l.block_of(e.points[0]);
        e.points.iter().all(|&p| {
            l.block_of(p) == b
                && [p[0], p[1]]
                    .iter()
                    .all(|&x| (x.rem_euclid(500.0)).min(500.0 - x.rem_euclid(500.0)) > 120.0)
        })
    };
    let e = g0
        .edges
        .iter()
        .position(inside)
        .expect("a road inside a block");
    let block = l.block_of(g0.edges[e].points[0]);
    let mut changed = g0.clone();
    for (i, h) in changed.edges[e].profile.iter_mut().enumerate() {
        *h += 0.5 * (i as f64 / 3.0).sin();
    }
    let (g2, r2) = auto_run(&changed, l, dir.path());
    assert_eq!(r2.mode, "rebuild", "{}", r2.summary());
    let dirty: Vec<BlockKey> = r2.dirty.iter().map(|d| d.0).collect();
    assert_eq!(dirty, [block], "{:?}", r2.dirty);
    assert_eq!(r2.dirty[0].1, "changed");
    assert_eq!(r2.written, [block].into());
    assert!(r2.restored_edges > 0);
    // Every other block's files byte for byte; that block's state changed.
    let after = files_of(dir.path());
    // The changed block's files: its state and its contracts.
    let stem = StateBook::block_file(dir.path(), &l, block)
        .with_extension("")
        .strip_prefix(dir.path())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let own =
        |f: &str| f.strip_suffix(".roads").or(f.strip_suffix(".contracts")) == Some(stem.as_str());
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (f, bytes) in &before {
        if own(f) {
            if f.ends_with(".roads") {
                assert_ne!(&after[f], bytes, "{f}: the changed block's state");
            }
        } else {
            assert_eq!(&after[f], bytes, "{f} kept");
        }
    }
    // The other blocks' heights (to the mm, as stored) are those of the
    // first build; the changed block meets them at every cut vertex.
    let mut cut_graph = g0.clone();
    let cut = cut_at_lines(&mut cut_graph, &l);
    let mm = |p: &[f64]| {
        p.iter()
            .map(|&h| (h * 1000.0).round() as i64)
            .collect::<Vec<_>>()
    };
    for (i, (a, b)) in g2.edges.iter().zip(&g1.edges).enumerate() {
        if r2.edge_blocks[i] != block {
            assert_eq!(mm(&a.profile), mm(&b.profile), "edge {} moved", a.id.0);
        }
    }
    let adj = g2.adjacency();
    for &v in cut.keys.keys() {
        let es = &adj[v as usize];
        let h = |e: usize| {
            let edge = &g2.edges[e];
            if edge.from.0 == v {
                edge.profile[0]
            } else {
                *edge.profile.last().unwrap()
            }
        };
        assert!((h(es[0]) - h(es[1])).abs() < 0.002, "a step at {v}");
    }
}
