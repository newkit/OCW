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
        if p.by_plan {
            covers_its_arms(g, p, &format!("{what}: vertex {v}"));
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

/// A plan surface covers its arms' carriageways from the vertex to their
/// mouths, along their real centre lines (the strips stop at the mouths:
/// a part left out is a hole in the road, I14).
fn covers_its_arms(g: &RoadGraph, p: &Patch, what: &str) {
    for a in &p.arms {
        let e = &g.edges[a.edge];
        let cum = super::super::cumulative(&e.points);
        let len = *cum.last().unwrap();
        let mut m = 0.5;
        while m < a.mouth_m - 0.3 {
            let (c, fwd) =
                super::super::frame_at(&e.points, &cum, if a.at_from { m } else { len - m });
            for k in [-1.0, 0.0, 1.0] {
                let q = add(c, mul(side_pos(fwd), k * (a.half - 0.15)));
                assert!(
                    p.height_at(q).is_some(),
                    "{what}: edge {} not covered {m:.1} m out, {:+.2} m across",
                    a.edge,
                    k * (a.half - 0.15)
                );
            }
            m += 0.5;
        }
    }
}

/// A road from −x to (0, 0) where two arms leave, `a` straight along +x
/// and `b` leaving `start_deg` off it and curving away (radius `r` m;
/// negative: curving back towards `a` first, then away).
fn curved_fork(start_deg: f64, r: f64) -> RoadGraph {
    let mut b = vec![[0.0, 0.0]];
    let (mut x, mut z, mut th) = (0.0f64, 0.0f64, start_deg.to_radians());
    for _ in 0..60 {
        x += 2.0 * th.cos();
        z += 2.0 * th.sin();
        th += 2.0 / r;
        b.push([x, z]);
    }
    let end = *b.last().unwrap();
    let v = [[0.0, 0.0], [-100.0, 0.0], [120.0, 0.0], end];
    let mut roads = vec![
        Road::straight(&v, 1, 0, RoadClass::Secondary, 7.0, |s| (s - 100.0) * 0.03),
        Road::straight(&v, 0, 2, RoadClass::Secondary, 7.0, |s| s * 0.03),
    ];
    roads.push(Road {
        from: 0,
        to: 3,
        points: b,
        class: RoadClass::Residential,
        width_m: 5.0,
        height: Box::new(|s| s * 0.03),
    });
    graph(&v, roads)
}

#[test]
fn curved_arms_are_covered_along_their_real_centre_lines() {
    // A side road leaving a few degrees off the main road and curving
    // away: its mouth lies far out, where its strip has cleared the main
    // road, and the surface follows its curve there (not its chord).
    for (start, r) in [(2.0, 60.0), (5.0, 40.0), (8.0, 25.0)] {
        let g = curved_fork(start, r);
        let what = format!("curved fork {start}°, radius {r} m");
        assert!(without(&g).is_empty(), "{what}: {:?}", without(&g));
        assert_eq!(check_surfaces(&g, &what), 1, "{what}");
    }
    // 1° and a wide curve: the side road leaves the main road's
    // carriageway only beyond W2's 40 m cap; W2b's surface reaches out to
    // where it has (spec 4.8.10 W2b), following both roads.
    let g = curved_fork(1.0, 120.0);
    assert!(without(&g).is_empty(), "{:?}", without(&g));
    assert_eq!(check_surfaces(&g, "curved fork 1°"), 1);
    assert!(
        JunctionSet::new(&g)
            .own_patch(&g, 0)
            .is_some_and(Patch::follows)
    );
}

#[test]
fn forks_get_a_surface_where_their_arms_part_and_are_reported_where_not() {
    // 5 m roads: from 8° the arms part within the 40 m cap; W2b: from
    // 3° within its 120 m (one surface over both, following their
    // profiles).
    for spread in [3.0, 5.0, 8.0, 12.0, 20.0, 40.0] {
        let g = fork(spread);
        assert!(without(&g).is_empty(), "fork {spread}°: {:?}", without(&g));
        assert_eq!(check_surfaces(&g, &format!("fork {spread}°")), 1);
    }
    // Narrower, the arms still lie on each other at the cap: no partial
    // surface (an arm left out would be drawn through it), reported.
    for spread in [1.0, 2.0] {
        let g = fork(spread);
        assert_eq!(
            without(&g),
            vec![(0, "its arms lie on each other")],
            "fork {spread}°"
        );
        assert!(JunctionSet::new(&g).own_patch(&g, 0).is_none());
    }
}

#[test]
fn t_junctions_get_a_surface_from_15_degrees() {
    // Closer (a 5 m side road 5° off either arm of a 7.5 m main road) it
    // still lies on the main road at the cap: reported, no surface.
    // W2b: from 5° (its mouth 72 m out, the surface following both
    // roads); at 2° it still lies on the main road at 120 m.
    for (mg, sg, angle) in [(0.0, 0.0, 2.0), (0.0, 0.0, 178.0)] {
        let g = t_junction_at(mg, sg, angle);
        assert_eq!(without(&g), vec![(0, "its arms lie on each other")]);
    }
    // A side road 5° off the main road climbing away from it (8 % up, 5 %
    // down) lies on it 9 m lower where they part: no fork, one road under
    // the other – no surface pulls them together.
    let g = t_junction_at(0.08, -0.05, 5.0);
    assert_eq!(
        without(&g),
        vec![(0, "its arms lie on each other at different heights")]
    );
    let g = t_junction_at(0.0, 0.0, 5.0);
    assert!(without(&g).is_empty(), "{:?}", without(&g));
    assert_eq!(check_surfaces(&g, "T at 5°"), 1);
    for angle in (15..=165).step_by(10) {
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
        roads.push(Road::straight(
            &v,
            0,
            k as u32 + 1,
            RoadClass::Residential,
            4.0,
            move |s| s * g,
        ));
    }
    graph(&v, roads)
}

#[test]
fn many_arms_and_close_arms_get_a_surface() {
    for (n, spread) in [(10, 36.0), (12, 30.0), (16, 22.5)] {
        let g = star(n, spread);
        let what = format!("{n} arms {spread}° apart");
        assert!(without(&g).is_empty(), "{what}: {:?}", without(&g));
        assert_eq!(check_surfaces(&g, &what), 1, "{what}");
        let js = JunctionSet::new(&g);
        assert!(js.is_plan(&g, 0), "{what}: made by the plan");
    }
}

/// A main road along x and a street leaving it at 25° that then runs
/// beside it (0.45 m between their carriageways) from 15 m to 50 m out,
/// level with it to 14 m and `terrace` metres above it from 24 m.
fn terrace(terrace: f64) -> RoadGraph {
    let v = [[0.0, 0.0], [-100.0, 0.0], [120.0, 0.0], [60.0, 30.0]];
    let roads = vec![
        Road::straight(&v, 1, 0, RoadClass::Secondary, 6.5, |_| 0.0),
        Road::straight(&v, 0, 2, RoadClass::Secondary, 6.5, |_| 0.0),
        Road {
            from: 0,
            to: 3,
            points: vec![[0.0, 0.0], [13.3, 6.2], [50.0, 6.2], [60.0, 30.0]],
            class: RoadClass::Residential,
            width_m: 5.0,
            height: Box::new(move |s| terrace * ((s - 14.0) / 10.0).clamp(0.0, 1.0)),
        },
    ];
    graph(&v, roads)
}

#[test]
fn a_street_on_a_terrace_beside_the_road_gets_no_surface() {
    // Andorra (-7110, -167): a street 3 m above the main road beside it
    // for 30 m; a surface where they part pulled the street's corner down
    // to the main road's edge along their whole run side by side.
    assert_eq!(
        without(&terrace(3.0)),
        vec![(0, "its arms run beside each other at different heights")]
    );
    // At the main road's level it is no terrace.
    assert!(
        without(&terrace(0.0))
            .iter()
            .all(|w| w.1 != "its arms run beside each other at different heights"),
        "{:?}",
        without(&terrace(0.0))
    );
}

#[test]
fn a_surface_never_covers_another_road() {
    // The ten-arm star with a road not joined to it passing 5 m from its
    // vertex at the same height: a surface there would hide that road's
    // strip (or be drawn through it) – none, reported.
    let mut v = vec![[0.0, 0.0]];
    for k in 0..10 {
        let a = (k as f64 * 36.0).to_radians();
        v.push([80.0 * a.cos(), 80.0 * a.sin()]);
    }
    v.push([-60.0, 5.0]);
    v.push([60.0, 5.0]);
    let mut roads: Vec<Road> = (0..10)
        .map(|k| Road::straight(&v, 0, k + 1, RoadClass::Residential, 4.0, |_| 0.0))
        .collect();
    roads.push(Road::straight(
        &v,
        11,
        12,
        RoadClass::Residential,
        4.0,
        |_| 0.0,
    ));
    let g = graph(&v, roads);
    assert_eq!(
        without(&g),
        vec![(0, "the surface would cover another road")]
    );
    // The same road 6 m below as a tunnel (it does not meet the
    // junction): the surface stays.
    let mut v2 = v.clone();
    v2.truncate(11);
    v2.push([-60.0, 5.0]);
    v2.push([60.0, 5.0]);
    let mut roads: Vec<Road> = (0..10)
        .map(|k| Road::straight(&v2, 0, k + 1, RoadClass::Residential, 4.0, |_| 0.0))
        .collect();
    roads.push(Road::straight(
        &v2,
        11,
        12,
        RoadClass::Residential,
        4.0,
        |_| -6.0,
    ));
    let mut g = graph(&v2, roads);
    g.edges[10].tunnel = true;
    assert!(without(&g).is_empty(), "{:?}", without(&g));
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
    for g in [t_junction_at(0.03, 0.05, 30.0), fork(10.0), star(10, 36.0)] {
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
    let g = star(10, 36.0);
    let js = JunctionSet::new(&g);
    let made = js.own_patch(&g, 0).expect("a surface").clone();
    assert!(made.by_plan);
    let index = JunctionIndex::of_set(&g, &js, super::super::section::FLAG_PLAN);
    assert!(index.planned());
    let mut bytes = Vec::new();
    write_junctions(&index, &mut bytes);
    let back = read_junctions(&bytes).unwrap();
    assert_eq!(back, index);
    match back.get(0).as_deref() {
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
        let rec = if kind == 0 || kind == 2 {
            &rec[..len - 1]
        } else {
            rec
        };
        old.extend((rec.len() as u16).to_le_bytes());
        old.extend(rec);
        at += 2 + len;
    }
    let back = read_junctions(&old).unwrap();
    for (_, r) in index.rules.make_mut() {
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
    let g = star(10, 36.0);
    let js = JunctionSet::new(&g);
    let plan = SurfacePlan::of(&g, &js);
    assert!(plan.without.is_empty());
    assert_eq!(plan.surfaces.len(), 1);
    let s = &plan.surfaces[0];
    assert!(s.by_plan);
    assert_eq!(s.arms.len(), 10);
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
    // W2): a stored index without a surface at the star keeps none there,
    // although the graph would give it one.
    let g = star(10, 36.0);
    let js = JunctionSet::new(&g);
    let mut index = JunctionIndex::of_set(&g, &js, super::super::section::FLAG_PLAN);
    let computed = crate::RoadNetwork::new(g.clone());
    assert!(!computed.junctions_stored());
    assert!(computed.junctions().rule(&g, 0).is_some());
    let stored =
        crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index.clone())));
    assert!(stored.junctions_stored());
    assert_eq!(
        stored.junctions().own_patch(&g, 0),
        computed.junctions().own_patch(&g, 0)
    );
    index.rules.make_mut().clear();
    let bare =
        crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index.clone())));
    assert!(bare.junctions().rule(&g, 0).is_none());
    // An index made for another graph is not taken.
    index.fingerprint ^= 1;
    let other = crate::RoadNetwork::new(g.clone()).with_junction_index(Some(Arc::new(index)));
    assert!(!other.junctions_stored());
}

/// Spec 4.8.10 W2 → W3: after the joint height solve the plan makes its
/// surfaces only where the solve planned them (its gates read heights the
/// solve changed: a surface the solve did not lay its arms onto stood 2 m
/// off them at Valünastrasse).
#[test]
fn the_plan_keeps_to_the_solve_s_vertices() {
    let g = star(10, 36.0);
    let n = g.vertices.len();
    let set = |at: bool| JunctionSet::new(&g).with_plan_vertices(&g, Arc::new(vec![at; n]));
    assert!(set(true).patch(&g, 0).is_some_and(|p| p.by_plan));
    assert!(set(false).patch(&g, 0).is_none());
    assert_eq!(
        SurfacePlan::of(&g, &set(false)).without,
        vec![(0, "no surface in the height solve's plan")]
    );
    // A mask for another graph is ignored.
    let other = JunctionSet::new(&g).with_plan_vertices(&g, Arc::new(vec![false; n + 1]));
    assert!(other.patch(&g, 0).is_some());
}

/// Spec 4.8.10 W2b (1), [`SURFACE_FIT_M`]: the same roundabout on ground
/// that rises and falls three times round the ring (±0.8 m, like the
/// streets of an old town on a hillside) gets no one surface – no
/// quadratic follows its roads; the solve would lift some by metres (Puerto
/// de la Cruz, Calle Valois: 4 m, and a 5.2 m climb over its last 15 m).
/// The even ring keeps its one surface.
#[test]
fn a_cluster_no_surface_follows_gets_none() {
    let at: Vec<f64> = (0..12).map(|k| 30.0 * f64::from(k)).collect();
    let mut g = super::super::fixtures::ring_roundabout(11.0, 13.0, &at);
    let fit = |g: &RoadGraph| {
        let js = JunctionSet::new(g);
        let p = js.own_patch(g, 0).expect("a surface").clone();
        let arms: Vec<(usize, bool, f64)> = p
            .arms
            .iter()
            .map(|a| (a.edge, a.at_from, a.mouth_m))
            .collect();
        let nodes = surface_nodes(g, &g.adjacency(), &p.members, &p.inner, &arms);
        surface_fit_m(true, g.vertices[p.vertex as usize], &nodes)
    };
    assert!(fit(&g) < 0.05, "the even ring: {:.3} m", fit(&g));
    for e in &mut g.edges {
        let (pos, _) = sample_points(&e.points, e.profile.len());
        for (h, q) in e.profile.iter_mut().zip(&pos) {
            *h += 0.8 * (3.0 * q[1].atan2(q[0])).sin();
        }
    }
    let js = JunctionSet::new(&g);
    for v in 0..12 {
        if let Some(p) = js.patch(&g, v) {
            assert!(
                p.members.len() < 12,
                "vertex {v}: one surface over {} members",
                p.members.len()
            );
        }
    }
    // What the cluster would hold misses by metres.
    let nodes: Vec<(P2, f64)> = (0..12)
        .map(|k| (g.vertices[k], g.edges[k].profile[0]))
        .collect();
    assert!(surface_fit_m(true, [0.0, 0.0], &nodes) > SURFACE_FIT_M);
}

/// Spec 4.8.10 W2b (1): a roundabout like the Adlerkreisel in Vaduz – a
/// ring 13 m wide round an island 4.5 m in radius, its junctions so close
/// (here twelve roads 30° apart, arcs of 5.8 m) that no junction alone has
/// room for its surface and no cluster's star outline holds them. Now it
/// is one surface over the ring and its mouths, the island a hole in it,
/// stored and read again the same. (Seven roads 40° – 60° apart each get
/// their own surface.)
#[test]
fn a_wide_roundabout_is_one_surface_round_its_island() {
    let at: Vec<f64> = (0..12).map(|k| 30.0 * f64::from(k)).collect();
    let g = super::super::fixtures::ring_roundabout(11.0, 13.0, &at);
    assert!(without(&g).is_empty(), "{:?}", without(&g));
    let js = JunctionSet::new(&g);
    let p = js.own_patch(&g, 0).expect("a surface").clone();
    assert!(
        p.by_plan && p.is_cluster() && p.follows(),
        "plan {} members {:?} inner {:?} holes {} arms {:?}",
        p.by_plan,
        p.members,
        p.inner,
        p.holes.len(),
        p.arms
            .iter()
            .map(|a| (a.edge, a.mouth_m))
            .collect::<Vec<_>>()
    );
    assert_eq!(p.members.len(), 12);
    for v in 1..12 {
        assert_eq!(js.patch(&g, v), Some(&p), "vertex {v}");
    }
    assert_eq!(check_surfaces(&g, "ring"), 1);
    // The island: a hole of about π · 4.5² = 64 m² (less where its edge
    // is cut to the arcs' chords).
    assert_eq!(p.holes.len(), 1, "{:?}", p.holes);
    let h = &p.holes[0];
    let a: f64 = (0..h.len())
        .map(|i| {
            let (q, r) = (h[i], h[(i + 1) % h.len()]);
            q[0] * r[1] - r[0] * q[1]
        })
        .sum::<f64>()
        .abs()
        / 2.0;
    assert!((40.0..75.0).contains(&a), "island {a:.1} m²");
    assert!(p.height_at([0.0, 0.0]).is_none(), "the island is no road");
    // The ring is covered all round, on its centre line and near its edges.
    for k in 0..72 {
        let d = (5.0 * f64::from(k)).to_radians();
        for rr in [5.5, 11.0, 17.0] {
            let q = [rr * d.cos(), rr * d.sin()];
            assert!(p.height_at(q).is_some(), "ring not covered at {q:?}");
        }
    }
    // It follows the 3 % slope.
    let hx = |x: f64| p.height_at([x, 0.0]).unwrap();
    assert!(
        (hx(16.0) - hx(6.0) - 0.3).abs() < 0.1,
        "{} {}",
        hx(6.0),
        hx(16.0)
    );
    // Stored with its hole, made again the same.
    let index = JunctionIndex::of_set(&g, &js, super::super::section::FLAG_PLAN);
    let mut bytes = Vec::new();
    write_junctions(&index, &mut bytes);
    let back = read_junctions(&bytes).unwrap();
    assert_eq!(back, index);
    match back.get(0).as_deref() {
        Some(StoredRule::Patch(s)) => assert_eq!(s.holes.len(), 1),
        r => panic!("{r:?}"),
    }
    let stored = JunctionSet::with_index(&g, Some(Arc::new(back)));
    let again = stored.own_patch(&g, 0).expect("the stored surface");
    assert_eq!(again.holes.len(), 1);
    assert!(again.height_at([0.0, 0.0]).is_none());
}

/// W2b (1), the Adlerkreisel: a wide roundabout two of whose roads are
/// split into pieces of 7 m by way splits (as OSM ways often are) stays
/// one surface. The cluster takes in the way splits up to 60 m along the
/// road, not the whole road (before: it chained along every split, grew
/// past 32 vertices at every level and the ring was left without a
/// surface; in Vaduz the cluster fell back to 20 m edges, too short for
/// the splitter islands).
#[test]
fn a_roundabout_with_split_roads_is_one_surface() {
    let at: Vec<f64> = (0..12).map(|k| 30.0 * f64::from(k)).collect();
    let g = super::super::fixtures::ring_roundabout_pieces(11.0, 13.0, &at, 7.0);
    assert!(g.edges.len() >= 24 + 2 * 12, "{} edges", g.edges.len());
    assert!(without(&g).is_empty(), "{:?}", without(&g));
    let js = JunctionSet::new(&g);
    let p = js.own_patch(&g, 0).expect("a surface").clone();
    assert!(p.by_plan && p.is_cluster(), "members {:?}", p.members);
    for v in 1..12 {
        assert_eq!(js.patch(&g, v), Some(&p), "vertex {v}");
    }
    // The ring, and the way splits within 60 m along the two split roads
    // (and the next one, where the arm starts).
    assert!(
        (12..=12 + 2 * 9).contains(&p.members.len()),
        "members {:?}",
        p.members
    );
    assert_eq!(p.holes.len(), 1);
}

/// W2b (1): three junctions in a row a few metres apart (edges of 6 m and
/// 9 m between them), side roads leaving on both sides, get surfaces.
#[test]
fn junctions_on_short_edges_in_a_row_get_surfaces() {
    let v = [
        [0.0, 0.0],
        [6.0, 0.0],
        [15.0, 0.0],
        [-100.0, 0.0],
        [115.0, 0.0],
        [-60.0, 80.0],
        [66.0, -80.0],
        [45.0, 90.0],
    ];
    let g = graph(
        &v,
        vec![
            Road::straight(&v, 3, 0, RoadClass::Secondary, 7.0, |s| (s - 100.0) * 0.02),
            Road::straight(&v, 0, 1, RoadClass::Secondary, 7.0, |s| s * 0.02),
            Road::straight(&v, 1, 2, RoadClass::Secondary, 7.0, |s| 0.12 + s * 0.02),
            Road::straight(&v, 2, 4, RoadClass::Secondary, 7.0, |s| 0.3 + s * 0.02),
            Road::straight(&v, 0, 5, RoadClass::Residential, 6.0, |s| s * 0.04),
            Road::straight(&v, 1, 6, RoadClass::Residential, 6.0, |s| 0.12 - s * 0.03),
            Road::straight(&v, 2, 7, RoadClass::Residential, 6.0, |s| 0.3 + s * 0.05),
        ],
    );
    assert!(without(&g).is_empty(), "{:?}", without(&g));
    assert!(check_surfaces(&g, "row") >= 1);
}

/// The edge grid finds what a look at every segment finds, and takes a few
/// bytes per road, not a list per cell (spec 10G *Where a phone's memory
/// goes*).
#[test]
fn the_edge_grid_finds_every_road_in_flat_lists() {
    let n = 12u32;
    let at = |i: u32| {
        [
            f64::from(i % n) * 70.0 - 300.0,
            f64::from(i / n) * 55.0 - 200.0,
        ]
    };
    let v: Vec<[f64; 2]> = (0..n * n).map(at).collect();
    let roads = (0..n * n)
        .filter(|i| i % n + 1 < n && i / n + 1 < n)
        .flat_map(|i| [(i, i + 1), (i, i + n), (i, i + n + 1)])
        .map(|(a, b)| Road::straight(&v, a, b, RoadClass::Residential, 5.0, |_| 0.0))
        .collect();
    let g = graph(&v, roads);
    let grid = EdgeGrid::new(&g);
    let cell = |x: f64| (x / GRID_CELL_M).floor() as i64;
    for (x, z, w) in [
        (0.0, 0.0, 5.0),
        (-300.0, -200.0, 60.0),
        (111.0, 90.0, 0.5),
        (900.0, 0.0, 9.0),
    ] {
        let (min, max) = ([x - w, z - w], [x + w, z + w]);
        let want: Vec<usize> = (0..g.edges.len())
            .filter(|&e| {
                g.edges[e].points.windows(2).any(|s| {
                    (0..2).all(|k| {
                        let (a, b) = (s[0][k].min(s[1][k]), s[0][k].max(s[1][k]));
                        cell(a) <= cell(max[k]) && cell(b) >= cell(min[k])
                    })
                })
            })
            .collect();
        assert_eq!(grid.near(min, max), want, "{x} {z}");
    }
    let cells: usize = grid.edges.len();
    assert!(
        grid.bytes() <= 16 * cells + 8,
        "{} for {cells}",
        grid.bytes()
    );
    assert!(
        EdgeGrid::new(&RoadGraph::default())
            .near([0.0; 2], [9.0; 2])
            .is_empty()
    );
}
