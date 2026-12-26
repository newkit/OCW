use super::super::{ROAD_BARRIER, WorldObstacles, read_obstacles, write_obstacles};
use super::*;

const T0: TileKey = TileKey { x: 0, z: 0 };
const SIZE: f32 = 1000.0;

fn line(kind: ObstacleKind, points: &[[f32; 2]]) -> LineObstacle {
    LineObstacle {
        kind,
        flags: 0,
        height_m: kind.default_height_m() as f32,
        points: points.to_vec(),
    }
}

/// A gate as the builder stored it: at its road's angle, no width.
fn gate(x: f32, z: f32, angle: f32) -> PointObstacle {
    PointObstacle {
        kind: ObstacleKind::Gate,
        flags: 0,
        pos: [x, z],
        angle,
        width_m: 0.0,
        height_m: 1.2,
    }
}

/// Lines in the tile of their first point, points in theirs.
fn world(points: &[PointObstacle], lines: &[LineObstacle]) -> Obstacles {
    let mut o = Obstacles::new(SIZE);
    for p in points {
        o.add_point(*p, SIZE);
    }
    for l in lines {
        let k = TileKey::containing(wide(l.points[0]), f64::from(SIZE));
        o.tiles.entry(k).or_default().lines.push(l.clone());
    }
    o
}

/// The rule on `o` as read: the detector finds nothing, storing it and
/// reading it again changes nothing, the builder's result is the same.
fn holds(o: &Obstacles) -> Obstacles {
    let r = as_read(o);
    assert_eq!(barriers_in_barriers(&r), vec![], "{r:#?}");
    assert_eq!(as_read(&r), r, "idempotent");
    let mut stored = o.clone();
    open_barriers(&mut stored, SIZE);
    assert_eq!(stored, r, "the builder stores what the readers take");
    let mut b = Vec::new();
    write_obstacles(&stored, &mut b);
    let back = read_obstacles(&b).unwrap();
    assert_eq!(as_read(&back), back, "also with the stored rounding");
    assert_eq!(barriers_in_barriers(&back), vec![]);
    r
}

fn feet(o: &Obstacles) -> [P; 2] {
    let p = o
        .tiles
        .values()
        .flat_map(|t| &t.points)
        .find(|p| is_gate(p.kind))
        .expect("a gate");
    gate_feet(p).unwrap()
}

/// Every cut end lies at a foot of the gate.
fn ends_meet(o: &Obstacles, n: usize) {
    let f = feet(o);
    let at_foot = o
        .tiles
        .values()
        .flat_map(|t| &t.lines)
        .flat_map(|l| [l.points[0], l.points[l.points.len() - 1]])
        .filter(|e| f.iter().any(|f| dist(*f, wide(*e)) < 0.02))
        .count();
    assert_eq!(at_foot, n, "{f:?} {o:#?}");
}

/// The user's place (Vaduz below the castle, 2026-12-24): a gate node
/// inside a wooden fence, stored at the angle of the road beside it – the
/// fence ran through a gate standing askew in it.
#[test]
fn a_gate_opens_its_fence_and_stands_in_its_direction() {
    let o = world(
        &[gate(50.0, 100.0, 0.4)],
        &[line(
            ObstacleKind::Fence,
            &[[20.0, 100.0], [50.0, 100.0], [90.0, 100.0]],
        )],
    );
    assert_eq!(
        barriers_in_barriers(&o).len(),
        1,
        "as stored it stands in it"
    );
    let r = holds(&o);
    let t = &r.tiles[&T0];
    assert_eq!(t.lines.len(), 2);
    assert_eq!(t.lines[0].points, vec![[20.0, 100.0], [48.5, 100.0]]);
    assert_eq!(t.lines[1].points, vec![[51.5, 100.0], [90.0, 100.0]]);
    let p = t.points[0];
    assert_eq!((p.pos, p.width_m), ([50.0, 100.0], 3.0));
    assert!((p.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-5);
    ends_meet(&r, 2);
}

/// At a bend the gate is the straight chord between the cut ends, still
/// as wide as a gate.
#[test]
fn a_gate_at_a_bend_is_the_chord() {
    let o = world(
        &[gate(50.0, 100.0, 0.0)],
        &[line(
            ObstacleKind::Wall,
            &[[20.0, 100.0], [50.0, 100.0], [50.0, 140.0]],
        )],
    );
    let r = holds(&o);
    let [a, b] = feet(&r);
    assert!((dist(a, b) - 3.0).abs() < 0.05, "{a:?} {b:?}");
    assert!((a[0] - b[0]).abs() > 2.0 && (a[1] - b[1]).abs() > 2.0);
    ends_meet(&r, 2);
}

/// Two ways that meet at the gate, a way ending there, and a gate just
/// before a line's end.
#[test]
fn gates_at_line_ends() {
    let o = world(
        &[gate(50.0, 100.0, 1.0)],
        &[
            line(ObstacleKind::Fence, &[[20.0, 100.0], [50.0, 100.0]]),
            line(ObstacleKind::Hedge, &[[50.0, 100.0], [90.0, 100.0]]),
        ],
    );
    ends_meet(&holds(&o), 2);
    // One way ends at the gate: the gate goes on in its direction.
    let o = world(
        &[gate(50.0, 100.0, 1.0)],
        &[line(ObstacleKind::Fence, &[[20.0, 100.0], [50.0, 100.0]])],
    );
    let r = holds(&o);
    ends_meet(&r, 1);
    assert!((dist(feet(&r)[0], feet(&r)[1]) - 3.0).abs() < 0.01);
    // … up to the wall it closes to, which stays whole.
    let o = world(
        &[gate(50.0, 100.0, 1.0)],
        &[
            line(ObstacleKind::Fence, &[[20.0, 100.0], [50.0, 100.0]]),
            line(ObstacleKind::Wall, &[[51.0, 80.0], [51.0, 120.0]]),
        ],
    );
    let r = holds(&o);
    assert!((dist(feet(&r)[0], feet(&r)[1]) - 2.5).abs() < 0.01);
    let walls: Vec<_> = r.tiles[&T0]
        .lines
        .iter()
        .filter(|l| l.kind == ObstacleKind::Wall)
        .collect();
    assert_eq!(walls.len(), 1);
    assert_eq!(walls[0].points.len(), 2);
    // Half a metre before the end: the stub goes, the gate starts at the cut.
    let o = world(
        &[gate(49.5, 100.0, 1.0)],
        &[line(ObstacleKind::Fence, &[[20.0, 100.0], [50.0, 100.0]])],
    );
    ends_meet(&holds(&o), 1);
    // A closed ring with the gate at its first node.
    let o = world(
        &[gate(50.0, 100.0, 1.0)],
        &[line(
            ObstacleKind::Fence,
            &[
                [50.0, 100.0],
                [70.0, 100.0],
                [70.0, 120.0],
                [30.0, 120.0],
                [30.0, 100.0],
                [50.0, 100.0],
            ],
        )],
    );
    ends_meet(&holds(&o), 2);
}

/// The fence stored in one tile, its gate in the next one: both tiles
/// come out as they would together.
#[test]
fn a_gate_and_its_line_in_two_tiles() {
    for x in [999.0, 1000.0, 1001.0] {
        let o = world(
            &[gate(x, 500.0, 0.2)],
            &[line(
                ObstacleKind::Fence,
                &[[900.0, 500.0], [1100.0, 500.0]],
            )],
        );
        let r = holds(&o);
        ends_meet(&r, 2);
    }
    // The solid gate is found from both tiles, as one shape.
    let mut pkg = super::super::tests::empty_package();
    pkg.obstacles = Some(world(
        &[gate(999.0, 500.0, 0.2)],
        &[line(
            ObstacleKind::Fence,
            &[[900.0, 500.0], [1100.0, 500.0]],
        )],
    ));
    let w = WorldObstacles::from_package(&pkg).unwrap();
    let ids = |x: i32| -> BTreeSet<u64> {
        w.tile_index(TileKey { x, z: 0 })
            .unwrap()
            .solids()
            .iter()
            .filter(|s| s.kind == ObstacleKind::Gate)
            .map(|s| s.id)
            .collect()
    };
    assert!(!ids(0).is_empty());
    assert_eq!(ids(0), ids(1));
}

/// A line reaching two tiles away is split at the borders by the builder,
/// so its far part is resolved with the tiles round it.
#[test]
fn far_lines_are_split_for_the_store() {
    let mut o = world(
        &[gate(2500.0, 500.0, 0.2)],
        &[line(ObstacleKind::Wall, &[[900.0, 500.0], [2900.0, 500.0]])],
    );
    let st = open_barriers(&mut o, SIZE);
    assert_eq!(st.gates_set, 1);
    assert_eq!(barriers_in_barriers(&o), vec![]);
    let len: f32 = o
        .tiles
        .values()
        .flat_map(|t| &t.lines)
        .map(|l| l.points[l.points.len() - 1][0] - l.points[0][0])
        .sum();
    assert_eq!(len, 1997.0);
    assert_eq!(as_read(&o), o);
}

/// A gate mapped as a node and as a way is one gate, as wide as the way,
/// and the fence the way lies on is open there.
#[test]
fn a_gate_mapped_twice_is_one() {
    for node in [48.0, 50.0, 52.0] {
        let o = world(
            &[gate(node, 100.0, 0.9)],
            &[
                line(ObstacleKind::Fence, &[[20.0, 100.0], [90.0, 100.0]]),
                line(ObstacleKind::GateLine, &[[48.0, 100.0], [52.0, 100.0]]),
            ],
        );
        let r = holds(&o);
        let t = &r.tiles[&T0];
        assert!(t.lines.iter().all(|l| l.kind == ObstacleKind::Fence));
        assert_eq!(t.points.len(), 1);
        assert_eq!(t.points[0].pos, [50.0, 100.0]);
        assert_eq!(t.points[0].width_m, 4.0);
        ends_meet(&r, 2);
    }
    // Without a node the way takes its part of the fence.
    let o = world(
        &[],
        &[
            line(ObstacleKind::Fence, &[[20.0, 100.0], [90.0, 100.0]]),
            line(ObstacleKind::GateLine, &[[48.0, 100.0], [52.0, 100.0]]),
        ],
    );
    let r = holds(&o);
    assert_eq!(r.tiles[&T0].lines.len(), 3);
}

/// Two gates in one opening: side by side they share it, on the same spot
/// one is left.
#[test]
fn gates_beside_each_other() {
    let fence = line(ObstacleKind::Fence, &[[20.0, 100.0], [90.0, 100.0]]);
    let two = |x: f32, kind| {
        world(
            &[
                gate(50.0, 100.0, 0.0),
                PointObstacle {
                    kind,
                    ..gate(x, 100.0, 0.0)
                },
            ],
            std::slice::from_ref(&fence),
        )
    };
    let r = holds(&two(52.0, ObstacleKind::Gate));
    let t = &r.tiles[&T0];
    assert_eq!(t.points.len(), 2);
    assert!(t.points.iter().all(|p| (p.width_m - 2.0).abs() < 0.01));
    assert_eq!(t.lines.len(), 2);
    let r = holds(&two(50.4, ObstacleKind::Gate));
    assert_eq!(r.tiles[&T0].points.len(), 1);
    // A stile beside a gate keeps its size, the gate takes the rest.
    let r = holds(&two(52.0, ObstacleKind::CycleBarrier));
    let w: Vec<f32> = r.tiles[&T0].points.iter().map(|p| p.width_m).collect();
    assert!(
        (w[0] - 1.9).abs() < 0.01 && (w[1] - 2.1).abs() < 0.01,
        "{w:?}"
    );
}

/// A garden gate right beside a drive gate mapped as a way (Tenerife,
/// 28.39382, -16.35939): it ends where the way begins.
#[test]
fn a_gate_beside_a_gate_way() {
    let o = world(
        &[gate(47.3, 100.0, 0.4), gate(53.0, 100.0, 0.4)],
        &[
            line(ObstacleKind::Wall, &[[20.0, 100.0], [48.0, 100.0]]),
            line(ObstacleKind::GateLine, &[[48.0, 100.0], [52.0, 100.0]]),
            line(ObstacleKind::Wall, &[[52.0, 100.0], [90.0, 100.0]]),
        ],
    );
    let r = holds(&o);
    let at: Vec<_> = r.tiles[&T0]
        .points
        .iter()
        .map(|p| (p.pos[0], p.width_m))
        .collect();
    assert_eq!(at, vec![(50.0, 4.0), (53.0, 2.0)]);
}

/// A gate mapped at the wall's end on a path's edge (Vaduz castle,
/// 47.13860, 9.52454): it closes the path up to the wall across it, and
/// both walls keep their length.
#[test]
fn a_gate_at_a_paths_edge_closes_the_path() {
    // As stored there: the path 1.8 m wide, the walls' ends 1.97 m apart.
    let walls = [
        line(ObstacleKind::Wall, &[[20.0, 100.0], [50.0, 100.0]]),
        line(ObstacleKind::Wall, &[[51.97, 100.0], [90.0, 100.0]]),
    ];
    let road = PointObstacle {
        flags: ROAD_BARRIER | ON_ROAD,
        width_m: 1.8,
        ..gate(50.1, 100.0, 0.3)
    };
    let r = holds(&world(&[road], &walls));
    let t = &r.tiles[&T0];
    assert_eq!(t.lines, walls);
    assert!((t.points[0].width_m - 1.97).abs() < 0.01);
    ends_meet(&r, 2);
    // Off the road it opens the wall it stands in, as everywhere.
    let r = holds(&world(&[gate(50.1, 100.0, 0.3)], &walls));
    assert_eq!(r.tiles[&T0].lines.len(), 2);
    assert_ne!(r.tiles[&T0].lines[0], walls[0]);
}

/// Gates on a road hung between the fence's ends there (Karlsruhe): a gate
/// and a lift gate 1 m apart in one gap are one (49.10298, 8.43472), and
/// one that would stand in the garden gates beside it goes (49.01631,
/// 8.32633) – theirs open the fence.
#[test]
fn road_gates_in_one_gap_are_one() {
    let road = |x: f32, kind| PointObstacle {
        kind,
        flags: ROAD_BARRIER | ON_ROAD,
        width_m: 3.5,
        ..gate(x, 100.0, 0.3)
    };
    let fences = [
        line(ObstacleKind::Fence, &[[20.0, 100.0], [48.0, 100.0]]),
        line(ObstacleKind::Fence, &[[51.9, 100.0], [90.0, 100.0]]),
    ];
    let o = world(
        &[
            road(50.4, ObstacleKind::LiftGate),
            road(49.6, ObstacleKind::Gate),
        ],
        &fences,
    );
    let r = holds(&o);
    let t = &r.tiles[&T0];
    assert_eq!(t.points.len(), 1);
    assert_eq!(t.points[0].kind, ObstacleKind::Gate);
    assert_eq!(t.lines, fences);
    let side = |x: f32| PointObstacle {
        flags: ROAD_BARRIER,
        ..gate(x, 100.0, 0.3)
    };
    let o = world(
        &[road(50.0, ObstacleKind::Gate), side(47.8), side(52.1)],
        &fences,
    );
    let r = holds(&o);
    let x: Vec<f32> = r.tiles[&T0].points.iter().map(|p| p.pos[0]).collect();
    assert_eq!(x.len(), 2, "{x:?}");
    assert!(x[0] < 49.0 && x[1] > 51.0, "{x:?}");
}

/// Two lines on the same nodes, or within 0.3 m side by side, are one: the
/// wall before the hedge before the fence; a hedge behind a fence at its
/// own distance, lines that meet or cross and kerbs stay.
#[test]
fn lines_on_each_other_are_one() {
    use ObstacleKind::*;
    let kinds = |r: &Obstacles| -> Vec<ObstacleKind> {
        r.tiles[&T0].lines.iter().map(|l| l.kind).collect()
    };
    for (a, b, stays) in [
        (Fence, Wall, Wall),
        (Wall, Hedge, Wall),
        (Hedge, Fence, Hedge),
        (Fence, GuardRail, GuardRail),
    ] {
        for off in [0.0, 0.25] {
            let o = world(
                &[],
                &[
                    line(a, &[[20.0, 100.0], [60.0, 100.0]]),
                    line(b, &[[20.0, 100.0 + off], [60.0, 100.0 + off]]),
                ],
            );
            assert_eq!(barriers_in_barriers(&o).len(), 1);
            assert_eq!(kinds(&holds(&o)), vec![stays]);
        }
    }
    // A shared stretch only.
    let o = world(
        &[],
        &[
            line(Fence, &[[20.0, 100.0], [40.0, 100.0], [60.0, 100.0]]),
            line(Wall, &[[60.0, 100.0], [40.0, 100.0], [40.0, 130.0]]),
        ],
    );
    let r = holds(&o);
    assert_eq!(
        r.tiles[&T0].lines[0].points,
        vec![[20.0, 100.0], [40.0, 100.0]]
    );
    // Two gardens' fences share a side: it is drawn once.
    let o = world(
        &[],
        &[
            line(
                Fence,
                &[
                    [0.0, 0.0],
                    [20.0, 0.0],
                    [20.0, 20.0],
                    [0.0, 20.0],
                    [0.0, 0.0],
                ],
            ),
            line(
                Fence,
                &[
                    [20.0, 0.0],
                    [50.0, 0.0],
                    [50.0, 20.0],
                    [20.0, 20.0],
                    [20.0, 0.0],
                ],
            ),
        ],
    );
    let r = holds(&o);
    let total: f64 = r.tiles[&T0]
        .lines
        .iter()
        .flat_map(|l| l.points.windows(2))
        .map(|w| dist(wide(w[0]), wide(w[1])))
        .sum();
    assert_eq!(total, 160.0);
    // Real neighbours stay as they are.
    for lines in [
        [
            line(Fence, &[[20.0, 100.0], [60.0, 100.0]]),
            line(Hedge, &[[20.0, 100.8], [60.0, 100.8]]),
        ],
        [
            line(Fence, &[[20.0, 100.0], [60.0, 100.0]]),
            line(Wall, &[[60.0, 100.0], [90.0, 100.0]]),
        ],
        [
            line(Fence, &[[20.0, 100.0], [60.0, 100.0]]),
            line(Wall, &[[40.0, 80.0], [40.0, 120.0]]),
        ],
        [
            line(Kerb, &[[20.0, 100.0], [60.0, 100.0]]),
            line(Wall, &[[20.0, 100.0], [60.0, 100.0]]),
        ],
    ] {
        let o = world(&[], &lines);
        assert_eq!(holds(&o), o);
        assert!(matches!(resolved_tile(&o, T0), Some(Cow::Borrowed(_))));
    }
}

/// A gate on a road is hidden by default and never solid: its fence is
/// open there without it, and when it is drawn it reaches from the one
/// cut end to the other.
#[test]
fn a_hidden_road_gate_leaves_the_line_open() {
    let mut p = gate(50.0, 100.0, 1.2);
    p.flags = ROAD_BARRIER | ON_ROAD;
    p.width_m = 4.0;
    // As the builder cuts the fence at the 4 m road, askew to it.
    let o = world(
        &[p],
        &[
            line(ObstacleKind::Fence, &[[20.0, 100.0], [47.8, 100.0]]),
            line(ObstacleKind::Fence, &[[52.4, 100.0], [90.0, 100.0]]),
        ],
    );
    let r = holds(&o);
    ends_meet(&r, 2);
    assert_eq!(r.tiles[&T0].lines, o.tiles[&T0].lines);
    let q = r.tiles[&T0].points[0];
    assert!(q.road_barrier() && !q.solid());
    // Beside the road (within 2 m): hidden too, the fence open.
    p.flags = ROAD_BARRIER;
    p.width_m = 0.0;
    let fence = line(ObstacleKind::Fence, &[[20.0, 100.0], [90.0, 100.0]]);
    let mut pkg = super::super::tests::empty_package();
    pkg.obstacles = Some(world(&[p], std::slice::from_ref(&fence)));
    holds(pkg.obstacles.as_ref().unwrap());
    let i = WorldObstacles::from_package(&pkg)
        .unwrap()
        .tile_index(T0)
        .unwrap();
    let mut hit = Vec::new();
    i.query([49.0, 99.0], [51.0, 101.0], &mut hit);
    let hit: Vec<_> = hit
        .iter()
        .filter(|s| {
            let (lo, hi) = s.bounds();
            hi[0] > 48.6 && lo[0] < 51.4
        })
        .collect();
    assert!(hit.is_empty(), "a rider rides through: {hit:?}");
}

/// Many made-up places: whatever is mapped, no barrier stands in another
/// one, and reading twice changes nothing.
#[test]
fn made_up_worlds_hold_the_rule() {
    let mut seed = 7u64;
    let mut rnd = move || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((seed >> 33) % 100_000) as f32 / 100_000.0
    };
    let kinds = [
        ObstacleKind::Fence,
        ObstacleKind::Wall,
        ObstacleKind::Hedge,
        ObstacleKind::GuardRail,
        ObstacleKind::GateLine,
    ];
    for _ in 0..4000 {
        // Nodes round a tile corner, lines and gates on them.
        let nodes: Vec<[f32; 2]> = (0..7)
            .map(|_| [980.0 + 40.0 * rnd(), 980.0 + 40.0 * rnd()])
            .collect();
        let pick = |r: f32| nodes[(r * 6.99) as usize];
        let lines: Vec<LineObstacle> = (0..4)
            .map(|_| {
                let mut p: Vec<[f32; 2]> = (0..4).map(|_| pick(rnd())).collect();
                p.dedup();
                if p.len() < 2 {
                    p = vec![nodes[0], nodes[1]];
                }
                line(kinds[(rnd() * 4.99) as usize], &p)
            })
            .collect();
        // Gates on the nodes or a little beside them, some on a road.
        let points: Vec<PointObstacle> = (0..4)
            .map(|_| {
                let p = pick(rnd());
                let off = if rnd() < 0.5 { 4.0 } else { 0.0 };
                let g = gate(
                    p[0] + off * (rnd() - 0.5),
                    p[1] + off * (rnd() - 0.5),
                    3.0 * rnd(),
                );
                let kind = if rnd() < 0.3 {
                    ObstacleKind::LiftGate
                } else {
                    ObstacleKind::Gate
                };
                match (rnd() * 4.0) as u8 {
                    0 => PointObstacle {
                        kind,
                        flags: ROAD_BARRIER | ON_ROAD,
                        width_m: 1.8 + 3.0 * rnd(),
                        ..g
                    },
                    1 => PointObstacle {
                        kind,
                        flags: ROAD_BARRIER,
                        ..g
                    },
                    _ => PointObstacle { kind, ..g },
                }
            })
            .collect();
        let o = world(&points, &lines);
        let r = as_read(&o);
        assert_eq!(barriers_in_barriers(&r), vec![], "{o:?}\n{r:?}");
        // The builder stores what the readers make of it.
        let mut built = o.clone();
        open_barriers(&mut built, SIZE);
        assert_eq!(built.tiles, r.tiles, "{o:?}");
        let again = as_read(&r);
        for (k, t) in &r.tiles {
            assert_eq!(t.points, again.tiles[k].points, "{o:?}");
        }
    }
}
