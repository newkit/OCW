//! The road surface plan (spec 4.8.10 W2): every junction a surface.

use std::sync::Arc;

use super::super::fixtures::{
    Road, crossing, fork, graph, split, t_junction, t_junction_at, t_junction_bent,
};
use super::super::section::{JunctionIndex, StoredRule, read_junctions, write_junctions};
use super::super::{JunctionSet, VertexRule, plane_mesh, xz};
use super::*;
use crate::graph::RoadClass;

/// The junctions of `g` that need a surface and have none.
fn without(g: &RoadGraph) -> Vec<(u32, &'static str)> {
    let js = JunctionSet::new(g);
    SurfacePlan::of(g, &js).without
}

/// Every surface of `g`: a simple outline, and its mouths meet the arms'
/// strips (the drawn height at the mouth's centre is the arm's own,
/// within 1 cm, unless the arm is blended or leaned onto the main road).
fn check_surfaces(g: &RoadGraph, what: &str) -> usize {
    let js = JunctionSet::new(g);
    let mut n = 0;
    for v in 0..g.vertices.len() {
        let Some(p) = js.own_patch(g, v) else {
            continue;
        };
        n += 1;
        let pts: Vec<P2> = p.outline.iter().map(|o| xz(o.p)).collect();
        assert!(
            plane_mesh::crossing_pieces(&pts).is_empty(),
            "{what}: vertex {v}'s outline crosses itself"
        );
        assert!(!p.triangles.is_empty(), "{what}: vertex {v} has no mesh");
        // The vertex itself lies on the surface (its arms all reach it).
        if p.members.len() == 1 {
            assert!(
                p.height_at(g.vertices[v]).is_some(),
                "{what}: vertex {v} not on its own surface"
            );
        }
        for a in &p.arms {
            if a.blend_m > 0.0 || a.cross != 0.0 || a.has_corner() {
                continue;
            }
            let h = js
                .drawn_height(g, a.edge, a.s_edge(a.mouth_m - 0.05), a.centre)
                .expect("drawn at the mouth");
            assert!(
                (h - a.h).abs() < 0.02 + 0.1 * a.grade.abs(),
                "{what}: vertex {v}, edge {}: drawn {h:.3} at its mouth, the arm {:.3}",
                a.edge,
                a.h
            );
        }
    }
    n
}

#[test]
fn every_fork_gets_a_surface_even_below_4_degrees() {
    for spread in [1.0, 2.0, 3.0, 5.0, 8.0, 12.0, 20.0, 40.0] {
        let g = fork(spread);
        assert!(without(&g).is_empty(), "fork {spread}°: {:?}", without(&g));
        assert_eq!(check_surfaces(&g, &format!("fork {spread}°")), 1);
    }
}

#[test]
fn every_t_junction_gets_a_surface_at_any_angle() {
    for angle in (5..=175).step_by(10) {
        for (mg, sg) in [(0.0, 0.0), (0.08, -0.05), (-0.12, 0.15)] {
            let g = t_junction_at(mg, sg, f64::from(angle));
            let what = format!("T at {angle}°, grades {mg} / {sg}");
            assert!(without(&g).is_empty(), "{what}: {:?}", without(&g));
            assert_eq!(check_surfaces(&g, &what), 1, "{what}");
        }
    }
}

#[test]
fn crossings_bends_and_curved_arms_get_a_surface() {
    let cases: Vec<(&str, RoadGraph)> = vec![
        ("crossing", crossing([0.02, -0.04, 0.08, 0.0])),
        ("T", t_junction(RoadClass::Primary, 0.06, -0.1)),
        ("bent T", t_junction_bent(0.05, 0.1, 80.0, 6.0)),
        ("split 60°", split(60.0, 7.0, 7.0, 0.04)),
        ("split 120°", split(120.0, 7.0, 7.0, 0.04)),
        ("split 160°", split(160.0, 6.0, 6.0, 0.0)),
        ("width change", split(5.0, 7.0, 5.0, 0.02)),
    ];
    for (what, g) in cases {
        assert!(without(&g).is_empty(), "{what}: {:?}", without(&g));
        assert!(check_surfaces(&g, what) >= 1, "{what}");
    }
}

/// A star of `n` roads round (0, 0), `spread` degrees between neighbours
/// (more arms than J1 – J9 take, or arms closer than their 4°).
fn star(n: usize, spread: f64) -> RoadGraph {
    let mut v = vec![[0.0, 0.0]];
    let mut roads = Vec::new();
    for k in 0..n {
        let a = (k as f64 * spread).to_radians();
        v.push([80.0 * a.cos(), 80.0 * a.sin()]);
    }
    for k in 0..n {
        let g = 0.01 * k as f64;
        roads.push(Road::straight(&v, 0, k as u32 + 1, RoadClass::Residential, 4.0, move |s| s * g));
    }
    graph(&v, roads)
}

#[test]
fn many_arms_and_close_arms_get_a_surface() {
    for (n, spread) in [(10, 36.0), (12, 30.0), (4, 3.0), (5, 2.5)] {
        let g = star(n, spread);
        let what = format!("{n} arms {spread}° apart");
        assert!(without(&g).is_empty(), "{what}: {:?}", without(&g));
        assert_eq!(check_surfaces(&g, &what), 1, "{what}");
        let js = JunctionSet::new(&g);
        assert!(js.is_plan(&g, 0), "{what}: made by the plan");
    }
}

#[test]
fn a_straight_way_split_needs_no_surface() {
    let g = split(10.0, 6.0, 6.0, 0.0);
    let adj = g.adjacency();
    assert!(!needs_surface(&g, &adj[0], 0));
    assert!(needs_surface(&split(40.0, 6.0, 6.0, 0.0), &adj[0], 0));
    assert!(needs_surface(&split(10.0, 7.0, 5.0, 0.0), &adj[0], 0));
    assert!(needs_surface(&crossing([0.0; 4]), &[0, 1, 2], 0));
}

#[test]
fn the_carriageways_outline_holds_where_the_rules_cannot() {
    // The union outline alone (the plan's last resort) on a T and a fork:
    // simple, every mouth one run, the vertex inside.
    for g in [t_junction_at(0.03, 0.05, 30.0), fork(2.0), star(10, 36.0)] {
        let adj = g.adjacency();
        let c = g.vertices[0];
        let raws: Vec<_> = adj[0]
            .iter()
            .map(|&ei| super::super::raw_arm(&g, c, 0, ei).unwrap())
            .collect();
        let site = Site {
            plan: true,
            ..Site::single(&g, 0)
        };
        let p = union_patch(&g, &site, raws).expect("a surface");
        let pts: Vec<P2> = p.outline.iter().map(|o| xz(o.p)).collect();
        assert!(plane_mesh::crossing_pieces(&pts).is_empty());
        assert!(p.height_at(c).is_some());
        assert!(p.by_plan);
    }
}

#[test]
fn plan_surfaces_are_stored_and_made_again_the_same() {
    let g = fork(2.0);
    let js = JunctionSet::new(&g);
    let made = js.own_patch(&g, 0).expect("a surface").clone();
    assert!(made.by_plan);
    let index = JunctionIndex::of_set(&g, &js, super::super::section::FLAG_PLAN);
    assert!(index.planned());
    let mut bytes = Vec::new();
    write_junctions(&index, &mut bytes);
    let back = read_junctions(&bytes).unwrap();
    assert_eq!(back, index);
    match back.get(0) {
        Some(StoredRule::Patch(p)) => assert!(p.by_plan),
        r => panic!("{r:?}"),
    }
    let stored = JunctionSet::with_index(&g, Some(Arc::new(back)));
    assert!(stored.is_stored());
    assert_eq!(stored.own_patch(&g, 0), Some(&made));
}

#[test]
fn a_record_without_the_plan_byte_still_reads() {
    // A layout 5 section of before W2: no trailing byte.
    let g = t_junction(RoadClass::Secondary, 0.02, 0.04);
    let js = JunctionSet::new(&g);
    let mut index = JunctionIndex::of_set(&g, &js, 0);
    let mut bytes = Vec::new();
    write_junctions(&index, &mut bytes);
    // Strip the last byte of the only patch record (the plan byte): the
    // record length (u16) before its vertex says how long it is.
    let header = 1 + 1 + 8 + 4 + 4;
    let mut at = header;
    let mut old = bytes[..header].to_vec();
    while at < bytes.len() {
        let len = u16::from_le_bytes([bytes[at], bytes[at + 1]]) as usize;
        let rec = &bytes[at + 2..at + 2 + len];
        let kind = rec[4];
        let rec = if kind == 0 || kind == 2 { &rec[..len - 1] } else { rec };
        old.extend((rec.len() as u16).to_le_bytes());
        old.extend(rec);
        at += 2 + len;
    }
    let back = read_junctions(&old).unwrap();
    for (_, r) in &mut index.rules {
        if let StoredRule::Patch(p) = r {
            p.by_plan = false;
        }
    }
    assert_eq!(back, index);
}

#[test]
fn crossings_are_grade_separated_by_bridge_tunnel_or_layer() {
    // Two roads crossing at (0, 0) without a shared vertex.
    let v = [[-50.0, 0.0], [50.0, 0.0], [0.0, -50.0], [0.0, 50.0]];
    let make = || {
        graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Primary, 7.0, |_| 10.0),
                Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 10.0),
            ],
        )
    };
    let g = make();
    let c = crossings(&g, |_| 0);
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].separation, Separation::Untagged);
    assert!((c[0].at[0]).abs() < 1e-9 && (c[0].at[1]).abs() < 1e-9);
    assert!((c[0].edges[0].1 - 50.0).abs() < 1e-9);
    let mut b = make();
    b.edges[1].bridge = true;
    let c = crossings(&b, |_| 0);
    assert_eq!((c[0].separation, c[0].upper), (Separation::Bridge, Some(1)));
    let mut t = make();
    t.edges[0].tunnel = true;
    let c = crossings(&t, |_| 0);
    assert_eq!((c[0].separation, c[0].upper), (Separation::Tunnel, Some(1)));
    let c = crossings(&g, |e| if e == 0 { 1 } else { 0 });
    assert_eq!((c[0].separation, c[0].upper), (Separation::Layer, Some(0)));
    // Roads meeting at a shared vertex are a junction, not a crossing.
    assert!(crossings(&crossing([0.0; 4]), |_| 0).is_empty());
}

#[test]
fn the_plan_lists_every_surface_with_its_arms_and_model() {
    let g = fork(2.0);
    let js = JunctionSet::new(&g);
    let plan = SurfacePlan::of(&g, &js);
    assert!(plan.without.is_empty());
    assert_eq!(plan.surfaces.len(), 1);
    let s = &plan.surfaces[0];
    assert!(s.by_plan);
    // (Two of its arms lie on each other out to their cap: one of them
    // keeps its strip along the other.)
    assert!(s.arms.len() >= 2);
    for a in &s.arms {
        let e = &g.edges[a.edge];
        let at = if a.at_from { e.from } else { e.to };
        assert_eq!(at.0, 0);
        assert!(a.mouth_m > 0.0 && a.s_edge() >= 0.0 && a.s_edge() <= a.edge_len);
    }
    assert!(s.outline.len() >= 3);
    // A rule computed for every vertex: with VertexRule::Patch.
    assert!(matches!(js.rule(&g, 0), Some(VertexRule::Patch(_))));
}

#[test]
fn the_ride_takes_the_stored_surfaces_not_the_graphs() {
    // The server and the prediction ride what the package stores (4.8.10
    // W2): a stored index without a surface at the fork keeps none there,
    // although the graph would give it one.
    let g = fork(2.0);
    let js = JunctionSet::new(&g);
    let mut index = JunctionIndex::of_set(&g, &js, super::super::section::FLAG_PLAN);
    let computed = crate::RoadNetwork::new(g.clone());
    assert!(!computed.junctions_stored());
    assert!(computed.junctions().rule(&g, 0).is_some());
    let stored = crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index.clone())));
    assert!(stored.junctions_stored());
    assert_eq!(
        stored.junctions().own_patch(&g, 0),
        computed.junctions().own_patch(&g, 0)
    );
    index.rules.clear();
    let bare = crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index.clone())));
    assert!(bare.junctions().rule(&g, 0).is_none());
    // An index made for another graph is not taken.
    index.fingerprint ^= 1;
    let other = crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index)));
    assert!(!other.junctions_stored());
}


