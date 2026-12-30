//! Some existing Earth tiles predate the builder's culvert cuts. Keep the
//! newly visible ribbons under the *drawn* road, including its junctions.
//! Only the water moves. A bridge with clearance costs no change.

use std::collections::HashMap;

use bevy::math::{DVec3, Vec2, Vec3, Vec3Swizzles};
use ocw_world::package::{TileKey, WorldPackage};

use crate::package::MeshArrays;
use crate::road_mesh::{Kind, decode_b};

const UNDER_M: f32 = 0.05;
const OVER_M: f32 = 4.5;
/// What a road is made of across its whole width: the lanes, squares and
/// junction surfaces, the shoulders beside them, kerbs and sidewalks.
const COVERS: [u8; 4] = [
    Kind::Surface as u8,
    Kind::Shoulder as u8,
    Kind::Kerb as u8,
    Kind::Sidewalk as u8,
];

/// Vertical drop at each corner needed to clear the overlap. Both surfaces
/// are planar, so it suffices to check the vertices of their intersection.
fn drop_for(water: [Vec3; 3], road: [Vec3; 3], stream: bool) -> Vec3 {
    let lo = road[0].min(road[1]).min(road[2]);
    let hi = road[0].max(road[1]).max(road[2]);
    let a = water[0].min(water[1]).min(water[2]);
    let b = water[0].max(water[1]).max(water[2]);
    if b.x < lo.x
        || b.z < lo.z
        || a.x > hi.x
        || a.z > hi.z
        || b.y + UNDER_M <= lo.y
        || a.y >= hi.y + OVER_M
    {
        return Vec3::ZERO;
    }
    // Clip in double precision. A large origin and a thin road triangle
    // otherwise amplify millimetres of rounding into a spurious drop.
    let road = road.map(|p| p.as_dvec3());
    let normal = (road[1] - road[0]).cross(road[2] - road[0]);
    if normal.y <= 1e-8 {
        return Vec3::ZERO;
    }
    // Clip to the three sides of the road triangle in xz. The intersection
    // of two triangles has at most six vertices.
    let mut poly = [DVec3::ZERO; 6];
    poly[..3].copy_from_slice(&water.map(|p| p.as_dvec3()));
    let mut n = 3;
    for i in 0..3 {
        let a = road[i].xz();
        let edge = road[(i + 1) % 3].xz() - a;
        let side = |p: DVec3| (p.xz() - a).perp_dot(edge);
        let mut next = [DVec3::ZERO; 6];
        let mut len = 0;
        let mut p = poly[n - 1];
        let mut dp = side(p);
        for &q in &poly[..n] {
            let dq = side(q);
            if (dp < 0. && dq > 0.) || (dp > 0. && dq < 0.) {
                next[len] = p.lerp(q, dp / (dp - dq));
                len += 1;
            }
            if dq >= 0. {
                next[len] = q;
                len += 1;
            }
            (p, dp) = (q, dq);
        }
        if len < 3 {
            return Vec3::ZERO;
        }
        poly = next;
        n = len;
    }
    let height = |p: DVec3| (p - road[0]).dot(normal) / normal.y;
    if poly[..n].iter().all(|&p| height(p) >= f64::from(OVER_M)) {
        return Vec3::ZERO;
    }
    // A road touching one bank used to pull the entire section under
    // the ground, sometimes five metres from the crossing. On a stream,
    // distribute the correction by the contribution of each corner at
    // the contact point. With barycentric weights w, dot(w, drop) is
    // exactly the required clearance there. Taking componentwise maxima
    // keeps every contact clear independent of the order of the roads.
    let [a, b, c] = water.map(|p| p.as_dvec3().xz());
    let area = (b - a).perp_dot(c - a);
    let mut drop = DVec3::ZERO;
    for &p in &poly[..n] {
        let dy = height(p) + f64::from(UNDER_M);
        if dy <= 0. {
            continue;
        }
        let limit = if stream && area.abs() > 1e-8 {
            let u = (p.xz() - a).perp_dot(c - a) / area;
            let v = (b - a).perp_dot(p.xz() - a) / area;
            let w = DVec3::new(1. - u - v, u, v).max(DVec3::ZERO);
            w * (dy / w.length_squared())
        } else {
            DVec3::splat(dy)
        };
        drop = drop.max(limit);
    }
    drop.as_vec3()
}

/// Long or unusually wide spans go through the direct check. Bound the
/// number of index entries independently of the coordinates in a tile.
fn cells(t: [Vec3; 3]) -> Option<impl Iterator<Item = (i32, i32)>> {
    let cell = |v: f32| (v / 12.).floor() as i32;
    let (a, b) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
    let (x0, x1, z0, z1) = (cell(a.x), cell(b.x), cell(a.z), cell(b.z));
    if x0.abs_diff(x1) > 7 || z0.abs_diff(z1) > 7 {
        return None;
    }
    Some((x0..=x1).flat_map(move |x| (z0..=z1).map(move |z| (x, z))))
}

/// Retain just the road faces next to the few stream triangles waiting
/// for ground, including the shoulders. The full road mesh is packed
/// and released after this build.
pub(super) fn near(water: &MeshArrays, roads: &MeshArrays) -> MeshArrays {
    let mut out = MeshArrays::default();
    let mut places = std::collections::HashSet::new();
    let all = water.indices.as_chunks::<3>().0.iter().any(|t| {
        if let Some(keys) = cells(t.map(|i| Vec3::from(water.positions[i as usize]))) {
            places.extend(keys);
            false
        } else {
            true
        }
    });
    for t in roads.indices.as_chunks::<3>().0 {
        if let Some(uv) = roads.uvs_b.get(t[0] as usize)
            && !COVERS.contains(&decode_b(uv[0]).1)
        {
            continue;
        }
        let tri = t.map(|i| roads.positions[i as usize]);
        if all
            || cells(tri.map(Vec3::from)).is_none_or(|mut keys| keys.any(|k| places.contains(&k)))
        {
            let b = out.positions.len() as u32;
            out.positions.extend(tri);
            out.indices.extend([b, b + 1, b + 2]);
        }
    }
    out
}

/// Lowers the water under the drawn roads. Where roads lie over each other
/// the way from under the upper one may end on the lower one, so what has
/// moved is looked at again until nothing moves.
pub fn under_roads(water: &mut MeshArrays, roads: &MeshArrays) {
    fit_crossings(water, roads, None);
}

pub(crate) fn fit_crossings(
    water: &mut MeshArrays,
    roads: &MeshArrays,
    pkg: Option<&WorldPackage>,
) {
    if water.indices.is_empty() || roads.indices.is_empty() {
        return;
    }
    let all = water.indices.as_chunks::<3>().0.to_vec();
    let mut faces = all.clone();
    for _ in 0..MOST_ROUNDS {
        let lowered = lower(water, &faces, roads);
        // Rounding alone is no move.
        let touched = |t: &&[u32; 3]| t.iter().any(|&i| lowered[i as usize] > 1e-3);
        faces = all.iter().filter(touched).copied().collect();
        if faces.is_empty() {
            return;
        }
        // The water dives through grass before passing under the road.
        // On a fold even the untouched end of a face can be closer
        // to the ground than the ribbon's nominal lift. Limit depth
        // on all three corners so the interpolated edge fades before
        // it meets the grass. Keep negative depths below ground.
        for &v in faces.iter().flatten() {
            let i = v as usize;
            if let Some([depth, kind]) = water.uvs.get_mut(i)
                && *kind == super::KIND_DRAPED
            {
                let [x, y, z] = water.positions[i];
                let mut lift = super::RIBBON_LIFT_M - lowered[i];
                if let Some(h) = pkg.and_then(|p| p.surface_height(x.into(), z.into())) {
                    lift = lift.min(y - h as f32);
                }
                // The first two centimetres of correction do not thin
                // the middle of the stream upstream of the crossing.
                *depth = depth.min(super::stream_depth(lift / (super::RIBBON_LIFT_M - 0.02)));
            }
        }
    }
}

/// On a steep bank over a hairpin a lowered piece takes its neighbour down
/// to the road below, and that one the next: a round for each of them.
const MOST_ROUNDS: usize = 64;

/// One round for the faces `all` returns the drop at each vertex. Index the small
/// ribbon mesh and walk the road mesh once. Combine the limits before
/// moving shared vertices so road order cannot affect them.
fn lower(water: &mut MeshArrays, all: &[[u32; 3]], roads: &MeshArrays) -> Vec<f32> {
    let mut index = HashMap::<_, Vec<[u32; 3]>>::new();
    let mut large = Vec::new();
    let tri = |t: [u32; 3]| t.map(|i| Vec3::from(water.positions[i as usize]));
    for &t in all {
        let Some(keys) = cells(tri(t)) else {
            large.push(t);
            continue;
        };
        for key in keys {
            index.entry(key).or_default().push(t);
        }
    }
    let mut lower = vec![0.0_f32; water.positions.len()];
    for t in roads.indices.as_chunks::<3>().0 {
        if let Some(uv) = roads.uvs_b.get(t[0] as usize) {
            let kind = decode_b(uv[0]).1;
            if !COVERS.contains(&kind) {
                continue;
            }
        }
        let road = t.map(|i| Vec3::from(roads.positions[i as usize]));
        let mut check = |&w: &[u32; 3]| {
            let stream = water
                .uvs
                .get(w[0] as usize)
                .is_some_and(|uv| uv[1] == super::KIND_DRAPED);
            let drop = drop_for(tri(w), road, stream);
            if drop != Vec3::ZERO {
                for (i, dy) in w.into_iter().zip(drop.to_array()) {
                    lower[i as usize] = lower[i as usize].max(dy);
                }
            }
        };
        if let Some(keys) = cells(road) {
            for key in keys {
                if let Some(near) = index.get(&key) {
                    near.iter().for_each(&mut check);
                }
            }
            large.iter().for_each(check);
        } else {
            all.iter().for_each(check);
        }
    }
    for (p, &dy) in water.positions.iter_mut().zip(&lower) {
        p[1] -= dy;
    }
    lower
}

/// On a diagonal crossing one bank can already be underground
/// while the centre of the last row is still above the grass.
/// Turn the shallow edge across this row, including terrain cuts.
/// Only an actual line end qualifies. Two adjacent triangles can
/// split their common edge differently when one fits the terrain.
pub(crate) fn fade_ends(water: &mut MeshArrays, pkg: &WorldPackage, key: TileKey) {
    let Some(lines) = pkg
        .look
        .water_lines
        .as_ref()
        .and_then(|w| w.tiles.get(&key))
    else {
        return;
    };
    let point = |p: [f32; 3]| Vec3::from(p).xz();
    let covered: Vec<_> = water
        .positions
        .iter()
        .zip(&water.uvs)
        .filter(|(_, uv)| uv[1] == super::KIND_DRAPED && uv[0] < super::BANK_DEPTH_M - 0.001)
        .map(|(&p, _)| point(p))
        .collect();
    if covered.is_empty() {
        return;
    }
    let mut ends = Vec::new();
    for line in lines
        .iter()
        .filter(|l| l.width_m < 8. && l.points.len() >= 2)
    {
        let p = &line.points;
        let n = p.len();
        for (end, b) in [(p[0], p[1]), (p[n - 1], p[n - 2])] {
            // A shared row is not a culvert.
            if super::edges::near_border(end, key, pkg.tile_size_m) {
                continue;
            }
            let [x, _, z, width] = end;
            let centre = Vec2::new(x, z);
            let Some(along) = (Vec2::new(b[0], b[2]) - centre).try_normalize() else {
                continue;
            };
            let on_end = |q: Vec2| {
                let v = q - centre;
                v.length_squared() <= (width * 0.5 + 0.005).powi(2) && v.dot(along).abs() < 0.005
            };
            if covered.iter().copied().any(on_end) {
                for (i, (&v, uv)) in water.positions.iter().zip(&mut water.uvs).enumerate() {
                    if uv[1] == super::KIND_DRAPED && on_end(point(v)) {
                        uv[0] = uv[0].min(super::BANK_DEPTH_M);
                        ends.push(i as u32);
                    }
                }
            }
        }
    }
    if ends.is_empty() {
        return;
    }
    // A ground cut can leave a wet corner just centimetres from a
    // buried one. Soften that edge over half a metre. Only the faces
    // touching the end take part, even where another stream meets it.
    const FADE_M: f32 = 0.5;
    ends.sort_unstable();
    for face in water.indices.as_chunks::<3>().0 {
        if !face.iter().any(|i| ends.binary_search(i).is_ok()) {
            continue;
        }
        let corners = face.map(|i| i as usize);
        for i in corners {
            if water.uvs[i][0] >= super::BANK_DEPTH_M - 0.001 {
                continue;
            }
            for j in corners {
                let d = point(water.positions[i]).distance(point(water.positions[j]));
                water.uvs[j][0] = water.uvs[j][0].min(super::stream_depth(d / FADE_M));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn triangle(positions: [[f32; 3]; 3]) -> MeshArrays {
        MeshArrays {
            positions: positions.into(),
            indices: vec![0, 1, 2],
            ..Default::default()
        }
    }

    #[test]
    fn a_culvert_at_one_corner_leaves_the_upstream_end_in_place() {
        // Malbun. A few centimetres of overlap on the shoulder pulled
        // several metres of just one half of the stream out of view.
        let mut stream = triangle([[0., 11., 0.], [0., 11., 1.], [5., 11., 1.]]);
        stream.uvs = vec![[0.35, super::super::KIND_DRAPED]; 3];
        let road = triangle([[4.8, 10.9, -1.], [4.8, 10.9, 3.], [7., 10.9, 1.]]);
        under_roads(&mut stream, &road);
        let [a, b, c] = [0, 1, 2].map(|i| stream.positions[i][1]);
        assert!(a > 10.99 && b > 10.99);
        assert_eq!(stream.uvs[0][0], 0.35);
        assert_eq!(stream.uvs[1][0], 0.35);
        // Even where the water first reaches the grass, the
        // interpolated depth already fades to zero opacity.
        let t = super::super::RIBBON_LIFT_M / (a - c);
        let at_grass = stream.uvs[0][0] * (1. - t) + stream.uvs[2][0] * t;
        assert!(at_grass <= super::super::BANK_DEPTH_M);
        // The whole clipped triangle is at least 5 cm under the road.
        assert!(c <= 10.8501);
        assert!(a * 0.04 + c * 0.96 <= 10.8501);
        assert!(b * 0.04 + c * 0.96 <= 10.8501);
    }

    #[test]
    fn a_crossing_between_samples_clears_the_sloping_road() {
        // All three stream vertices are outside the road.
        let mut stream = triangle([[0., 11., 0.], [0., 11., 2.], [6., 11., 1.]]);
        let road = triangle([[2., 10., -2.], [2., 10., 4.], [4., 10.5, 1.]]);
        under_roads(&mut stream, &road);
        assert!(stream.positions.iter().all(|p| (p[1] - 9.95).abs() < 1e-5));
        assert_eq!(road.positions[0][1], 10.);
    }

    /// In Liechtenstein (47.08114 N 9.54811 E) a stream lay on the gravel
    /// beside a track, up to the edge of the lane.
    #[test]
    fn a_stream_keeps_under_the_shoulder_too() {
        use crate::road_mesh::code_b;
        for (kind, down) in [
            (Kind::Surface, true),
            (Kind::Shoulder, true),
            (Kind::Kerb, true),
            (Kind::Sidewalk, true),
            (Kind::Wall, false),
        ] {
            let mut stream = triangle([[0., 11., 0.], [0., 11., 2.], [6., 11., 1.]]);
            let mut road = triangle([[2., 11., -2.], [2., 11., 4.], [4., 11., 1.]]);
            road.uvs_b = vec![[code_b(2, kind, 0), 0.]; 3];
            under_roads(&mut stream, &road);
            let y = if down { 10.95 } else { 11. };
            assert!(
                stream.positions.iter().all(|p| (p[1] - y).abs() < 1e-5),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn a_stream_from_under_one_road_does_not_end_on_the_one_below() {
        let mut stream = triangle([[0., 11., 0.], [0., 11., 2.], [6., 11., 1.]]);
        let mut roads = triangle([[2., 11., -2.], [2., 11., 4.], [4., 11., 1.]]);
        // Beside it another one, too far below to have mattered before.
        roads.append(triangle([[0., 6.5, -2.], [0., 6.5, 4.], [1.9, 6.5, 1.]]));
        under_roads(&mut stream, &roads);
        assert!(stream.positions.iter().all(|p| (p[1] - 6.45).abs() < 1e-5));
    }

    #[test]
    fn pieces_that_pull_each_other_down_all_clear_the_road_below() {
        // A strip level at 4.6 m over a long road; a second road touches
        // its first piece, and each lowered piece tilts the next.
        let mut stream = MeshArrays::default();
        for i in 0..=20 {
            stream.positions.push([i as f32, 4.6, 0.]);
            stream.positions.push([i as f32, 4.6, 1.]);
        }
        for i in 0..20 {
            let a = 2 * i;
            stream.indices.extend([a, a + 1, a + 3, a, a + 3, a + 2]);
        }
        let mut roads = triangle([[-9., 0., -40.], [-9., 0., 40.], [99., 0., 0.]]);
        roads.append(triangle([[-1., 4.5, 0.], [-1., 4.5, 1.], [0.5, 4.5, 0.5]]));
        under_roads(&mut stream, &roads);
        assert!(stream.positions.iter().all(|p| p[1] < -0.049));
    }

    #[test]
    fn long_spans_use_the_same_clearance_without_an_unbounded_grid() {
        for length in [2., 2000.] {
            let mut stream = triangle([[-length, 10., 0.], [-length, 10., 1.], [length, 10., 1.]]);
            let road = triangle([[0., 10., -length], [0., 10., length], [1., 10., 1.]]);
            under_roads(&mut stream, &road);
            assert!(stream.positions.iter().all(|p| (p[1] - 9.95).abs() < 1e-5));
        }
    }

    #[test]
    fn bridges_tunnels_and_a_road_beside_the_water_leave_it_alone() {
        let mut stream = triangle([[0., 11., 0.], [0., 11., 2.], [6., 11., 1.]]);
        let original = stream.positions.clone();
        for y in [12., 5.] {
            under_roads(
                &mut stream,
                &triangle([[2., y, -2.], [2., y, 4.], [4., y, 1.]]),
            );
        }
        under_roads(
            &mut stream,
            &triangle([[1., 11., 4.], [2., 11., 7.], [4., 11., 3.]]),
        );
        assert_eq!(stream.positions, original);
    }
}
