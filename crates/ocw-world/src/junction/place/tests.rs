//! The place record of `JNCT` layout 6 (spec 4.8.10 W2c (2b-3)).

use std::sync::Arc;

use super::*;
use crate::graph::RoadClass;
use crate::junction::JunctionSet;
use crate::junction::fixtures::{Road, graph, t_junction};
use crate::junction::section::{JunctionIndex, read_junctions, write_junctions};

/// The places of a places' block.
fn decoded(b: &[u8]) -> Vec<StoredPlace> {
    read_places(&mut Bytes::new(b))
        .unwrap()
        .into_iter()
        .map(|(at, len)| read_place(&b[at as usize..(at + len) as usize]).unwrap())
        .collect()
}

/// A rectangle of `x0..x1` × `-h..h` round a straight road along x, its
/// two short sides mouth rows (every metre), a hole and a painted island,
/// inner points every 2 m, heights from `f(x, z)`.
fn rect_place(edge: u32, x0: f64, x1: f64, h: f64, f: impl Fn(f64, f64) -> f64) -> StoredPlace {
    let c = [(x0 + x1) / 2.0, 0.0];
    let o = |x: f64, z: f64| [(x - c[0]) as f32, (z - c[1]) as f32];
    let mut ring = PlaceRing::default();
    let n = (2.0 * h).ceil() as usize;
    // Counter-clockwise (x east, z "north" with the polar angle growing).
    ring.pts.push(o(x0, -h));
    ring.tags.push(PieceTag::Side(0));
    for k in 0..n {
        ring.pts.push(o(x1, -h + 2.0 * h * k as f64 / n as f64));
        ring.tags.push(PieceTag::Mouth(1));
    }
    ring.pts.push(o(x1, h));
    ring.tags.push(PieceTag::Side(1));
    for k in 0..n {
        ring.pts.push(o(x0, h - 2.0 * h * k as f64 / n as f64));
        ring.tags.push(PieceTag::Mouth(0));
    }
    let mut p = StoredPlace {
        flags: PLACE_CUT,
        centre: c,
        arms: 2,
        members: vec![PlaceMember {
            edge,
            s0: x0 as f32,
            s1: x1 as f32,
            inner: false,
            open: [true, true],
        }],
        surfaces: vec![7],
        mouths: vec![
            PlaceMouth {
                edges: vec![edge],
                row: [o(x0, h), o(x0, -h)],
                out: [-1.0, 0.0],
            },
            PlaceMouth {
                edges: vec![edge],
                row: [o(x1, -h), o(x1, h)],
                out: [1.0, 0.0],
            },
        ],
        // As written and read (none while kerbs and sidewalks are off,
        // spec 4.8.10 W2d).
        sides: vec![
            PlaceSide {
                edge,
                left: false,
                sidewalk_m: crate::road_dress::sidewalk_used(2.0),
                kerb_m: crate::road_dress::kerb_used(0.12),
            },
            PlaceSide {
                edge,
                left: true,
                sidewalk_m: 0.0,
                kerb_m: crate::road_dress::kerb_used(0.12),
            },
        ],
        outer: vec![ring],
        ..Default::default()
    };
    let mid = (x0 + x1) / 2.0;
    p.holes.push(PlaceRing {
        pts: vec![
            o(mid - 0.6, -0.2),
            o(mid - 0.6, -0.6),
            o(mid + 0.6, -0.6),
            o(mid + 0.6, -0.2),
        ],
        tags: vec![PieceTag::Island; 4],
    });
    p.painted.push(PlaceRing {
        pts: vec![o(mid, 1.0), o(mid + 1.0, 1.0), o(mid + 1.0, 1.5)],
        tags: vec![PieceTag::Painted; 3],
    });
    let mut x = x0 + 1.0;
    while x < x1 - 0.5 {
        for z in [-h + 0.5, 0.5, h - 0.5] {
            if !((mid - 0.8..=mid + 0.8).contains(&x) && z < 0.0 && z > -1.0) {
                p.inner.push(o(x, z));
            }
        }
        x += 2.0;
    }
    p.heights = p.points().iter().map(|q| f(q[0], q[1]) as f32).collect();
    p.flags |= PLACE_SOLVED;
    p
}

/// A section with places is layout 6 and reads back to the bit; without
/// places it stays layout 5 (what older readers read), and both read.
#[test]
fn a_place_record_round_trips_and_layout_5_still_loads() {
    let g = t_junction(RoadClass::Secondary, 0.08, 0.20);
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    let mut five = Vec::new();
    write_junctions(&index, &mut five);
    assert_eq!(five[0], 5, "no places: layout 5");
    let back = read_junctions(&five).unwrap();
    assert!(back.places.is_empty());
    assert_eq!(back, index);

    index.places = vec![
        rect_place(0, -40.0, -20.0, 3.75, |x, z| 10.0 + 0.05 * x + 0.02 * z),
        StoredPlace {
            centre: [1.0, 2.0],
            ..rect_place(1, 20.0, 30.0, 3.75, |_, _| 0.0)
        },
    ]
    .into();
    // Not solved: no heights written.
    let second = &mut index.places.make_mut()[1];
    second.flags &= !PLACE_SOLVED;
    second.heights.clear();
    let mut six = Vec::new();
    write_junctions(&index, &mut six);
    assert_eq!(six[0], 6);
    let back = read_junctions(&six).unwrap();
    assert_eq!(back, index);
    assert!(back.places.at(0).solved() && !back.places.at(1).solved());
    assert!(back.places.is_packed(), "kept as bytes");
    // The rules of layout 6 are layout 5's, byte for byte.
    assert_eq!(&six[1..five.len()], &five[1..]);
    // A truncated places' block is refused (the package reader then skips
    // the section).
    assert!(read_junctions(&six[..six.len() - 3]).is_err());
}

/// Bytes a newer builder adds at a place record's end are skipped.
#[test]
fn newer_fields_of_a_place_are_skipped() {
    let p = rect_place(0, 0.0, 10.0, 2.0, |_, _| 1.0);
    let mut b = Vec::new();
    write_places(&vec![p.clone()].into(), &mut b);
    // Grow the record by three bytes.
    let len = u32::from_le_bytes(b[4..8].try_into().unwrap());
    let mut grown = b[..4].to_vec();
    grown.extend((len + 3).to_le_bytes());
    grown.extend(&b[8..]);
    grown.extend([1, 2, 3]);
    let mut r = Bytes::new(&grown);
    read_places(&mut r).unwrap();
    r.finish("places").unwrap();
    let back = decoded(&grown);
    assert_eq!(back, vec![p]);
}

/// The stored points are meshed the same by every reader, the mesh holds
/// the hole, and its heights are the stored ones: a plane is a plane.
#[test]
fn the_surface_is_the_stored_field() {
    let f = |x: f64, z: f64| 10.0 + 0.05 * x + 0.02 * z;
    let p = rect_place(0, -40.0, -20.0, 3.75, f);
    let a = PlaceSurface::of(&p).unwrap();
    let mut b = Vec::new();
    write_places(&vec![p.clone()].into(), &mut b);
    let back = decoded(&b);
    let c = PlaceSurface::of(&back[0]).unwrap();
    assert_eq!(a, c, "the same mesh after reading");
    for x in [-39.5, -35.2, -30.0, -24.1, -20.5] {
        for z in [-3.5, -1.0, 2.0, 3.6] {
            let h = a.height_at([x, z]).expect("on the surface");
            assert!((h - f(x, z)).abs() < 1e-4, "{x},{z}: {h}");
        }
    }
    assert!(a.height_at([-30.0, -0.4]).is_none(), "the hole");
    assert!(a.height_at([-30.0, 4.5]).is_none(), "outside");
    assert!(
        a.height_at([-30.0, 1.2]).is_some(),
        "a painted island is surface"
    );
}

/// The hand-over: at a mouth row the ridden height is the strip's, past
/// [`HAND_OVER_M`] the place's, smoothly between – no step, no kink.
#[test]
fn the_hand_over_is_continuous() {
    // The place lies 0.3 m above its strip.
    let p = rect_place(0, 0.0, 20.0, 3.0, |_, _| 10.3);
    let s = PlaceSurface::of(&p).unwrap();
    let strip = || 10.0;
    let at = |x: f64| s.height_on(&p, 0, x, [x, 0.0], strip).unwrap();
    assert!((at(0.0) - 10.0).abs() < 1e-9);
    assert!((at(20.0) - 10.0).abs() < 1e-9);
    assert!((at(HAND_OVER_M) - 10.3).abs() < 1e-5);
    assert!((at(10.0) - 10.3).abs() < 1e-5);
    let mut last = at(0.0);
    let mut x = 0.01;
    while x <= 2.0 {
        let h = at(x);
        assert!(h >= last - 1e-12, "monotone at {x}");
        assert!(h - last < 0.3 * 0.01 * 1.6 + 1e-9, "no step at {x}");
        last = h;
        x += 0.01;
    }
    // Smooth: the slope at the row is nil.
    assert!((at(0.001) - at(0.0)).abs() < 1e-5);
    assert!(s.height_on(&p, 0, 25.0, [25.0, 0.0], strip).is_none());
}

/// The junction set's lookup (what the simulation rides) is the surface
/// (what the renderer draws) of the stored place, blended from the strip.
#[test]
fn the_ridden_height_is_the_drawn_one() {
    let v = [[-50.0, 0.0], [50.0, 0.0]];
    let g = graph(
        &v,
        vec![Road::straight(&v, 0, 1, RoadClass::Primary, 6.0, |d| {
            20.0 + 0.04 * d
        })],
    );
    // The edge runs from x = -50: s = x + 50.
    let f = |x: f64, z: f64| 20.0 + 0.04 * (x + 50.0) + 0.1 + 0.01 * z;
    let mut p = rect_place(0, -10.0, 10.0, 3.0, f);
    p.members[0].s0 = 40.0;
    p.members[0].s1 = 60.0;
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![p.clone()].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let js = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&b).unwrap())));
    let surf = PlaceSurface::of(&p).unwrap();
    // The drawn surface (W2c (2b-4)): the ridden height to the bit; the
    // hand-over's smoothstep drawn in pieces (here a 0.1 m step: within 2 cm).
    let drawn_surf = js.place_surface(&g, 0).unwrap();
    for s in [40.0, 40.4, 41.0, 45.0, 50.0, 58.7, 60.0] {
        let q = [s - 50.0, 1.0];
        let ridden = js.place_height(&g, 0, s, q).unwrap();
        let drawn = drawn_surf.height_at(q).unwrap();
        assert!((ridden - drawn).abs() < 1e-12, "{s}");
        let design = surf
            .height_on(&p, 0, s, q, || js.strip_height(&g, 0, s, q))
            .unwrap();
        assert!((ridden - design).abs() < 0.02, "{s}: {ridden} vs {design}");
    }
    assert!((js.place_height(&g, 0, 50.0, [0.0, 1.0]).unwrap() - f(0.0, 1.0)).abs() < 1e-4);
    assert!((js.place_height(&g, 0, 40.0, [-10.0, 0.0]).unwrap() - 21.6).abs() < 1e-4);
    assert!(
        js.place_height(&g, 0, 30.0, [-20.0, 0.0]).is_none(),
        "outside the run"
    );
}

/// A place whose points lie on whole centimetres and heights on whole
/// millimetres is stored compactly (i16 cm points, u16 mm heights) and
/// reads back to the bit; one that does not is stored in f32.
#[test]
fn whole_centimetres_and_millimetres_are_stored_compactly() {
    let f = |x: f64, z: f64| 512.0 + 0.05 * x + 0.02 * z;
    let wide = rect_place(0, -40.0, -20.0, 3.75, f);
    let mut p = wide.clone();
    for r in p.outer.iter_mut().chain(&mut p.holes).chain(&mut p.painted) {
        for q in &mut r.pts {
            *q = [cm(f64::from(q[0])), cm(f64::from(q[1]))];
        }
    }
    for q in &mut p.inner {
        *q = [cm(f64::from(q[0])), cm(f64::from(q[1]))];
    }
    quantize_heights(&mut p.heights);
    let size = |p: &StoredPlace| {
        let mut b = Vec::new();
        write_places(&vec![p.clone()].into(), &mut b);
        b
    };
    let (bw, bc) = (size(&wide), size(&p));
    assert!(bc.len() * 3 < bw.len() * 2, "{} vs {}", bc.len(), bw.len());
    assert_eq!(decoded(&bc), vec![p.clone()]);
    assert_eq!(decoded(&bw), vec![wide]);
    // Heights to the millimetre.
    let s = PlaceSurface::of(&p).unwrap();
    let h = s.height_at([-30.0, 1.0]).unwrap();
    assert!((h - f(-30.0, 1.0)).abs() < 1e-3, "{h}");
}

// --- W2c (2b-4): the places drawn -------------------------------------------------

/// A straight primary road from x = −50 to 50 climbing 4 % with a place
/// 0.1 m above it over x −10 … 10 (its mouth rows at s = 40 and 60), the
/// junction set with it stored.
fn placed_road() -> (crate::graph::RoadGraph, StoredPlace, JunctionSet) {
    let v = [[-50.0, 0.0], [50.0, 0.0]];
    let g = graph(
        &v,
        vec![Road::straight(&v, 0, 1, RoadClass::Primary, 6.0, |d| {
            20.0 + 0.04 * d
        })],
    );
    let f = |x: f64, z: f64| 20.0 + 0.04 * (x + 50.0) + 0.1 + 0.01 * z;
    let mut p = rect_place(0, -10.0, 10.0, 3.0, f);
    p.members[0].s0 = 40.0;
    p.members[0].s1 = 60.0;
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![p.clone()].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let js = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&b).unwrap())));
    (g, p, js)
}

#[test]
fn checking_an_edge_away_from_a_run_leaves_its_surface_unbuilt() {
    let (g, _, js) = placed_road();
    for k in 0..2 {
        assert!(!js.end_in_place(&g, 0, k));
    }
    assert!(js.place_run_at(0, 40.0 - 2e-6).is_none());
    assert!(js.place_run_at(0, 60.0 + 2e-6).is_none());
    assert_eq!(js.places().unwrap().made(), 0);

    let run = js.place_run_at(0, 40.0 - 0.5e-6).unwrap();
    assert_eq!((run.s0, run.s1), (40.0, 60.0));
    assert_eq!(js.place_run_at(0, 60.0 + 0.5e-6), Some(run));
    assert_eq!(js.place_runs(0), vec![run]);
    assert_eq!(js.places().unwrap().made(), 1);
}

/// The surface the renderer draws is the one the rider rides, at every
/// point of the place (W2c (2b-4)): the junction set's lookup is the drawn
/// triangles; over the hand-over they draw the smoothstep (pieces of at
/// about 0.5 m; within a fifth of the place's step over it, here 0.1 m),
/// and the field elsewhere exactly.
#[test]
fn the_drawn_place_is_ridden_everywhere() {
    let (g, p, js) = placed_road();
    let drawn = js.place_surface(&g, 0).unwrap();
    let field = PlaceSurface::of(&p).unwrap();
    assert!(
        drawn.triangles.len() > field.triangles.len(),
        "the hand-over cut finer"
    );
    let (mut n, mut worst) = (0, 0.0f64);
    let mut x = -9.99;
    while x < 10.0 {
        let mut z = -2.95;
        while z < 3.0 {
            let (q, s) = ([x, z], x + 50.0);
            if let Some(ridden) = js.place_height(&g, 0, s, q) {
                let d = drawn.height_at(q).unwrap();
                assert!((ridden - d).abs() < 1e-12, "{q:?}");
                let design = field
                    .height_on(&p, 0, s, q, || js.strip_height(&g, 0, s, q))
                    .unwrap();
                worst = worst.max((d - design).abs());
                if (s - 40.0).min(60.0 - s) > HAND_OVER_M + 1.0 {
                    assert!((d - field.height_at(q).unwrap()).abs() < 1e-9, "{q:?}");
                }
                n += 1;
            }
            z += 0.37;
        }
        x += 0.23;
    }
    assert!(n > 1000, "{n}");
    assert!(worst < 0.02, "drawn against the smoothstep: {worst} m");
    // At the mouth rows the strip's height (no step), past them none.
    for z in [-3.0, -1.5, 0.0, 2.9] {
        let h = drawn.height_at([-10.0, z]).unwrap();
        assert!(
            (h - js.strip_height(&g, 0, 40.0, [-10.0, z])).abs() < 1e-9,
            "{z}"
        );
    }
    assert!(js.place_height(&g, 0, 39.0, [-11.0, 0.0]).is_none());
}

/// The drawn mesh has no crack: every inner edge is shared by two
/// triangles (no T-junction where the hand-over is cut finer), the rim is
/// the outline and the holes' rims, and the hole stays a hole.
#[test]
fn the_drawn_place_has_no_crack_and_its_holes_stay_holes() {
    let (g, p, js) = placed_road();
    let drawn = js.place_surface(&g, 0).unwrap();
    let mut edges: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for t in &drawn.triangles {
        for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
            *edges.entry((a.min(b), a.max(b))).or_default() += 1;
        }
    }
    assert!(
        edges.values().all(|&c| c <= 2),
        "an edge of three triangles"
    );
    let rim: f64 = edges
        .iter()
        .filter(|(_, c)| **c == 1)
        .map(|((a, b), _)| {
            let (p0, p1) = (drawn.vertices[*a as usize], drawn.vertices[*b as usize]);
            ((p1[0] - p0[0]).powi(2) + (p1[2] - p0[2]).powi(2)).sqrt()
        })
        .sum();
    // The outline 20 × 6 m and the hole 1.2 × 0.4 m.
    assert!((rim - (52.0 + 3.2)).abs() < 1e-6, "rim {rim}");
    // Area: the rectangle less the hole.
    let area: f64 = drawn
        .triangles
        .iter()
        .map(|t| {
            let q = t.map(|i| drawn.vertices[i as usize]);
            0.5 * ((q[1][0] - q[0][0]) * (q[2][2] - q[0][2])
                - (q[2][0] - q[0][0]) * (q[1][2] - q[0][2]))
                .abs()
        })
        .sum();
    assert!((area - (120.0 - 0.48)).abs() < 1e-6, "{area}");
    assert!(
        drawn.height_at([0.0, -0.4]).is_none(),
        "the hole is drawn as a hole"
    );
    assert!(js.place_height(&g, 0, 50.0, [0.0, -0.4]).is_none());
    let _ = p;
}

/// The strips end at the mouth rows (W2c (2b-4)): the road's strip is cut
/// into the pieces outside the place's run, each ending on the place's
/// mouth row with its corners at the height the place has there – no gap
/// and no overlap at the hand-over.
#[test]
fn the_strips_end_on_the_mouth_rows() {
    let (g, _, js) = placed_road();
    let (_, strip) = crate::junction::fixtures::strips(&g).remove(0);
    let pieces = js
        .shape_strip_pieces(&g, 0, &strip.points, strip.width_m / 2.0)
        .expect("cut");
    assert_eq!(pieces.len(), 2);
    let drawn = js.place_surface(&g, 0).unwrap();
    let (a, b) = (&pieces[0], &pieces[1]);
    assert!(a.points.iter().all(|q| q[0] <= -10.0 + 1e-4));
    assert!(b.points.iter().all(|q| q[0] >= 10.0 - 1e-4));
    assert_eq!(a.junction_end, [false, true]);
    assert_eq!(b.junction_end, [true, false]);
    for (row, x) in [(a.rows[a.rows.len() - 1], -10.0f32), (b.rows[0], 10.0)] {
        for c in row {
            assert!((c[0] - x).abs() < 1e-4, "on the row: {c:?}");
            assert!((c[2].abs() - 3.0).abs() < 1e-4, "the row's corner: {c:?}");
            let h = drawn.height_at([f64::from(c[0]), f64::from(c[2])]).unwrap();
            assert!((f64::from(c[1]) - h).abs() < 1e-4, "{c:?}: {h}");
        }
    }
    // The second piece's dress starts where it starts along the strip.
    let want = 60.0 * (1.0f32 + 0.04 * 0.04).sqrt();
    assert!((b.cut_m[0] - want).abs() < 0.01, "{}", b.cut_m[0]);
    // Ridden outside: the strip's own height.
    assert_eq!(js.drawn_height(&g, 0, 30.0, [-20.0, 1.0]), None);
}

/// Packages without places are shaped and ridden as before: no end lies
/// in a place, and the pieces are the shaped strip.
#[test]
fn packages_without_places_are_drawn_as_before() {
    for g in [
        t_junction(RoadClass::Secondary, 0.04, 0.08),
        crate::junction::fixtures::crossing([0.02, -0.03, 0.05, 0.0]),
        crate::junction::fixtures::split(30.0, 6.0, 5.0, 0.03),
        crate::junction::fixtures::dual_carriageway_t(),
    ] {
        for js in [
            JunctionSet::new(&g),
            JunctionSet::with_index(
                &g,
                Some(Arc::new(JunctionIndex::of_set(
                    &g,
                    &JunctionSet::new(&g),
                    0,
                ))),
            ),
        ] {
            assert!(!js.has_places());
            for (ei, s) in crate::junction::fixtures::strips(&g) {
                for k in 0..2 {
                    assert!(!js.end_in_place(&g, ei, k));
                }
                let half = s.width_m / 2.0;
                assert_eq!(
                    js.shape_strip_pieces(&g, ei, &s.points, half),
                    js.shape_strip(&g, ei, &s.points, half).map(|x| vec![x]),
                    "edge {ei}"
                );
            }
        }
    }
}

/// A ring that touches itself (a point twice: the 29 Tenerife places
/// that did not mesh in W2c (2b-3)) is meshed as the loops it makes.
#[test]
fn a_ring_touching_itself_meshes_as_its_loops() {
    let pts: Vec<[f32; 2]> = vec![
        [0.0, 0.0],
        [4.0, -2.0],
        [4.0, 2.0],
        [0.0, 0.0],
        [-4.0, 2.0],
        [-4.0, -2.0],
    ];
    let mut p = StoredPlace {
        flags: PLACE_SOLVED,
        centre: [100.0, 50.0],
        outer: vec![PlaceRing {
            tags: vec![PieceTag::Fillet; pts.len()],
            pts,
        }],
        ..Default::default()
    };
    p.heights = vec![7.0; p.point_count()];
    let tris = mesh(&p).expect("meshed as two loops");
    assert_eq!(tris.len(), 2);
    let s = PlaceSurface::of(&p).unwrap();
    assert!((s.height_at([103.0, 50.0]).unwrap() - 7.0).abs() < 1e-9);
    assert!((s.height_at([97.0, 50.0]).unwrap() - 7.0).abs() < 1e-9);
    assert!(s.height_at([100.0, 51.5]).is_none());
}

/// Two places whose runs overlap on the road between them (s 56 … 60): each
/// point of the overlap is ridden on one of them, the whole overlap on the
/// same one – the bigger road's, here of one road the first
/// ([`super::super::rank`]) –, and that one is drawn there
/// ([`Places::place_on`], `ocw_render::one_surface`). (Until v-next it was the one `s` lies deeper in:
/// a seam across the road where the two differed.)
#[test]
fn where_two_places_overlap_one_of_them_is_ridden() {
    let v = [[-50.0, 0.0], [50.0, 0.0]];
    let g = graph(
        &v,
        vec![Road::straight(&v, 0, 1, RoadClass::Primary, 6.0, |d| {
            20.0 + 0.04 * d
        })],
    );
    let fa = |x: f64, z: f64| 20.0 + 0.04 * (x + 50.0) + 0.1 + 0.01 * z;
    let fb = |x: f64, z: f64| 20.0 + 0.04 * (x + 50.0) + 0.3 - 0.01 * z;
    let mut a = rect_place(0, -10.0, 10.0, 3.0, fa);
    (a.members[0].s0, a.members[0].s1) = (40.0, 60.0);
    let mut b = rect_place(0, 6.0, 26.0, 3.0, fb);
    (b.members[0].s0, b.members[0].s1) = (56.0, 76.0);
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![a, b].into();
    let mut bytes = Vec::new();
    write_junctions(&index, &mut bytes);
    let js = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&bytes).unwrap())));
    let (sa, sb) = (
        js.place_surface(&g, 0).unwrap(),
        js.place_surface(&g, 1).unwrap(),
    );
    assert!(js.place_rank(&g, 0) < js.place_rank(&g, 1));
    for s in [56.5, 57.2, 58.8, 59.5] {
        for z in [-2.5, 0.0, 2.5] {
            let q = [s - 50.0, z];
            let (ha, hb) = (sa.height_at(q), sb.height_at(q));
            assert!(ha.is_some() && hb.is_some(), "{q:?}");
            let ridden = js.place_height(&g, 0, s, q).unwrap();
            assert!((ridden - ha.unwrap()).abs() < 1e-12, "{q:?}");
        }
    }
    // Away from the overlap each place is drawn whole.
    assert!(sa.height_at([-5.0, 1.0]).is_some() && sb.height_at([20.0, 1.0]).is_some());
}
