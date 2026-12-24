//! Kerbs from the merged outline (spec 4.8.10 W2c (3), R7 / R8) end to
//! end: a junction built as the world builder builds it – grouped,
//! outlined, cleaned and solved into a stored place (`JNCT` layout 6) –
//! and drawn as both apps draw it, probed by the road rules' `kerb.end`.

use std::sync::Arc;

use ocw_render::junction_mesh::{PackageJunctions, shape_tile, shaped_meshes};
use ocw_render::road_mesh::RoadContext;
use ocw_render::road_rules::{Near, Tagged, Who, kerb_ends_in, outline_faults};
use ocw_world::TileKey;
use ocw_world::graph::{RoadClass, RoadGraph};
use ocw_world::junction::JunctionSet;
use ocw_world::junction::fixtures::{Road, graph, strips};
use ocw_world::junction::place::PieceTag;
use ocw_world::junction::section::{JunctionIndex, read_junctions, write_junctions};
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::MarkingStyle;
use ocw_worldgen::road_places::{SideDress, group, outline, solve};

/// A ring point (package metres) and the mouth it lies on.
type RingPoint = ([f64; 2], Option<usize>);

const SIZE: f64 = 1000.0;
const C: [f64; 2] = [500.0, 500.0];

/// A T without a junction surface (a hub) in the middle of tile (0, 0):
/// a secondary road along x climbing 2 %, a residential road to +z (south)
/// climbing 4 % away from it.
fn hub_t() -> RoadGraph {
    let v = [
        [C[0] - 60.0, C[1]],
        C,
        [C[0] + 60.0, C[1]],
        [C[0], C[1] + 60.0],
    ];
    graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Secondary, 6.5, |d| 10.0 + 0.02 * d),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 6.5, |d| 11.2 + 0.02 * d),
            Road::straight(&v, 1, 3, RoadClass::Residential, 5.0, |d| 11.2 + 0.04 * d),
        ],
    )
}

/// The T built (its place stored and read back) and drawn: the place's
/// outer ring (package metres, with each point's mouth) and the tile's
/// road meshes tagged.
fn built_and_drawn(g: &RoadGraph, dress: [[f32; 2]; 3]) -> (Vec<RingPoint>, Tagged) {
    let js = JunctionSet::new(g);
    let p = group(g, &[], |_| 0);
    assert_eq!(p.places.len(), 1);
    let side = |e: usize| SideDress {
        sidewalk_m: dress[e],
        kerb_m: 0.12,
    };
    let o = outline(g, &[], &p.places[0], &side);
    let (rec, _) = solve(g, &js, &[], &p.places[0], &o);
    assert!(rec.solved());
    let mut index = JunctionIndex::of_set(g, &js, 0);
    index.places = vec![rec].into();
    let mut b = Vec::new();
    write_junctions(&index, &mut b);
    let pj = PackageJunctions::of_index(g, SIZE, Arc::new(read_junctions(&b).unwrap()));
    let rec = pj.set.stored_place(0).unwrap();
    let ring = &rec.outer[0];
    let n = ring.pts.len();
    let mouth = |k: usize| match ring.tags[k] {
        PieceTag::Mouth(m) => Some(usize::from(m)),
        _ => None,
    };
    let points = (0..n)
        .map(|k| (rec.at(ring.pts[k]), mouth(k).or(mouth((k + n - 1) % n))))
        .collect();
    let strips: Vec<RoadStrip> = strips(g)
        .into_iter()
        .map(|(e, mut s)| {
            s.dress.sidewalk_m = dress[e];
            s.dress.kerb_m = 0.12;
            s
        })
        .collect();
    let style = MarkingStyle::default();
    let t = shape_tile(g, &pj, TileKey { x: 0, z: 0 }, SIZE, &strips, &style);
    assert_eq!(t.places.len(), 1, "the place is drawn");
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
    let m = shaped_meshes(&t, &ctx);
    let mut tagged = Tagged::default();
    tagged.add(&m.roads, |_| Who::Joint);
    (points, tagged)
}

/// R7 *kerbs run through* and R8 *clean outlines*, built and drawn: with
/// sidewalks on both sides of the main road and on the side road's left
/// only (east of it, x > 0), with none on the side road, and with
/// sidewalks everywhere, no kerb of the tile ends in the open, and the
/// place's outline has no spike or notch. Before W2c (3) the outline's
/// sides were mirrored (a one-sided sidewalk drawn on the place's other
/// side): the strip's kerb and the place's each ended square at the side
/// road's mouth.
#[test]
fn a_built_place_has_no_kerb_ending_in_the_open() {
    let g = hub_t();
    for dress in [
        [[2.0, 2.0], [2.0, 2.0], [2.0, 0.0]],
        [[2.0, 2.0], [2.0, 2.0], [0.0, 0.0]],
        [[2.0, 2.0], [2.0, 2.0], [2.0, 2.0]],
        [[2.0, 0.0], [2.0, 0.0], [0.0, 2.0]],
    ] {
        let (points, tagged) = built_and_drawn(&g, dress);
        let ends = kerb_ends_in(&Near(vec![&tagged]), &|_| true, &|_, _, _| false);
        assert!(
            ends.is_empty(),
            "{dress:?}: kerbs ending in the open: {ends:?}"
        );
        let (spikes, notches) = outline_faults(&points);
        assert!(spikes.is_empty(), "{dress:?}: spikes {spikes:?}");
        assert!(notches.is_empty(), "{dress:?}: notches {notches:?}");
    }
}
