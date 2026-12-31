use super::fixtures::{Road, graph};
use super::section::{JunctionIndex, write_junctions};
use super::{JunctionSet, RoadGraph, vertex_blocks};
use crate::graph::RoadClass;

// A connected grid with a road crossing the block boundary on every row.
// The graph index interleaves the two blocks.
fn streets() -> RoadGraph {
    let mut vertices = Vec::new();
    let mut roads = Vec::new();
    for row in 0..14 {
        for col in 0..40 {
            let v = vertices.len() as u32;
            vertices.push([
                (f64::from(col) - 19.5) * 50.0,
                100.0 + f64::from(row) * 50.0,
            ]);
            for step in [1, 40] {
                if (step == 1 && col > 0) || (step == 40 && row > 0) {
                    roads.push(Road::straight(
                        &vertices,
                        v - step,
                        v,
                        RoadClass::Residential,
                        4.0,
                        |_| 10.0,
                    ));
                }
            }
        }
    }
    graph(&vertices, roads)
}

#[test]
fn workers_prepare_one_block_and_yield_vertices_in_order() {
    let g = streets();
    let order = vertex_blocks(&g, 8000.0);
    assert_eq!(order.len(), 2);
    let mut js = JunctionSet::new(&g);
    for workers in [1, 4, 2] {
        let mut got = Vec::new();
        js.visit_blocks(&g, 8000.0, workers, |set, v| {
            // At the start of the second block, only its own slots remain.
            if let Some(block) = order.iter().find(|block| v == block[0]) {
                assert_eq!(set.rules.made(), if workers > 1 { block.len() } else { 0 });
            }
            got.push(v);
            set.rule(&g, v);
        });
        assert_eq!(got, order.concat());
        assert_eq!(js.rules.made(), 0);
    }
}

#[test]
fn junction_bytes_and_plans_match_across_a_block_boundary() {
    let g = streets();
    let mut js = JunctionSet::new(&g);
    let bytes = |i: &JunctionIndex| {
        let mut b = Vec::new();
        write_junctions(i, &mut b);
        b
    };
    let expected = JunctionIndex::of_set(&g, &js, 0);
    assert!(expected.patches() > 0);
    let mut by_block = js.fresh();
    let index = JunctionIndex::of_set_by_blocks(&g, &mut by_block, 0, 8000.0);
    assert_eq!(bytes(&index), bytes(&expected));
    let expected = super::plan::SurfacePlan::of(&g, &js);
    js.forget();
    let actual = super::plan::SurfacePlan::of_by_blocks(&g, &mut js, 8000.0);
    assert_eq!(actual, expected);
    assert_eq!(js.rules.made(), 0);
}

#[test]
fn roundabout_members_share_the_same_patch_across_workers_and_blocks() {
    // The twelve entries span multiple batches. The split roads and
    // ring cross the block boundaries at x=0 and z=0.
    use std::sync::Arc;
    let angles: Vec<_> = (0..12).map(|i| f64::from(i) * 30.0).collect();
    let mut g = super::fixtures::ring_roundabout_pieces(11.0, 13.0, &angles, 7.0);
    // Keep every quadrant large enough to use four workers.
    for z in [-500.0, 500.0] {
        g.vertices
            .extend((-512..512).map(|x| [f64::from(x) + 0.5, z]));
    }
    let plain = JunctionSet::new(&g);
    let p = plain.own_patch(&g, 0).unwrap();
    assert!(p.by_plan && p.is_cluster());
    for v in 1..12 {
        assert_eq!(plain.patch(&g, v), Some(p));
    }
    let index = JunctionIndex::of_set(&g, &plain, super::section::FLAG_PLAN);
    let stored = JunctionSet::with_index(&g, Some(Arc::new(index)));
    assert!(stored.is_stored());
    for block_m in [f64::INFINITY, 8000.0] {
        let blocks = vertex_blocks(&g, block_m);
        assert!(blocks.iter().all(|b| b.len() >= 512));
        if block_m.is_finite() {
            assert!(blocks.iter().filter(|b| b.iter().any(|&v| v < 12)).count() >= 2);
        }
        for reference in [&plain, &stored] {
            // Exercise the first spatial lookup concurrently, before
            // another set could have warmed its shared index.
            let mut parallel = if reference.is_stored() {
                reference.fresh()
            } else {
                JunctionSet::new(&g)
            };
            assert_eq!(parallel.is_stored(), reference.is_stored());
            let mut visited = Vec::new();
            parallel.visit_blocks(&g, block_m, 4, |js, v| {
                assert_eq!(js.rule(&g, v), reference.rule(&g, v), "vertex {v}");
                visited.push(v);
            });
            assert_eq!(visited, blocks.concat());
            assert_eq!(parallel.rules.made(), 0);
        }
    }
}
