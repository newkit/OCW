use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};

use super::*;
use crate::surface_solve::{Inputs, Options, surface_solve};

/// Adds a road along `points` (a new vertex at each end unless given)
/// with heights `h(s)`.
fn road(
    g: &mut RoadGraph,
    points: Vec<P2>,
    ends: [Option<u32>; 2],
    class: RoadClass,
    width_m: f64,
    h: impl Fn(f64) -> f64,
) -> usize {
    let mut v = |p: P2, given: Option<u32>| {
        given.unwrap_or_else(|| {
            g.vertices.push(p);
            (g.vertices.len() - 1) as u32
        })
    };
    let from = v(points[0], ends[0]);
    let to = v(*points.last().unwrap(), ends[1]);
    let len: f64 = points
        .windows(2)
        .map(|w| (w[1][0] - w[0][0]).hypot(w[1][1] - w[0][1]))
        .sum();
    let n = (len / PROFILE_STEP_M).ceil() as usize;
    let k = g.edges.len();
    g.edges.push(Edge {
        id: EdgeId(k as u64),
        from: VertexId(from),
        to: VertexId(to),
        points,
        class,
        name: None,
        width_m,
        bridge: false,
        tunnel: false,
        dead_end_m: None,
        boundary: false,
        oneway: Oneway::No,
        bike: Default::default(),
        osm_way: k as i64 + 1,
        profile: (0..=n)
            .map(|i| h((i as f64 * PROFILE_STEP_M).min(len)))
            .collect(),
    });
    k
}

fn empty() -> RoadGraph {
    RoadGraph {
        vertices: Vec::new(),
        edges: Vec::new(),
        boundary_vertices: Default::default(),
    }
}

/// A primary road along x (7 m wide, flat at 100 m) and a residential
/// road (5 m) coming from +z whose end stops 4 m from the primary's centre
/// line – on its band, not joined to it – `step` m higher.
fn minor_meets_major(step: f64) -> RoadGraph {
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [200.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    // From (100, 80) down to (100, 4): its end is `step` above the road,
    // rising 2 % away from it.
    road(
        &mut g,
        vec![[100.0, 80.0], [100.0, 4.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        move |s| 100.0 + step + 0.02 * (76.0 - s),
    );
    g
}

fn no_layers(_: usize) -> i8 {
    0
}

fn solve(g: &mut RoadGraph, levels: &[Level]) {
    let plan = crate::surface_plan::of_graph(g);
    let st = surface_solve(
        g,
        &Inputs {
            plan: Some(&plan),
            levels,
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
}

/// The largest |height difference| of the pairs of `g` where they touch.
fn worst(g: &RoadGraph) -> f64 {
    pairs(g, no_layers, &Walls::default())
        .iter()
        .map(Pair::max_dh)
        .fold(0.0, f64::max)
}

#[test]
fn a_minor_road_meeting_a_major_one_at_a_step_is_ramped_to_its_height() {
    let mut g = minor_meets_major(0.6);
    let before = g.clone();
    let ps = pairs(&g, no_layers, &Walls::default());
    assert_eq!(ps.len(), 1, "{ps:?}");
    let p = &ps[0];
    assert_eq!((p.minor, p.major), (1, 0));
    assert!(!p.shared);
    assert_eq!(p.verdict(), Verdict::Level);
    assert!((0.6..0.7).contains(&p.max_dh()), "{}", p.max_dh());
    let rows = levels(&ps);
    assert!(!rows.is_empty());
    solve(&mut g, &rows);
    // At the junction the two are at one height …
    let end = *g.edges[1].profile.last().unwrap();
    let main = g.edges[0].height_at(100.0).unwrap();
    assert!((end - main).abs() < 0.05, "{end} vs {main}");
    assert!(worst(&g) < 0.06, "{}", worst(&g));
    // … the major road stays (within a tenth of a metre: the solve's
    // compromise by the class weights) and the minor road took the step: a
    // ramp that fades out along it.
    for (a, b) in g.edges[0].profile.iter().zip(&before.edges[0].profile) {
        assert!((a - b).abs() < 0.1, "major moved {a} vs {b}");
    }
    let d: Vec<f64> = g.edges[1]
        .profile
        .iter()
        .zip(&before.edges[1].profile)
        .map(|(a, b)| a - b)
        .collect();
    assert!(d.last().unwrap() < &-0.5, "{d:?}");
    assert!(d[0].abs() < 0.1, "the ramp reaches the far end: {d:?}");
    // The added grade stays moderate (the smoothness spreads it).
    let added = d
        .windows(2)
        .map(|w| (w[1] - w[0]).abs() / PROFILE_STEP_M)
        .fold(0.0, f64::max);
    assert!(added < 0.12, "added grade {added}: {d:?}");
}

#[test]
fn without_rows_the_step_stays() {
    let mut g = minor_meets_major(0.6);
    solve(&mut g, &[]);
    assert!(worst(&g) > 0.5, "{}", worst(&g));
}

#[test]
fn bridges_tunnels_and_layers_are_real_and_untouched() {
    for kind in 0..3 {
        let mut g = minor_meets_major(0.6);
        match kind {
            0 => g.edges[0].bridge = true,
            1 => g.edges[1].tunnel = true,
            _ => {}
        }
        let layer = |e: usize| if kind == 2 && e == 0 { 1 } else { 0 };
        let ps = pairs(&g, layer, &Walls::default());
        assert_eq!(ps.len(), 1);
        let want = [Real::Bridge, Real::Tunnel, Real::Layer][kind];
        assert_eq!(ps[0].verdict(), Verdict::Real(want));
        assert!(levels(&ps).is_empty());
    }
}

#[test]
fn a_wall_between_the_roads_keeps_the_step() {
    // Two residential roads side by side, 6 m apart, 0.8 m apart in height,
    // a retaining wall between them.
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [100.0, 0.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 50.0,
    );
    road(
        &mut g,
        vec![[0.0, 6.0], [100.0, 6.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 50.8,
    );
    let wall = Walls::new([(WallKind::RetainingWall, vec![[-5.0, 3.0], [105.0, 3.0]])]);
    let ps = pairs(&g, no_layers, &wall);
    assert_eq!(ps.len(), 1);
    assert_eq!(
        ps[0].verdict(),
        Verdict::Real(Real::Wall(WallKind::RetainingWall))
    );
    assert!(levels(&ps).is_empty());
    // A wall across the roads (not along them) is no reason.
    let across = Walls::new([(WallKind::Wall, vec![[50.0, -5.0], [50.0, 11.0]])]);
    let ps = pairs(&g, no_layers, &across);
    assert_eq!(ps[0].verdict(), Verdict::Level);
}

#[test]
fn a_step_over_the_limit_is_left_as_too_large() {
    let g = minor_meets_major(MAX_STEP_M + 0.5);
    let ps = pairs(&g, no_layers, &Walls::default());
    assert_eq!(ps[0].verdict(), Verdict::TooLarge);
    assert!(levels(&ps).is_empty());
    assert_eq!(counts(&ps).by.get("too large"), Some(&1));
}

#[test]
fn a_chain_of_touching_roads_is_levelled_together() {
    // A primary road (100 m), a residential one beside it 0.5 m higher and
    // a service road beside that 1.0 m higher: each touches the next only.
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [150.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    road(
        &mut g,
        vec![[30.0, 6.5], [120.0, 6.5]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 100.5,
    );
    road(
        &mut g,
        vec![[40.0, 11.0], [110.0, 11.0]],
        [None, None],
        RoadClass::Service,
        3.0,
        |_| 101.0,
    );
    let ps = pairs(&g, no_layers, &Walls::default());
    let keys: Vec<(usize, usize)> = ps.iter().map(|p| (p.minor, p.major)).collect();
    assert_eq!(keys, vec![(1, 0), (2, 1)], "{ps:?}");
    let before = g.clone();
    solve(&mut g, &levels(&ps));
    assert!(worst(&g) < 0.06, "{}", worst(&g));
    // The primary stayed; the residential came down to it and the service
    // road followed the residential one.
    let h = |g: &RoadGraph, e: usize, s: f64| g.edges[e].height_at(s).unwrap();
    assert!(
        (h(&g, 0, 75.0) - h(&before, 0, 75.0)).abs() < 0.1,
        "{} {} {}",
        h(&g, 0, 75.0),
        h(&g, 1, 75.0),
        h(&g, 2, 75.0)
    );
    assert!((h(&g, 1, 45.0) - 100.0).abs() < 0.15, "{}", h(&g, 1, 45.0));
    assert!((h(&g, 2, 35.0) - 100.0).abs() < 0.2, "{}", h(&g, 2, 35.0));
    assert!((h(&g, 2, 35.0) - h(&before, 2, 35.0)).abs() > 0.8);
}

#[test]
fn equal_classes_split_the_difference() {
    let mut g = empty();
    for (z, h) in [(0.0, 20.0), (6.0, 20.6)] {
        road(
            &mut g,
            vec![[0.0, z], [100.0, z]],
            [None, None],
            RoadClass::Residential,
            5.0,
            move |_| h,
        );
    }
    let ps = pairs(&g, no_layers, &Walls::default());
    assert_eq!(ps.len(), 1);
    solve(&mut g, &levels(&ps));
    let (a, b) = (
        g.edges[0].height_at(50.0).unwrap(),
        g.edges[1].height_at(50.0).unwrap(),
    );
    assert!((a - b).abs() < 0.05, "{a} {b}");
    assert!((a - 20.3).abs() < 0.08, "{a}");
}

#[test]
fn roads_meeting_at_a_junction_vertex_are_not_paired_there_but_side_by_side_beyond() {
    // A T: the primary split at (100, 0); a residential road leaving it at
    // a shallow angle, running beside the primary's second half.
    let mut g = empty();
    g.vertices.push([100.0, 0.0]);
    road(
        &mut g,
        vec![[0.0, 0.0], [100.0, 0.0]],
        [None, Some(0)],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    road(
        &mut g,
        vec![[100.0, 0.0], [200.0, 0.0]],
        [Some(0), None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    // Leaves the vertex, 6 m off the primary after 20 m, then beside it;
    // its own profile climbs to 0.7 m above by 25 m.
    road(
        &mut g,
        vec![[100.0, 0.0], [120.0, 6.0], [200.0, 6.0]],
        [Some(0), None],
        RoadClass::Residential,
        5.0,
        |s| 100.0 + (s / 25.0).min(1.0) * 0.7,
    );
    let ps = pairs(&g, no_layers, &Walls::default());
    let p = ps
        .iter()
        .find(|p| p.minor == 2 && p.major == 1)
        .expect("side by side");
    assert!(p.shared);
    // No sample near the vertex itself.
    let reach = 2.5 + 3.5 + TOUCH_M + RUN_MARGIN_M;
    assert!(
        p.samples
            .iter()
            .all(|s| (s.at[0] - 100.0).hypot(s.at[1]) >= reach)
    );
    assert!(p.max_dh() > 0.6);
    // A plain way split of the primary is no pair.
    assert!(
        !ps.iter()
            .any(|p| p.minor == 1 && p.major == 0 || p.minor == 0 && p.major == 1)
    );
    solve(&mut g, &levels(&ps));
    let after = pairs(&g, no_layers, &Walls::default());
    assert!(
        worst(&g) < 0.06,
        "{:?}\n{:?}",
        after
            .iter()
            .map(|p| (p.minor, p.major, p.max_dh(), p.worst().copied()))
            .collect::<Vec<_>>(),
        g.edges[2].profile
    );
}

/// The rows of every touching sample of `ps`, whatever their verdict (to
/// drive the solve past the pair check).
fn all_rows(ps: &[Pair]) -> Vec<Level> {
    ps.iter()
        .flat_map(|p| {
            p.samples.iter().map(|s| Level {
                a: (p.minor, s.s_minor),
                b: (p.major, s.s_major),
                over: false,
            })
        })
        .collect()
}

fn solve_with_base(g: &mut RoadGraph, rows: &[Level], base: &[Vec<f64>]) {
    let plan = crate::surface_plan::of_graph(g);
    let st = surface_solve(
        g,
        &Inputs {
            plan: Some(&plan),
            levels: rows,
            base: Some(base),
            ..Default::default()
        },
        &Options::default(),
    );
    assert!(st.blocks.iter().all(|b| b.solved), "{}", st.summary());
}

fn largest_move(a: &RoadGraph, b: &RoadGraph, e: usize) -> f64 {
    a.edges[e]
        .profile
        .iter()
        .zip(&b.edges[e].profile)
        .map(|(x, y)| (x - y).abs())
        .fold(0.0, f64::max)
}

#[test]
fn the_bound_keeps_a_minor_road_within_2_m_of_the_base() {
    // Rows that would drag the residential road 5 m down onto the primary
    // (as a major road moved by the solve would): without the bound it
    // follows them all the way, with it it moves 2 m and the step is left.
    let g0 = minor_meets_major(5.0);
    let rows = all_rows(&pairs(&g0, no_layers, &Walls::default()));
    assert!(!rows.is_empty());
    let mut base = g0.clone();
    solve(&mut base, &[]);
    let base_profiles: Vec<Vec<f64>> = base.edges.iter().map(|e| e.profile.clone()).collect();

    let mut free = g0.clone();
    solve(&mut free, &rows);
    assert!(
        largest_move(&free, &base, 1) > 4.0,
        "unbounded rows drag it: {}",
        largest_move(&free, &base, 1)
    );

    let mut held = g0.clone();
    solve_with_base(&mut held, &rows, &base_profiles);
    let moved = largest_move(&held, &base, 1);
    assert!(
        moved <= MAX_STEP_M + 0.1,
        "moved {moved} m: {:?}",
        held.edges[1].profile
    );
    assert!(
        moved > MAX_STEP_M - 0.2,
        "it still goes as far as allowed: {moved}"
    );
    // The primary keeps within its cap (Q2 (b): 0.3 m) and the elastic
    // bound's give (a row per metre here, pulling 3 m).
    let primary = largest_move(&held, &base, 0);
    assert!(primary < 0.45, "the primary stays: {primary}");
    let left = worst(&held);
    assert!(
        (2.6..3.3).contains(&left),
        "the rest is left as a step: {left}"
    );
}

/// A residential road 6 m long that continues a primary road (a way
/// split, no junction surface: the primary holds its far end at 101.95 m)
/// and ends touching another primary 1.95 m lower: a ramp of 20.5 % takes
/// 1.23 m of it.
fn short_minor_between_primaries() -> RoadGraph {
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [200.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    let north = road(
        &mut g,
        vec![[100.0, 200.0], [100.0, 10.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 101.95,
    );
    let j = g.edges[north].to.0;
    road(
        &mut g,
        vec![[100.0, 10.0], [100.0, 4.0]],
        [Some(j), None],
        RoadClass::Residential,
        5.0,
        |_| 101.95,
    );
    g
}

#[test]
fn a_ramp_never_gets_steeper_than_its_class_allows() {
    let g0 = short_minor_between_primaries();
    let ps = pairs(&g0, no_layers, &Walls::default());
    let p = ps.iter().find(|p| p.minor == 2).expect("the pair");
    assert_eq!(p.major, 0);
    assert_eq!(p.verdict(), Verdict::Level);
    let lim = crate::profile::grade_or_inf(RoadClass::Residential)
        + crate::surface_solve::GRADE_ALLOWANCE;

    // Unbounded, the rows pull the primary the residential road continues
    // (and the ramp would be over 30 % on 6 m if it held).
    let mut base = g0.clone();
    solve(&mut base, &[]);
    let mut free = g0.clone();
    solve(&mut free, &levels(&ps));
    let pulled = largest_move(&free, &base, 1);
    assert!(pulled > 0.5, "unbounded: {pulled}");

    // Bounded: the ramp stops at the class grade + 1 % and the rest of the
    // step is left.
    let mut g = g0.clone();
    let out = solve_bounded(&mut g);
    assert_eq!(out.steeper, 0);
    let grade = max_grade(&g.edges[2], &g.edges[2].profile);
    assert!(
        grade <= lim + 2e-3,
        "{grade} vs {lim}: {:?}",
        g.edges[2].profile
    );
    let end = *g.edges[2].profile.last().unwrap();
    assert!(end < 101.95 - 1.0, "it ramps as far as it may: {end}");
    let primary = largest_move(&g, &base, 1);
    assert!(primary < 0.35, "the primary stays: {primary}");
    assert_eq!(out.left, 1, "the rest is a step");
}

fn solve_bounded(g: &mut RoadGraph) -> Outcome {
    let plan = crate::surface_plan::of_graph(g);
    let out = super::solve(
        g,
        &Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Options::default(),
        no_layers,
        &Walls::default(),
        &|_| None,
    );
    assert!(
        out.stats.blocks.iter().all(|b| b.solved),
        "{}",
        out.stats.summary()
    );
    out
}

#[test]
fn the_bounded_solve_still_levels_what_it_can() {
    let mut g = minor_meets_major(0.6);
    let out = solve_bounded(&mut g);
    assert!(out.rows > 0);
    assert_eq!((out.moved_over, out.steeper, out.left), (0, 0, 0));
    assert!(worst(&g) < 0.06, "{}", worst(&g));
}

#[test]
fn the_bounded_solve_without_pairs_is_the_plain_solve() {
    let mut a = minor_meets_major(MAX_STEP_M + 0.5);
    let mut b = a.clone();
    let out = solve_bounded(&mut a);
    assert_eq!(out.rows, 0);
    solve(&mut b, &[]);
    for (x, y) in a.edges.iter().zip(&b.edges) {
        assert_eq!(x.profile, y.profile);
    }
}

/// Two carriageways of one street whose profiles lie 3 m apart (Punta de la
/// Carretera, Puerto de la Cruz, 2026-12-22): on level ground the step is
/// the profiles' own and is levelled, at the ground's height; on a
/// terrace of 3 m (the ground makes the step) it stays.
#[test]
fn a_step_over_2_m_on_level_ground_is_levelled_and_a_terrace_stays() {
    use crate::surface_solve::{Inputs, Options};
    let two = || {
        let mut g = empty();
        for (z, h) in [(0.0, 20.0), (6.0, 23.0)] {
            road(
                &mut g,
                vec![[0.0, z], [200.0, z]],
                [None, None],
                RoadClass::Residential,
                5.0,
                move |_| h,
            );
        }
        g
    };
    let run = |ground: &(dyn Fn(P2) -> Option<f64> + Sync)| {
        let mut g = two();
        let out = super::solve(
            &mut g,
            &Inputs::default(),
            &Options::default(),
            no_layers,
            &Walls::default(),
            &|p| ground(p),
        );
        let h = |e: usize| g.edges[e].height_at(100.0).unwrap();
        (out.level_ground, h(0), h(1))
    };
    let (n, a, b) = run(&|_| Some(21.0));
    assert_eq!(n, 1);
    assert!((a - b).abs() < 0.05, "{a} {b}");
    assert!((a - 21.0).abs() < 0.1, "{a}");
    let (n, a, b) = run(&|p| Some(if p[1] < 3.0 { 20.0 } else { 23.0 }));
    assert_eq!(n, 0);
    assert!((b - a - 3.0).abs() < 0.05, "{a} {b}");
}

/// Punta de la Carretera (2026-12-22): two carriageways side by side for
/// 40 m, 3 m apart in their own profiles on level ground. Levelled there,
/// each returned to its own height within two samples (its height weighed
/// as much beside the rows as anywhere): 8.7 % on a level street here, 27 %
/// on the climbing one. Its own height is loose near the rows now, so the
/// metre and a half fades over some 40 m.
#[test]
fn a_levelled_street_returns_to_its_own_height_gently() {
    use crate::surface_solve::{Inputs, Options};
    let mut g = empty();
    road(
        &mut g,
        vec![[-150.0, 0.0], [150.0, 0.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 20.0,
    );
    let b = road(
        &mut g,
        vec![[-150.0, 60.0], [-20.0, 6.0], [20.0, 6.0], [150.0, 60.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 23.0,
    );
    let out = super::solve(
        &mut g,
        &Inputs::default(),
        &Options::default(),
        no_layers,
        &Walls::default(),
        &|_| Some(21.0),
    );
    assert_eq!(out.level_ground, 1);
    let e = &g.edges[b];
    let at = |s: f64| e.height_at(s).unwrap();
    let mid = 0.5 * e.length_m();
    let other = g.edges[0].height_at(150.0).unwrap();
    assert!((at(mid) - other).abs() < 0.05, "{} {other}", at(mid));
    let steepest = (0..(e.length_m() / 5.0) as usize - 1)
        .map(|i| (at(i as f64 * 5.0 + 5.0) - at(i as f64 * 5.0)).abs() / 5.0)
        .fold(0.0, f64::max);
    println!("steepest {steepest:.3}: {:?}", e.profile);
    assert!(steepest < 0.08, "{steepest:.3}: {:?}", e.profile);
    // Far from the rows it is at its own height.
    assert!((at(0.0) - 23.0).abs() < 0.1, "{}", at(0.0));
}

/// The same street climbing 10 % (2026-12-23): one half's own profile comes
/// down 3 m in 5 m to fit the other's height further on. That bend only
/// joins two heights that contradict each other; the solve kept it as the
/// road's shape, at the levelled height too (28 % and 30 % over 5 m on the
/// start of the route Puerto de la Cruz - Teide).
#[test]
fn a_levelled_street_climbs_evenly_and_not_with_its_own_bends() {
    use crate::surface_solve::{Inputs, Options};
    let mut g = empty();
    let climb = |s: f64| 20.0 + 0.1 * s;
    road(
        &mut g,
        vec![[-100.0, 0.0], [100.0, 0.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        climb,
    );
    road(
        &mut g,
        vec![[-100.0, 6.0], [100.0, 6.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |s| climb(s) + 3.0 * ((105.0 - s) / 5.0).clamp(0.0, 1.0),
    );
    let out = super::solve(
        &mut g,
        &Inputs::default(),
        &Options::default(),
        no_layers,
        &Walls::default(),
        &|p| Some(climb(p[0] + 100.0)),
    );
    assert_eq!(out.level_ground, 1);
    for e in &g.edges {
        let at = |s: f64| e.height_at(s).unwrap();
        let grades: Vec<f64> = (0..39)
            .map(|i| (at(i as f64 * 5.0 + 5.0) - at(i as f64 * 5.0)) / 5.0)
            .collect();
        let most = grades.iter().fold(0.0, |a: f64, g| a.max((g - 0.1).abs()));
        println!("off the climb {most:.3}: {grades:.2?}");
        assert!(most < 0.04, "{most:.3}: {grades:.2?}");
    }
}

/// Punta de la Carretera (2026-12-23): a street climbing 12 % through two
/// junctions 1.3 m apart. The short edge between them makes the street
/// before and the street after two roads; their bands reach each other's
/// ends, so the last 6 m were levelled with the junction's height: a flat
/// step in the climb, and 20 % on either side of it.
#[test]
fn a_street_going_on_behind_a_short_edge_is_not_levelled_with_it() {
    let mut g = empty();
    let climb = |x: f64| 20.0 + 0.12 * x;
    g.vertices = vec![[60.0, 0.0], [61.3, 0.0]];
    let (a, b) = (0, 1);
    let r = RoadClass::Residential;
    let before = road(
        &mut g,
        vec![[0.0, 0.0], [60.0, 0.0]],
        [None, Some(a)],
        r,
        5.0,
        climb,
    );
    road(
        &mut g,
        vec![[60.0, 0.0], [61.3, 0.0]],
        [Some(a), Some(b)],
        r,
        5.0,
        |s| climb(60.0 + s),
    );
    let after = road(
        &mut g,
        vec![[61.3, 0.0], [120.0, 0.0]],
        [Some(b), None],
        r,
        5.0,
        |s| climb(61.3 + s),
    );
    // The side roads that make them junctions.
    road(
        &mut g,
        vec![[60.0, 0.0], [60.0, 50.0]],
        [Some(a), None],
        r,
        5.0,
        |_| climb(60.0),
    );
    road(
        &mut g,
        vec![[61.3, 0.0], [61.3, -50.0]],
        [Some(b), None],
        r,
        5.0,
        |_| climb(61.3),
    );
    let ps = pairs(&g, no_layers, &Walls::default());
    let one = |p: &Pair| (p.minor.min(p.major), p.minor.max(p.major)) == (before, after);
    assert!(!ps.iter().any(one), "{ps:?}");
    let n = ps.iter().map(|p| p.samples.len()).max().unwrap_or(0);
    assert!(n <= 4, "{n} samples: {ps:?}");
}

/// A road passing in front of another's open end still touches it.
#[test]
fn a_road_across_another_ones_end_touches_it() {
    let mut g = empty();
    let r = RoadClass::Residential;
    road(
        &mut g,
        vec![[0.0, 0.0], [60.0, 0.0]],
        [None, None],
        r,
        5.0,
        |_| 20.0,
    );
    road(
        &mut g,
        vec![[62.6, -40.0], [62.6, 40.0]],
        [None, None],
        r,
        5.0,
        |_| 21.0,
    );
    let ps = pairs(&g, no_layers, &Walls::default());
    assert_eq!(ps.len(), 1, "{ps:?}");
    assert!((ps[0].max_dh() - 1.0).abs() < 1e-6);
}

/// The start of the route Puerto de la Cruz - Teide (2026-12-23): a street
/// of two halves climbs 10 % to a main road whose eased profile lies 2.2 m
/// above the ground. One half's own profile is 2.2 m above the ground all
/// the way, the other's 1.2 m below it until its last metres. Levelled with
/// each other, both returned to their own as steeply as they may; now they
/// climb from the ground at the bottom evenly to the main road at the top.
#[test]
fn two_halves_of_a_street_climb_evenly_to_a_main_road_off_its_ground() {
    use crate::surface_solve::{Inputs, Options};
    let mut g = empty();
    let climb = |x: f64| 20.0 + 0.1 * x;
    let (x, r) = (150.0, RoadClass::Residential);
    g.vertices = vec![[x, 0.0], [x, 6.0]];
    let top = climb(x) + 2.2;
    let p = RoadClass::Primary;
    road(
        &mut g,
        vec![[x, -150.0], [x, 0.0]],
        [None, Some(0)],
        p,
        7.0,
        |_| top,
    );
    road(
        &mut g,
        vec![[x, 0.0], [x, 6.0]],
        [Some(0), Some(1)],
        p,
        7.0,
        |_| top,
    );
    road(
        &mut g,
        vec![[x, 6.0], [x, 150.0]],
        [Some(1), None],
        p,
        7.0,
        |_| top,
    );
    let above = |s: f64| climb(s) + 2.2 * (s / 40.0).min(1.0);
    let below = |s: f64| climb(s) - 1.2 * (s / 40.0).min(1.0) + 3.4 * ((s - 130.0) / 20.0).max(0.0);
    let halves = [
        road(
            &mut g,
            vec![[0.0, 0.0], [x, 0.0]],
            [None, Some(0)],
            r,
            5.0,
            above,
        ),
        road(
            &mut g,
            vec![[0.0, 6.0], [x, 6.0]],
            [None, Some(1)],
            r,
            5.0,
            below,
        ),
    ];
    let out = super::solve(
        &mut g,
        &Inputs::default(),
        &Options::default(),
        no_layers,
        &Walls::default(),
        &|p| Some(climb(p[0])),
    );
    assert_eq!(out.level_ground, 1);
    for e in halves {
        let at = |s: f64| g.edges[e].height_at(s).unwrap();
        let grades: Vec<f64> = (0..29)
            .map(|i| (at(i as f64 * 5.0 + 5.0) - at(i as f64 * 5.0)) / 5.0)
            .collect();
        let most = grades.iter().copied().fold(0.0, f64::max);
        println!("steepest {most:.3}: {grades:.2?}");
        // (The street's 10 %, the main road's 2.2 m and the last metres.)
        assert!(most < 0.17, "{most:.3}: {grades:.2?}");
        assert!((at(50.0) - climb(50.0)).abs() < 0.9, "{}", at(50.0));
    }
}

/// The same street, but only one half reaches the main road that lies 2.2 m
/// above the ground; the other ends beside it. The main road's height
/// arrived on the one half only, the solve levelled the other with it where
/// they touch, and that one climbed 26 % and then ran flat (Punta de la
/// Carretera again): the new heights are equal across the street.
#[test]
fn new_heights_are_equal_across_a_street() {
    let mut g = empty();
    let climb = |x: f64| 20.0 + 0.1 * x;
    let (x, r, p) = (150.0, RoadClass::Residential, RoadClass::Primary);
    g.vertices = vec![[x, 0.0]];
    let top = climb(x) + 2.2;
    for (line, ends) in [
        (vec![[x, -150.0], [x, 0.0]], [None, Some(0)]),
        (vec![[x, 0.0], [x, 150.0]], [Some(0), None]),
    ] {
        road(&mut g, line, ends, p, 7.0, |_| top);
    }
    let above = |s: f64| climb(s) + 2.2 * (s / 40.0).min(1.0);
    let below = |s: f64| climb(s) - 0.8 * (s / 40.0).min(1.0);
    let halves = [
        road(
            &mut g,
            vec![[0.0, 0.0], [x, 0.0]],
            [None, Some(0)],
            r,
            5.0,
            above,
        ),
        road(
            &mut g,
            vec![[0.0, 6.0], [135.0, 6.0]],
            [None, None],
            r,
            5.0,
            below,
        ),
    ];
    let ground = |p: P2| Some(climb(p[0]));
    let mut ps = pairs(&g, no_layers, &Walls::default());
    super::mark_level_ground(&g, &mut ps, &ground);
    let rows = levels(&ps);
    assert!(rows.iter().any(|l| l.over));
    let loose = super::reground::stretches(&g, &rows, &ground);
    let mut new: Vec<Vec<f64>> = g.edges.iter().map(|e| e.profile.clone()).collect();
    super::reground::reground(&g, &mut new, &loose, &rows, &ground);
    let main = new[0].clone();
    assert_eq!(main, g.edges[0].profile, "the main road keeps its height");
    for (e, p) in g.edges.iter_mut().zip(new) {
        e.profile = p;
    }
    let at = |e: usize, s: f64| g.edges[e].height_at(s).unwrap();
    assert!((at(halves[0], x) - top).abs() < 1e-6);
    for l in &rows {
        let dh = at(l.a.0, l.a.1) - at(l.b.0, l.b.1);
        assert!(dh.abs() < 0.1, "{dh:.2} m apart at {:.0} m", l.a.1);
    }
    for (e, n) in [(halves[0], 30), (halves[1], 27)] {
        let most = (0..n)
            .map(|i| (at(e, i as f64 * 5.0 + 5.0) - at(e, i as f64 * 5.0)) / 5.0)
            .fold(0.0, f64::max);
        assert!(most < 0.15, "{most:.3}");
    }
}

fn paired_tunnels(separation: f64, step: f64) -> RoadGraph {
    let mut g = empty();
    for (a, b, z, y) in [
        (0.0, 100.0, 0.0, 100.0),
        (100.0, 0.0, separation, 100.0 + step),
    ] {
        let i = road(
            &mut g,
            vec![[a, z], [b, z]],
            [None, None],
            RoadClass::Trunk,
            7.5,
            |_| y,
        );
        g.edges[i].name = Some("Test tunnel".into());
        g.edges[i].tunnel = true;
        g.edges[i].oneway = Oneway::Forward;
    }
    g
}

#[test]
fn opposing_tunnel_lanes_with_shared_pavement_receive_levels_but_never_ground() {
    for reversed in [false, true] {
        let mut g = paired_tunnels(5.0, 1.7);
        if reversed {
            let e = &mut g.edges[1];
            e.points.reverse();
            std::mem::swap(&mut e.from, &mut e.to);
            e.oneway = Oneway::Backward;
        }
        let mut ps = pairs(&g, |_| -1, &Walls::default());
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].verdict(), Verdict::Level);
        assert_eq!(
            mark_level_ground(&g, &mut ps, &|_| panic!("terrain above the tunnel")),
            0
        );
        let rows = levels(&ps);
        assert!(rows.len() > 25);
        assert!(rows.iter().all(|l| !l.over));
        solve(&mut g, &rows);
        assert!(worst(&g) < STEP_M, "{}", worst(&g));
        for e in &g.edges {
            assert!(e.profile.iter().all(|&y| (100.0..=101.7).contains(&y)));
        }
    }
}

#[test]
fn nearby_tunnels_stay_apart_without_a_full_opposing_carriageway() {
    let original = paired_tunnels(5.0, 1.7);
    let unchanged = |g: &RoadGraph| {
        let ps = pairs(g, |_| -1, &Walls::default());
        assert_eq!(ps.len(), 1);
        assert!(levels(&ps).is_empty());
    };
    unchanged(&paired_tunnels(7.7, 1.7));
    unchanged(&paired_tunnels(7.2, 1.7));
    unchanged(&paired_tunnels(5.0, 2.1));
    let mut g = original.clone();
    g.edges[0].oneway = Oneway::Backward;
    unchanged(&g);
    g.edges[0].oneway = Oneway::No;
    unchanged(&g);
    let mut g = original.clone();
    g.edges[0].tunnel = false;
    unchanged(&g);
    g.edges[0].bridge = true;
    unchanged(&g);
    let mut g = original.clone();
    g.edges[0].points[0][0] = -20.0;
    unchanged(&g);
    let mut g = original.clone();
    g.edges[0].points[0][1] = 9.0;
    unchanged(&g);
    let mut g = original.clone();
    g.edges[0].points.insert(1, [50.0, -8.0]);
    unchanged(&g);
    let mut g = original.clone();
    g.edges[1].class = RoadClass::Primary;
    unchanged(&g);
    assert!(levels(&pairs(&original, |e| -(e as i8), &Walls::default())).is_empty());
    let wall = Walls::new([(WallKind::Wall, vec![[40.0, 2.0], [60.0, 2.0]])]);
    assert!(levels(&pairs(&original, |_| -1, &wall)).is_empty());
}

fn paired_with_points(points: Vec<P2>) -> RoadGraph {
    let mut g = empty();
    for (points, y) in [(points, 100.0), (vec![[100.0, 5.0], [0.0, 5.0]], 101.7)] {
        let i = road(&mut g, points, [None, None], RoadClass::Trunk, 7.5, |_| y);
        g.edges[i].name = Some("Test tunnel".into());
        g.edges[i].tunnel = true;
        g.edges[i].oneway = Oneway::Forward;
    }
    g
}

#[test]
fn tunnel_portals_must_line_up_in_both_directions() {
    // Collinear extensions have no overlap with the other carriageway.
    // Portal centres are just 7.07 m apart, less than the detection radius.
    for extra in [5.0, 0.6] {
        let mut g = paired_with_points(vec![[-extra, 0.0], [100.0 + extra, 0.0]]);
        for _ in 0..2 {
            let ps = pairs(&g, |_| -1, &Walls::default());
            assert_eq!(ps.len(), 1);
            // The one-metre sampling tolerance admits a small portal offset.
            assert_eq!(
                ps[0].verdict() == Verdict::Level,
                extra < TOUCH_M,
                "{extra}"
            );
            g.edges.reverse();
        }
    }
}

#[test]
fn a_tunnel_detour_cannot_be_hidden_by_the_shorter_lane() {
    let mut g = paired_with_points(vec![
        [0.0, 0.0],
        [49.6, 0.0],
        [49.6, -22.0],
        [50.4, -22.0],
        [50.4, 0.0],
        [100.0, 0.0],
    ]);
    for _ in 0..2 {
        let ps = pairs(&g, |_| -1, &Walls::default());
        assert_eq!(ps.len(), 1);
        assert!(levels(&ps).is_empty());
        g.edges.reverse();
    }
}

#[test]
fn independently_named_tunnels_remain_independent() {
    let mut g = paired_tunnels(5.0, 1.7);
    for name in [None, Some("  ".into())] {
        g.edges[0].name = name.clone();
        g.edges[1].name = name;
        assert!(levels(&pairs(&g, |_| -1, &Walls::default())).is_empty());
    }
    g.edges[0].name = Some("North tube".into());
    g.edges[1].name = Some("South tube".into());
    let ps = pairs(&g, |_| -1, &Walls::default());
    assert_eq!(ps.len(), 1);
    assert!(levels(&ps).is_empty());
}

#[test]
fn an_offset_portal_must_not_get_an_extra_sample_of_tolerance() {
    for (extra, level) in [(1.2, true), (1.5, false), (1.7, false)] {
        let mut g = paired_with_points(vec![[-extra, 0.0], [100.0 + extra, 0.0]]);
        for _ in 0..2 {
            let ps = pairs(&g, |_| -1, &Walls::default());
            assert_eq!(ps.len(), 1);
            assert_eq!(ps[0].verdict() == Verdict::Level, level, "offset {extra}");
            g.edges.reverse();
        }
    }
}

#[test]
fn short_tunnel_bends_cannot_hide_between_two_metre_marks() {
    for (z, apex) in [(0.0, -0.1), (3.98, 4.03)] {
        let mut g = paired_with_points(vec![
            [0.0, z],
            [49.3, z],
            [49.5, apex],
            [49.7, z],
            [100.0, z],
        ]);
        for _ in 0..2 {
            let ps = pairs(&g, |_| -1, &Walls::default());
            assert_eq!(ps.len(), 1);
            assert_eq!(
                ps[0].verdict(),
                Verdict::Real(Real::Tunnel),
                "{z} to {apex}"
            );
            g.edges.reverse();
        }
    }
}

#[test]
fn portal_offsets_are_independent_of_osm_node_order() {
    // At 102 m, the extra 1.05 m is outside the sampling tolerance.
    // The true extensions are still within the limit at both portals.
    let mut g = paired_with_points(vec![[-0.95, 0.0], [101.2, 0.0]]);
    for _ in 0..2 {
        for _ in 0..2 {
            let ps = pairs(&g, |_| -1, &Walls::default());
            assert_eq!(ps.len(), 1);
            assert_eq!(ps[0].verdict(), Verdict::Level);
            g.edges.reverse();
        }
        let e = &mut g.edges[0];
        e.points.reverse();
        std::mem::swap(&mut e.from, &mut e.to);
        e.oneway = e.oneway.reversed();
    }
}
