use super::super::fixtures::curving_fork;
use super::super::{JunctionSet, Patch};
use super::*;
use crate::graph::{RoadClass, RoadGraph};

fn patch_at(g: &RoadGraph, v: usize) -> Patch {
    JunctionSet::new(g)
        .patch(g, v)
        .cloned()
        .expect("a patch at the vertex")
}

/// Points on edge `ei`'s centre line every 0.25 m from the vertex out to
/// its mouth.
fn centre_points(g: &RoadGraph, p: &Patch, ei: usize) -> Vec<P2> {
    let arm = p.arms.iter().find(|a| a.edge == ei).expect("the arm");
    let pts = &g.edges[ei].points;
    let mut out = Vec::new();
    let mut s = 0.0;
    for w in pts.windows(2) {
        let l = norm(sub(w[1], w[0]));
        let mut t = 0.0;
        while t < l && s + t <= arm.mouth_m {
            out.push(add(w[0], mul(sub(w[1], w[0]), t / l)));
            t += 0.25;
        }
        s += l;
    }
    out
}

/// The bug: on the curving arm inside the junction surface the across
/// coordinate of the patch (the main arm's frame continued straight) left
/// the track's centre line – the grass band ran on straight. The wear's
/// frame keeps it on the centre line (within 2 cm) wherever the wear is
/// drawn.
#[test]
fn the_wear_follows_a_curving_arm_across_the_junction_surface() {
    let (g, ei) = curving_fork();
    let p = patch_at(&g, 0);
    let arm = p.arms.iter().position(|a| a.edge == ei).unwrap();
    let f = p.wear_frame();
    let (mut checked, mut old_worst, mut worst) = (0, 0.0f64, 0.0f64);
    for q in centre_points(&g, &p, ei) {
        if f.weight(q) < 0.5 {
            continue;
        }
        assert_eq!(
            f.nearest(q),
            arm,
            "{q:?}: the curving arm's line is nearest"
        );
        worst = worst.max(f.uv(arm, q)[0].abs());
        old_worst = old_worst.max(p.uv(q)[0].abs());
        checked += 1;
    }
    println!(
        "mouth {:.1} m, {checked} points: across off the centre line {worst:.3} m (the patch frame: {old_worst:.2} m)",
        p.arms[arm].mouth_m
    );
    assert!(checked >= 20, "{checked} points with wear");
    assert!(
        worst < 0.02,
        "the wear's across is {worst} m off the centre line"
    );
    assert!(old_worst > 0.5, "the fixture shows the bug: {old_worst}");
}

/// At every mouth row the wear's frame is the strip's: across from −half
/// to +half (the second arm of a through road in the first one's
/// orientation, so only its size), along the strip's along coordinate.
#[test]
fn the_wear_frame_meets_every_strip_at_its_mouth() {
    let (g, _) = curving_fork();
    let p = patch_at(&g, 0);
    let f = p.wear_frame();
    let second = p.one_road().map(|r| r[1]);
    for (i, a) in p.arms.iter().enumerate() {
        for k in 0..=10 {
            let t = k as f64 / 10.0;
            let q = [
                a.row[0][0] + (a.row[1][0] - a.row[0][0]) * t,
                a.row[0][2] + (a.row[1][2] - a.row[0][2]) * t,
            ];
            let [u, v] = f.uv(i, q);
            let want = a.half * (2.0 * t - 1.0);
            if second == Some(i) {
                assert!(
                    (u.abs() - want.abs()).abs() < 0.01,
                    "arm {i} at {t}: {u} vs {want}"
                );
            } else {
                assert!((u - want).abs() < 0.01, "arm {i} at {t}: {u} vs {want}");
                assert!(
                    (v - a.along).abs() < 0.1,
                    "arm {i} along {v} vs {}",
                    a.along
                );
            }
        }
    }
}

/// The wear is gone at the vertex, where the roads come together, and
/// whole at every mouth's centre.
#[test]
fn the_wear_fades_where_the_roads_come_together() {
    let (g, _) = curving_fork();
    let p = patch_at(&g, 0);
    let f = p.wear_frame();
    for a in &p.arms {
        println!("edge {} mouth {:.2} m", a.edge, a.mouth_m);
    }
    assert!(f.weight([0.0, 0.0]) < 1e-9, "{}", f.weight([0.0, 0.0]));
    for a in &p.arms {
        assert!(
            f.weight(a.centre) > 0.99,
            "mouth of edge {}: {}",
            a.edge,
            f.weight(a.centre)
        );
    }
    // A plain T: the side road's line meets the main road's at the vertex;
    // the through road's two arms are one road (no fade between them).
    let t = super::super::fixtures::t_junction(RoadClass::Track, 0.0, 0.0);
    let p = patch_at(&t, 0);
    let f = p.wear_frame();
    assert!(f.weight([0.0, 0.0]) < 1e-9);
    assert!(f.weight([-3.0, 0.0]) > 0.99 && f.weight([3.0, 0.0]) > 0.99);
}
