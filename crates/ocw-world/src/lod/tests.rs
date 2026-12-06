//! The pyramid's names, files and builds (spec 4.7.4 S-3b) on a made-up
//! UTM package.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::build::{GroundSource, PackageGround, build_l2, build_tile, l1_of_package};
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
            lu.insert(
                key,
                LandUseTile {
                    classes,
                    water: Vec::new(),
                },
            );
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
    let around = ix.around(lat, lon, 30_000.0, 120_000.0);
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
    let region = ix.for_region(&[(lat, lon), (lat2, lon2)], 30_000.0, 120_000.0);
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
