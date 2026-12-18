use super::fixture::{H, two_zones};
use super::*;

/// The cut end of the strip of `pkg` (local metres, height) and the point
/// `ROW_M` inside it, both in latitude / longitude.
fn strip_end(pkg: &WorldPackage, west: bool) -> ([f64; 3], [f64; 3]) {
    let s = &pkg
        .tiles
        .values()
        .find(|t| !t.roads.is_empty())
        .expect("strip")
        .roads[0];
    let n = s.points.len();
    let (e, i) = if west {
        (s.points[n - 1], s.points[n - 2])
    } else {
        (s.points[0], s.points[1])
    };
    let p = pkg.projection();
    let ll = |q: [f32; 3]| {
        let (la, lo) = p.unproject([f64::from(q[0]), f64::from(q[2])]);
        [la, lo, f64::from(q[1])]
    };
    (ll(e), ll(i))
}

/// Metres between two lat / lon points (small distances).
fn metres(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dy = (a[0] - b[0]) * 111_200.0;
    let dx = (a[1] - b[1]) * 111_200.0 * a[0].to_radians().cos();
    (dx * dx + dy * dy).sqrt()
}

#[test]
fn the_fixture_has_the_step_and_the_angle() {
    let (a, b) = two_zones(0.04, 3.0);
    let (ea, _) = strip_end(&a, true);
    let (eb, _) = strip_end(&b, false);
    // Both cut at 6 E, each drawn 0.5 m on past it.
    assert!((metres(ea, eb) - 1.0).abs() < 0.01, "{}", metres(ea, eb));
    assert!((eb[2] - ea[2] - 0.04).abs() < 1e-4);
}

#[test]
fn both_ends_meet_on_one_seam_at_one_height() {
    let (mut a, mut b) = two_zones(0.04, 3.0);
    let r = seam_packages(&mut a, &mut b);
    assert_eq!(r.links.len(), 1, "{r:?}");
    let l = &r.links[0];
    assert!(l.left.is_none(), "{l:?}");
    assert!((l.step_m - 0.04).abs() < 1e-3);
    assert!((l.angle_deg - 3.0).abs() < 0.2, "{}", l.angle_deg);
    assert_eq!(l.ends, [1, 1]);
    let (ea, ia) = strip_end(&a, true);
    let (eb, ib) = strip_end(&b, false);
    // One seam, one height (the mean): each end OVERLAP_M past it.
    assert!(
        (metres(ea, eb) - 2.0 * OVERLAP_M).abs() < 0.002,
        "{}",
        metres(ea, eb)
    );
    assert!((ea[2] - eb[2]).abs() < 1e-4, "{} {}", ea[2], eb[2]);
    assert!((ea[2] - (H + 0.02)).abs() < 1e-4);
    // The last metre of both strips on one line through the seam: the
    // point inside a, the seam and the point inside b in a row.
    assert!((metres(ia, ea) - ROW_M - OVERLAP_M).abs() < 0.01);
    assert!((metres(ib, eb) - ROW_M - OVERLAP_M).abs() < 0.01);
    let da = [ea[0] - ia[0], ea[1] - ia[1]];
    let db = [ib[0] - eb[0], ib[1] - eb[1]];
    let cross = da[0] * db[1] - da[1] * db[0];
    let dot = da[0] * db[0] + da[1] * db[1];
    assert!(dot > 0.0);
    assert!(
        (cross / dot).abs() < 1e-3,
        "end rows turned against each other"
    );
}

#[test]
fn the_rider_rides_what_is_drawn_and_the_ramp_is_gentle() {
    let (mut a, mut b) = two_zones(0.30, 0.0);
    let r = seam_packages(&mut a, &mut b);
    assert!(r.links[0].left.is_none());
    // A ramp of 0.15 m on each side: at least 20 m.
    assert!(
        r.links[0]
            .ramps_m
            .iter()
            .all(|&m| (RAMP_MIN_M..=40.0).contains(&m))
    );
    for (pkg, west) in [(&a, true), (&b, false)] {
        let g = pkg.graph.as_deref().expect("graph");
        let e = &g.edges[0];
        let s = &pkg
            .tiles
            .values()
            .find(|t| !t.roads.is_empty())
            .expect("strip")
            .roads[0];
        // Every strip point at the height the rider rides there.
        for q in &s.points {
            let (d, off) = along_of(&e.points, [f64::from(q[0]), f64::from(q[2])]);
            assert!(off < 0.05);
            let h = e.height_at(d).expect("profile");
            assert!(
                (h - f64::from(q[1])).abs() < 2e-3,
                "drawn {} ridden {h}",
                q[1]
            );
        }
        // The cut at the seam height, the far end where it was.
        let (cut, far) = if west {
            (*e.profile.last().unwrap(), e.profile[0])
        } else {
            (e.profile[0], *e.profile.last().unwrap())
        };
        assert!((cut - (H + 0.15)).abs() < 1e-9);
        assert!((far - if west { H } else { H + 0.30 }).abs() < 1e-9);
        // No grade over 1.5 % added (smoothstep: 1.5 × the mean).
        for w in e.profile.windows(2) {
            assert!((w[1] - w[0]).abs() / PROFILE_STEP_M <= 0.015 + 1e-9);
        }
    }
    // The terrain under the cut followed the road (kept 0.3 m below).
    let t = a.height(899.0, 500.0).expect("terrain");
    assert!((t - (H + 0.15 - 0.3)).abs() < 0.05, "{t}");
}

#[test]
fn the_junction_sections_keep_fitting_the_graph() {
    use ocw_world::junction::section::{JunctionData, StripEdges};
    let (mut a, mut b) = two_zones(0.04, 0.0);
    let fp = a.graph.as_deref().unwrap().fingerprint();
    a.junctions = Some(Arc::new(JunctionData {
        index: None,
        strip_edges: Some(StripEdges {
            fingerprint: fp,
            tiles: Default::default(),
        }),
        mini_roundabouts: None,
        wire: None,
    }));
    seam_packages(&mut a, &mut b);
    let g = a.graph.as_deref().unwrap();
    assert_ne!(g.fingerprint(), fp);
    let j = a.junctions.as_deref().unwrap();
    assert!(j.strip_edges_for(g).is_some());
}

#[test]
fn bridges_far_ends_and_big_steps_are_left() {
    let (mut a, mut b) = two_zones(2.5, 0.0);
    let r = seam_packages(&mut a, &mut b);
    assert!(r.links[0].left.as_deref().unwrap().contains("in height"));
    let (mut a, mut b) = two_zones(0.04, 0.0);
    let mut g = (*a.graph.clone().unwrap()).clone();
    g.edges[0].bridge = true;
    a.graph = Some(Arc::new(g));
    let before = a.clone();
    let r = seam_packages(&mut a, &mut b);
    assert!(r.links[0].left.as_deref().unwrap().contains("bridge"));
    assert_eq!(a, before);
    assert_eq!(r.seamed(), 0);
}

#[test]
fn seaming_twice_changes_nothing_more() {
    let (mut a, mut b) = two_zones(0.04, 3.0);
    seam_packages(&mut a, &mut b);
    let (a1, b1) = (a.clone(), b.clone());
    let r = seam_packages(&mut a, &mut b);
    // The roads' own directions stay (the graph keeps its geometry); the
    // heights are one, the strips' ends where they were laid.
    assert!(r.links[0].step_m < 1e-6);
    for (x, y, west) in [(&a1, &a, true), (&b1, &b, false)] {
        let (e0, i0) = strip_end(x, west);
        let (e1, i1) = strip_end(y, west);
        assert!(metres(e0, e1) < 1e-3 && metres(i0, i1) < 1e-3);
        assert!((e0[2] - e1[2]).abs() < 1e-4 && (i0[2] - i1[2]).abs() < 1e-4);
    }
}

#[test]
fn a_strip_drawn_on_past_its_cut_ends_on_the_seam() {
    // The builder draws a cut road 0.5 m past its boundary vertex: both
    // sides lie on each other over 1 m.
    let (mut a, mut b) = two_zones(0.0, 0.0);
    let (ea, _) = strip_end(&a, true);
    let (eb, _) = strip_end(&b, false);
    assert!((metres(ea, eb) - 1.0).abs() < 0.01);
    let r = seam_packages(&mut a, &mut b);
    assert_eq!(r.links[0].ends, [1, 1]);
    let (ea, _) = strip_end(&a, true);
    let (eb, _) = strip_end(&b, false);
    assert!(
        (metres(ea, eb) - 2.0 * OVERLAP_M).abs() < 0.002,
        "{}",
        metres(ea, eb)
    );
}
