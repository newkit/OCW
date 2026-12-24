use super::*;
use crate::road_mesh::{Kind, RoadMeshes, decode_b, road_meshes};
use ocw_world::graph::RoadClass;
use ocw_world::junction::fixtures::{self, Road};
use ocw_world::road_dress::MarkingStyle;
use ocw_world::{RoadDress, RoadLit, WorldPackage};

/// A straight strip along +x from (0, y, 50) to (`len`, y, 50), a point
/// every `step` metres.
fn strip(class: RoadClass, surface: RoadSurface, width: f32, len: f32, step: f32) -> RoadStrip {
    let n = (len / step).round() as usize;
    RoadStrip {
        class,
        width_m: width,
        points: (0..=n).map(|i| [i as f32 * step, 10.0, 50.0]).collect(),
        surface,
        dress: RoadDress::of_class(class, width),
        lit: RoadLit::Unknown,
        condition: Default::default(),
    }
}

fn meshes_with(
    strips: &[RoadStrip],
    dead: &[[f32; 2]],
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> RoadMeshes {
    let st = MarkingStyle::default();
    road_meshes(
        strips,
        &RoadContext {
            colours: None,
            ground,
            deck: &|_| false,
            style: &st,
            dead_ends: dead,
            clip: None,
            passages: None,
        },
    )
}

/// The ground 8 cm under the roads of [`strip`] (as the world builder
/// settles it).
fn settled(_: f32, _: f32) -> Option<f32> {
    Some(10.0 + crate::ROAD_SURFACE_LIFT_M - 0.08)
}

/// The carriageway's triangles (kind 0), in (x, z).
fn surface_tris(m: &MeshArrays) -> Vec<[Vec2; 3]> {
    m.indices
        .chunks(3)
        .filter(|t| {
            t.iter()
                .all(|&i| decode_b(m.uvs_b[i as usize][0]).1 == Kind::Surface as u8)
        })
        .map(|t| {
            [t[0], t[1], t[2]]
                .map(|i| Vec2::new(m.positions[i as usize][0], m.positions[i as usize][2]))
        })
        .collect()
}

fn covered(tris: &[[Vec2; 3]], q: Vec2) -> bool {
    tris.iter().any(|[a, b, c]| {
        let d1 = (b - a).perp_dot(q - a);
        let d2 = (c - b).perp_dot(q - b);
        let d3 = (a - c).perp_dot(q - c);
        let neg = d1 < -1e-5 || d2 < -1e-5 || d3 < -1e-5;
        let pos = d1 > 1e-5 || d2 > 1e-5 || d3 > 1e-5;
        !(neg && pos)
    })
}

/// Every surface triangle faces up (negative cross product in (x, z), as
/// the strips': the renderer culls the others).
fn all_up(m: &MeshArrays) {
    for t in m.indices.chunks(3) {
        let [a, b, c] = [t[0], t[1], t[2]]
            .map(|i| Vec2::new(m.positions[i as usize][0], m.positions[i as usize][2]));
        if t.iter()
            .all(|&i| decode_b(m.uvs_b[i as usize][0]).1 == Kind::Surface as u8)
        {
            assert!(
                (b - a).perp_dot(c - a) <= 1e-6,
                "a surface triangle faces down"
            );
        }
    }
}

/// The cap is the half disc of the road's width at the strip's last row:
/// every point of it is drawn, nothing beyond its radius, its corners are
/// the row's (no gap to the strip), and every triangle faces up.
#[test]
fn a_dead_end_gets_a_half_disc_of_the_road_width() {
    let s = strip(
        RoadClass::Residential,
        RoadSurface::Asphalt,
        5.0,
        100.0,
        5.0,
    );
    let m = meshes_with(&[s], &[[100.0, 50.0]], &settled).roads;
    all_up(&m);
    let tris = surface_tris(&m);
    let end = Vec2::new(100.0, 50.0);
    for k in 0..=36 {
        let a = (-90.0 + 5.0 * k as f32).to_radians();
        for r in [0.3, 1.2, 2.0, 2.4] {
            let q = end + Vec2::new(a.cos(), a.sin()) * r;
            assert!(covered(&tris, q), "{q} of the cap is not drawn");
        }
    }
    // Just beyond the row, across the whole width: no square cut.
    for k in 0..=10 {
        let q = Vec2::new(100.05, 50.0 - 2.3 + 0.46 * k as f32);
        assert!(covered(&tris, q), "{q} beyond the last row is open");
    }
    // Nothing of the surface beyond the radius.
    for (p, b) in m.positions.iter().zip(&m.uvs_b) {
        if decode_b(b[0]).1 == Kind::Surface as u8 && p[0] > 100.0 {
            let d = Vec2::new(p[0], p[2]).distance(end);
            assert!(d <= 2.5 + 1e-3, "surface vertex {p:?} {d} m from the end");
        }
    }
    // The cap's corners are the row's corners.
    for z in [47.5f32, 52.5] {
        let n = m
            .positions
            .iter()
            .zip(&m.uvs_b)
            .filter(|(p, b)| {
                decode_b(b[0]).1 == Kind::Surface as u8
                    && (p[0] - 100.0).abs() < 1e-4
                    && (p[2] - z).abs() < 1e-4
            })
            .count();
        assert!(n >= 2, "the row's corner at z {z} is not shared by the cap");
    }
    // The cap's surface stays on the road's plane (flat here) and paints
    // no lines.
    let lines = m
        .positions
        .iter()
        .zip(&m.uvs_b)
        .filter(|(p, b)| decode_b(b[0]).1 == Kind::Surface as u8 && p[0] > 100.01);
    for (p, b) in lines {
        assert!((p[1] - (10.0 + crate::ROAD_SURFACE_LIFT_M)).abs() < 1e-4);
        assert_eq!(b[1] as u32 & MARKING_BITS, 0, "the cap paints lines");
    }
}

/// A strip's start at a dead end gets its cap behind the start; a strip
/// end that is no dead end (a junction, the region's border, the next
/// tile) stays as it was: no surface beyond the row.
#[test]
fn the_cap_goes_on_the_dead_end_only() {
    let s = strip(
        RoadClass::Residential,
        RoadSurface::Asphalt,
        5.0,
        100.0,
        5.0,
    );
    let plain = meshes_with(std::slice::from_ref(&s), &[], &settled).roads;
    // The verges reach beyond the ends; the surface does not.
    assert!(
        plain
            .positions
            .iter()
            .zip(&plain.uvs_b)
            .filter(|(_, b)| decode_b(b[0]).1 == Kind::Surface as u8)
            .all(|(p, _)| p[0] >= -1e-4 && p[0] <= 100.0 + 1e-4)
    );
    let start = meshes_with(std::slice::from_ref(&s), &[[0.0, 50.0]], &settled).roads;
    all_up(&start);
    let tris = surface_tris(&start);
    assert!(covered(&tris, Vec2::new(-2.0, 50.0)));
    assert!(!covered(&tris, Vec2::new(102.0, 50.0)));
    // A dead end elsewhere (another road's) changes nothing here.
    let other = meshes_with(
        std::slice::from_ref(&s),
        &[[50.0, 50.0], [100.0, 80.0]],
        &settled,
    );
    assert_eq!(other.roads.positions.len(), plain.positions.len());
}

/// The vertices of a graph that are dead ends: one road, not cut by the
/// region's border, not a loop, not a tunnel.
#[test]
fn dead_ends_are_one_road_vertices_off_the_border() {
    let v = [
        [300.0, 300.0],
        [150.0, 300.0],
        [450.0, 300.0],
        [300.0, 450.0],
        [300.0, 150.0],
    ];
    let mut g = fixtures::graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |_| 0.1),
            Road::straight(&v, 0, 2, RoadClass::Residential, 5.0, |_| 0.1),
            Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, |_| 0.1),
            Road::straight(&v, 0, 4, RoadClass::Track, 3.0, |_| 0.1),
        ],
    );
    assert_eq!(dead_ends(&g).len(), 4);
    g.boundary_vertices.insert(ocw_world::graph::VertexId(2));
    g.edges[3].tunnel = true;
    let d = dead_ends(&g);
    assert_eq!(d, vec![[150.0, 300.0], [300.0, 450.0]]);
}

/// The package of a fixture graph, one tile (all in tile (0, 0)), the
/// ground 8 cm under the roads (0.1 m).
fn package(g: ocw_world::graph::RoadGraph) -> WorldPackage {
    let roads: Vec<RoadStrip> = fixtures::strips(&g).into_iter().map(|(_, s)| s).collect();
    let key = TileKey { x: 0, z: 0 };
    WorldPackage {
        name: "Fixture".into(),
        origin: (47.0, 9.0),
        tile_size_m: 1000.0,
        samples: 2,
        tiles: [(
            key,
            ocw_world::package::Tile {
                key,
                heights: vec![0.02; 4],
                roads,
            },
        )]
        .into_iter()
        .collect(),
        graph: Some(g.into()),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}

/// The regression at the layer the rider sees (spec 11.4.3 Q4): the
/// tile's road meshes as the app draws them, from a package with a
/// junction, two dead ends and a road cut by the region's border, with
/// and without the junction surfaces. Before step 1 every dead end ended
/// square (no surface beyond its last row); now the dead ends are round,
/// the border cut stays square and the junction gets no cap.
#[test]
fn the_tile_meshes_round_the_dead_ends_only() {
    let v = [
        [300.0, 300.0],
        [150.0, 300.0],
        [450.0, 300.0],
        [300.0, 450.0],
    ];
    let mut g = fixtures::graph(
        &v,
        vec![
            Road::straight(&v, 1, 0, RoadClass::Residential, 5.0, |_| 0.1),
            Road::straight(&v, 0, 2, RoadClass::Residential, 5.0, |_| 0.1),
            Road::straight(&v, 0, 3, RoadClass::Residential, 5.0, |_| 0.1),
        ],
    );
    g.boundary_vertices.insert(ocw_world::graph::VertexId(2));
    let pkg = package(g);
    let tile = &pkg.tiles[&TileKey { x: 0, z: 0 }];
    let pj = crate::junction_mesh::PackageJunctions::new(&pkg).unwrap();
    for junctions in [None, Some(&pj)] {
        let m = crate::package::tile_road_meshes(&pkg, tile, &[], None, junctions).roads;
        all_up(&m);
        let tris = surface_tris(&m);
        // West dead end (150, 300), out −x; south dead end (300, 450),
        // out +z: round.
        for (end, out) in [
            (Vec2::new(150.0, 300.0), Vec2::NEG_X),
            (Vec2::new(300.0, 450.0), Vec2::Y),
        ] {
            let side = out.perp();
            for q in [
                end + out * 2.0,
                end + out * 1.7 + side * 1.0,
                end + out * 1.7 - side * 1.0,
            ] {
                assert!(
                    covered(&tris, q),
                    "{q}: dead end {end} not capped ({junctions:?})",
                    junctions = junctions.is_some()
                );
            }
            assert!(!covered(&tris, end + out * 2.6));
        }
        // The border cut (450, 300): square, nothing beyond.
        assert!(!covered(&tris, Vec2::new(450.5, 300.0)));
        assert!(!covered(&tris, Vec2::new(451.5, 300.0)));
        // No cap at the junction: nothing in the corners behind its
        // north side, where no road goes.
        assert!(!covered(&tris, Vec2::new(300.0, 297.0)));
    }
}

/// An unpaved road fades into the ground over its last 10 m: a row 10 m
/// before the end (added on a long segment), no fade before it, the fade
/// growing to the end, on the surface, the verge and the cap alike; the
/// codes stay; a paved road and an unpaved one without a dead end do not
/// fade.
#[test]
fn unpaved_dead_ends_fade_into_the_ground() {
    let s = strip(RoadClass::Track, RoadSurface::Gravel, 3.0, 100.0, 50.0);
    let m = meshes_with(std::slice::from_ref(&s), &[[100.0, 50.0]], &settled).roads;
    let surf: Vec<(Vec3, f32)> = m
        .positions
        .iter()
        .zip(&m.uvs_b)
        .filter(|(_, b)| decode_b(b[0]).1 == Kind::Surface as u8)
        .map(|(p, b)| (Vec3::from(*p), decode_fade(b[0])))
        .collect();
    assert!(
        surf.iter().any(|(p, _)| (p.x - 90.0).abs() < 1e-3),
        "no row 10 m before the end"
    );
    for (p, w) in &surf {
        let d = Vec2::new(p.x, p.z).distance(Vec2::new(100.0, 50.0));
        assert!(
            (w - fade_at(d)).abs() < 0.01,
            "{p}: fade {w}, {d} m from the end"
        );
        if p.x < 89.9 {
            assert_eq!(*w, 0.0);
        }
    }
    assert!(surf.iter().any(|(p, w)| p.x > 99.0 && *w > 0.85));
    // No triangle mixes codes (bug 2026-12-18: a verge's skirt did), so
    // the fade cuts nothing before the last 10 m.
    let mixed = crate::road_holes::mixed_code_triangles(&m);
    assert!(mixed.is_empty(), "{mixed:?}");
    for t in m.indices.as_chunks::<3>().0 {
        if t.iter().all(|&i| m.positions[i as usize][0] < 89.0) {
            for &i in t {
                assert!(!fade_can_discard(m.uvs_b[i as usize][0], 1.5));
            }
        }
    }
    // The verge and the cap fade too, and every code decodes as before.
    for (p, b) in m.positions.iter().zip(&m.uvs_b) {
        let (layer, kind, _) = decode_b(b[0]);
        if kind == Kind::Shoulder as u8 && p[0] > 99.0 {
            assert!(decode_fade(b[0]) > 0.5);
        }
        assert!(layer < 8 && kind <= Kind::Crossing as u8);
    }
    let plain = meshes_with(std::slice::from_ref(&s), &[], &settled).roads;
    assert!(plain.uvs_b.iter().all(|b| b[0].fract() == 0.0));
    let paved = strip(RoadClass::Track, RoadSurface::Asphalt, 3.0, 100.0, 50.0);
    let p = meshes_with(&[paved], &[[100.0, 50.0]], &settled).roads;
    assert!(p.uvs_b.iter().all(|b| b[0].fract() == 0.0));
    assert!(
        surface_tris(&p).len() > surface_tris(&plain).len(),
        "the paved track's cap"
    );
}

/// The cap's kerb and sidewalk go round it where the road has them on
/// both sides, and the verge closes round the rim.
#[test]
#[ignore = "kerbs off until W2d (spec 4.8.10)"]
fn kerb_and_sidewalk_go_round_the_cap() {
    let mut s = strip(RoadClass::Residential, RoadSurface::Asphalt, 6.0, 60.0, 5.0);
    s.dress.sidewalk_m = [1.8, 1.8];
    let m = meshes_with(&[s], &[[60.0, 50.0]], &settled).roads;
    let of = |k: Kind| {
        m.positions
            .iter()
            .zip(&m.uvs_b)
            .filter(move |(_, b)| decode_b(b[0]).1 == k as u8)
            .map(|(p, _)| Vec3::from(*p))
    };
    // Kerb stones beyond the end, at the cap's radius.
    let tip = of(Kind::Kerb)
        .filter(|p| p.x > 62.9)
        .map(|p| Vec2::new(p.x, p.z).distance(Vec2::new(60.0, 50.0)))
        .collect::<Vec<_>>();
    assert!(!tip.is_empty(), "no kerb round the cap");
    assert!(tip.iter().all(|d| (d - 3.0).abs() < 0.05));
    assert!(
        of(Kind::Sidewalk).any(|p| p.x > 64.5),
        "no sidewalk round the cap"
    );
    assert!(
        of(Kind::Shoulder).any(|p| p.x > 65.0),
        "no verge round the cap"
    );
}

/// The cap never lies under the terrain: where the ground beyond the end
/// rises, the cap keeps over it (no z-fighting, nothing hidden), while
/// the row's corners stay the strip's.
#[test]
fn the_cap_keeps_over_rising_ground() {
    let s = strip(
        RoadClass::Residential,
        RoadSurface::Asphalt,
        5.0,
        100.0,
        5.0,
    );
    let rising =
        |x: f32, _: f32| Some(10.0 + crate::ROAD_SURFACE_LIFT_M - 0.08 + (x - 99.0).max(0.0) * 0.3);
    let m = meshes_with(&[s], &[[100.0, 50.0]], &rising).roads;
    for (p, b) in m.positions.iter().zip(&m.uvs_b) {
        if decode_b(b[0]).1 == Kind::Surface as u8 && p[0] > 100.01 {
            let g = rising(p[0], p[2]).unwrap();
            assert!(
                p[1] >= g + CAP_OVER_GROUND_M - 1e-4,
                "{p:?} under the ground {g}"
            );
        }
    }
}

/// The no-plant rule (spec 4.6.1) covers the cap: a tree on it is a
/// conflict, as one on the strip.
#[test]
fn no_plant_on_the_cap() {
    let v = [[300.0, 300.0], [150.0, 300.0]];
    let g = fixtures::graph(
        &v,
        vec![Road::straight(
            &v,
            1,
            0,
            RoadClass::Residential,
            5.0,
            |_| 0.1,
        )],
    );
    let pkg = package(g);
    let space = ocw_world::road_clear::RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let tree = ocw_world::road_clear::PlantShape::of(ocw_world::flora::Species::NorwaySpruce, 1.0);
    for k in 0..=12 {
        let a = (90.0 + 15.0 * k as f32).to_radians();
        let q = Vec2::new(150.0, 300.0) + Vec2::new(a.cos(), a.sin()) * 2.4;
        assert!(
            !space.clear([f64::from(q.x), 0.1, f64::from(q.y)], &tree),
            "a tree at {q} on the cap passes"
        );
    }
}
