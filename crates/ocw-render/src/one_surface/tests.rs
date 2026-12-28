//! One surface where two of them were drawn: on plain meshes, and on the
//! tiles both apps draw.

use super::*;
use ocw_world::graph::RoadClass;

fn code(kind: Kind) -> f32 {
    crate::road_mesh::code_b(0, kind, 0)
}

/// A level rectangle `x` × `z` at `y`, as two up-facing triangles, `along`
/// growing with x.
fn slab(m: &mut MeshArrays, x: [f32; 2], z: [f32; 2], y: f32, kind: Kind) {
    let i = m.positions.len() as u32;
    for (px, pz) in [(x[0], z[0]), (x[1], z[0]), (x[1], z[1]), (x[0], z[1])] {
        m.positions.push([px, y, pz]);
        m.normals.push([0.0, 1.0, 0.0]);
        m.colors.push([1.0; 4]);
        m.uvs.push([pz, px]);
        m.uvs_b.push([code(kind), 0.0]);
    }
    m.indices.extend([i, i + 3, i + 1, i + 1, i + 3, i + 2]);
}

fn rank(class: RoadClass, n: usize) -> Rank {
    Rank::loose(class, 5.0, n)
}

/// (area, highest, lowest) of owner `o`'s triangles.
fn of(m: &MeshArrays, own: &[u32], o: u32) -> (f64, f32, f32) {
    let mut out = (0.0, f32::MIN, f32::MAX);
    for (t, _) in m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(own)
        .filter(|(_, w)| **w == o)
    {
        let v = t.map(|i| Vec3::from(m.positions[i as usize]));
        let a = (v[1] - v[0]).xz().perp_dot((v[2] - v[0]).xz());
        assert!(a < 0.0, "facing up: {v:?}");
        out.0 -= f64::from(a) * 0.5;
        for q in v {
            out.1 = out.1.max(q.y);
            out.2 = out.2.min(q.y);
        }
    }
    out
}

/// A 3 m track along a 6 m road, 1 m of it on the road, 5 cm higher: the
/// road stays as it is, the track ends at its edge at the road's height.
#[test]
fn the_smaller_way_ends_at_the_bigger_ones_edge() {
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 20.0], [0.0, 6.0], 1.0, Kind::Surface);
    slab(&mut m, [2.0, 18.0], [5.0, 8.0], 1.05, Kind::Surface);
    let mut own = vec![0, 0, 1, 1];
    let ranks = [rank(RoadClass::Residential, 0), rank(RoadClass::Track, 1)];
    let s = settle(&mut m, &mut own, &ranks, &[], &[]);
    assert_eq!(s.cut, 2);
    assert_eq!(own.len(), m.indices.len() / 3);
    let (a, hi, lo) = of(&m, &own, 0);
    assert!((a - 120.0).abs() < 1e-3 && hi == 1.0 && lo == 1.0);
    let (a, hi, lo) = of(&m, &own, 1);
    assert!((a - 32.0).abs() < 1e-2, "{a}");
    assert!((lo - 1.0).abs() < 1e-5 && (hi - 1.05).abs() < 1e-5);
    // Its edge on the road is the road's edge.
    for (t, _) in m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .zip(&own)
        .filter(|(_, o)| **o == 1)
    {
        for &i in t {
            let q = m.positions[i as usize];
            assert!(q[2] > 5.999, "{q:?}");
            assert!((q[1] - if q[2] < 6.001 { 1.0 } else { 1.05 }).abs() < 1e-5);
        }
    }
    // Done once, it is done.
    assert_eq!(settle(&mut m, &mut own, &ranks, &[], &[]).cut, 0);
}

/// A road crossing above (a bridge, 5 m; a wall's height, 0.5 m) keeps its
/// surface, and so does the one below.
#[test]
fn surfaces_at_different_heights_stay() {
    for dy in [0.5, 5.0] {
        let mut m = MeshArrays::default();
        slab(&mut m, [0.0, 20.0], [0.0, 6.0], 1.0, Kind::Surface);
        slab(&mut m, [8.0, 12.0], [-10.0, 16.0], 1.0 + dy, Kind::Surface);
        let mut own = vec![0, 0, 1, 1];
        let ranks = [rank(RoadClass::Residential, 0), rank(RoadClass::Track, 1)];
        assert_eq!(
            settle(&mut m, &mut own, &ranks, &[], &[]),
            Settled::default()
        );
        assert_eq!(own, vec![0, 0, 1, 1]);
    }
}

/// A verge gives way to every carriageway, a smaller way's too; two verges
/// may lie in each other (ground).
#[test]
fn a_verge_never_lies_on_a_road() {
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 20.0], [0.0, 4.0], 1.0, Kind::Shoulder);
    slab(&mut m, [0.0, 20.0], [3.0, 6.0], 1.0, Kind::Surface);
    let mut own = vec![0, 0, 1, 1];
    let ranks = [rank(RoadClass::Trunk, 0), rank(RoadClass::Path, 1)];
    settle(&mut m, &mut own, &ranks, &[], &[]);
    assert!((of(&m, &own, 0).0 - 60.0).abs() < 1e-2);
    assert!((of(&m, &own, 1).0 - 60.0).abs() < 1e-3);
}

/// The lip of a band 5 cm over a road stays only beside the road: on it, it
/// stood as a dark line (Black Forest north, 2026-12-26). The road's own lip
/// along its edge stays, and so does a wall 1 m high.
#[test]
fn a_cut_ways_lip_goes_with_its_ground() {
    let upright = |m: &mut MeshArrays, x: [f32; 2], z: f32, y: [f32; 2]| {
        let i = m.positions.len() as u32;
        for (px, py) in [(x[0], y[0]), (x[1], y[0]), (x[1], y[1]), (x[0], y[1])] {
            m.positions.push([px, py, z]);
            m.normals.push([0.0, 0.0, 1.0]);
            m.colors.push([1.0; 4]);
            m.uvs.push([z, px]);
            m.uvs_b.push([code(Kind::Wall), 0.0]);
        }
        m.indices.extend([i, i + 1, i + 2, i, i + 2, i + 3]);
    };
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 20.0], [0.0, 6.0], 1.0, Kind::Surface);
    slab(&mut m, [-5.0, 15.0], [4.0, 9.0], 1.05, Kind::Sidewalk);
    // The road's lip, the band's, a wall of the band's way on the road.
    upright(&mut m, [0.0, 20.0], 6.0, [0.9, 1.0]);
    upright(&mut m, [-5.0, 15.0], 4.0, [0.99, 1.04]);
    upright(&mut m, [2.0, 8.0], 3.0, [0.8, 2.0]);
    let mut own = vec![0, 0, 1, 1, 0, 0, 1, 1, 1, 1];
    let ranks = [rank(RoadClass::Residential, 0), rank(RoadClass::Path, 1)];
    let s = settle(&mut m, &mut own, &ranks, &[], &[]);
    assert_eq!(s.lips, 2);
    assert_eq!(own.len(), m.indices.len() / 3);
    let long = |z: f32, o: u32| -> (f32, f32) {
        let mut area = 0.0;
        let mut most = f32::MIN;
        for (t, w) in m.indices.as_chunks::<3>().0.iter().zip(&own) {
            let v = t.map(|i| Vec3::from(m.positions[i as usize]));
            if *w == o && v.iter().all(|q| q.z == z) {
                area += (v[1] - v[0]).cross(v[2] - v[0]).length() * 0.5;
                most = v.iter().map(|q| q.x).fold(most, f32::max);
            }
        }
        (area, most)
    };
    assert!((long(6.0, 0).0 - 2.0).abs() < 1e-3);
    assert!((long(3.0, 1).0 - 7.2).abs() < 1e-3);
    // The band's lip: the 5 m before the road.
    let (area, most) = long(4.0, 1);
    assert!(
        (area - 5.0 * 0.05).abs() < 1e-3 && most < 1e-3,
        "{area} {most}"
    );
}

/// The bank of a hairpin's upper leg reaches over the lower leg, 1.2 m
/// higher: it ends at the road's edge with a face down to the road, not on
/// the road and not in the air (Andorra and the Black Forest, 2026-12-26).
#[test]
fn a_bank_over_a_road_ends_at_its_edge_with_a_face() {
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 20.0], [0.0, 6.0], 1.0, Kind::Surface);
    slab(&mut m, [2.0, 18.0], [5.0, 8.0], 2.2, Kind::Shoulder);
    let mut own = vec![0, 0, 1, 1];
    let ranks = [rank(RoadClass::Residential, 0), rank(RoadClass::Track, 1)];
    settle(&mut m, &mut own, &ranks, &[], &[]);
    assert_eq!(own.len(), m.indices.len() / 3);
    let (mut flat, mut face) = (0.0, 0.0);
    for (t, _) in (m.indices.as_chunks::<3>().0.iter().zip(&own)).filter(|(_, w)| **w == 1) {
        let v = t.map(|i| Vec3::from(m.positions[i as usize]));
        let n = (v[1] - v[0]).cross(v[2] - v[0]) * 0.5;
        if n.y > 1e-3 {
            flat += n.y;
            assert!(v.iter().all(|q| q.z > 5.999 && q.y == 2.2), "{v:?}");
        } else {
            face -= n.z;
            assert!(v.iter().all(|q| (q.z - 6.0).abs() < 1e-3 && q.y > 0.94));
        }
    }
    assert!((flat - 32.0).abs() < 1e-2, "{flat}");
    // 16 m long, from 2.2 m down to 5 cm under the road, facing it.
    assert!((face - 16.0 * 1.25).abs() < 0.05, "{face}");
}

#[test]
fn a_road_in_the_data_twice_is_drawn_once() {
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 10.0], [0.0, 4.0], 1.0, Kind::Surface);
    slab(&mut m, [0.0, 10.0], [0.0, 4.0], 1.0, Kind::Surface);
    let mut own = vec![0; 4];
    settle(&mut m, &mut own, &[rank(RoadClass::Track, 0)], &[], &[]);
    assert!((of(&m, &own, 0).0 - 40.0).abs() < 1e-2);
}

/// A road that comes back over itself keeps the stretch it passed first.
#[test]
fn a_road_over_itself_is_drawn_once() {
    let mut m = MeshArrays::default();
    slab(&mut m, [0.0, 10.0], [0.0, 4.0], 1.0, Kind::Surface);
    let back = m.positions.len();
    slab(&mut m, [0.0, 10.0], [2.0, 6.0], 1.0, Kind::Surface);
    for uv in &mut m.uvs[back..] {
        uv[1] += 50.0;
    }
    let mut own = vec![0; 4];
    settle(&mut m, &mut own, &[rank(RoadClass::Track, 0)], &[], &[]);
    assert!((of(&m, &own, 0).0 - 60.0).abs() < 1e-2);
}

/// What the next tile draws over this one's ground counts here too – and
/// there this one's, so exactly one of them draws it.
#[test]
fn the_next_tiles_roads_count() {
    let (road, track) = (rank(RoadClass::Service, 0), rank(RoadClass::Track, 1));
    let mut a = MeshArrays::default();
    slab(&mut a, [0.0, 10.0], [0.0, 4.0], 1.0, Kind::Surface);
    let mut b = MeshArrays::default();
    slab(&mut b, [6.0, 16.0], [0.0, 4.0], 1.0, Kind::Surface);
    let round = |m: &MeshArrays, rank| Round {
        rank,
        tris: (m.indices.as_chunks::<3>().0.iter())
            .map(|t| (t.map(|i| Vec3::from(m.positions[i as usize])), 0.0))
            .collect(),
    };
    let (ra, rb) = (round(&a, road), round(&b, track));
    let (mut oa, mut ob) = (vec![0; 2], vec![0; 2]);
    settle(&mut a, &mut oa, &[road], &[rb], &[]);
    settle(&mut b, &mut ob, &[track], &[ra], &[]);
    assert!((of(&a, &oa, 0).0 - 40.0).abs() < 1e-3);
    assert!((of(&b, &ob, 0).0 - 24.0).abs() < 1e-3);
}

/// Both tiles end a strip crossing their edge at the same point, and
/// nothing of it is lost.
#[test]
fn a_strip_ends_at_the_tiles_edge() {
    let whole = RoadStrip {
        points: vec![
            [980.0, 10.0, 500.0],
            [998.0, 10.0, 503.0],
            [1003.0, 10.5, 504.0],
            [1030.0, 11.0, 504.0],
        ],
        dress: ocw_world::RoadDress::of_class(RoadClass::Track, 3.0),
        ..plain()
    };
    // As the package stores it: each tile the whole segment over the edge.
    let part = |k: std::ops::Range<usize>| RoadStrip {
        points: whole.points[k].to_vec(),
        ..whole.clone()
    };
    let a = in_tile(&part(0..3), TileKey { x: 0, z: 0 }, 1000.0).expect("cut");
    let b = in_tile(&part(1..4), TileKey { x: 1, z: 0 }, 1000.0).expect("cut");
    let (end, start) = (*a.points.last().unwrap(), b.points[0]);
    assert_eq!(end, start);
    assert!((end[0] - 1000.0).abs() < 1e-3 && end[1] > 10.0 && end[1] < 10.5);
    assert_eq!(a.points[..2], whole.points[..2]);
    assert_eq!(b.points[1..], whole.points[2..]);
}

/// A point just before the edge that `f32` puts on it: the builder gave
/// this tile the whole segment behind it too, and both tiles drew it (31 m²
/// of road twice at one border, 2026-12-26).
#[test]
fn a_point_on_the_tiles_edge_is_drawn_by_one_tile() {
    let pts = [
        [970.0, 10.0, 500.0],
        [990.0, 10.0, 500.0],
        [1000.0, 10.0, 500.0],
        [1020.0, 10.0, 500.0],
        [1040.0, 10.0, 500.0],
    ];
    let part = |r: std::ops::Range<usize>| RoadStrip {
        points: pts[r].to_vec(),
        ..plain()
    };
    let west = TileKey { x: 0, z: 0 };
    let east = TileKey { x: 1, z: 0 };
    let a = in_tile(&part(0..4), west, 1000.0).expect("cut");
    assert_eq!(a.points, pts[..3]);
    let b = part(2..5);
    let b = in_tile(&b, east, 1000.0).unwrap_or(b);
    assert_eq!(b.points, pts[2..]);
    // Only that point: nothing is left for this tile.
    let a = in_tile(&part(2..4), west, 1000.0).expect("cut");
    assert!(a.points.len() < 2, "{:?}", a.points);
}

fn plain() -> RoadStrip {
    RoadStrip {
        class: RoadClass::Track,
        width_m: 3.0,
        points: Vec::new(),
        surface: ocw_world::RoadSurface::Gravel,
        dress: Default::default(),
        lit: ocw_world::RoadLit::Unknown,
        condition: ocw_world::RoadCondition::UNKNOWN,
    }
}

/// A road that bends back over itself at a tile's edge keeps the stretch it
/// passed first, however its texture is laid: this tile's outer edge had
/// texture for its own length, 0.6 m further on, the next tile counted by the
/// road, and each left the ground to the other (0.75 m² of a service road and
/// 0.5 m² of a main road, Black Forest north, tiles (20, 0) and (-14, 44),
/// 2026-12-28).
#[test]
fn a_road_over_itself_at_a_tiles_edge_has_no_gap() {
    let road = rank(RoadClass::Service, 0);
    // Both 20 m along the road, this tile's by 0.2 m the first …
    let mut a = MeshArrays::default();
    slab(&mut a, [0.0, 10.0], [0.0, 4.0], 1.0, Kind::Surface);
    let mut b = MeshArrays::default();
    slab(&mut b, [6.0, 16.0], [0.0, 4.0], 1.0, Kind::Surface);
    let round = |m: &MeshArrays, along: f32| Round {
        rank: road,
        tris: (m.indices.as_chunks::<3>().0.iter())
            .map(|t| (t.map(|i| Vec3::from(m.positions[i as usize])), along))
            .collect(),
    };
    let (ra, rb) = (round(&a, 20.0), round(&b, 20.2));
    // … and by its texture the last.
    for (m, along) in [(&mut a, 20.6), (&mut b, 20.2)] {
        m.uvs.iter_mut().for_each(|uv| uv[1] = along);
    }
    let (mut oa, mut ob) = (vec![0; 2], vec![0; 2]);
    settle(&mut a, &mut oa, &[road], &[rb], &[(0..6, 20.0)]);
    settle(&mut b, &mut ob, &[road], &[ra], &[]);
    assert!((of(&a, &oa, 0).0 - 40.0).abs() < 1e-3);
    assert!((of(&b, &ob, 0).0 - 24.0).abs() < 1e-3);
}
