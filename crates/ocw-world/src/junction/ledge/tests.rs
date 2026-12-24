use super::fixture::{LOWER, LOWER_Z, Shape, UPPER, roads};
use super::*;
use crate::junction::JunctionSet;
use crate::{RidePath, RoadNetwork, Track};

/// The gap between the two drawn edges at `x` (m).
fn gap(s: &Shape, x: f64) -> f64 {
    let g = roads(s);
    let js = JunctionSet::new(&g);
    let low = if x < 500.0 { LOWER[0] } else { LOWER[1] };
    let at = if x < 500.0 { x - 300.0 } else { x - 500.0 };
    // Both run east: the upper lies on the lower one's left.
    s.apart_m - js.edge_span(&g, low, at)[0] - js.edge_span(&g, UPPER, x - 300.0)[1]
}

#[test]
fn the_lower_road_gives_the_room_for_the_wall() {
    // 7 m twin carriageways 6 m apart: 1 m of overlap, 1.3 m to give.
    let s = Shape::default();
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    for x in [400.0, 499.5, 500.5, 600.0] {
        assert!((gap(&s, x) - WALL_M).abs() < 1e-6, "{x}: {}", gap(&s, x));
    }
    assert_eq!(js.edge_span(&g, UPPER, 200.0), [3.5, 3.5]);
    let [l, r] = js.edge_span(&g, LOWER[0], 100.0);
    assert!((l - 2.2).abs() < 1e-6 && r == 3.5, "{l} {r}");
    // Its ends, where both lie at one height, stay whole.
    assert_eq!(js.edge_span(&g, LOWER[0], 5.0), [3.5, 3.5]);
}

#[test]
fn both_roads_keep_their_lanes_and_the_upper_gives_what_is_missing() {
    // 2 m of overlap: a two-lane carriageway of 7 m keeps 5.5.
    let s = Shape {
        apart_m: 5.0,
        ..Shape::default()
    };
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    let low = js.edge_span(&g, LOWER[0], 100.0);
    let up = js.edge_span(&g, UPPER, 100.0);
    assert!((low[0] + low[1] - 5.5).abs() < 1e-6, "{low:?}");
    assert!((up[0] + up[1] - 6.2).abs() < 1e-6, "{up:?}");
    assert!((gap(&s, 400.0) - WALL_M).abs() < 1e-6);
    // Lying on each other: what is short is said, not hidden.
    let s = Shape {
        apart_m: 3.0,
        ..Shape::default()
    };
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    let n = js.ledge_needs(&g, LOWER[0]);
    assert!((n[100][0].short_m - 1.3).abs() < 1e-6, "{:?}", n[100]);
    // Taking their width would leave the wall in the lane all the same.
    assert!(n[100][0].no_room());
    assert_eq!(js.edge_span(&g, LOWER[0], 100.0), [3.5, 3.5]);
    assert_eq!(js.edge_span(&g, UPPER, 100.0), [3.5, 3.5]);
    let l = js.ledge_stretches(&g);
    assert!(l.iter().any(|s| s.lower == 0 && s.short_m > 1.2), "{l:?}");
}

#[test]
fn roads_at_one_height_apart_or_far_below_stay_whole() {
    for s in [
        Shape {
            up_m: 0.1,
            ..Shape::default()
        },
        Shape {
            apart_m: 7.4,
            ..Shape::default()
        },
        Shape {
            up_m: 2.6,
            ..Shape::default()
        },
    ] {
        let g = roads(&s);
        let js = JunctionSet::new(&g);
        assert_eq!(js.edge_span(&g, LOWER[0], 150.0), [3.5, 3.5], "{s:?}");
        assert_eq!(js.edge_span(&g, UPPER, 150.0), [3.5, 3.5], "{s:?}");
    }
}

/// The edge moves gently, across the way split too.
#[test]
fn the_edge_moves_gently_along_the_road() {
    let s = Shape::default();
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    let left = |x: f64| {
        if x < 500.0 {
            js.edge_span(&g, LOWER[0], x - 300.0)[0]
        } else {
            js.edge_span(&g, LOWER[1], x - 500.0)[0]
        }
    };
    let mut x = 300.0;
    while x < 699.5 {
        let d = (left(x + 0.5) - left(x)).abs();
        assert!(d <= 0.5 * TAPER + 1e-6, "{x}: {d}");
        x += 0.5;
    }
}

/// The strip drawn is the road the riders have.
#[test]
fn the_drawn_strip_is_the_span() {
    let s = Shape::default();
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    for (e, strip) in crate::junction::fixtures::strips(&g) {
        let sh = js.shape_strip(&g, e, &strip.points, strip.width_m / 2.0);
        let Some(sh) = sh else {
            panic!("edge {e} unchanged")
        };
        for (p, r) in sh.points.iter().zip(&sh.rows) {
            let s = f64::from(p[0]) - g.vertices[g.edges[e].from.0 as usize][0];
            // Near its ends, where both lie at one height, the edge is
            // snapped onto the other road's ([`crate::junction::beside`]).
            if !(385.0..615.0).contains(&p[0]) {
                continue;
            }
            let span = js.edge_span(&g, e, s);
            for k in 0..2 {
                let off = f64::from((r[k][2] - p[2]).abs());
                assert!((off - span[k]).abs() < 2e-3, "edge {e} {s}: {off} {span:?}");
            }
        }
    }
}

/// The riding line keeps inside what is left, both ways along the road.
#[test]
fn the_riding_line_keeps_off_the_wall() {
    let s = Shape {
        lower: (RoadClass::Secondary, 7.0),
        twin: false,
        ..Shape::default()
    };
    let net = std::sync::Arc::new(RoadNetwork::new(roads(&s)));
    for forward in [true, false] {
        let path = RidePath::start(net.clone(), LOWER[0], 100.0, forward, 0.0, 0);
        let d = 0.0;
        let span = path.road_span_at(d);
        // The upper road is on the left riding east, on the right riding back.
        let near = if forward { span.left } else { span.right };
        assert!(near < 3.5 - 0.2, "{forward}: {span:?}");
        let line = crate::riding_line::riding_line(&path, d);
        assert!(
            line <= span.right - 0.6 + 1e-9 && line >= -span.left + 0.6 - 1e-9,
            "{forward}: line {line} in {span:?}"
        );
        let q = path.sample(d).offset_position(line);
        assert!(q[2] > LOWER_Z - 3.5, "{q:?}");
    }
}

/// The next tile's lower road is known where the border runs between the
/// two (a tile draws only its own strips), with its edges as drawn there.
#[test]
fn the_lower_road_of_the_next_tile_is_known() {
    let s = Shape::default();
    let g = roads(&s);
    let js = JunctionSet::new(&g);
    let square = [[0.0, 0.0], [1000.0, LOWER_Z - 3.0]];
    let l = js.lower_roads_round(&g, &[UPPER as u32], square, 12.0);
    assert_eq!(l.len(), 2, "both pieces of the lower road");
    let mid: Vec<&[[f32; 3]; 2]> = l
        .iter()
        .flatten()
        .filter(|r| (400.0..600.0).contains(&r[0][0]))
        .collect();
    assert!(!mid.is_empty());
    for r in mid {
        assert!((f64::from(r[0][2]) - (LOWER_Z - 2.2)).abs() < 1e-3, "{r:?}");
    }
    // Well inside a square there is nothing to add; nor for the lower road.
    let wide = [[0.0, 0.0], [1000.0, 1000.0]];
    assert!(
        js.lower_roads_round(&g, &[UPPER as u32], wide, 12.0)
            .is_empty()
    );
    let low = [LOWER[0] as u32, LOWER[1] as u32];
    assert!(js.lower_roads_round(&g, &low, square, 12.0).is_empty());
}

/// A road between two higher ones has walls on both sides: they share the
/// width it can spare, and the higher roads give what is missing (the CG-3
/// near Llorts, Andorra, between two cycleways, 2026-12-24).
#[test]
fn walls_on_both_sides_share_the_road_between_them() {
    use crate::junction::fixtures::{Road, graph};
    let v = [
        [0.0, 500.0],
        [300.0, 500.0],
        [0.0, 494.0],
        [300.0, 494.0],
        [100.0, 506.0],
        [300.0, 506.0],
    ];
    let road = |a, b, w, y: f64| Road::straight(&v, a, b, RoadClass::Primary, w, move |_| y);
    let g = graph(
        &v,
        vec![
            road(0, 1, 7.5, 100.0),
            road(2, 3, 7.5, 101.5),
            road(4, 5, 7.5, 101.0),
        ],
    );
    let set = JunctionSet::new(&g);
    for x in [30.0, 80.0, 95.0, 110.0, 200.0, 280.0] {
        let m = set.edge_span(&g, 0, x);
        assert!(m[0] + m[1] >= 5.5 - 1e-6, "{x}: {m:?}");
        // The higher roads run beside it at 6 m, their near sides facing it.
        let north = set.edge_span(&g, 1, x)[1];
        assert!(6.0 - m[0] - north > WALL_M - 0.03, "{x}: {m:?} {north}");
        if x > 105.0 {
            let south = set.edge_span(&g, 2, x - 100.0)[0];
            assert!(6.0 - m[1] - south > WALL_M - 0.03, "{x}: {m:?} {south}");
        }
    }
}
