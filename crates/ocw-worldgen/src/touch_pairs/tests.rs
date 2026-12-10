use ocw_world::graph::{Edge, EdgeId, Oneway, PROFILE_STEP_M, RoadClass, RoadGraph, VertexId};
use ocw_world::junction::plan::{HeightModel, PlannedArm, PlannedSurface};

use super::*;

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
        osm_way: k as i64 + 1,
        profile: (0..=n)
            .map(|i| h((i as f64 * PROFILE_STEP_M).min(len)))
            .collect(),
    });
    k
}

fn empty() -> RoadGraph {
    RoadGraph::default()
}

/// A primary along x (7 m, at 100 m) and a service road (4 m) parallel to
/// it at `dz` m (centre to centre) at `h` m, 60 m long.
fn side_by_side(dz: f64, h: f64) -> RoadGraph {
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [200.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    road(
        &mut g,
        vec![[70.0, dz], [130.0, dz]],
        [None, None],
        RoadClass::Service,
        4.0,
        move |_| h,
    );
    g
}

fn run(before: &RoadGraph, after: &RoadGraph) -> Vec<TouchPair> {
    run_with(before, after, &[], &[], &Separators::default())
}

fn run_with(
    before: &RoadGraph,
    after: &RoadGraph,
    surfaces: &[PlannedSurface],
    ways: &[WayInfo],
    seps: &Separators,
) -> Vec<TouchPair> {
    classify(&Input {
        before,
        after,
        surfaces,
        ways,
        walls: &Walls::default(),
        seps,
    })
}

#[test]
fn level_side_by_side_roads_are_only_touching_and_level() {
    // Bands 0.5 m apart (centres 6 m, half widths 3.5 + 2).
    let g = side_by_side(6.0, 100.2);
    let p = run(&g, &g);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].class, Class::Level);
    assert_eq!((p[0].minor, p[0].major), (1, 0));
    assert!((p[0].gap() - 0.5).abs() < 1e-6, "gap {}", p[0].gap());
    assert!((p[0].metres() - 61.0).abs() < 1.5, "{}", p[0].metres());
}

#[test]
fn bands_further_apart_than_touch_are_no_pair() {
    let g = side_by_side(6.6, 100.0);
    assert!(run(&g, &g).is_empty());
}

#[test]
fn a_step_levelled_by_junction_heights_is_class_c() {
    let before = side_by_side(6.0, 101.0);
    let after = side_by_side(6.0, 100.1);
    let p = run(&before, &after);
    assert_eq!(p[0].class, Class::Levelled);
    assert!((p[0].max_before() - 1.0).abs() < 1e-9);
}

#[test]
fn a_step_left_after_levelling_or_too_large_is_kept_apart() {
    let p = run(&side_by_side(6.0, 101.0), &side_by_side(6.0, 100.8));
    assert_eq!(p[0].class, Class::Apart(Apart::Left));
    let p = run(&side_by_side(6.0, 103.0), &side_by_side(6.0, 103.0));
    assert_eq!(p[0].class, Class::Apart(Apart::TooLarge));
}

#[test]
fn bridges_and_layers_are_kept_apart_even_when_level() {
    let mut g = side_by_side(6.0, 100.0);
    g.edges[1].bridge = true;
    assert_eq!(run(&g, &g)[0].class, Class::Apart(Apart::Bridge));
    let g = side_by_side(6.0, 100.0);
    let ways = vec![
        WayInfo::default(),
        WayInfo {
            layer: 1,
            ..Default::default()
        },
    ];
    let p = run_with(&g, &g, &[], &ways, &Separators::default());
    assert_eq!(p[0].class, Class::Apart(Apart::Layer));
}

#[test]
fn a_shared_junction_vertex_is_connected_whatever_the_heights() {
    // The primary split at (100, 0) with a slip road leaving at a shallow
    // angle (touching for a while), 1.5 m higher.
    let mut g = empty();
    let a = road(
        &mut g,
        vec![[0.0, 0.0], [100.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    let v = g.edges[a].to.0;
    road(
        &mut g,
        vec![[100.0, 0.0], [200.0, 0.0]],
        [Some(v), None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    road(
        &mut g,
        vec![[100.0, 0.0], [160.0, 8.0]],
        [Some(v), None],
        RoadClass::Service,
        4.0,
        |_| 101.5,
    );
    let p = run(&g, &g);
    assert!(!p.is_empty());
    assert!(
        p.iter().all(|x| x.class == Class::Connected(Link::Vertex)),
        "{p:?}"
    );
    let slip = p.iter().find(|x| x.minor == 2 && x.major == 1).unwrap();
    assert_eq!(slip.class, Class::Connected(Link::Vertex));
    assert!(slip.samples.iter().any(|s| s.near_vertex));
    assert!(slip.samples.iter().any(|s| !s.near_vertex));
}

#[test]
fn a_plain_way_split_is_no_pair() {
    let mut g = empty();
    let a = road(
        &mut g,
        vec![[0.0, 0.0], [100.0, 0.0]],
        [None, None],
        RoadClass::Residential,
        5.0,
        |_| 100.0,
    );
    let v = g.edges[a].to.0;
    road(
        &mut g,
        vec![[100.0, 0.0], [200.0, 0.0]],
        [Some(v), None],
        RoadClass::Residential,
        5.0,
        |_| 100.0,
    );
    assert!(run(&g, &g).is_empty());
}

/// A residential road from +z whose dead end stops `end_z` m from the
/// primary's centre line, `step` m higher.
fn t_end(end_z: f64, step: f64) -> RoadGraph {
    let mut g = empty();
    road(
        &mut g,
        vec![[0.0, 0.0], [200.0, 0.0]],
        [None, None],
        RoadClass::Primary,
        7.0,
        |_| 100.0,
    );
    road(
        &mut g,
        vec![[100.0, 60.0], [100.0, end_z]],
        [None, None],
        RoadClass::Residential,
        5.0,
        move |_| 100.0 + step,
    );
    g
}

#[test]
fn a_dead_end_on_the_other_road_is_connected() {
    // Snapped onto the centre line: a tie.
    let g = t_end(0.0, 0.0);
    assert_eq!(run(&g, &g)[0].class, Class::Connected(Link::Tie));
    // Inside the band, not snapped (3 m from the centre of a 7 m road).
    let g = t_end(3.0, 0.8);
    assert_eq!(run(&g, &g)[0].class, Class::Connected(Link::EndInBand));
    // Its end 5 m from the centre: only the bands touch (B by height).
    let g = t_end(5.5, 0.1);
    assert_eq!(run(&g, &g)[0].class, Class::Level);
}

#[test]
fn two_arms_of_one_surface_are_connected() {
    let g = side_by_side(6.0, 101.0);
    let arm = |edge: usize| PlannedArm {
        edge,
        at_from: true,
        mouth_m: 10.0,
        edge_len: g.edges[edge].length_m(),
        row: [[0.0, 0.0], [0.0, 0.0]],
        main: false,
    };
    let s = PlannedSurface {
        vertex: 0,
        members: vec![0, 2],
        inner: Vec::new(),
        centre: [70.0, 3.0],
        outline: Vec::new(),
        arms: vec![arm(0), arm(1)],
        model: HeightModel::Quadratic,
        by_plan: false,
    };
    let p = run_with(&g, &g, &[s], &[], &Separators::default());
    assert_eq!(p[0].class, Class::Connected(Link::Surface));
}

#[test]
fn separators_between_the_centres_are_found() {
    let g = side_by_side(6.0, 100.0);
    // A kerb line at z = 3.6 (between the two centres), a fence beyond
    // the service road (not between), a grass island and a kerb node.
    let seps = Separators::new(
        [
            (Sep::Kerb, vec![[60.0, 3.6], [140.0, 3.6]]),
            (Sep::Fence, vec![[60.0, 9.0], [140.0, 9.0]]),
        ],
        Vec::new(),
    );
    let p = run_with(&g, &g, &[], &[], &seps);
    assert_eq!(p[0].seps, BTreeSet::from([Sep::Kerb]));
    let island = vec![
        [90.0, 2.0],
        [110.0, 2.0],
        [110.0, 4.0],
        [90.0, 4.0],
        [90.0, 2.0],
    ];
    let seps = Separators::new([(Sep::Island, island)], vec![[120.0, 3.0]]);
    let p = run_with(&g, &g, &[], &[], &seps);
    assert_eq!(p[0].seps, BTreeSet::from([Sep::Kerb, Sep::Island]));
    // The ways' tags: a sidewalk on one, another highway value.
    let ways = vec![
        WayInfo {
            highway: "primary".into(),
            sidewalk: true,
            ..Default::default()
        },
        WayInfo {
            highway: "service".into(),
            ..Default::default()
        },
    ];
    let p = run_with(&g, &g, &[], &ways, &Separators::default());
    assert_eq!(
        p[0].seps,
        BTreeSet::from([Sep::Sidewalk, Sep::OtherHighway])
    );
}

#[test]
fn way_and_separator_tags_are_read() {
    let w = WayInfo::of_tags(
        [
            ("highway", "service"),
            ("width", "4.5"),
            ("sidewalk", "right"),
            ("layer", "-1"),
        ]
        .into_iter(),
    );
    assert_eq!(
        w,
        WayInfo {
            highway: "service".into(),
            osm_width: true,
            sidewalk: true,
            layer: -1
        }
    );
    let w = WayInfo::of_tags([("width", "narrow"), ("sidewalk", "separate")].into_iter());
    assert!(!w.osm_width && !w.sidewalk);
    assert_eq!(
        Sep::of_tags([("barrier", "guard_rail")].into_iter()),
        Some(Sep::GuardRail)
    );
    assert_eq!(
        Sep::of_tags([("area:highway", "traffic_island")].into_iter()),
        Some(Sep::Island)
    );
    assert_eq!(Sep::of_tags([("highway", "primary")].into_iter()), None);
}
