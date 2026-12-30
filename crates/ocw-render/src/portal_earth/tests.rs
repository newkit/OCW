use super::*;
use ocw_world::tunnels::fixture::{Shape, TUNNEL, shapes, world};

pub(crate) fn tunnel(pkg: &WorldPackage) -> PackageTunnel {
    let g = pkg.graph.as_deref().unwrap();
    let i = TUNNEL as u32;
    let next = ocw_world::tunnels::mouth::goes_on(g, &[i])[&i];
    PackageTunnel::of(pkg, g, i, next).unwrap()
}

/// The ground behind both portals pulled down to the road over 10 m, as the
/// rule that no ground stands on a road leaves it where a square lies in
/// front of the portal.
pub(crate) fn pulled_down(s: &Shape) -> WorldPackage {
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
                // (Its road lies at 100 m in the tunnel's middle.)
                *y = y.min((99.6 + s.grade * (x - 500.0)) as f32);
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
    let at = |z: f64| limit(std::slice::from_ref(&road), &[far], [20.0, z], false);
    assert!(at(0.0) < 99.7 && at(3.9) < 99.7);
    assert!((at(9.0) - (100.0 - UNDER_ROAD_M + 5.0)).abs() < 1e-6);
    // The road the tunnel goes on as takes no room behind the plane.
    let own = limit(
        std::slice::from_ref(&road),
        &[[0.0, 0.0]],
        [-2.0, 0.0],
        false,
    );
    assert!(own.is_infinite());
    // The earth asks for it, and keeps a building free.
    let beside = at(3.9);
    let above = Above {
        roads: vec![road],
        portals: vec![far],
        squares: Vec::new(),
        houses: vec![vec![[60.0, 60.0], [70.0, 60.0], [70.0, 70.0], [60.0, 70.0]]],
    };
    assert_eq!(above.limit([20.0, 3.9], 90.0), beside);
    assert_eq!(above.limit([65.0, 65.0], 90.0), f64::NEG_INFINITY);
    assert_eq!(above.limit([70.8, 65.0], 90.0), f64::NEG_INFINITY);
    assert!(above.limit([72.0, 65.0], 90.0) > 100.0);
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
    let y = x.road_y + roof(m.kind, 0.0, x.half) + DEPTH_M + 0.2;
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
            portals: vec![[0.0, 10.0]],
            squares: vec![Square::new(Arc::new(s))],
            houses: Vec::new(),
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

/// The terrain of `pkg` lowered by `by` (m) at (x, z).
fn lowered(pkg: &mut WorldPackage, by: &dyn Fn(f64, f64) -> f64) {
    let (n, sp) = (pkg.samples as usize, pkg.spacing_m());
    for (key, tile) in &mut pkg.tiles {
        let o = key.origin(f64::from(pkg.tile_size_m));
        for (i, h) in tile.heights.iter_mut().enumerate() {
            let at = [o[0] + (i % n) as f64 * sp, o[1] + (i / n) as f64 * sp];
            *h -= by(at[0], at[1]) as f32;
        }
    }
}

/// Tenerife, path tunnels 1154534472 and 1154534476 (2026-12-28): the hill
/// falls off beside the tube more steeply than the earth, which went on for
/// 24 m and ended up to 80 m over the ground, with a concrete wall as high
/// beside the frame. It ends on the ground now, whatever the slope, and on a
/// gentle one it still covers the tube.
#[test]
fn the_earth_never_ends_in_the_air() {
    for (name, s) in shapes() {
        for (fall, from) in [(0.4, 3.0), (0.9, 6.0), (1.3, 4.0), (3.0, 4.0), (8.0, 2.0)] {
            let mut pkg = pulled_down(&s);
            lowered(&mut pkg, &|x, z| {
                let beside = z - 500.0 - s.width_m / 2.0 - from;
                let hill = (390.0..=610.0).contains(&x);
                if hill { beside.max(0.0) * fall } else { 0.0 }
            });
            let t = tunnel(&pkg);
            let e = earth(&pkg, None, TUNNEL as u32, &t);
            let r = rims(&pkg, &t, &e);
            assert!(r.is_empty(), "{name}, falling {fall} to 1: {:?}", r[0]);
            // Nor does its wall run down a cliff.
            let foot = (e.face.positions.iter())
                .map(|p| t.samples[0].road_y - f64::from(p[1]))
                .fold(0.0, f64::max);
            assert!(foot < 7.5, "{name}, falling {fall} to 1: {foot} m down");
            if fall < 1.0 && s == Shape::default() {
                for m in &t.mouths {
                    let [before, now] = bare_m2(&pkg, &t, m, &e);
                    assert!(before > 20.0 && now < BARE_LEAST_M2, "{before} -> {now}");
                }
            }
        }
    }
}

/// A tube on flat ground from one portal to the other: one earth covers it
/// all, with a wall at both ends (Tenerife 100829415: each portal's earth
/// ended in the air before the other's).
#[test]
fn a_tube_without_a_hill_is_covered_from_end_to_end() {
    let s = Shape {
        rise: 0.002,
        ..Shape::default()
    };
    let pkg = world(&s);
    let t = tunnel(&pkg);
    let e = earth(&pkg, None, TUNNEL as u32, &t);
    assert!(rims(&pkg, &t, &e).is_empty());
    for m in &t.mouths {
        let [before, now] = bare_m2(&pkg, &t, m, &e);
        assert!(before > 200.0 && now < BARE_LEAST_M2, "{before} -> {now}");
        let x = &m.road[0];
        let wall = |p: &&[f32; 3]| {
            let d = [f64::from(p[0]) - x.p[0], f64::from(p[2]) - x.p[1]];
            (d[0] * x.dir[0] + d[1] * x.dir[1]).abs() < 0.5
        };
        assert!(e.face.positions.iter().filter(wall).count() > 40);
    }
    let q = [500.0, 500.0];
    let lying = |t: &[u32; 3]| {
        height_in(
            &t.map(|i| Vec3::from(e.positions[i as usize])),
            Vec2::from(q),
        )
    };
    let n = (e.indices.as_chunks::<3>().0.iter())
        .filter(|t| lying(t).is_some())
        .count();
    assert!((1..=2).contains(&n), "{n} over each other");
}

/// The walls beside the frame are lit from the side they face, to the left
/// and to the right: the material turns a normal round by the side of the
/// triangle that is seen, and one of the two was black (Steg; Tenerife way
/// 1154534472, 2026-12-28).
#[test]
fn both_walls_beside_the_frame_face_the_light() {
    let mut sides = [0, 0];
    for (name, s) in shapes() {
        let pkg = pulled_down(&s);
        let face = earth(&pkg, None, TUNNEL as u32, &tunnel(&pkg)).face;
        for t in face.indices.as_chunks::<3>().0 {
            let p = t.map(|i| Vec3::from(face.positions[i as usize]));
            let n = Vec3::from(face.normals[t[0] as usize]);
            let up = (p[1] - p[0]).cross(p[2] - p[0]);
            assert!(up.dot(n) >= 0.0, "{name}: {p:?} faces {n}");
            sides[usize::from(p[0].z > 500.0)] += 1;
        }
    }
    assert!(sides.iter().all(|n| *n > 20), "{sides:?}");
}

/// Between two of its points under the ground the earth's end came out where
/// the terrain dips: a gap with a black shadow, a metre long (Steg; Tenerife
/// way 27375517, 2026-12-28).
#[test]
fn the_earths_end_lies_under_the_ground_all_along() {
    let mut ends = 0;
    for (name, s) in shapes() {
        let mut pkg = pulled_down(&s);
        // A rough slope: every other grid point lower.
        let n = pkg.samples as usize;
        for t in pkg.tiles.values_mut() {
            for (i, y) in t.heights.iter_mut().enumerate() {
                if (i % n + i / n) % 2 == 1 {
                    *y -= 1.2;
                }
            }
        }
        let e = earth(&pkg, None, TUNNEL as u32, &tunnel(&pkg));
        let mut edges: HashMap<(u32, u32), u32> = HashMap::new();
        for t in e.whole.as_chunks::<3>().0 {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *edges.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        for ((a, b), _) in edges.into_iter().filter(|x| x.1 == 1) {
            let p = [a, b].map(|i| Vec3::from(e.positions[i as usize]));
            let over = |q: Vec3| {
                let g = pkg.surface_height(f64::from(q.x), f64::from(q.z));
                f64::from(q.y) - g.unwrap()
            };
            // (At the frame, and beside the tube's bare part, it ends open.)
            if p.iter()
                .any(|q| over(*q) > 0.02 || (q.z - 500.0).abs() < 6.5)
            {
                continue;
            }
            ends += 1;
            for k in 1..8 {
                let o = over(p[0].lerp(p[1], k as f32 / 8.0));
                assert!(o < 0.01, "{name}: {o} m over the ground at {p:?}");
            }
        }
    }
    assert!(ends > 100, "{ends}");
}

/// [`rims`] sees an end in the air: the earth of a gentle hill over the
/// terrain of a cliff.
#[test]
fn an_end_in_the_air_is_found() {
    let mut pkg = pulled_down(&Shape::default());
    let t = tunnel(&pkg);
    let e = earth(&pkg, None, TUNNEL as u32, &t);
    assert!(!e.is_empty() && rims(&pkg, &t, &e).is_empty());
    lowered(&mut pkg, &|_, z| if z > 505.0 { 30.0 } else { 0.0 });
    let r = rims(&pkg, &t, &e);
    assert!(r[0].1 > 10.0, "{r:?}");
}

/// Both apps draw the earth: with the terrain's material of its tile, as soon
/// as the tile is there.
#[test]
fn the_app_draws_the_earth() {
    use crate::ground::TerrainMaterial;
    use crate::package::{PackageWorld, TileStreamer};
    let pkg = pulled_down(&Shape::default());
    let parts = earth(&pkg, None, TUNNEL as u32, &tunnel(&pkg)).by_tile(1000.0);
    let points = (320..=420)
        .step_by(5)
        .map(|x| [f64::from(x), 100.0, 500.0])
        .collect();
    let road = ocw_world::Route::from_points("t", "T", points, false, 6.0).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, AssetPlugin::default()))
        .init_asset::<Mesh>()
        .init_asset::<Image>()
        .init_asset::<StandardMaterial>()
        .init_asset::<TerrainMaterial>()
        .init_resource::<TileStreamer>()
        .insert_resource(crate::RideView {
            riders: vec![crate::status_line::tests::rider()],
            ..crate::RideView::new(road)
        })
        .insert_resource(PackageWorld::single(Arc::new(pkg)));
    crate::tunnel::test_app(&mut app);
    let drawn = |app: &mut App| {
        let world = app.world_mut();
        let mut q = world.query::<(&Mesh3d, &MeshMaterial3d<TerrainMaterial>)>();
        q.iter(world).count()
    };
    app.update();
    assert_eq!(drawn(&mut app), 0);
    let world = app.world_mut();
    let material = world.resource::<Assets<TerrainMaterial>>().reserve_handle();
    let mut tiles = world.resource_mut::<TileStreamer>();
    for k in parts.keys() {
        tiles.terrain.insert((0, *k), material.clone());
    }
    crate::tunnel::scan_again(&mut app);
    app.update();
    assert_eq!(drawn(&mut app), parts.len());
}

/// The earth is judged as it is drawn: cut open at the road of another way
/// it ends in the air there, and only the lining of another tunnel closes it.
#[test]
fn earth_cut_open_at_a_road_ends_in_the_air() {
    use crate::tunnel_clear::{Rooms, opening};
    let pkg = pulled_down(&Shape::default());
    let t = tunnel(&pkg);
    let whole = earth(&pkg, None, TUNNEL as u32, &t);
    assert!(rims(&pkg, &t, &whole).is_empty());
    // A road along the tube's side, in the slope of the earth.
    let x = t.mouths[0].road[0];
    let at = |back: f64| {
        let q = x.at(x.half + 1.5);
        [q[0] - x.dir[0] * back, q[1] - x.dir[1] * back]
    };
    let y = x.road_y + 1.0;
    let road = [(at(2.0), y), (at(9.0), y)];
    let class = ocw_world::graph::RoadClass::Service;
    let rooms = opening(&road, 1.0, class);
    let mut cut = whole.clone();
    cut.keep_out(&Rooms {
        lanes: rooms.clone(),
        ..Default::default()
    });
    assert!(cut.indices != whole.indices, "nothing cut");
    assert!(!rims(&pkg, &t, &cut).is_empty(), "the cut is not found");
    let mut lined = whole.clone();
    lined.keep_out(&Rooms {
        tubes: rooms,
        ..Default::default()
    });
    assert!(rims(&pkg, &t, &lined).is_empty());
}
