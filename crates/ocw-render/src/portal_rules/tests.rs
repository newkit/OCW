use super::*;
use ocw_world::tunnels::fixture::{Shape, shapes, world};

/// The Steg tunnel's upper end (2026-12-24): a gap of a metre on both sides
/// between the lining's end and the portal's frame, the hill and the sky
/// showing through. Every shape of portal closes: straight, skewed, bent,
/// steep, climbing, narrow, wide, where the tunnel's way ends at it, a box.
#[test]
fn the_portals_close_in_every_shape() {
    let mut open = Vec::new();
    for (name, s) in shapes() {
        let (r, n) = measure_portals(&world(&s), None);
        assert_eq!(n, 2, "{name}");
        // (A tube bare over the terrain alone is listed with what the earth
        // over it leaves: `portal_earth`.)
        let gaps = |f: &&crate::road_rules::RuleFinding| {
            f.key != BARE || f64::from(f.value) >= crate::portal_earth::tests::ROAD_AT_CORNER_M2
        };
        for f in r.findings.iter().filter(gaps) {
            open.push(format!(
                "{name}: {:.2} % at {:?}: {}",
                f.value, f.at, f.note
            ));
        }
    }
    assert!(open.is_empty(), "{}", open.join("\n"));
}

/// The check sees a gap: a scene whose lining ends a metre before its frame,
/// and one without the walls in front.
#[test]
fn a_gap_is_found() {
    let pkg = world(&Shape::default());
    let g = pkg.graph.as_deref().unwrap();
    let i = ocw_world::tunnels::fixture::TUNNEL as u32;
    let next = ocw_world::tunnels::mouth::goes_on(g, &[i])[&i];
    let t = PackageTunnel::of(&pkg, g, i, next).unwrap();
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let m = &t.mouths[0];
    let x = m.road[0].p[0] as f32;
    let scene = |drop: &dyn Fn(&[Vec3; 3]) -> bool| {
        let meshes = t.meshes(0);
        let tris = [&meshes.tube, &meshes.lit]
            .into_iter()
            .flat_map(|p| {
                p.indices
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .map(|x| x.map(|i| Vec3::from(p.positions[i as usize])))
                    .collect::<Vec<_>>()
            })
            .filter(|t| !drop(t))
            .collect();
        let pieces = structure_cut_pieces(
            std::iter::once((&t.samples[..], &t.sections[..], &t.mouths[..])),
            &ground,
            m.road[0].p,
        );
        Scene {
            tris,
            cut: TunnelCut::new(&pieces),
            volumes: ocw_world::tunnels::space::volumes(
                &g.edges[i as usize],
                i,
                Some(&t.sections),
                &t.mouths,
            ),
            mouths: t.mouths.iter().map(|m| (i, m.clone())).collect(),
            lanes: crate::tunnel_clear::Cutter::new(&t.rooms.lanes, 0.0),
            ground: &ground,
        }
    };
    // (Without the road's strips the floor in front of the portal is open:
    // only what leaves level or upwards counts here.)
    let level = |s: Scene| {
        let (gaps, _) = s.gaps(&t, m);
        gaps.iter().filter(|g| g.1.y > 100.2).count()
    };
    assert_eq!(level(scene(&|_| false)), 0);
    // The lining's last metre.
    let lining = |v: &[Vec3; 3]| v.iter().all(|p| (x - 0.01..x + 1.6).contains(&p.x));
    assert!(level(scene(&lining)) > 20);
    // The walls in front.
    let walls = |v: &[Vec3; 3]| v.iter().all(|p| p.x < x - 0.55);
    assert!(level(scene(&walls)) > 20);
}

/// Andorra, way 6242756 (2026-12-27): the road bends right at the portal, so
/// frame and lining end on a plane three degrees off the mouth's. The
/// lining's floor 8 mm over the road's strip on the side where it reaches
/// farther out lies behind the frame, where it is the road.
#[test]
fn the_linings_floor_behind_a_turned_frame_is_no_floor_on_the_road() {
    let pkg = world(&Shape::default());
    let g = pkg.graph.as_deref().unwrap();
    let i = ocw_world::tunnels::fixture::TUNNEL as u32;
    let next = ocw_world::tunnels::mouth::goes_on(g, &[i])[&i];
    let t = PackageTunnel::of(&pkg, g, i, next).unwrap();
    let m = &t.mouths[0];
    let x = m.road[0];
    let straight = drawn_out(&t, m);
    assert!((straight[0] - x.dir[0]).hypot(straight[1] - x.dir[1]) < 1e-3);
    let (sin, cos) = 4.0f64.to_radians().sin_cos();
    let turned = [
        x.dir[0] * cos - x.dir[1] * sin,
        x.dir[0] * sin + x.dir[1] * cos,
    ];
    // A strip across the road from 2 m behind the frame to its plane.
    let floor = |out: [f64; 2], up: f64| {
        let at = |l: f64, back: f64| {
            Vec3::new(
                (x.p[0] - out[1] * l - out[0] * back) as f32,
                (x.road_y + up) as f32,
                (x.p[1] + out[0] * l - out[1] * back) as f32,
            )
        };
        let (a, b, c, d) = (at(-4.0, 2.0), at(4.0, 2.0), at(-4.0, 0.0), at(4.0, 0.0));
        vec![[a, b, c], [c, b, d]]
    };
    let road = floor(x.dir.map(|v| -v), 0.0);
    let on = |out| over_the_road(m, t.width, out, &[(i, floor(turned, 0.008))], &road).0;
    assert!(on(x.dir) > 0, "it does reach past the mouth's plane");
    assert_eq!(on(turned), 0);
}

/// The first pictures of the closed portals (2026-12-26): a line of sky a
/// centimetre high under the front edge of the lining's floor, too thin for
/// the rays all round. Aimed at from outside, something is drawn there.
#[test]
fn no_line_of_sky_under_the_edge_of_the_linings_floor() {
    for (name, s) in shapes() {
        let pkg = world(&s);
        let g = pkg.graph.as_deref().unwrap();
        let i = ocw_world::tunnels::fixture::TUNNEL as u32;
        let next = ocw_world::tunnels::mouth::goes_on(g, &[i])[&i];
        let t = PackageTunnel::of(&pkg, g, i, next).unwrap();
        let lit = &t.meshes(0).lit;
        let tris: Vec<[Vec3; 3]> = lit
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|x| x.map(|i| Vec3::from(lit.positions[i as usize])))
            .collect();
        for m in &t.mouths {
            let x = m.road[0];
            let out = Vec3::new(x.dir[0] as f32, 0.0, x.dir[1] as f32);
            for l in [-0.95, -0.6, -0.2, 0.3, 0.7, 0.95] {
                let q = x.at(l * x.half);
                let y = x.road_y as f32 + crate::ROAD_SURFACE_LIFT_M - 0.007;
                let foot = Vec3::new(q[0] as f32, y, q[1] as f32);
                let eye = foot + out * 4.0 + Vec3::Y * EYE_UP_M as f32;
                let d = (foot - eye).normalize();
                let far = eye.distance(foot);
                let hit = tris
                    .iter()
                    .filter_map(|t| hit_tri(eye, d, t))
                    .any(|h| (h - far).abs() < 0.05);
                assert!(hit, "{name}: under the floor's edge at {foot:?}");
            }
        }
    }
}

/// The video of the Steg tunnel (2026-12-24) at the layer it was seen: the
/// tile as both apps build it, a spruce wood over the hill. Before, trees
/// whose foot lay between the tube's floor and its crown stood in the tube,
/// with ferns, tufts and a bush on its floor and in the gap at the portal.
#[test]
fn no_drawn_plant_or_ground_detail_stands_in_a_tunnel_through_a_wood() {
    use crate::ground_detail::{DetailSource, Params};
    use ocw_world::road_clear::{PlantShape, RoadSpace};
    let key = TileKey { x: 0, z: 0 };
    let flat = Shape {
        rise: 0.25,
        before_m: 8.0,
        ..Shape::default()
    };
    for (name, s) in shapes().into_iter().chain([("flat", flat)]) {
        let pkg = std::sync::Arc::new(world(&s));
        let space = RoadSpace::for_tile(&pkg, key);
        let m = crate::package::build_tile_meshes(&pkg, key).unwrap();
        let (mut plants, mut over) = (0, 0);
        for ch in m.plants.chunks.iter().chain(&m.plants.details) {
            for p in &ch.near.plants {
                let b = (p.at.base + Vec3::from(ch.origin))
                    .to_array()
                    .map(f64::from);
                let shape = PlantShape::of(p.sp, p.at.scale);
                assert_eq!(
                    space.in_tunnel(b, &shape),
                    None,
                    "{name}: {:?} at {b:?}",
                    p.sp
                );
                plants += 1;
                // The wood on the hill stays.
                let on_hill = (410.0..590.0).contains(&b[0]) && (b[2] - 500.0).abs() < 4.0;
                over += usize::from(on_hill);
            }
        }
        assert!(plants > 1000, "{name}: {plants}");
        assert!(over > 5, "{name}: {over} trees over the tunnel");
        let src = DetailSource {
            pkg: std::sync::Arc::downgrade(&pkg),
            member: 0,
            tile: m.ground_detail,
        };
        let mut bits = 0;
        for c in &src.tile.chunks {
            for b in src.bits(&pkg, c, &Params::FULL) {
                let p = b.pos.to_array().map(f64::from);
                let shape = PlantShape::hedge(f64::from(b.size), f64::from(b.size));
                let hit = space.in_tunnel(p, &shape).filter(|_| !b.road);
                assert_eq!(hit, None, "{name}: {:?} at {p:?}", b.kind);
                bits += 1;
            }
        }
        assert!(bits > 500, "{name}: {bits} bits");
    }
}
