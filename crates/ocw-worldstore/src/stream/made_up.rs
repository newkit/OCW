//! A made-up grid world for tests (the GPX import's of this crate and the
//! desktop's app test, spec 2.7 *GPX routes for hosted rides*): a thin
//! strip of UTM 32N around Liechtenstein's latitude, 50 km east – west
//! across seven 8 km graph blocks (`OCWBLK03`), one long made-up road through it and a
//! made-up village. Not map data; never published.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ocw_world::WorldPackage;
use ocw_world::geo::{Projection, UtmFrame, UtmZone};
use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
use ocw_world::grid::files::{GridIndex, INDEX_FILE, INDEX_FORMAT, ZoneEntry, grid_files};
use ocw_world::package::{Tile, TileKey};

/// The strip's tiles east – west and north – south.
pub const TILES_X: i32 = 50;
pub const TILES_Z: i32 = 2;
/// Its frame: the strip's north-west corner (32N, E 526 km, N 5,224 km):
/// blocks from E 520, 528, … 568 km.
pub const FRAME: (f64, f64) = (526_000.0, 5_224_000.0);
/// The road's line (package metres, z) and where it runs (x).
pub const ROAD_Z: f64 = 1000.0;
pub const ROAD_X: (f64, f64) = (100.0, 49_900.0);
/// The world's name.
pub const NAME: &str = "Liechtenstein made-up strip";

/// The strip's frame.
pub fn frame() -> UtmFrame {
    UtmFrame {
        zone: UtmZone::new(32, false).expect("32N"),
        easting0: FRAME.0,
        northing0: FRAME.1,
    }
}

/// The made-up package: the road in edges of `edge_m` (another length:
/// another graph with other edge ids, a "rebuilt" version), climbing
/// gently east, a made-up village near its east end.
pub fn package(edge_m: f64, first_id: u64) -> WorldPackage {
    let mut tiles = BTreeMap::new();
    for x in 0..TILES_X {
        for z in 0..TILES_Z {
            let key = TileKey { x, z };
            tiles.insert(
                key,
                Tile {
                    key,
                    heights: (0..9).map(|i| 400.0 + x as f32 * 10.0 + i as f32).collect(),
                    roads: Vec::new(),
                },
            );
        }
    }
    let n = ((ROAD_X.1 - ROAD_X.0) / edge_m).ceil() as usize;
    let xs: Vec<f64> = (0..=n)
        .map(|i| (ROAD_X.0 + i as f64 * edge_m).min(ROAD_X.1))
        .collect();
    let vertices: Vec<[f64; 2]> = xs.iter().map(|&x| [x, ROAD_Z]).collect();
    let edges = xs
        .windows(2)
        .enumerate()
        .map(|(i, w)| {
            let len = w[1] - w[0];
            Edge {
                id: EdgeId(first_id + i as u64),
                from: VertexId(i as u32),
                to: VertexId(i as u32 + 1),
                points: vec![
                    [w[0], ROAD_Z],
                    [(w[0] + w[1]) * 0.5, ROAD_Z + 3.0],
                    [w[1], ROAD_Z],
                ],
                class: RoadClass::Secondary,
                name: Some("Made-up Road".into()),
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 900 + i as i64,
                profile: (0..=(len / 5.0).ceil() as usize)
                    .map(|k| 400.0 + 0.01 * (w[0] + k as f64 * 5.0))
                    .collect(),
            }
        })
        .collect();
    let village = ocw_world::places::Place {
        kind: ocw_world::places::PlaceKind::Village,
        rank: 3,
        pos: [48_500.0, 1200.0],
        name: "Madeupberg".into(),
        names: Vec::new(),
        population: None,
        capital: None,
        area: false,
        element: ocw_world::places::OsmElement::Node,
        osm_id: 4711,
    };
    let mut pkg = WorldPackage {
        name: NAME.into(),
        origin: (47.15, 9.52),
        tile_size_m: 1000.0,
        samples: 3,
        tiles,
        graph: Some(Arc::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        })),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: Vec::new(),
        region: None,
        time_zone: Some("Europe/Vaduz".into()),
        look: Default::default(),
        obstacles: None,
        places: Some(ocw_world::places::Places::new(vec![village])),
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    };
    pkg.set_projection(Projection::Utm(frame()));
    WorldPackage::from_bytes(&pkg.to_bytes()).expect("a package")
}

/// Writes version `version` of the strip (unsigned `grid.json`; edges of
/// `edge_m` from id `first_id`) into `dir/<version>/`; returns the index
/// file and the zone.
pub fn write_grid(dir: &Path, version: &str, edge_m: f64, first_id: u64) -> (PathBuf, ZoneEntry) {
    let pkg = package(edge_m, first_id);
    let (zone, files) = grid_files(&pkg).expect("grid files");
    let root = dir.join(version);
    for (path, bytes) in &files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
        std::fs::write(p, bytes).expect("file");
    }
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: version.into(),
        source: pkg.name.clone(),
        zones: vec![zone.clone()],
    };
    let file = root.join(INDEX_FILE);
    std::fs::write(&file, index.to_json()).expect("index");
    (file, zone)
}

/// The package as its grid serves it, loaded whole (the keyed blocks
/// joined, spec 4.7.5 E1: the edges cut at the 8 km lines, the routes on
/// their pieces, the zone's road identity as the junctions' fingerprint).
pub fn served(edge_m: f64, first_id: u64) -> WorldPackage {
    let pkg = package(edge_m, first_id);
    let (zone, files) = grid_files(&pkg).expect("grid files");
    let files: BTreeMap<String, Vec<u8>> = files.into_iter().collect();
    let blocks: Vec<Vec<u8>> = zone.blocks.iter().map(|b| files[&b.path].clone()).collect();
    let a = ocw_world::grid::assemble::assemble(&zone, &blocks).expect("assembled");
    let mut base = a.package.base().clone();
    base.tiles = pkg.tiles;
    base
}

/// The zone's whole road network as its grid serves it ([`served`]) –
/// what a route matched on the grid resolves on.
pub fn network(edge_m: f64, first_id: u64) -> ocw_world::RoadNetwork {
    let base = served(edge_m, first_id);
    ocw_world::RoadNetwork::new(base.graph.clone().expect("roads")).with_package_junctions(&base)
}

/// A made-up earth folder for tests (spec 4.7.5 *E4d – built*): the strip
/// and copies of it moved elsewhere merged into one signed earth root on
/// disk, as `world-builder earth merge` writes it (`root.json`, `latest`,
/// `versions/`, `supers/`, `manifests/`, `objects/`). Made-up land and
/// keys only.
pub mod earth {
    use std::path::Path;

    use ocw_world::WorldPackage;
    use ocw_world::geo::{Projection, UtmFrame, UtmZone};
    use ocw_world::grid::earth::{
        self, BuiltStamp, EARTH_LATEST_FILE, EARTH_ROOT_FILE, EarthRoot, RegionSquares,
        VERSIONS_DIR, object_path,
    };
    use ocw_world::grid::files::{GridIndex, INDEX_FORMAT, grid_files};
    use ocw_world::grid::root::{self, BlockManifest};
    use ocw_world::manifest::{RootKeyPair, Sha256Hash, SigningKeyPair, TrustStore, sha256};

    /// The made-up root key of the test earth.
    pub fn root_key() -> RootKeyPair {
        RootKeyPair::from_seed("Fictional earth test root", [81; 32])
    }

    /// The made-up signing key, valid 400 days around `now_unix_s`.
    pub fn signing_key(now_unix_s: i64) -> SigningKeyPair {
        let s = [82; 32];
        let cert = root_key().certify(
            "fictional earth test signing",
            SigningKeyPair::public_key_of(s),
            now_unix_s - 400 * 86_400,
            now_unix_s + 400 * 86_400,
        );
        SigningKeyPair::new(s, cert).expect("a signing key")
    }

    /// A trust store with the made-up root key.
    pub fn trust() -> TrustStore {
        TrustStore::new([root_key().public()])
    }

    /// The strip moved to `frame` (another place on the globe), named
    /// `name`.
    pub fn strip_at(name: &str, frame: UtmFrame, time_zone: &str) -> WorldPackage {
        let mut pkg = super::package(500.0, 1);
        pkg.name = name.into();
        pkg.time_zone = Some(time_zone.into());
        pkg.set_projection(Projection::Utm(frame));
        WorldPackage::from_bytes(&pkg.to_bytes()).expect("a package")
    }

    /// The strip near Vaduz (32N, as [`super::package`]).
    pub fn vaduz() -> WorldPackage {
        strip_at("Made-up Vaduz strip", super::frame(), "Europe/Vaduz")
    }

    /// The strip moved near Andorra la Vella (31N), about 700 km from
    /// [`vaduz`].
    pub fn andorra() -> WorldPackage {
        strip_at(
            "Made-up Andorra strip",
            UtmFrame {
                zone: UtmZone::new(31, false).expect("31N"),
                easting0: 360_000.0,
                northing0: 4_706_000.0,
            },
            "Europe/Andorra",
        )
    }

    /// Latitude and longitude of the strip's road at `x` m from its west
    /// end (on the road's line).
    pub fn on_road(pkg: &WorldPackage, x: f64) -> (f64, f64) {
        pkg.projection().unproject([x, super::ROAD_Z])
    }

    /// The signed root in `earth` (none before the first merge).
    pub fn read_root(earth: &Path) -> Option<(EarthRoot, Sha256Hash)> {
        let bytes = std::fs::read(earth.join(EARTH_ROOT_FILE)).ok()?;
        let o = earth::open_earth(
            &bytes,
            &trust(),
            i64::MAX / 4,
            ocw_world::manifest::UnsignedPolicy::Warn,
        )
        .ok()?;
        Some((o.root, o.sha256))
    }

    /// Merges region `name` built from `pkg` into the earth folder
    /// `earth` at `at` (Unix s) and signs the new version with
    /// [`signing_key`]: the version and its root file's SHA-256. The new
    /// files first, the root last (as the merge does).
    pub fn merge(earth: &Path, name: &str, pkg: &WorldPackage, at: i64) -> (String, Sha256Hash) {
        let (zone, files) = grid_files(pkg).expect("grid files");
        let v = format!("{name}-v{at}");
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: v.clone(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let routes = index.zones[0].routes.clone();
        let built = root::build(Some(&index), None, &v, at).expect("a root");
        let manifests = built
            .files
            .iter()
            .map(|(_, b)| {
                (
                    serde_json::from_slice::<BlockManifest>(b).expect("a manifest"),
                    b.clone(),
                )
            })
            .collect();
        let region = RegionSquares {
            name: name.into(),
            title: pkg.name.clone(),
            routes,
            version: v.clone(),
            root_sha256: sha256(root::to_unsigned_json(&built.root).as_bytes()),
            source: pkg.name.clone(),
            manifests,
            names: Vec::new(),
            licences: Vec::new(),
            border: Vec::new(),
            built: Some(BuiltStamp {
                osm: "2026-12-14".into(),
                dem: "Made-up DEM".into(),
                builder: "0.2.15".into(),
                region: name.into(),
                region_version: v,
            }),
            enrich: true,
        };
        let prev = read_root(earth);
        let mut read = |p: &str| std::fs::read(earth.join(p)).map_err(|e| format!("{p}: {e}"));
        let out = earth::merge(prev.as_ref().map(|(r, s)| (r, *s)), &mut read, &region, at)
            .expect("merged");
        let write = |p: &Path, b: &[u8]| {
            std::fs::create_dir_all(p.parent().expect("a folder")).expect("folder");
            std::fs::write(p, b).expect("file");
        };
        for (_, b) in files {
            write(&earth.join(object_path(&sha256(&b))), &b);
        }
        for (p, b) in &out.files {
            write(&earth.join(p), b);
        }
        let json = earth::to_signed_json(&out.root, &signing_key(at));
        let version = out.root.version.clone();
        write(
            &earth.join(VERSIONS_DIR).join(format!("{version}.json")),
            json.as_bytes(),
        );
        write(&earth.join(EARTH_ROOT_FILE), json.as_bytes());
        write(
            &earth.join(EARTH_LATEST_FILE),
            format!("{version}\n").as_bytes(),
        );
        (version, sha256(json.as_bytes()))
    }
}
