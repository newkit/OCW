use super::fixture::{FLAT_Y, world};
use super::*;
use crate::vegetation::PlantedTree;
use std::collections::BTreeMap;

fn spruce(scale: f32) -> PlantShape {
    PlantShape::of(Species::NorwaySpruce, scale)
}

#[test]
fn the_crown_shapes_follow_the_generator() {
    let s = spruce(1.0);
    assert!((s.height_m - 24.0).abs() < 1e-9);
    // A spruce's cone is widest at its base (2.4 m up) and narrows up.
    assert_eq!(s.crown_within(0.0, 2.0), 0.0);
    assert!((s.crown_within(0.0, 3.0) - 2.6 * LUMPS).abs() < 1e-6);
    assert!(s.crown_within(18.0, 24.0) < 1.0);
    // A lime's crown starts above a lorry (0.18 × 16 m = 2.9 m at scale
    // 1, 5.8 m at scale 2).
    let lime = PlantShape::of(Species::Lime, 2.0);
    assert_eq!(lime.crown_within(0.0, 4.5), 0.0);
    assert!(lime.crown_within(4.5, 40.0) > 10.0);
    // A palm's fronds only up high.
    let palm = PlantShape::of(Species::DatePalm, 1.0);
    assert_eq!(palm.crown_within(0.0, 6.0), 0.0);
    assert!(palm.crown_within(7.5, 11.0) > 4.0);
}

#[test]
fn the_need_by_height() {
    // A shrub of 1.8 m by a level road: its crown keeps off the edge.
    let broom = PlantShape::of(Species::Broom, 1.0);
    assert!((broom.need(0.0).unwrap() - (1.3 * LUMPS + CROWN_CLEAR_M)).abs() < 1e-6);
    // A large lime level with the road: its trunk keeps clear, its crown
    // (above 4.5 m at scale 2) may hang over by OVERHANG_M.
    let lime = PlantShape::of(Species::Lime, 2.0);
    let n = lime.need(0.0).unwrap();
    assert!((n - (lime.crown_m - OVERHANG_M)).abs() < 1e-9, "{n}");
    assert!(n > lime.trunk_m + TRUNK_CLEAR_M);
    // A spruce's low cone may not hang over the lane.
    let sp = spruce(1.0);
    assert!(sp.need(0.0).unwrap() >= 2.6 * LUMPS);
    // Under a viaduct 30 m up: no conflict; a road 30 m down in a cut:
    // only the overhang of the crown counts.
    assert_eq!(sp.need(30.0), None);
    assert!((sp.need(-30.0).unwrap() - (sp.crown_m - OVERHANG_M)).abs() < 1e-9);
    // A 1 m succulent 3 m below a road surface passes under it.
    assert_eq!(PlantShape::of(Species::Tabaiba, 1.0).need(3.0), None);
    // The need is never beyond the space's reach.
    assert!(PlantShape::of(Species::Oak, 2.0).need(0.0).unwrap() <= MAX_REACH_M);
}

#[test]
fn the_space_sees_every_road_shape() {
    let pkg = world();
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let y = f64::from(FLAT_Y);
    let lime = PlantShape::of(Species::Lime, 1.0);
    let at = |x: f64, z: f64| space.conflict([x, y, z], &lime);
    // The primary road's lane, its edge, and 10 m beside it.
    let c = at(250.0, 301.0).expect("on the lane");
    assert_eq!(c.surface, OnSurface::Road(RoadClass::Primary));
    assert_eq!(c.part, Part::Trunk);
    assert!(c.edge_m < 0.0);
    assert!(at(250.0, 300.0 + 3.75 + 0.5).is_some());
    assert!(at(250.0, 320.0).is_none());
    // The junction's corner: off both strips, on the stored surface.
    let c = at(408.0, 308.5).expect("in the junction");
    assert_eq!(c.surface, OnSurface::Junction);
    // The hairpin's apex, the roundabout's ring, the track and the path.
    assert!(at(712.0, 600.0).is_some());
    assert!(at(215.0, 700.0).is_some());
    assert!(at(200.0, 700.0).is_none(), "the island of the roundabout");
    assert!(at(800.5, 500.0).is_some());
    assert!(at(50.0, 450.0).is_some());
    // The road of the next tile, from this tile's space (the graph).
    let c = at(998.5, 600.0).expect("the next tile's road");
    assert_eq!(c.surface, OnSurface::Road(RoadClass::Residential));
    // The bridge: a lime of 16 m under the deck 12 m up hits it, a 1 m
    // succulent passes under; beside the deck the crown is clear.
    assert!(at(300.0, 900.0).is_some());
    let tabaiba = PlantShape::of(Species::Tabaiba, 1.0);
    assert!(space.clear([300.0, y, 900.0], &tabaiba));
}

#[test]
fn mapped_trees_stand_where_mapped_and_never_fail_the_check() {
    // Decision 2026-12-11 (spec 4.6.1): an OSM-mapped tree stands exactly
    // where OSM maps it, also at or on a road; the check lists it apart.
    let pkg = world();
    let key = TileKey { x: 0, z: 0 };
    let mapped = crate::plantings::mapped_trees(&pkg, key);
    let stored: Vec<[f32; 2]> = pkg.look.vegetation.as_ref().unwrap().tiles[&key]
        .trees
        .iter()
        .map(|t| t.pos)
        .collect();
    let feet: Vec<[f32; 2]> = mapped.iter().map(|(f, _)| [f[0], f[2]]).collect();
    if MAPPED_ON_CARRIAGEWAY == OnCarriageway::Exact {
        assert_eq!(feet, stored, "every mapped tree at its mapped spot");
    }
    let r = check_package(&pkg);
    assert!(r.plants > 1000, "{}", r.plants);
    assert!(
        r.violations.is_empty(),
        "{:#?}",
        &r.violations[..r.violations.len().min(5)]
    );
    // The eight on or at a road are reported, drawn and as stored.
    let drawn: Vec<&Violation> = r.mapped_drawn().collect();
    let stored_n = r
        .mapped
        .iter()
        .filter(|v| v.plant.source == Source::StoredTree)
        .count();
    assert_eq!(stored_n, 8, "{:#?}", r.mapped);
    if MAPPED_ON_CARRIAGEWAY == OnCarriageway::Exact {
        assert_eq!(drawn.len(), 8, "{:#?}", r.mapped);
    }
    let spots = r.mapped_by_spot();
    assert!(spots.contains_key(&MappedSpot::Carriageway), "{spots:?}");
}

#[test]
fn where_a_mapped_tree_stands_by_the_carriageway_rule() {
    let pkg = world();
    let key = TileKey { x: 0, z: 0 };
    let space = RoadSpace::for_tile(&pkg, key);
    let y = f64::from(FLAT_Y) - 0.3;
    let lime = PlantShape::of(Species::Lime, 1.0);
    let spot = |x: f64, z: f64| space.conflict([x, y, z], &lime).map(|c| MappedSpot::of(&c));
    // On the primary road's lane (half width 3.75 m + the lip).
    assert_eq!(spot(250.0, 301.0), Some(MappedSpot::Carriageway));
    // On the lip and just beside the surface (a street tree at the kerb).
    assert_eq!(spot(250.0, 303.9), Some(MappedSpot::Kerb));
    assert_eq!(spot(250.0, 304.3), Some(MappedSpot::Beside));
    // In the junction's corner, inside the stored surface.
    assert_eq!(spot(408.0, 308.5), Some(MappedSpot::Junction));
    assert_eq!(spot(250.0, 330.0), None);
    let at = |rule, x: f64, z: f64| mapped_tree_foot_with(rule, &pkg, &space, [x, y, z], &lime);
    // Off the carriageway every rule keeps the mapped spot.
    for rule in [
        OnCarriageway::Exact,
        OnCarriageway::LeaveOut,
        OnCarriageway::MoveOff,
    ] {
        assert_eq!(at(rule, 250.0, 304.3), Some([250.0, y, 304.3]));
        assert_eq!(at(rule, 250.0, 330.0), Some([250.0, y, 330.0]));
    }
    // On the carriageway: (a) exactly there, (b) left out, (c) moved just
    // off the edge, straight away from the centre line.
    assert_eq!(
        at(OnCarriageway::Exact, 250.0, 301.0),
        Some([250.0, y, 301.0])
    );
    assert_eq!(at(OnCarriageway::LeaveOut, 250.0, 301.0), None);
    let m = at(OnCarriageway::MoveOff, 250.0, 301.0).expect("moved");
    assert!((m[0] - 250.0).abs() < 1e-9, "{m:?}");
    assert!(m[2] > 300.0 + 3.75 + EDGE_M + TRUNK_CLEAR_M, "{m:?}");
    assert!(m[2] < 306.0, "{m:?}");
    let c = space.conflict(m, &lime);
    assert!(
        c.is_none_or(|c| !MappedSpot::of(&c).on_carriageway()),
        "{c:?}"
    );
    // Out of the junction surface through its nearest edge (x = 410).
    let m = at(OnCarriageway::MoveOff, 408.0, 308.5).expect("moved");
    assert!(m[0] > 410.0 || m[2] > 310.0, "{m:?}");
}

#[test]
fn no_grid_tree_and_no_stored_trunk_on_a_road() {
    let mut pkg = world();
    pkg.look.vegetation = None;
    // The trunks OBST stores, as the world builder makes them.
    let mut o = crate::obstacles::Obstacles {
        tree_side: 125,
        tiles: BTreeMap::new(),
    };
    for (key, tile) in &pkg.tiles {
        let cells = crate::trees::tree_cells(&pkg, tile, |_| true).unwrap();
        o.tiles.entry(*key).or_default().set_tree_cells(&cells);
    }
    pkg.obstacles = Some(o);
    let r = check_package(&pkg);
    assert!(r.plants > 10_000, "{}", r.plants);
    assert!(
        r.violations.is_empty(),
        "{:#?}",
        &r.violations[..r.violations.len().min(5)]
    );
    // Forest right up to the roads: the grid keeps trees beside them,
    // only off the surface.
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let near = tile_plants(&pkg, TileKey { x: 0, z: 0 })
        .iter()
        .filter(|p| space.near([p.foot[0], p.foot[2]], 8.0))
        .count();
    assert!(near > 50, "{near}");
}

#[test]
fn a_planted_violation_is_found_with_its_place_and_source() {
    let pkg = world();
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    // A plant the placement would never make, put in by hand.
    let foot = [250.0, f64::from(FLAT_Y), 300.5];
    let c = space
        .conflict(foot, &PlantShape::of(Species::Beech, 1.0))
        .expect("on the road");
    assert_eq!(c.part, Part::Trunk);
    assert!((c.at[1] - 300.0).abs() < 1e-9);
    assert!(c.by_m > 3.0);
}

#[test]
fn the_open_and_gallery_stretches_of_a_tunnel_are_road_the_bored_ones_not() {
    let mut pkg = world();
    let key = TileKey { x: 0, z: 0 };
    let y = f64::from(FLAT_Y);
    let lime = PlantShape::of(Species::Lime, 1.0);
    // Without the section: the whole way counts as a tube.
    super::fixture::with_tunnel(&mut pkg);
    let tunnels = pkg.look.tunnels.take();
    let space = RoadSpace::for_tile(&pkg, key);
    let c = space.conflict([175.0, y, 500.5], &lime).unwrap();
    assert_eq!(c.surface, OnSurface::Tunnel(RoadClass::Secondary));
    assert!(space.clear([175.0, y + 20.0, 500.5], &lime));
    pkg.look.tunnels = tunnels;
    let space = RoadSpace::for_tile(&pkg, key);
    let at = |x: f64, z: f64| space.conflict([x, y, z], &lime);
    // A tree on the open stretch's lane and on the road under the gallery.
    let c = at(175.0, 500.5).expect("on the open stretch");
    assert_eq!(c.surface, OnSurface::Road(RoadClass::Secondary));
    assert_eq!(c.part, Part::Trunk);
    assert!(at(525.0, 499.0).is_some(), "under the gallery");
    // Under the roof of the gallery that is inside the tunnel.
    let c = at(525.0, 499.0).unwrap();
    assert_eq!(c.surface, OnSurface::Tunnel(RoadClass::Secondary));
    // On the hill over the bored stretch and the box the terrain is free …
    let hill = |x: f64| space.conflict([x, y + 20.0, 500.0], &lime);
    assert!(hill(350.0).is_none(), "above the bore");
    assert!(hill(650.0).is_none(), "above the box");
    // … at the road's height it is the tube's inside.
    for x in [350.0, 650.0] {
        let c = at(x, 500.0).expect("in the tube");
        assert_eq!(c.surface, OnSurface::Tunnel(RoadClass::Secondary), "{x}");
    }
    // Just before the portal and behind it.
    assert!(at(245.0, 500.0).is_some());
    assert!(at(260.0, 500.0).is_some());
}

/// The spruce in the Steg tunnel (2026-12-24): a tree on the hill's slope
/// whose foot lies between the tube's floor and its crown, or whose crown
/// reaches through the wall, was "above the bore" for the rule.
#[test]
fn nothing_stands_in_a_tunnels_clear_profile_of_any_kind() {
    let mut pkg = world();
    super::fixture::with_tunnel(&mut pkg);
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let road = f64::from(FLAT_Y) + 0.3;
    let spruce = PlantShape::of(Species::NorwaySpruce, 1.0);
    let bush = PlantShape::hedge(1.2, 0.6);
    let tuft = PlantShape::hedge(0.4, 0.2);
    // Bored, box, gallery: their roofs with the lining.
    for (x, top) in [(350.0, 6.4), (650.0, 5.1), (525.0, 5.6)] {
        let at = |z: f64, over: f64, s: &PlantShape| {
            space.in_tunnel([x, road + over, 500.0 + z], s).is_some()
        };
        for s in [&spruce, &bush, &tuft] {
            // On the floor, half way up, right under the crown.
            for over in [0.0, 2.5, top - 0.6] {
                assert!(at(0.5, over, s), "x {x} over {over} {s:?}");
            }
            // Well over the crown: the forest on the hill stays.
            assert!(!at(0.5, top + 1.0, s), "x {x} {s:?}");
            // A wide way beside it.
            assert!(!at(16.0, 0.0, s), "x {x} {s:?}");
        }
        // A trunk's roots need more than a tuft does.
        assert!(at(0.0, top + 0.2, &spruce) && !at(0.0, top + 0.2, &tuft));
        // The foot in the ground beside the wall, the crown through it.
        assert!(at(6.0, 0.0, &spruce), "x {x}");
        assert!(!at(6.0, 0.0, &tuft), "x {x}");
        // Under the road.
        assert!(!at(0.0, -3.0, &bush), "x {x}");
    }
    // A mapped street tree on a covered road (Santa Cruz de Tenerife): its
    // roots reach the lining, it stands where it is mapped; one inside the
    // tube is in the tunnel.
    let on_top = [650.0, road + 5.2, 500.0];
    assert!(space.conflict(on_top, &spruce).is_some());
    assert_eq!(space.mapped_conflict(on_top, &spruce), None);
    assert_eq!(
        mapped_tree_foot(&pkg, &space, on_top, &spruce),
        Some(on_top)
    );
    let inside = [650.0, road + 1.0, 500.0];
    assert_eq!(mapped_tree_foot(&pkg, &space, inside, &spruce), None);
    // Over the arch's shoulder there is less of the tube than on its crown.
    let at = |z: f64, over: f64| space.in_tunnel([350.0, road + over, 500.0 + z], &tuft);
    assert!(at(0.0, 5.9).is_some() && at(4.4, 5.9).is_none());
    // A way without stored sections counts as a tube all along.
    pkg.look.tunnels = None;
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    assert!(space.in_tunnel([175.0, road, 500.5], &spruce).is_some());
}

/// In front of a portal the ground is cut open to the sky between the wing
/// walls: what stands there stands in the air or on the road's side.
#[test]
fn the_cut_in_front_of_a_portal_is_kept_free() {
    let mut pkg = world();
    super::fixture::with_tunnel(&mut pkg);
    // A slope from the bored stretch down over the road before its portal.
    super::fixture::hills_over_the_tunnel(&mut pkg, 60.0);
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let tuft = PlantShape::hedge(0.4, 0.2);
    // The portal's plane at x = 248.5; between the road's edge (3.5 m) and
    // the wall (4.5 m), on the ground up the slope.
    let foot = |x: f64, z: f64| [x, f64::from(FLAT_Y) + (x - 200.0) * 0.6, 500.0 + z];
    let (h, _) = space
        .in_tunnel(foot(243.0, 4.2), &tuft)
        .expect("in the cut");
    assert!(h.outside && h.edge_m < 0.0, "{h:?}");
    assert!(space.in_tunnel(foot(243.0, 4.9), &tuft).is_none());
    // As far as the hill lies over the road, not farther out.
    assert!(space.in_tunnel(foot(228.0, 4.2), &tuft).is_some());
    let flat = [192.0, f64::from(FLAT_Y), 504.2];
    assert!(space.in_tunnel(flat, &tuft).is_none());
}

#[test]
fn the_check_finds_a_tree_on_a_tunnels_open_road() {
    let mut pkg = world();
    super::fixture::with_tunnel(&mut pkg);
    super::fixture::hills_over_the_tunnel(&mut pkg, 30.0);
    let key = TileKey { x: 0, z: 0 };
    let tree = |x: f32, z: f32| PlantedTree {
        pos: [x, z],
        species: Species::Lime,
        height_m: 0.0,
        source: crate::vegetation::TreeSource::Tree,
    };
    let veg = pkg.look.vegetation.as_mut().unwrap();
    veg.tiles.get_mut(&key).unwrap().trees = vec![
        tree(175.0, 500.5), // open stretch
        tree(525.0, 499.0), // under the gallery's roof
        tree(350.0, 500.0), // above the bore: fine
        tree(650.0, 500.0), // above the box: fine
    ];
    let r = check_package(&pkg);
    assert!(r.violations.is_empty(), "{:#?}", r.violations);
    let mut at: Vec<[f32; 2]> = r
        .mapped
        .iter()
        .filter(|v| v.plant.source == Source::StoredTree)
        .map(|v| [v.plant.foot[0] as f32, v.plant.foot[2] as f32])
        .collect();
    at.sort_by(|a, b| a[0].total_cmp(&b[0]));
    assert_eq!(at, vec![[175.0, 500.5], [525.0, 499.0]], "{:#?}", r.mapped);
    assert_eq!(
        r.mapped
            .iter()
            .filter(|v| v.spot() == MappedSpot::InTunnel)
            .count(),
        1
    );
    // The placement keeps them where mapped (decision 2026-12-11), but for
    // the one inside the gallery (2026-12-24: nothing stands in a tunnel).
    if MAPPED_ON_CARRIAGEWAY == OnCarriageway::Exact {
        let mapped = crate::plantings::mapped_trees(&pkg, key);
        let mut feet: Vec<[f32; 2]> = mapped.iter().map(|(f, _)| [f[0], f[2]]).collect();
        feet.sort_by(|a, b| a[0].total_cmp(&b[0]));
        assert_eq!(feet, vec![[175.0, 500.5], [350.0, 500.0], [650.0, 500.0]]);
    }
}

/// The desktop's memory on the Black Forest north grid (2026-12-15): the
/// graph's index kept every segment and junction outline of the zone
/// (350 MB) while a ride needs a few tiles. It keeps only numbers now; a
/// tile's space takes its segments and surfaces from the graph – the same
/// as before: every segment of the graph that reaches the tile, in the
/// graph's order, and the junction surfaces near it.
#[test]
fn the_index_keeps_numbers_and_a_tile_gets_every_segment_that_reaches_it() {
    let pkg = world();
    let g = pkg.graph.as_deref().unwrap();
    let ix = graph_index(&pkg).unwrap();
    // Numbers only: the per-tile lists and a height per vertex.
    let numbers: usize = ix.tiles.values().map(|(e, r)| e.len() + r.len()).sum();
    let segments: usize = g
        .edges
        .iter()
        .map(|e| e.points.len().saturating_sub(1))
        .sum();
    assert!(numbers > 0 && segments > 0);
    assert!(
        numbers <= ix.tiles.len() * g.edges.len(),
        "{numbers} numbers for {} tiles",
        ix.tiles.len()
    );
    for key in [TileKey { x: 0, z: 0 }, TileKey { x: 1, z: 0 }] {
        let space = RoadSpace::for_tile(&pkg, key);
        // Every segment of the graph whose box reaches the tile, in order
        // (what the old index entered), after the tile's own strips.
        let want: Vec<[[f64; 2]; 2]> = g
            .edges
            .iter()
            .enumerate()
            .flat_map(|(i, e)| edge_segs(e, i as u32, pkg.look.tunnels.as_ref()))
            .filter(|s| {
                let (lo, hi) = seg_box(s);
                let (a, b) = reach_tiles(lo, hi, f64::from(pkg.tile_size_m));
                (a.x..=b.x).contains(&key.x) && (a.z..=b.z).contains(&key.z)
            })
            .map(|s| [s.a, s.b])
            .collect();
        let strips: usize = pkg.tiles.get(&key).map_or(0, |t| {
            t.roads
                .iter()
                .map(|r| r.points.len().saturating_sub(1))
                .sum()
        });
        let got: Vec<[[f64; 2]; 2]> = space.segs[strips..].iter().map(|s| [s.a, s.b]).collect();
        assert_eq!(got, want, "tile {key:?}");
    }
    // The junction's stored surface is there (the corner test above).
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    assert!(!space.patches.is_empty());
    // The same index for the next space (made once per graph).
    assert!(Arc::ptr_eq(&ix, &graph_index(&pkg).unwrap()));
}

/// The browser's heap grew with every tile a ride passed (the iPhone of
/// 2026-12-18, Black Forest north: 330 → 432 MB of wasm memory in 85 s,
/// the page killed): each arrived tile gives the streamed package new
/// junction data (its strip edges), the index was cached by the junction
/// data, so every tile built a new index of the whole graph and the cache
/// kept them all as long as the graph lived. Versions that share the
/// graph and the stored junction index share one index now, and an index
/// goes with its junction index.
#[test]
fn a_streamed_packages_versions_share_one_index_and_keep_no_old_ones() {
    let pkg = world();
    let g = pkg.graph.clone().unwrap();
    let j = pkg.junctions.clone().expect("the fixture's junctions");
    assert!(j.index.is_some(), "a stored junction index");
    let first = graph_index(&pkg).unwrap();
    // Forty versions as tiles arrive: the same graph and junction index,
    // new junction data each time (the strip edges of one more tile).
    for i in 0..40 {
        let mut data = (*j).clone();
        data.strip_edges = Some(crate::junction::section::StripEdges {
            fingerprint: i,
            tiles: BTreeMap::new(),
        });
        let version = WorldPackage {
            junctions: Some(Arc::new(data)),
            ..pkg.clone()
        };
        let ix = graph_index(&version).unwrap();
        assert!(Arc::ptr_eq(&ix, &first), "version {i}: one index");
        assert_eq!(cached_indices(&g), 1, "version {i}");
    }
    // Another junction index (another graph's rules): its own entry, gone
    // with it.
    let mut other = (*j).clone();
    other.index = other.index.as_deref().map(|i| Arc::new(i.clone()));
    let version = WorldPackage {
        junctions: Some(Arc::new(other)),
        ..pkg.clone()
    };
    let ix = graph_index(&version).unwrap();
    assert!(!Arc::ptr_eq(&ix, &first));
    assert_eq!(cached_indices(&g), 2);
    drop(version);
    assert_eq!(
        cached_indices(&g),
        1,
        "the index went with its junction index"
    );
}

/// Rocks on the TF-1 (2026-12-24): a road straight for 200 m has two
/// points and rises 10 m between them; the space took the straight line
/// between its ends, so nothing beside the road's crest was near a road.
#[test]
fn a_long_straight_road_is_met_at_its_profiles_height() {
    use crate::junction::fixtures::{Road, graph};
    let v = [[100.0, 500.0], [300.0, 500.0]];
    let crest = |d: f64| 100.0 + 10.0 * (1.0 - ((d - 100.0) / 100.0).powi(2));
    let mut pkg = world();
    pkg.graph = Some(Arc::new(graph(
        &v,
        vec![Road::straight(&v, 0, 1, RoadClass::Trunk, 7.5, crest)],
    )));
    pkg.junctions = None;
    let space = RoadSpace::for_tile(&pkg, TileKey { x: 0, z: 0 });
    let hit = |x: f64, y: f64| space.carriageway_hit([x, 504.0], 1.0, y - 1.0, y + 1.0, &|_| false);
    let c = hit(200.0, 110.0).expect("beside the crest");
    assert!((c.y - 110.0).abs() < 0.1, "{}", c.y);
    assert!(hit(200.0, 100.0).is_none(), "10 m under the crest");
    assert!(hit(102.0, 100.4).is_some());
}

/// A vine row's end and a grid tree stood on squares (Tenerife,
/// 2026-12-24): a square reaches beyond its roads' strips.
#[test]
fn a_plant_on_a_square_beside_the_strips_is_on_the_road() {
    use crate::junction::place::{PlaceRing, StoredPlace};
    let mut pkg = world();
    let key = TileKey { x: 0, z: 0 };
    let index = Arc::make_mut(
        Arc::make_mut(pkg.junctions.as_mut().expect("junctions"))
            .index
            .as_mut()
            .expect("the index"),
    );
    index.places = vec![StoredPlace {
        centre: [250.0, 340.0],
        outer: vec![PlaceRing {
            pts: vec![[-10.0, -10.0], [10.0, -10.0], [10.0, 10.0], [-10.0, 10.0]],
            ..Default::default()
        }],
        heights: vec![FLAT_Y; 4],
        ..Default::default()
    }]
    .into();
    let shape = PlantShape::of(Species::Lime, 1.0);
    let space = RoadSpace::for_structures(&pkg, key);
    let at = |x: f64, z: f64| space.conflict([x, f64::from(FLAT_Y), z], &shape);
    let c = at(250.0, 340.0).expect("on the square");
    assert_eq!((c.surface, c.part), (OnSurface::Junction, Part::Trunk));
    // Beside it a crown may hang over: its rim is no lane.
    assert!(at(250.0, 353.0).is_none());
}

/// Rocks of the ground over a shallow tunnel's end hung in its tube.
#[test]
fn the_ground_detail_keeps_off_a_tunnels_road() {
    use crate::junction::fixtures::{Road, graph};
    let v = [[100.0, 500.0], [300.0, 500.0]];
    let mut g = graph(
        &v,
        vec![Road::straight(&v, 0, 1, RoadClass::Trunk, 7.5, |_| 100.0)],
    );
    g.edges[0].tunnel = true;
    let mut pkg = world();
    pkg.graph = Some(Arc::new(g));
    pkg.junctions = None;
    let key = TileKey { x: 0, z: 0 };
    let hit = |s: &RoadSpace, y: f64| {
        s.carriageway_hit([200.0, 500.0], 0.5, y - 4.5, y + 1.0, &|_| false)
            .is_some()
    };
    let detail = RoadSpace::for_detail(&pkg, key);
    assert!(hit(&detail, 104.0), "in the tube");
    assert!(!hit(&detail, 106.0), "on the hill over it");
    assert!(!hit(&RoadSpace::for_structures(&pkg, key), 104.0));
}

/// A flat stretch of detailed water: the terrain cells `cells` (of 5 m or
/// what the package has) are wet from side to side.
fn flood(pkg: &mut WorldPackage, key: TileKey, cells: &[(u32, u32)]) {
    use crate::water_detail::{Cell, Face, Surface, Vertex, WaterTile};
    let n = pkg.samples - 1;
    let step = pkg.tile_size_m / n as f32;
    let mut w = WaterTile {
        size_m: pkg.tile_size_m,
        ..Default::default()
    };
    for &(i, k) in cells {
        let a = w.vertices.len() as u32;
        for (x, z) in [(i, k), (i + 1, k), (i, k + 1), (i + 1, k + 1)] {
            w.vertices.push(Vertex {
                bed: [x as f32 * step, FLAT_Y - 0.5, z as f32 * step],
                level: FLAT_Y,
                flow: [0.0; 2],
                station_m: 0.0,
                shore_m: 1.0,
            });
        }
        w.cells.insert(
            k * n + i,
            Cell {
                replace_area: true,
                faces: [[a, a + 2, a + 1], [a + 1, a + 2, a + 3]]
                    .map(|indices| Face {
                        indices,
                        surface: Surface::Pond,
                    })
                    .to_vec(),
            },
        );
    }
    w.check(pkg.samples).unwrap();
    pkg.look.water_detail.insert(key, Arc::new(w));
}

/// Liechtenstein's test build of 2026-12-29: 14 generated trees and 61
/// field stands stood in the streams and ponds with a bed.
#[test]
fn no_generated_plant_stands_in_detailed_water_and_mapped_trees_stay() {
    let mut pkg = world();
    // The 5 m grid of the streamed worlds.
    pkg.samples = 201;
    for t in pkg.tiles.values_mut() {
        t.heights = vec![FLAT_Y; 201 * 201];
    }
    let key = TileKey { x: 0, z: 0 };
    let n = pkg.samples - 1;
    let step = f64::from(pkg.tile_size_m) / f64::from(n);
    let before = tile_all(&pkg, key);
    // Flood every cell that holds a generated tree, a stand or a mapped tree
    // of the first hundred of each.
    let mut cells = std::collections::BTreeSet::new();
    let mut taken = std::collections::BTreeMap::<Source, usize>::new();
    for (p, _) in &before {
        let count = taken.entry(p.source).or_default();
        if *count >= 100 {
            continue;
        }
        *count += 1;
        cells.insert((
            ((p.foot[0] / step) as u32).min(n - 1),
            ((p.foot[2] / step) as u32).min(n - 1),
        ));
    }
    let generated = before.iter().filter(|(_, mapped)| !mapped).count();
    let mapped = before.iter().filter(|(_, mapped)| *mapped).count();
    assert!(generated > 50 && mapped > 0, "{taken:?}");
    flood(&mut pkg, key, &cells.into_iter().collect::<Vec<_>>());
    let after = tile_all(&pkg, key);
    assert!(after.iter().filter(|(_, m)| !m).count() < generated);
    assert_eq!(after.iter().filter(|(_, m)| *m).count(), mapped);
    let f = tile_violations(&pkg, key);
    assert!(f.in_water.is_empty(), "{:?}", f.in_water.first());
    assert!(f.mapped_in_water > 0);
    // Only the water keeps them out, and only out of its own reach.
    let space = RoadSpace::for_structures(&pkg, key);
    let gone = |p: &Placed| {
        !after
            .iter()
            .any(|(q, _)| q.source == p.source && q.foot == p.foot)
    };
    for (p, _) in before
        .iter()
        .filter(|(p, _)| p.source == Source::Grid && gone(p))
    {
        assert!(
            space.in_water([p.foot[0], p.foot[2]], p.shape.trunk_m),
            "{p:?}"
        );
    }
}
