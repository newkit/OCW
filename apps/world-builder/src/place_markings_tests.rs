//! Markings and crossings on the merged surface (spec 4.8.10 W2c (4), R5 /
//! R9) end to end: a junction built as the world builder builds it –
//! grouped, outlined, cleaned and solved into a stored place (`JNCT`
//! layout 6) – drawn as both apps draw it, its zebras and lines checked as
//! painted and probed by the road rules (`marking.on_foreign_road`,
//! `crossing.cut`, `crossing.twin`).

use std::sync::Arc;

use ocw_render::junction_mesh::{PackageJunctions, shape_tile, shaped_meshes};
use ocw_render::place_mesh::{TWIN_ZEBRA_M, place_line_samples};
use ocw_render::road_mesh::{Kind, RoadContext, decode_b};
use ocw_render::road_rules::{
    Ctx, Joints, Near, RuleFinding, markings, place_crossings_cut, shaped_roads, twin_zebras,
};
use ocw_world::TileKey;
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph, strips};
use ocw_world::junction::plan::SurfacePlan;
use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::{Crossing, CrossingKind, Half, MarkingStyle};
use ocw_worldgen::road_places::{SideDress, group, outline, solve};

const SIZE: f64 = 1000.0;
const C: [f64; 2] = [500.0, 500.0];

/// The Landstrasse split (spec 4.8.10 W2c (0), picture (3)) in the middle
/// of tile (0, 0): a secondary road 7 m wide along x (edges 0 and 1, split
/// at the T), a tertiary side road 6 m wide to +z (edge 2) and a one-way
/// carriageway 4 m wide of the same road 5.5 m off to −z (edge 3) – its
/// band touching the main road's: one place.
fn split() -> RoadGraph {
    let v = [
        [C[0] - 60.0, C[1]],
        C,
        [C[0] + 60.0, C[1]],
        [C[0], C[1] + 70.0],
        [C[0] - 60.0, C[1] - 5.5],
        [C[0] + 60.0, C[1] - 5.5],
    ];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |_| 10.0),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 7.0, |_| 10.0),
            Road::straight(&v, 1, 3, RoadClass::Tertiary, 6.0, |_| 10.0),
            Road::straight(&v, 4, 5, RoadClass::Secondary, 4.0, |_| 10.0),
        ],
    )
}

/// The split built (its place stored and read back) with zebras at
/// `zebras` (edge, along its strip, m) and drawn: the tile's junctions,
/// the shaped tile's crossings and road meshes, and the road rules'
/// findings of I22 on it.
struct Built {
    pj: PackageJunctions,
    crossings: Vec<ocw_render::place_mesh::PlaceCrossing>,
    meshes: ocw_render::road_mesh::RoadMeshes,
    findings: Vec<RuleFinding>,
}

fn built(g: &RoadGraph, zebras: &[(usize, f32)]) -> Built {
    let js = JunctionSet::new(g);
    let surfaces = SurfacePlan::of(g, &js).surfaces;
    let p = group(g, &surfaces, |_| 0);
    assert_eq!(p.places.len(), 1, "{:?}", p.places);
    let side = |_: usize| SideDress {
        sidewalk_m: [2.0, 2.0],
        kerb_m: 0.12,
    };
    let o = outline(g, &surfaces, &p.places[0], &side);
    let (rec, _) = solve(g, &js, &surfaces, &p.places[0], &o);
    assert!(rec.solved());
    let mut index = JunctionIndex::of_set(g, &js, 0);
    index.places = vec![rec].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let pj = PackageJunctions::of_index(g, SIZE, Arc::new(read_junctions(&b).unwrap()));
    let strips: Vec<RoadStrip> = strips(g)
        .into_iter()
        .map(|(e, mut s)| {
            for &(ze, along) in zebras {
                if ze == e {
                    s.dress.crossings.push(Crossing {
                        along_m: along,
                        kind: CrossingKind::Zebra,
                        half: Half::Both,
                    });
                }
            }
            s
        })
        .collect();
    let style = MarkingStyle::default();
    let key = TileKey { x: 0, z: 0 };
    let ground = |_: f32, _: f32| Some(0.0f32);
    let ctx = RoadContext {
        colours: None,
        ground: &ground,
        deck: &|_| false,
        style: &style,
        dead_ends: &[],
        clip: None,
        passages: None,
    };
    let t = shape_tile(g, &pj, key, SIZE, &strips, &style);
    assert_eq!(t.places.len(), 1, "the place is drawn");
    let crossings = t.crossings.clone();
    let meshes = shaped_meshes(&t, &ctx);
    let t = shape_tile(g, &pj, key, SIZE, &strips, &style);
    let roads = shaped_roads(g, &pj, t, &ctx, key);
    let joints = Joints::new(roads.strips.iter());
    let c = Ctx {
        own: &roads,
        near: Near(vec![&roads.index]),
        joints: &joints,
        keep: &|_| true,
        key,
    };
    let mut findings = Vec::new();
    markings(&c, &style, &mut findings);
    place_crossings_cut(&c, &style, &mut findings);
    twin_zebras(&c, &mut findings);
    Built {
        pj,
        crossings,
        meshes,
        findings,
    }
}

/// The zebra cells the tile paints (crossing overlays without the lane
/// lines' bit): their corners (x, z).
fn zebra_points(m: &ocw_render::road_mesh::RoadMeshes) -> Vec<[f64; 2]> {
    let o = &m.overlays;
    o.positions
        .iter()
        .zip(&o.uvs_b)
        .filter(|(_, b)| {
            let (_, kind, extra) = decode_b(b[0]);
            kind == Kind::Crossing as u8
                && extra & ocw_render::place_mesh::LANE_LINES_EXTRA == 0
                && b[1] as u32 & 3 == CrossingKind::Zebra as u32
        })
        .map(|(p, _)| [f64::from(p[0]), f64::from(p[2])])
        .collect()
}

/// R9 twin crossings (v8.84): the footway crosses the main road and its
/// parallel carriageway, OSM putting a zebra on each, 5.5 m apart –
/// painted as one zebra across the merged outline, from the parallel
/// carriageway's far edge to the main road's, and no `crossing.twin`,
/// `crossing.cut` or `marking.on_foreign_road` there; the side road's
/// zebra 1.5 m inside the place's mouth row is moved whole onto the place
/// (not cut off at the seam with its strip) and painted across the arm.
#[test]
fn the_split_paints_one_zebra_for_twins_and_none_cut() {
    let g = split();
    let b0 = built(&g, &[]);
    let run = |e: usize| {
        let r = b0.pj.set.place_runs(e);
        assert_eq!(r.len(), 1, "edge {e}: {r:?}");
        (r[0].s0, r[0].s1)
    };
    // Edge 1 starts at the T (x = 0), edge 3 at x = −60: both zebras at
    // one x inside both runs, clear of the side road; the side road's
    // 1.5 m before its run's mouth row.
    let (r1, r3, r2) = (run(1), run(3), run(2));
    let x0 = r1.0.max(r3.0 - 60.0).max(6.0);
    let x1 = r1.1.min(r3.1 - 60.0);
    assert!(x1 - x0 > 6.0, "the runs: {r1:?} {r3:?}");
    let x = 0.5 * (x0 + x1);
    let b = built(
        &g,
        &[
            (1, x as f32),
            (3, (x + 60.0) as f32),
            (2, r2.1 as f32 - 1.5),
        ],
    );
    let zs: Vec<_> = b
        .crossings
        .iter()
        .filter(|c| c.kind == CrossingKind::Zebra)
        .collect();
    assert_eq!(zs.len(), 2, "{zs:?}");
    let twin = zs.iter().find(|c| c.merged == 2).expect("the twins as one");
    let mut edges = twin.edges.clone();
    edges.sort_unstable();
    assert_eq!(edges, vec![1, 3]);
    // Across both carriageways: z from −7.5 (the parallel road's far edge)
    // to 3.5 (the main road's), square to the roads.
    assert!(
        twin.dir[1].abs() < 1e-6,
        "square to the roads: {:?}",
        twin.dir
    );
    let (lo, hi) = (twin.at[1] - C[1] - twin.half, twin.at[1] - C[1] + twin.half);
    assert!(lo < -7.4 && hi > 3.4, "{lo} … {hi}");
    assert!((twin.at[0] - C[0] - x).abs() < 0.01);
    // The side road's zebra whole on the place, inside its mouth row.
    let side = zs.iter().find(|c| c.merged == 1).expect("the side road's");
    assert_eq!(side.edge, 2);
    let len = f64::from(MarkingStyle::default().crossing_length_m(CrossingKind::Zebra));
    assert!(
        side.at[1] - C[1] + 0.5 * len <= r2.1 + 1e-6,
        "{:?}",
        side.at
    );
    assert!(side.half >= 3.0 - 1e-6, "across the arm: {}", side.half);
    // As painted: every zebra cell on the place's surface, the twin's
    // cells reaching across both carriageways.
    let surface = b.pj.set.place_surface(&g, 0).expect("drawn");
    let pts = zebra_points(&b.meshes);
    assert!(!pts.is_empty());
    for q in &pts {
        assert!(
            surface.height_at(*q).is_some(),
            "a zebra cell off the place: {q:?}"
        );
    }
    let near_twin: Vec<f64> = pts
        .iter()
        .filter(|q| (q[0] - C[0] - x).abs() < 3.0)
        .map(|q| q[1] - C[1])
        .collect();
    let lo = near_twin.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = near_twin.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    assert!(lo < -7.4 && hi > 3.4, "painted {lo} … {hi}");
    // The road rules find nothing of I22 there.
    assert!(b.findings.is_empty(), "{:#?}", b.findings);
    const { assert!(TWIN_ZEBRA_M >= 5.5) };
}

/// R5: the members' lines on the split as painted lie on their own lanes
/// only – no sample of a line inside a carriageway it gives way to – and
/// the side road's centre line ends at the main road's edge.
#[test]
fn the_split_lines_end_where_they_meet_another_lane() {
    let g = split();
    let b = built(&g, &[]);
    let style = MarkingStyle::default();
    let strips: Vec<RoadStrip> = strips(&g).into_iter().map(|x| x.1).collect();
    let t = shape_tile(&g, &b.pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    let d = &t.places[0];
    let ls = place_line_samples(&g, d);
    assert!(!ls.is_empty());
    let bad: Vec<_> = ls.iter().filter(|l| l.gives_way).collect();
    assert!(bad.is_empty(), "{bad:?}");
    // The side road's centre line stops at the main road's edge (z = 3.5).
    let side_min = ls
        .iter()
        .filter(|l| l.edge == 2)
        .map(|l| f64::from(l.at.z) - C[1])
        .fold(f64::INFINITY, f64::min);
    assert!(side_min > 3.5 && side_min < 3.5 + 0.3, "{side_min}");
}
