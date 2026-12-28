use super::*;
use ocw_world::tunnels::fixture::{Shape, TUNNEL, shapes, world};

fn tunnel(pkg: &WorldPackage) -> PackageTunnel {
    let g = pkg.graph.as_deref().unwrap();
    let i = TUNNEL as u32;
    let next = ocw_world::tunnels::mouth::goes_on(g, &[i])[&i];
    PackageTunnel::of(pkg, g, i, next).unwrap()
}

/// The ground behind both portals pulled down to the road over 10 m, as the
/// rule that no ground stands on a road leaves it where a square lies in
/// front of the portal.
fn pulled_down(s: &Shape) -> WorldPackage {
    let mut pkg = world(s);
    let n = pkg.samples as usize;
    let sp = pkg.spacing_m();
    for (key, t) in &mut pkg.tiles {
        let o = key.origin(f64::from(pkg.tile_size_m));
        let h = t;
        for (i, y) in h.heights.iter_mut().enumerate() {
            let x = o[0] + (i % n) as f64 * sp;
            let z = o[1] + (i / n) as f64 * sp;
            let behind = (x - 400.0).min(600.0 - x);
            if (0.0..=10.0).contains(&behind) && (z - 500.0).abs() < 25.0 {
                *y = y.min(99.6);
            }
        }
    }
    pkg
}

/// The Steg tunnel's upper end (Liechtenstein, 2026-12-26): the ground cell
/// behind the frame was pulled down with the road in front, and the tube lay
/// on the hillside. The earth covers it in every shape of portal, and none
/// of it stands on the road in front.
#[test]
fn the_hill_closes_behind_a_portal_whose_ground_was_pulled_down() {
    for (name, s) in shapes() {
        let pkg = pulled_down(&s);
        let t = tunnel(&pkg);
        let e = earth(&pkg, TUNNEL as u32, &t);
        assert_eq!(t.mouths.len(), 2, "{name}");
        for m in &t.mouths {
            let [before, now] = bare_m2(&pkg, &t, m, &e);
            assert!(before > 20.0, "{name}: {before} m² bare before");
            // (Where the road turns off right at the frame it lies beside the
            // tube's corner, and the earth keeps off it.)
            let least = if s.turn != 0.0 || s.radius != 0.0 {
                ROAD_AT_CORNER_M2
            } else {
                BARE_LEAST_M2
            };
            assert!(now < least, "{name}: {now} m² still bare");
            for x in &m.road[1..m.on_road.min(m.road.len())] {
                for l in [-1.0, 0.0, 1.0] {
                    let q = x.at(l * s.width_m / 2.0);
                    let over = e.height(q[0], q[1]).filter(|y| *y > x.road_y - 0.2);
                    assert_eq!(over, None, "{name}: over the road at {q:?}");
                }
            }
        }
    }
}

use crate::portal_rules::BARE_LEAST_M2;

/// The most of a tube's corner a road turning off at the frame leaves bare.
pub(crate) const ROAD_AT_CORNER_M2: f64 = 35.0;

/// Beside another road the earth ends with room to its edge.
#[test]
fn the_earth_keeps_off_a_road_beside_the_tube() {
    let road = Road {
        points: vec![([0.0, 0.0], 100.0), ([50.0, 0.0], 100.0)],
        half: 3.0,
        bridge: false,
    };
    let far = [500.0, 500.0];
    let at = |z: f64| limit(std::slice::from_ref(&road), far, [20.0, z]);
    assert!(at(0.0) < 99.7 && at(3.9) < 99.7);
    assert!((at(9.0) - (100.0 - UNDER_ROAD_M + 5.0)).abs() < 1e-6);
    // The road the tunnel goes on as takes no room behind the plane.
    let own = limit(std::slice::from_ref(&road), [0.0, 0.0], [-2.0, 0.0]);
    assert!(own.is_infinite());
}

/// Each tile gets its own part, textured across it, all of it once.
#[test]
fn the_tiles_share_the_earth_out() {
    let pkg = pulled_down(&Shape::default());
    let e = earth(&pkg, TUNNEL as u32, &tunnel(&pkg));
    // (Tiles of 450 m would part it between the portals.)
    let parts = e.by_tile(450.0);
    assert!(parts.len() > 1);
    let n: usize = parts.values().map(|m| m.indices.len()).sum();
    assert_eq!(n, e.indices.len());
    for m in parts.values() {
        assert_eq!(m.uvs.len(), m.positions.len());
        assert!(m.normals.iter().all(|n| n[1] > 0.0));
    }
}
