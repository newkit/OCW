use std::collections::BTreeMap;

use ocw_world::buildings::{Building, BuildingKind, Roof};
use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::obstacles::{
    LineObstacle, ON_ROAD, ObstacleKind, Obstacles, PointObstacle, ROAD_BARRIER,
};
use ocw_world::passages::fixture::{AT, LOWER_Y, Shape, world as cutting};
use ocw_world::road_clear::Source;

use super::*;

const KEY: TileKey = TileKey { x: 0, z: 0 };
/// Half the street's carriageway in the fixture (m).
const HALF: f64 = 2.5;

/// A point of the street: `along` from the crossing, `right` of its axis.
fn street(s: &Shape, along: f64, right: f64) -> [f32; 2] {
    let d = s.dir();
    [
        (AT[0] + d[0] * along - d[1] * right) as f32,
        (AT[1] + d[1] * along + d[0] * right) as f32,
    ]
}

/// The fixture with its cutting's floor wide enough that the ground's 5 m
/// grid keeps off the street.
fn world(s: &Shape) -> WorldPackage {
    let mut pkg = cutting(s);
    let lines: Vec<Vec<[f64; 2]>> = pkg
        .graph
        .as_deref()
        .expect("roads")
        .edges
        .iter()
        .take(ocw_world::passages::fixture::BEHIND + 1)
        .map(|e| e.points.clone())
        .collect();
    let n = pkg.samples as usize;
    let t = pkg.tiles.get_mut(&KEY).expect("the tile");
    for (i, h) in t.heights.iter_mut().enumerate() {
        let p = [(i % n) as f64 * 5.0, (i / n) as f64 * 5.0];
        let near = lines
            .iter()
            .flat_map(|l| l.windows(2))
            .any(|w| ocw_world::obstacles::segment_distance(p, w[0], w[1]) < 12.0);
        if near {
            *h = LOWER_Y as f32 - 0.08;
        }
    }
    pkg
}

/// The places found per class.
fn found(pkg: &WorldPackage) -> BTreeMap<&'static str, usize> {
    let mut n = BTreeMap::new();
    for f in measure_clear(pkg, None).findings {
        *n.entry(f.key).or_default() += 1;
    }
    n
}

fn obstacles(pkg: &mut WorldPackage) -> &mut ocw_world::obstacles::TileObstacles {
    pkg.obstacles
        .insert(Obstacles::new(1000.0))
        .tiles
        .entry(KEY)
        .or_default()
}

fn wall(pkg: &mut WorldPackage, kind: ObstacleKind, points: Vec<[f32; 2]>) {
    obstacles(pkg).lines.push(LineObstacle {
        kind,
        flags: 0,
        height_m: 4.0,
        points,
    });
}

fn post(kind: ObstacleKind, flags: u8, pos: [f32; 2]) -> PointObstacle {
    PointObstacle {
        kind,
        flags,
        pos,
        angle: 0.0,
        width_m: 0.0,
        height_m: 1.0,
    }
}

/// The hits of a mesh on the fixture's roads.
fn hits(pkg: &WorldPackage, m: &MeshArrays) -> usize {
    let pj = PackageJunctions::new(pkg);
    let t = super::super::tile_roads(pkg, pj.as_ref(), KEY);
    let g = pkg.graph.as_deref().expect("roads");
    let tunnels = tunnel_roads(g, &[ocw_world::passages::fixture::UNDER as u32]);
    let near = Near(vec![&t.index, &tunnels]);
    let p = Profile::new(&near, pkg.graph.as_deref());
    let mut out = Vec::new();
    p.mesh(m, Vec3::ZERO, FOOT_M, &mut out);
    out.len()
}

/// An upright board `w` wide across the street at `along`, its middle
/// `right` of the axis, from `lo` to `hi` above the street.
fn board(s: &Shape, along: f64, right: f64, w: f64, lo: f32, hi: f32) -> MeshArrays {
    let (a, b) = (
        street(s, along, right - w / 2.0),
        street(s, along, right + w / 2.0),
    );
    let y = LOWER_Y as f32;
    MeshArrays {
        positions: vec![
            [a[0], y + lo, a[1]],
            [b[0], y + lo, b[1]],
            [b[0], y + hi, b[1]],
            [a[0], y + hi, a[1]],
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    }
}

/// The place of the user's picture (Santa Cruz de Tenerife, 2026-12-24),
/// made up: a street in a bend under a road, a wall as high as the deck on
/// the right half of its carriageway. Found, with the way it stands on;
/// the same wall beside the carriageway, and no wall at all, are free.
#[test]
fn a_wall_on_half_the_road_under_a_bridge_is_found_and_a_free_road_is_not() {
    for s in [
        Shape::default(),
        Shape {
            tunnel: None,
            bend_deg: 20.0,
            ..Shape::default()
        },
    ] {
        let free = world(&s);
        assert_eq!(found(&free), BTreeMap::new(), "{s:?}");
        let mut half = free.clone();
        let line = |r: f64| vec![street(&s, -7.0, r), street(&s, 7.0, r)];
        wall(&mut half, ObstacleKind::Wall, line(1.0));
        let r = measure_clear(&half, None);
        assert!(!r.findings.is_empty(), "{s:?}");
        for f in &r.findings {
            assert_eq!(f.key, LINE, "{}", f.note);
            assert!(f.note.contains("wall"), "{}", f.note);
            let e = f.other.and_then(Who::edge).expect("a way");
            assert!(e <= ocw_world::passages::fixture::BEHIND, "{e}");
        }
        let mut beside = free.clone();
        wall(&mut beside, ObstacleKind::Wall, line(HALF + 0.6));
        assert_eq!(found(&beside), BTreeMap::new(), "{s:?}");
    }
}

#[test]
fn a_post_on_the_road_is_found_but_no_mapped_barrier() {
    let s = Shape::default();
    let mut pkg = world(&s);
    let o = obstacles(&mut pkg);
    o.points.push(post(
        ObstacleKind::Bollard,
        ROAD_BARRIER,
        street(&s, 40.0, 0.0),
    ));
    assert_eq!(found(&pkg), BTreeMap::new());
    obstacles(&mut pkg)
        .points
        .push(post(ObstacleKind::Post, 0, street(&s, 30.0, 0.5)));
    assert_eq!(found(&pkg), BTreeMap::from([(POST, 1)]));
}

/// A gate on its own way opens the fence across it (12B *Rule: no fence in
/// a fence*): neither is in the way. A fence without one is found, and a
/// gate that is no road barrier is found as a gate, not as the fence whose
/// opening it hangs in.
#[test]
fn a_gate_on_its_way_opens_the_fence_and_is_not_in_the_way() {
    let s = Shape::default();
    let free = world(&s);
    let mut fence = free.clone();
    let across = vec![street(&s, 40.0, -9.0), street(&s, 40.0, 9.0)];
    wall(&mut fence, ObstacleKind::Fence, across);
    let of = found(&fence);
    assert!(of.len() == 1 && of.contains_key(LINE), "{of:?}");
    let gate = |flags| {
        let mut pkg = fence.clone();
        let mut g = post(ObstacleKind::Gate, flags, street(&s, 40.0, 0.0));
        g.width_m = 2.0 * HALF as f32 + 1.0;
        obstacles(&mut pkg).points.push(g);
        pkg
    };
    assert_eq!(found(&gate(ROAD_BARRIER | ON_ROAD)), BTreeMap::new());
    let r = measure_clear(&gate(0), None);
    assert!(!r.findings.is_empty());
    for f in &r.findings {
        assert_eq!(f.key, POST, "{}", f.note);
        assert!(f.note.starts_with("gate "), "{}", f.note);
    }
}

#[test]
fn terrain_standing_on_the_road_is_found() {
    let s = Shape::default();
    let pkg = world(&s);
    let at = street(&s, 40.0, 0.0);
    let n = pkg.samples as usize;
    let (i, k) = (
        (at[0] / 5.0).round() as usize,
        (at[1] / 5.0).round() as usize,
    );
    // Ground a few centimetres up covers the road as well as a heap does.
    for up in [0.16, 1.5] {
        let mut pkg = pkg.clone();
        pkg.tiles.get_mut(&KEY).expect("the tile").heights[k * n + i] += up;
        assert_eq!(found(&pkg), BTreeMap::from([(TERRAIN, 1)]), "{up}");
    }
}

#[test]
fn water_over_the_road_is_found() {
    let s = Shape::default();
    let mut pkg = world(&s);
    let n = pkg.samples;
    let flood = |level: f64| LandUse {
        cells: 200,
        tiles: BTreeMap::from([(
            KEY,
            LandUseTile {
                classes: vec![LandClass::Water; 200 * 200],
                water: (0..n * n).map(|i| (i, level as f32)).collect(),
            },
        )]),
    };
    pkg.landuse = Some(flood(LOWER_Y - 0.3));
    assert_eq!(found(&pkg).get(WATER), None);
    pkg.landuse = Some(flood(LOWER_Y + 0.4));
    assert!(found(&pkg).contains_key(WATER));
}

#[test]
fn a_house_across_the_road_is_found() {
    let s = Shape::default();
    let mut pkg = world(&s);
    let house = |along: f64, right: f64| {
        let [x, z] = street(&s, along, right);
        Building {
            kind: BuildingKind::House,
            outline: vec![
                [x - 4.0, z - 4.0],
                [x + 4.0, z - 4.0],
                [x + 4.0, z + 4.0],
                [x - 4.0, z + 4.0],
            ],
            holes: vec![],
            base_y: LOWER_Y as f32 - 0.2,
            eave_y: LOWER_Y as f32 + 6.0,
            roof: Roof::Flat,
            tags: Default::default(),
            parts: Default::default(),
        }
    };
    pkg.buildings = Some(BTreeMap::from([(KEY, vec![house(45.0, 12.0)])]));
    assert_eq!(found(&pkg).get(BUILDING), None);
    pkg.buildings = Some(BTreeMap::from([(KEY, vec![house(45.0, 3.0)])]));
    assert_eq!(found(&pkg).get(BUILDING), Some(&1));
}

/// What bridges, tunnels, lamps and the road dress draw goes through the
/// same test: a board standing in the profile, however narrow it leaves the
/// way, counts; one beside the carriageway, one over the headroom and the
/// step of a verge do not.
#[test]
fn a_board_in_the_profile_is_found_and_one_beside_or_over_it_is_not() {
    let s = Shape::default();
    let pkg = world(&s);
    assert!(hits(&pkg, &board(&s, 30.0, 1.5, 1.0, 0.0, 3.0)) > 0);
    assert!(hits(&pkg, &board(&s, 0.0, 0.0, 0.4, 0.0, 3.0)) > 0);
    // Hanging from above into the headroom (4.5 m), and higher.
    assert!(hits(&pkg, &board(&s, 30.0, 0.0, 5.0, 4.0, 6.0)) > 0);
    assert_eq!(hits(&pkg, &board(&s, 30.0, 0.0, 5.0, 4.7, 6.0)), 0);
    assert_eq!(hits(&pkg, &board(&s, 30.0, HALF + 0.7, 1.0, 0.0, 3.0)), 0);
    assert_eq!(hits(&pkg, &board(&s, 30.0, 0.0, 5.0, 0.0, 0.1)), 0);
}

#[test]
fn a_stored_trunk_on_the_road_is_found() {
    let s = Shape::default();
    let mut pkg = world(&s);
    let side = ocw_world::trees::cells_per_side(pkg.tile_size_m);
    let dir = s.dir();
    let trunks = |c: &[u8]| ocw_world::trees::trunks_from_cells(KEY, 1000.0, c);
    // A cell whose tree stands on the open street, and one far from every
    // road.
    let mut on = None;
    for i in 0..side * side {
        let mut cells = vec![0; side * side];
        cells[i] = LandClass::Forest.code() + 1;
        let p = trunks(&cells)[0].0;
        let d = [p[0] - AT[0], p[1] - AT[1]];
        let along = d[0] * dir[0] + d[1] * dir[1];
        let right = d[1] * dir[0] - d[0] * dir[1];
        if (15.0..75.0).contains(&along.abs()) && right.abs() < HALF - 0.5 {
            on = Some(cells);
            break;
        }
    }
    let mut far = vec![0; side * side];
    far[0] = LandClass::Forest.code() + 1;
    obstacles(&mut pkg).set_tree_cells(&far);
    assert_eq!(found(&pkg), BTreeMap::new());
    obstacles(&mut pkg).set_tree_cells(&on.expect("a tree of the grid on the street"));
    assert_eq!(found(&pkg), BTreeMap::from([(PLANT, 1)]));
}

#[test]
fn a_parked_car_on_the_road_is_measured() {
    let s = Shape::default();
    let pkg = world(&s);
    let pj = PackageJunctions::new(&pkg);
    let t = super::super::tile_roads(&pkg, pj.as_ref(), KEY);
    let g = pkg.graph.as_deref().expect("roads");
    let tunnels = tunnel_roads(g, &[ocw_world::passages::fixture::UNDER as u32]);
    let near = Near(vec![&t.index, &tunnels]);
    let p = Profile::new(&near, pkg.graph.as_deref());
    let over = |right: f64| {
        let [x, z] = street(&s, 40.0, right);
        let car = ParkedCar {
            id: 1,
            class: ocw_sim::traffic::rules::VehicleClass::Car,
            look: 0,
            pos: [f64::from(x), LOWER_Y, f64::from(z)],
            stand: ocw_sim::traffic::stand::Stand {
                along: 0.0,
                across: 0.0,
            },
            heading: s.dir(),
            half: [2.2, 0.9],
            edge: Some(0),
            lateral: right,
        };
        let mut out = Vec::new();
        vehicle(&p, &car, &mut out);
        out.len()
    };
    assert!(over(1.8) > 0);
    assert_eq!(over(HALF + 1.0), 0);
}

/// CG-3 near Llorts, Andorra (2026-12-24), made up: a main road and a
/// cycleway 0.55 m lower, mapped so close that their widths overlap. Both
/// are drawn narrower and the wall stands between them, its top flush with
/// the asphalt: on neither road as drawn, but in the width of the road.
/// The same ways with room between them, or at one height, are free.
#[test]
fn a_wall_in_the_room_a_road_was_narrowed_by_is_found() {
    use ocw_world::junction::ledge::fixture::{Shape as Ways, world};
    let close = Ways {
        up_m: 0.55,
        apart_m: 4.07,
        upper: (RoadClass::Primary, 7.5),
        lower: (RoadClass::Cycleway, 2.5),
        twin: false,
    };
    let of = |s: &Ways| -> Vec<RuleFinding> {
        let mut f = measure_clear(&world(s), None).findings;
        f.retain(|f| f.key == NARROWED);
        f
    };
    let f = of(&close);
    assert!(!f.is_empty());
    // 160 m beside each other at the full step, the wall 0.3 m thick.
    let area: f32 = f.iter().map(|f| f.value).sum();
    assert!((20.0..=250.0).contains(&area), "{area} m²: {f:?}");
    assert!(f.iter().all(|f| f.other.and_then(Who::edge).is_some()));
    for free in [
        Ways {
            apart_m: 12.0,
            ..close
        },
        Ways { up_m: 0.0, ..close },
    ] {
        assert!(of(&free).is_empty(), "{free:?}: {:?}", of(&free));
    }
}

/// The upper end of the Steg tunnel (Liechtenstein, 2026-12-24), made up:
/// a tree stands inside the tube, and a post between its wall and the
/// road. `plants-check` leaves a tube's road out; the check does not, from
/// wall to wall. Neither counts beside the tube or on the hill over it.
#[test]
fn a_tree_and_a_post_inside_a_tunnel_are_found() {
    use ocw_world::tunnels::SectionKind;
    let shape = |angle_deg: f64| Shape {
        angle_deg,
        tunnel: Some(SectionKind::Box),
        ..Shape::default()
    };
    // What stands in the tube, by its name, without the verge's own tufts.
    let inside = |pkg: &WorldPackage, what: &str| {
        let f = measure_clear(pkg, None).findings;
        f.iter()
            .filter(|f| f.key == IN_TUNNEL && f.note.contains(what))
            .count()
    };
    let free = world(&shape(60.0));
    assert_eq!(
        inside(&free, "post") + inside(&free, Source::StoredTrunk.label()),
        0
    );
    let with_post = |right: f64| {
        let mut pkg = free.clone();
        let at = street(&shape(60.0), 0.0, right);
        obstacles(&mut pkg)
            .points
            .push(post(ObstacleKind::Bollard, 0, at));
        inside(&pkg, "post")
    };
    assert_eq!(with_post(HALF + 0.5), 1);
    assert_eq!(with_post(HALF + 3.0), 0);

    // A tree of the grid standing in the tube, for some street through it.
    let side = ocw_world::trees::cells_per_side(1000.0);
    let tree = (3..15).find_map(|k| {
        let s = shape(f64::from(k) * 10.0);
        let dir = s.dir();
        (0..side * side).find_map(|i| {
            let mut cells = vec![0; side * side];
            cells[i] = LandClass::Forest.code() + 1;
            let p = ocw_world::trees::trunks_from_cells(KEY, 1000.0, &cells)[0].0;
            let d = [p[0] - AT[0], p[1] - AT[1]];
            let along = d[0] * dir[0] + d[1] * dir[1];
            let right = d[1] * dir[0] - d[0] * dir[1];
            (along.abs() < 6.0 && right.abs() < HALF).then_some((s, cells))
        })
    });
    let (s, cells) = tree.expect("a tree of the grid in the tube");
    let mut pkg = world(&s);
    obstacles(&mut pkg).set_tree_cells(&cells);
    assert_eq!(inside(&pkg, Source::StoredTrunk.label()), 1);

    // By height: a trunk on the hill over the roof, one beside the wall.
    let g = pkg.graph.as_deref().expect("roads");
    let edges = [ocw_world::passages::fixture::UNDER as u32];
    let (_, structures) = crate::passages::tunnel_structures(&pkg, None, &edges);
    let tubes = Tubes::new(
        edges.into_iter().zip(&structures).collect(),
        Default::default(),
    );
    let at = |right: f64, up: f64| {
        let [x, z] = street(&s, 0.0, right);
        let foot = [f64::from(x), LOWER_Y + up, f64::from(z)];
        tubes.holds(foot, 12.0, &|_, _| 0.3).is_some()
    };
    let wall = g.edges[edges[0] as usize].width_m / 2.0 + 1.0;
    assert!(at(0.0, 0.0) && at(wall - 0.1, 0.0) && at(0.0, -3.0));
    assert!(!at(0.0, 5.5) && !at(wall + 0.5, 0.0) && !at(0.0, -13.0));
}

/// What lies on the road under a roof is settled; what is higher is cut out
/// of the ground when drawn, in a box as in a tube, or is the hill over the
/// roof. An open road is settled at any height.
#[test]
fn the_ground_is_settled_on_a_tunnels_floor_but_not_over_it() {
    use ocw_world::tunnels::SectionKind;
    let settled = |kind: SectionKind, up: f64| {
        let shape = Shape {
            tunnel: Some(kind),
            ..Shape::default()
        };
        let mut pkg = world(&shape);
        let tile = pkg.tiles.get_mut(&KEY).expect("the tile");
        tile.heights.fill((LOWER_Y + up) as f32);
        let [x, z] = street(&shape, 0.0, 0.0).map(f64::from);
        let buried = crate::road_rules::drawn::buried(&pkg, None, 0.05, true)
            .iter()
            .any(|p| (p[0] - x).hypot(p[2] - z) < 0.4 && (p[1] - LOWER_Y).abs() < 0.5);
        // What is left where it is does not lie on the road as drawn.
        let on_road = |f: &RuleFinding| f.key == TERRAIN && (f.at[0] - x).hypot(f.at[2] - z) < 2.0;
        let lies = measure_clear(&pkg, None).findings.iter().any(on_road);
        assert!(buried || !lies, "{kind:?} {up}");
        buried
    };
    for up in [0.1, 0.6, 6.0] {
        assert!(settled(SectionKind::Open, up));
        for kind in [SectionKind::Box, SectionKind::Bored] {
            assert_eq!(settled(kind, up), up < 0.5, "{kind:?} {up}");
        }
    }
}

/// In front of a portal the ground over the road is cut away between the
/// walls there: it is not dug down to the road, or the tube behind the
/// portal comes out of the hill.
#[test]
fn the_ground_cut_away_before_a_portal_is_not_settled() {
    use ocw_world::tunnels::SectionKind;
    let buried = |tunnel: Option<SectionKind>| {
        let shape = Shape {
            tunnel,
            ..Shape::default()
        };
        let mut pkg = world(&shape);
        let tile = pkg.tiles.get_mut(&KEY).expect("the tile");
        tile.heights.fill((LOWER_Y + 2.0) as f32);
        // The tunnel begins 8 m before the crossing.
        let [x, z] = street(&shape, -11.0, 0.0).map(f64::from);
        crate::road_rules::drawn::buried(&pkg, None, 0.05, true)
            .iter()
            .any(|p| (p[0] - x).hypot(p[2] - z) < 0.4 && (p[1] - LOWER_Y).abs() < 0.5)
    };
    assert!(buried(None));
    assert!(!buried(Some(SectionKind::Bored)) && !buried(Some(SectionKind::Box)));
}

/// Nothing of a tunnel's road counts as open where the tunnel bends: the
/// hill over its outer side was dug down to the road (Andorra, 2026-12-26:
/// 450 m deep, way 124673943 at -5750, 1890).
#[test]
fn a_bend_inside_a_tunnel_is_under_its_roof() {
    use ocw_world::passages::fixture::UNDER;
    use ocw_world::tunnels::{Section, SectionKind, TunnelSections};
    for kind in [
        SectionKind::Bored,
        SectionKind::Box,
        SectionKind::Gallery { hill_right: true },
    ] {
        let mut pkg = world(&Shape::default());
        let mut g = pkg.graph.as_deref().expect("roads").clone();
        let e = &mut g.edges[UNDER];
        let (a, b) = (e.points[0], *e.points.last().expect("points"));
        let d = [b[0] - a[0], b[1] - a[1]];
        // A bend of about 50 degrees in the middle.
        let mid = [
            (a[0] + b[0]) / 2.0 - d[1] * 0.25,
            (a[1] + b[1]) / 2.0 + d[0] * 0.25,
        ];
        e.points = vec![a, mid, b];
        let section = Section {
            from: 0.0,
            to: 100.0,
            kind,
        };
        pkg.look.tunnels = Some(TunnelSections {
            edges: [(e.id.0, vec![section])].into(),
        });
        pkg.graph = Some(std::sync::Arc::new(g));
        let near = |p: [f64; 3]| (p[0] - mid[0]).hypot(p[2] - mid[1]) < 3.0;
        let l = crate::road_rules::drawn::in_and_out(&pkg, None, &|p, _| {
            near(p) && (p[1] - LOWER_Y).abs() < 0.5
        });
        assert!(l.len() > 50);
        assert!(l.iter().all(|(_, roof)| *roof == Some(kind)), "{kind:?}");
    }
}

/// The road before a tube's portal is open road, also where the tunnel goes
/// on in the open there as an edge of its own (Andorra, 2026-12-26: way
/// 124674263, 12 m² of ground on it).
#[test]
fn the_road_before_a_portal_is_open_up_to_it() {
    use ocw_world::passages::fixture::BEFORE;
    use ocw_world::tunnels::SectionKind;
    let shape = Shape {
        tunnel: Some(SectionKind::Bored),
        ..Shape::default()
    };
    // The tunnel begins 8 m before the crossing.
    let roofs = |also_before: bool, along: f64| {
        let mut pkg = world(&shape);
        if also_before {
            let mut g = pkg.graph.as_deref().expect("roads").clone();
            g.edges[BEFORE].tunnel = true;
            pkg.graph = Some(std::sync::Arc::new(g));
        }
        let [x, z] = street(&shape, along, 0.0).map(f64::from);
        let l = crate::road_rules::drawn::in_and_out(&pkg, None, &|p, _| {
            (p[0] - x).hypot(p[2] - z) < 0.4 && (p[1] - LOWER_Y).abs() < 0.5
        });
        l.iter().map(|x| x.1).collect::<Vec<_>>()
    };
    let bored = Some(SectionKind::Bored);
    let before = roofs(false, -9.0);
    assert!(!before.is_empty() && before.iter().all(|r| r.is_none()));
    assert!(roofs(false, -6.0).iter().all(|r| *r == bored));
    // A tube through both: no gap at their joint.
    let joint = roofs(true, -8.0);
    assert!(!joint.is_empty() && joint.iter().all(|r| *r == bored));
}

/// Tenerife's build ran out of its memory on two things here (2026-12-26):
/// one set of junctions for all tiles keeps 8 GB, and every point near a
/// tunnel was taken to know the ground under the roads, 53 million.
#[test]
fn a_sweep_in_batches_and_one_point_a_triangle_tell_the_same() {
    use crate::road_rules::drawn;
    use std::collections::BTreeSet;
    let mut pkg = world(&Shape::default());
    let tile = pkg.tiles[&KEY].clone();
    for (dx, dz) in [(1, 0), (0, 1)] {
        let key = TileKey {
            x: KEY.x + dx,
            z: KEY.z + dz,
        };
        let mut t = tile.clone();
        t.roads.clear();
        pkg.tiles.insert(key, t);
    }
    let sets = std::sync::Mutex::new(BTreeSet::new());
    let swept = |batch: usize| {
        sets.lock().expect("sets").clear();
        let l = drawn::swept_by(&pkg, None, batch, &|key, pj| {
            assert!(pj.is_some());
            sets.lock().expect("sets").insert((key.x, key.z));
            Box::new(|_, _| true)
        });
        assert_eq!(sets.lock().expect("sets").len(), 3);
        l
    };
    let whole = swept(usize::MAX);
    assert!(whole.len() > 1000 && swept(1) == whole && swept(2) == whole);

    // The checks' sweep, with ground on the lower road to find.
    for t in pkg.tiles.values_mut() {
        t.heights.fill((LOWER_Y + 1.0) as f32);
    }
    let found = |batch: usize| {
        let sweep = || super::super::Sweep::new(None, |c, pj, out| clear(&pkg, c, pj, None, out));
        let only = BTreeSet::from([KEY]);
        let one = super::super::Sweep::new(Some(&only), |c, pj, out| {
            clear(&pkg, c, pj, None, out);
        });
        // (Two in one sweep, one of them on one tile only.)
        let mut l = super::super::measure_by(&pkg, batch, &[one, sweep()]);
        let r = l.pop().expect("a report");
        assert_eq!(l[0].tiles, 1);
        let own: Vec<_> = (r.findings.iter()).filter(|f| f.tile == KEY).collect();
        assert_eq!(
            format!("{own:?}"),
            format!("{:?}", l[0].findings.iter().collect::<Vec<_>>())
        );
        assert_eq!(r.tiles, 3);
        assert!(r.findings.iter().any(|f| f.key == TERRAIN));
        format!("{:?}", r.findings)
    };
    assert_eq!(found(1), found(usize::MAX));

    let sp = pkg.spacing_m();
    let triangles = |l: &[[f64; 3]]| -> BTreeSet<(i64, i64, bool)> {
        let at = |p: &[f64; 3]| {
            let (x, z) = (p[0] / sp, p[2] / sp);
            let half = x - x.floor() + z - z.floor() > 1.0;
            (x.floor() as i64, z.floor() as i64, half)
        };
        l.iter().map(at).collect()
    };
    let (all, few) = (
        drawn::points(&pkg, &|_| true),
        drawn::touched(&pkg, None, &|_| true),
    );
    assert_eq!(triangles(&all), triangles(&few));
    assert!(few.len() * 20 < all.len(), "{} of {}", few.len(), all.len());
}

/// The earth over a tunnel's end is ground too: the sweep sees it where it
/// lies over the terrain.
#[test]
fn the_earth_over_a_portal_counts_as_ground() {
    use ocw_world::tunnels::fixture::TUNNEL;
    let pkg = crate::portal_earth::tests::pulled_down(&Default::default());
    let t = crate::portal_earth::tests::tunnel(&pkg);
    let ground = super::TileGround::new(&pkg, TileKey { x: 0, z: 0 }, None);
    let drawn = super::drawn_ground(&pkg, None, &ground, [(TUNNEL as u32, &t)].into_iter());
    let plain = |x: f64, z: f64| pkg.surface_height(x, z).unwrap();
    let over = drawn(404.0, 500.0).unwrap() - plain(404.0, 500.0);
    assert!(over > 5.0, "{over}");
    assert!((drawn(404.0, 700.0).unwrap() - plain(404.0, 700.0)).abs() < 1e-3);
}

/// A way that meets a tunnel at its end is the tunnel's own road there only:
/// further on it is another way, and the tunnel's wall may not stand on it.
#[test]
fn a_way_that_meets_a_tunnel_is_its_own_at_the_end_only() {
    let hit = |on: usize, x: f32| Hit {
        at: Vec3::new(x, 1.0, 0.0),
        up: 1.0,
        on: Who::Edge(on as _),
    };
    let line = [[0.0, 0.0], [100.0, 0.0]];
    let own = |on, x| of_its_own(&[7, 8], &line, &hit(on, x));
    assert!(own(7, 50.0) && own(8, 95.0) && own(8, -10.0));
    assert!(!own(8, 50.0) && !own(8, 130.0) && !own(9, 0.0));
}

/// The hill over a square whose tunnels meet under it is not dug away: only
/// the tubes had a roof, and the ground was laid under the corners between
/// them (Black Forest north, 12 squares, 2026-12-30).
#[test]
fn the_hill_over_a_square_between_tunnels_stays() {
    use crate::road_rules::drawn::buried;
    use ocw_world::tunnels::fixture::square;
    use ocw_world::tunnels::hall;
    let on_square = |over: f64| {
        let pkg = square(over);
        let dug = buried(&pkg, None, 0.05, true).len();
        let found = measure_clear(&pkg, None).findings;
        let covered = found.iter().filter(|f| f.key == TERRAIN).count();
        (dug, covered)
    };
    assert_eq!(on_square(40.0), (0, 0));
    // No hill to lie under: a square in the open, laid free.
    let (dug, covered) = on_square(hall::COVER_M - 0.3);
    assert!(dug > 0 && covered > 0, "{dug} {covered}");
}
