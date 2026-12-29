use std::sync::Arc;

use ocw_world::tunnels::fixture::{Shape, TUNNEL, world};
use ocw_world::tunnels::{Section, SectionKind};

use super::*;
use crate::road_rules::clear::TUNNEL_OTHER;
use crate::tunnel::PackageTunnel;

/// The hill's tunnel with a second one leaving it at a small angle: an open
/// stretch of `open` metres in the first one's tube, then its own portal.
fn fork(open: f64, degrees: f64) -> WorldPackage {
    let mut pkg = world(&Shape::default());
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let mut e = g.edges[TUNNEL].clone();
    let start = 60.0;
    let (sin, cos) = f64::to_radians(degrees).sin_cos();
    let a = [e.points[0][0] + start, e.points[0][1]];
    e.id.0 = 7001;
    e.osm_way = 7001;
    e.from.0 = 4;
    e.to.0 = 5;
    e.points = vec![a, [a[0] + 100.0 * cos, a[1] + 100.0 * sin]];
    let n = (100.0 / ocw_world::graph::PROFILE_STEP_M).ceil() as usize + 1;
    e.profile.truncate(n);
    g.edges.push(e);
    pkg.graph = Some(Arc::new(g));
    let sec = |from, to, kind| Section { from, to, kind };
    pkg.look.tunnels.as_mut().unwrap().edges.insert(
        7001,
        vec![
            sec(0.0, open, SectionKind::Open),
            sec(open, 100.0, SectionKind::Bored),
        ],
    );
    pkg
}

fn tunnels(pkg: &WorldPackage) -> [PackageTunnel; 2] {
    let g = pkg.graph.as_deref().unwrap();
    let both = [TUNNEL as u32, g.edges.len() as u32 - 1];
    let next = tn::mouth::goes_on(g, &both);
    both.map(|i| PackageTunnel::of(pkg, g, i, next[&i]).unwrap())
}

/// How much of `m` (m²) stands in the clear profile over the carriageway of
/// `t`, and how much there is in all.
fn on_road(t: &PackageTunnel, m: &MeshArrays) -> (f64, f64) {
    let (mut hit, mut all) = (0.0, 0.0);
    const N: usize = 12;
    for k in m.indices.as_chunks::<3>().0 {
        let p = k.map(|i| DVec3::from(m.positions[i as usize].map(f64::from)));
        let area = (p[1] - p[0]).cross(p[2] - p[0]).length() / 2.0;
        all += area;
        let mut inside = 0;
        for a in 0..N {
            for b in 0..N - a {
                let (u, v) = ((a as f64 + 0.33) / N as f64, (b as f64 + 0.33) / N as f64);
                let q = p[0] * (1.0 - u - v) + p[1] * u + p[2] * v;
                inside += usize::from(t.samples.windows(2).any(|w| {
                    let d = DVec3::new(w[0].dir[0], 0.0, w[0].dir[1]);
                    // (Up to a corner between the two at most.)
                    let on = [w[1].p[0] - w[0].p[0], w[1].p[1] - w[0].p[1]];
                    let len = on[0] * d.x + on[1] * d.z;
                    let o = q - DVec3::new(w[0].p[0], w[0].road_y, w[0].p[1]);
                    let l = -o.x * d.z + o.z * d.x;
                    (0.0..len).contains(&o.dot(d))
                        && l.abs() < t.width / 2.0 - 0.1
                        && (0.2..4.4).contains(&o.y)
                }));
            }
        }
        hit += area * inside as f64 / (N * (N + 1) / 2) as f64;
    }
    (hit, all)
}

fn structure(m: crate::tunnel_mesh::TunnelMeshes) -> MeshArrays {
    let mut all = m.tube;
    all.append(m.lit);
    all.append(m.fittings);
    all.append(m.glow);
    all
}

/// The portal frame of a tunnel that leaves another one stood on the other's
/// carriageway, and the two tubes' walls in each other (Andorra, ways
/// 182549287 and 984719579, 2026-12-28).
#[test]
fn no_wall_of_a_fork_stands_on_the_other_lane() {
    for (open, degrees) in [(0.0, 6.0), (40.0, 6.0), (25.0, 12.0), (45.0, 9.0)] {
        let pkg = fork(open, degrees);
        let [a, b] = tunnels(&pkg);
        for (t, other) in [(&a, &b), (&b, &a)] {
            let (before, all) = on_road(other, &structure(t.whole_meshes(0)));
            let (now, left) = on_road(other, &structure(t.meshes(0)));
            assert!(before > 8.0, "{open} {degrees}: {before} m² before");
            assert!(now < 0.05, "{open} {degrees}: {now} m² on the road");
            assert!(left > 0.5 * all, "{open} {degrees}: {left} of {all} m²");
        }
        let earth = crate::portal_earth::earth(&pkg, None, 3, &b);
        assert!(on_road(&a, &earth.face).0 < 0.05);
        // The general sweep of every world sees none either, and it sees
        // them where they are: `clear.tunnel.other` is a gate.
        let found = || -> Vec<_> {
            let r = crate::road_rules::clear::measure_clear(&pkg, None);
            (r.findings.into_iter())
                .filter(|f| f.key.starts_with("clear.tunnel"))
                .map(|f| (f.key, f.value))
                .collect()
        };
        assert_eq!(found(), [], "{open} {degrees}");
        crate::tunnel::AS_IF_ALONE.set(true);
        let alone = found();
        crate::tunnel::AS_IF_ALONE.set(false);
        assert!(
            alone.iter().any(|f| f.0 == TUNNEL_OTHER),
            "{open} {degrees}: {alone:?}"
        );
    }
}

/// The open stretch of a tunnel over another one: the hill is no bank
/// beside the upper one's lane (Black Forest north, way 1326291438 under way
/// 156298146, 2026-12-29).
#[test]
fn no_wall_stands_on_the_lane_of_a_tunnel_just_over_it() {
    let mut pkg = fork(60.0, 12.0);
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let upper = g.edges.last_mut().unwrap();
    upper.profile.iter_mut().for_each(|y| *y += 3.0);
    pkg.graph = Some(Arc::new(g));
    let [a, b] = tunnels(&pkg);
    let before = on_road(&b, &structure(a.whole_meshes(0))).0;
    let now = on_road(&b, &structure(a.meshes(0))).0;
    assert!(before > 5.0, "{before} m² before");
    assert!(now < 0.05, "{now} m² on the upper road");
}

/// A tunnel that turns off right behind its portal: the lining after the
/// corner lay over its own first metres (Andorra, way 308706383).
#[test]
fn the_lining_after_a_sharp_corner_is_not_over_its_own_lane() {
    let mut pkg = world(&Shape::default());
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let e = &mut g.edges[TUNNEL];
    let a = e.points[0];
    e.points = vec![a, [a[0] + 2.6, a[1]], [a[0] + 1.6, a[1] + 60.0]];
    let n = (62.6 / ocw_world::graph::PROFILE_STEP_M).ceil() as usize + 1;
    e.profile.truncate(n);
    let id = e.id.0;
    pkg.graph = Some(Arc::new(g));
    pkg.look.tunnels.as_mut().unwrap().edges.insert(
        id,
        vec![Section {
            from: 0.0,
            to: 62.6,
            kind: SectionKind::Bored,
        }],
    );
    let g = pkg.graph.as_deref().unwrap();
    let next = tn::mouth::goes_on(g, &[TUNNEL as u32]);
    let t = PackageTunnel::of(&pkg, g, TUNNEL as u32, next[&(TUNNEL as u32)]).unwrap();
    let (before, _) = on_road(&t, &structure(t.whole_meshes(0)));
    let (now, left) = on_road(&t, &structure(t.meshes(0)));
    assert!(before > 0.5, "{before} m² before");
    assert!(now < 0.05, "{now} m² on its own lane");
    assert!(left > 100.0, "{left}");
}

/// Seen from the lane nothing opens where the walls went: any way out of
/// one tube meets the other's wall, vault or floor.
#[test]
fn two_tubes_in_each_other_are_one_closed_cave() {
    let pkg = fork(0.0, 8.0);
    let [a, b] = tunnels(&pkg);
    let mut m = structure(a.meshes(0));
    m.append(structure(b.meshes(0)));
    let tris: Vec<[DVec3; 3]> = (m.indices.as_chunks::<3>().0.iter())
        .map(|t| t.map(|i| DVec3::from(m.positions[i as usize].map(f64::from))))
        .collect();
    let hit = |o: DVec3, d: DVec3| {
        tris.iter().any(|[p, q, r]| {
            let (e1, e2) = (*q - *p, *r - *p);
            let h = d.cross(e2);
            let det = e1.dot(h);
            if det.abs() < 1e-12 {
                return false;
            }
            let s = o - *p;
            let u = s.dot(h) / det;
            let k = s.cross(e1);
            let v = d.dot(k) / det;
            const E: f64 = 1e-6;
            u >= -E && v >= -E && u + v <= 1.0 + E && e2.dot(k) / det > 0.0
        })
    };
    for x in a.samples.iter().filter(|x| (70.0..130.0).contains(&x.s)) {
        let o = DVec3::new(x.p[0], x.road_y + 1.6, x.p[1]);
        for k in 0..72 {
            for up in [-0.3, 0.0, 0.3, 0.9, 2.0] {
                let t = f64::from(k) * 5f64.to_radians() + 0.013;
                // (Along the tunnels, out of their ends.)
                if t.sin().abs() < if t.cos() > 0.0 { 0.4 } else { 0.15 } {
                    continue;
                }
                let d = DVec3::new(t.cos(), up + 0.007, t.sin()).normalize();
                assert!(hit(o, d), "open at s {} to {d}", x.s);
            }
        }
    }
}

/// The Black Forest, way 4850147 (2026-12-27): between two bored stretches of
/// a bend the road lies in the open for 7 m, and the lining's floor lay 1.5 cm
/// over the inner end of that road's strip, which ends at an angle to it.
#[test]
fn the_linings_floor_in_a_bend_ends_where_the_open_roads_strip_does() {
    let mut pkg = world(&Shape::default());
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let e = &mut g.edges[TUNNEL];
    let (r, step) = (25.0, 8f64.to_radians());
    let bend = (0..=16).map(|k| {
        let (sin, cos) = (f64::from(k) * step).sin_cos();
        [470.0 + r * sin, 500.0 + r * (1.0 - cos)]
    });
    e.points = std::iter::once([380.0, 500.0]).chain(bend).collect();
    let len = e.length_m();
    let step = ocw_world::graph::PROFILE_STEP_M;
    e.profile = (0..=(len / step).ceil() as usize)
        .map(|k| 100.0 + 0.036 * (k as f64 * step).min(len))
        .collect();
    let id = e.id.0;
    pkg.graph = Some(Arc::new(g));
    let sec = |from, to, kind| Section { from, to, kind };
    let all = [20.0, 113.5, 120.5, len];
    let kinds = [
        SectionKind::Open,
        SectionKind::Bored,
        SectionKind::Open,
        SectionKind::Bored,
    ];
    let secs = (0..4).map(|k| sec(if k == 0 { 0.0 } else { all[k - 1] }, all[k], kinds[k]));
    let stored = pkg.look.tunnels.as_mut().unwrap();
    stored.edges.insert(id, secs.collect());
    let g = pkg.graph.as_deref().unwrap();
    let next = tn::mouth::goes_on(g, &[TUNNEL as u32])[&(TUNNEL as u32)];
    let t = PackageTunnel::of(&pkg, g, TUNNEL as u32, next).unwrap();
    let strips = Cutter::new(&t.rooms.own, 0.0);
    let over = |m: MeshArrays| -> f64 {
        (m.indices.as_chunks::<3>().0.iter())
            .map(|x| x.map(|i| DVec3::from(m.positions[i as usize].map(f64::from))))
            .filter(|t| (t[1] - t[0]).cross(t[2] - t[0]).normalize_or_zero().y.abs() > 0.9)
            .map(|t| {
                let whole = vec![t.map(|p| (p, DVec3::ZERO)).to_vec()];
                let b = [t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2])];
                strips.part(whole, b).1.iter().map(|p| area(p)).sum::<f64>()
            })
            .sum()
    };
    let (before, now) = (
        over(structure(t.whole_meshes(0))),
        over(structure(t.meshes(0))),
    );
    assert!(before > 0.05, "{before} m² of floor on the strip");
    assert!(now < 1e-3, "{now} m²");
}

/// A square's surface lay across a tunnel's side, its lanes were free and
/// the wall still stood on it (Tenerife, the square at `25608, -19371` over
/// way 78870461); the rooms knew the ways' carriageways only.
#[test]
fn no_wall_stands_on_a_square_beside_a_tunnel() {
    use ocw_world::junction::place::{PLACE_SOLVED, PieceTag, PlaceRing, StoredPlace};
    let mut pkg = world(&Shape::default());
    let g = pkg.graph.as_deref().unwrap();
    let e = &g.edges[TUNNEL];
    let (a, b) = (e.points[0], e.points[e.points.len() - 1]);
    let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let y = e.profile[e.profile.len() / 2];
    let side = e.width_m / 2.0;
    // From inside the carriageway's edge to beyond the wall.
    let ring: Vec<[f32; 2]> = [
        [-5.0, side],
        [5.0, side],
        [5.0, side + 6.0],
        [-5.0, side + 6.0],
    ]
    .map(|q| q.map(|x| x as f32))
    .to_vec();
    let place = StoredPlace {
        flags: PLACE_SOLVED,
        centre: mid,
        outer: vec![PlaceRing {
            tags: vec![PieceTag::Fillet; ring.len()],
            pts: ring,
        }],
        heights: vec![y as f32; 4],
        ..Default::default()
    };
    let mut index = ocw_world::junction::section::JunctionIndex {
        flags: 0,
        fingerprint: g.fingerprint(),
        vertex_count: g.vertices.len() as u32,
        rules: Default::default(),
        places: Default::default(),
    };
    index.places = vec![place].into();
    pkg.junctions = Some(Arc::new(ocw_world::junction::section::JunctionData {
        index: Some(Arc::new(index)),
        ..Default::default()
    }));
    let g = pkg.graph.as_deref().unwrap();
    let i = TUNNEL as u32;
    let t = PackageTunnel::of(&pkg, g, i, tn::mouth::goes_on(g, &[i])[&i]).unwrap();
    assert!(!t.rooms.squares.is_empty());
    // What stands over the square, up to a path's headroom (the floor's cut
    // edge is closed a little under it).
    let over: Vec<Slab> = (t.rooms.squares.iter())
        .map(|s| Slab { low: 0.05, ..*s })
        .collect();
    let on_it = |m: MeshArrays| -> f64 {
        let room = Cutter(Vec::new()).and(&over, 0.05);
        (m.indices.as_chunks::<3>().0.iter())
            .map(|x| x.map(|i| DVec3::from(m.positions[i as usize].map(f64::from))))
            .map(|t| {
                let whole = vec![t.map(|p| (p, DVec3::ZERO)).to_vec()];
                let b = [t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2])];
                room.part(whole, b).1.iter().map(|p| area(p)).sum::<f64>()
            })
            .sum()
    };
    let before = on_it(structure(t.whole_meshes(0)));
    let now = on_it(structure(t.meshes(0)));
    assert!(before > 15.0, "{before} m² of wall on the square");
    assert!(now < 0.05, "{now} m²");
}

/// A tunnel alone is drawn as it was.
#[test]
fn a_tunnel_alone_is_left_as_it_is() {
    let pkg = world(&Shape {
        joined: true,
        ..Default::default()
    });
    let g = pkg.graph.as_deref().unwrap();
    let i = TUNNEL as u32;
    let t = PackageTunnel::of(&pkg, g, i, tn::mouth::goes_on(g, &[i])[&i]).unwrap();
    let (a, b) = (structure(t.whole_meshes(0)), structure(t.meshes(0)));
    assert_eq!(a.indices, b.indices);
    assert_eq!(a.positions, b.positions);
}

/// What is cut keeps its colours and its size outside the room.
#[test]
fn a_cut_face_is_what_is_left_of_it() {
    let room = Room {
        a: [0.0, 0.0],
        dir: [1.0, 0.0],
        len: 4.0,
        y: 0.0,
        slope: 0.1,
        outline: vec![[-1.0, 0.0], [1.0, 0.0], [1.0, 3.0], [-1.0, 3.0]],
    };
    let mut m = MeshArrays {
        positions: vec![
            [2.0, -5.0, -5.0],
            [2.0, 5.0, -5.0],
            [2.0, 5.0, 5.0],
            [2.0, -5.0, 5.0],
        ],
        normals: vec![[1.0, 0.0, 0.0]; 4],
        colors: vec![[0.5, 0.25, 1.0, 1.0]; 4],
        uvs: vec![[-5.0, -5.0], [5.0, -5.0], [5.0, 5.0], [-5.0, 5.0]],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    Cutter::new([&room], 0.0).cut_mesh(&mut m, &|_| Keep::Nothing);
    let area: f64 = (m.indices.as_chunks::<3>().0.iter())
        .map(|t| {
            let p = t.map(|i| DVec3::from(m.positions[i as usize].map(f64::from)));
            (p[1] - p[0]).cross(p[2] - p[0]).length() / 2.0
        })
        .sum();
    assert!((area - 94.0).abs() < 1e-3, "{area}");
    for ((p, uv), c) in m.positions.iter().zip(&m.uvs).zip(&m.colors) {
        assert!((p[1] - uv[0]).abs() + (p[2] - uv[1]).abs() < 1e-4);
        assert!((c[1] - 0.25).abs() < 1e-5);
    }
}

/// A hair of the mesh (two rows at one place of a corner) is too small to be
/// cut and stood in the lane as it was (Black Forest north, way 82405468,
/// 2026-12-29).
#[test]
fn no_hair_of_a_wall_stays_in_a_lane() {
    let room = Room {
        a: [0.0, 0.0],
        dir: [1.0, 0.0],
        len: 4.0,
        y: 0.0,
        slope: 0.0,
        outline: vec![[-1.0, 0.0], [1.0, 0.0], [1.0, 3.0], [-1.0, 3.0]],
    };
    let hair = |z: f32| [[2.0, 1.0, z], [2.0, 2.0, z], [2.000_001, 2.0, z]];
    let mut m = MeshArrays {
        positions: [hair(0.0), hair(5.0)].concat(),
        indices: (0..6).collect(),
        ..Default::default()
    };
    Cutter::new([&room], 0.0).cut_mesh(&mut m, &|_| Keep::Nothing);
    assert_eq!(m.indices, [3, 4, 5], "only the one beside the room stays");
}
