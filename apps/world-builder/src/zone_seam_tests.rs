//! Roads continuous across a UTM-zone border (spec 4.8.10 W2c (6), R4) as
//! the rider sees them: a road cut at 6 E into a package of zone 31N and
//! one of 32N, 4 cm apart in height and leaving the border 3° turned,
//! meshed as both apps draw it (`ocw_render::road_rules::tile_roads`) on
//! both sides of the seam, before and after `zone_seam::seam_packages`.

use ocw_render::road_rules::{measure_package, tile_roads};
use ocw_world::TileKey;
use ocw_world::WorldPackage;
use ocw_worldgen::zone_seam::fixture::{WIDTH_M, two_zones};
use ocw_worldgen::zone_seam::seam_packages;

/// The zone-border findings of `a` against `b` (and back).
fn border_findings(a: &WorldPackage, b: &WorldPackage) -> Vec<String> {
    let mut out = Vec::new();
    for (p, q) in [(a, b), (b, a)] {
        for f in measure_package(p, None, &[q]).findings {
            if f.key == "road.holes.zone_border" {
                out.push(f.note);
            }
        }
    }
    out
}

/// Across the whole carriageway, 2 cm before the seam in `a` and 2 cm
/// after it in `b`: the drawn heights (the largest step, and how many of
/// the samples found no road on one side).
fn across_the_seam(a: &WorldPackage, b: &WorldPackage) -> (f32, usize) {
    let (pa, pb) = (a.projection(), b.projection());
    let ta = tile_roads(a, None, TileKey { x: 0, z: 0 });
    let tb = tile_roads(b, None, TileKey { x: 0, z: 0 });
    // The seam: a's cut (its boundary vertex); the line square to the
    // last piece of a's drawn strip (its end row) through it.
    let g = a.graph.as_deref().unwrap();
    let cut = *g.edges[0].points.last().unwrap();
    let s = &a.tiles[&TileKey { x: 0, z: 0 }].roads[0].points;
    let n = s.len();
    let d = {
        let (x, z) = (s[n - 1][0] - s[n - 2][0], s[n - 1][2] - s[n - 2][2]);
        let l = (x * x + z * z).sqrt();
        [x / l, z / l]
    };
    let e = [cut[0] as f32, 0.0, cut[1] as f32];
    let (mut worst, mut open) = (0.0f32, 0usize);
    let half = (WIDTH_M / 2.0) as f32 - 0.05;
    for k in -10..=10 {
        let u = half * k as f32 / 10.0;
        let c = [e[0] - d[1] * u, e[2] + d[0] * u];
        let before = [c[0] - d[0] * 0.02, c[1] - d[1] * 0.02];
        let after = [f64::from(c[0] + d[0] * 0.02), f64::from(c[1] + d[1] * 0.02)];
        let (lat, lon) = pa.unproject(after);
        let q = pb.project(lat, lon);
        let ha = ta.carriageway_heights(before[0], before[1]);
        let hb = tb.carriageway_heights(q[0] as f32, q[1] as f32);
        match (ha.first(), hb.first()) {
            (Some(x), Some(y)) => worst = worst.max((x - y).abs()),
            _ => open += 1,
        }
    }
    (worst, open)
}

#[test]
fn a_road_across_a_zone_border_is_drawn_without_step_or_gap() {
    let (mut a, mut b) = two_zones(0.04, 3.0);
    // Before: the step and the wedge between the two end rows.
    let before = border_findings(&a, &b);
    assert!(!before.is_empty(), "the detector sees the seam");
    let (step, open) = across_the_seam(&a, &b);
    assert!(step > 0.035, "{step}");
    // (The builder's 0.5 m overlap hides the wedge under the other road.)
    let _ = open;
    let r = seam_packages(&mut a, &mut b);
    assert_eq!(r.seamed(), 1, "{r:?}");
    // After: one seam line, one height, the whole width.
    let after = border_findings(&a, &b);
    assert!(after.is_empty(), "{after:?}");
    let (step, open) = across_the_seam(&a, &b);
    assert!(step < 0.005, "{step}");
    assert_eq!(open, 0);
}

#[test]
fn a_level_straight_road_across_the_border_stays_as_it_is() {
    let (mut a, mut b) = two_zones(0.0, 0.0);
    assert!(border_findings(&a, &b).is_empty());
    let r = seam_packages(&mut a, &mut b);
    assert!(r.links[0].step_m < 1e-9);
    assert!(border_findings(&a, &b).is_empty());
    assert!(across_the_seam(&a, &b).0 < 0.002);
}
