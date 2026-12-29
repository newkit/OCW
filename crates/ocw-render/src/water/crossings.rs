//! Some existing Earth tiles predate the builder's culvert cuts. Keep the
//! newly visible ribbons under the *drawn* road, including its junctions.
//! Only the water moves. A bridge with clearance costs no change.

use std::collections::HashMap;

use bevy::math::{DVec3, Vec3, Vec3Swizzles};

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

/// Vertical drop needed at the worst point of the overlap. Both surfaces
/// are planar, so it suffices to check the vertices of their intersection.
fn drop_for(water: [Vec3; 3], road: [Vec3; 3]) -> f32 {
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
        return 0.;
    }
    // Clip in double precision. A large origin and a thin road triangle
    // otherwise amplify millimetres of rounding into a spurious drop.
    let road = road.map(|p| p.as_dvec3());
    let normal = (road[1] - road[0]).cross(road[2] - road[0]);
    if normal.y <= 1e-8 {
        return 0.;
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
            return 0.;
        }
        poly = next;
        n = len;
    }
    let height = |p: DVec3| ((p - road[0]).dot(normal) / normal.y) as f32;
    if poly[..n].iter().all(|&p| height(p) >= OVER_M) {
        return 0.;
    }
    poly[..n]
        .iter()
        .map(|&p| height(p) + UNDER_M)
        .fold(0., f32::max)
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

/// Index the small ribbon mesh and walk the road mesh once. Combine the
/// limits before moving shared vertices so road order cannot affect them.
pub fn under_roads(water: &mut MeshArrays, roads: &MeshArrays) {
    if water.indices.is_empty() || roads.indices.is_empty() {
        return;
    }
    let mut index = HashMap::<_, Vec<[u32; 3]>>::new();
    let mut large = Vec::new();
    let tri = |t: [u32; 3]| t.map(|i| Vec3::from(water.positions[i as usize]));
    let all = water.indices.as_chunks::<3>().0;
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
            let dy = drop_for(tri(w), road);
            if dy > 0. {
                for i in w {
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
    for (p, dy) in water.positions.iter_mut().zip(lower) {
        p[1] -= dy;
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
