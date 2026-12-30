use ocw_world::TileKey;
use ocw_world::looks::bridge_look::BEAM;
use ocw_world::looks::house_style::Layer;
use ocw_world::looks::wall_look::{Stand, of_region};
use ocw_world::passages::fixture::{Shape, world};

use super::*;
use crate::junction_mesh::PackageJunctions;
use crate::road_mesh::{RoadMeshes, code_b};

const KEY: TileKey = TileKey { x: 0, z: 0 };

/// A road on an embankment over another one: retaining walls, an opening
/// with its deck, both roads' edges.
fn roads() -> RoadMeshes {
    let pkg = world(&Shape::default());
    let pj = PackageJunctions::new(&pkg).unwrap();
    crate::package::tile_road_meshes(&pkg, &pkg.tiles[&KEY], &[], None, Some(&pj))
}

fn stone(_: [f32; 3]) -> WallLook {
    of_region("pyrenean", Stand::Road)
}

/// The triangles with an area, their corners' bits in order.
fn triangles(m: &MeshArrays) -> Vec<[[u32; 3]; 3]> {
    let mut out: Vec<_> = m
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| {
            let [a, b, c] = t.map(|i| at(m, i));
            (b - a).cross(c - a).length_squared() >= 1e-10
        })
        .map(|t| {
            let mut p = t.map(|i| m.positions[i as usize].map(f32::to_bits));
            let first = (0..3).min_by_key(|&k| p[k]).unwrap();
            p.rotate_left(first);
            p
        })
        .collect();
    out.sort_unstable();
    out
}

/// The walls keep their shape and place: every triangle is in one of the
/// two meshes, as it was.
#[test]
fn no_wall_moves() {
    let mut m = roads().roads;
    let before = triangles(&m);
    let walls = take(&mut m, &stone);
    assert!(walls.indices.len() / 3 > 100, "{}", walls.indices.len() / 3);
    let mut after = triangles(&m);
    after.extend(triangles(&walls));
    after.sort_unstable();
    assert!(before == after, "{} {}", before.len(), after.len());
    // Nothing is marked any more, and what is left has no wall that stands
    // out of the ground.
    assert!((0..m.positions.len() as u32).all(|i| mark(&m, i) == 0));
    let n = m.positions.len();
    assert!([m.normals.len(), m.colors.len(), m.uvs.len(), m.uvs_b.len()] == [n; 4]);
    assert!(m.indices.iter().all(|&i| (i as usize) < n));
}

/// A metre of wall is a metre of its picture, courses are level, normals
/// look out of the side a face is seen from; codes and colours pack.
#[test]
fn pictures_lie_at_true_size_on_level_courses() {
    let walls = take(&mut roads().roads, &stone);
    let (mut upright, mut level) = (0, 0);
    for t in walls.indices.as_chunks::<3>().0 {
        let p = t.map(|i| at(&walls, i));
        let uv = t.map(|i| walls.uvs[i as usize]);
        let face = (p[1] - p[0]).cross(p[2] - p[0]).normalize();
        for &i in t {
            let n = Vec3::from(walls.normals[i as usize]);
            assert!(n.dot(face) >= -1e-3, "{n} {face}");
            // An upright wall is lit as one, up to its top.
            assert!(face.y.abs() > 0.01 || n.y.abs() < 1e-3, "{n} {face}");
        }
        for (a, b) in [(0, 1), (1, 2), (2, 0)] {
            // (A flat piece is laid by its place, also where a lid slopes.)
            let m = match face.y.abs() > 0.7 {
                true => p[a].xz().distance(p[b].xz()),
                false => p[a].distance(p[b]),
            };
            let d = (uv[a][0] - uv[b][0]).hypot(uv[a][1] - uv[b][1]);
            assert!((m - d).abs() < 0.03 + 0.01 * m, "{m} m are {d} m: {p:?}");
        }
        if face.y.abs() < 0.01 {
            upright += 1;
            for k in 0..3 {
                assert_eq!(uv[k][1], p[k].y);
            }
        } else {
            level += 1;
        }
    }
    assert!(upright > 50 && level > 4, "{upright} {level}");
    assert!(crate::package::pack_codes(&walls.uvs_b).is_some());
    assert!(crate::package::pack_colors(&walls.colors).is_some());
}

/// Along a wall the metres run on over the joints of its pieces: at one
/// foot nearly every wall has one place only.
#[test]
fn no_seam_between_two_pieces() {
    let walls = take(&mut roads().roads, &stone);
    let mut at_foot: HashMap<Column, Vec<f32>> = HashMap::new();
    for t in walls.indices.as_chunks::<3>().0 {
        let p = t.map(|i| at(&walls, i));
        let face = (p[1] - p[0]).cross(p[2] - p[0]).normalize();
        if face.y.abs() > 0.01 {
            continue;
        }
        for (k, &i) in t.iter().enumerate() {
            let u = walls.uvs[i as usize][0];
            let list = at_foot.entry(column(p[k])).or_default();
            if list.iter().all(|v| (v - u).abs() > 0.02) {
                list.push(u);
            }
        }
    }
    let seams = at_foot.values().filter(|l| l.len() > 1).count();
    assert!(at_foot.len() > 40);
    // (Where a ring of walls closes there is one.)
    assert!(seams * 20 <= at_foot.len(), "{seams} of {}", at_foot.len());
}

/// The deck over the opening is concrete whatever the walls are, its
/// underside and the walls under it stay dry; a wall's coping is measured
/// from its top.
#[test]
fn decks_are_concrete_and_dry_below() {
    let walls = take(&mut roads().roads, &stone);
    let (mut under, mut faces, mut tops) = (0, 0, 0);
    for (i, b) in walls.uvs_b.iter().enumerate() {
        let layer = b[0] as u32 % 16;
        let concrete = layer == Layer::Concrete as u32;
        assert!(concrete || layer == Layer::Stone as u32);
        if walls.normals[i][1] < -0.7 {
            let (p, a) = (walls.positions[i], walls.colors[i][3]);
            assert!(
                concrete && a == 0.0,
                "{p:?} {:?} {b:?} {a}",
                walls.normals[i]
            );
            under += 1;
        } else if concrete && walls.normals[i][1] > 0.7 {
            // (Lit by the sun it was a white band along the deck.)
            panic!("the upper side of an underside at {:?}", walls.positions[i]);
        } else if concrete {
            assert_eq!(walls.colors[i][3], 1.0);
            faces += 1;
        } else if walls.colors[i][3] > 0.0 {
            assert!(b[0] as u16 & (EDGE | BEAM) == EDGE | BEAM);
            tops += usize::from(b[1] == 0.0);
        }
        assert!((0.0..=FAR_CM).contains(&b[1]));
    }
    assert!(
        under > 0 && faces > 0 && tops > 20,
        "{under} {faces} {tops}"
    );
}

/// From afar the walls have the colour of what they are built of.
#[test]
fn far_walls_take_the_colour() {
    let mut far = roads().far;
    let marked: Vec<usize> = (0..far.positions.len())
        .filter(|&i| mark(&far, i as u32) > 0)
        .collect();
    assert!(!marked.is_empty());
    paint_far(&mut far, &stone);
    let want = stone([0.0; 3]).colour;
    let mut stones = 0;
    for i in marked {
        assert_eq!(far.uvs_b[i][1], 1.0);
        let c = far.colors[i];
        let got = [c[0], c[1], c[2]].map(|v| v * EDGE_SHADE);
        stones += usize::from((0..3).all(|k| (got[k] - want[k]).abs() < 1e-4));
    }
    assert!(stones > 0);
}

/// A wall seen from behind is lit from there; one place where two walls
/// meet, one ring that closes.
#[test]
fn a_ring_of_walls_has_one_seam() {
    let mut m = MeshArrays::default();
    let ring = [[0.0, 0.0], [5.0, 0.0], [5.0, 4.0], [0.0, 4.0]];
    for k in 0..4 {
        let (a, b): ([f32; 2], [f32; 2]) = (ring[k], ring[(k + 1) % 4]);
        let base = m.positions.len() as u32;
        for (p, y, below) in [(a, 2.0, 0.0), (a, 0.0, 2.0), (b, 2.0, 0.0), (b, 0.0, 2.0)] {
            m.positions.push([p[0], y, p[1]]);
            m.normals.push([1.0, 0.0, 0.0]);
            m.colors.push([0.5; 4]);
            m.uvs.push([0.0; 2]);
            m.uvs_b.push([code_b(6, Kind::Wall, 0), wall(below)]);
        }
        m.indices.extend([0, 2, 1, 1, 2, 3].map(|i| base + i));
    }
    let walls = take(&mut m, &stone);
    assert!(m.indices.is_empty() && m.positions.is_empty());
    // Three corners have one place, the one where the ring closes two.
    let mut places: HashMap<Column, Vec<f32>> = HashMap::new();
    for (i, uv) in walls.uvs.iter().enumerate() {
        let list = places.entry(column(at(&walls, i as u32))).or_default();
        if list.iter().all(|v| (v - uv[0]).abs() > 1e-3) {
            list.push(uv[0]);
        }
    }
    let mut n: Vec<usize> = places.values().map(Vec::len).collect();
    n.sort_unstable();
    assert_eq!(n, [1, 1, 1, 2], "{places:?}");
}
