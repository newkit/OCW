use super::*;
use crate::landuse::Area;
use crate::water::WaterBodies;
use crate::water::network::{Basin, Channel, Node};
use ocw_world::geo::UtmFrame;
use ocw_world::grid::files::{read_tile, write_tile};
use ocw_world::landuse::{LandClass, LandUse, LandUseTile};
use ocw_world::water_lines::{WaterLine, WaterLines};

const KEY: TileKey = TileKey { x: 0, z: 0 };

fn earth() -> WorldPackage {
    let mut pkg = WorldPackage {
        name: "test".into(),
        origin: (48.79, 8.42),
        tile_size_m: 1000.,
        samples: 201,
        tiles: BTreeMap::from([(
            KEY,
            Tile {
                key: KEY,
                heights: (0..201 * 201)
                    .map(|i| 400. - (i % 201) as f32 * 0.1)
                    .collect(),
                roads: vec![],
            },
        )]),
        graph: None,
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    pkg.set_projection(UtmFrame::around(48.79, 8.42).into());
    pkg
}

fn square(x: f64, z: f64, size: f64) -> Vec<Point> {
    vec![[x, z], [x + size, z], [x + size, z + size], [x, z + size]]
}

fn ponds(rings: Vec<Vec<Point>>) -> Plan {
    let pond = Basin {
        id: 1,
        shape: Area::new(LandClass::Water, rings),
        outer_count: 1,
        connections: vec![],
        flowing: false,
        engineered: false,
        intermittent: false,
        seasonal: None,
    }
    .pond(Some(398.), |_, _| false)
    .unwrap();
    Plan {
        ponds: vec![pond],
        streams: streams::Sources::new(&Network::default(), Default::default()),
        unsolved: 0,
        plain_ponds: BTreeMap::new(),
    }
}

fn wet_area(t: &WaterTile) -> f64 {
    t.cells
        .values()
        .flat_map(|c| &c.faces)
        .filter(|f| f.surface != Surface::Bank)
        .map(|f| {
            let [a, b, c] = f.indices.map(|i| {
                let [x, _, z] = t.vertices[i as usize].bed;
                DVec2::new(f64::from(x), f64::from(z))
            });
            0.5 * (c - a).perp_dot(b - a)
        })
        .sum()
}

#[test]
fn the_complete_pond_and_island_survive_a_verified_earth_tile_and_eviction() {
    let mut pkg = earth();
    let original = pkg.to_bytes();
    let plan = ponds(vec![square(90., 90., 20.), square(98., 98., 4.)]);
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.ponds, 1, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    // The corners of both rings are rounded, by up to a metre.
    assert!((378. ..384.).contains(&wet_area(w)), "{}", wet_area(w));
    let at = |x, z| w.sample(201, x, z).unwrap();
    assert_eq!(at(100., 100.).level, None);
    let wet = at(93., 97.);
    assert_eq!(wet.level, Some(398.));
    assert!(wet.bed < 398.);
    let frame = UtmFrame::around(48.79, 8.42);
    let mut b = write_tile(&pkg, &frame, KEY).unwrap();
    let (_, mut decoded) = read_tile(&b).unwrap();
    assert_eq!(WaterTile::of(&decoded, KEY), Some(w));
    assert!(decoded.tile_bytes() >= w.bytes() as u64);
    decoded.remove_tile_parts(KEY);
    assert!(decoded.look.water_detail.is_empty());
    assert_eq!(decoded.tile_bytes(), 0);
    *b.last_mut().unwrap() ^= 1;
    assert!(read_tile(&b).is_err());
    pkg.look.water_detail.clear();
    assert_eq!(pkg.to_bytes(), original);
}

#[test]
fn a_subcell_pond_has_a_dry_apron_and_rejects_protected_or_mixed_cells() {
    let mut pkg = earth();
    let plan = ponds(vec![square(101., 101., 2.)]);
    let water: Vec<_> = (19..=22)
        .flat_map(|k| (19..=22).map(move |i| (k * 201 + i, 398.)))
        .collect();
    pkg.landuse = Some(LandUse {
        cells: 200,
        tiles: BTreeMap::from([(
            KEY,
            LandUseTile {
                water,
                classes: vec![LandClass::Water; 40_000],
            },
        )]),
    });
    assert_eq!(plan.bake(&mut pkg, &HashSet::new()).ponds, 1);
    let t = WaterTile::of(&pkg, KEY).unwrap();
    assert_eq!(t.cells.len(), 9);
    assert!(t.cells.values().all(|c| c.replace_area));
    assert!((3.0..4.0).contains(&wet_area(t)), "{}", wet_area(t));
    assert_eq!(t.sample(201, 102., 102.).unwrap().level, Some(398.));
    assert!(t.sample(201, 96., 96.).unwrap().level.is_none());
    let saved = pkg.to_bytes();
    plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(pkg.to_bytes(), saved);
    let r = plan.bake(&mut pkg, &HashSet::from([(20, 20)]));
    assert_eq!(r.retained.get(&Skip::Protected), Some(&1));
    assert!(pkg.look.water_detail.is_empty());
    let lu = pkg.landuse.as_mut().unwrap().tiles.get_mut(&KEY).unwrap();
    lu.water[5].1 -= 2.;
    assert_eq!(
        plan.bake(&mut pkg, &HashSet::new())
            .retained
            .get(&Skip::Overlap),
        Some(&1)
    );
    assert!(pkg.look.water_detail.is_empty());
    let b = ponds(vec![square(997., 101., 4.)]).bake(&mut pkg, &HashSet::new());
    assert_eq!(b.retained.get(&Skip::Border), Some(&1));
}

fn plan_network(a: Point, b: Point) -> Network {
    let mut net = Network::default();
    for (id, point) in [(1, a), (2, b)] {
        net.nodes.insert(
            id,
            Node {
                point,
                control: None,
                incoming: if id == 1 { vec![] } else { vec![42] },
                outgoing: if id == 2 { vec![] } else { vec![42] },
            },
        );
    }
    net.channels.insert(
        42,
        Channel {
            way: 42,
            kind: "stream".into(),
            nodes: vec![1, 2],
            width_m: 2.,
            measured_width: true,
            layer: 0,
            covered: false,
            engineered: false,
            intermittent: false,
            seasonal: None,
            tidal: false,
        },
    );
    net
}

fn stream(pkg: &mut WorldPackage, a: Point, b: Point) -> Plan {
    let net = plan_network(a, b);
    let ground = |[x, _]: Point| Some(400. - x * 0.02);
    let pts = crate::profile::resample(&[a, b], crate::shore::RIBBON_STEP_M);
    pkg.look.water_lines = Some(WaterLines::from_lines(
        &[WaterLine {
            points: pts
                .into_iter()
                .map(|[x, z]| {
                    [
                        x as f32,
                        (ground([x, z]).unwrap() - crate::shore::DRAPED_BELOW_M) as f32,
                        z as f32,
                        2.,
                    ]
                })
                .collect(),
            width_m: 2.,
        }],
        1000.,
    ));
    let bodies = WaterBodies::default();
    let levels = WaterLevels::new(&bodies, 5., &ground);
    Plan::survey(&net, &levels, &ground, &|_, _, _| false)
}

#[test]
fn a_directed_channel_has_one_owner_and_retains_the_original_line_and_edges() {
    let mut pkg = earth();
    let plan = stream(&mut pkg, [100., 100.], [180., 100.]);
    let old = pkg.look.water_lines.clone();
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.spans, 16, "{report:?}");
    assert_eq!(pkg.look.water_lines, old);
    let w = WaterTile::of(&pkg, KEY).unwrap();
    assert!((wet_area(w) - 160.).abs() < 0.01);
    let flow = |x, z| {
        w.vertices
            .iter()
            .find(|v| v.bed[0] == x && v.bed[2] == z)
            .expect("channel row")
            .flow
    };
    // The undirected neighbour at either end has no velocity.
    for x in [100., 180.] {
        assert_eq!(flow(x, 100.), [0.; 2]);
    }
    let [speed, across] = flow(140., 100.);
    assert!(speed > 0.4 && across == 0.);
    let margin = flow(140., 101.);
    assert!((margin[0] - 0.35 * speed).abs() < 1e-5 && margin[1] == 0.);
    let mut previous = f32::INFINITY;
    for i in 1..80 {
        let at = w.sample(201, 100. + i as f32, 100.).unwrap();
        let y = at.level.unwrap();
        assert!(y <= previous + 1e-4);
        assert!(at.bed < y);
        previous = y;
    }
    let line = &mut pkg
        .look
        .water_lines
        .as_mut()
        .unwrap()
        .tiles
        .get_mut(&KEY)
        .unwrap()[0];
    line.points.pop();
    assert!(WaterTile::of(&pkg, KEY).is_none());
    pkg.look
        .water_lines
        .as_mut()
        .unwrap()
        .tiles
        .get_mut(&KEY)
        .unwrap()[0]
        .points
        .reverse();
    assert_eq!(plan.bake(&mut pkg, &HashSet::new()).spans, 0);
}

#[test]
fn a_slanted_run_stops_before_a_tile_border_and_a_protected_crossing() {
    let mut pkg = earth();
    let plan = stream(&mut pkg, [820., 106.2], [1025., 130.3]);
    let report = plan.bake(&mut pkg, &HashSet::from([(184, 24)]));
    assert_eq!(report.reaches, 2, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    assert!(w.vertices.iter().all(|v| v.bed[0] <= 995.));
    assert!(!w.cells.contains_key(&(24 * 200 + 184)));
    assert!(w.replaced.len() < 39);
    assert!(!w.replaced.contains(&[0, 19]));
}

#[test]
fn the_final_fit_respects_the_conformed_hillside_and_rejects_an_uphill_run() {
    let mut pkg = earth();
    let plan = stream(&mut pkg, [100., 100.], [180., 100.]);
    let tile = pkg.tiles.get_mut(&KEY).unwrap();
    // A broad 4 m lift in the blend around a road.
    for h in &mut tile.heights {
        *h += 4.;
    }
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.spans, 16, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    let at = w.sample(201, 140., 100.).unwrap();
    let h = pkg.surface_height(140., 100.).unwrap() as f32;
    assert!((h - at.level.unwrap()).abs() < 0.25);
    assert!((h - at.bed).abs() < 0.75);
    for (i, h) in pkg
        .tiles
        .get_mut(&KEY)
        .unwrap()
        .heights
        .iter_mut()
        .enumerate()
    {
        *h = 400. + (i % 201) as f32 * 0.1;
    }
    assert_eq!(
        plan.bake(&mut pkg, &HashSet::new())
            .retained
            .get(&Skip::Transition),
        Some(&1)
    );
    assert!(pkg.look.water_detail.is_empty());
}

#[test]
fn the_bank_keeps_all_original_cells_at_a_tributary() {
    // At Rennbach an unmodified tributary crossed the top of a new bank.
    // Even a small lift can completely cover its last few metres.
    let mut pkg = earth();
    let plan = stream(&mut pkg, [70., 100.], [250., 100.]);
    let other = WaterLine {
        width_m: 2.,
        points: vec![
            [160., 391., 111., 2.],
            [160., 391., 106., 2.],
            [160., 391., 100., 2.],
        ],
    };
    let lines = &mut pkg.look.water_lines.as_mut().unwrap().tiles;
    lines.get_mut(&KEY).unwrap().push(other);
    let r = plan.bake(&mut pkg, &HashSet::new());
    let t = WaterTile::of(&pkg, KEY).unwrap();
    assert!(!t.cells.contains_key(&(20 * 200 + 32)), "{r:?}");
    assert!(!t.cells.contains_key(&(20 * 200 + 31)));
    assert_eq!(r.reaches, 2);
    assert!(t.replaced.iter().all(|[id, _]| *id == 0));
}

#[test]
fn the_ends_of_a_channel_meet_the_drape_without_a_raised_lip() {
    // When the adjoining span stays draped, even a small raised outer
    // bank can produce a triangular gap between grid rows at the join.
    let mut pkg = earth();
    let plan = stream(&mut pkg, [103., 102.], [183., 102.]);
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.spans, 16, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    for x in [103., 183.] {
        for z in [100.45, 101., 102., 103., 103.55] {
            let at = w.sample(201, x, z).unwrap();
            let h = pkg.surface_height(f64::from(x), f64::from(z)).unwrap() as f32;
            assert!(at.bed <= h + 0.001, "at {x}, {z}, {at:?} vs {h}");
        }
    }
}

#[test]
fn a_bad_end_level_does_not_discard_the_whole_valid_channel() {
    let mut pkg = earth();
    let plan = stream(&mut pkg, [100., 100.], [180., 100.]);
    // The survey fitted the valley before a road was settled nearby.
    pkg.tiles.get_mut(&KEY).unwrap().heights[20 * 201 + 36] += 2.;
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.spans, 15, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    assert!(!w.replaced.contains(&[0, 15]));
    assert!(w.replaced.contains(&[0, 0]));
    assert!(w.sample(201, 140., 100.).unwrap().level.is_some());
}

#[test]
fn the_apron_limit_is_the_shortest_distance_from_the_shore() {
    // A long thin pond occupies cells 20..=30. An extra strip runs
    // beside it. All the dry cells are within one step of the pond.
    let mut pkg = earth();
    pkg.tiles.get_mut(&KEY).unwrap().heights.fill(398.2);
    let plan = ponds(vec![vec![
        [101., 101.],
        [154., 101.],
        [154., 104.],
        [101., 104.],
    ]]);
    let water = (19..=21)
        .flat_map(|z| (20..=31).map(move |x| (z * 201 + x, 398.)))
        .collect();
    pkg.landuse = Some(LandUse {
        cells: 200,
        tiles: BTreeMap::from([(
            KEY,
            LandUseTile {
                water,
                classes: vec![LandClass::Water; 40_000],
            },
        )]),
    });
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.ponds, 1, "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    assert_eq!(w.cells.len(), 22);
    assert_eq!(w.sample(201, 105., 97.).unwrap().level, None);
    assert_eq!(w.sample(201, 105., 102.).unwrap().level, Some(398.));
}

#[test]
fn the_pilot_is_limited_to_the_earth_grid() {
    let mut pkg = earth();
    let plan = ponds(vec![square(101., 101., 4.)]);
    assert_eq!(plan.bake(&mut pkg, &HashSet::new()).ponds, 1);
    pkg.projection = None;
    assert_eq!(plan.bake(&mut pkg, &HashSet::new()).ponds, 0);
    assert!(pkg.look.water_detail.is_empty());
    pkg.set_projection(UtmFrame::around(48.79, 8.42).into());
    pkg.samples = 101;
    assert_eq!(plan.bake(&mut pkg, &HashSet::new()).ponds, 0);
}

#[test]
fn an_isolated_short_run_stays_plain_and_one_at_the_streams_end_does_not() {
    // A road crosses 40 m below the source: that part ends where the
    // stream itself begins, the 40 m between two roads do not.
    let mut pkg = earth();
    let plan = stream(&mut pkg, [100., 102.], [300., 102.]);
    let report = plan.bake(&mut pkg, &HashSet::from([(29, 20), (39, 20)]));
    let w = WaterTile::of(&pkg, KEY).unwrap();
    let bed = |x| w.sample(201, x, 102.).is_some_and(|s| s.level.is_some());
    assert!(bed(115.), "{report:?}");
    assert!(!bed(170.), "{report:?}");
    assert!(bed(250.), "{report:?}");
    assert!(report.plain_m[&Plain::Short] > 20., "{report:?}");
    assert!(report.plain_m[&Plain::Protected] > 10.);
    let all = report.detailed_m + report.plain_m.values().sum::<f64>();
    assert!((all - 200.).abs() < 0.1, "{all}");
    let listed: f64 = report.list.iter().map(|r| r.length_m).sum();
    assert!((all - report.detailed_m - listed).abs() < 0.1);
    assert!(report.list.iter().all(|r| r.way == Some(42)));
}

#[test]
fn a_run_grows_out_of_the_plain_ribbon_without_a_step() {
    // Banks, surface and bed leave the ground gradually.
    let mut pkg = earth();
    let plan = stream(&mut pkg, [103., 102.], [203., 102.]);
    plan.bake(&mut pkg, &HashSet::new());
    let w = WaterTile::of(&pkg, KEY).unwrap();
    let over = |x: f32, z: f32| {
        let at = w.sample(201, x, z).unwrap();
        let h = pkg.surface_height(f64::from(x), f64::from(z)).unwrap() as f32;
        (at.bed - h, at.level.unwrap_or(h) - h)
    };
    for z in [100.46, 101.02, 102., 102.98, 103.54] {
        let mut last = over(103.05, z);
        for i in 1..30 {
            let now = over(103.05 + i as f32 * 0.5, z);
            assert!(
                (now.0 - last.0).abs() < 0.05,
                "bed at {i} {z}: {last:?} {now:?}"
            );
            assert!(
                (now.1 - last.1).abs() < 0.05,
                "level at {i} {z}: {last:?} {now:?}"
            );
            last = now;
        }
    }
    let ends = w.ends();
    assert!(ends.shows(103., 102.) < 0.01 && ends.shows(203., 102.) < 0.01);
    assert!((0.3..0.7).contains(&ends.shows(108., 102.)));
    assert_eq!(ends.shows(150., 102.), 1.);
}

#[test]
fn a_ridge_across_the_stream_costs_only_its_own_stretch() {
    let mut pkg = earth();
    stream(&mut pkg, [100., 100.], [400., 100.]);
    // The source heights have a 3 m dam at 250 m, the final ground too.
    let ground =
        |[x, _]: Point| Some(400. - x * 0.02 + if (x - 250.).abs() < 4. { 3. } else { 0. });
    let net = plan_network([100., 100.], [400., 100.]);
    let bodies = WaterBodies::default();
    let levels = WaterLevels::new(&bodies, 5., &ground);
    let plan = Plan::survey(&net, &levels, &ground, &|_, _, _| false);
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!(report.reaches, 2, "{report:?}");
    assert!(report.detailed_m > 260., "{report:?}");
    let w = WaterTile::of(&pkg, KEY).unwrap();
    assert!(w.sample(201, 250., 100.).is_none_or(|s| s.level.is_none()));
    assert!(
        report
            .plain_m
            .keys()
            .any(|k| matches!(k, Plain::Unsolved(_))),
        "{report:?}"
    );
}

/// Highest stand of the water's edge above the ground beside it.
fn raised(pkg: &WorldPackage) -> f64 {
    let w = WaterTile::of(pkg, KEY).unwrap();
    w.cells
        .values()
        .flat_map(|c| &c.faces)
        .filter(|f| f.surface != Surface::Bank)
        .flat_map(|f| f.indices)
        .map(|i| w.vertices[i as usize])
        .filter(|v| v.shore_m.abs() < 0.02)
        .map(|v| {
            let [x, _, z] = v.bed.map(f64::from);
            let height = f64::from(v.level) - pkg.surface_height(x, z).unwrap();
            assert!(height.is_finite(), "non-finite shore height at ({x}, {z})");
            height
        })
        .reduce(f64::max)
        .expect("a detailed bed must have a measurable shore")
}

/// The builder's own splitting left plain gaps of 5 - 10 m in the middle of
/// clear streams (Ruggell 47.25947,9.53962, 2026-12-30).
#[test]
fn a_bump_within_the_limits_leaves_no_break_in_the_stream() {
    let mut pkg = earth();
    stream(&mut pkg, [100., 100.], [400., 100.]);
    let bump = |x: f64| 1.2 * (1. - (x - 250.).abs() / 5.).max(0.);
    for (i, h) in pkg
        .tiles
        .get_mut(&KEY)
        .unwrap()
        .heights
        .iter_mut()
        .enumerate()
    {
        *h += bump((i % 201) as f64 * 5.) as f32;
    }
    let ground = |[x, _]: Point| Some(400. - x * 0.02 + bump(x));
    let net = plan_network([100., 100.], [400., 100.]);
    let bodies = WaterBodies::default();
    let levels = WaterLevels::new(&bodies, 5., &ground);
    let plan = Plan::survey(&net, &levels, &ground, &|_, _, _| false);
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!((report.reaches, report.spans), (1, 60), "{report:?}");
    assert!(report.breaks.is_empty(), "{report:?}");
    // A real gap is counted with its reason.
    let report = plan.bake(&mut pkg, &HashSet::from([(40, 20)]));
    assert_eq!(report.reaches, 2, "{report:?}");
    assert_eq!(report.breaks.values().sum::<usize>(), 1, "{report:?}");
    // There the stream keeps its colour, only the banks fade out.
    assert_eq!(report.run_on, 1);
    let w = WaterTile::of(&pkg, KEY).unwrap();
    let at = |j: usize| {
        let p = pkg.look.water_lines.as_ref().unwrap().tiles[&KEY][0].points[j];
        [p[0], p[2]]
    };
    let ends = w.ends();
    let first = (0..60)
        .find(|&j| !w.replaced.contains(&[0, j as u32]))
        .unwrap();
    let [x, z] = at(first);
    assert!(ends.runs_on(x, z) && ends.shows(x, z) == 0. && ends.colour(x, z) == 1.);
    // Not where the stream stays plain, here at its own ends.
    let [x, z] = at(0);
    assert!(!ends.runs_on(x, z) && ends.colour(x, z) == 0.);
}

/// Every kilometre a stream turned plain for 15 - 30 m at the border of a
/// tile (47.267,9.5368, 2026-12-30).
#[test]
fn a_stream_keeps_its_colour_over_a_tile_border() {
    let mut pkg = earth();
    let east = TileKey { x: 1, z: 0 };
    let mut next = pkg.tiles[&KEY].clone();
    next.key = east;
    next.heights.iter_mut().for_each(|h| *h -= 20.);
    pkg.tiles.insert(east, next);
    let plan = stream(&mut pkg, [800., 102.], [1200., 102.]);
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!((report.reaches, report.run_on), (2, 1), "{report:?}");
    for (key, end) in [(KEY, 995.), (east, 5.)] {
        let ends = WaterTile::of(&pkg, key).unwrap().ends();
        let mark = (0..=8)
            .map(|i| end + (i as f32 * 5.) * if key == KEY { -1. } else { 1. })
            .find(|&x| ends.runs_on(x, 102.));
        assert!(mark.is_some(), "{key:?}");
    }
    // Nothing goes on where the other tile has no bed.
    let report = plan.bake(&mut pkg, &(200..=240).map(|i| (i, 20)).collect());
    assert_eq!((report.reaches, report.run_on), (1, 0), "{report:?}");
}

/// On cross slopes the water stood up to 1.4 m above the ground on a wall
/// (Triesen 47.09972,9.53774, 2026-12-30).
#[test]
fn water_on_a_cross_slope_lies_in_the_slope_and_not_on_a_wall() {
    for (slope, fits) in [(0.3, true), (0.8, true), (1.6, false)] {
        let mut pkg = earth();
        let plan = stream(&mut pkg, [100., 102.], [200., 102.]);
        for (i, h) in pkg
            .tiles
            .get_mut(&KEY)
            .unwrap()
            .heights
            .iter_mut()
            .enumerate()
        {
            *h += ((i / 201) as f32 * 5. - 102.) * slope - (i % 201) as f32 * 0.4;
        }
        let lines = &mut pkg.look.water_lines.as_mut().unwrap().tiles;
        for p in &mut lines.get_mut(&KEY).unwrap()[0].points {
            p[1] -= 0.08 * p[0];
        }
        let report = plan.bake(&mut pkg, &HashSet::new());
        assert_eq!(report.reaches > 0, fits, "{slope}: {report:?}");
        if fits {
            assert!(raised(&pkg) < 0.55, "{slope}: {}", raised(&pkg));
        }
    }
}

/// Near the ends of a bed, where it runs out into the ribbon, the ground
/// can drop away beside it on one point of the grid (Schaan
/// 47.18854,9.55321: 1.1 m, 2026-12-30).
#[test]
fn a_dip_near_the_end_leaves_no_water_on_a_wall() {
    let mut refused = 0;
    for dip in 1..9 {
        for (row, point) in (19..43).flat_map(|p| [(20, p), (21, p)]) {
            let mut pkg = earth();
            let plan = stream(&mut pkg, [102.5, 102.], [202.5, 102.]);
            pkg.tiles.get_mut(&KEY).unwrap().heights[row * 201 + point] -= dip as f32 * 0.5;
            let report = plan.bake(&mut pkg, &HashSet::new());
            refused += report.retained.get(&Skip::Raised).copied().unwrap_or(0);
            if report.reaches > 0 {
                assert!(
                    raised(&pkg) <= 0.71,
                    "{dip} {row} {point}: {}",
                    raised(&pkg)
                );
            }
        }
    }
    assert!(refused > 0);
}

/// A pond in Andorra stood 2.5 m above the hillside below it (42.45211,
/// 1.46944, 2026-12-30).
#[test]
fn a_pond_on_a_slope_does_not_stand_on_a_wall() {
    // Water at 398 m on ground falling from 398.5 m.
    for (fall, fits) in [(0.05, true), (0.2, false)] {
        let mut pkg = earth();
        for (i, h) in pkg
            .tiles
            .get_mut(&KEY)
            .unwrap()
            .heights
            .iter_mut()
            .enumerate()
        {
            *h = 398.5 - ((i % 201) as f32 * 5. - 90.).clamp(0., 40.) * fall;
        }
        let report = ponds(vec![square(90., 90., 20.)]).bake(&mut pkg, &HashSet::new());
        assert_eq!(report.ponds, usize::from(fits), "{report:?}");
        assert_eq!(report.raised_ponds.len(), usize::from(!fits));
        if fits {
            assert!(raised(&pkg) < MAX_POND_RAISED_M);
        } else {
            assert_eq!(report.retained.get(&Skip::Raised), Some(&1));
            assert!((report.raised_ponds[0].1 - 3.5).abs() < 0.1, "{report:?}");
        }
    }
}

/// The five-metre span over the tile border is in both tiles. Its
/// length counts once in the gap between the ends of the two beds.
#[test]
fn the_repeated_span_counts_once_in_the_forty_metre_break() {
    let mut pkg = earth();
    let east = TileKey { x: 1, z: 0 };
    let mut next = pkg.tiles[&KEY].clone();
    next.key = east;
    next.heights.iter_mut().for_each(|h| *h -= 20.);
    pkg.tiles.insert(east, next);
    let plan = stream(&mut pkg, [800., 102.], [1200., 102.]);
    for (last, gap, continuous) in [(203, 40., true), (204, 45., false)] {
        let kept = (198..last).map(|i| (i, 20)).collect();
        let report = plan.bake(&mut pkg, &kept);
        let [(a, left), (b, right)] = [KEY, east].map(|key| {
            let w = WaterTile::of(&pkg, key).unwrap();
            let points = &pkg.look.water_lines.as_ref().unwrap().tiles[&key][0].points;
            let index = if key == KEY {
                w.replaced.last().unwrap()[1] + 1
            } else {
                w.replaced.first().unwrap()[1]
            };
            let x = points[index as usize][0];
            (x, w.ends().runs_on(x - key.x as f32 * 1000., 102.))
        });
        assert_eq!(b - a, gap);
        assert_eq!((left, right), (continuous, continuous));
        assert_eq!(report.run_on, usize::from(continuous));
    }
}

/// A dip where a shore cuts a ground triangle can be lower than both
/// surveyed sections. The whole bed fits here if its level is refitted.
#[test]
fn a_dip_between_sections_keeps_the_whole_bed_below_the_shore_limit() {
    let mut pkg = earth();
    let plan = stream(&mut pkg, [102.5, 102.], [202.5, 102.]);
    pkg.tiles.get_mut(&KEY).unwrap().heights[20 * 201 + 29] -= 1.25;
    let report = plan.bake(&mut pkg, &HashSet::new());
    assert_eq!((report.reaches, report.spans), (1, 20));
    assert!(
        raised(&pkg) <= streams::MAX_RAISED_M + 0.001,
        "{}",
        raised(&pkg)
    );
}
