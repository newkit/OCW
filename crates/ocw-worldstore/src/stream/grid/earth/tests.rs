//! A ride from the earth root (spec 4.7.5 *E4c – built*): two made-up
//! regions in two UTM zones merged into a tiny earth (E4b's merge), served
//! from memory; the pin of a ride (W7), the hash checks, the cache across
//! versions, the coverage and the per-region path beside it. Made-up
//! worlds and keys only.

use std::collections::BTreeMap;

use super::*;
use crate::stream::cache::ready;
use crate::stream::grid::{LeanAt, open_base, open_index, open_index_expecting, open_lean_at};
use crate::stream::load::{MemoryFetch, load_chunks};
use crate::stream::plan::RangeParams;
use crate::stream::{ChunkCache, MemoryStore};
use ocw_world::WorldPackage;
use ocw_world::geo::{Projection, UtmFrame};
use ocw_world::grid::earth::{
    BuiltStamp, CoverageBitmap, EarthRoot, EarthVersion, RegionSquares, SuperSquare, merge,
};
use ocw_world::grid::files::grid_files;
use ocw_world::grid::root;
use ocw_world::manifest::{RootKeyPair, SigningKeyPair, TrustStore, UnsignedPolicy};

const NOW: i64 = crate::load::tests::NOW;
const SITE: &str = "https://files.invalid/worlds/earth/";

fn keys() -> (RootKeyPair, SigningKeyPair) {
    let r = RootKeyPair::from_seed("Fictional earth root", [71; 32]);
    let s = [72; 32];
    let cert = r.certify(
        "fictional earth signing",
        SigningKeyPair::public_key_of(s),
        NOW - 100,
        NOW + 10_000,
    );
    (r, SigningKeyPair::new(s, cert).unwrap())
}

fn params() -> IndexParams {
    IndexParams {
        trust: TrustStore::new([keys().0.public()]),
        now_unix_s: NOW,
        policy: UnsignedPolicy::Refuse,
    }
}

/// Region "alpha": the grid tests' package (32N, east of 12° E, one road
/// across a block line).
fn alpha(rebuilt: bool) -> WorldPackage {
    let mut pkg = crate::stream::file::tests::grid_package();
    if rebuilt {
        let t = pkg.tiles.values_mut().next().unwrap();
        for h in &mut t.heights {
            *h += 1.0;
        }
    }
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

/// Region "bravo": the same made-up land in zone 33N, about 13 km east of
/// alpha across the seam of 12° E.
fn bravo() -> WorldPackage {
    let mut pkg = crate::stream::file::tests::grid_package();
    pkg.name = "Bravo".into();
    pkg.set_projection(Projection::Utm(UtmFrame {
        zone: UtmZone::new(33, false).unwrap(),
        easting0: 300_000.0,
        northing0: 5_232_000.0,
    }));
    WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
}

/// An earth folder on a made-up files site, in memory.
#[derive(Default)]
struct Earth {
    files: BTreeMap<String, Vec<u8>>,
    root: Option<(EarthRoot, Sha256Hash)>,
}

impl Earth {
    fn url(p: &str) -> String {
        format!("{SITE}{p}")
    }

    /// Builds region `name` from `pkg` and merges it (E4b), writing the
    /// new squares, super-squares, objects and the signed root (as
    /// `root.json` and `versions/<v>.json`). The root file's hash.
    fn merge(&mut self, name: &str, pkg: &WorldPackage, at: i64) -> Sha256Hash {
        self.merge_with(name, pkg, at, &[])
    }

    /// [`Self::merge`] with the route names `routes` in the region's root
    /// (each starting in its first graph block).
    fn merge_with(
        &mut self,
        name: &str,
        pkg: &WorldPackage,
        at: i64,
        routes: &[&str],
    ) -> Sha256Hash {
        let (zone, files) = grid_files(pkg).unwrap();
        let v = format!("2026.12.{:02}", 10 + self.files.len() % 20);
        let routes = routes
            .iter()
            .map(|n| ZoneRoute {
                name: (*n).into(),
                slug: ocw_world::grid::routes::slug(n),
                length_km: 3.8,
                climb_m: 76.0,
                start_block: zone.blocks[0].name.clone(),
                start: self::at(pkg, 2000.0, 1500.0),
                end: self::at(pkg, 3900.0, 1500.0),
                edges_sha256: None,
            })
            .collect();
        let index = GridIndex {
            format: INDEX_FORMAT,
            version: v.clone(),
            source: pkg.name.clone(),
            zones: vec![zone],
        };
        let built = root::build(Some(&index), None, &v, at).unwrap();
        let manifests = built
            .files
            .iter()
            .map(|(_, b)| {
                (
                    serde_json::from_slice::<BlockManifest>(b).unwrap(),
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
                dem: "Fictional DEM".into(),
                builder: "0.2.15".into(),
                region: name.into(),
                region_version: v,
            }),
            enrich: true,
        };
        let have = self.files.clone();
        let mut read = |p: &str| {
            have.get(&Self::url(p))
                .cloned()
                .ok_or_else(|| format!("{p}: missing"))
        };
        let out = merge(
            self.root.as_ref().map(|(r, s)| (r, *s)),
            &mut read,
            &region,
            at,
        )
        .unwrap();
        for (p, b) in &out.files {
            self.files.insert(Self::url(p), b.clone());
        }
        for (_, b) in files {
            self.files.insert(Self::url(&object_path(&sha256(&b))), b);
        }
        self.sign(out.root)
    }

    fn sign(&mut self, root: EarthRoot) -> Sha256Hash {
        let json = earth::to_signed_json(&root, &keys().1).into_bytes();
        let sha = sha256(&json);
        self.files
            .insert(version_url(SITE, &root.version), json.clone());
        self.files.insert(Self::url("root.json"), json);
        self.root = Some((root, sha));
        sha
    }

    /// Changes the square manifest of `square` and signs a new version
    /// over it (its super-square and the root rewritten).
    fn rewrite(&mut self, square: &str, at: i64, f: impl FnOnce(&mut BlockManifest)) {
        let (mut root, sha) = self.root.clone().unwrap();
        let sq = Square::parse(square).unwrap();
        let sref = root.super_of(&sq).unwrap().clone();
        let mut sup: SuperSquare =
            serde_json::from_slice(&self.files[&Self::url(&sref.path)]).unwrap();
        let mref = sup.squares.iter_mut().find(|m| m.square == square).unwrap();
        let mut m: BlockManifest =
            serde_json::from_slice(&self.files[&Self::url(&mref.path)]).unwrap();
        f(&mut m);
        let bytes = m.to_bytes();
        let path = format!("{}/{}.json", earth::MANIFESTS_DIR, sha256(&bytes));
        *mref = m.reference(path.clone(), &bytes);
        self.files.insert(Self::url(&path), bytes);
        let sb = sup.to_bytes();
        let spath = format!("{}/{}.json", earth::SUPERS_DIR, sha256(&sb));
        let s = root.supers.iter_mut().find(|s| s.key == sref.key).unwrap();
        s.path = spath.clone();
        s.size = sb.len() as u64;
        s.sha256 = sha256(&sb);
        self.files.insert(Self::url(&spath), sb);
        root.previous = Some(earth::EarthPrevious {
            version: root.version.clone(),
            sha256: sha,
        });
        root.version = EarthVersion::next(EarthVersion::parse(&root.version), at).to_string();
        root.created_unix_s = at;
        self.sign(root);
    }

    fn fetch(&self) -> MemoryFetch {
        MemoryFetch::with(self.files.clone())
    }
}

/// Latitude / longitude of a point of a region (its frame's metres).
fn at(pkg: &WorldPackage, x: f64, z: f64) -> (f64, f64) {
    match pkg.projection() {
        Projection::Utm(f) => f.zone.inverse(f.easting0 + x, f.northing0 + z),
        Projection::Local(_) => unreachable!(),
    }
}

fn spec_at(file: &str, p: (f64, f64)) -> String {
    format!(
        "{SITE}{file}{}",
        crate::stream::grid::start_suffix(p.0, p.1)
    )
}

fn lean(
    f: &MemoryFetch,
    spec: &str,
    keep: Option<&MemoryStore>,
    expect: Option<Sha256Hash>,
) -> Result<
    (
        crate::stream::grid::GridOpened,
        crate::stream::grid::LeanZone,
        ocw_world::grid::part::GraphPart,
    ),
    String,
> {
    ready(open_lean_at(
        f,
        spec,
        &params(),
        keep,
        expect,
        LeanAt::Middle,
        1500.0,
        &mut |_| {},
    ))
}

fn object_requests(f: &MemoryFetch) -> Vec<String> {
    f.requests()
        .into_iter()
        .map(|(u, _)| u)
        .filter(|u| u.contains("/objects/"))
        .collect()
}

/// A ride across two zones: the earth of two regions on either side of
/// the 12° E seam opens at a start in each, reading only the super-squares
/// and square manifests around it – both zones' squares, so the next zone
/// is known before the rider reaches it – and every file by content; each
/// zone in its region's frame, the start's zone first.
#[test]
fn a_ride_from_the_earth_root_reads_both_zones_around_its_start() {
    let mut e = Earth::default();
    e.merge("alpha", &alpha(false), NOW);
    let sha = e.merge("bravo", &bravo(), NOW + 60);
    let f = e.fetch();
    let start_a = at(&alpha(false), 2000.0, 1500.0);
    let (g, lz, part) = lean(&f, &spec_at("root.json", start_a), None, None).unwrap();
    let v = &g.version;
    assert!(v.trust.is_trusted(), "{}", v.trust);
    assert_eq!(v.root_sha256, Some(sha));
    let ride = v.earth.as_ref().unwrap();
    assert_eq!(ride.version, "2027.01.15.2");
    assert_eq!(ride.sha256, sha);
    assert_eq!(ride.regions, ["alpha", "bravo"]);
    let zones: Vec<&str> = v.index.zones.iter().map(|z| z.zone.as_str()).collect();
    assert_eq!(zones, ["32N", "33N"], "both zones, the start's first");
    assert_eq!(g.zone.zone, "32N");
    assert_eq!(
        (g.zone.easting0, g.zone.northing0),
        (766_000.0, 5_232_000.0)
    );
    assert_eq!(v.index.zones[1].easting0, 300_000.0);
    assert_eq!(g.zone.name, alpha(false).name, "the region's title");
    assert!(!part.blocks().is_empty());
    assert_eq!(lz.base_url, SITE);
    // Every block and tile by content; nothing under a version's tree.
    for z in &v.index.zones {
        for p in z
            .blocks
            .iter()
            .map(|b| &b.path)
            .chain(z.tiles.iter().map(|t| &t.path))
        {
            assert!(p.starts_with("objects/"), "{p}");
        }
    }
    assert!(
        f.requests()
            .iter()
            .all(|(u, _)| u.starts_with(SITE) && !u.contains("/blocks/") && !u.contains("/tiles/")),
        "{:?}",
        f.requests()
    );
    // The same road as the region's own grid.
    let whole = crate::stream::file::tests::grid_graph(&alpha(false));
    let grown = g.base.package.base().graph.clone().unwrap();
    assert!(
        grown.total_length_m() > 0.0 && grown.total_length_m() <= whole.total_length_m() + 1e-6
    );
    // The start in bravo: its zone first, in its own frame.
    let start_b = at(&bravo(), 2000.0, 1500.0);
    let (gb, _, pb) = lean(&f, &spec_at("root.json", start_b), None, None).unwrap();
    assert_eq!(gb.zone.zone, "33N");
    assert_eq!(gb.zone.name, "Bravo");
    assert_eq!(gb.zone.easting0, 300_000.0);
    assert!(!pb.blocks().is_empty());
    // Far from anything built: no ride, a reason.
    let e2 = lean(&f, &spec_at("root.json", (60.0, 25.0)), None, None)
        .err()
        .expect("refused");
    assert!(e2.contains("nothing built"), "{e2}");
}

/// Spec 4.7.5 *E4e – built*: four regions in one earth, two of them in
/// one zone (32N) with the same land 60 km and 200 km apart. A ride in each
/// is named after its region, lists that region's routes (from the root
/// alone too, and from a root kept on the device) and reads no other
/// region's roads; the region that goes on beyond 48 km is read to its
/// end.
#[test]
fn four_regions_on_one_earth_each_ride_their_own() {
    let moved = |name: &str, zone: u8, e: f64, n: f64| {
        let mut pkg = crate::stream::file::tests::grid_package();
        pkg.name = name.into();
        pkg.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(zone, false).unwrap(),
            easting0: e,
            northing0: n,
        }));
        WorldPackage::from_bytes(&pkg.to_bytes()).unwrap()
    };
    let regions = [
        ("north", moved("Made-up North", 32, 456_000.0, 5_408_000.0)),
        ("south", moved("Made-up South", 32, 540_000.0, 5_216_000.0)),
        ("west", moved("Made-up West", 31, 376_000.0, 4_704_000.0)),
        (
            "island",
            moved("Made-up Island", 28, 344_000.0, 3_136_000.0),
        ),
    ];
    let mut e = Earth::default();
    for (i, (id, pkg)) in regions.iter().enumerate() {
        e.merge_with(id, pkg, NOW + i as i64, &[&format!("{} climb", pkg.name)]);
    }
    let f = e.fetch();
    let keep = MemoryStore::default();
    for (id, pkg) in &regions {
        let spec = spec_at("root.json", at(pkg, 2000.0, 1500.0));
        let (g, _, _) = lean(&f, &spec, Some(&keep), None).unwrap();
        let route = format!("{} climb", pkg.name);
        assert_eq!(g.zone.name, pkg.name);
        assert_eq!(g.zone.routes.len(), 1);
        assert_eq!(g.zone.routes[0].name, route);
        assert_eq!(g.version.earth.as_ref().unwrap().regions, [id.to_string()]);
        assert_eq!(g.version.index.zones.len(), 1);
        assert_eq!(g.zone.tiles.len(), pkg.tiles.len(), "{id}: only its own");
        let r = ready(crate::stream::grid::root_routes(
            &f,
            &spec,
            &params(),
            None::<&MemoryStore>,
        ))
        .unwrap();
        assert_eq!((r.name.as_str(), r.routes.len()), (pkg.name.as_str(), 1));
        assert_eq!(r.routes[0].name, route);
        assert_eq!(
            r.world_id,
            crate::stream::grid::world_id_of(&g.zone, &g.version.version, g.version.root_sha256)
        );
        let kept = kept_earth_routes(
            &f.files[&Earth::url("root.json")],
            g.version.earth.as_ref().map(|e| e.start),
        );
        assert_eq!(kept.unwrap()[0].name, route);
    }
    // No start named: a route's start, not a square of a far view.
    let (g, _, _) = lean(&f, &format!("{SITE}root.json"), None, None).unwrap();
    assert_eq!(g.zone.name, "Made-up Island");
    // The north goes on: more of it 64 and 96 km further, read from its
    // southern end (E4c read 48 km around the start and stopped there).
    let mut far = regions[0].1.clone();
    for (i, km) in [56.0, 96.0].into_iter().enumerate() {
        far.name = format!("Made-up North {i}");
        far.set_projection(Projection::Utm(UtmFrame {
            zone: UtmZone::new(32, false).unwrap(),
            easting0: 456_000.0,
            northing0: 5_408_000.0 + km * 1000.0,
        }));
        e.merge(&format!("north-{i}"), &far, NOW + 10 + i as i64);
    }
    let f = e.fetch();
    let spec = spec_at("root.json", at(&regions[0].1, 2000.0, 1500.0));
    let (g, _, _) = lean(&f, &spec, None, None).unwrap();
    assert_eq!(g.version.earth.as_ref().unwrap().regions.len(), 3);
    assert_eq!(g.zone.tiles.len(), 3 * regions[0].1.tiles.len());
}

/// W7: a ride keeps its pinned version while a newer root appears – its
/// files stay the pinned version's – and a session names its version by
/// the root's hash: found along the `previous` chain, or by its file in
/// `versions/`; another hash is refused.
#[test]
fn a_ride_keeps_its_pinned_earth_version_while_a_newer_root_appears() {
    let mut e = Earth::default();
    let v1 = e.merge("alpha", &alpha(false), NOW);
    let start = at(&alpha(false), 2000.0, 1500.0);
    let spec = spec_at("root.json", start);
    let f = e.fetch();
    let (a, _, _) = lean(&f, &spec, None, None).unwrap();
    assert_eq!(a.version.root_sha256, Some(v1));
    // A newer version (one tile rebuilt) is published mid-ride.
    let v2 = e.merge("alpha", &alpha(true), NOW + 60);
    assert_ne!(v1, v2);
    let f = e.fetch();
    let ga = a.fetch(&f);
    for c in &a.base.file.chunks {
        let r = ready(crate::stream::load::RangeFetch::get(
            &ga,
            &a.base.file_url,
            Some(c.offset..c.offset + c.size),
        ))
        .unwrap();
        assert_eq!(
            sha256(&r.body),
            c.sha256,
            "{}: still the pinned version's",
            c.name
        );
    }
    // The next ride without a pin: the new version.
    let (b, _, _) = lean(&f, &spec, None, None).unwrap();
    assert_eq!(b.version.root_sha256, Some(v2));
    assert_eq!(b.version.earth.as_ref().unwrap().version, "2027.01.15.2");
    // The session's version by its hash: back along `previous`.
    let (p, _, _) = lean(&f, &spec, None, Some(v1)).unwrap();
    assert_eq!(p.version.root_sha256, Some(v1));
    assert_eq!(p.version.version, "2027.01.15.1");
    assert_eq!(p.base.file.chunks, a.base.file.chunks);
    // … or by its version's file.
    let by_file = spec_at("versions/2027.01.15.1.json", start);
    let (q, _, _) = lean(&f, &by_file, None, Some(v1)).unwrap();
    assert_eq!(q.version.root_sha256, Some(v1));
    assert_eq!(q.version.base_url, SITE);
    // Another root than the session's: refused.
    let e3 = lean(&f, &spec, None, Some(sha256(b"another earth")))
        .err()
        .expect("refused");
    assert!(e3.contains("not the session's earth version"), "{e3}");
}

/// Every level is checked by its hash: a super-square, a square manifest
/// or a block that does not match what the level above names is refused,
/// and so is a root changed by one byte.
#[test]
fn an_earth_file_that_does_not_match_its_hash_is_refused() {
    let mut e = Earth::default();
    e.merge("alpha", &alpha(false), NOW);
    let spec = spec_at("root.json", at(&alpha(false), 2000.0, 1500.0));
    let (root, _) = e.root.clone().unwrap();
    let damaged = |url: String| {
        let mut f = e.fetch();
        let b = f.files.get_mut(&url).unwrap();
        let n = b.len();
        b[n / 2] ^= 0x01;
        lean(&f, &spec, None, None).err().expect("refused")
    };
    let s = &root.supers[0];
    let err = damaged(Earth::url(&s.path));
    assert!(err.contains("SHA-256"), "{err}");
    let sup: SuperSquare = serde_json::from_slice(&e.files[&Earth::url(&s.path)]).unwrap();
    let err = damaged(Earth::url(&sup.squares[0].path));
    assert!(err.contains("SHA-256"), "{err}");
    let (_, zone_files) = grid_files(&alpha(false)).unwrap();
    let block = zone_files
        .iter()
        .find(|(p, _)| p.ends_with(".ocwblock"))
        .unwrap();
    let err = damaged(Earth::url(&object_path(&sha256(&block.1))));
    assert!(err.contains("SHA-256"), "{err}");
    let mut f = e.fetch();
    let r = f.files.get_mut(&Earth::url("root.json")).unwrap();
    *r = String::from_utf8(r.clone())
        .unwrap()
        .replacen("2027.01.15.1", "2027.01.15.9", 1)
        .into_bytes();
    let err = lean(&f, &spec, None, None).err().expect("refused");
    assert!(err.contains("signature"), "{err}");
}

/// Content-addressed: the ride of the next earth version finds every tile
/// and block it shares with the last ride's in the device's caches and
/// fetches only the tile that changed; its super-square and manifests
/// that did not change are not fetched again either.
#[test]
fn the_cache_is_reused_across_earth_versions() {
    let mut e = Earth::default();
    e.merge("alpha", &alpha(false), NOW);
    let spec = spec_at("root.json", at(&alpha(false), 2000.0, 1500.0));
    let keep = MemoryStore::default();
    let store = MemoryStore::default();
    let cache = ready(ChunkCache::open(&store, 1 << 30));
    let load_all = |f: &MemoryFetch, g: &crate::stream::grid::GridOpened| {
        let all: Vec<usize> = (0..g.base.file.chunks.len()).collect();
        let gf = g.fetch(f);
        let (_, s) = ready(load_chunks(
            &gf,
            Some(&cache),
            &g.base.manifest,
            &g.base.file,
            &g.base.file_url,
            &all,
            RangeParams::default(),
            &mut |_, _| {},
        ))
        .unwrap();
        (
            all.len(),
            s.cache_chunks as usize,
            s.network_chunks as usize,
        )
    };
    let f1 = e.fetch();
    let (a, _, _) = lean(&f1, &spec, Some(&keep), None).unwrap();
    let (n, from_cache, net) = load_all(&f1, &a);
    assert_eq!((from_cache, net), (0, n));
    let blocks_1 = object_requests(&f1)
        .iter()
        .filter(|u| e.files[*u].starts_with(b"OCWBLK"))
        .count();
    assert!(blocks_1 > 0);
    e.merge("alpha", &alpha(true), NOW + 60);
    let f2 = e.fetch();
    let (b, _, _) = lean(&f2, &spec, Some(&keep), None).unwrap();
    assert_ne!(b.version.root_sha256, a.version.root_sha256);
    let (n2, from_cache, net) = load_all(&f2, &b);
    assert_eq!(n2, n);
    assert_eq!((from_cache, net), (n - 1, 1), "only the rebuilt tile");
    let blocks_2 = object_requests(&f2)
        .iter()
        .filter(|u| e.files[*u].starts_with(b"OCWBLK"))
        .count();
    assert_eq!(blocks_2, 0, "the unchanged blocks came from the device");
}

/// Coverage: a tile its square's bitmap marks as sea is not listed as a
/// built tile and never requested; the ride's coverage answers its state.
#[test]
fn a_tile_the_coverage_marks_as_sea_is_not_fetched() {
    let mut e = Earth::default();
    e.merge("alpha", &alpha(false), NOW);
    let (_, files) = grid_files(&alpha(false)).unwrap();
    let (sea_path, sea_bytes) = files
        .iter()
        .find(|(p, _)| p.ends_with(".ocwtile"))
        .unwrap()
        .clone();
    let (zone, _) = grid_files(&alpha(false)).unwrap();
    let sea = zone
        .tiles
        .iter()
        .find(|t| t.path == sea_path)
        .unwrap()
        .name
        .clone();
    let tile = GridTile::parse(&sea).unwrap();
    let sq = Square::of_tile(&tile);
    e.rewrite(&sq.name(), NOW + 60, |m| {
        let mut c = CoverageBitmap::from_hex(m.coverage.as_ref().unwrap()).unwrap();
        c.set(tile.e_km - sq.e_km, tile.n_km - sq.n_km, 1);
        m.coverage = Some(c.to_hex());
    });
    let f = e.fetch();
    let spec = spec_at("root.json", at(&alpha(false), 2000.0, 1500.0));
    let (g, _, _) = lean(&f, &spec, None, None).unwrap();
    let ride = g.version.earth.as_ref().unwrap();
    assert_eq!(ride.not_built, 1);
    use ocw_world::coverage::{Coverage, CoverageState};
    assert_eq!(ride.coverage.state(tile), CoverageState::Sea);
    assert!(g.zone.tiles.iter().all(|t| t.name != sea));
    assert_eq!(g.zone.tiles.len(), zone.tiles.len() - 1);
    let all: Vec<usize> = (0..g.base.file.chunks.len()).collect();
    let gf = g.fetch(&f);
    ready(load_chunks(
        &gf,
        None::<&ChunkCache<MemoryStore>>,
        &g.base.manifest,
        &g.base.file,
        &g.base.file_url,
        &all,
        RangeParams::default(),
        &mut |_, _| {},
    ))
    .unwrap();
    let sea_url = Earth::url(&object_path(&sha256(&sea_bytes)));
    assert!(
        !f.requests().iter().any(|(u, _)| *u == sea_url),
        "the sea tile was requested"
    );
}

/// The per-region grids ride as before: a region's own signed root is no
/// earth root, opens with its zones, routes and version tree, no earth
/// ride.
#[test]
fn a_per_region_grid_rides_unchanged_beside_the_earth() {
    let pkg = alpha(false);
    let (zone, files) = grid_files(&pkg).unwrap();
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: "2026.12.06".into(),
        source: pkg.name.clone(),
        zones: vec![zone.clone()],
    };
    let built = root::build(Some(&index), None, "2026.12.06", NOW).unwrap();
    let base = "https://files.invalid/worlds/grid/2026.12.06/";
    let json = root::to_signed_json(&built.root, &keys().1).into_bytes();
    assert!(!is_earth_root(&json));
    let mut all: BTreeMap<String, Vec<u8>> = files
        .into_iter()
        .chain(built.files)
        .map(|(p, b)| (format!("{base}{p}"), b))
        .collect();
    all.insert(format!("{base}root.json"), json.clone());
    let f = MemoryFetch::with(all);
    let spec = format!("{base}root.json#32N");
    let v = ready(open_index(&f, &spec, &params(), None::<&MemoryStore>)).unwrap();
    assert!(v.earth.is_none());
    assert_eq!(v.base_url, base);
    assert_eq!(v.index.zones, vec![zone.clone()]);
    let o = ready(open_base(&f, &spec, &params(), None::<&MemoryStore>)).unwrap();
    assert_eq!(o.zone.blocks, zone.blocks);
    // The session's root by hash, as before.
    let e = ready(open_index_expecting(
        &f,
        &spec,
        &params(),
        None::<&MemoryStore>,
        Some(sha256(b"x")),
    ))
    .expect_err("refused");
    assert!(e.contains("not the session's world version"), "{e}");
    let mut earth = Earth::default();
    earth.merge("alpha", &pkg, NOW);
    assert!(is_earth_root(&earth.files[&Earth::url("root.json")]));
}

/// Through the app glue: the desktop's `--world …/earth/root.json#LAT,LON`
/// on this computer's files opens as any grid world does (`load_world`:
/// the zone's base, the world's identity) – its grid id the earth's
/// version and root hash, what the game server and the join compare.
#[test]
fn the_desktop_opens_an_earth_world_from_its_files() {
    let mut e = Earth::default();
    e.merge("alpha", &alpha(false), NOW);
    let sha = e.merge("bravo", &bravo(), NOW + 60);
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("earth");
    for (u, b) in &e.files {
        let p = dir.join(u.strip_prefix(SITE).unwrap());
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, b).unwrap();
    }
    let start = at(&bravo(), 2000.0, 1500.0);
    let spec = format!(
        "{}{}",
        dir.join("root.json").display(),
        crate::stream::grid::start_suffix(start.0, start.1)
    );
    let g = crate::stream::file::grid_spec(&spec).expect("an earth spec is a grid spec");
    assert!(g.start.is_some());
    let opts = crate::LoadOptions {
        now_unix_s: NOW,
        ..crate::LoadOptions::new(
            TrustStore::new([keys().0.public()]),
            crate::WorldCache::new(tmp.path().join("cache")),
        )
    };
    let w = crate::load_world(&spec, &opts).unwrap();
    assert!(w.trust.is_trusted(), "{}", w.trust);
    let id = w.grid.unwrap();
    assert_eq!(id.root_sha256, Some(sha));
    assert_eq!(id.version, "2027.01.15.2");
    assert_eq!(id.zone, "33N");
    assert!(!id.blocks.is_empty());
    assert!(w.package.graph.is_some());
}

#[test]
fn detailed_water_uses_the_signed_tile_and_leaves_with_it() {
    use crate::stream::resident::{Residency, ResidentTiles};
    use ocw_world::package::TileKey;
    use ocw_world::water_detail::{Cell, Face, Surface, Vertex, WaterTile};

    let mut pkg = alpha(false);
    let key = TileKey { x: 1, z: 1 };
    let step = pkg.tile_size_m / (pkg.samples - 1) as f32;
    let vertices = [[0., 0.], [step, 0.], [0., step], [step, step]]
        .map(|[x, z]| Vertex {
            bed: [x, 111., z],
            level: 111.25,
            flow: [0.; 2],
            station_m: 0.,
            shore_m: 0.5,
        })
        .to_vec();
    let faces = [[0, 2, 1], [1, 2, 3]]
        .map(|indices| Face {
            indices,
            surface: Surface::Pond,
        })
        .to_vec();
    let detail = WaterTile {
        size_m: pkg.tile_size_m,
        vertices,
        cells: BTreeMap::from([(
            0,
            Cell {
                replace_area: true,
                faces,
            },
        )]),
        replaced: Default::default(),
    };
    detail.check(pkg.samples).unwrap();
    pkg.look.water_detail.insert(key, detail.clone().into());
    let mut e = Earth::default();
    let pin = e.merge("alpha", &pkg, NOW);
    let f = e.fetch();
    let spec = spec_at("root.json", at(&pkg, 1500., 1500.));
    let (g, _, _) = lean(&f, &spec, None, Some(pin)).unwrap();
    assert!(g.version.trust.is_trusted());
    assert!(g.base.package.base().look.water_detail.is_empty());
    let all: Vec<usize> = (0..g.base.file.chunks.len()).collect();
    let load = |f: &MemoryFetch, indices: &[usize]| {
        let gf = g.fetch(f);
        ready(load_chunks(
            &gf,
            None::<&ChunkCache<MemoryStore>>,
            &g.base.manifest,
            &g.base.file,
            &g.base.file_url,
            indices,
            RangeParams::default(),
            &mut |_, _| {},
        ))
    };
    let (chunks, _) = load(&f, &all).unwrap();
    let wet = chunks
        .iter()
        .find(|c| c.bytes.windows(4).any(|p| p == b"WDET"))
        .unwrap();
    // Corruption of the optional section is still corruption of the
    // requested, hash-pinned part. It cannot be accepted as a fallback.
    let mut broken = e.fetch();
    let file = broken
        .files
        .values_mut()
        .find(|b| b.windows(4).any(|w| w == b"WDET"))
        .unwrap();
    let i = file.windows(4).position(|w| w == b"WDET").unwrap();
    file[i + 12] ^= 1;
    assert!(load(&broken, &[wet.index]).is_err());
    let mut resident = ResidentTiles::new(
        g.base.package,
        &g.base.file,
        Residency {
            fetch_radius: 0,
            keep_radius: 0,
            ..Default::default()
        },
    );
    for _ in 0..2 {
        assert_eq!(resident.update([1500., 1500.]), vec![(key, wet.index)]);
        resident.arrive(key, &wet.bytes).unwrap();
        let tile = resident.take_package().unwrap();
        assert_eq!(WaterTile::of(&tile, key), Some(&detail));
        assert_eq!(resident.resident_bytes(), tile.tile_bytes());
        resident.update([9500., 9500.]);
        assert!(!resident.is_resident(key));
        assert_eq!(resident.resident_bytes(), 0);
        assert!(resident.streamed().base().look.water_detail.is_empty());
    }
}

/// Optional local Earth import from docs/testing/water-detail.md. The
/// generated files and test signature exist only in the in-memory site.
#[test]
#[ignore = "requires OCW_WATER_PILOT pointing to a local 5 m UTM build"]
fn a_detailed_water_pilot_survives_both_arrival_orders() {
    use crate::stream::resident::{Residency, ResidentTiles};
    use ocw_world::water_detail::WaterTile;

    let input = std::env::var_os("OCW_WATER_PILOT").expect("set OCW_WATER_PILOT");
    let pkg = WorldPackage::from_bytes(&std::fs::read(input).unwrap()).unwrap();
    let (&centre, _) = pkg.look.water_detail.first_key_value().expect("a wet tile");
    let start = centre.origin(f64::from(pkg.tile_size_m)).map(|v| v + 500.);
    let mut earth = Earth::default();
    let pin = earth.merge("pilot", &pkg, NOW);
    let fetch = earth.fetch();
    let spec = spec_at("root.json", at(&pkg, start[0], start[1]));
    let (g, _, _) = lean(&fetch, &spec, None, Some(pin)).unwrap();
    assert!(g.version.trust.is_trusted());
    let mut resident = ResidentTiles::new(
        g.base.package.clone(),
        &g.base.file,
        Residency {
            fetch_radius: 8,
            keep_radius: 8,
            ..Default::default()
        },
    );
    let gf = g.fetch(&fetch);
    let cache = ready(ChunkCache::open(MemoryStore::default(), 64 << 20));
    for reverse in [false, true] {
        let mut wanted = resident.update(start);
        assert!(wanted.len() >= 2);
        let indices: Vec<_> = wanted.iter().map(|&(_, i)| i).collect();
        let before = object_requests(&fetch).len();
        let (chunks, _) = ready(load_chunks(
            &gf,
            Some(&cache),
            &g.base.manifest,
            &g.base.file,
            &g.base.file_url,
            &indices,
            RangeParams::default(),
            &mut |_, _| {},
        ))
        .unwrap();
        if reverse {
            assert_eq!(object_requests(&fetch).len(), before, "cold second read");
            wanted.reverse();
        } else {
            assert!(object_requests(&fetch).len() > before);
        }
        for (key, index) in wanted {
            let chunk = chunks.iter().find(|c| c.index == index).unwrap();
            resident.arrive(key, &chunk.bytes).unwrap();
        }
        let decoded = resident.take_package().unwrap();
        assert_eq!(decoded.look.water_detail.len(), pkg.look.water_detail.len());
        for (&key, original) in &pkg.look.water_detail {
            assert_eq!(WaterTile::of(&decoded, key), Some(original.as_ref()));
        }
        assert_eq!(resident.resident_bytes(), decoded.tile_bytes());
        resident.update([start[0] + 50_000., start[1]]);
        assert_eq!(resident.resident_bytes(), 0);
        assert!(resident.streamed().base().look.water_detail.is_empty());
    }
}
