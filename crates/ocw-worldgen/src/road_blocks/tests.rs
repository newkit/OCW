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

/// The reference: `g` solved whole, uncut, without blocks (as `roads`
/// without `--block-km`).
fn whole(g0: &RoadGraph) -> RoadGraph {
    let mut g = g0.clone();
    let plan = synthetic::plan_of(&g);
    ss::surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &opts(1),
    );
    g
}

/// How a test run solves its blocks.
#[derive(Clone)]
struct Run {
    mode: Mode,
    only: Option<BTreeSet<BlockKey>>,
    threads: usize,
    margin_m: f64,
}

impl Run {
    fn auto() -> Self {
        Self {
            mode: Mode::Auto,
            only: None,
            threads: 3,
            margin_m: MARGIN_M,
        }
    }

    fn local() -> Self {
        Self {
            mode: Mode::Local,
            ..Self::auto()
        }
    }

    fn only(blocks: &[BlockKey]) -> Self {
        Self {
            only: Some(blocks.iter().copied().collect()),
            ..Self::local()
        }
    }
}

/// One `world-builder roads --block-km 8` run as the command makes it:
/// the cut planned, the block states and contracts read from `dir`, the
/// uncut graph solved, the solved graph cut, the files of the blocks it
/// solved written. The cut graph, the report and the cut.
fn run(g0: &RoadGraph, l: Lines, how: &Run, dir: Option<&Path>) -> (RoadGraph, LocalReport, Cut) {
    let mut g = g0.clone();
    let mut li = LocalInput::new(l, &g);
    li.mode = how.mode;
    li.only = how.only.clone();
    li.margin_m = how.margin_m;
    if let Some(d) = dir {
        li.book = ContractBook::read_dir(d, &l).unwrap_or_default();
        li.states = StateBook::read_dir(d, &l).unwrap_or_default();
    }
    let plan = synthetic::plan_of(&g);
    let st = ss::surface_solve(
        &mut g,
        &Inputs {
            plan: Some(&plan),
            local: Some(&li),
            ..Default::default()
        },
        &opts(how.threads),
    );
    let mut r = st.local.expect("local report");
    let cut = cut_solved(&mut g, &li, &mut r);
    if let Some(d) = dir {
        let states = StateBook::of_graph(&g, &r.edge_blocks, &li.cut.sigs(), &r.written);
        r.book.write_only(d, &l, &r.written).expect("contracts");
        states.write_blocks(d, &l, &r.written).expect("states");
    }
    (g, r, cut)
}

/// The pieces of edge `id` in a cut graph, in order (the edge itself if
/// whole).
fn pieces_of(g: &RoadGraph, id: EdgeId) -> Vec<usize> {
    let by_id: BTreeMap<u64, usize> = g
        .edges
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.0, i))
        .collect();
    if let Some(&i) = by_id.get(&id.0) {
        return vec![i];
    }
    (0u16..)
        .map_while(|k| by_id.get(&piece_id(id, k).0).copied())
        .collect()
}

/// The largest height difference of the cut graph `g` from the uncut
/// `reference` at every profile sample of every piece (the reference
/// read where the sample lies along the uncut road), and where: the
/// pieces' heights are the uncut road's, sampled again every 5 m from
/// each cut point.
fn max_diff(reference: &RoadGraph, g: &RoadGraph) -> (f64, [f64; 2]) {
    let mut worst = (0.0f64, [0.0; 2]);
    for e in &reference.edges {
        let mut start = 0.0;
        for i in pieces_of(g, e.id) {
            let piece = &g.edges[i];
            let (n, len) = (piece.profile.len(), piece.length_m());
            for (k, &h) in piece.profile.iter().enumerate() {
                let arc = if k + 1 == n {
                    len
                } else {
                    (k as f64 * PROFILE_STEP_M).min(len)
                };
                let d = (e.height_at(start + arc).expect("profile") - h).abs();
                if d > worst.0 {
                    worst = (d, ss::point_along(&e.points, start + arc));
                }
            }
            start += len;
        }
    }
    worst
}

/// At every cut vertex: one height (both pieces end there at the same
/// millimetre).
fn assert_no_step(g: &RoadGraph, cut: &Cut) {
    let adj = g.adjacency();
    assert!(!cut.keys.is_empty());
    for &v in cut.keys.keys() {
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
    }
}

/// A made-up region for Q3 (b): a tertiary road crossing four block lines
/// (x = −1000, −500, 0, 500 and 1000 m), a hill of 18 m right beside the
/// line at x = 500 (its top 30 m from it), and a junction 5 m from the
/// line at x = −500 with a residential road that crosses the line at
/// z = 500.
fn hill_region() -> RoadGraph {
    let h = |p: [f64; 2]| {
        let (dx, dz) = (p[0] - 470.0, p[1] - 95.0);
        200.0
            + 0.03 * p[0]
            + 18.0 * (-(dx * dx + dz * dz) / (2.0 * 70.0 * 70.0)).exp()
            + 6.0 * (p[1] / 80.0).sin()
    };
    // The main road is split into ways (as OSM splits it), so the blocks
    // solve it in several parts.
    let v = vec![
        [-1200.0, 100.0],
        [-505.0, 120.0],
        [1200.0, 90.0],
        [-480.0, 700.0],
        [-250.0, 150.0],
        [300.0, 130.0],
        [800.0, 60.0],
    ];
    let t = RoadClass::Tertiary;
    let edges = vec![
        road(
            11,
            0,
            1,
            vec![v[0], [-900.0, 140.0], [-700.0, 90.0], v[1]],
            t,
            h,
        ),
        road(12, 1, 4, vec![v[1], v[4]], t, h),
        road(14, 4, 5, vec![v[4], [10.0, 70.0], v[5]], t, h),
        road(
            15,
            5,
            6,
            vec![v[5], [480.0, 96.0], [520.0, 94.0], v[6]],
            t,
            h,
        ),
        road(16, 6, 2, vec![v[6], [1010.0, 120.0], v[2]], t, h),
        road(
            13,
            1,
            3,
            vec![v[1], [-470.0, 400.0], [-500.0, 520.0], v[3]],
            RoadClass::Residential,
            h,
        ),
    ];
    RoadGraph {
        vertices: v,
        edges,
        boundary_vertices: Default::default(),
    }
}

/// Spec 4.7.5 E1 Q3 (b): the solve sees no difference at a cut point. A
/// first build (whole) and the block-by-block solve both equal the region
/// solved without the cuts within a few centimetres everywhere – also by
/// the hill beside a line and the junction 5 m from one – with no step at
/// any cut vertex, and the contracts at the cut points are the road's own
/// heights.
#[test]
fn a_build_equals_the_road_solved_without_the_cuts() {
    let g0 = hill_region();
    let l = lines(500.0);
    let reference = whole(&g0);
    // A first build (nothing on disk): solved whole, then cut.
    let dir = tempfile::tempdir().unwrap();
    let (g1, r1, cut) = run(&g0, l, &Run::auto(), Some(dir.path()));
    assert_eq!(r1.mode, "fresh", "{}", r1.summary());
    assert!(cut.edges_cut() >= 3 && cut.keys.len() >= 6, "{cut:?}");
    let (d1, at1) = max_diff(&reference, &g1);
    assert!(
        d1 < 0.002,
        "first build {d1:.4} m off the uncut solve at {at1:?}"
    );
    assert_no_step(&g1, &cut);
    // The contracts at the cut points: the uncut road's heights there.
    for (&e, list) in &cut.pieces {
        let id = g0.edges[e].id;
        for (k, &(piece, start)) in list.iter().enumerate().skip(1) {
            let v = g1.edges[piece].from.0;
            let key = cut.keys[&v];
            let c = &r1.book.by_key[&key];
            let h = reference.edges[e].height_at(start).unwrap();
            assert!(
                (c.height - h).abs() < 0.002,
                "contract {k} of road {}: {} against the road's {h}",
                id.0,
                c.height
            );
        }
    }
    // Block by block (each 500 m block with its margin): the same road.
    let (g2, r2, cut2) = run(&g0, l, &Run::local(), None);
    assert_eq!(r2.mode, "local");
    assert!(r2.block_solves >= 4, "{}", r2.summary());
    let (d2, at2) = max_diff(&reference, &g2);
    assert!(
        d2 < 0.03,
        "block by block {d2:.4} m off the uncut solve at {at2:?}"
    );
    assert_no_step(&g2, &cut2);
    // Without a margin the blocks still meet, but the road near a line is
    // no longer the whole road's (what the margin is for).
    let blind = Run {
        margin_m: 0.0,
        ..Run::local()
    };
    let (g3, _, cut3) = run(&g0, l, &blind, None);
    assert_no_step(&g3, &cut3);
    let (d3, _) = max_diff(&reference, &g3);
    assert!(d3 >= d2, "no margin {d3:.4} m, margin {d2:.4} m");
}

/// The block-by-block solve of a whole network (24 blocks of 500 m, every
/// junction with a surface) equals its whole solve within centimetres,
/// and gives the same bytes for any number of threads.
#[test]
fn the_block_by_block_solve_of_a_network_is_the_whole_solve() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let reference = whole(&g0);
    let (g1, r1, cut) = run(&g0, l, &Run::local(), None);
    assert!(r1.block_solves >= 16, "{}", r1.summary());
    assert!(cut.keys.len() > 20, "{}", cut.keys.len());
    let (d, at) = max_diff(&reference, &g1);
    // Within 3 cm while the grade limits (20 % on the synthetic network's
    // residential roads) held most roads; with 30 % and no limit on paths
    // and tracks (spec 4.3 *Grade limits*) the softer rows carry a block's
    // order further: 10.6 cm on one residential road (the cut itself
    // without a step, below).
    assert!(d < 0.12, "{d:.4} m off the whole solve at {at:?}");
    assert_no_step(&g1, &cut);
    let bytes = |g: &RoadGraph, r: &LocalReport| {
        let mut b = Vec::new();
        ocw_world::package::write_graph(g, &mut b);
        let text: String = r
            .book
            .blocks()
            .iter()
            .map(|&k| r.book.block_text(&l, k))
            .collect();
        (b, text)
    };
    let a = bytes(&g1, &r1);
    for threads in [1, 2, 5] {
        let (g, r, _) = run(
            &g0,
            l,
            &Run {
                threads,
                ..Run::local()
            },
            None,
        );
        assert_eq!(bytes(&g, &r), a, "{threads} threads");
    }
}

#[test]
fn a_block_built_later_holds_its_published_neighbour() {
    let g0 = crossing_road(RoadClass::Tertiary);
    let l = lines(500.0);
    let (west, east) = ((0, -1), (0, 0));
    let dir = tempfile::tempdir().unwrap();
    // Build 1: the west block alone, its states and contracts written.
    let (g1, r1, cut) = run(&g0, l, &Run::only(&[west]), Some(dir.path()));
    assert_eq!(r1.written, [west].into());
    assert_eq!(r1.held_nodes, 0, "nothing on disk to hold");
    assert_eq!(r1.new_crossings.len(), 1, "the east is not built yet");
    // Build 2, later: the east block alone, the west's stored roads held
    // where they reach into its margin.
    let (g2, r2, _) = run(&g0, l, &Run::only(&[east]), Some(dir.path()));
    assert!(r2.held_nodes > 10, "{}", r2.summary());
    assert_eq!(r2.border_relaxed, 0, "{}", r2.summary());
    assert!(r2.restored_edges >= 1);
    // The two builds put together, as a rider rides them: the west's
    // heights byte for byte, no step at the line, the whole road's heights.
    assert_eq!(g2.edges[0].profile, g1.edges[0].profile);
    let mut joined = g1.clone();
    joined.edges[1] = g2.edges[1].clone();
    assert_no_step(&joined, &cut);
    let (d, at) = max_diff(&whole(&g0), &joined);
    assert!(d < 0.03, "{d:.4} m off the whole road at {at:?}");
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
    for (k, w) in grades.windows(2).enumerate() {
        if pts[k + 1][0].abs() < 30.0 {
            assert!(
                (w[1] - w[0]).abs() < 0.02,
                "grade kink {} → {} at x {}",
                w[0],
                w[1],
                pts[k + 1][0]
            );
        }
    }
    // Build 3: the west rebuilt alone holds the east's stored road.
    let (g3, r3, _) = run(&g0, l, &Run::only(&[west]), Some(dir.path()));
    assert!(r3.held_nodes > 10, "{}", r3.summary());
    assert_eq!(g3.edges[1].profile, g2.edges[1].profile);
    let mut again = g2.clone();
    again.edges[0] = g3.edges[0].clone();
    assert_no_step(&again, &cut);
}

/// A rebuild whose changed road cannot meet its kept neighbours within
/// its limits (a road between two vertices on a line, shortened from
/// 300 m to 45 m between held heights) gives way and says so: the
/// neighbour should be rebuilt with it. The kept heights stay.
#[test]
fn a_rebuild_that_cannot_meet_its_kept_neighbours_says_so() {
    let mk = |bend: f64| {
        let v = vec![[0.0, 0.0], [0.0, 40.0], [200.0, 0.0], [200.0, 40.0]];
        let h = |p: [f64; 2]| 100.0 + 0.5 * p[1] - 0.05 * p[0];
        RoadGraph {
            vertices: v.clone(),
            edges: vec![
                road(
                    1,
                    0,
                    1,
                    vec![v[0], [-bend, 20.0], v[1]],
                    RoadClass::Residential,
                    h,
                ),
                road(2, 0, 2, vec![v[0], v[2]], RoadClass::Primary, h),
                road(3, 1, 3, vec![v[1], v[3]], RoadClass::Primary, h),
            ],
            boundary_vertices: Default::default(),
        }
    };
    let l = lines(500.0);
    let dir = tempfile::tempdir().unwrap();
    let (g1, r1, _) = run(&mk(150.0), l, &Run::auto(), Some(dir.path()));
    assert_eq!(r1.mode, "fresh");
    let (g2, r2, _) = run(&mk(10.0), l, &Run::auto(), Some(dir.path()));
    assert_eq!(r2.mode, "rebuild");
    assert_eq!(r2.dirty, vec![((0, -1), "changed")], "{:?}", r2.dirty);
    assert!(r2.border_relaxed > 0, "{}", r2.summary());
    // The kept roads (east) and the shared vertices keep their heights.
    assert_eq!(g2.edges[1].profile, g1.edges[1].profile);
    assert_eq!(g2.edges[2].profile, g1.edges[2].profile);
    assert_eq!(g2.edges[0].profile[0], g1.edges[1].profile[0]);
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
/// whole – its heights are those of the solve without blocks – and its
/// border contracts and block states are written from that solution; a
/// second run with nothing changed solves nothing and changes no file.
#[test]
fn a_first_build_is_the_whole_solve_and_writes_its_contracts() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let dir = tempfile::tempdir().unwrap();
    let (g, r, cut) = run(&g0, l, &Run::auto(), Some(dir.path()));
    assert_eq!(r.mode, "fresh", "{}", r.summary());
    let (d, at) = max_diff(&whole(&g0), &g);
    assert!(
        d < 0.002,
        "the first build is the whole solve: {d:.4} m at {at:?}"
    );
    assert_no_step(&g, &cut);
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
    // A contract holds the road's height where it is.
    let adj = g.adjacency();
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
    let (g2, r2, _) = run(&g0, l, &Run::auto(), Some(dir.path()));
    assert_eq!(r2.mode, "rebuild");
    assert!(r2.dirty.is_empty(), "{:?}", r2.dirty);
    assert!(r2.solved_edges.is_empty());
    assert_eq!(r2.block_solves, 0);
    assert_eq!(files_of(dir.path()), files);
    for (a, b) in g2.edges.iter().zip(&g.edges) {
        assert_eq!(a.profile, b.profile, "edge {}", a.id.0);
    }
}

/// Spec 4.7.5 E1 *Dirty blocks*: one road changed (its terrain profile)
/// inside one block: only that block is solved again, holding its
/// neighbours' stored roads; every other block's heights and files stay
/// byte for byte, the changed block meets its neighbours with no step,
/// and the rebuild matches a first build of the changed region within
/// centimetres.
#[test]
fn a_road_changed_rebuilds_only_its_block() {
    let (g0, _) = synthetic::network(14, 14, 150.0, 5);
    let l = lines(500.0);
    let dir = tempfile::tempdir().unwrap();
    let (g1, r1, _) = run(&g0, l, &Run::auto(), Some(dir.path()));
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
    let (g2, r2, cut) = run(&changed, l, &Run::auto(), Some(dir.path()));
    assert_eq!(r2.mode, "rebuild", "{}", r2.summary());
    // Its block, and the blocks of junction surfaces reaching into it
    // (Q2 (a)).
    let dirty: BTreeSet<BlockKey> = r2.dirty.iter().map(|d| d.0).collect();
    for &(b, why) in &r2.dirty {
        assert_eq!(
            why,
            if b == block { "changed" } else { "surface" },
            "{:?}",
            r2.dirty
        );
    }
    assert!(
        dirty.contains(&block) && dirty.len() < r2.blocks / 2,
        "{:?}",
        r2.dirty
    );
    assert_eq!(r2.written, dirty);
    assert!(
        r2.restored_edges > 0 && r2.held_nodes > 0,
        "{}",
        r2.summary()
    );
    assert_eq!(r2.border_relaxed, 0, "{}", r2.summary());
    // Every other block's files byte for byte; that block's state changed.
    let after = files_of(dir.path());
    let stem = |b: BlockKey| {
        StateBook::block_file(dir.path(), &l, b)
            .with_extension("")
            .strip_prefix(dir.path())
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    let stems: BTreeSet<String> = dirty.iter().map(|&b| stem(b)).collect();
    let own = |f: &str| {
        f.strip_suffix(".roads")
            .or(f.strip_suffix(".contracts"))
            .is_some_and(|s| stems.contains(s))
    };
    assert_eq!(
        before.keys().collect::<Vec<_>>(),
        after.keys().collect::<Vec<_>>()
    );
    for (f, bytes) in &before {
        if own(f) {
            if f.ends_with(".roads") && f.starts_with(&stem(block)) {
                assert_ne!(&after[f], bytes, "{f}: the changed block's state");
            }
        } else {
            assert_eq!(&after[f], bytes, "{f} kept");
        }
    }
    // The other blocks' heights are those of the first build; the changed
    // block meets them at every cut vertex.
    for (i, (a, b)) in g2.edges.iter().zip(&g1.edges).enumerate() {
        if !dirty.contains(&r2.edge_blocks[i]) {
            assert_eq!(a.profile, b.profile, "edge {} moved", a.id.0);
        }
    }
    assert_no_step(&g2, &cut);
    // The rebuild against a first build of the changed region.
    let fresh = tempfile::tempdir().unwrap();
    let (g3, _, _) = run(&changed, l, &Run::auto(), Some(fresh.path()));
    let mut worst = 0.0f64;
    for (a, b) in g2.edges.iter().zip(&g3.edges) {
        for (x, y) in a.profile.iter().zip(&b.profile) {
            worst = worst.max((x - y).abs());
        }
    }
    // The order of the blocks defines the heights, and a rebuild's dirty
    // blocks see their neighbours in another state than a first build:
    // 4.3 cm in the checkerboard order (v10.91; under 3 cm in the row
    // order before), 10.6 cm since the grade limits of 4.3 *Grade limits*
    // (30 %, none on paths and tracks) bind fewer roads.
    assert!(worst < 0.12, "the rebuild {worst:.4} m off a first build");
}
