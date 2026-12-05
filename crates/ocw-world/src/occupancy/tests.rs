use super::*;
use crate::buildings::{Building, BuildingKind, BuildingTags, Roof};
use crate::junction::fixtures;
use crate::road_clear::fixture::{FLAT_Y, world};

const Y: f64 = FLAT_Y as f64;

fn house(x: f32, z: f32) -> Building {
    Building {
        kind: BuildingKind::House,
        outline: vec![[x, z], [x + 10.0, z], [x + 10.0, z + 8.0], [x, z + 8.0]],
        holes: vec![],
        base_y: FLAT_Y,
        eave_y: FLAT_Y + 6.0,
        roof: Roof::Flat,
        tags: BuildingTags::default(),
        parts: Default::default(),
    }
}

#[test]
fn a_foot_on_the_primary_road_is_on_its_carriageway() {
    let pkg = world();
    let map = OccupancyMap::new(&pkg);
    let occ = map.tile(TileKey { x: 0, z: 0 });
    let hit = occ.at([300.0, Y, 300.0], 0.0).expect("on the road");
    assert_eq!(hit.kind, Kind::Carriageway(RoadClass::Primary));
    assert!(hit.kind.is_road());
    assert!(hit.depth_m > 0.0);
    // Well beside it: free.
    assert_eq!(occ.at([300.0, Y, 340.0], 0.0), None);
    // A pole of 0.5 m just beyond the lip: its disc reaches the surface.
    let lip = 300.0 + 3.75 + crate::road_clear::EDGE_M;
    assert!(occ.on_road([300.0, Y, lip + 0.3], 0.0).is_none());
    assert!(occ.on_road([300.0, Y, lip + 0.3], 0.5).is_some());
}

#[test]
fn the_junction_surface_is_occupied() {
    let pkg = world();
    let occ = Occupancy::roads_only(&pkg, TileKey { x: 0, z: 0 });
    // The patch's corner, off both strips (the stored outline: 10 m round
    // the vertex with rounded corners).
    let hit = occ
        .on_road([404.5, Y, 295.5], 0.0)
        .expect("on the junction");
    assert!(hit.kind.is_road(), "{hit:?}");
}

#[test]
fn buildings_and_water_are_occupied_and_the_roads_come_first() {
    let mut pkg = world();
    let key = TileKey { x: 0, z: 0 };
    pkg.buildings = Some([(key, vec![house(100.0, 400.0)])].into_iter().collect());
    // A pond: the land-use cells round (50, 50) water.
    if let Some(lu) = pkg.landuse.as_mut() {
        let n = lu.cells as usize;
        let t = lu.tiles.get_mut(&key).unwrap();
        for k in 0..3 {
            for i in 0..3 {
                t.classes[(4 + k) * n + 4 + i] = LandClass::Water;
            }
        }
    }
    let map = OccupancyMap::new(&pkg);
    let occ = map.tile(key);
    assert_eq!(
        occ.at([105.0, Y, 404.0], 0.0).map(|h| h.kind),
        Some(Kind::Building)
    );
    assert_eq!(
        occ.at([55.0, Y, 55.0], 0.0).map(|h| h.kind),
        Some(Kind::Water)
    );
    assert_eq!(occ.at([150.0, Y, 450.0], 0.0), None);
}

#[test]
fn claims_keep_objects_apart_and_off_the_road() {
    let pkg = world();
    let map = OccupancyMap::new(&pkg);
    let mut occ = map.tile(TileKey { x: 0, z: 0 });
    // A lamp beside the road: claimed.
    occ.claim(ObjectKind::Lamp, [300.0, Y, 310.0], 0.1).unwrap();
    // A tree's trunk on the lamp: refused, the lamp is in the way.
    let e = occ
        .claim(ObjectKind::Tree, [300.3, Y, 310.0], 0.3)
        .unwrap_err();
    assert_eq!(e.kind, Kind::Object(ObjectKind::Lamp));
    // A post on the carriageway: refused by the road.
    let e = occ
        .claim(ObjectKind::Post, [300.0, Y, 300.0], 0.1)
        .unwrap_err();
    assert!(e.kind.is_road());
    // A tree a metre from the lamp: fine.
    occ.claim(ObjectKind::Tree, [301.5, Y, 310.0], 0.3).unwrap();
    assert_eq!(Kind::Object(ObjectKind::Tree).label(), "tree");
}

#[test]
fn ground_roads_cover_the_road_and_leave_out_bridges_and_spans() {
    let g = fixtures::t_junction(RoadClass::Secondary, 0.0, 0.0);
    let on = g.edges[0].points[1];
    let z = GroundRoads::new(&g, &[]);
    assert!(z.covers(on, 0.0));
    assert!(!z.covers([on[0] + 200.0, on[1] + 200.0], 0.0));
    // Beside the road: covered only with a margin.
    let w = g.edges[0].width_m / 2.0;
    let (a, b) = (g.edges[0].points[0], g.edges[0].points[1]);
    let d = [b[0] - a[0], b[1] - a[1]];
    let l = d[0].hypot(d[1]);
    let n = [-d[1] / l, d[0] / l];
    let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let beside = [mid[0] + n[0] * (w + 2.0), mid[1] + n[1] * (w + 2.0)];
    assert!(!z.covers(beside, 1.0));
    assert!(z.covers(beside, 2.5));
    // A bridge span over the whole edge leaves it out.
    let len = g.edges[0].length_m();
    let spanned = GroundRoads::new(&g, &[(0, 0.0, len)]);
    assert!(!spanned.covers(mid, 0.0));
    // A tagged bridge is not on the ground, but is a road for the mounds.
    let mut gb = g.clone();
    gb.edges[0].bridge = true;
    assert!(!GroundRoads::new(&gb, &[]).covers(mid, 0.0));
    assert!(GroundRoads::but_tunnels(&gb).covers(mid, 0.0));
    gb.edges[0].tunnel = true;
    assert!(!GroundRoads::but_tunnels(&gb).covers(mid, 0.0));
}
