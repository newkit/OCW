//! Spec 4.7.5 E2: a part of a zone's graph that drops the blocks behind
//! the rider – slots kept, tombstones, a block coming back into its old
//! slots, and a long ride across many blocks at the rider's layer.

use super::*;
use crate::grid::feed::{BlockFeed, rect_distance};
use crate::grid::keyed::cut_graph_keyed;
use crate::grid::part::GraphPart;
use crate::track::Track;

/// A straight road 48 km long at z = −500, a vertex every 2 km and a
/// 300 m spur north at every fourth: seven 8 km blocks in a row.
fn long_road() -> RoadGraph {
    let mut vertices: Vec<[f64; 2]> = (0..=24)
        .map(|i| [-2000.0 + 2000.0 * f64::from(i), -500.0])
        .collect();
    let mut edges = Vec::new();
    for i in 0..24u32 {
        let (a, b) = (vertices[i as usize], vertices[i as usize + 1]);
        edges.push(edge(100 + u64::from(i), i, i + 1, vec![a, b]));
    }
    for i in (2..24u32).step_by(4) {
        let a = vertices[i as usize];
        let tip = [a[0], a[1] - 300.0];
        vertices.push(tip);
        let mut e = edge(
            200 + u64::from(i),
            i,
            (vertices.len() - 1) as u32,
            vec![a, tip],
        );
        e.class = RoadClass::Residential;
        e.dead_end_m = Some(300.0);
        edges.push(e);
    }
    // Flat: no height step from one road to the next.
    for e in &mut edges {
        let n = e.profile.len();
        e.profile = vec![300.0; n];
    }
    RoadGraph {
        vertices,
        edges,
        boundary_vertices: BTreeSet::from([VertexId(0), VertexId(24)]),
    }
}

fn add(
    part: &mut GraphPart,
    blocks: &BTreeMap<GridBlock, crate::grid::cut::BlockGraph>,
    b: &GridBlock,
) {
    assert!(part.add(*b, &blocks[b], None).unwrap(), "{b:?} added");
    part.set_identity(0x0E2);
}

fn net_of(part: &GraphPart) -> Arc<RoadNetwork> {
    let g = part.graph();
    let fp = g.fingerprint();
    let j = part.junctions(&g, fp).expect("keyed");
    Arc::new(RoadNetwork::new(g).with_wire_numbering(j.wire))
}

/// A block that joins takes the room it needs: the lists grown by pushing
/// had room for as much again (spec 10G *Where a phone's memory goes*).
#[test]
fn a_joined_block_leaves_no_spare_room() {
    let (blocks, _) = cut_graph_keyed(&long_road(), &frame());
    let mut part = GraphPart::new();
    for b in blocks.keys() {
        add(&mut part, &blocks, b);
        let g = part.graph();
        assert_eq!(g.edges.capacity(), g.edges.len(), "{b:?}");
        assert_eq!(g.vertices.capacity(), g.vertices.len(), "{b:?}");
    }
}

/// Dropping a block leaves tombstones in its roads' slots (found by no id,
/// reached from no live vertex), the frontier where its roads met the
/// others, and every other index as it was; added again, it takes its old
/// slots.
#[test]
fn a_dropped_block_leaves_tombstones_and_comes_back_into_its_slots() {
    let (blocks, _) = cut_graph_keyed(&long_road(), &frame());
    assert_eq!(blocks.len(), 7, "{:?}", blocks.keys().collect::<Vec<_>>());
    let names: Vec<GridBlock> = blocks.keys().copied().collect();
    let mut part = GraphPart::new();
    for b in &names[..3] {
        add(&mut part, &blocks, b);
    }
    let g0 = part.graph();
    let slot_of = |g: &RoadGraph| -> BTreeMap<u64, usize> {
        g.edges
            .iter()
            .enumerate()
            .filter(|(_, e)| !e.is_tombstone())
            .map(|(i, e)| (e.id.0, i))
            .collect()
    };
    let before = slot_of(&g0);
    let gen0 = part.generation();
    // Drop the first block.
    assert!(part.drop_block(&names[0]).unwrap());
    assert!(!part.drop_block(&names[0]).unwrap(), "not loaded any more");
    assert!(part.generation() > gen0);
    let g1 = part.graph();
    assert!(g1.edges.len() >= g0.edges.len(), "slots kept");
    let dead: Vec<usize> = (0..g1.edges.len())
        .filter(|&i| g1.edges[i].is_tombstone())
        .collect();
    assert!(!dead.is_empty());
    // Every live road keeps its slot.
    for (id, i) in slot_of(&g1) {
        assert_eq!(before[&id], i, "road {id} moved");
    }
    let net = net_of(&part);
    for &i in &dead {
        assert_eq!(net.edge_index(g1.edges[i].id), None, "a tombstone by id");
        let e = &g1.edges[i];
        assert_eq!(e.from, e.to);
        // Its sink holds no live road.
        assert!(
            net.edges_at(e.from)
                .iter()
                .all(|&k| g1.edges[k].is_tombstone())
        );
    }
    assert!(
        net.nearest_open([-1000.0, -500.0])
            .is_none_or(|(e, _)| !g1.edges[e].is_tombstone()),
        "no tombstone is ever the nearest road"
    );
    // The road now ends at x = 0, the first block's line: a frontier.
    let xs: Vec<f64> = part
        .frontier()
        .iter()
        .map(|v| g1.vertices[v.0 as usize][0])
        .collect();
    assert!(xs.contains(&0.0), "{xs:?}");
    let st = part.stats();
    assert_eq!((st.blocks, st.added, st.dropped), (2, 3, 1));
    assert_eq!(st.edge_slots, g1.edges.len());
    assert_eq!(st.live_edges, g1.edges.len() - dead.len());
    assert!(st.tombstone_bytes < st.live_bytes);
    // Back again: its old slots, the graph as before.
    add(&mut part, &blocks, &names[0]);
    let g2 = part.graph();
    assert_eq!(slot_of(&g2), before);
    assert_eq!(
        g2.edges.iter().filter(|e| e.is_tombstone()).count(),
        0,
        "every slot alive again"
    );
    assert_eq!(part.frontier().len(), {
        let mut p = GraphPart::new();
        for b in &names[..3] {
            add(&mut p, &blocks, b);
        }
        p.frontier().len()
    });
    // Old blocks (OCWBLK02) never drop.
    let mut old = GraphPart::new();
    let legacy = cut_graph(&roads(), &frame());
    let (b, bg) = legacy.iter().next().unwrap();
    old.add(*b, bg, None).unwrap();
    assert!(old.drop_block(b).is_err());
}

/// Spec 4.7.5 E2 at the rider's layer (11.4.3 T4): a 44 km ride east along
/// seven 8 km blocks with a browser's bound of blocks – the blocks ahead
/// come before the path reaches their line, those behind go, the network
/// the path rides is rebuilt at every change with every index the path
/// holds kept: no U-turn before the road's end, no jump of place or
/// height, never more than the bound of blocks, the dropped ones gone for
/// good from memory (tombstones only).
#[test]
fn a_long_ride_drops_the_blocks_behind() {
    let (blocks, _) = cut_graph_keyed(&long_road(), &frame());
    let zone: Vec<GridBlock> = blocks.keys().copied().collect();
    let f = frame();
    let mut feed = BlockFeed::new(3);
    let mut part = GraphPart::new();
    let first = *zone
        .iter()
        .find(|b| {
            let (lo, hi) = b.rect_in(&f);
            rect_distance(lo, hi, [-1500.0, -500.0]) == 0.0
        })
        .unwrap();
    add(&mut part, &blocks, &first);
    let mut net = net_of(&part);
    let start = (0..net.graph().edges.len())
        .find(|&e| net.edge(e).points[0] == [-2000.0, -500.0])
        .unwrap();
    let mut path = RidePath::start(net.clone(), start, 100.0, true, 0.0, 0);
    let (mut d, mut t) = (0.0, 0.0);
    let mut last = path.sample(0.0).position;
    let (mut most, mut changes) = (0, 0);
    let mut peak_live = 0u64;
    while d < 43_500.0 {
        if (t as u64).is_multiple_of(3) {
            let p = path.sample(d).position;
            let pinned = part.blocks_of_edges(path.edges());
            let plan = feed.plan(t, &f, &zone, part.blocks(), &[[p[0], p[2]]], &[], &pinned);
            for b in &plan.drop {
                assert!(!pinned.contains(b));
                assert!(part.drop_block(b).unwrap());
            }
            for b in &plan.want {
                add(&mut part, &blocks, b);
            }
            if !plan.drop.is_empty() || !plan.want.is_empty() {
                let next = net_of(&part);
                assert!(
                    next.keeps_edges(&net, path.edges()),
                    "{t}: the path's roads stay where they were"
                );
                path = path.rebased(next.clone());
                net = next;
                changes += 1;
            }
            most = most.max(part.blocks().len());
            peak_live = peak_live.max(part.stats().live_bytes);
        }
        path.extend(d, &mut |j| j.default);
        path.trim_behind(d);
        if let Some((at, reason)) = path.turnaround_ahead(d) {
            assert!(
                path.sample(at).position[0] > 45_000.0,
                "{t}: a {reason:?} U-turn at {:?}",
                path.sample(at).position
            );
        }
        let s = path.sample(d).position;
        let step = (s[0] - last[0]).hypot(s[2] - last[2]);
        assert!(step <= 12.0 + 1e-6, "{t}: a jump of {step} m");
        assert!((s[1] - last[1]).abs() < 0.01, "{t}: a height step");
        last = s;
        d += 12.0;
        t += 1.0;
    }
    assert!(last[0] > 41_000.0, "rode east: {last:?}");
    let st = part.stats();
    assert!(most <= 3, "{most} blocks at once");
    assert!(st.dropped >= 3, "the blocks behind went: {st:?}");
    assert!(changes >= 6);
    // The live roads stay those of the blocks held; tombstones are small.
    assert!(st.live_bytes <= peak_live);
    assert!(
        st.tombstone_bytes < 512 * (st.edge_slots - st.live_edges + st.vertex_slots) as u64,
        "{st:?}"
    );
    assert!(path.edges().all(|e| !net.edge(e).is_tombstone()));
}
