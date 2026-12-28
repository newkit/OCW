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
        let e = earth(&pkg, None, TUNNEL as u32, &t);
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
pub(crate) const ROAD_AT_CORNER_M2: f64 = 37.0;

/// Beside another road the earth ends with room to its edge.
#[test]
fn the_earth_keeps_off_a_road_beside_the_tube() {
    let road = Road {
        points: vec![([0.0, 0.0], 100.0), ([50.0, 0.0], 100.0)],
        half: 3.0,
        bridge: false,
    };
    let far = [500.0, 500.0];
    let at = |z: f64| limit(std::slice::from_ref(&road), far, [20.0, z], false);
    assert!(at(0.0) < 99.7 && at(3.9) < 99.7);
    assert!((at(9.0) - (100.0 - UNDER_ROAD_M + 5.0)).abs() < 1e-6);
    // The road the tunnel goes on as takes no room behind the plane.
    let own = limit(std::slice::from_ref(&road), [0.0, 0.0], [-2.0, 0.0], false);
    assert!(own.is_infinite());
}

/// A path over the tube below a steep bank: the earth under the path and the
/// ground in the bank are both off it, but not what is drawn between them
/// (Tenerife, 2026-12-28: ground on a path over a tunnel's end). And none of
/// it stands in the portal's plane, where the road begins.
#[test]
fn the_earth_stays_under_a_path_between_its_points() {
    let mut pkg = pulled_down(&Shape::default());
    let t = tunnel(&pkg);
    let m = t.mouths.iter().min_by(|a, b| a.s.total_cmp(&b.s)).unwrap();
    let x = &m.road[0];
    let y = x.road_y + over_tube(m.kind, 0.0, x.half) + 0.2;
    assert!((x.p[0] - 398.5).abs() < 0.1, "{:?} {:?}", x.p, x.dir);
    // The path from x = 403.2 to 405, the bank from there up to x = 410.
    let (n, sp) = (pkg.samples as usize, pkg.spacing_m());
    for (key, tile) in &mut pkg.tiles {
        let o = key.origin(f64::from(pkg.tile_size_m));
        for (i, h) in tile.heights.iter_mut().enumerate() {
            let at = [o[0] + (i % n) as f64 * sp, o[1] + (i / n) as f64 * sp];
            if at[0] >= 400.0 && at[0] <= 415.0 && (at[1] - 500.0).abs() < 30.0 {
                *h = match at[0] {
                    x if x < 401.0 => y - 1.5,
                    x if x < 406.0 => y - 0.3,
                    _ => y + 8.0,
                } as f32;
            }
        }
    }
    let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
    let mut path = g.edges[TUNNEL].clone();
    path.id.0 = 9999;
    path.tunnel = false;
    path.width_m = 1.8;
    path.points = vec![[404.1, 480.0], [404.1, 520.0]];
    path.profile = vec![y; path.profile.len()];
    g.edges.push(path);
    let e = earth(&pkg, None, TUNNEL as u32, &t);
    let mut seen = 0;
    for k in -160..=160 {
        for w in [-0.85, -0.4, 0.0, 0.4, 0.85] {
            let q = [404.1 + w, 500.0 + f64::from(k) / 8.0];
            assert!(pkg.surface_height(q[0], q[1]).unwrap() < y, "the ground");
            if let Some(h) = e.height(q[0], q[1]) {
                seen += 1;
                assert!(h < y, "{h} over the path at {y}, at {q:?}");
            }
        }
    }
    assert!(seen > 0, "no earth over the tube");
    assert_eq!(e.height(x.p[0], x.p[1]), None);
}

/// A square right on the tunnel's roof keeps the earth down (27.97 m over a
/// road at 21.3 m, Santa Cruz de Tenerife); the tunnel's own, in the tube
/// at its road's height there, does not.
#[test]
fn the_earth_stays_under_a_square_on_the_roof() {
    let square = |y: f64| {
        let v = |x: f64, z: f64| [x, y, z];
        let s = PlaceSurface::of_triangles(
            vec![v(0.0, 0.0), v(20.0, 0.0), v(20.0, 20.0), v(0.0, 20.0)],
            vec![[0, 1, 2], [0, 2, 3]],
        );
        let above = Above {
            roads: Vec::new(),
            portal: [0.0, 10.0],
            squares: vec![Square::new(Arc::new(s))],
        };
        above.limit([10.0, 9.0], 21.3)
    };
    assert!((square(27.97) - (27.97 - UNDER_ROAD_M)).abs() < 1e-6);
    assert!(square(21.4).is_infinite());
}

/// Each tile gets its own part, textured across it, all of it once.
#[test]
fn the_tiles_share_the_earth_out() {
    let pkg = pulled_down(&Shape::default());
    let e = earth(&pkg, None, TUNNEL as u32, &tunnel(&pkg));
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

/// Two tunnels beside each other, one still open where the other is in its
/// tube (ways 123531462 and 24331330, Santa Cruz de Tenerife): the verge of
/// the open one ends at the other's lane.
#[test]
fn an_open_stretchs_verge_ends_at_the_tunnel_beside_it() {
    // How far over the other's lane (its edge at z = `beside`) the open one's
    // dress lies, the ground `up` over the road there.
    let over_lane = |up: f32, beside: f64| {
        let mut pkg = world(&Shape::default());
        let (n, sp) = (pkg.samples as usize, pkg.spacing_m());
        for (key, tile) in &mut pkg.tiles {
            let o = key.origin(f64::from(pkg.tile_size_m));
            for (i, h) in tile.heights.iter_mut().enumerate() {
                if o[0] + (i % n) as f64 * sp < 400.0 {
                    *h += up;
                }
            }
        }
        let g = Arc::make_mut(pkg.graph.as_mut().unwrap());
        let y = g.edges[TUNNEL].height_at(10.0).unwrap();
        let mut other = g.edges[TUNNEL].clone();
        other.id.0 = 9999;
        other.width_m = 4.0;
        other.points = vec![[370.0, beside + 2.0], [470.0, beside + 2.0]];
        other.profile = vec![y; 21];
        g.edges.push(other);
        let tube = tn::Section {
            from: 0.0,
            to: 100.0,
            kind: SectionKind::Bored,
        };
        let sections = pkg.look.tunnels.as_mut().unwrap();
        sections.edges.insert(9999, vec![tube]);
        let pj = crate::junction_mesh::PackageJunctions::new(&pkg);
        let key = TileKey { x: 0, z: 0 };
        let look = Default::default();
        let m = crate::package::build_tile_meshes_with(&pkg, key, None, &look, pj.as_ref());
        let r = m.unwrap().roads;
        let over = y + f64::from(crate::ROAD_SURFACE_LIFT_M - crate::carriageways::CLEAR_M);
        let mut most = 0.0f64;
        for t in r.indices.as_chunks::<3>().0 {
            let v = t.map(|i| Vec3::from(r.positions[i as usize]));
            for k in 0..=20 {
                for l in 0..=20 - k {
                    let (a, b) = (k as f32 / 20.0, l as f32 / 20.0);
                    let q = v[0] + (v[1] - v[0]) * a + (v[2] - v[0]) * b;
                    if (385.0..395.0).contains(&q.x) && q.z < 508.0 && f64::from(q.y) > over {
                        most = most.max(f64::from(q.z) - beside);
                    }
                }
            }
        }
        most
    };
    for up in [-0.6, -0.2, 0.2, 0.4, 1.5] {
        let most = over_lane(up, 503.4);
        assert!(
            most < 0.1,
            "ground {up} m over the road: {most} m of the lane"
        );
    }
}
