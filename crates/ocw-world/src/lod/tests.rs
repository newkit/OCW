//! The pyramid's names, files and builds (spec 4.7.4 S-3b) on a made-up
//! UTM package.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::build::{
    GroundSource, PackageGround, build_coarse, build_l2, build_tile, l1_of_package,
};
use super::index::{LodEntry, LodIndex, licence_srtm};
use super::*;
use crate::forest::{ForestCover, ForestTile};
use crate::geo::{Projection, UtmFrame, UtmZone};
use crate::landuse::{LandClass, LandUse, LandUseTile};
use crate::manifest::sha256;
use crate::package::{Tile, TileKey, WorldPackage};

fn z32() -> UtmZone {
    UtmZone::new(32, false).unwrap()
}

/// The made-up ground: smooth hills.
fn hill(e: f64, n: f64) -> f32 {
    (500.0 + 100.0 * (e / 700.0).sin() + 80.0 * (n / 900.0).cos()) as f32
}

/// The made-up land use at a point (patches of 130 × 170 m).
fn class_at(e: f64, n: f64) -> LandClass {
    match ((e / 130.0).floor() as i64 + (n / 170.0).floor() as i64).rem_euclid(5) {
        0 => LandClass::Meadow,
        1 => LandClass::Forest,
        2 => LandClass::Farmland,
        3 => LandClass::Water,
        _ => LandClass::Residential,
    }
}

const E0: f64 = 448_000.0;
const N0: f64 = 5_352_000.0;

/// An 8 × 8 km UTM package on the grid (E 448 – 456 km, N 5,344 – 5,352
/// km: four L1 squares), 10 m heights, 10 m land use, 20 m forest.
fn package() -> WorldPackage {
    let frame = UtmFrame {
        zone: z32(),
        easting0: E0,
        northing0: N0,
    };
    let samples = 101u32;
    let mut tiles = BTreeMap::new();
    let mut lu = BTreeMap::new();
    let mut forest = BTreeMap::new();
    for x in 0..8 {
        for z in 0..8 {
            let key = TileKey { x, z };
            let o = key.origin(1000.0);
            let n = samples as usize;
            let mut heights = Vec::with_capacity(n * n);
            for k in 0..n {
                for i in 0..n {
                    let (e, no) = (E0 + o[0] + 10.0 * i as f64, N0 - (o[1] + 10.0 * k as f64));
                    heights.push(hill(e, no));
                }
            }
            // A metre of water over the ground wherever the class is water.
            let water = (0u32..).zip(heights.iter().map(|h| h + 1.0)).collect();
            tiles.insert(
                key,
                Tile {
                    key,
                    heights,
                    roads: Vec::new(),
                },
            );
            let mut classes = Vec::with_capacity(100 * 100);
            for r in 0..100 {
                for c in 0..100 {
                    let (e, no) = (
                        E0 + o[0] + 10.0 * c as f64 + 5.0,
                        N0 - (o[1] + 10.0 * r as f64 + 5.0),
                    );
                    classes.push(class_at(e, no));
                }
            }
            lu.insert(key, LandUseTile { classes, water });
            let density = (0..50 * 50).map(|j| (j % 7 * 15) as u8).collect();
            let broadleaf = (0..50 * 50)
                .map(|j| if j % 3 == 0 { 255 } else { (j % 90) as u8 })
                .collect();
            forest.insert(key, ForestTile { density, broadleaf });
        }
    }
    let mut p = WorldPackage {
        name: "Fictional Far".into(),
        origin: frame.origin(),
        tile_size_m: 1000.0,
        samples,
        tiles,
        graph: None,
        landuse: Some(LandUse {
            cells: 100,
            tiles: lu,
        }),
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: Some("Europe/Berlin".into()),
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    p.look.forest = Some(ForestCover {
        cells: 50,
        sources: Vec::new(),
        tiles: forest,
    });
    p.set_projection(Projection::Utm(frame));
    p
}

fn l1(e_km: i32, n_km: i32) -> LodName {
    LodName {
        level: Level::L1,
        zone: z32(),
        e_km,
        n_km,
    }
}

#[test]
fn names_squares_and_ranges() {
    let t = l1(456, 5424);
    assert_eq!(t.name(), "L1/32N/456/5424");
    assert_eq!(LodName::parse("L1/32N/456/5424"), Some(t));
    assert_eq!(t.path(), "lod/L1/32N/456_5424.ocwlod");
    // Off its level's lines, other spellings: refused.
    assert_eq!(LodName::parse("L1/32N/457/5424"), None);
    assert_eq!(LodName::parse("L2/32N/456/5424"), None);
    assert_eq!(LodName::parse("L1/32n/456/5424"), None);
    assert_eq!(t.parent().name(), "L2/32N/448/5424");
    assert_eq!(
        LodName::containing(Level::L1, z32(), 457_999.0, 5_427_500.0),
        l1(456, 5424)
    );
    assert_eq!(
        LodName::containing(Level::L1, z32(), -1.0, -1.0),
        l1(-4, -4)
    );
    // The 16 sub-squares: north-west first; an L1's are its level-0 tiles.
    let subs = t.sub_squares();
    assert_eq!(subs.len(), 16);
    assert_eq!(subs[0], ((0, 0), (456, 5427)));
    assert_eq!(subs[15], ((3, 3), (459, 5424)));
    assert_eq!(t.grid_tile(0, 0).name(), "32N/456/5427");
    let l2 = t.parent();
    assert_eq!(l2.child(0, 0), l1(448, 5436));
    assert_eq!(l2.child(3, 3), l1(460, 5424));
    // L3 (spec 4.7.4 Q12): 64 km on the 64 km lines, the L2 tiles its
    // sub-squares, a 1.6 km grid.
    let l3 = l2.parent();
    assert_eq!(l3.name(), "L3/32N/448/5376");
    assert_eq!(LodName::parse("L3/32N/448/5376"), Some(l3));
    assert_eq!(LodName::parse("L3/32N/464/5376"), None);
    assert_eq!(l3.path(), "lod/L3/32N/448_5376.ocwlod");
    assert_eq!(l3.parent(), l3);
    assert_eq!(l3.child(0, 3).name(), "L2/32N/448/5376");
    assert_eq!(l3.child(3, 0).name(), "L2/32N/496/5424");
    assert_eq!(Level::L3.spacing_m(), 1_600.0);
    assert_eq!(Level::L3.finer(), Some(Level::L2));
    assert_eq!(Level::L1.finer(), None);
    assert_eq!(Level::L3.coarser(), None);
    // Vertices and raster: rows run south, the raster has 2 cells beyond.
    assert_eq!(t.vertex_en(0, 0), (456_000.0, 5_428_000.0));
    assert_eq!(t.vertex_en(40, 40), (460_000.0, 5_424_000.0));
    assert_eq!(t.raster_en(0, 0), (456_000.0 - 37.5, 5_428_000.0 + 37.5));
    assert_eq!(Level::L2.spacing_m(), 400.0);
    // Within a radius, nearest first.
    let near = tiles_within(Level::L1, z32(), 458_000.0, 5_426_000.0, 5_000.0);
    assert_eq!(near[0], t);
    assert!(
        near.iter()
            .all(|n| n.distance_m(458_000.0, 5_426_000.0) <= 5_000.0)
    );
    assert_eq!(
        near.len(),
        9,
        "the tile and its 8 neighbours within 5 km of its centre"
    );
    let far = tiles_within(Level::L2, z32(), 458_000.0, 5_426_000.0, 120_000.0);
    assert!(
        far.len() > 150 && far.len() < 230,
        "about 180 L2 tiles within 120 km: {}",
        far.len()
    );
}

#[test]
fn an_l1_tile_from_level_0_has_its_samples_and_the_far_points() {
    let pkg = package();
    let names = l1_of_package(&pkg, z32());
    assert_eq!(
        names,
        vec![l1(448, 5344), l1(448, 5348), l1(452, 5344), l1(452, 5348)],
        "the package's four L1 squares, nothing beside them"
    );
    let src = PackageGround::new(&pkg);
    let t = build_tile(l1(448, 5348), &[&src]);
    assert!(t.sources.level0 && !t.sources.dem);
    // Heights: the level-0 samples on the 100 m lines, bit for bit.
    for k in 0..N {
        for i in 0..N {
            let (e, n) = t.name.vertex_en(i, k);
            assert_eq!(
                t.height(i, k).to_bits(),
                hill(e, n).to_bits(),
                "vertex {i},{k}"
            );
        }
    }
    // The ground raster: inside the package, the land class the far
    // terrain samples at each of a vertex's 4 × 4 points.
    let mut checked = 0;
    for r in RASTER_OFF..RASTER - RASTER_OFF {
        for c in RASTER_OFF..RASTER - RASTER_OFF {
            let (e, n) = t.name.raster_en(c, r);
            let g = t.ground(c, r);
            assert_eq!(g.class, class_at(e, n) as u8, "raster {c},{r}");
            checked += 1;
        }
    }
    assert!(checked > 25_000);
    // Where the ponds dried up the far ground is the land beside them.
    let mut dried = package();
    (dried.landuse.as_mut().unwrap().tiles.values_mut()).for_each(|t| t.water.clear());
    let far = build_tile(l1(448, 5348), &[&PackageGround::new(&dried)]);
    for (c, r) in [(2, 2), (40, 60), (100, 90)] {
        for i in 0..40 {
            assert_ne!(far.ground(c + i, r).class, LandClass::Water as u8);
        }
    }
    // The forest: the package's measured cells.
    let c = 4 * 7 + 1;
    let (e, n) = t.name.raster_en(c, c);
    let local = src.local(z32(), e, n);
    let cell = pkg
        .look
        .forest
        .as_ref()
        .unwrap()
        .cell(1000.0, local[0], local[1]);
    let g = t.ground(c, c);
    assert_eq!(g.density, cell.map_or(NO_DATA, |f| f.density));
    assert_eq!(
        g.broadleaf,
        cell.and_then(|f| f.broadleaf).unwrap_or(NO_DATA)
    );
    // The raster's border beyond the package (north of N 5,352 km): no
    // data there.
    assert_eq!(t.ground(10, 0), Ground::NONE);
}

#[test]
fn the_files_read_back_exactly() {
    let pkg = package();
    let src = PackageGround::new(&pkg);
    let mut t = build_tile(l1(452, 5344), &[&src]);
    // Seasons and a hole, to carry them through.
    t.heights[5] = f32::NAN;
    t.seasons = vec![vec![[10, 20, 30]; N * N], vec![[200, 100, 0]; N * N]];
    t.satellite[7] = true;
    t.sea = true;
    let bytes = t.encode();
    assert!(
        bytes.len() < 30_000,
        "an L1 with 10 m land use: {} bytes",
        bytes.len()
    );
    let back = LodTile::decode(&bytes).unwrap();
    assert_eq!(back.name, t.name);
    assert_eq!(back.sources, t.sources);
    assert!(back.heights[5].is_nan());
    for (a, b) in back.heights.iter().zip(&t.heights) {
        assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()));
    }
    assert_eq!(
        (&back.classes, &back.density, &back.broadleaf),
        (&t.classes, &t.density, &t.broadleaf)
    );
    assert_eq!(
        (&back.seasons, &back.satellite, back.sea),
        (&t.seasons, &t.satellite, true)
    );
    // Damaged and foreign bytes are refused.
    assert!(LodTile::decode(&bytes[..bytes.len() - 3]).is_err());
    let mut bad = bytes.clone();
    bad[0] = b'X';
    assert!(LodTile::decode(&bad).is_err());
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(LodTile::decode(&longer).is_err());
}

/// A DEM and land cover beyond the built area: a plane at 300 m, sea
/// west of E 440 km.
struct FakeDem;

impl GroundSource for FakeDem {
    fn height(&self, _zone: UtmZone, e: f64, _n: f64) -> Option<f32> {
        Some(if e < 440_000.0 { -2.0 } else { 300.0 })
    }
    fn ground(&self, _zone: UtmZone, e: f64, _n: f64) -> Option<Ground> {
        Some(Ground {
            class: if e < 440_000.0 {
                LandClass::Water as u8
            } else {
                LandClass::Meadow as u8
            },
            density: NO_DATA,
            broadleaf: NO_DATA,
        })
    }
    fn kind(&self) -> Sources {
        Sources {
            level0: false,
            dem: true,
        }
    }
}

#[test]
fn level_0_ground_without_land_use_takes_the_land_cover_class() {
    // The package's land use ends at its region's border (OSM clipped to a
    // country): its tiles east of E 452 km have no land use (class 0).
    let mut pkg = package();
    for (k, t) in pkg.landuse.as_mut().unwrap().tiles.iter_mut() {
        if k.x >= 4 {
            t.classes.fill(LandClass::Default);
        }
    }
    let src = PackageGround::new(&pkg);
    let t = build_tile(l1(452, 5348), &[&src, &FakeDem]);
    let alone = build_tile(l1(452, 5348), &[&src]);
    let c = RASTER / 2;
    // The heights stay level 0; the class comes from the land cover.
    assert_eq!(t.height(20, 20).to_bits(), alone.height(20, 20).to_bits());
    assert_eq!(alone.ground(c, c).class, LandClass::Default as u8);
    assert_eq!(t.ground(c, c).class, LandClass::Meadow as u8);
    // Where the package has land use, it wins.
    let west = build_tile(l1(448, 5348), &[&src, &FakeDem]);
    let (e, n) = west.name.raster_en(c, c);
    assert_eq!(west.ground(c, c).class, class_at(e, n) as u8);
}

#[test]
fn beyond_the_built_area_the_dem_and_the_land_cover_alone() {
    let mut pkg = package();
    // The package ends at E 454 km: half of the L1 at 452 km beyond it.
    pkg.tiles.retain(|k, _| k.x < 6);
    let src = PackageGround::new(&pkg);
    let t = build_tile(l1(452, 5348), &[&src, &FakeDem]);
    assert!(t.sources.level0 && t.sources.dem, "{:?}", t.sources);
    assert_eq!(
        t.height(0, 0).to_bits(),
        hill(452_000.0, 5_352_000.0).to_bits()
    );
    // Its last samples on the edge of the package, then the DEM.
    assert_eq!(
        t.height(20, 0).to_bits(),
        hill(454_000.0, 5_352_000.0).to_bits()
    );
    assert_eq!(t.height(30, 20), 300.0);
    assert!(!t.sea);
    // Alone the package leaves the rest without data (not drawn).
    let only = build_tile(l1(452, 5348), &[&src]);
    assert!(only.height(0, 0).is_finite() && only.height(30, 20).is_nan());
    // Wholly beyond it: DEM only, the sea where the land cover has water
    // at sea level.
    let sea = build_tile(l1(436, 5348), &[&src, &FakeDem]);
    assert!(sea.sources.dem && !sea.sources.level0);
    assert!(sea.sea);
    // Nothing at all: no data.
    let none = build_tile(l1(600, 5000), &[&src]);
    assert!(!none.has_data());
}

#[test]
fn an_l2_tile_from_its_l1_tiles() {
    let pkg = package();
    let src = PackageGround::new(&pkg);
    let mut l1s = std::collections::HashMap::new();
    for n in l1_of_package(&pkg, z32()) {
        l1s.insert(n, Arc::new(build_tile(n, &[&src])));
    }
    let name = l1(448, 5344).parent();
    assert_eq!(name.name(), "L2/32N/448/5344");
    let get = |n: &LodName| l1s.get(n).cloned();
    let t = build_l2(name, &get, &[&FakeDem]);
    assert!(t.sources.level0 && t.sources.dem);
    // The L2 vertices on the package are its samples on the 400 m lines.
    for k in 0..N {
        for i in 0..N {
            let (e, n) = name.vertex_en(i, k);
            let inside = (E0..=E0 + 8000.0).contains(&e) && (N0 - 8000.0..=N0).contains(&n);
            if inside {
                assert_eq!(t.height(i, k).to_bits(), hill(e, n).to_bits(), "{i},{k}");
            } else {
                assert_eq!(t.height(i, k), 300.0, "{i},{k}: beyond, from the DEM");
            }
        }
    }
    // A raster point (100 m) on the package takes the most common of its
    // 16 L1 points' classes.
    let (c, r) = (RASTER_OFF + 5, RASTER - RASTER_OFF - 45);
    let (e, n) = name.raster_en(c, r);
    assert!((E0..E0 + 8000.0).contains(&e) && (N0 - 8000.0..N0).contains(&n));
    let mut counts = BTreeMap::new();
    for b in 0..4 {
        for a in 0..4 {
            let (pe, pn) = (
                e - 50.0 + 12.5 + 25.0 * a as f64,
                n + 50.0 - 12.5 - 25.0 * b as f64,
            );
            *counts.entry(class_at(pe, pn) as u8).or_insert(0) += 1;
        }
    }
    let most = counts.values().max().unwrap();
    assert_eq!(counts.get(&t.ground(c, r).class), Some(most));
    // Beyond the package the fallback's meadow.
    assert_eq!(t.ground(RASTER - 5, 5).class, LandClass::Meadow as u8);
    // Small: a few kB.
    assert!(t.encode().len() < 20_000, "{}", t.encode().len());
}

/// L3 (spec 4.7.4 Q12) from its 16 L2 tiles and the DEM between, like
/// L2 from L1: its heights the L2's on the 1.6 km lines, its classes from
/// the L2 points, its skirts how far the L2 edge falls below its own; the
/// file round trip is exact.
#[test]
fn an_l3_tile_from_its_l2_tiles() {
    let pkg = package();
    let src = PackageGround::new(&pkg);
    let mut l1s = std::collections::HashMap::new();
    for n in l1_of_package(&pkg, z32()) {
        l1s.insert(n, Arc::new(build_tile(n, &[&src])));
    }
    let get1 = |n: &LodName| l1s.get(n).cloned();
    let l2_name = l1(448, 5344).parent();
    let l2 = Arc::new(build_l2(l2_name, &get1, &[&FakeDem]));
    let name = l2_name.parent();
    assert_eq!(name.level, Level::L3);
    let get2 = |n: &LodName| (*n == l2_name).then(|| l2.clone());
    let t = build_coarse(name, &get2, &[&FakeDem]);
    assert!(t.sources.level0 && t.sources.dem);
    let r = l2_name.rect_m();
    for k in 0..N {
        for i in 0..N {
            let (e, n) = name.vertex_en(i, k);
            let inside = (r[0]..=r[2]).contains(&e) && (r[1]..=r[3]).contains(&n);
            let want = if inside {
                let (li, lk) = (
                    ((e - r[0]) / 400.0).round() as usize,
                    ((r[3] - n) / 400.0).round() as usize,
                );
                l2.height(li, lk)
            } else {
                300.0
            };
            assert_eq!(t.height(i, k).to_bits(), want.to_bits(), "{i},{k}");
        }
    }
    // A raster point (400 m) over the L2 tile takes its classes.
    let (c, rr) = (RASTER_OFF + 4 * 3 + 1, RASTER_OFF + 4 * 15 + 1);
    let (e, n) = name.raster_en(c, rr);
    assert_eq!(l2_name.distance_m(e, n), 0.0, "{e} {n}");
    assert_ne!(t.ground(c, rr).class, NO_DATA);
    let back = LodTile::decode(&t.encode()).unwrap();
    assert_eq!(back.name, t.name);
    assert_eq!(
        back.heights.iter().map(|h| h.to_bits()).collect::<Vec<_>>(),
        t.heights.iter().map(|h| h.to_bits()).collect::<Vec<_>>()
    );
    assert_eq!(back.classes, t.classes);
    assert_eq!(back.skirts, t.skirts);
}

#[test]
fn a_local_rule_package_is_resampled_onto_the_grid() {
    let mut pkg = package();
    // The same ground in local-rule metres around the same origin.
    let frame = match pkg.projection() {
        Projection::Utm(u) => u,
        _ => unreachable!(),
    };
    let (lat, lon) = frame.unproject([4000.0, 4000.0]);
    let local = Projection::local(lat, lon);
    pkg.set_projection(local);
    let n = pkg.samples as usize;
    for (key, tile) in pkg.tiles.iter_mut() {
        let o = key.origin(1000.0);
        for k in 0..n {
            for i in 0..n {
                let (la, lo) = local.unproject([
                    o[0] + 10.0 * i as f64 - 4000.0,
                    o[1] + 10.0 * k as f64 - 4000.0,
                ]);
                let (e, no) = z32().forward(la, lo);
                tile.heights[k * n + i] = hill(e, no);
            }
        }
    }
    // Keys around the origin: shift them so the package spans −4 … 4 km.
    pkg.tiles = pkg
        .tiles
        .into_values()
        .map(|mut t| {
            t.key = TileKey {
                x: t.key.x - 4,
                z: t.key.z - 4,
            };
            (t.key, t)
        })
        .collect();
    let src = PackageGround::new(&pkg);
    let t = build_tile(l1(448, 5344), &[&src]);
    let mut worst = 0.0f32;
    for k in 2..N - 2 {
        for i in 2..N - 2 {
            let (e, no) = t.name.vertex_en(i, k);
            if t.height(i, k).is_finite() {
                worst = worst.max((t.height(i, k) - hill(e, no)).abs());
            }
        }
    }
    assert!(worst < 0.5, "bilinear from the 10 m grid: {worst} m");
}

#[test]
fn the_index_lists_the_far_view_around_a_point_and_a_region() {
    let mut tiles = Vec::new();
    for x in (400..520).step_by(4) {
        for y in (5300..5420).step_by(4) {
            let n = l1(x, y);
            tiles.push(entry(&n));
        }
    }
    for x in (304..640).step_by(16) {
        for y in (5200..5520).step_by(16) {
            let n = LodName {
                level: Level::L2,
                zone: z32(),
                e_km: x,
                n_km: y,
            };
            tiles.push(entry(&n));
        }
    }
    let ix = LodIndex {
        format: index::LOD_INDEX_FORMAT,
        version: "2026.12.06-test".into(),
        source: "Fictional Far + SRTM".into(),
        licences: vec![licence_srtm()],
        tiles,
    };
    let back = LodIndex::from_json(&ix.to_json()).unwrap();
    assert_eq!(back, ix);
    let (lat, lon) = z32().inverse(458_000.0, 5_360_000.0);
    let around = ix.around(lat, lon, [30_000.0, 120_000.0, 0.0]);
    // A short render distance asks for less (spec 4.7.4 Q12).
    let short = ix.around(lat, lon, index::fetch_radii(Some(20_000.0)));
    assert!(
        short.len() < around.len() / 2,
        "{} {}",
        short.len(),
        around.len()
    );
    assert!(ix.around(lat, lon, [0.0; 3]).is_empty());
    let first_l1 = around
        .iter()
        .position(|t| t.name.starts_with("L1/"))
        .unwrap();
    assert!(
        around[..first_l1].iter().all(|t| t.name.starts_with("L2/")),
        "the far level first"
    );
    let l1n = around.iter().filter(|t| t.name.starts_with("L1/")).count();
    assert!(
        (150..=220).contains(&l1n),
        "about 200 L1 tiles within 30 km: {l1n}"
    );
    // A region: two points 8 km apart share most of their far view, each
    // tile once.
    let (lat2, lon2) = z32().inverse(466_000.0, 5_360_000.0);
    let region = ix.for_region(&[(lat, lon), (lat2, lon2)], [30_000.0, 120_000.0, 0.0]);
    let mut names: Vec<_> = region.iter().map(|t| &t.name).collect();
    let all = names.len();
    names.dedup();
    assert_eq!(names.len(), all);
    assert!(all < 2 * around.len());
    // A wrong path or format is refused.
    let mut bad = ix.clone();
    bad.tiles[0].path = "lod/L1/elsewhere.ocwlod".into();
    assert!(LodIndex::from_json(&bad.to_json()).is_err());
}

fn entry(n: &LodName) -> LodEntry {
    LodEntry {
        name: n.name(),
        path: n.path(),
        size: 100,
        sha256: sha256(n.name().as_bytes()),
        from: "dem".into(),
        sea: false,
    }
}

mod blend_tests {
    use super::super::blend::*;
    use super::super::{BLEND_SHARE, L1_RANGE_M, L2_RANGE_M, L3_RANGE_M, Level};

    /// The curvature against its formula: d² / 2R less 13 % (spec 4.7.4
    /// Q12's numbers: 60 km about 250 m, 120 km about 1 km, 150 km about
    /// 1.5 km).
    #[test]
    fn the_curvature_follows_the_formula() {
        for d in [0.0, 1_000.0, 60_000.0, 120_000.0, 150_000.0, 400_000.0] {
            let want = d * d / (2.0 * 6_371_000.0) * 0.87;
            assert!((curvature_drop(d) - want).abs() < 1e-6, "{d}");
        }
        assert!((curvature_drop(60_000.0) - 246.0).abs() < 1.0);
        assert!((curvature_drop(120_000.0) - 983.0).abs() < 1.0);
        assert!((curvature_drop(150_000.0) - 1_536.0).abs() < 1.0);
        // Near the rider: nothing to see (7 cm at 1 km).
        assert!(curvature_drop(1_000.0) < 0.07);
    }

    /// The reaches follow the render distance (the controller moves them
    /// all): monotone, L1 about a quarter (at most where it is built), L2
    /// to 120 km, L3 beyond; the bands never overlap.
    #[test]
    fn the_reaches_follow_the_render_distance() {
        let r = Reach::new(Some(120_000.0), 2_000.0);
        assert_eq!((r.l1_m, r.l2_m, r.l3_m), (30_000.0, 120_000.0, 0.0));
        let r = Reach::new(None, 2_000.0);
        assert_eq!(r.view_m, L3_RANGE_M);
        assert_eq!(
            (r.l1_m, r.l2_m, r.l3_m),
            (L1_RANGE_M, L2_RANGE_M, L3_RANGE_M)
        );
        let r = Reach::new(Some(60_000.0), 2_000.0);
        assert_eq!((r.l1_m, r.l2_m, r.l3_m), (15_000.0, 60_000.0, 0.0));
        let r = Reach::new(Some(250_000.0), 2_000.0);
        assert_eq!(r.l3_m, 250_000.0);
        let mut last = Reach::new(Some(1_000.0), 2_000.0);
        for km in (1..=420).step_by(3) {
            for level0 in [1_000.0, 2_000.0, 4_000.0, 6_000.0] {
                let r = Reach::new(Some(km as f64 * 1000.0), level0);
                // Each band starts beyond the finer level's reach.
                assert!(Reach::band(r.l1_m).0 > r.level0_m, "{km} {level0}");
                assert!(Reach::band(r.l2_m).0 > r.l1_m, "{km} {level0}");
                if r.l3_m > 0.0 {
                    assert!(Reach::band(r.l3_m).0 > r.l2_m, "{km} {level0}");
                }
                assert!(r.l1_m <= L1_RANGE_M.max(level0 / (1.0 - BLEND_SHARE) + 500.0));
            }
            let r = Reach::new(Some(km as f64 * 1000.0), 2_000.0);
            assert!(r.view_m >= last.view_m && r.l1_m >= last.l1_m && r.l2_m >= last.l2_m);
            assert!(r.l3_m >= last.l3_m || last.l3_m == 0.0);
            last = r;
        }
        assert_eq!(Reach::new(Some(1e9), 2_000.0).view_m, L3_RANGE_M);
        assert_eq!(Reach::fetch(Some(30_000.0)).of(Level::L3), 0.0);
    }

    /// Geomorphing: a vertex on the coarse lines does not move; between them
    /// it moves onto the coarse triangle; the morph is 0 before the band and
    /// 1 at its end, continuous between (no step at the switch).
    #[test]
    fn the_geomorph_lands_on_the_coarse_surface() {
        let h = |i: usize, k: usize| ((i * 7 + k * 13) % 11) as f32 * 3.5 + (i as f32).sin();
        let last = 40;
        for k in 0..=last {
            for i in 0..=last {
                let d = coarse_delta(&h, last, 4, i, k);
                if i % 4 == 0 && k % 4 == 0 {
                    assert_eq!(d, 0.0, "{i},{k}");
                }
                // The morphed vertex lies in the plane of its coarse
                // triangle.
                let (i0, k0) = ((i / 4).min(9) * 4, (k / 4).min(9) * 4);
                let (tx, tz) = ((i - i0) as f32 / 4.0, (k - k0) as f32 / 4.0);
                let y = h(i, k) + d;
                let want = if tx + tz <= 1.0 {
                    h(i0, k0) + tx * (h(i0 + 4, k0) - h(i0, k0)) + tz * (h(i0, k0 + 4) - h(i0, k0))
                } else {
                    h(i0 + 4, k0 + 4)
                        + (1.0 - tx) * (h(i0, k0 + 4) - h(i0 + 4, k0 + 4))
                        + (1.0 - tz) * (h(i0 + 4, k0) - h(i0 + 4, k0 + 4))
                };
                assert!((y - want).abs() < 1e-3, "{i},{k}: {y} {want}");
            }
        }
        let band = Reach::band(3_000.0);
        assert_eq!(morph(band.0 - 1.0, band), 0.0);
        assert_eq!(morph(band.1 + 1.0, band), 1.0);
        let mut prev = 0.0;
        for j in 0..=1000 {
            let d = band.0 - 10.0 + j as f64 * (band.1 - band.0 + 20.0) / 1000.0;
            let m = morph(d, band);
            assert!((m - prev).abs() < 0.01, "continuous at {d}");
            assert!(m >= prev);
            prev = m;
        }
    }

    /// A tiny random generator (no dependency).
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// No step and no hole at any switch (spec 4.7.4 Q12): over random
    /// render distances and random sets of what is loaded at each level, at
    /// every point every pixel is drawn exactly once – by one level, or in
    /// a band by either of its two – wherever any level has data there.
    #[test]
    fn every_pixel_is_drawn_exactly_once_at_every_switch() {
        let mut rng = Lcg(7);
        for _ in 0..400 {
            let view = 1_000.0 + rng.next() * 420_000.0;
            let level0 = 500.0 + rng.next() * 5_500.0;
            let r = Reach::new(Some(view), level0);
            // What has data at the point, per level (level-0, L1, L2, L3;
            // L3 is not drawn while the view ends within L2). A finer far
            // tile only where its coarser one has come, as the loader
            // fetches them; level-0 tiles anywhere.
            let mut have: [bool; 4] = std::array::from_fn(|_| rng.next() < 0.7);
            if r.l3_m == 0.0 {
                have[3] = false;
            }
            if !have[2] {
                have[1] = false;
            }
            let reaches = [r.level0_m, r.l1_m, r.l2_m, r.l3_m.max(r.l2_m)];
            for _ in 0..40 {
                let d = rng.next() * r.view_m * 1.2;
                // The squares the point lies in, from `near` to `far` of the
                // eye.
                let sizes = [1_000.0, 4_000.0, 16_000.0, 64_000.0];
                let span: [(f64, f64); 4] = std::array::from_fn(|l| {
                    let a = rng.next() * sizes[l] * 1.4;
                    ((d - a).max(0.0), d + sizes[l] * 1.4 - a)
                });
                let mut states = [SubState::default(); 4];
                for l in 0..4 {
                    if !have[l] {
                        continue;
                    }
                    // The finer level is there over the square (built), the
                    // coarser one under it.
                    let finer = l > 0 && have[l - 1];
                    let coarser = l < 3 && have[l + 1];
                    let inner = if l == 0 {
                        (0.0, 0.0)
                    } else {
                        Reach::band(reaches[l - 1])
                    };
                    states[l] = sub_state(
                        finer,
                        coarser,
                        span[l].0,
                        span[l].1,
                        inner,
                        Reach::band(reaches[l]),
                    );
                }
                let bands = |l: usize| {
                    let s = states[l];
                    (
                        (s.inner && l > 0).then(|| Reach::band(reaches[l - 1])),
                        s.outer.then(|| Reach::band(reaches[l])),
                    )
                };
                let drawn: Vec<usize> = (0..4).filter(|&l| have[l] && states[l].visible).collect();
                let sum: f64 = drawn
                    .iter()
                    .map(|&l| {
                        let (i, o) = bands(l);
                        weight(d, i, o)
                    })
                    .sum();
                if !have.iter().any(|&h| h) {
                    continue;
                }
                // A level-0 tile where L1 has not come lies over the coarser
                // levels (as before Q12): drawn, maybe twice.
                if have[0] && !have[1] {
                    assert!(sum >= 1.0 - 1e-9, "{have:?} {d}");
                    continue;
                }
                // No level with data reaches the point: L2 missing and L3
                // not drawn.
                if !have[2] && !have[3] && d > reaches[1] {
                    continue;
                }
                assert!(
                    (sum - 1.0).abs() < 1e-9,
                    "view {view:.0} level0 {level0:.0} d {d:.0} have {have:?} states {states:?}: {sum}"
                );
                // Pixel by pixel: exactly one level keeps each noise value.
                for q in 0..64 {
                    let n = (q as f64 + 0.5) / 64.0;
                    let count = drawn
                        .iter()
                        .filter(|&&l| {
                            let (i, o) = bands(l);
                            keep(n, d, i, o)
                        })
                        .count();
                    assert_eq!(
                        count, 1,
                        "view {view:.0} d {d:.0} n {n} {have:?} {states:?}"
                    );
                }
            }
        }
    }
}

/// The globe lays lines without heights onto its relief (spec 3.2.1): a
/// tile's height at a point is bilinear between its vertices, `None`
/// outside it or next to a vertex without data.
#[test]
fn a_tiles_height_at_a_point() {
    let name = LodName::containing(Level::L1, z32(), 458_100.0, 5_424_100.0);
    let mut t = LodTile::empty(name);
    for k in 0..N {
        for i in 0..N {
            let (e, n) = name.vertex_en(i, k);
            t.heights[k * N + i] = (0.01 * e - 0.02 * n) as f32;
        }
    }
    let [w, s, e, n] = name.rect_m();
    let (pe, pn) = (w + 1234.5, s + 2345.6);
    let want = (0.01 * pe - 0.02 * pn) as f32;
    let got = t.height_at(pe, pn).unwrap();
    assert!((got - want).abs() < 0.05, "{got} vs {want}");
    assert!(t.height_at(e + 1.0, n).is_none());
    assert!(t.height_at(w - 1.0, s).is_none());
    // A vertex without data next to the point.
    t.heights[0] = f32::NAN;
    assert!(t.height_at(w + 1.0, n - 1.0).is_none());
    assert!(t.height_at(pe, pn).is_some());
}
