//! The lamp check's levels (spec 4.6 *Street lamps*, v9.10): another level
//! is decided only from OSM (a bridge, a tunnel, a different `layer`);
//! a road nothing separates blocks a lamp's foot at any height, and the
//! drawn places block like roads. After the lamp of place 2528
//! (Liechtenstein), whose foot stood in the band of a road 3.3 m below.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::rule_tests::{KEY, MID, moved, world};
use super::*;
use crate::bridges::{Bridge, BridgeMaterial, BridgeSource, BridgeStructure, Railing};
use crate::graph::RoadGraph;
use crate::junction::JunctionSet;
use crate::junction::fixtures::{self, Road};
use crate::junction::place::{PLACE_SOLVED, PieceTag, PlaceMember, PlaceRing, StoredPlace};
use crate::junction::section::JunctionIndex;
use crate::road_layers::RoadLayers;

fn all_edges(pkg: &WorldPackage) -> Vec<u32> {
    (0..pkg.graph.as_ref().map_or(0, |g| g.edges.len()) as u32).collect()
}

/// The lamps of the tile with the junctions `js` (computed if `None`).
fn placed(pkg: &WorldPackage, js: Option<&JunctionSet>) -> Vec<Lamp> {
    let g = pkg.graph.as_deref().unwrap();
    let own;
    let js = match js {
        Some(j) => j,
        None => {
            own = JunctionSet::new(g);
            &own
        }
    };
    let space = LampSpace::new(pkg, KEY, &all_edges(pkg), Some(js));
    tile_lamps(pkg, KEY, &space)
}

/// Two parallel residential roads (5 m) touching at a cliff, as at place
/// 2528: the upper one (edge 0, `upper` m high) along x = MID, its lamps on
/// the right (+x) 3.1 m from its centre; the lower one (edge 1, at 0 m)
/// 4.85 m to the right – the lamps' feet stand 1.75 m from its centre,
/// inside its band (half width 2.5 m).
fn cliff(upper: f64) -> RoadGraph {
    let v = [[0.0, 100.0], [0.0, -100.0], [4.85, 100.0], [4.85, -100.0]];
    moved(fixtures::graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Residential, 5.0, move |_| upper),
            Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 0.0),
        ],
    ))
}

/// Whether a foot stands in the lower road's band.
fn over_lower(l: &Lamp) -> bool {
    (f64::from(l.foot[0]) - (MID + 4.85)).abs() < 2.5 + POLE_R_M
}

/// Place 2528: touching roads 4.1 m apart in height, nothing in OSM
/// separates them – the upper road's lamps would hang over the lower
/// lane; they are left out (the roads run side by side: no free spot
/// along them). Before v9.10 the 4.1 m (more than `LEVEL_M`) alone made it
/// "another level" and they stood there.
#[test]
fn touching_roads_at_a_cliff_keep_lamps_off_the_lower_lane() {
    let pkg = world(cliff(4.1));
    let g = pkg.graph.as_deref().unwrap();
    let nominal: Vec<Lamp> = nominal_lamps(&pkg.tiles[&KEY].roads[0], |_, _| false)
        .into_iter()
        .map(|n| n.lamp)
        .collect();
    assert!(
        nominal.iter().filter(|l| over_lower(l)).count() >= 4,
        "{nominal:?}"
    );
    assert!(nominal.iter().all(|l| (l.foot[1] - 4.1).abs() < 1e-3));
    let lamps = placed(&pkg, None);
    assert!(
        !lamps.iter().any(|l| l.foot[1] > 2.0 && over_lower(l)),
        "{lamps:?}"
    );
    // Every placed foot is clear of every road at any height.
    let js = JunctionSet::new(g);
    let space = LampSpace::new(&pkg, KEY, &all_edges(&pkg), Some(&js));
    for l in &lamps {
        assert_eq!(space.blocked(l.foot.map(f64::from), l.level), None, "{l:?}");
        assert_eq!(l.level, Level::GROUND);
    }
    // The 2528 foot itself: 3.30 m above the lower road, inside its band.
    let foot = [MID + 3.1, 4.1, MID];
    assert_eq!(
        space.blocked(foot, Level::GROUND),
        Some(Blocked::Carriageway)
    );
    // Far above (a road 40 m down a cliff that nothing separates) too.
    let deep = world(cliff(40.0));
    let s = LampSpace::new(&deep, KEY, &all_edges(&deep), None);
    assert_eq!(
        s.blocked([MID + 3.1, 40.0, MID], Level::GROUND),
        Some(Blocked::Carriageway)
    );
}

/// The same cliff with the lower road on another OSM layer (`layer=-1`,
/// section `RLYR`): OSM separates them, 4.1 m is more than `LEVEL_M`, the
/// lamps stand as before. At 2 m apart the layer does not help: within
/// `LEVEL_M` every road blocks.
#[test]
fn a_different_layer_separates_the_roads() {
    let mut pkg = world(cliff(4.1));
    let lower = pkg.graph.as_ref().unwrap().edges[1].id.0;
    pkg.look.road_layers = Some(RoadLayers {
        edges: BTreeMap::from([(lower, -1)]),
    });
    let nominal = nominal_lamps(&pkg.tiles[&KEY].roads[0], |_, _| false).len();
    let lamps = placed(&pkg, None);
    let upper: Vec<&Lamp> = lamps.iter().filter(|l| l.foot[1] > 2.0).collect();
    assert_eq!(upper.len(), nominal, "{lamps:?}");
    assert!(upper.iter().filter(|l| over_lower(l)).count() >= 4);
    // The layer round-trips with the package.
    let back = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
    assert_eq!(back.look.road_layers, pkg.look.road_layers);

    let mut near = world(cliff(2.0));
    near.look.road_layers = pkg.look.road_layers.clone();
    let lamps = placed(&near, None);
    assert!(
        !lamps.iter().any(|l| l.foot[1] > 1.0 && over_lower(l)),
        "{lamps:?}"
    );
}

/// A tunnel under the lamps (edge 1 `tunnel`, 10 m down) is no road
/// surface there: the lamps stand. The same road without the tag blocks.
#[test]
fn a_tunnel_under_the_lamps_does_not_block_them() {
    let mut g = cliff(10.0);
    g.edges[1].tunnel = true;
    let mut pkg = world(g);
    // A tunnel has no strip of its own.
    pkg.tiles.get_mut(&KEY).unwrap().roads.truncate(1);
    let nominal = nominal_lamps(&pkg.tiles[&KEY].roads[0], |_, _| false).len();
    let lamps = placed(&pkg, None);
    assert_eq!(lamps.len(), nominal, "{lamps:?}");
    assert!(lamps.iter().filter(|l| over_lower(l)).count() >= 4);

    let mut open = world(cliff(10.0));
    open.tiles.get_mut(&KEY).unwrap().roads.truncate(1);
    let lamps = placed(&open, None);
    assert!(!lamps.iter().any(over_lower), "{lamps:?}");
}

/// A bridge (edge 0, 8 m up, with its deck) running above a road (edge 1)
/// whose band lies under its parapet: the lamps on the parapet stay – the
/// bridge is another level by OSM and 8 m is more than `LEVEL_M`. The same
/// two roads without the bridge tag and deck (a road on a wall over the
/// other, nothing in OSM between them): no lamp over the lower lane.
#[test]
fn lamps_on_a_bridge_deck_over_a_road_stay() {
    let v = [[0.0, 100.0], [0.0, -100.0], [4.5, 100.0], [4.5, -100.0]];
    let make = || {
        moved(fixtures::graph(
            &v,
            vec![
                Road::straight(&v, 0, 1, RoadClass::Residential, 6.0, |_| 8.0),
                Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 0.0),
            ],
        ))
    };
    let lower_band = |l: &Lamp| (f64::from(l.foot[0]) - (MID + 4.5)).abs() < 2.5;
    let mut g = make();
    g.edges[0].bridge = true;
    let m = MID as f32;
    let deck = Bridge {
        edge: g.edges[0].id,
        osm_way: 1,
        structure: BridgeStructure::Beam,
        material: BridgeMaterial::Concrete,
        source: BridgeSource::Tagged,
        railing: Railing::Parapet,
        width_m: 6.0,
        deck_m: 1.0,
        points: vec![[m, 8.0, m + 100.0], [m, 8.0, m - 100.0]],
        abutment_foot_y: [0.0, 0.0],
        piers: Vec::new(),
        arches: Vec::new(),
        rails: None,
        sides: Default::default(),
    };
    let mut pkg = world(g);
    pkg.bridges = Some(BTreeMap::from([(KEY, vec![deck])]));
    let lamps = placed(&pkg, None);
    let on_deck: Vec<&Lamp> = lamps.iter().filter(|l| l.foot[1] > 4.0).collect();
    assert!(on_deck.len() >= 5, "{lamps:?}");
    assert!(on_deck.iter().all(|l| l.level.bridge));
    assert!(on_deck.iter().all(|l| lower_band(l)), "{on_deck:?}");

    let plain = world(make());
    let lamps = placed(&plain, None);
    assert!(
        !lamps.iter().any(|l| l.foot[1] > 4.0 && lower_band(l)),
        "{lamps:?}"
    );
}

/// A square place (a plaza 40 × 20 m round road 1, spec 4.8.10 W2c) and a
/// road beside it whose lamps stand on the plaza, outside every
/// carriageway: with the stored place they keep off its surface (moved
/// along the road or left out); without places they stood on it.
#[test]
fn lamps_keep_off_a_drawn_place_surface() {
    // Road 0 westwards at z = +12 (its lamps to the right: towards −z,
    // 3.1 m from its centre, at z = 8.9); road 1 along x at z = 0.
    let v = [[100.0, 12.0], [-100.0, 12.0], [-100.0, 0.0], [100.0, 0.0]];
    let g = moved(fixtures::graph(
        &v,
        vec![
            Road::straight(&v, 0, 1, RoadClass::Residential, 5.0, |_| 1.2),
            Road::straight(&v, 2, 3, RoadClass::Residential, 5.0, |_| 0.0),
        ],
    ));
    let pkg = world(g.clone());
    let on_plaza = |l: &Lamp| {
        let (x, z) = (f64::from(l.foot[0]) - MID, f64::from(l.foot[2]) - MID);
        x.abs() < 20.0 + POLE_R_M && z.abs() < 10.0 + POLE_R_M
    };
    // Without places: lamps of road 0 stand on what is the plaza.
    let before = placed(&pkg, None);
    assert!(
        before.iter().filter(|l| on_plaza(l)).count() >= 1,
        "{before:?}"
    );

    let c = [MID, MID];
    let ring = PlaceRing {
        pts: vec![[-20.0, -10.0], [20.0, -10.0], [20.0, 10.0], [-20.0, 10.0]],
        tags: vec![PieceTag::Side(0); 4],
    };
    let mut place = StoredPlace {
        flags: PLACE_SOLVED,
        centre: c,
        arms: 2,
        members: vec![PlaceMember {
            edge: 1,
            s0: 80.0,
            s1: 120.0,
            inner: false,
            open: [false, false],
        }],
        outer: vec![ring],
        ..Default::default()
    };
    place.heights = vec![0.0; place.point_count()];
    let mut index = JunctionIndex::of_set(&g, &JunctionSet::new(&g), 0);
    index.places = vec![place].into();
    let js = JunctionSet::with_index(&g, Some(Arc::new(index)));
    assert!(js.place_drawn(0), "the test needs a drawn place");
    let space = LampSpace::new(&pkg, KEY, &all_edges(&pkg), Some(&js));
    // 1.2 m above the plaza, as the 2528 foot over its place.
    assert_eq!(
        space.blocked([MID, 1.2, MID + 8.9], Level::GROUND),
        Some(Blocked::Place)
    );
    let after = placed(&pkg, Some(&js));
    assert!(!after.iter().any(on_plaza), "{after:?}");
    for l in &after {
        assert_eq!(space.blocked(l.foot.map(f64::from), l.level), None, "{l:?}");
    }
}

/// What the levels rule changes in a package against the rule before
/// v9.10: `OCW_LAMP_PKG=pkg cargo test -p ocw-world --release --lib
/// measure_lamp_levels -- --ignored --nocapture` – the regular and the
/// mapped lamps removed or moved by the new rule, by why the old foot is
/// blocked now (a carriageway below / above it that nothing in OSM
/// separates, a place surface, a junction patch), those added (a patch a
/// drawn place takes in), with `OCW_LAMP_LIST` examples of each.
#[test]
#[ignore = "needs a world package"]
fn measure_lamp_levels() {
    use std::sync::atomic::Ordering;
    let Ok(path) = std::env::var("OCW_LAMP_PKG") else {
        return;
    };
    let list: usize = std::env::var("OCW_LAMP_LIST")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(8);
    let pkg = WorldPackage::from_bytes(&std::fs::read(&path).unwrap()).unwrap();
    let spaces = PackageSpaces::new(&pkg);
    let town = town_at(&pkg);
    type Key = (&'static str, &'static str, &'static str);
    let mut counts: BTreeMap<Key, usize> = BTreeMap::new();
    let mut examples: BTreeMap<Key, Vec<String>> = BTreeMap::new();
    let (mut rows, mut osm) = (0usize, 0usize);
    let mut note = |k: Key, l: &Lamp| {
        *counts.entry(k).or_default() += 1;
        let e = examples.entry(k).or_default();
        if e.len() < list {
            e.push(format!(
                "({:.1}, {:.2}, {:.1}) {:.1} m pole",
                l.foot[0], l.foot[1], l.foot[2], l.height_m
            ));
        }
    };
    let rows_of = |tile: &crate::package::Tile, space: &LampSpace| -> Vec<Option<Lamp>> {
        tile.roads
            .iter()
            .flat_map(|s| {
                nominal_lamps(s, &town)
                    .into_iter()
                    .map(|n| place_lamp(s, &n, space).map(|l| l.0))
                    .collect::<Vec<_>>()
            })
            .collect()
    };
    for (&key, tile) in &pkg.tiles {
        super::space::OLD_RULE.store(true, Ordering::Relaxed);
        let old_space = spaces.space(key);
        let old_rows = rows_of(tile, &old_space);
        let old_osm: Vec<Option<Lamp>> = osm_nodes(&pkg, key)
            .map(|p| osm_lamp(p, &old_space).map(|l| l.0))
            .collect();
        super::space::OLD_RULE.store(false, Ordering::Relaxed);
        let space = spaces.space(key);
        let new_rows = rows_of(tile, &space);
        let new_osm: Vec<Option<Lamp>> = osm_nodes(&pkg, key)
            .map(|p| osm_lamp(p, &space).map(|l| l.0))
            .collect();
        for (kind, old, new) in [("row", &old_rows, &new_rows), ("osm", &old_osm, &new_osm)] {
            for (o, n) in old.iter().zip(new.iter()) {
                if o.is_some() {
                    if kind == "row" {
                        rows += 1;
                    } else {
                        osm += 1;
                    }
                }
                // Where the new foot stood under the old rule: a spot the
                // old rule blocked and the new one frees.
                let freed = |n: &Lamp| {
                    super::space::OLD_RULE.store(true, Ordering::Relaxed);
                    let w = old_space.why(n.foot.map(f64::from), n.level);
                    super::space::OLD_RULE.store(false, Ordering::Relaxed);
                    match w {
                        Some("patch") => "freed: an old patch",
                        Some("level" | "below" | "above") => "freed: a carriageway",
                        Some("structure") => "freed: a structure",
                        _ => "?",
                    }
                };
                match (o, n) {
                    (Some(o), None) => {
                        let why = space.why(o.foot.map(f64::from), o.level).unwrap_or("?");
                        note((kind, "removed", why), o);
                    }
                    (Some(o), Some(n)) => {
                        let d = (o.foot[0] - n.foot[0]).hypot(o.foot[2] - n.foot[2]);
                        if d > 0.01 {
                            let why = space
                                .why(o.foot.map(f64::from), o.level)
                                .unwrap_or_else(|| freed(n));
                            note((kind, "moved", why), o);
                        }
                    }
                    (None, Some(n)) => note((kind, "added", freed(n)), n),
                    (None, None) => {}
                }
            }
        }
    }
    println!(
        "lamp levels: {path}: {rows} regular and {osm} mapped lamps placed by the old rule, {} edges with a road layer",
        pkg.look.road_layers.as_ref().map_or(0, |l| l.edges.len())
    );
    for (k, n) in &counts {
        println!("lamps {} {} ({}): {n}", k.0, k.1, k.2);
        for e in &examples[k] {
            println!("  {e}");
        }
    }
}
