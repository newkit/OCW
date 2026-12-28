use super::*;
use crate::road_mesh::{RoadContext, RoadMeshes, road_meshes};
use bevy::math::Vec2;
use ocw_world::graph::RoadClass;
use ocw_world::package::RoadStrip;
use ocw_world::road_dress::MarkingStyle;
use ocw_world::{RoadDress, RoadLit, RoadSurface};

fn strip(points: Vec<[f32; 3]>, surface: RoadSurface) -> RoadStrip {
    RoadStrip {
        class: RoadClass::Secondary,
        width_m: 6.0,
        points,
        surface,
        dress: RoadDress::of_class(RoadClass::Secondary, 6.0),
        lit: RoadLit::Unknown,
        condition: Default::default(),
    }
}

fn meshes(
    strips: &[RoadStrip],
    dead: &[[f32; 2]],
    ground: &dyn Fn(f32, f32) -> Option<f32>,
) -> RoadMeshes {
    let st = MarkingStyle::default();
    let mut m = road_meshes(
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
    );
    m.make_far(&[], &[]);
    m
}

/// A road winding up a slope, a point every 5 m as the packages have them:
/// curves of 40 m and straights, 1 200 m long.
fn winding() -> Vec<[f32; 3]> {
    let (mut p, mut dir) = (Vec2::ZERO, 0.0f32);
    (0..240)
        .map(|i| {
            let q = [p.x, 100.0 + i as f32 * 0.3, p.y];
            let turn = match i / 15 % 4 {
                1 => 0.125,
                3 => -0.125,
                _ => 0.0,
            };
            dir += turn;
            p += Vec2::from_angle(dir) * 5.0;
            q
        })
        .collect()
}

fn kind(m: &MeshArrays, i: u32) -> u8 {
    decode_b(m.uvs_b[i as usize][0]).1
}

fn tris(m: &MeshArrays, k: Kind) -> Vec<[Vec3; 3]> {
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| kind(m, t[0]) == k as u8)
        .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
        .collect()
}

/// The highest surface of `t` over `q`.
fn height(t: &[[Vec3; 3]], q: Vec2) -> Option<f32> {
    t.iter()
        .filter_map(|[a, b, c]| {
            let (ab, ac, aq) = (b.xz() - a.xz(), c.xz() - a.xz(), q - a.xz());
            let d = ab.perp_dot(ac);
            if d.abs() < 1e-9 {
                return None;
            }
            let (u, v) = (aq.perp_dot(ac) / d, ab.perp_dot(aq) / d);
            (u >= -1e-4 && v >= -1e-4 && u + v <= 1.0 + 1e-4)
                .then_some(a.y + u * (b.y - a.y) + v * (c.y - a.y))
        })
        .reduce(f32::max)
}

/// Straight lines keep their ends and a point every step; no dropped point
/// is over the tolerance.
#[test]
fn the_kept_points_stay_within_the_tolerance() {
    let line: Vec<Vec3> = (0..=100).map(|i| Vec3::X * i as f32 * 5.0).collect();
    let far = |a: usize, b: usize| line[a].distance(line[b]) > FAR_STEP_M;
    let at = |v: &[Vec3], a: usize, b: usize, i: usize| {
        off_line(v[i].into(), v[a].into(), v[b].into(), 0.3, 0.1)
    };
    let k = keep_along(101, |a, b, i| at(&line, a, b, i), far);
    assert_eq!((k[0], *k.last().unwrap()), (0, 100));
    assert!(
        k.len() <= 6 && k.windows(2).all(|w| !far(w[0], w[1])),
        "{k:?}"
    );
    let v: Vec<Vec3> = winding().into_iter().map(Vec3::from).collect();
    let off = |a: usize, b: usize, i: usize| at(&v, a, b, i);
    let k = keep_along(v.len(), off, |_, _| false);
    assert!(k.len() * 9 < v.len() * 5, "{} of {}", k.len(), v.len());
    for w in k.windows(2) {
        assert!((w[0] + 1..w[1]).all(|i| off(w[0], w[1], i) <= 1.0));
    }
    assert_eq!(keep_along(1, |_, _, _| 9.0, |_, _| true), [0]);
}

/// The far road is the near one a few centimetres higher: over every point
/// of the near carriageway away from its edge lies the far one, no lower
/// (it does not sink into the ground) and at most twice the lift higher (it
/// does not float); it faces up everywhere; and it takes a small part of
/// the triangles.
#[test]
fn the_far_road_lies_where_the_near_one_does() {
    let pts = winding();
    let g = |x: f32, z: f32| {
        // The ground under the road, falling away across the slope.
        let near = pts
            .iter()
            .min_by(|a, b| {
                let d = |p: &[f32; 3]| (p[0] - x).hypot(p[2] - z);
                d(a).total_cmp(&d(b))
            })
            .unwrap();
        Some(near[1] - 0.05)
    };
    let m = meshes(&[strip(pts.clone(), RoadSurface::Asphalt)], &[], &g);
    let (near, far) = (tris(&m.roads, Kind::Surface), tris(&m.far, Kind::Surface));
    for w in pts.windows(2) {
        let (a, b) = (Vec3::from(w[0]).xz(), Vec3::from(w[1]).xz());
        let across = (b - a).normalize().perp() * 2.4;
        for q in [
            a.midpoint(b),
            a.midpoint(b) + across,
            a.midpoint(b) - across,
        ] {
            let (Some(n), Some(f)) = (height(&near, q), height(&far, q)) else {
                panic!("no road at {q}");
            };
            assert!(
                (-1e-3..=2.0 * FAR_LIFT_M + 1e-3).contains(&(f - n)),
                "{q}: {n} {f}"
            );
        }
    }
    for t in &far {
        assert!(
            (t[1] - t[0]).xz().perp_dot((t[2] - t[0]).xz()) < 0.0,
            "{t:?}"
        );
    }
    assert!(!tris(&m.far, Kind::Shoulder).is_empty(), "the verges stay");
    let (n, f) = (m.roads.indices.len(), m.far.indices.len());
    assert!(f * 5 < n, "far {} of {} triangles", f / 3, n / 3);
}

/// No gap where two strips meet, at a tile's border or between a tile drawn
/// near and one drawn far: the end rows are the near ones, lifted alike.
#[test]
fn the_far_strips_end_on_the_near_rows() {
    let pts = winding();
    let (a, b) = (pts[..=101].to_vec(), pts[101..].to_vec());
    let g = |_: f32, _: f32| Some(90.0);
    let of = |p: &[[f32; 3]]| meshes(&[strip(p.to_vec(), RoadSurface::Asphalt)], &[], &g);
    let (ma, mb) = (of(&a), of(&b));
    let at = |m: &MeshArrays, end: [f32; 3], lift: f32| {
        let mut row: Vec<[i32; 3]> = (0..m.positions.len() as u32)
            .filter(|&i| kind(m, i) == Kind::Surface as u8)
            .map(|i| Vec3::from(m.positions[i as usize]) - Vec3::Y * lift)
            .filter(|p| p.xz().distance(Vec3::from(end).xz()) < 3.01)
            .map(|p| (p * 1000.0).round().as_ivec3().to_array())
            .collect();
        row.sort_unstable();
        row
    };
    let rows = [
        at(&ma.roads, pts[101], 0.0),
        at(&mb.roads, pts[101], 0.0),
        at(&ma.far, pts[101], FAR_LIFT_M),
        at(&mb.far, pts[101], FAR_LIFT_M),
    ];
    assert_eq!(rows[0].len(), 2);
    assert_eq!(rows[0], rows[2]);
    assert_eq!(rows[1], rows[3]);
}

/// A retaining wall is seen across a valley: it stays, down into the
/// ground; the skirts under the ground of a road on the plain go.
#[test]
fn high_walls_stay_and_buried_skirts_go() {
    let line: Vec<[f32; 3]> = (0..60).map(|i| [i as f32 * 5.0, 100.0, 0.0]).collect();
    let s = [strip(line, RoadSurface::Asphalt)];
    let plain = |_: f32, _: f32| Some(99.95);
    assert!(tris(&meshes(&s, &[], &plain).far, Kind::Wall).is_empty());
    // The valley side falls away steeply: a wall 8 m high.
    let slope = |_: f32, z: f32| Some(if z > 2.5 { 92.0 } else { 99.95 });
    let m = meshes(&s, &[], &slope);
    let wall = tris(&m.far, Kind::Wall);
    assert!(!wall.is_empty());
    let low = wall.iter().flatten().map(|p| p.y).fold(f32::MAX, f32::min);
    assert!(low < 92.0, "the foot is under the ground: {low}");
    assert!(m.far.indices.len() * 5 < m.roads.indices.len());
}

/// The same road, the same colours: every far vertex has the material
/// code, colour and road coordinates of a near one at its place, so the
/// shared material draws the two alike.
#[test]
fn the_far_vertices_are_the_near_ones() {
    let pts = winding();
    let dead = [[pts[0][0], pts[0][2]]];
    let g = |_: f32, _: f32| Some(99.0);
    let m = meshes(&[strip(pts, RoadSurface::Gravel)], &dead, &g);
    let (near, far) = (&m.roads, &m.far);
    let mut faded = 0;
    for i in 0..far.positions.len() {
        let p = Vec3::from(far.positions[i]);
        let same = (0..near.positions.len()).any(|k| {
            Vec3::from(near.positions[k]).xz().distance(p.xz()) < 1e-3
                && near.uvs[k] == far.uvs[i]
                && near.uvs_b[k] == far.uvs_b[i]
                && near.colors[k] == far.colors[i]
        });
        assert!(same, "{p}");
        faded += usize::from(crate::road_ends::decode_fade(far.uvs_b[i][0]) > 0.0);
    }
    assert!(faded > 0, "the dead end still fades into the ground");
    assert_eq!(far.normals.len(), far.positions.len());
}
