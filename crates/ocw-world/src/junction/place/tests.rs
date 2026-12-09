//! The place record of `JNCT` layout 6 (spec 4.8.10 W2c (2b-3)).

use std::sync::Arc;

use super::*;
use crate::graph::RoadClass;
use crate::junction::JunctionSet;
use crate::junction::fixtures::{Road, graph, t_junction};
use crate::junction::section::{JunctionIndex, read_junctions, write_junctions};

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
        sides: vec![
            PlaceSide {
                edge,
                left: false,
                sidewalk_m: 2.0,
                kerb_m: 0.12,
            },
            PlaceSide {
                edge,
                left: true,
                sidewalk_m: 0.0,
                kerb_m: 0.12,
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
    ];
    // Not solved: no heights written.
    index.places[1].flags &= !PLACE_SOLVED;
    index.places[1].heights.clear();
    let mut six = Vec::new();
    write_junctions(&index, &mut six);
    assert_eq!(six[0], 6);
    let back = read_junctions(&six).unwrap();
    assert_eq!(back, index);
    assert!(back.places[0].solved() && !back.places[1].solved());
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
    write_places(std::slice::from_ref(&p), &mut b);
    // Grow the record by three bytes.
    let len = u32::from_le_bytes(b[4..8].try_into().unwrap());
    let mut grown = b[..4].to_vec();
    grown.extend((len + 3).to_le_bytes());
    grown.extend(&b[8..]);
    grown.extend([1, 2, 3]);
    let mut r = Bytes::new(&grown);
    let back = read_places(&mut r).unwrap();
    r.finish("places").unwrap();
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
    write_places(std::slice::from_ref(&p), &mut b);
    let back = read_places(&mut Bytes::new(&b)).unwrap();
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
    index.places = vec![p.clone()];
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let js = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&b).unwrap())));
    let surf = PlaceSurface::of(&p).unwrap();
    for s in [40.0, 40.4, 41.0, 45.0, 50.0, 58.7, 60.0] {
        let q = [s - 50.0, 1.0];
        let ridden = js.place_height(&g, 0, s, q).unwrap();
        let drawn = surf
            .height_on(&p, 0, s, q, || js.strip_height(&g, 0, s, q))
            .unwrap();
        assert!((ridden - drawn).abs() < 1e-12, "{s}");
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
        write_places(std::slice::from_ref(p), &mut b);
        b
    };
    let (bw, bc) = (size(&wide), size(&p));
    assert!(bc.len() * 3 < bw.len() * 2, "{} vs {}", bc.len(), bw.len());
    assert_eq!(read_places(&mut Bytes::new(&bc)).unwrap(), vec![p.clone()]);
    assert_eq!(read_places(&mut Bytes::new(&bw)).unwrap(), vec![wide]);
    // Heights to the millimetre.
    let s = PlaceSurface::of(&p).unwrap();
    let h = s.height_at([-30.0, 1.0]).unwrap();
    assert!((h - f(-30.0, 1.0)).abs() < 1e-3, "{h}");
}
