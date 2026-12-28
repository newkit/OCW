//! Two ways beside each other at different heights as both apps draw them
//! (spec 4.8.6 *Rule: the wall stands beside the lower road*): regression
//! at the layer the rider saw – the upper road's skirt stood as a wall in
//! the lower road's lane (Andorra la Vella, 2026-12-20).

use bevy::math::Vec3;
use ocw_world::graph::RoadClass;
use ocw_world::junction::ledge::fixture::{
    LOWER, LOWER_Y, LOWER_Z, Shape, UPPER, share, world, world_with_an_end,
};
use ocw_world::{RoadNetwork, TileKey, WorldPackage};

use crate::junction_mesh::PackageJunctions;
use crate::package::MeshArrays;
use crate::road_mesh::{Kind, RoadMeshes, decode_b};

const KEY: TileKey = TileKey { x: 0, z: 0 };

fn meshes(pkg: &WorldPackage) -> RoadMeshes {
    let pj = PackageJunctions::new(pkg).unwrap();
    crate::package::tile_road_meshes(pkg, &pkg.tiles[&KEY], &[], None, Some(&pj))
}

/// The triangles of `m` that are no carriageway (walls, kerbs, verges).
fn dress(m: &MeshArrays) -> Vec<[Vec3; 3]> {
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 != Kind::Surface as u8)
        .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
        .collect()
}

fn hits(tris: &[[Vec3; 3]], from: Vec3, dir: Vec3, len: f32) -> bool {
    tris.iter().any(|[a, b, c]| {
        let (e1, e2) = (*b - *a, *c - *a);
        let h = dir.cross(e2);
        let det = e1.dot(h);
        if det.abs() < 1e-7 {
            return false;
        }
        let s = from - *a;
        let u = s.dot(h) / det;
        let q = s.cross(e1);
        let v = dir.dot(q) / det;
        let t = e2.dot(q) / det;
        u >= 0.0 && v >= 0.0 && u + v <= 1.0 && (0.0..=len).contains(&t)
    })
}

/// Twin carriageways, a path under a road, a road under a path, a small
/// step, and a pair where the upper road gives room too.
fn shapes() -> Vec<Shape> {
    let twin = Shape::default();
    vec![
        twin,
        Shape { up_m: 2.0, ..twin },
        Shape { up_m: 0.3, ..twin },
        Shape {
            apart_m: 5.0,
            ..twin
        },
        Shape {
            upper: (RoadClass::Primary, 8.0),
            lower: (RoadClass::Cycleway, 3.0),
            apart_m: 5.0,
            up_m: 1.2,
            twin: false,
        },
        Shape {
            upper: (RoadClass::Path, 2.0),
            lower: (RoadClass::Secondary, 7.0),
            apart_m: 4.0,
            up_m: 1.8,
            twin: false,
        },
    ]
}

#[test]
fn no_wall_stands_in_the_lane_of_either_road() {
    for s in shapes() {
        let pkg = world(&s);
        let w = dress(&meshes(&pkg).roads);
        let net = RoadNetwork::new(pkg.graph.clone().unwrap());
        let mut x = 384.0;
        while x < 616.0 {
            let (low, at) = if x < 500.0 {
                (LOWER[0], x - 300.0)
            } else {
                (LOWER[1], x - 500.0)
            };
            for (e, at, y, z) in [
                (low, at, LOWER_Y, LOWER_Z),
                (UPPER, x - 300.0, LOWER_Y + s.up_m, LOWER_Z - s.apart_m),
            ] {
                let r = net.edge_span(e, at);
                // The rideable width and the rider's elbows.
                for k in 0..=8 {
                    let l = -(r.left - 0.1) + (r.left + r.right - 0.2) * f64::from(k) / 8.0;
                    for up in [0.1, 0.4, 0.9, 1.5] {
                        let from = Vec3::new(x as f32, (y + up) as f32, (z + l) as f32);
                        assert!(
                            !hits(&w, from, Vec3::X, 4.0),
                            "{s:?}: a wall in the lane of edge {e} at {x}, {l} m, {up} m up"
                        );
                    }
                }
            }
            x += 4.0;
        }
    }
}

/// Andorra, 42.4698 N 1.4920 E (2026-12-28): the lower carriageway is an open
/// stretch of a tunnel. Its edge did not give way, and the upper one's wall
/// stood in its lane.
#[test]
fn an_open_stretch_of_a_tunnel_gives_way_to_the_wall_beside_it() {
    use ocw_world::tunnels::{Section, SectionKind, TunnelSections};
    let mut pkg = world(&Shape::default());
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let mut t = TunnelSections::default();
    let sec = |from, to, kind| Section { from, to, kind };
    for (e, l) in [
        (LOWER[0], vec![sec(0.0, 200.0, SectionKind::Open)]),
        (
            LOWER[1],
            vec![
                sec(0.0, 100.0, SectionKind::Open),
                sec(100.0, 200.0, SectionKind::Bored),
            ],
        ),
    ] {
        g.edges[e].tunnel = true;
        t.edges.insert(g.edges[e].id.0, l);
    }
    pkg.graph = Some(std::sync::Arc::new(g));
    pkg.look.tunnels = Some(t);
    let w = dress(&meshes(&pkg).roads);
    let net = RoadNetwork::new(pkg.graph.clone().unwrap()).with_package_junctions(&pkg);
    let pj = crate::junction_mesh::PackageJunctions::new(&pkg).unwrap();
    let mut x = 384.0;
    while x < 590.0 {
        let (e, at) = if x < 500.0 {
            (LOWER[0], x - 300.0)
        } else {
            (LOWER[1], x - 500.0)
        };
        let r = net.edge_span(e, at);
        // (The strips are drawn by the same edge.)
        let [left, right] = pj.set.edge_span(pkg.graph.as_deref().unwrap(), e, at);
        assert!(
            (left - r.left).abs() < 1e-6 && (right - r.right).abs() < 1e-6,
            "{x}: {left} {right}, {r:?}"
        );
        // (Whole again up to the portal.)
        assert!(x > 580.0 || r.left + r.right < 6.7, "{x}: {r:?}");
        for k in 0..=8 {
            let l = -(r.left - 0.1) + (r.left + r.right - 0.2) * f64::from(k) / 8.0;
            let from = Vec3::new(x as f32, LOWER_Y as f32 + 0.4, (LOWER_Z + l) as f32);
            assert!(!hits(&w, from, Vec3::X, 4.0), "a wall at {x}, {l} m");
        }
        x += 4.0;
    }
    // In its tube the lane is whole: there the upper road gives way alone
    // (Tenerife 24331330: the verge of the open stretch beside the tube).
    let r = net.edge_span(LOWER[1], 130.0);
    assert_eq!((r.left, r.right), (3.5, 3.5));
    let r = net.edge_span(UPPER, 315.0);
    assert!((r.left + r.right - 5.7).abs() < 0.1, "{r:?}");
}

#[test]
fn the_wall_stands_between_them_without_a_gap() {
    for s in shapes() {
        let pkg = world(&s);
        let m = meshes(&pkg).roads;
        let w = dress(&m);
        // Everywhere the upper road lies a hand's breadth higher, its ends
        // running out included.
        let mut x = 341.3;
        while x < 659.0 {
            let up = s.up_m * share(x);
            if up > 0.2 {
                for t in [0.05, 0.5, 0.95] {
                    let y = LOWER_Y + 0.05 + (up - 0.1) * t;
                    let from = Vec3::new(x as f32, y as f32, LOWER_Z as f32);
                    assert!(
                        hits(&w, from, Vec3::NEG_Z, s.apart_m as f32),
                        "{s:?}: a gap under the upper road at {x}, {y:.2}"
                    );
                }
                // Seen from above there is no hole either.
                for k in 0..=20 {
                    let z = LOWER_Z - s.apart_m * f64::from(k) / 20.0;
                    let top = Vec3::new(x as f32, (LOWER_Y + 5.0) as f32, z as f32);
                    let all: Vec<[Vec3; 3]> = m
                        .indices
                        .as_chunks::<3>()
                        .0
                        .iter()
                        .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
                        .filter(|t| t.iter().any(|p| (p.x - top.x).abs() < 25.0))
                        .collect();
                    assert!(
                        hits(&all, top, Vec3::NEG_Y, 5.4),
                        "{s:?}: a hole at {x}, {z}"
                    );
                }
            }
            x += 7.7;
        }
    }
}

#[test]
fn the_build_check_finds_nothing_on_the_lower_road() {
    for s in shapes() {
        let pkg = world(&s);
        for f in [
            super::measure_walls(&pkg, None),
            super::measure_concrete(&pkg, None),
        ] {
            assert!(f.findings.is_empty(), "{s:?}: {:?}", f.findings);
        }
    }
}

/// Where the lower road ends beside the upper one, the bank going on past
/// its end does not cut across its corner (Black Forest box, OSM way
/// 385000310 beside 675611714, December 2026).
#[test]
fn the_bank_does_not_cut_the_corner_where_the_lower_road_ends() {
    let s = Shape {
        upper: (RoadClass::Path, 1.8),
        lower: (RoadClass::Tertiary, 6.0),
        apart_m: 5.0,
        up_m: 1.6,
        twin: false,
    };
    for apart_m in [4.6, 4.9, 5.0, 5.3] {
        let s = Shape { apart_m, ..s };
        let f = super::measure_walls(&world_with_an_end(&s), None);
        assert!(f.findings.is_empty(), "{s:?}: {:?}", f.findings);
    }
}

/// The lower road's left edge (z) in `m` at `x`, where the upper road lies
/// a metre above it.
fn left_edge(m: &MeshArrays, x: f32) -> f32 {
    let mut edge = f32::MAX;
    for t in m.indices.as_chunks::<3>().0 {
        if decode_b(m.uvs_b[t[0] as usize][0]).1 != Kind::Surface as u8 {
            continue;
        }
        let v = t.map(|i| Vec3::from(m.positions[i as usize]));
        if v.iter().any(|p| f64::from(p.y) > LOWER_Y + 0.5) {
            continue;
        }
        let cut: Vec<f32> = (0..3)
            .map(|k| (v[k], v[(k + 1) % 3]))
            .filter(|(a, b)| (a.x <= x) != (b.x <= x))
            .map(|(a, b)| a.z + (b.z - a.z) * (x - a.x) / (b.x - a.x))
            .collect();
        edge = cut.into_iter().fold(edge, f32::min);
    }
    edge
}

/// The road as drawn from afar is as narrow as near: nothing pops. (Its
/// triangles are up to 150 m long, so it is measured across the road.)
#[test]
fn the_far_road_is_as_narrow_as_the_near_one() {
    let pkg = world(&Shape::default());
    let m = meshes(&pkg);
    let net = RoadNetwork::new(pkg.graph.clone().unwrap());
    let want = (LOWER_Z - net.edge_span(LOWER[0], 150.0).left) as f32;
    // The lower road's stretch under the wall's full height, off its node.
    for x in [387.3, 420.1, 455.7, 490.3, 510.9, 550.2, 580.6, 612.4] {
        let (near, far) = (left_edge(&m.roads, x), left_edge(&m.far, x));
        assert!(
            (near - want).abs() < 0.05,
            "near at {x}: {near}, not {want}"
        );
        assert!(
            (far - near).abs() <= crate::road_far::FAR_EDGE_M + 0.01,
            "far at {x}: {far}, near {near}"
        );
    }
}
