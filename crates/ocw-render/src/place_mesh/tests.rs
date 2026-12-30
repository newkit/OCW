//! The places drawn (spec 4.8.10 W2c (2b-4)): at the layer the rider sees
//! them – the tile's road meshes as the renderer builds them.

use super::*;
use crate::junction_mesh::{PackageJunctions, shape_tile, shaped_meshes};
use crate::road_mesh::{RoadContext, decode_b};
use ocw_world::TileKey;
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph};
use ocw_world::junction::place::{PLACE_SOLVED, PlaceMember, PlaceMouth, PlaceSide};
use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
use ocw_world::road_dress::MarkingStyle;

const SIZE: f64 = 1000.0;
const C: [f64; 2] = [500.0, 500.0];

/// A T in the middle of tile (0, 0): a secondary road along x climbing
/// 3 % (two edges, split at the T), a residential road to +z climbing 5 %.
fn t_graph() -> RoadGraph {
    let v = [
        C,
        [C[0] - 120.0, C[1]],
        [C[0] + 120.0, C[1]],
        [C[0], C[1] + 120.0],
    ];
    graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Secondary, 7.5, |s| (s - 120.0) * 0.03),
            Road::straight(&v, 0, 2, RoadClass::Secondary, 7.5, |s| s * 0.03),
            Road::straight(&v, 0, 3, RoadClass::Tertiary, 6.0, |s| s * 0.05),
        ],
    )
}

/// The field of the T's place: 2 cm above the main road.
fn field(q: [f64; 2]) -> f64 {
    0.03 * (q[0] - C[0]) + 0.02
}

fn seg_d(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let ab = [b[0] - a[0], b[1] - a[1]];
    let t = (((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / (ab[0] * ab[0] + ab[1] * ab[1]))
        .clamp(0.0, 1.0);
    ((a[0] + ab[0] * t - p[0]).powi(2) + (a[1] + ab[1] * t - p[1]).powi(2)).sqrt()
}

fn inside(poly: &[[f64; 2]], q: [f64; 2]) -> bool {
    let mut c = false;
    let n = poly.len();
    for i in 0..n {
        let (a, b) = (poly[i], poly[(i + 1) % n]);
        if (a[1] > q[1]) != (b[1] > q[1])
            && q[0] < a[0] + (q[1] - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
        {
            c = !c;
        }
    }
    c
}

/// The T's outline (package metres, counter-clockwise) and its pieces.
fn t_outline() -> (Vec<[f64; 2]>, Vec<PieceTag>) {
    let p = |x: f64, z: f64| [C[0] + x, C[1] + z];
    (
        vec![
            p(-20.0, -3.75),
            p(20.0, -3.75),
            p(20.0, 3.75),
            p(3.0, 3.75),
            p(3.0, 15.0),
            p(-3.0, 15.0),
            p(-3.0, 3.75),
            p(-20.0, 3.75),
        ],
        vec![
            PieceTag::Side(0),
            PieceTag::Mouth(1),
            PieceTag::Side(1),
            PieceTag::Side(2),
            PieceTag::Mouth(2),
            PieceTag::Side(3),
            PieceTag::Fillet,
            PieceTag::Mouth(0),
        ],
    )
}

/// The T's place: its three members from the T out to their mouth rows
/// (20, 20 and 15 m), its junction surface taken in, a grid of inner
/// points, the field 2 cm above the main road.
fn t_place(g: &RoadGraph) -> StoredPlace {
    let centre = [C[0], C[1] + 3.0];
    let off = |q: [f64; 2]| [(q[0] - centre[0]) as f32, (q[1] - centre[1]) as f32];
    let (ring, tags) = t_outline();
    let patch = JunctionSet::new(g)
        .own_patch(g, 0)
        .expect("the T's surface")
        .vertex;
    let side = |edge, left| PlaceSide {
        edge,
        left,
        sidewalk_m: 2.0,
        kerb_m: 0.12,
    };
    let mut p = StoredPlace {
        flags: PLACE_SOLVED,
        centre,
        arms: 3,
        members: vec![
            PlaceMember {
                edge: 0,
                s0: 100.0,
                s1: 120.0,
                inner: false,
                open: [true, false],
            },
            PlaceMember {
                edge: 1,
                s0: 0.0,
                s1: 20.0,
                inner: false,
                open: [false, true],
            },
            PlaceMember {
                edge: 2,
                s0: 0.0,
                s1: 15.0,
                inner: false,
                open: [false, true],
            },
        ],
        surfaces: vec![patch],
        mouths: vec![
            PlaceMouth {
                edges: vec![0],
                row: [off(ring[7]), off(ring[0])],
                out: [-1.0, 0.0],
            },
            PlaceMouth {
                edges: vec![1],
                row: [off(ring[1]), off(ring[2])],
                out: [1.0, 0.0],
            },
            PlaceMouth {
                edges: vec![2],
                row: [off(ring[4]), off(ring[5])],
                out: [0.0, 1.0],
            },
        ],
        sides: vec![side(0, false), side(1, true), side(2, false), side(2, true)],
        outer: vec![PlaceRing {
            pts: ring.iter().map(|&q| off(q)).collect(),
            tags,
        }],
        ..Default::default()
    };
    let mut x = -19.0;
    while x < 20.0 {
        let mut z = -3.5;
        while z < 15.0 {
            let q = [C[0] + x, C[1] + z];
            let clear =
                (0..ring.len()).all(|k| seg_d(q, ring[k], ring[(k + 1) % ring.len()]) > 0.3);
            if inside(&ring, q) && clear {
                p.inner.push(off(q));
            }
            z += 1.5;
        }
        x += 1.5;
    }
    p.heights = p.points().iter().map(|&q| field(q) as f32).collect();
    p
}

/// The T's junctions with its place stored (JNCT layout 6).
fn t_junctions(g: &RoadGraph) -> PackageJunctions {
    let mut index = JunctionIndex::of_set(g, &JunctionSet::new(g), 0);
    index.places = vec![t_place(g)].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let mut pj = PackageJunctions::of_graph(g, SIZE);
    pj.set = JunctionSet::with_index(g, Some(Arc::new(read_junctions(&b).unwrap())));
    pj.index_places(SIZE);
    pj
}

fn ctx<'a>(
    style: &'a MarkingStyle,
    ground: &'a dyn Fn(f32, f32) -> Option<f32>,
) -> RoadContext<'a> {
    RoadContext {
        colours: None,
        ground,
        deck: &|_| false,
        style,
        dead_ends: &[],
        clip: None,
        passages: None,
    }
}

/// The drawn height of mesh `m` at `q` (its triangles, less the lift).
fn mesh_height(m: &MeshArrays, q: [f64; 2], lift: f32) -> Option<f64> {
    for t in m.indices.chunks(3) {
        let p = [0, 1, 2].map(|k| m.positions[t[k] as usize]);
        let (a, b, c) = (p[0], p[1], p[2]);
        let d = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
        if d.abs() < 1e-9 {
            continue;
        }
        let (qx, qz) = (q[0] as f32, q[1] as f32);
        let w1 = ((qx - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (qz - a[2])) / d;
        let w2 = ((b[0] - a[0]) * (qz - a[2]) - (qx - a[0]) * (b[2] - a[2])) / d;
        let w0 = 1.0 - w1 - w2;
        if w0 >= -1e-5 && w1 >= -1e-5 && w2 >= -1e-5 {
            return Some(f64::from(w0 * a[1] + w1 * b[1] + w2 * c[1] - lift));
        }
    }
    None
}

/// The place's surface as the tile draws it is the one the rider rides:
/// at every point of the T the drawn triangles' height is the junction
/// set's ridden height; the junction surface it takes in is not drawn.
#[test]
fn a_place_is_drawn_as_it_is_ridden() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let key = TileKey { x: 0, z: 0 };
    let t = shape_tile(&g, &pj, key, SIZE, &strips, &style);
    assert!(
        t.patches.is_empty(),
        "the taken-in junction surface is not drawn"
    );
    assert_eq!(t.places.len(), 1);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let mut m = MeshArrays::default();
    place_mesh(&mut m, &g, &t.places[0], &c);
    let (ring, _) = t_outline();
    let mut n = 0;
    let mut x = -19.9;
    while x < 20.0 {
        let mut z = -3.7;
        while z < 15.0 {
            let q = [C[0] + x, C[1] + z];
            if inside(&ring, q) {
                let (e, s) = if z > 3.75 {
                    (2, z)
                } else if x < 0.0 {
                    (0, x + 120.0)
                } else {
                    (1, x)
                };
                let ridden = pj.set.place_height(&g, e, s, q).expect("ridden");
                let drawn = mesh_height(&m, q, crate::ROAD_SURFACE_LIFT_M).expect("drawn");
                assert!((ridden - drawn).abs() < 1e-4, "{q:?}: {ridden} vs {drawn}");
                n += 1;
            }
            z += 0.41;
        }
        x += 0.53;
    }
    assert!(n > 500, "{n}");
}

/// A track runs along its tile's edge, and the T's place begins 0.6 m behind
/// that edge: the track's verge, 1.75 m wide, ends where the place begins. It
/// lay on it (Black Forest north, tile (-1, -13), 2026-12-28): the tile
/// asked only for the places whose box touched its own.
#[test]
fn a_verge_ends_at_a_place_just_behind_the_tiles_edge() {
    // The tiles' edge at z = 495.65; the place reaches from 496.25 on.
    const EDGE: f64 = C[1] - 3.75 - 0.6;
    let v = [
        C,
        [C[0] - 120.0, C[1]],
        [C[0] + 120.0, C[1]],
        [C[0], C[1] + 120.0],
        [C[0] + 2.0, EDGE - 1.35],
        [C[0] + 60.0, EDGE - 1.35],
    ];
    let g = graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Secondary, 7.5, |s| (s - 120.0) * 0.03),
            Road::straight(&v, 0, 2, RoadClass::Secondary, 7.5, |s| s * 0.03),
            Road::straight(&v, 0, 3, RoadClass::Tertiary, 6.0, |s| s * 0.05),
            Road::straight(&v, 4, 5, RoadClass::Track, 2.0, |s| (s + 2.0) * 0.03),
        ],
    );
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![t_place(&g)].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let mut pj = PackageJunctions::of_graph(&g, EDGE);
    pj.set = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&b).unwrap())));
    pj.index_places(EDGE);
    let track: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .filter(|s| s.class == RoadClass::Track)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 1, z: 0 }, EDGE, &track, &style);
    assert!(t.places.is_empty(), "the next tile draws it");
    let ground = |x: f32, _: f32| Some((x - C[0] as f32) * 0.03 - 0.85);
    let c = ctx(&style, &ground);
    let on_the_place = |settle: bool| {
        let mut m = crate::junction_mesh::drawn_tile(&t, &c, settle)
            .meshes
            .roads;
        let verge: Vec<u32> = m
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 == Kind::Shoulder as u8)
            .flatten()
            .copied()
            .collect();
        m.indices = verge;
        (4..19)
            .filter(|x| {
                let q = [C[0] + f64::from(*x), C[1] - 3.75 + 0.1];
                mesh_height(&m, q, crate::ROAD_SURFACE_LIFT_M).is_some()
            })
            .count()
    };
    assert_eq!(on_the_place(false), 15, "the verge is wide enough");
    assert_eq!(on_the_place(true), 0);
}

/// The strips meet the place at its mouth rows: each ends on its row, at
/// the place's drawn height there – no gap, no overlap; nothing of a
/// strip lies inside the place.
#[test]
fn the_strips_meet_the_place_at_its_mouth_rows() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let mut m = MeshArrays::default();
    place_mesh(&mut m, &g, &t.places[0], &c);
    let (ring, _) = t_outline();
    let rows = [(ring[7], ring[0]), (ring[1], ring[2]), (ring[4], ring[5])];
    let mut met = 0;
    for (s, r) in t.strips.iter().zip(&t.rows) {
        let r = r.as_ref().expect("shaped");
        for p in &s.points {
            let q = [f64::from(p[0]), f64::from(p[2])];
            let deep = inside(&ring, q)
                && (0..ring.len()).all(|k| seg_d(q, ring[k], ring[(k + 1) % ring.len()]) > 1e-3);
            assert!(!deep, "a strip point inside the place: {q:?}");
        }
        for end in [r[0], r[r.len() - 1]] {
            let on = rows.iter().any(|(a, b)| {
                end.iter()
                    .all(|c| seg_d([f64::from(c[0]), f64::from(c[2])], *a, *b) < 1e-3)
            });
            if !on {
                continue;
            }
            met += 1;
            for corner in end {
                let q = [f64::from(corner[0]), f64::from(corner[2])];
                let h = mesh_height(&m, q, crate::ROAD_SURFACE_LIFT_M).expect("on the place");
                assert!(
                    (f64::from(corner[1]) - h).abs() < 1e-4,
                    "{q:?}: {} vs {h}",
                    corner[1]
                );
            }
        }
    }
    assert_eq!(met, 3, "every strip ends on its mouth row");
}

/// The lane lines end where they meet another member's lane (Q3 (a)): the
/// side road's lines stop at the main road's edge, the main road's edge
/// line breaks where the side road leaves and runs on on the other side,
/// its centre line runs through.
#[test]
fn the_lane_lines_end_where_they_meet_another_lane() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let mut m = MeshArrays::default();
    place_markings(&mut m, &g, &t.places[0], &c);
    assert!(!m.positions.is_empty());
    let mut side_road = 0;
    let (mut gap_edge, mut far_edge, mut through_centre) = (false, false, false);
    for (p, (uv, b)) in m.positions.iter().zip(m.uvs.iter().zip(&m.uvs_b)) {
        let (x, z) = (f64::from(p[0]) - C[0], f64::from(p[2]) - C[1]);
        let (_, kind, extra) = decode_b(b[0]);
        assert_eq!(kind, Kind::Crossing as u8);
        assert!(extra & LANE_LINES_EXTRA != 0);
        let code = MarkCode::decode(b[1] as u32, extra & 1023);
        // The side road's ribbon (6 m wide): beyond the main road's edge.
        if z > 3.8 || (x.abs() <= 3.0 + 1e-3 && z > 3.74 && uv[0].abs() <= 3.0) {
            if z > 3.8 {
                side_road += 1;
            }
            continue;
        }
        assert!((-3.75 - 1e-3..=3.75 + 1e-3).contains(&z), "{x}, {z}");
        if x.abs() < 1.5 && z > 0.0 && !code.edge_lines {
            gap_edge = true;
        }
        if x.abs() > 6.0 && z > 0.0 && code.edge_lines {
            far_edge = true;
        }
        if x.abs() < 0.6 && code.centre != CentreLine::None {
            through_centre = true;
        }
    }
    assert!(side_road > 0);
    assert!(gap_edge, "the edge line breaks where the side road leaves");
    assert!(far_edge, "and runs on beyond it");
    assert!(through_centre, "the centre line runs through");
}

/// Twin zebras (v8.84): two zebras of one footway on the touching
/// carriageways of a place become one across both, named by the higher
/// road; a third farther off, one of another place and one of an arm
/// meeting at a right angle stay (W2c (4)).
#[test]
fn twin_zebras_become_one() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let surface = pj.set.place_surface(&g, 0).unwrap();
    let zd = |edge: usize, class, at: [f64; 2], place, dir: [f64; 2]| PlaceCrossing {
        place,
        surface: surface.clone(),
        edge,
        class,
        at,
        dir,
        half: 3.0,
        kind: CrossingKind::Zebra,
        side: Half::Both,
        merged: 1,
        s: 0.0,
        run: [0.0, 0.0],
        open: [false; 2],
        edges: Vec::new(),
    };
    let z = |edge: usize, class, at: [f64; 2], place| zd(edge, class, at, place, [1.0, 0.0]);
    let out = merge_twin_zebras(vec![
        z(5, RoadClass::Residential, [100.0, 5.5], 0),
        z(4, RoadClass::Secondary, [100.5, 0.0], 0),
        z(6, RoadClass::Secondary, [100.0, 20.0], 0),
        z(7, RoadClass::Secondary, [100.0, 4.0], 1),
        // An arm meeting at a right angle, 4 m off: two zebras (W2c (4)).
        zd(8, RoadClass::Tertiary, [103.0, 20.0], 0, [0.0, 1.0]),
    ]);
    assert_eq!(out.len(), 4);
    assert!(out.iter().any(|c| c.edge == 8 && c.merged == 1));
    let m = out.iter().find(|c| c.merged == 2).expect("merged");
    assert_eq!(m.edge, 4, "named by the higher road");
    assert_eq!(m.edges, vec![4, 5]);
    // Across both: z from −3 to 8.5, halfway along.
    assert!((m.half - 5.75).abs() < 1e-9, "{}", m.half);
    assert!((m.at[1] - 2.75).abs() < 1e-9);
    assert!((m.at[0] - 100.25).abs() < 1e-9);
}

/// Old packages: no place, no crossing on one, nothing drawn differently.
#[test]
fn packages_without_places_draw_no_places() {
    let g = t_graph();
    let pj = PackageJunctions::of_graph(&g, SIZE);
    assert!(!pj.set.has_places());
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    assert!(t.places.is_empty() && t.crossings.is_empty());
    assert_eq!(t.patches.len(), 1, "the junction surface as before");
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let before = shaped_meshes(&t, &ctx(&style, &ground));
    // The same as the junction surfaces alone.
    assert!(!before.roads.positions.is_empty());
}

/// tD1 (Tenerife, touch-vs-junction study): a road enters a place 2 m
/// before its way split, the next edge of the same way runs on in line to
/// the junction. The mouth row's middle lay in line with the next edge,
/// just past its start (the run's end is an `f32`, a hair beyond the
/// row's station), and the hand-over took that edge's height at the split
/// – the drawn place dropped 0.3 m below the strip across the middle of
/// the row and a green wedge of terrain showed through the road. The
/// drawn place now meets the strip's end row all across it.
#[test]
fn a_mouth_row_in_line_with_a_way_split_meets_its_strip() {
    // 0: the T; 1: the way split 5 m before it; 2, 3, 4: the far ends.
    let v = [
        C,
        [C[0] - 5.0, C[1]],
        [C[0] - 120.0, C[1]],
        [C[0] + 120.0, C[1]],
        [C[0], C[1] + 120.0],
    ];
    // The road from 2 falls 15 % to the split, flat from there.
    let g = graph(
        &v,
        vec![
            Road::straight(&v, 2, 1, RoadClass::Residential, 5.0, |s| {
                (115.0 - s) * 0.15
            }),
            Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, |_| 0.0),
            Road::straight(&v, 0, 4, RoadClass::Residential, 5.0, |_| 0.0),
        ],
    );
    // The run's start as stored rounds up past the row's station.
    let s0_row = 113.000_004_f64;
    let s0 = s0_row as f32;
    assert!(
        f64::from(s0) > s0_row + 1e-6,
        "the f32 run end lies past the row"
    );
    let x0 = s0_row - 120.0;
    let p = |x: f64, z: f64| [C[0] + x, C[1] + z];
    let ring = vec![
        p(x0, -2.5),
        p(20.0, -2.5),
        p(20.0, 2.5),
        p(2.5, 2.5),
        p(2.5, 15.0),
        p(-2.5, 15.0),
        p(-2.5, 2.5),
        p(x0, 2.5),
    ];
    let tags = vec![
        PieceTag::Side(0),
        PieceTag::Mouth(1),
        PieceTag::Side(1),
        PieceTag::Side(2),
        PieceTag::Mouth(2),
        PieceTag::Side(3),
        PieceTag::Fillet,
        PieceTag::Mouth(0),
    ];
    let centre = [C[0], C[1] + 2.0];
    let off = |q: [f64; 2]| [(q[0] - centre[0]) as f32, (q[1] - centre[1]) as f32];
    let patch = JunctionSet::new(&g).own_patch(&g, 0).expect("the T").vertex;
    let member = |edge, s0, s1, open| PlaceMember {
        edge,
        s0,
        s1,
        inner: false,
        open,
    };
    let side = |edge, left| PlaceSide {
        edge,
        left,
        sidewalk_m: 0.0,
        kerb_m: 0.0,
    };
    let mut place = StoredPlace {
        flags: PLACE_SOLVED,
        centre,
        arms: 3,
        // As tD1's: the split's next edge is open at the split.
        members: vec![
            member(0, s0, 115.0, [true, false]),
            member(1, 0.0, 5.0, [true, false]),
            member(2, 0.0, 20.0, [false, true]),
            member(3, 0.0, 15.0, [false, true]),
        ],
        surfaces: vec![patch],
        mouths: vec![
            PlaceMouth {
                edges: vec![0],
                row: [off(ring[7]), off(ring[0])],
                out: [-1.0, 0.0],
            },
            PlaceMouth {
                edges: vec![2],
                row: [off(ring[1]), off(ring[2])],
                out: [1.0, 0.0],
            },
            PlaceMouth {
                edges: vec![3],
                row: [off(ring[4]), off(ring[5])],
                out: [0.0, 1.0],
            },
        ],
        sides: vec![side(0, false), side(2, true), side(3, false), side(3, true)],
        outer: vec![PlaceRing {
            pts: ring.iter().map(|&q| off(q)).collect(),
            tags,
        }],
        ..Default::default()
    };
    let mut x = x0 + 1.0;
    while x < 20.0 {
        let mut z = -2.0;
        while z < 15.0 {
            let q = p(x, z);
            let clear =
                (0..ring.len()).all(|k| seg_d(q, ring[k], ring[(k + 1) % ring.len()]) > 0.3);
            if inside(&ring, q) && clear {
                place.inner.push(off(q));
            }
            z += 1.0;
        }
        x += 1.0;
    }
    // The field: level with the flat roads.
    place.heights = place.points().iter().map(|_| 0.0f32).collect();
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![place].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let mut pj = PackageJunctions::of_graph(&g, SIZE);
    pj.set = JunctionSet::with_index(&g, Some(Arc::new(read_junctions(&b).unwrap())));
    pj.index_places(SIZE);

    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    assert_eq!(t.places.len(), 1, "the place is drawn");
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let mut m = MeshArrays::default();
    place_mesh(&mut m, &g, &t.places[0], &c);
    // The strip of edge 0 ends on the row at its own height (0.3 m).
    let end = t
        .strips
        .iter()
        .zip(&t.rows)
        .zip(&t.owners)
        .find_map(|((_, r), o)| match o {
            crate::junction_mesh::Owner::Edge(0) => r.as_ref().map(|r| r[r.len() - 1]),
            _ => None,
        })
        .expect("edge 0's strip");
    assert!(
        (f64::from(end[0][0]) - p(x0, 0.0)[0]).abs() < 1e-3,
        "{end:?}"
    );
    let strip_h = f64::from(end[0][1] + end[1][1]) / 2.0;
    assert!((strip_h - 0.3).abs() < 0.01, "{strip_h}");
    // All across the row and 2 cm inside the place: the strip's height
    // (the hand-over then falls along 0.5 m pieces toward the field).
    let mut worst: f64 = 0.0;
    let mut z = -2.4;
    while z <= 2.4 + 1e-9 {
        for inset in [0.0, 0.02] {
            let q = p(x0 + inset, z);
            let h = mesh_height(&m, q, crate::ROAD_SURFACE_LIFT_M).expect("drawn");
            worst = worst.max((h - strip_h).abs());
        }
        z += 0.1;
    }
    assert!(
        worst < 0.02,
        "the drawn place leaves the strip's end row by {worst:.3} m"
    );
}

/// The places of a package as drawn (spec 4.8.10 W2c (2b-4); run on a
/// build machine: `OCW_PLACES_PKG=path cargo test -p ocw-render --release
/// --lib places_of_a_package -- --ignored --nocapture`, with
/// `OCW_PLACES_TILES=1` every tile shaped for the crossings): how many are
/// drawn and how many fall back, the hand-over drawn against its
/// smoothstep, the triangles, the junction surfaces taken in, the twin
/// zebras.
#[test]
#[ignore = "needs a world package"]
fn places_of_a_package() {
    use ocw_world::junction::place::{PlaceSurface, mesh};
    let Ok(path) = std::env::var("OCW_PLACES_PKG") else {
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    let g = pkg.graph.clone().unwrap();
    let pj = PackageJunctions::new(&pkg).unwrap();
    let recs = pj.set.stored_places();
    let solved = recs.iter().filter(|r| r.solved()).count();
    let unsolved_meshing = recs
        .iter()
        .filter(|r| !r.solved() && mesh(r).is_some())
        .count();
    let t0 = std::time::Instant::now();
    let (mut drawn, mut tri_field, mut tri_drawn) = (0usize, 0usize, 0usize);
    let mut fallback: Vec<usize> = Vec::new();
    for (i, r) in recs.iter().enumerate() {
        if !r.solved() {
            continue;
        }
        match pj.set.place_surface(&g, i) {
            Some(d) => {
                drawn += 1;
                tri_drawn += d.triangles.len();
                tri_field += PlaceSurface::of(r).map_or(0, |f| f.triangles.len());
            }
            None => fallback.push(i),
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    eprintln!(
        "places: {} stored, {solved} solved, {} not solved ({unsolved_meshing} of them mesh now), {drawn} drawn, {} solved but not meshed (fallback) {:?}; surfaces made in {secs:.1} s; triangles {tri_field} field -> {tri_drawn} drawn",
        recs.len(),
        recs.len() - solved,
        fallback.len(),
        &fallback[..fallback.len().min(10)],
    );
    // The hand-over: drawn against its smoothstep, along the members' open
    // ends (centre and ± half the half width, every 0.1 m).
    let mut dev: Vec<f64> = Vec::new();
    let mut ridden_off = 0.0f64;
    let mut bad_places = std::collections::BTreeSet::new();
    let mut worst_at = (0.0f64, [0.0f64; 2], 0usize, 0u32, 0.0f64, 0.0f64, 0.0f64);
    for (i, r) in recs.iter().enumerate() {
        let (Some(d), Some(f)) = (pj.set.place_surface(&g, i), PlaceSurface::of(r)) else {
            continue;
        };
        for (mi, m) in r.members.iter().enumerate() {
            let e = &g.edges[m.edge as usize];
            if e.points.len() < 2 {
                continue;
            }
            let cum = ocw_world::junction::cumulative_lengths(&e.points);
            let (s0, s1) = (f64::from(m.s0), f64::from(m.s1));
            let blend = ocw_world::junction::place::HAND_OVER_M.min((s1 - s0) / 2.0);
            for (k, a, dir) in [(0, s0, 1.0), (1, s1, -1.0)] {
                if !m.open[k] {
                    continue;
                }
                let mut t = 0.0;
                while t <= blend {
                    let s = a + dir * t;
                    let (c, fw) = ocw_world::junction::frame_at(&e.points, &cum, s);
                    for off in [-0.25, 0.0, 0.25] {
                        let u = off * e.width_m;
                        let q = [c[0] - fw[1] * u, c[1] + fw[0] * u];
                        let (Some(dh), Some(want)) = (
                            d.height_at(q),
                            f.height_on(r, mi, s, q, || {
                                pj.set.strip_height(&g, m.edge as usize, s, q)
                            }),
                        ) else {
                            continue;
                        };
                        dev.push((dh - want).abs());
                        if (dh - want).abs() > 0.1 {
                            bad_places.insert(i);
                        }
                        if (dh - want).abs() > worst_at.0 {
                            worst_at = ((dh - want).abs(), q, i, m.edge, s, dh, want);
                        }
                        if let Some(rh) = pj.set.place_height(&g, m.edge as usize, s, q)
                            && pj
                                .set
                                .place_runs(m.edge as usize)
                                .iter()
                                .filter(|x| s >= x.s0 && s <= x.s1)
                                .count()
                                == 1
                        {
                            ridden_off = ridden_off.max((rh - dh).abs());
                        }
                    }
                    t += 0.1;
                }
            }
        }
    }
    dev.sort_by(f64::total_cmp);
    let q = |p: f64| {
        dev.get(((dev.len() as f64 - 1.0) * p) as usize)
            .copied()
            .unwrap_or(0.0)
    };
    eprintln!(
        "hand-over: {} samples, drawn against the smoothstep median {:.4} mm, p99 {:.3} mm, max {:.2} mm; ridden against drawn max {:.6} mm",
        dev.len(),
        1e3 * q(0.5),
        1e3 * q(0.99),
        1e3 * q(1.0),
        1e3 * ridden_off
    );
    eprintln!("hand-over worst (off, point, place, edge, s, drawn, design): {worst_at:?}");
    eprintln!(
        "hand-over samples over 2 cm: {}, over 10 cm: {} in {} places",
        dev.iter().filter(|d| **d > 0.02).count(),
        dev.iter().filter(|d| **d > 0.1).count(),
        bad_places.len()
    );
    {
        let (_, q, i, _, _, _, _) = worst_at;
        let r = &recs[i];
        let f = PlaceSurface::of(r).unwrap();
        eprintln!("  field there {:?}", f.height_at(q));
        eprintln!(
            "  mouths {:?}",
            r.mouths.iter().map(|m| m.edges.clone()).collect::<Vec<_>>()
        );
        for (mi, m) in r.members.iter().enumerate() {
            let e = &g.edges[m.edge as usize];
            let cum = ocw_world::junction::cumulative_lengths(&e.points);
            let (s, d) = ocw_world::junction::placed::station(e, &cum, q);
            eprintln!(
                "  member {mi} {m:?} width {} station s {s:.2} d {d:.2} strip {:.3} design {:?}",
                e.width_m,
                pj.set.strip_height(&g, m.edge as usize, s, q),
                f.height_on(r, mi, s, q, || pj.set.strip_height(
                    &g,
                    m.edge as usize,
                    s,
                    q
                ))
            );
        }
    }
    // Overlapping runs of two places: the triangles a deeper place holds.
    let (mut sharing, mut dropped) = (0usize, 0usize);
    for i in 0..recs.len() {
        let (Some(d), Some(s)) = (pj.set.place_surface(&g, i), pj.set.place_shown(&g, i)) else {
            continue;
        };
        if s.triangles.len() < d.triangles.len() {
            sharing += 1;
            dropped += d.triangles.len() - s.triangles.len();
        }
    }
    eprintln!("overlapping runs: {sharing} places give {dropped} triangles to a deeper place");
    let taken = (0..g.vertices.len())
        .filter_map(|v| pj.set.own_patch(&g, v))
        .filter(|p| pj.set.patch_place(p.vertex).is_some())
        .count();
    eprintln!("junction surfaces taken in by drawn places (not drawn): {taken}");
    // The golden places: the knot 2359 and the split at vertex 14490.
    for (name, pick) in [
        (
            "knot",
            Box::new(|r: &StoredPlace| {
                r.members.iter().any(|m| m.edge == 10517)
                    && r.members.iter().any(|m| m.edge == 44662)
            }) as Box<dyn Fn(&StoredPlace) -> bool>,
        ),
        (
            "split 14490",
            Box::new(|r: &StoredPlace| {
                r.members
                    .iter()
                    .filter(|m| {
                        let e = &g.edges[m.edge as usize];
                        e.from.0 == 14490 || e.to.0 == 14490
                    })
                    .count()
                    >= 3
            }),
        ),
    ] {
        if let Some(i) = recs.iter().position(|r| pick(r)) {
            let r = &recs[i];
            let d = pj.set.place_surface(&g, i);
            eprintln!(
                "{name}: place {i} at ({:.1}, {:.1}), {} members, {} mouths, {} holes, {} painted, drawn {}, {} triangles",
                r.centre[0],
                r.centre[1],
                r.members.len(),
                r.mouths.len(),
                r.holes.len(),
                r.painted.len(),
                d.is_some(),
                d.map_or(0, |d| d.triangles.len())
            );
        }
    }
    if std::env::var("OCW_PLACES_TILES").is_err() {
        return;
    }
    let style = MarkingStyle::default();
    let (mut cut, mut on_places, mut zebras, mut twins, mut tiles) = (0, 0, 0, 0, 0);
    let t1 = std::time::Instant::now();
    for (key, tile) in &pkg.tiles {
        let t = shape_tile(
            &g,
            &pj,
            *key,
            f64::from(pkg.tile_size_m),
            &tile.roads,
            &style,
        );
        tiles += 1;
        cut += t.strips.len().saturating_sub(tile.roads.len());
        on_places += t.crossings.len();
        zebras += t
            .crossings
            .iter()
            .filter(|c| c.kind == CrossingKind::Zebra)
            .count();
        let merged = merge_twin_zebras(t.crossings.clone());
        twins += merged.iter().filter(|c| c.merged > 1).count();
    }
    eprintln!(
        "tiles: {tiles} shaped in {:.1} s, {cut} more strip pieces, {on_places} crossings on places ({zebras} zebras), {twins} twin zebras painted as one",
        t1.elapsed().as_secs_f64()
    );
}

/// The T's junctions with its place changed by `f` (JNCT layout 6).
fn t_junctions_with(g: &RoadGraph, f: impl Fn(&mut StoredPlace)) -> PackageJunctions {
    let mut index = JunctionIndex::of_set(g, &JunctionSet::new(g), 0);
    let mut p = t_place(g);
    f(&mut p);
    index.places = vec![p].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    PackageJunctions::of_index(g, SIZE, Arc::new(read_junctions(&b).unwrap()))
}

/// The T's strips with sidewalks (2 m, kerb 0.12 m) on both sides of the
/// main road and on the side road's `side_road` sides.
fn kerbed_strips(g: &RoadGraph, side_road: [f32; 2]) -> Vec<RoadStrip> {
    ocw_world::junction::fixtures::strips(g)
        .into_iter()
        .map(|(e, mut s)| {
            s.dress.sidewalk_m = if e == 2 { side_road } else { [2.0; 2] };
            s.dress.kerb_m = 0.12;
            s
        })
        .collect()
}

/// The drawn kerb's height (m) at the kerb column nearest `q` within
/// 0.3 m (none: 0).
fn kerb_height(m: &MeshArrays, q: [f64; 2]) -> f32 {
    let mut best: Option<(f64, f32, f32)> = None; // distance, bottom, top
    for t in m.indices.chunks(3) {
        let Some(b) = m.uvs_b.get(t[0] as usize) else {
            continue;
        };
        if decode_b(b[0]).1 != Kind::Kerb as u8 {
            continue;
        }
        for &i in t {
            let p = m.positions[i as usize];
            let d = ((f64::from(p[0]) - q[0]).powi(2) + (f64::from(p[2]) - q[1]).powi(2)).sqrt();
            if d > 0.3 {
                continue;
            }
            match best {
                Some((bd, lo, hi)) if (d - bd).abs() < 1e-3 => {
                    best = Some((bd, lo.min(p[1]), hi.max(p[1])));
                }
                Some((bd, _, _)) if d > bd => {}
                _ => best = Some((d, p[1], p[1])),
            }
        }
    }
    best.map_or(0.0, |b| b.2 - b.1)
}

/// R7 *kerbs run through* (spec 4.8.10 W2c (3)), drawn as the rider sees
/// it: the T's main road has sidewalks on both sides, the side road none.
/// The place's kerb goes on into the main road's strips at their mouths
/// (the same height there), turns the corner onto the side road at full
/// height and comes down to the road within `KERB_DROP_M` along it; no
/// kerb of the tile ends in the open (`kerb.end`). Before W2c (3) the
/// main road's near side – a fillet up to its mouth – drew no kerb, so
/// the strip's kerb ended square at the mouth beside the place's surface.
#[test]
#[ignore = "kerbs off until W2d (spec 4.8.10)"]
fn the_kerbs_run_round_the_corner_and_end_lowered() {
    use crate::road_rules::{Near, Tagged, Who, kerb_ends_in};
    let g = t_graph();
    let pj = t_junctions_with(&g, |p| {
        for s in &mut p.sides {
            if s.edge == 2 {
                s.sidewalk_m = 0.0;
            }
        }
    });
    let strips = kerbed_strips(&g, [0.0; 2]);
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    assert_eq!(t.places.len(), 1);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let m = shaped_meshes(&t, &c);
    let mut tagged = Tagged::default();
    tagged.add(&m.roads, |_| Who::Joint);
    let ends = kerb_ends_in(&Near(vec![&tagged]), &|_| true, &|_, _, _| false);
    assert!(ends.is_empty(), "kerbs ending in the open: {ends:?}");
    let p = |x: f64, z: f64| [C[0] + x, C[1] + z];
    // Into the main road's strips at all four mouth corners …
    for q in [
        p(20.0, -3.75),
        p(20.0, 3.75),
        p(-20.0, -3.75),
        p(-20.0, 3.75),
    ] {
        let h = kerb_height(&m.roads, q);
        assert!((h - 0.12).abs() < 0.005, "{q:?}: {h}");
    }
    // … round the corner at full height …
    for q in [p(3.0, 3.75), p(-3.0, 3.75)] {
        let h = kerb_height(&m.roads, q);
        assert!((h - 0.12).abs() < 0.005, "{q:?}: {h}");
    }
    // … and down to the road along the kerbless side road.
    for q in [
        p(3.0, 3.75 + KERB_DROP_M as f64 + 0.5),
        p(3.0, 15.0),
        p(-3.0, 15.0),
    ] {
        let h = kerb_height(&m.roads, q);
        assert!(h < 0.005, "{q:?}: {h}");
    }
    let mid = kerb_height(&m.roads, p(3.0, 3.75 + 0.5 * KERB_DROP_M as f64));
    assert!(mid > 0.01 && mid < 0.11, "lowering: {mid}");
}

/// A side road with a sidewalk on its left only (seen along its points,
/// +z: the east side): its strip's kerb and the place's meet at that
/// mouth corner at full height, the other corner has none – the kerb is
/// on the strip's own side (W2c (3): a mirrored side ended both kerbs in
/// the open).
#[test]
#[ignore = "kerbs off until W2d (spec 4.8.10)"]
fn a_one_sided_sidewalk_meets_the_place_on_its_own_side() {
    use crate::road_rules::{Near, Tagged, Who, kerb_ends_in};
    let g = t_graph();
    // Side 2 is the side road's right (x = +3, west of its travel… seen
    // along +z the right is −x): sides 2 (x = +3) and 3 (x = −3).
    let pj = t_junctions_with(&g, |p| {
        for (i, s) in p.sides.iter_mut().enumerate() {
            if s.edge == 2 {
                // x = +3 is the left of a road heading +z (east of it).
                s.left = i == 2;
                s.sidewalk_m = if i == 2 { 2.0 } else { 0.0 };
            }
        }
    });
    let strips = kerbed_strips(&g, [2.0, 0.0]);
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let m = shaped_meshes(&t, &ctx(&style, &ground));
    let mut tagged = Tagged::default();
    tagged.add(&m.roads, |_| Who::Joint);
    let ends = kerb_ends_in(&Near(vec![&tagged]), &|_| true, &|_, _, _| false);
    assert!(ends.is_empty(), "kerbs ending in the open: {ends:?}");
    let east = kerb_height(&m.roads, [C[0] + 3.0, C[1] + 15.0]);
    let west = kerb_height(&m.roads, [C[0] - 3.0, C[1] + 15.0]);
    assert!((east - 0.12).abs() < 0.005, "east {east}");
    assert!(west < 0.005, "west {west}");
}

/// Kerbs and sidewalks are off until W2d (spec 4.8.10, decisions
/// 2026-12-17), drawn as the rider sees it: the T's roads with sidewalks on
/// both sides – as the builder makes them from `sidewalk=both`, and as an
/// older world stored them (2 m, kerb 12 cm) – and its place with kerbed
/// sidewalk sides: the tile's road meshes have no kerb face and no sidewalk
/// anywhere (strips, place, corners, ends); the drawn road ends at the
/// carriageway's edge (the verge beyond it).
#[test]
fn kerbs_and_sidewalks_off_a_street_and_a_place_draw_none() {
    use ocw_world::road_dress::{KERBS_ENABLED, RoadDress, SIDEWALKS_ENABLED};
    if KERBS_ENABLED || SIDEWALKS_ENABLED {
        return; // the kerbs- and sidewalks-off checks only
    }
    let g = t_graph();
    let pj = t_junctions(&g);
    // A kerbed island's edge: its paved band (the island's top, not a
    // sidewalk), no kerb.
    let rec = t_place(&g);
    assert_eq!(
        piece_kerb(&rec, PieceTag::Island),
        Some((ISLAND_TOP_M, 0.0))
    );
    // The place's sidewalk sides (2 m, 12 cm stored): none.
    assert_eq!(piece_kerb(&rec, PieceTag::Side(0)), Some((0.0, 0.0)));
    let tagged = |s: &RoadStrip| {
        let tag = |k: &str| match k {
            "sidewalk" => Some("both"),
            "kerb" => Some("raised"),
            _ => None,
        };
        let d = RoadDress::from_osm(s.class, s.width_m, ocw_world::graph::Oneway::No, tag);
        assert!(d.town(), "a town street");
        RoadDress {
            start_m: s.dress.start_m,
            edge_m: s.dress.edge_m,
            junction_m: s.dress.junction_m,
            ..d
        }
    };
    let built: Vec<RoadStrip> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|(_, mut s)| {
            s.dress = tagged(&s);
            s
        })
        .collect();
    for (case, strips) in [("built", built), ("stored", kerbed_strips(&g, [2.0; 2]))] {
        let style = MarkingStyle::default();
        let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
        assert_eq!(t.places.len(), 1);
        let ground = |_: f32, _: f32| Some(-5.0f32);
        let m = shaped_meshes(&t, &ctx(&style, &ground)).roads;
        let kind = |i: u32| decode_b(m.uvs_b[i as usize][0]).1;
        let mut far = 0.0f32;
        let mut surface = 0;
        for tri in m.indices.chunks(3) {
            let k = kind(tri[0]);
            let at = m.positions[tri[0] as usize];
            assert_ne!(k, Kind::Kerb as u8, "{case}: a kerb face drawn at {at:?}");
            assert_ne!(
                k,
                Kind::Sidewalk as u8,
                "{case}: a sidewalk drawn at {at:?}"
            );
            if k != Kind::Surface as u8 {
                continue;
            }
            // The main road (along x, 7.5 m) away from the place: its
            // surface reaches the carriageway's edge and no further.
            for &i in tri {
                let p = m.positions[i as usize];
                let x = f64::from(p[0]) - C[0];
                if (40.0..110.0).contains(&x.abs()) {
                    far = far.max((f64::from(p[2]) - C[1]).abs() as f32);
                    surface += 1;
                }
            }
        }
        assert!(surface > 10, "{case}: {surface}");
        assert!(
            (far - 3.75).abs() < 0.05,
            "{case}: the road's edge at {far} m"
        );
    }
}

/// The golden twin zebras of W2c (4) (spec 4.8.10, v8.84): beside the knot
/// 2359 on Tenerife, OSM puts a zebra on each of the one-way roads 44664
/// and 51655, lying 3.9 m apart over each other – painted as **one**
/// zebra across both, none left on their strips (run on a build machine:
/// `OCW_GOLDEN_TENERIFE=path/to/tenerife-with-places.ocwpkg cargo test -p
/// ocw-render --release --lib golden_tenerife_twin_zebra -- --ignored
/// --nocapture`).
#[test]
#[ignore = "needs the Tenerife package with places"]
fn golden_tenerife_twin_zebra() {
    let Ok(path) = std::env::var("OCW_GOLDEN_TENERIFE") else {
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    let g = pkg.graph.clone().unwrap();
    let pj = PackageJunctions::new(&pkg).unwrap();
    let style = MarkingStyle::default();
    let twins = [44664usize, 51655];
    let size = f64::from(pkg.tile_size_m);
    let mut tiles: Vec<TileKey> = twins
        .iter()
        .flat_map(|&e| {
            g.edges[e]
                .points
                .iter()
                .map(|p| TileKey::containing(*p, size))
                .collect::<Vec<_>>()
        })
        .collect();
    tiles.sort_by_key(|k| (k.x, k.z));
    tiles.dedup();
    let (mut on_places, mut on_strips) = (Vec::new(), 0usize);
    for key in tiles {
        let Some(tile) = pkg.tiles.get(&key) else {
            continue;
        };
        let t = shape_tile(&g, &pj, key, size, &tile.roads, &style);
        for c in &t.crossings {
            if c.kind == CrossingKind::Zebra && c.edges().iter().any(|e| twins.contains(e)) {
                eprintln!(
                    "tile {key:?}: zebra on place {} edges {:?} at ({:.1}, {:.1}) dir ({:.3}, {:.3}) half {:.2} merged {}",
                    c.place,
                    c.edges(),
                    c.at[0],
                    c.at[1],
                    c.dir[0],
                    c.dir[1],
                    c.half,
                    c.merged
                );
                on_places.push(c.clone());
            }
        }
        for (s, o) in t.strips.iter().zip(&t.owners) {
            if let crate::junction_mesh::Owner::Edge(e) = o
                && twins.contains(e)
            {
                let n = s
                    .dress
                    .crossings
                    .iter()
                    .filter(|c| c.kind == CrossingKind::Zebra)
                    .count();
                if n > 0 {
                    eprintln!("tile {key:?}: {n} zebra(s) left on the strip of edge {e}");
                }
                on_strips += n;
            }
        }
    }
    assert_eq!(on_strips, 0, "zebras left on the strips");
    assert_eq!(on_places.len(), 1, "{on_places:?}");
    let mut e = on_places[0].edges();
    e.sort_unstable();
    assert_eq!(e, twins.to_vec(), "one zebra across both");
}

/// The zebras near a point as a tile paints them (W2c (4) diagnosis:
/// `OCW_PLACES_PKG=pkg OCW_DIAG_AT=x,z cargo test -p ocw-render --release
/// --lib zebra_diag -- --ignored --nocapture`).
#[test]
#[ignore = "needs a world package with places"]
fn zebra_diag() {
    let (Ok(path), Ok(at)) = (
        std::env::var("OCW_PLACES_PKG"),
        std::env::var("OCW_DIAG_AT"),
    ) else {
        return;
    };
    let at: Vec<f64> = at.split(',').map(|v| v.parse().unwrap()).collect();
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(path).unwrap()).unwrap();
    let g = pkg.graph.clone().unwrap();
    let pj = PackageJunctions::new(&pkg).unwrap();
    let style = MarkingStyle::default();
    let size = f64::from(pkg.tile_size_m);
    let key = TileKey::containing([at[0], at[1]], size);
    let tile = pkg.tiles.get(&key).unwrap();
    let t = shape_tile(&g, &pj, key, size, &tile.roads, &style);
    let near = |q: [f64; 2]| (q[0] - at[0]).hypot(q[1] - at[1]) < 20.0;
    for c in &t.crossings {
        if near(c.at) {
            eprintln!(
                "place crossing {:?} place {} edges {:?} at ({:.2}, {:.2}) dir ({:.3}, {:.3}) half {:.2} s {:.2} run {:?} open {:?} merged {}",
                c.kind,
                c.place,
                c.edges(),
                c.at[0],
                c.at[1],
                c.dir[0],
                c.dir[1],
                c.half,
                c.s,
                c.run,
                c.open,
                c.merged
            );
        }
    }
    for (s, o) in t.strips.iter().zip(&t.owners) {
        let Some(p0) = s.points.first() else { continue };
        let close = s
            .points
            .iter()
            .any(|p| near([f64::from(p[0]), f64::from(p[2])]));
        if close {
            eprintln!(
                "strip {:?} width {} from ({:.1}, {:.1}) to ({:.1}, {:.1}), crossings {:?}",
                o,
                s.width_m,
                p0[0],
                p0[2],
                s.points.last().unwrap()[0],
                s.points.last().unwrap()[2],
                s.dress.crossings
            );
        }
    }
    for (i, r) in pj.set.stored_places().iter().enumerate() {
        if near(r.centre) {
            eprintln!("place {i} centre {:?} members {:?}", r.centre, r.members);
        }
    }
}

/// The wear on a place follows each member's centre line (spec 4.6 *Wear
/// on junction surfaces*; the Klammrainweg fork of 2026-12-18 is a place):
/// on the drawn surface the across coordinate is the distance from the
/// main road's centre line on the main road and from the side road's on
/// the side road (the plane frame at the main member's middle put the side
/// road up to 15 m off its centre), wherever the wear is kept; at the T's
/// vertex, where the roads come together, it is gone.
#[test]
fn the_wear_on_a_place_follows_each_members_centre_line() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(&g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let c = ctx(&style, &ground);
    let mut m = MeshArrays::default();
    place_mesh(&mut m, &g, &t.places[0], &c);
    // (across, wear) at q from the triangle under it.
    let at = |q: [f64; 2]| -> Option<(f32, f32)> {
        let (qx, qz) = (q[0] as f32, q[1] as f32);
        m.indices.chunks(3).find_map(|t| {
            let p = [0, 1, 2].map(|k| m.positions[t[k] as usize]);
            let (a, b, c) = (p[0], p[1], p[2]);
            let d = (b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2]);
            if d.abs() < 1e-9 {
                return None;
            }
            let w1 = ((qx - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (qz - a[2])) / d;
            let w2 = ((b[0] - a[0]) * (qz - a[2]) - (qx - a[0]) * (b[2] - a[2])) / d;
            let w0 = 1.0 - w1 - w2;
            (w0 >= -1e-5 && w1 >= -1e-5 && w2 >= -1e-5).then(|| {
                let f = |k: usize| {
                    let i = t[k] as usize;
                    (m.uvs[i][0], crate::road_mesh::decode_wear(m.uvs_b[i][0]))
                };
                let (x0, x1, x2) = (f(0), f(1), f(2));
                (
                    w0 * x0.0 + w1 * x1.0 + w2 * x2.0,
                    w0 * x0.1 + w1 * x1.1 + w2 * x2.1,
                )
            })
        })
    };
    let (mut main, mut side, mut worst) = (0, 0, 0.0f32);
    for k in 0..80 {
        let d = 2.0 + k as f64 * 0.2;
        for (q, on_side) in [
            ([C[0], C[1] + d.min(14.5)], true),
            ([C[0] + d.min(19.5), C[1]], false),
            ([C[0] - d.min(19.5), C[1]], false),
        ] {
            let Some((u, wear)) = at(q) else {
                continue;
            };
            if wear >= 0.5 {
                worst = worst.max(u.abs());
                if on_side {
                    side += 1;
                } else {
                    main += 1;
                }
            }
        }
    }
    println!("wear kept at {main} main and {side} side road points: across up to {worst:.3} m");
    assert!(main >= 40 && side >= 20, "{main} / {side} points with wear");
    assert!(worst < 0.05, "the wear leaves the centre line by {worst} m");
    let (_, wear) = at([C[0] + 0.01, C[1] + 0.01]).expect("the T's vertex");
    assert!(wear < 0.05, "wear at the vertex {wear}");
}

/// No triangle of a place stretches its texture (spec 4.6 *Texture in
/// bends*): past the end of the side road's line at the T's vertex, and
/// round the corners, the along coordinate runs on with the ground.
#[test]
fn no_place_triangle_stretches_its_texture() {
    let g = t_graph();
    let pj = t_junctions(&g);
    let mut strips: Vec<_> = ocw_world::junction::fixtures::strips(&g);
    // The second time the side road is of gravel: the place's triangles are
    // cut along the tarmac's edge, and its texture is laid on the pieces.
    let paved: Vec<_> = strips.iter().map(|x| x.1.clone()).collect();
    for (e, s) in &mut strips {
        s.surface = if *e == 2 {
            RoadSurface::Gravel
        } else {
            s.surface
        };
    }
    let mixed: Vec<_> = strips.into_iter().map(|x| x.1).collect();
    let mut pieces = Vec::new();
    for strips in [paved, mixed] {
        pieces.push(place_stretch(&g, &pj, &strips));
    }
    assert!(pieces[1] > pieces[0], "nothing cut: {pieces:?}");
}

/// Checks a place's texture; its number of triangles.
fn place_stretch(g: &RoadGraph, pj: &PackageJunctions, strips: &[RoadStrip]) -> usize {
    let style = MarkingStyle::default();
    let t = shape_tile(g, pj, TileKey { x: 0, z: 0 }, SIZE, strips, &style);
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let mut m = MeshArrays::default();
    place_mesh(&mut m, g, &t.places[0], &ctx(&style, &ground));
    let worst = m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|t| crate::road_mesh::stretch(&m, t))
        .fold(0.0, f32::max);
    println!("stretched {worst:.2} times at worst");
    assert!(worst < 2.0, "the texture is stretched {worst} times");
    let triangles = m.indices.len() / 3;
    // Nor do the verges along its outline.
    let mut m = MeshArrays::default();
    place_outline(&mut m, g, &t.places[0], &ctx(&style, &ground));
    let (worst, area) = crate::road_mesh::verge_stretch(&m);
    println!("verge stretched {worst:.2} times at worst on {area:.0} m²");
    assert!(area > 10.0, "{area} m² of verge");
    assert!(worst < 2.0, "the verge is stretched {worst} times");
    triangles
}

/// A beam bridge carrying the T's main road across the place, its deck
/// `up` metres above the place's surface (the place is shaped on its
/// own: at the Escaldes ring and the Pont de Madrid it lay up to 0.9 m
/// under the deck, 2026-12-21).
fn deck_over_t(up: f32) -> ocw_world::bridges::Bridge {
    use ocw_world::bridges::{Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Railing};
    let points = (0..=12)
        .map(|k| {
            let x = C[0] - 18.0 + 3.0 * f64::from(k);
            [x as f32, field([x, C[1]]) as f32 + up, C[1] as f32]
        })
        .collect();
    Bridge {
        edge: ocw_world::graph::EdgeId(0),
        osm_way: 1,
        structure: BridgeStructure::Beam,
        material: BridgeMaterial::Concrete,
        source: BridgeSource::Tagged,
        railing: Railing::Parapet,
        width_m: 7.5,
        deck_m: 0.8,
        points,
        abutment_foot_y: [-5.0, -5.0],
        piers: vec![],
        arches: vec![],
        rails: Some([vec![], vec![]]),
        sides: Default::default(),
    }
}

/// Decision 2026-12-21 ("it does not look right if the concrete of the
/// walls is visible on the road surface"), at the layer the rider sees:
/// the tile's road meshes and its bridge as drawn. A place lying on a
/// bridge deck 0.6 m under the deck's top: before, the deck's top showed
/// through the place (`concrete.on_road`, the beige and grey polygons of
/// the user's pictures) and the place's outline hung a verge and a skirt
/// off the deck; now the deck is settled 5 cm under the place
/// ([`crate::bridges::settled_deck`]) and the outline on the deck has no
/// verge, skirt or sidewalk (the deck has its own sides). A road passing
/// 4 m under the deck leaves it as it is.
#[test]
fn no_deck_and_no_verge_shows_on_a_place_over_a_bridge() {
    use crate::bridges::{bridge_arrays, deck_surfaces, on_deck, own_strips, settled_deck};
    use crate::road_rules::{Ctx, Joints, Near, Who, concrete, shaped_roads};
    let g = t_graph();
    let pj = t_junctions(&g);
    let strips: Vec<_> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|x| x.1)
        .collect();
    let style = MarkingStyle::default();
    let key = TileKey { x: 0, z: 0 };
    let ground = |_: f32, _: f32| Some(-5.0f32);
    let bridge = deck_over_t(0.6);
    let near = [&bridge];
    let drawn = |deck: &dyn Fn([f32; 3]) -> bool| {
        let c = RoadContext {
            deck,
            ..ctx(&style, &ground)
        };
        let t = shape_tile(&g, &pj, key, SIZE, &strips, &style);
        assert_eq!(t.places.len(), 1);
        shaped_roads(&g, &pj, t, &c, key)
    };
    let found = |roads: &crate::road_rules::TileRoads, b: &ocw_world::bridges::Bridge| {
        let joints = Joints::new(roads.strips.iter());
        let c = Ctx {
            own: roads,
            near: Near(vec![&roads.index]),
            joints: &joints,
            keep: &|_| true,
            key,
        };
        let m = bridge_arrays(&[(b, [0.0; 3])]);
        let mut f = Vec::new();
        concrete(&c, &[(Who::Bridge(0), &m)], &mut f);
        f
    };
    // The verges and skirts of the place hanging off the deck (south of
    // the main road, where no other road leaves).
    let off_deck = |roads: &crate::road_rules::TileRoads| {
        let mut n = 0;
        roads.index.tris_in(
            Vec2::new(C[0] as f32 - 15.0, C[1] as f32 - 12.0),
            Vec2::new(C[0] as f32 + 15.0, C[1] as f32 - 3.8),
            |t| {
                let m = (t.v[0] + t.v[1] + t.v[2]) / 3.0;
                if matches!(t.who, Who::Place(_))
                    && (t.kind == Kind::Shoulder as u8 || t.kind == Kind::Wall as u8)
                    && (m.x - C[0] as f32).abs() < 15.0
                    && m.z < C[1] as f32 - 3.8
                {
                    n += 1;
                }
            },
        );
        n
    };
    // Before: the deck as stored, the place's outline not seen on it.
    let before = drawn(&|_| false);
    let f = found(&before, &bridge);
    let area: f32 = f.iter().map(|f| f.value).sum();
    assert!(
        area > 100.0,
        "the deck shows through the place: {area} m² {f:#?}"
    );
    assert!(off_deck(&before) > 0, "a verge hung off the deck");
    // Now: the deck settled under the place, the outline on the deck.
    // The main road's strips (the side road's raw strip starts flat across
    // the main road at the T – the place draws it there).
    let strip_refs: Vec<&RoadStrip> = strips[..2].iter().collect();
    let surfaces = deck_surfaces(&g, &pj, key, &strip_refs, &[&bridge]);
    let settled =
        settled_deck(&bridge, &surfaces, &own_strips(&bridge, &strip_refs)).expect("settled");
    let after = drawn(&|p| on_deck(&near, p));
    let f = found(&after, &settled);
    assert!(f.is_empty(), "{f:#?}");
    assert_eq!(off_deck(&after), 0, "no verge or skirt off the deck");
    // Every deck point under the place lies 5 cm under it.
    for p in &settled.points {
        let q = [f64::from(p[0]), f64::from(p[2])];
        let top = p[1] - ocw_world::bridges::DECK_TOP_BELOW_M;
        let want =
            field(q) as f32 + crate::ROAD_SURFACE_LIFT_M - crate::bridges::DECK_UNDER_SURFACE_M;
        assert!(top <= want + 1e-3, "{p:?}: top {top} over {want}");
    }
    // Railings standing on the place once the deck is settled under it
    // are cut (the builder's cut looked only 0.5 m under their foot).
    let railed = ocw_world::bridges::Bridge {
        rails: None,
        sides: Default::default(),
        ..deck_over_t(0.6)
    };
    let r = settled_deck(&railed, &surfaces, &own_strips(&railed, &strip_refs)).expect("settled");
    let left: f32 = r
        .rails
        .as_ref()
        .expect("runs stored")
        .iter()
        .flatten()
        .map(|[a, b]| b - a)
        .sum();
    assert!(left < 1.0, "railings left on the place: {left} m");
    // A road 4 m under the deck (passing under the bridge) and the
    // bridge's own road on it leave the deck as it is.
    let high = deck_over_t(4.0);
    assert!(settled_deck(&high, &surfaces, &own_strips(&high, &strip_refs)).is_none());
    // (The bridge's own road: the deck at the edge's profile, 2 cm under
    // the place's field, keeps its room under the road, no more.)
    let level = deck_over_t(-0.02);
    if let Some(l) = settled_deck(&level, &surfaces, &own_strips(&level, &strip_refs)) {
        for p in &l.points {
            let down = field([f64::from(p[0]), f64::from(p[2])]) as f32 - 0.02 - p[1];
            assert!(
                (-1e-4..crate::bridges::DECK_UNDER_SURFACE_M).contains(&down),
                "the deck of its own road went {down} m down at {p:?}"
            );
        }
    }
}

/// A tarmac road bends through a junction and goes on as gravel, another
/// gravel road joins: the tarmac keeps its carriageway, round the bend too,
/// and the gravel begins along one line – no teeth of one in the other,
/// however the surface is cut into triangles (the pictures of 2026-12-26).
#[test]
fn gravel_begins_at_the_tarmacs_edge_along_one_line() {
    use ocw_world::junction::wear::WearLine;
    let c = [0.0, 0.0];
    let ends = [
        (true, 2.0, [-20.0, 0.0]),
        (true, 2.0, [16.0, 9.0]),
        (false, 1.5, [3.0, 20.0]),
        (false, 1.5, [18.0, -9.0]),
    ];
    let lines = |only_first: bool| -> Vec<(bool, f64, Vec<[f64; 2]>)> {
        ends.iter()
            .enumerate()
            // The second time the tarmac ends in the middle.
            .map(|(i, &(p, h, e))| (p && (i == 0 || !only_first), h, vec![e, c]))
            .collect()
    };
    for only_first in [false, true] {
        let roads = lines(only_first);
        let ms = Materials::new(&roads).unwrap();
        let frame = WearFrame::new(
            roads
                .iter()
                .enumerate()
                .map(|(i, r)| WearLine {
                    pts: r.2.clone(),
                    vs: vec![0.0, 20.0],
                    sigma: 1.0,
                    group: i,
                    mouths: Vec::new(),
                })
                .collect(),
        );
        let hard = |tris: &[[[f64; 2]; 3]], q: [f64; 2]| -> Option<bool> {
            let q = DVec2::from(q);
            tris.iter().find_map(|t| {
                ms.parts(&frame, *t).into_iter().find_map(|(p, arm)| {
                    let n = p.len();
                    (0..n)
                        .all(|k| (p[(k + 1) % n] - p[k]).perp_dot(q - p[k]) <= 1e-9)
                        .then_some(roads[arm].0)
                })
            })
        };
        // The same ground in two ways.
        let sq = [[-18.0, -8.0], [18.0, -8.0], [18.0, 18.0], [-18.0, 18.0]];
        let two = [[sq[0], sq[1], sq[2]], [sq[0], sq[2], sq[3]]];
        let m = [1.3, 4.1];
        let four = [
            [sq[0], sq[1], m],
            [sq[1], sq[2], m],
            [sq[2], sq[3], m],
            [sq[3], sq[0], m],
        ];
        let (mut other, mut all) = (0, 0);
        for i in 0..70 {
            for k in 0..50 {
                let q = [-17.4 + 0.5 * i as f64, -7.3 + 0.5 * k as f64];
                let (a, b) = (hard(&two, q), hard(&four, q));
                assert!(a.is_some() && b.is_some(), "{q:?} no ground");
                all += 1;
                other += usize::from(a != b);
                let on = |j: usize| {
                    let (a, b) = (DVec2::from(roads[j].2[0]), DVec2::from(c));
                    let d = (b - a).normalize();
                    let along = (DVec2::from(q) - a).dot(d);
                    // A little past the middle: round the outside of the bend.
                    let past = if only_first { 0.0 } else { 0.4 };
                    d.perp_dot(DVec2::from(q) - a).abs() < roads[j].1 - 0.02
                        && along > 0.0
                        && along < (b - a).length() + past
                };
                if on(0) || (!only_first && on(1)) {
                    assert_eq!(a, Some(true), "{q:?} tarmac, ends {only_first}");
                }
                // Straight ahead of where the tarmac ends.
                if only_first && q[0] > 0.05 && q[0] < 2.0 && q[1].abs() < 1.0 {
                    assert_eq!(a, Some(false), "{q:?} a cap of tarmac");
                }
            }
        }
        assert!(other * 100 <= all, "{other} of {all} differ, {only_first}");
    }
}
