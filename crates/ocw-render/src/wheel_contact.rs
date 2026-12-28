//! Wheel/road contact, measured (bug 2026-11-13: "the wheels of the bike
//! always seem to be like 1 cm inside the road").
//!
//! Every shipped bike model is placed on a known road exactly as the riders
//! plugin places it (avatar transform, sway node, spinning wheels or the far
//! LOD); the tyre's lowest vertex is compared with the road surface **as
//! drawn** (the route ribbon or the package road strips, triangle by
//! triangle) straight under it. Positive gap = the tyre floats, negative =
//! it sinks into the road.

use bevy::math::Affine3A;
use bevy::mesh::{Indices, VertexAttributeValues};
use bevy::prelude::*;
use ocw_assets::model::Model;
use ocw_assets::pose::bike_nodes;
use ocw_core::ProfileId;
use ocw_world::graph::RoadClass;
use ocw_world::{RoadStrip, Route, Track};

use crate::riders::{avatar_transform, sway_transform};

/// Allowed |gap| between the tyre and the road (m).
const TOLERANCE_M: f32 = 0.002;

/// A drawn road surface: its upward triangles, bucketed on a square grid
/// (1 m for test-sized meshes, 4 m for a whole package's strips).
struct Surface {
    tris: Vec<[Vec3; 3]>,
    buckets: std::collections::HashMap<(i32, i32), Vec<u32>>,
    bucket_m: f32,
}

/// Up to this many triangles the grid is fine (1 m): a junction's mesh
/// has thousands of small triangles, and a 4 m bucket made every lookup
/// test ~100 of them (the junction test spent its 6 minutes there).
const FINE_BUCKETS_UP_TO: usize = 200_000;

impl Surface {
    fn new(positions: &[[f32; 3]], indices: &[u32]) -> Self {
        let bucket_m = if indices.len() / 3 <= FINE_BUCKETS_UP_TO {
            1.0
        } else {
            4.0
        };
        let mut tris = Vec::new();
        let mut buckets: std::collections::HashMap<(i32, i32), Vec<u32>> = Default::default();
        for t in indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| Vec3::from(positions[i as usize]));
            // Only (roughly) horizontal faces: not the strips' edge faces.
            let area = (b - a).cross(c - a);
            if area.y.abs() < 1e-4 {
                continue;
            }
            let i = tris.len() as u32;
            let (lo, hi) = (a.min(b).min(c), a.max(b).max(c));
            let k = |v: f32| (v / bucket_m).floor() as i32;
            for bx in k(lo.x)..=k(hi.x) {
                for bz in k(lo.z)..=k(hi.z) {
                    buckets.entry((bx, bz)).or_default().push(i);
                }
            }
            tris.push([a, b, c]);
        }
        Self {
            tris,
            buckets,
            bucket_m,
        }
    }

    fn of_mesh(mesh: &Mesh) -> Self {
        let Some(VertexAttributeValues::Float32x3(p)) = mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("positions")
        };
        let idx: Vec<u32> = match mesh.indices() {
            Some(Indices::U32(i)) => i.clone(),
            Some(Indices::U16(i)) => i.iter().map(|&i| u32::from(i)).collect(),
            None => panic!("indices"),
        };
        Self::new(p, &idx)
    }

    fn of_strips(strips: &[RoadStrip]) -> Self {
        let m = crate::package::road_arrays(strips);
        Self::new(&m.positions, &m.indices)
    }

    fn key(&self, v: f32) -> i32 {
        (v / self.bucket_m).floor() as i32
    }

    /// The highest drawn surface straight under/over (x, z).
    fn height(&self, x: f32, z: f32) -> Option<f32> {
        self.heights(x, z).into_iter().reduce(f32::max)
    }

    /// The drawn surface straight under/over (x, z) nearest to `y`: where
    /// strips overlap (a junction, a road crossing above or below), the
    /// one the tyre is on.
    fn height_near(&self, x: f32, z: f32, y: f32) -> Option<f32> {
        let mut best: Option<f32> = None;
        self.each_height(x, z, |h| {
            // The first of equally near ones, like `min_by`.
            if best.is_none_or(|b| (h - y).abs() < (b - y).abs()) {
                best = Some(h);
            }
        });
        best
    }

    /// Every drawn surface straight under/over (x, z).
    fn heights(&self, x: f32, z: f32) -> Vec<f32> {
        let mut all = Vec::new();
        self.each_height(x, z, |h| all.push(h));
        all
    }

    /// Calls `f` with every drawn surface's height straight under/over
    /// (x, z), without allocating (the wheel walk asks millions of times).
    fn each_height(&self, x: f32, z: f32, mut f: impl FnMut(f32)) {
        let key = (self.key(x), self.key(z));
        for &i in self.buckets.get(&key).map_or(&[][..], Vec::as_slice) {
            let [a, b, c] = self.tris[i as usize];
            let (v0, v1, p) = (
                Vec2::new(b.x - a.x, b.z - a.z),
                Vec2::new(c.x - a.x, c.z - a.z),
                Vec2::new(x - a.x, z - a.z),
            );
            let d = v0.perp_dot(v1);
            let (s, t) = (p.perp_dot(v1) / d, v0.perp_dot(p) / d);
            if s >= -1e-5 && t >= -1e-5 && s + t <= 1.0 + 1e-5 {
                f(a.y + s * (b.y - a.y) + t * (c.y - a.y));
            }
        }
    }

    /// An upper bound of every drawn surface's height inside the box
    /// `lo`..`hi` (x, z): per triangle overlapping it the lower of its
    /// highest corner and its plane's highest point over the box's
    /// corners (a plane's maximum over a box is at a corner). `None`
    /// without any triangle there.
    fn max_height_in(&self, lo: Vec2, hi: Vec2) -> Option<f32> {
        let mut top: Option<f32> = None;
        for bx in self.key(lo.x)..=self.key(hi.x) {
            for bz in self.key(lo.y)..=self.key(hi.y) {
                for &i in self.buckets.get(&(bx, bz)).map_or(&[][..], Vec::as_slice) {
                    let [a, b, c] = self.tris[i as usize];
                    let (tlo, thi) = (a.min(b).min(c), a.max(b).max(c));
                    if thi.x < lo.x || tlo.x > hi.x || thi.z < lo.y || tlo.z > hi.y {
                        continue;
                    }
                    let (v0, v1) = (
                        Vec2::new(b.x - a.x, b.z - a.z),
                        Vec2::new(c.x - a.x, c.z - a.z),
                    );
                    let d = v0.perp_dot(v1);
                    let plane = |x: f32, z: f32| {
                        let p = Vec2::new(x - a.x, z - a.z);
                        let (s, t) = (p.perp_dot(v1) / d, v0.perp_dot(p) / d);
                        a.y + s * (b.y - a.y) + t * (c.y - a.y)
                    };
                    let over_box = plane(lo.x, lo.y)
                        .max(plane(lo.x, hi.y))
                        .max(plane(hi.x, lo.y))
                        .max(plane(hi.x, hi.y));
                    let h = over_box.min(thi.y);
                    top = Some(top.map_or(h, |t| t.max(h)));
                }
            }
        }
        top
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lod {
    /// The near model: both wheel nodes, turned by the wheel angle.
    Near,
    /// The far model (`lod1`): one node, wheels not turning.
    Far,
}

/// Bike-root-space transform of node `i`, the wheel nodes turned by `spin`
/// (as `riders::animate` sets them).
fn node_world(m: &Model, i: usize, spin: f32) -> Affine3A {
    let n = &m.nodes[i];
    let wheel = n.name == bike_nodes::WHEEL_FRONT || n.name == bike_nodes::WHEEL_REAR;
    let rotation = if wheel {
        Quat::from_rotation_x(-spin)
    } else {
        n.rotation
    };
    let local = Affine3A::from_scale_rotation_translation(n.scale, rotation, n.translation);
    match n.parent {
        Some(p) => node_world(m, p, spin) * local,
        None => local,
    }
}

/// The tyre (wheel) vertices of a bike model in its root's frame.
fn wheel_points(m: &Model, lod: Lod, spin: f32) -> Vec<Vec3> {
    let roots: Vec<usize> = match lod {
        Lod::Near => [bike_nodes::WHEEL_FRONT, bike_nodes::WHEEL_REAR]
            .iter()
            .map(|n| m.node(n).expect("wheel node"))
            .collect(),
        Lod::Far => vec![m.node(bike_nodes::LOD1).expect("lod1")],
    };
    let mut out = Vec::new();
    for (i, node) in m.nodes.iter().enumerate() {
        if !roots.iter().any(|&r| m.is_below(i, r)) {
            continue;
        }
        let w = node_world(m, i, spin);
        for prim in &node.primitives {
            out.extend(
                prim.positions
                    .iter()
                    .map(|p| w.transform_point3(Vec3::from(*p))),
            );
        }
    }
    out
}

/// Where a rider is and how the bike moves (lean, rock, wheel angle).
#[derive(Debug, Clone, Copy)]
struct Case {
    state: ocw_sim::RiderState,
    /// The sway node's roll (standing riders rock the bike), rad.
    rock: f32,
}

/// The worst gap (m) between `bike`'s tyres and `road` over a full wheel
/// turn: the minimum over all tyre vertices of height above the surface.
///
/// Exact, but not every vertex is looked up (the junction test asked 625
/// million times before): per wheel an upper bound of the surface under
/// it is taken ([`Surface::max_height_in`] over the box of its vertices),
/// and a vertex higher above that bound than the worst gap found so far
/// cannot be the worst – its gap to any surface under it is at least as
/// large. The lowest vertices are measured first.
fn gap(track: &dyn Track, road: &Surface, bike: ProfileId, lod: Lod, case: Case) -> f32 {
    let m = ocw_assets::shipped::bike_model(bike);
    let rig = ocw_assets::shipped::bike_rig(bike);
    let root = avatar_transform(track, &case.state, None, &rig);
    let sway = sway_transform(case.rock, &rig);
    let to_world = root.to_matrix() * sway.to_matrix();
    let spins: Vec<f32> = match lod {
        Lod::Near => (0..48)
            .map(|k| k as f32 / 48.0 * std::f32::consts::TAU)
            .collect(),
        Lod::Far => vec![0.0],
    };
    // Front and rear wheel apart: between the hubs along the bike (z).
    let hub_z = |n: &str| {
        node_world(m, m.node(n).expect("wheel node"), 0.0)
            .translation
            .z
    };
    let mid_z = 0.5 * (hub_z(bike_nodes::WHEEL_FRONT) + hub_z(bike_nodes::WHEEL_REAR));
    let mut wheels: [Vec<Vec3>; 2] = Default::default();
    for spin in spins {
        for p in wheel_points(m, lod, spin) {
            wheels[usize::from(p.z > mid_z)].push(to_world.transform_point3(p));
        }
    }
    let mut worst = f32::INFINITY;
    let measure = |w: &Vec3, worst: &mut f32| {
        if let Some(h) = road.height_near(w.x, w.z, w.y) {
            *worst = worst.min(w.y - h);
        }
    };
    // The lowest 2 cm of each wheel first: a close first worst.
    for pts in &wheels {
        let low = pts.iter().map(|w| w.y).fold(f32::INFINITY, f32::min);
        for w in pts.iter().filter(|w| w.y < low + 0.02) {
            measure(w, &mut worst);
        }
    }
    for pts in &wheels {
        if pts.is_empty() {
            continue;
        }
        let (lo, hi) = pts.iter().fold(
            (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY)),
            |(lo, hi), w| (lo.min(w.xz()), hi.max(w.xz())),
        );
        // No surface under the wheel at all: none of its vertices counts.
        let Some(top) = road.max_height_in(lo, hi) else {
            continue;
        };
        // A tenth of a millimetre for the rounding of the two evaluations.
        let top = top + 1e-4;
        for w in pts {
            if w.y - top < worst {
                measure(w, &mut worst);
            }
        }
    }
    assert!(worst.is_finite(), "no road under the tyres");
    worst
}

fn straight(grade: f64) -> Route {
    let n = 101;
    let pts = (0..n)
        .map(|i| {
            let x = i as f64 * 5.0;
            [x, x * grade, 0.0]
        })
        .collect();
    Route::from_points("t", "T", pts, false, 6.0).unwrap()
}

/// Road strips like the world builder writes them: the road's profile
/// points (here the route's).
fn strips_of(route: &Route, width: f32) -> Vec<RoadStrip> {
    vec![RoadStrip {
        class: RoadClass::Secondary,
        width_m: width,
        points: route
            .points()
            .iter()
            .map(|p| [p[0] as f32, p[1] as f32, p[2] as f32])
            .collect(),
        surface: ocw_world::RoadSurface::Asphalt,
        dress: ocw_world::RoadDress::of_class(RoadClass::Secondary, width),
        lit: ocw_world::RoadLit::Unknown,
        condition: Default::default(),
    }]
}

fn ribbon_of(route: &Route) -> Surface {
    let view = crate::RideView::new(route.clone());
    Surface::of_mesh(&crate::world::ribbon_mesh(
        &view,
        route.road_width_m() as f32,
    ))
}

/// The cases at `distance`: beside the centre means 1.6 m to the right,
/// or less on a narrow road (still on its surface).
fn cases(track: &dyn Track, distance: f64) -> Vec<(&'static str, Case)> {
    let beside = (track.road_width_at(distance) / 2.0 - 0.6).clamp(0.0, 1.6);
    let base = ocw_sim::RiderState {
        distance,
        speed: 10.0,
        ..Default::default()
    };
    let lean = |k: f64, speed: f64| ocw_sim::RiderState {
        turn_curvature: k,
        speed,
        ..base
    };
    vec![
        (
            "straight",
            Case {
                state: base,
                rock: 0.0,
            },
        ),
        (
            "beside centre",
            Case {
                state: ocw_sim::RiderState {
                    lateral_offset: beside,
                    ..base
                },
                rock: 0.0,
            },
        ),
        (
            "lean 20°",
            Case {
                state: lean(0.0364, 10.0),
                rock: 0.0,
            },
        ),
        (
            "lean max left",
            Case {
                state: lean(-0.2, 15.0),
                rock: 0.0,
            },
        ),
        (
            "rocking",
            Case {
                state: base,
                rock: 0.16,
            },
        ),
        (
            "lean max + rock",
            Case {
                state: lean(0.2, 15.0),
                rock: -0.16,
            },
        ),
    ]
}

/// Measures every bike, LOD and case on `road` at the distances `at`;
/// prints the range of the gap (mm) per case, bike and LOD and returns
/// the worst |gap|.
fn measure(label: &str, track: &dyn Track, road: &Surface, at: &[f64]) -> f32 {
    let mut worst = 0.0f32;
    for (ci, (name, _)) in cases(track, 0.0).into_iter().enumerate() {
        let mut row = format!("{label:>14} {name:>16}:");
        for bike in ProfileId::ALL {
            for lod in [Lod::Near, Lod::Far] {
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                for &d in at {
                    let case = cases(track, d)[ci].1;
                    let g = gap(track, road, bike, lod, case);
                    lo = lo.min(g);
                    hi = hi.max(g);
                }
                worst = worst.max(lo.abs()).max(hi.abs());
                let tag = if lod == Lod::Near { "" } else { "/far" };
                row += &format!(
                    " {}{tag} {:+.1}..{:+.1}",
                    bike.id(),
                    lo * 1000.0,
                    hi * 1000.0
                );
            }
        }
        println!("{row}");
    }
    println!("{label}: worst |gap| {:.1} mm", worst * 1000.0);
    worst
}

#[test]
fn tyres_touch_the_route_ribbon() {
    for grade in [0.0, 0.12, -0.2] {
        let route = straight(grade);
        let worst = measure(
            &format!("ribbon {grade}"),
            &route,
            &ribbon_of(&route),
            &[100.0, 252.5],
        );
        assert!(worst <= TOLERANCE_M, "grade {grade}: {worst}");
    }
}

#[test]
fn tyres_touch_package_road_strips() {
    for grade in [0.0, 0.12, -0.2] {
        let route = straight(grade);
        let road = Surface::of_strips(&strips_of(&route, 6.0));
        let worst = measure(&format!("strips {grade}"), &route, &road, &[100.0, 252.5]);
        assert!(worst <= TOLERANCE_M, "grade {grade}: {worst}");
    }
}

/// A crest and a dip (grade changes of 8–9 % per point), where the bike's
/// two wheels stand on different road segments. The points are 3.7 m
/// apart: not on the ribbon's 2 m steps. One test per drawn road (the
/// route ribbon, the package strips) and spot (the dip at 143 – 163 m,
/// 0 → 8 → 15 %; the crest at 291 – 311 m, 15 → 6 → −2 %), so they run in
/// parallel.
fn crest_route() -> Route {
    let mut pts = Vec::new();
    let mut y = 0.0;
    for i in 0..120 {
        let x = i as f64 * 3.7;
        let g = match i {
            0..40 => 0.0,
            40..42 => 0.08,
            42..80 => 0.15,
            80..82 => 0.06,
            _ => -0.02,
        };
        pts.push([x, y, 0.0]);
        y += g * 3.7;
    }
    Route::from_points("t", "T", pts, false, 6.0).unwrap()
}

/// The crest/dip test on the ribbon (`strips == false`) or the package
/// strips, every 0.5 m over 20 m from `from`.
fn crest_or_dip(label: &str, strips: bool, from: f64) {
    let route = crest_route();
    let road = if strips {
        Surface::of_strips(&strips_of(&route, 6.0))
    } else {
        ribbon_of(&route)
    };
    let at: Vec<f64> = (0..40).map(|k| from + k as f64 * 0.5).collect();
    let worst = measure(label, &route, &road, &at);
    assert!(worst <= TOLERANCE_M, "{label}: {worst}");
}

#[test]
fn tyres_touch_the_road_over_crests_and_dips_ribbon_dip() {
    crest_or_dip("dip ribbon", false, 143.0);
}

#[test]
fn tyres_touch_the_road_over_crests_and_dips_ribbon_crest() {
    crest_or_dip("crest ribbon", false, 291.0);
}

#[test]
fn tyres_touch_the_road_over_crests_and_dips_strips_dip() {
    crest_or_dip("dip strips", true, 143.0);
}

#[test]
fn tyres_touch_the_road_over_crests_and_dips_strips_crest() {
    crest_or_dip("crest strips", true, 291.0);
}

/// The real road of the Vaduz–Malbun climb in the Liechtenstein package:
/// at 11 spots along the route (km 0.5 … 13, flat Vaduz to the 15 % ramps)
/// a rider rides the package's road network (a free-ride path, as the
/// app builds it: its heights are the road graph's, like the road strips')
/// and is measured against the package's road strips 20 … 240 m on
/// (`OCW_CONTACT_WORLD=…/liechtenstein.ocwpkg`; skipped without).
#[test]
fn tyres_touch_the_road_on_vaduz_malbun() {
    let Some(pkg_path) = std::env::var_os("OCW_CONTACT_WORLD") else {
        eprintln!("OCW_CONTACT_WORLD not set: skipped");
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(pkg_path).unwrap()).unwrap();
    let net = std::sync::Arc::new(ocw_world::RoadNetwork::new(
        pkg.graph.clone().expect("road graph"),
    ));
    let strips: Vec<RoadStrip> = pkg
        .tiles
        .values()
        .flat_map(|t| t.roads.iter().cloned())
        .collect();
    let road = Surface::of_strips(&strips);
    // Points of the route (x, z) at these km marks.
    let spots = [
        (0.5, [-2418.0, 1841.0]),
        (1.0, [-2286.0, 1681.0]),
        (2.0, [-2093.0, 2356.0]),
        (3.0, [-1767.0, 3272.0]),
        (3.8, [-1457.0, 3955.0]),
        (4.5, [-1097.0, 4372.0]),
        (6.0, [-342.0, 5072.0]),
        (7.5, [-285.0, 4098.0]),
        (10.0, [1503.0, 5259.0]),
        (11.5, [2953.0, 5406.0]),
        (13.0, [4059.0, 6244.0]),
    ];
    // The road bike riding straight, per mark: the model and placement are
    // exact on synthetic roads (the tests above); here the gap is how far
    // the path's profile (road graph) and the strips' (resampled every
    // 5 m) differ.
    let mut gaps: Vec<(f64, f64, f32)> = Vec::new();
    for (km, p) in spots {
        let (edge, offset) = net.nearest(p).expect("a road");
        let mut path = ocw_world::RidePath::start(net.clone(), edge, offset, true, 0.0, 0);
        path.extend(0.0, &mut |_| 0);
        // Where a road strip is under the rider (not in a tunnel).
        let at: Vec<f64> = (0..12)
            .map(|k| 20.0 + f64::from(k) * 20.3)
            .filter(|&d| d < path.end_m() - 5.0)
            .filter(|&d| {
                let q = path.sample(d).position;
                road.height(q[0] as f32, q[2] as f32).is_some()
            })
            .collect();
        if at.is_empty() {
            continue;
        }
        for &d in &at {
            let straight = cases(&path, d)[0].1;
            gaps.push((
                km,
                d,
                gap(&path, &road, ProfileId::Road, Lod::Near, straight),
            ));
        }
        let grades: Vec<String> = at
            .iter()
            .map(|&d| format!("{:+.0}", path.sample(d).grade * 100.0))
            .collect();
        println!("km {km}: grades (%) {grades:?}");
        measure(&format!("km {km}"), &path, &road, &at);
    }
    assert!(gaps.len() >= 60, "{} marks on the road", gaps.len());
    for (km, d, g) in gaps.iter().filter(|g| g.2.abs() > TOLERANCE_M) {
        println!(
            "outlier: {d:.0} m on from km {km}: gap {:+.1} mm",
            g * 1000.0
        );
    }
    // No systematic sinking (the bug: −20 mm everywhere) or floating.
    let mut sorted: Vec<f32> = gaps.iter().map(|g| g.2).collect();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let within = sorted.iter().filter(|g| g.abs() <= 0.004).count();
    println!(
        "vaduz-malbun: {} marks, median gap {:+.1} mm, {within} within 4 mm",
        sorted.len(),
        median * 1000.0
    );
    assert!(median.abs() <= TOLERANCE_M, "median {median}");
    assert!(
        within * 4 >= sorted.len() * 3,
        "{within} of {}",
        sorted.len()
    );
}

/// The Vaduz–Malbun route file ridden in the Liechtenstein package, as the
/// desktop rides it (`--world … --route-file …`: its heights fitted onto
/// the package's road strips, `route_fit`), against those strips every
/// 250 m (`OCW_CONTACT_WORLD`, the route file beside the package; skipped
/// without).
#[test]
fn tyres_touch_the_road_on_the_fitted_route_file() {
    let Some(pkg_path) = std::env::var_os("OCW_CONTACT_WORLD") else {
        eprintln!("OCW_CONTACT_WORLD not set: skipped");
        return;
    };
    let pkg_path = std::path::PathBuf::from(pkg_path);
    let Ok(text) = std::fs::read_to_string(pkg_path.with_file_name("vaduz-malbun.route")) else {
        eprintln!("no vaduz-malbun.route beside the package: skipped");
        return;
    };
    let pkg = ocw_world::WorldPackage::from_bytes(&std::fs::read(&pkg_path).unwrap()).unwrap();
    let mut file = ocw_world::RouteFile::parse(&text).unwrap();
    let fit = ocw_world::route_fit::fit_heights(&mut file.points, |x, z, d| {
        pkg.road_heights_along(x, z, d)
    });
    println!("route file vs package roads before the fit: {fit:?}");
    let route = file.to_route().unwrap();
    let strips: Vec<RoadStrip> = pkg
        .tiles
        .values()
        .flat_map(|t| t.roads.iter().cloned())
        .collect();
    let road = Surface::of_strips(&strips);
    let mut gaps = Vec::new();
    let mut d = 100.0;
    while d < route.length() - 10.0 {
        let p = route.sample(d).position;
        let lift = crate::ROAD_SURFACE_LIFT_M;
        let on_road = road
            .heights(p[0] as f32, p[2] as f32)
            .iter()
            .any(|h| (h - lift - p[1] as f32).abs() < 0.5);
        if on_road {
            let straight = cases(&route, d)[0].1;
            gaps.push((d, gap(&route, &road, ProfileId::Road, Lod::Near, straight)));
        }
        d += 250.0;
    }
    assert!(gaps.len() >= 30, "{} marks on the road", gaps.len());
    for (d, g) in gaps.iter().filter(|g| g.1.abs() > TOLERANCE_M) {
        // The strips around the rider (±0.6 m along the route), relative to
        // the route's profile + lift: more than one = overlapping strips.
        let around: Vec<String> = [-0.6, 0.0, 0.6]
            .iter()
            .map(|a| {
                let p = route.sample(d + a).position;
                let hs: Vec<String> = road
                    .heights(p[0] as f32, p[2] as f32)
                    .iter()
                    .map(|h| {
                        format!(
                            "{:+.0}",
                            (h - crate::ROAD_SURFACE_LIFT_M - p[1] as f32) * 1000.0
                        )
                    })
                    .collect();
                hs.join("/")
            })
            .collect();
        println!(
            "outlier: km {:.2}: gap {:+.1} mm; strips vs profile (mm) at -0.6/0/+0.6 m: {around:?}",
            d / 1000.0,
            g * 1000.0
        );
    }
    let mut sorted: Vec<f32> = gaps.iter().map(|g| g.1).collect();
    sorted.sort_by(f32::total_cmp);
    let median = sorted[sorted.len() / 2];
    let within = sorted.iter().filter(|g| g.abs() <= 0.004).count();
    println!(
        "fitted route file: {} marks, median gap {:+.1} mm, {within} within 4 mm, range {:+.1} … {:+.1} mm",
        sorted.len(),
        median * 1000.0,
        sorted[0] * 1000.0,
        sorted[sorted.len() - 1] * 1000.0
    );
    assert!(median.abs() <= TOLERANCE_M, "median {median}");
    assert!(
        within * 4 >= sorted.len() * 3,
        "{within} of {}",
        sorted.len()
    );
}

/// How a junction's tyre gaps are held.
#[derive(Debug, Clone, Copy, PartialEq)]
enum JunctionBounds {
    /// Centre line within 2 mm, beside it within 15 mm.
    Both,
    /// Centre line within 2 mm, beside it printed only.
    Centre,
    /// Both printed only (the path on the drawn surface still asserted).
    Printed,
    /// The arms part in height on each other's ground (drawn as a step
    /// there): the path leads from one to the other (R3), never jumping and
    /// never farther from what is drawn than half of 0.45 m; the tyres are
    /// not measured.
    Parting,
}

/// Riders through junction surfaces (spec §4.8.8 J1c): on the synthetic
/// T junction (main road 8 %, side road 20 %), an equal crossing and a
/// hairpin split, ridden straight on, left and right, the path's own
/// heights are the drawn ones and the tyres of a rider on the centre line
/// stay within 2 mm of the drawn surface (patch, trimmed and blended
/// strips). Beside the centre (1.6 m) through the rounded corner of a turn
/// the wheels are placed by path distance on a curve: within 12 mm at the
/// T (its side road as the world builder shapes it, J3: the crease at the
/// main road's edge) and the crossing; at
/// the hairpin (a corner of ~3 m radius) and at a T whose side road climbs
/// from the vertex printed only. The road surface plan's surfaces (spec
/// 4.8.10 W2: a T junction at 10°) are held to the same bounds; a fork of
/// 3° (W2b's following surface), one of 1° (no surface: its arms lie on
/// each other, their heights W3's: held to have no jump) and the turn back at a T of 170° (the
/// U-turn loop) are printed only (the path on the drawn surface asserted).
///
/// One test per junction (`tyres_touch_the_junction_surfaces_*`), so they
/// run in parallel; each holds its own junction to the bounds.
fn tyres_touch_the_junction_surface(
    label: &str,
    g: ocw_world::graph::RoadGraph,
    bounds: JunctionBounds,
) {
    let style = ocw_world::road_dress::MarkingStyle::default();
    let ground = |_: f32, _: f32| Some(-100.0f32);
    let ctx = crate::road_mesh::RoadContext {
        colours: None,
        ground: &ground,
        deck: &|_| false,
        style: &style,
        dead_ends: &[],
        clip: None,
        passages: None,
    };
    let (mut centre, mut beside) = (0.0f32, 0.0f32);
    let pj = crate::junction_mesh::PackageJunctions::of_graph(&g, 1000.0);
    let strips: Vec<RoadStrip> = ocw_world::junction::fixtures::strips(&g)
        .into_iter()
        .map(|s| s.1)
        .collect();
    let tile = crate::junction_mesh::shape_tile(
        &g,
        &pj,
        ocw_world::TileKey { x: 0, z: 0 },
        1000.0,
        &strips,
        &style,
    );
    let m = crate::junction_mesh::shaped_meshes(&tile, &ctx);
    let road = Surface::new(&m.roads.positions, &m.roads.indices);
    let net = std::sync::Arc::new(ocw_world::RoadNetwork::new(g.clone()));
    // From 50 m before the vertex on the first edge.
    let forward = net.edge(0).to.0 == 0;
    let len = net.geometry(0).length();
    let start = if forward { len - 50.0 } else { 50.0 };
    for k in 0..3usize {
        let mut path = ocw_world::RidePath::start(net.clone(), 0, start, forward, 0.0, 0);
        // Through the junction (the exit locks 20 m before it).
        for rider in [0.0, 40.0] {
            path.extend(rider, &mut |j| k.min(j.exits.len() - 1));
        }
        let mut worst = [0.0f32; 2];
        let mut d = 35.0;
        while d < 75.0 {
            let p = path.sample(d).position;
            let lift = crate::ROAD_SURFACE_LIFT_M;
            // The path's height is the drawn surface's.
            let drawn = road
                .height_near(p[0] as f32, p[2] as f32, p[1] as f32 + lift)
                .expect("road under the path");
            let dh = (p[1] as f32 + lift - drawn).abs();
            if bounds == JunctionBounds::Parting {
                assert!(dh < 0.23, "{label} exit {k}: {dh} m off at {d}");
                for i in 0..10 {
                    let at = |s: f64| path.sample(s).position[1];
                    let s = d + 0.05 * f64::from(i);
                    let step = (at(s + 0.05) - at(s)).abs();
                    assert!(step < 0.03, "{label} exit {k}: a step of {step} m at {s}");
                }
                d += 0.5;
                continue;
            }
            // 4 mm: the corners between a main road's edge and a side
            // road curve (J3), the path's points lie 0.5 m apart.
            assert!(
                dh < 0.004,
                "{label} exit {k}: path {dh} m off the drawn surface at {d}"
            );
            for (ci, (_, case)) in cases(&path, d).into_iter().take(2).enumerate() {
                let gp = gap(&path, &road, ProfileId::Road, Lod::Near, case);
                worst[ci] = worst[ci].max(gp.abs());
            }
            d += 0.5;
        }
        println!(
            "{label} exit {k}: worst |gap| {:.2} mm on the centre line, {:.2} mm beside it",
            worst[0] * 1000.0,
            worst[1] * 1000.0
        );
        centre = centre.max(worst[0]);
        beside = beside.max(worst[1]);
    }
    if bounds != JunctionBounds::Printed {
        assert!(
            centre <= TOLERANCE_M + 1e-4,
            "{label}: centre line {centre}"
        );
    }
    // 15 mm (5 mm before J3, 12 mm before J5): a side road now leaves the
    // main road's edge at its own grade (§4.8.8 Q6 (d)), a crease under the
    // wheelbase of a rider 1.6 m beside the centre turning in, and its
    // mouth leans with the main road (J5; 13 mm at the T).
    if bounds == JunctionBounds::Both {
        assert!(beside <= 0.015, "{label}: beside the centre {beside}");
    }
}

macro_rules! junction_tests {
    ($($(#[$doc:meta])* $name:ident: $label:literal, $graph:expr, $bounds:ident;)*) => {$(
        $(#[$doc])*
        #[test]
        fn $name() {
            use ocw_world::junction::fixtures;
            tyres_touch_the_junction_surface($label, $graph, JunctionBounds::$bounds);
        }
    )*};
}

junction_tests! {
    tyres_touch_the_junction_surfaces_t:
        "T 8 % / 20 %", fixtures::t_junction_built(RoadClass::Secondary, 0.08, 0.20), Both;
    /// Beside the centre printed only: a side road the world builder has
    /// not shaped (it climbs from the vertex, 0.75 m above the main road
    /// at its edge: the corner takes that up, J3).
    tyres_touch_the_junction_surfaces_t_not_built:
        "T 8 % / 20 %, not built", fixtures::t_junction(RoadClass::Secondary, 0.08, 0.20), Centre;
    tyres_touch_the_junction_surfaces_crossing:
        "crossing", fixtures::crossing([0.06, -0.04, 0.10, 0.0]), Both;
    /// Beside the centre printed only: a corner of ~3 m radius.
    tyres_touch_the_junction_surfaces_hairpin:
        "hairpin", fixtures::split(150.0, 5.0, 5.0, 0.1), Centre;
    /// The road surface plan's surfaces (spec 4.8.10 W2): junctions
    /// J1 – J9 left without one.
    tyres_touch_the_junction_surfaces_plan_t_10:
        "plan: T at 10°", fixtures::t_junction_at(0.04, 0.06, 10.0), Both;
    /// Printed only: a fork of 3° (W2b: one surface following both roads
    /// out to where they part, 3 % and 5 %).
    tyres_touch_the_junction_surfaces_fork_3:
        "plan, W2b: fork 3°", fixtures::fork(3.0), Printed;
    /// Printed only: a fork of 1° whose arms lie on each other at
    /// different grades all the way – no surface, their heights the joint
    /// solve's (W3, I5 / I6).
    tyres_touch_the_junction_surfaces_fork_1:
        "no surface: fork 1°", fixtures::fork(1.0), Parting;
    /// Printed only: the turn back into a side road at 170°, which rides
    /// the path's U-turn loop over the plan's surface (17 mm on the centre
    /// line, like the hairpin's corner beside it).
    tyres_touch_the_junction_surfaces_t_170:
        "plan, turn back: T at 170°", fixtures::t_junction_at(-0.05, 0.05, 170.0), Printed;
}
