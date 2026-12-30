use ocw_world::passages::fixture::{AT, GAP_M, LOWER_Y, Shape, world};
use ocw_world::tunnels::SectionKind;
use ocw_world::{TileKey, WorldPackage};

use super::check::Obstacle;
use super::*;
use crate::junction_mesh::PackageJunctions;
use crate::road_mesh::{Kind, decode_b};
use crate::tunnel_cut::{TunnelCut, inside};

const KEY: TileKey = TileKey { x: 0, z: 0 };

/// The tile's roads as both apps draw them.
fn roads(pkg: &WorldPackage) -> MeshArrays {
    let pj = PackageJunctions::new(pkg).unwrap();
    crate::package::tile_road_meshes(pkg, &pkg.tiles[&KEY], &[], None, Some(&pj)).roads
}

/// The triangles of `m` of the wall kind.
fn walls(m: &MeshArrays) -> Vec<[Vec3; 3]> {
    m.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 == Kind::Wall as u8)
        .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
        .collect()
}

/// Whether a ray from `from` along `dir` (unit) meets a triangle within
/// `len` metres.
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

fn along(s: &Shape) -> (Vec3, Vec3) {
    let d = s.dir();
    let dir = Vec3::new(d[0] as f32, 0.0, d[1] as f32);
    (dir, Vec3::new(-dir.z, 0.0, dir.x))
}

/// The roads drawn from afar (`crate::road_far`) keep the opening: the
/// carriageway over it is there, no wall stands across the way.
#[test]
fn the_far_roads_keep_the_opening() {
    let s = Shape::default();
    let pkg = world(&s);
    let pj = PackageJunctions::new(&pkg).unwrap();
    // (A tile's work has the ways, too.)
    let far =
        crate::package::tile_road_meshes(&pkg, &pkg.tiles[&KEY], &[], None, Some(&pj.fresh())).far;
    let all: Vec<[Vec3; 3]> = far
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .map(|t| t.map(|i| Vec3::from(far.positions[i as usize])))
        .collect();
    let (dir, right) = along(&s);
    let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
    for up in [1.0, 2.0, 3.5] {
        for l in [-1.2, 0.0, 1.2] {
            let from = mid + right * l + Vec3::Y * up - dir * 30.0;
            assert!(!hits(&walls(&far), from, dir, 60.0), "{up} m up, {l} m");
        }
    }
    let above = mid + Vec3::Y * (GAP_M as f32 + 3.0);
    assert!(hits(&all, above, Vec3::NEG_Y, 4.0), "the road over it");
}

/// The regression at the layer the rider saw (Ordino, 2026-12-23): a
/// short tagged tunnel at a skew under a primary road beside a roundabout.
/// A rider's sight line through it, at every height and across the whole
/// carriageway, meets no drawn wall; the opening has its deck and its two
/// walls. Before, the primary's retaining walls closed both ends.
#[test]
fn the_underpass_beside_the_roundabout_is_open() {
    for s in [
        Shape::default(),
        Shape {
            angle_deg: 90.0,
            ..Shape::default()
        },
        Shape {
            angle_deg: 40.0,
            ..Shape::default()
        },
        // The same mapped without a tag (a dip).
        Shape {
            tunnel: None,
            ..Shape::default()
        },
    ] {
        let pkg = world(&s);
        let w = walls(&roads(&pkg));
        let (dir, right) = along(&s);
        let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
        for up in [0.3, 1.0, 2.0, 3.5, 4.4] {
            for l in [-2.4, -1.2, 0.0, 1.2, 2.4] {
                let from = mid + right * l + Vec3::Y * up - dir * 30.0;
                assert!(!hits(&w, from, dir, 60.0), "{s:?}: a wall {up} m up, {l} m");
            }
        }
        let head = mid + Vec3::Y * 2.0;
        assert!(hits(&w, head, Vec3::Y, 3.6), "{s:?}: no deck overhead");
        for side in [right, -right] {
            assert!(
                hits(&w, head, side, 3.2),
                "{s:?}: no wall beside the street"
            );
        }
    }
}

/// A tunnel whose roof is above the ground beside the road (Tenerife's
/// motorway tunnels under streets): the road's walls do not go down
/// through its tube either; under a hill they stay as they are.
#[test]
fn no_wall_goes_down_into_a_shallow_tunnel() {
    for kind in [SectionKind::Box, SectionKind::Bored] {
        let s = Shape {
            tunnel: Some(kind),
            ..Shape::default()
        };
        let pkg = world(&s);
        let w = walls(&roads(&pkg));
        let (dir, right) = along(&s);
        let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
        for up in [0.3, 1.0, 2.0, 3.5, 4.4] {
            for l in [-2.4, 0.0, 2.4] {
                let from = mid + right * l + Vec3::Y * up - dir * 30.0;
                assert!(
                    !hits(&w, from, dir, 60.0),
                    "{kind:?}: a wall {up} m up, {l} m"
                );
            }
        }
    }
    let hill = Shape {
        tunnel: Some(SectionKind::Bored),
        hill_m: Some(8.0),
        gap_m: 9.0,
        ..Shape::default()
    };
    let pkg = world(&hill);
    let pj = PackageJunctions::new(&pkg).unwrap();
    let t = TilePassages::of_tile(&pkg, &pj, KEY).unwrap();
    let ground = |x: f32, z: f32| pkg.surface_height(x.into(), z.into()).map(|h| h as f32);
    let top = Vec3::new(AT[0] as f32, LOWER_Y as f32 + 9.0, AT[1] as f32);
    assert!(t.under(top, &ground).is_none());
}

/// The street falls steeply under the road (Ordino: 30 %), so its deck gets
/// thicker along it: its underside has no steps between the cells of the
/// axis through which the sky was seen from below.
#[test]
fn the_deck_has_no_gaps_over_a_steep_street() {
    let s = Shape {
        fall: 0.12,
        gap_m: 4.9,
        ..Shape::default()
    };
    let pkg = world(&s);
    let w = walls(&roads(&pkg));
    let (dir, right) = along(&s);
    // The lines of sight of a camera under the deck, nearly level.
    for i in 0..40 {
        let l = -2.0 + 0.1 * i as f32;
        for l2 in [-1.5, 0.0, 1.5] {
            let mid = Vec3::new(AT[0] as f32, 0.0, AT[1] as f32) + dir * l + right * l2;
            // From just under the deck up, leaning forward and back.
            let low = (LOWER_Y + 2.5) as f32;
            for lean in [-3.0, 0.0, 3.0] {
                let d = (Vec3::Y + dir * lean).normalize();
                let from = mid.with_y(low) - dir * lean * 1.9;
                assert!(hits(&w, from, d, 12.0), "a gap at {l} m, {l2} m, {lean}");
            }
        }
    }
}

/// The walls beside the street and the ends of the road's banks are lit
/// from the side the rider sees: a face's normal is that of its winding.
#[test]
fn the_openings_walls_are_lit_from_their_own_side() {
    let mut m = MeshArrays::default();
    let v = [
        [0.0, 3.0, 0.0],
        [0.0, 0.0, 0.0],
        [2.0, 3.0, 0.0],
        [2.0, 0.0, 0.0],
    ]
    .map(Vec3::from);
    wall_quad(&mut m, v, [0.0; 4], [[0.0; 2]; 4], [0.5; 3], 2.0);
    let mut sides = [0, 0];
    for t in m.indices.as_chunks::<3>().0 {
        let [a, b, c] = t.map(|i| Vec3::from(m.positions[i as usize]));
        let n = (b - a).cross(c - a).normalize();
        let lit = Vec3::from(m.normals[t[0] as usize]);
        assert!(n.dot(lit) > 0.99, "{n} {lit}");
        sides[usize::from(n.z > 0.0)] += 1;
    }
    assert_eq!(sides, [2, 2]);
}

/// The road's bank comes down to the street's level beside the opening like
/// a wing wall: no block with a flat top stands there (its verge drops
/// 1.5 m at most by itself, 4 m over the street).
#[test]
fn the_bank_slopes_down_to_the_opening() {
    let s = Shape {
        angle_deg: 90.0,
        ..Shape::default()
    };
    let m = roads(&world(&s));
    // The highest point of the verge's outer edge at the opening's side
    // (3 m from the street's axis).
    let near = m
        .indices
        .iter()
        .filter(|&&i| decode_b(m.uvs_b[i as usize][0]).1 == Kind::Shoulder as u8)
        .map(|&i| Vec3::from(m.positions[i as usize]))
        .filter(|p| {
            let along = AT[0] - f64::from(p.x);
            (2.9..3.3).contains(&along) && (f64::from(p.z) - AT[1]).abs() > 5.5
        })
        .map(|p| f64::from(p.y) - LOWER_Y)
        .fold(f64::NEG_INFINITY, f64::max);
    assert!(near.is_finite() && near < 1.5, "{near}");
}

/// The street bends where the tunnel begins: the wedge between its strip
/// and the tunnel's is road, on both sides of the bend and either way it
/// turns (a thin line of ground crossed the road at both ends).
#[test]
fn a_bend_at_the_tunnels_end_has_no_gap_in_the_road() {
    for bend_deg in [-12.0, 12.0] {
        let s = Shape {
            bend_deg,
            ..Shape::default()
        };
        let m = roads(&world(&s));
        let surface: Vec<[Vec3; 3]> = m
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|t| decode_b(m.uvs_b[t[0] as usize][0]).1 == Kind::Surface as u8)
            .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
            .collect();
        let (dir, right) = along(&s);
        let end = Vec3::new(AT[0] as f32, LOWER_Y as f32 + 1.0, AT[1] as f32) - dir * 8.0;
        for i in -40..=40 {
            for l in -23..=23 {
                let q = end + dir * (i as f32 * 0.02) + right * (l as f32 * 0.1);
                assert!(
                    hits(&surface, q, Vec3::NEG_Y, 1.2),
                    "{bend_deg}: a gap {i} cm x 2 along, {l} dm beside"
                );
            }
        }
    }
}

/// The terrain's coarse grid slopes through the opening: it is cut out of
/// the whole clear width, and stays beside it.
#[test]
fn the_terrain_is_cut_out_of_the_opening() {
    let s = Shape::default();
    let mut pkg = world(&s);
    // One ground vertex left high at the street's edge.
    let t = pkg.tiles.get_mut(&KEY).unwrap();
    for (i, h) in t.heights.iter_mut().enumerate() {
        let (x, z) = ((i % 201) as f64 * 5.0, (i / 201) as f64 * 5.0);
        if (x - AT[0]).hypot(z - AT[1]) < 9.0 {
            *h = (LOWER_Y + GAP_M - 0.1) as f32;
        }
    }
    let pj = PackageJunctions::new(&pkg).unwrap();
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let t = TilePassages::of_tile(&pkg, &pj, KEY).unwrap();
    let cut = TunnelCut::new(&cuts(&t, &ground));
    let (dir, right) = along(&s);
    let mid = Vec3::new(AT[0] as f32, 0.0, AT[1] as f32);
    for i in -8..=8 {
        for l in [-2.4, 0.0, 2.4] {
            let q = mid + dir * (i as f32 * 0.5) + right * l;
            let h = ground(f64::from(q.x), f64::from(q.z)).unwrap();
            if h > LOWER_Y + 0.15 && h < LOWER_Y + 4.5 {
                assert!(inside(q.with_y(h as f32), &cut), "{q:?} at {h}");
            }
        }
    }
    assert!(!inside((mid + right * 5.0).with_y(102.0), &cut));
}

/// Beside the street the land rises steeply: the terrain is cut a little
/// into the walls, and over a wall as high as the ground at its face one
/// looked through the slit at the sky (Vaduz, the street under the bridge
/// of way 243055703, 2026-12-28). Whatever way one looks from the street,
/// nothing meets the ground from its cut side.
#[test]
fn a_low_wall_reaches_the_ground_behind_it() {
    let s = Shape {
        angle_deg: 90.0,
        ..Shape::default()
    };
    let mut pkg = world(&s);
    let (d, t) = (s.dir(), pkg.tiles.get_mut(&KEY).unwrap());
    for (i, h) in t.heights.iter_mut().enumerate() {
        let q = [
            (i % 201) as f64 * 5.0 - AT[0],
            (i / 201) as f64 * 5.0 - AT[1],
        ];
        let lat = (q[1] * d[0] - q[0] * d[1]).abs();
        if (q[0] * d[0] + q[1] * d[1]).abs() < 6.0 {
            *h = (LOWER_Y - 0.08 + (lat - 1.5).max(0.0)).min(LOWER_Y + s.gap_m - 0.08) as f32;
        }
    }
    let m = roads(&pkg);
    let tris: Vec<[Vec3; 3]> = (m.indices.as_chunks::<3>().0.iter())
        .map(|t| t.map(|i| Vec3::from(m.positions[i as usize])))
        .collect();
    let pj = PackageJunctions::new(&pkg).unwrap();
    let ground = |x: f64, z: f64| pkg.surface_height(x, z);
    let t = TilePassages::of_tile(&pkg, &pj, KEY).unwrap();
    let cut = TunnelCut::new(&cuts(&t, &ground));
    let (dir, right) = along(&s);
    let mut cuts_seen = 0;
    for i in -30..=30 {
        for (side, up, k) in
            (0..40).flat_map(|k| [(-1.0, 1.6, k), (1.0, 1.6, k), (-1.0, 3.5, k), (1.0, 3.5, k)])
        {
            let eye = Vec3::new(AT[0] as f32, LOWER_Y as f32 + up, AT[1] as f32)
                + dir * (i as f32 * 0.37);
            let look = (right * side + dir * (k % 5) as f32 * 0.3
                - Vec3::Y * (up - k as f32 * 0.06) / 3.0)
                .normalize();
            let mut before = false;
            for n in 0..600 {
                let q = eye + look * (n as f32 * 0.01);
                let Some(h) = ground(f64::from(q.x), f64::from(q.z)) else {
                    break;
                };
                let under = f64::from(q.y) < h;
                let open = under && inside(q, &cut);
                cuts_seen += usize::from(open);
                if under && !open {
                    assert!(
                        !before || hits(&tris, eye, look, eye.distance(q) + 0.01),
                        "from {eye} along {look} the ground opens at {q}"
                    );
                    break;
                }
                before = open;
            }
        }
    }
    assert!(cuts_seen > 100, "{cuts_seen}: no cut looked into");
    // Its top lies over the ground behind it, past the cut: the lid falls
    // off to the hill, never to the road.
    let mut walls = 0;
    for [a, b, c] in &tris {
        let level = (*b - *a).cross(*c - *a).normalize_or_zero().y.abs();
        for p in [a, b, c] {
            let d = *p - Vec3::new(AT[0] as f32, 0.0, AT[1] as f32);
            let (on, off) = (d.dot(dir), d.dot(right));
            let face = (t.runs[0].half + SIDE_M) as f32;
            // (Under the deck it goes up to that, its foot is in the ground.)
            if level > 0.1 || !(4.4..5.8).contains(&on.abs()) || (off.abs() - face).abs() > 0.01 {
                continue;
            }
            let q = *p + right * off.signum() * (INTO_WALL_M + LID_M) as f32;
            let Some(h) = ground(f64::from(q.x), f64::from(q.z)) else {
                continue;
            };
            if f64::from(p.y) > LOWER_Y + 0.1 {
                assert!(f64::from(p.y) > h, "{p}: the ground behind is {h} m high");
                walls += 1;
            }
        }
    }
    assert!(walls > 4, "{walls} tops");
}

/// Inside a corner no wall runs on onto the way that turns there (Tenerife,
/// way 1302246973, 2026-12-29).
#[test]
fn no_wall_runs_on_onto_a_way_that_turns() {
    let axis = [[0.0, 0.0], [5.0, 0.0], [5.0, 5.0]]
        .map(|p| AxisPoint {
            s: 0.0,
            p,
            y: 0.0,
            dir: [1.0, 0.0],
            covered: true,
            roofed: false,
        })
        .to_vec();
    let p = Passage {
        edge: 0,
        half: 0.9,
        headroom: 2.5,
        over: Vec::new(),
        over_y: 4.0,
        fork: false,
        axis,
    };
    let z = p.half + SIDE_M;
    // Outside the corner the wall runs on, inside it ends before the way
    // that turns there.
    assert_eq!(off_the_way(&p, [0.0, -z], [5.0, -z]), Some([0.0, 1.0]));
    let part = off_the_way(&p, [0.0, z], [5.0, z]).unwrap();
    assert_eq!(part[0], 0.0);
    assert!((0.7..=0.82).contains(&part[1]), "{part:?}");
    assert_eq!(off_the_way(&p, [4.5, z], [5.0, z]), None);
}

/// The check says what stands in a passage, and only then.
#[test]
fn the_check_finds_a_wall_across_the_way_and_nothing_in_an_open_one() {
    let s = Shape::default();
    let pkg = world(&s);
    let (r, n) = measure_passages(&pkg, None);
    assert_eq!(n, 1);
    assert!(
        r.findings
            .iter()
            .all(|f| f.key != CLOSED && f.key != NO_GAP),
        "{:?}",
        r.findings
    );

    let g = pkg.graph.as_deref().unwrap();
    let pj = PackageJunctions::new(&pkg).unwrap();
    let (ways, runs) = pj.passages.of_tile(
        g,
        pkg.look.tunnels.as_ref(),
        ocw_world::passages::Stretches::All,
        KEY,
    );
    let p = runs
        .iter()
        .find(|p| p.axis.iter().any(|a| a.covered))
        .unwrap();
    let (_, right) = along(&s);
    let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
    let wall = |from: f32, to: f32, low: f32, high: f32| {
        let (a, b) = (mid + right * from, mid + right * to);
        let v = |p: Vec3, y: f32| p + Vec3::Y * y;
        [
            [v(a, low), v(b, low), v(a, high)],
            [v(b, low), v(b, high), v(a, high)],
        ]
        .map(|tri| Obstacle {
            part: "road dress wall",
            who: None,
            tri,
            surface: false,
            joint: None,
        })
    };
    let none = TunnelCut::default();
    let flat = |_: f64, _: f64| Some(LOWER_Y - 0.08);
    let keys = |o: &[Obstacle]| -> Vec<&'static str> {
        sweep(p, &ways, o, &flat, std::slice::from_ref(&none))
            .iter()
            .map(|b| b.key)
            .collect()
    };
    // The retaining wall from the road down to the ground, right across.
    let across = sweep(
        p,
        &ways,
        &wall(-4.0, 4.0, 0.0, 5.5),
        &flat,
        std::slice::from_ref(&none),
    );
    let b = across.iter().find(|b| b.key == CLOSED).expect("closed");
    assert!(b.width > 4.0 && b.up < 0.4, "{b:?}");
    // The same 2 m in front of the road's edge, where a verge puts it: it
    // hid from a sweep of the stretch under the road alone.
    let dir = along(&s).0;
    let front = wall(-4.0, 4.0, 0.0, 5.0).map(|o| Obstacle {
        tri: o.tri.map(|v| v - dir * 7.5),
        ..o
    });
    assert!(
        sweep(p, &ways, &front, &flat, std::slice::from_ref(&none))
            .iter()
            .any(|b| b.key == CLOSED && b.width > 4.0),
        "in front"
    );
    // An abutment reaching 0.5 m into the carriageway.
    assert_eq!(keys(&wall(2.0, 4.0, 0.0, 4.0)), [CLOSED]);
    // The edge of a square above, hanging a little into the headroom: low;
    // down to a rider's head, closed.
    assert_eq!(keys(&wall(-4.0, 4.0, 3.0, 5.5)), [LOW]);
    assert_eq!(keys(&wall(-4.0, 4.0, 1.7, 5.5)), [CLOSED]);
    // The step of a way that meets the street there is no wall across it.
    let step = |high| {
        let at = Some((mid.xz(), 5.0));
        wall(-1.0, 1.0, 0.0, high).map(|o| Obstacle { joint: at, ..o })
    };
    assert!(keys(&step(0.5)).is_empty());
    assert_eq!(keys(&step(1.0)), [CLOSED]);
    // Beside the way, over its headroom, a verge's step: fine.
    assert!(keys(&wall(2.6, 4.0, 0.0, 5.0)).is_empty());
    assert!(keys(&wall(-4.0, 4.0, 4.6, 5.5)).is_empty());
    assert!(keys(&wall(-4.0, 4.0, 0.0, 0.1)).is_empty());
    // The deck in the headroom: low, not closed.
    let low = Shape {
        gap_m: 4.0,
        ..Shape::default()
    };
    let (r, _) = measure_passages(&world(&low), None);
    let k: Vec<_> = r.findings.iter().map(|f| f.key).collect();
    assert!(k.contains(&LOW) && !k.contains(&CLOSED), "{:?}", r.findings);
    // Ground across it.
    let bank = |_: f64, _: f64| Some(LOWER_Y + 2.0);
    assert!(
        sweep(p, &ways, &[], &bank, std::slice::from_ref(&none))
            .iter()
            .any(|b| b.key == CLOSED && b.part == "terrain")
    );
}

/// Two roads lying 1.5 m over each other where they cross: no opening can
/// be drawn, the check names them.
#[test]
fn a_crossing_without_a_riders_height_is_listed() {
    let s = Shape {
        gap_m: 1.5,
        ..Shape::default()
    };
    let (r, _) = measure_passages(&world(&s), None);
    let f = r.findings.iter().find(|f| f.key == NO_GAP).expect("no gap");
    assert!((f.value - 1.5).abs() < 0.05, "{f:?}");
}

/// The upper road comes down along the street's edge until it lies on the
/// lane: its wall there is the matter of roads lying on each other (4.8.6
/// Q2), not of the opening; the same wall without that road closes the way.
#[test]
fn a_wall_of_a_road_lying_on_the_lane_is_told_apart() {
    use ocw_world::graph::RoadClass;
    use ocw_world::junction::fixtures::{Road, graph};
    let pkg = world(&Shape::default());
    let pj = PackageJunctions::new(&pkg).unwrap();
    let g = pkg.graph.as_deref().unwrap();
    let all = ocw_world::passages::Stretches::All;
    let (ways, runs) = pj.passages.of_tile(g, pkg.look.tunnels.as_ref(), all, KEY);
    let p = runs
        .iter()
        .find(|p| p.axis.iter().any(|a| a.covered))
        .unwrap();
    let (dir, right) = along(&Shape::default());
    let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
    let at = |l: f32, side: f32, up: f32| mid + dir * l + right * side + Vec3::Y * up;
    let wall = [Obstacle {
        part: "road dress wall",
        who: None,
        tri: [at(-1.0, 1.5, 0.0), at(1.0, 1.5, 0.0), at(0.0, 1.5, 1.2)],
        surface: false,
        joint: None,
    }];
    let none = TunnelCut::default();
    let flat = |_: f64, _: f64| Some(LOWER_Y - 0.08);
    let keys = |w: &LowerWays| -> Vec<&'static str> {
        sweep(p, w, &wall, &flat, std::slice::from_ref(&none))
            .iter()
            .map(|b| b.key)
            .collect()
    };
    assert_eq!(keys(&ways), [CLOSED]);
    // A deck a little under a rider's height is low, a lower one closes the
    // way (Andorra, 2026-12-28: 1.89 m over 0.2 m of its length).
    for (up, key) in [(1.87, LOW), (1.8, CLOSED)] {
        let deck = [Obstacle {
            part: "bridge deck",
            who: None,
            tri: [at(-1.0, -1.5, up), at(1.0, -1.5, up), at(0.0, 1.5, up)],
            surface: false,
            joint: None,
        }];
        let b = sweep(p, &ways, &deck, &flat, std::slice::from_ref(&none));
        let k: Vec<_> = b.iter().map(|b| b.key).collect();
        assert_eq!(k, [key], "{up} m");
    }
    let v = [at(-20.0, 3.4, 0.0), at(20.0, 3.4, 0.0)].map(|q| [f64::from(q.x), f64::from(q.z)]);
    let beside = Road::straight(&v, 0, 1, RoadClass::Service, 4.0, |_| LOWER_Y + 1.2);
    let g2 = graph(&v, vec![beside]);
    let on = LowerWays::new(&g2, &g2.adjacency(), None, all, [0], [0.0; 2], [1000.0; 2]);
    assert_eq!(keys(&on), [NO_GAP]);
    // Lying on it by a step only, the wall right at that road's edge is its,
    // one farther off is not.
    let low = |off: f64| {
        let v = v.map(|q| {
            [
                q[0] + f64::from(right.x) * off,
                q[1] + f64::from(right.z) * off,
            ]
        });
        let g = graph(
            &v,
            vec![Road::straight(&v, 0, 1, RoadClass::Service, 4.0, |_| {
                LOWER_Y + 0.25
            })],
        );
        LowerWays::new(&g, &g.adjacency(), None, all, [0], [0.0; 2], [1000.0; 2])
    };
    assert_eq!(keys(&low(0.2)), [NO_GAP]);
    assert_eq!(keys(&low(0.6)), [CLOSED]);
}

/// Beside the opening's approach a road runs 1.5 m higher along the street:
/// its verge ends at the street's lane (Tenerife: verges of the roads beside
/// the motorways lay up to 3 m on the lanes before their underpasses).
#[test]
fn a_verge_ends_at_the_lane_beside_it() {
    let pkg = world(&Shape::default());
    let pj = PackageJunctions::new(&pkg).unwrap();
    let t = TilePassages::of_tile(&pkg, &pj, KEY).unwrap();
    let ground = |x: f32, z: f32| pkg.surface_height(x.into(), z.into()).map(|h| h as f32);
    let (dir, right) = along(&Shape::default());
    let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
    let from = |l: f32, up: f32| mid - dir * 7.0 + right * l + Vec3::Y * up;
    // The lane's edge is 2.5 m from its axis.
    let w = t.reach(from(3.5, 1.5), -right, 3.0, &ground);
    assert!((0.85..=1.0).contains(&w), "{w}");
    // From the lane's very edge, or the higher road's edge over it: none.
    assert_eq!(t.reach(from(2.52, 1.5), -right, 3.0, &ground), 0.0);
    // On the lane's own level, or away from it, the verge is whole.
    assert_eq!(t.reach(from(2.52, 1.5), right, 3.0, &ground), 3.0);
    assert_eq!(t.reach(from(3.5, 0.05), -right, 3.0, &ground), 3.0);
    assert_eq!(t.reach(from(3.5, 1.5), right, 3.0, &ground), 3.0);
}

/// A lane runs beside the street through the same opening, 1.3 m higher and
/// overlapping it: neither way's wall stands on the other's lane (Tenerife,
/// the garage of way 1243716303: the tunnel's wall stood in the lane that
/// goes down beside it).
#[test]
fn an_openings_wall_does_not_stand_on_the_lane_beside() {
    let mut pkg = world(&Shape::default());
    let (dir, right) = along(&Shape::default());
    let mut g = pkg.graph.as_deref().unwrap().clone();
    let mid = Vec3::new(AT[0] as f32, LOWER_Y as f32, AT[1] as f32);
    let at = |l: f32| {
        let q = mid + dir * l + right * 3.4;
        [f64::from(q.x), f64::from(q.z)]
    };
    let first = g.vertices.len() as u32;
    g.vertices.extend([at(-30.0), at(30.0)]);
    let mut lane = g.edges[ocw_world::passages::fixture::BEFORE].clone();
    lane.id = ocw_world::graph::EdgeId(99);
    lane.osm_way = 99;
    lane.from = ocw_world::graph::VertexId(first);
    lane.to = ocw_world::graph::VertexId(first + 1);
    lane.points = vec![at(-30.0), at(30.0)];
    lane.width_m = 3.5;
    lane.profile = vec![LOWER_Y + 1.3; 13];
    g.edges.push(lane);
    pkg.graph = Some(std::sync::Arc::new(g));
    let (r, n) = measure_passages(&pkg, None);
    assert!(n >= 2, "{n} passages");
    let walls: Vec<_> = (r.findings.iter())
        .filter(|f| f.key == CLOSED && f.note.contains("opening's wall"))
        .collect();
    assert!(walls.is_empty(), "{walls:?}");
}

/// A square's edge over the street that a bridge's deck carries for a part
/// only: the opening goes on to where the bridge has it (Tenerife and
/// Andorra: a wall 5.8 m high stood in the lane beside the bridge's deck).
#[test]
fn an_edge_that_leaves_a_bridge_over_the_way_stays_a_deck() {
    let pkg = world(&Shape::default());
    let pj = PackageJunctions::new(&pkg).unwrap();
    let t = TilePassages::of_tile(&pkg, &pj, KEY).unwrap();
    let ground = |x: f32, z: f32| pkg.surface_height(x.into(), z.into()).map(|h| h as f32);
    let (_, right) = along(&Shape::default());
    let mid = Vec3::new(AT[0] as f32, (LOWER_Y + GAP_M) as f32, AT[1] as f32);
    let edge = [mid - right * 1.5, mid + right * 1.5, mid + right * 9.0];
    let on = move |p: [f32; 3]| (Vec3::from(p) - mid).xz().dot(right.xz()) < 0.0;
    let split = |decks: [bool; 3]| {
        let d = SideDress {
            side: 1.0,
            half: 4.0,
            sidewalk: false,
            edge: &edge,
            out: &[Vec3::X; 3],
            along: &[0.0, 3.0, 10.5],
            kerbs: &[(0.0, 0.0); 3],
            decks: &decks,
            narrow: &[0.0; 3],
            corner: false,
        };
        let runs = t.split(&d, &on, &ground).expect("an opening");
        runs.iter().map(|r| r.over).collect::<Vec<_>>()
    };
    // Only the first point is on the bridge: a deck all the way out.
    assert_eq!(split([true, false, false]), [true, false]);
    // The dress has the bridge at both ends of the first stretch.
    assert_eq!(split([true, true, false]), [false, true, false]);
}

/// A tunnel through a hill keeps its tunnel: no opening of the road's in
/// it, and nothing stands in its tube.
#[test]
fn a_bored_tunnel_keeps_its_tube() {
    let s = Shape {
        tunnel: Some(SectionKind::Bored),
        hill_m: Some(8.0),
        gap_m: 9.0,
        ..Shape::default()
    };
    let pkg = world(&s);
    let (r, n) = measure_passages(&pkg, None);
    assert_eq!(n, 1);
    assert!(
        r.findings.iter().all(|f| !f.note.contains(": tunnel")),
        "{:?}",
        r.findings
    );
}
