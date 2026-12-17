//! A signed grid version ridden (spec 4.7.4 S-3c): the root's signature,
//! the block manifests' and every file's hash, the version pin of a ride
//! while `latest` moves on, the content-addressed cache across versions
//! and the offline start from the kept copy. Made-up worlds and keys only.

use std::path::{Path, PathBuf};

use super::*;
use crate::LoadOptions;
use crate::stream::cache::ready;
use crate::stream::file::LocalFiles;
use crate::stream::file::tests::grid_package;
use crate::stream::load::load_chunks;
use crate::stream::plan::RangeParams;
use crate::stream::{ChunkCache, MemoryStore};
use ocw_world::WorldPackage;
use ocw_world::grid::files::{INDEX_FORMAT, grid_files};
use ocw_world::grid::root;
use ocw_world::manifest::{RootKeyPair, SigningKeyPair, TrustStore, UnsignedPolicy};

const NOW: i64 = crate::load::tests::NOW;

fn keys(seed: u8) -> (RootKeyPair, SigningKeyPair) {
    let r = RootKeyPair::from_seed("Fictional grid root", [seed; 32]);
    let s = [seed.wrapping_add(1); 32];
    let cert = r.certify(
        "fictional grid signing",
        SigningKeyPair::public_key_of(s),
        NOW - 100,
        NOW + 10_000,
    );
    (r, SigningKeyPair::new(s, cert).unwrap())
}

/// Writes version `v` of the made-up grid into `dir/grid/<v>/` (root and
/// block manifests signed by `key`, or unsigned) and points
/// `dir/grid/latest` at it; `rebuilt`: one tile's ground raised (a tile
/// rebuilt in this version).
fn write_version(
    dir: &Path,
    v: &str,
    key: Option<&SigningKeyPair>,
    rebuilt: bool,
) -> (PathBuf, ZoneEntry) {
    let mut pkg = grid_package();
    if rebuilt {
        let t = pkg.tiles.values_mut().next().unwrap();
        for h in &mut t.heights {
            *h += 1.0;
        }
    }
    let pkg = WorldPackage::from_bytes(&pkg.to_bytes()).unwrap();
    let (zone, files) = grid_files(&pkg).unwrap();
    let vd = dir.join("grid").join(v);
    let write = |path: &str, bytes: &[u8]| {
        let p = vd.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    };
    for (path, bytes) in &files {
        write(path, bytes);
    }
    let index = GridIndex {
        format: INDEX_FORMAT,
        version: v.into(),
        source: pkg.name.clone(),
        zones: vec![zone.clone()],
    };
    let built = root::build(Some(&index), None, v, NOW).unwrap();
    for (path, bytes) in &built.files {
        write(path, bytes);
    }
    let json = match key {
        Some(k) => root::to_signed_json(&built.root, k),
        None => root::to_unsigned_json(&built.root),
    };
    write(root::ROOT_FILE, json.as_bytes());
    std::fs::write(dir.join("grid").join(root::LATEST_FILE), format!("{v}\n")).unwrap();
    (vd, zone)
}

fn opts(dir: &Path, trust: TrustStore) -> LoadOptions {
    LoadOptions {
        now_unix_s: NOW,
        ..LoadOptions::new(trust, crate::WorldCache::new(dir.join("cache")))
    }
}

fn params(trust: TrustStore) -> IndexParams {
    IndexParams {
        trust,
        now_unix_s: NOW,
        policy: UnsignedPolicy::Refuse,
    }
}

/// A signed version rides from this computer's files: trusted, named by
/// its root's hash, its blocks known; a tile or block whose hash is not
/// its block manifest's, a root changed by one byte, or – with
/// `--require-signed` – a root nobody here trusts: refused.
#[test]
fn a_signed_grid_version_rides_and_tampering_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(31);
    let (vd, zone) = write_version(tmp.path(), "2026.12.06", Some(&key), false);
    let trusted = opts(tmp.path(), TrustStore::new([rk.public()]));
    let spec = vd.to_str().unwrap();
    let w = crate::load_world(spec, &trusted).unwrap();
    assert!(w.trust.is_trusted(), "{}", w.trust);
    let root_bytes = std::fs::read(vd.join(root::ROOT_FILE)).unwrap();
    let root_sha = sha256(&root_bytes);
    assert_eq!(w.identity.content_hash, root_sha);
    let g = w.grid.clone().unwrap();
    assert_eq!(g.version, "2026.12.06");
    assert_eq!(g.root_sha256, Some(root_sha));
    assert_eq!(g.zone, "32N");
    assert_eq!(
        g.blocks,
        zone.blocks
            .iter()
            .map(|b| (b.name.clone(), b.sha256))
            .collect::<Vec<_>>()
    );
    // The zone loaded whole: the package's tiles, its roads as the keyed
    // blocks join them (cut at the 8 km line, spec 4.7.5 E1).
    let pkg = grid_package();
    assert_eq!(w.package.tiles, pkg.tiles);
    assert_eq!(
        w.package.graph.as_deref(),
        Some(&crate::stream::file::tests::grid_graph(&pkg))
    );
    // The grid's folder with `latest`: the version it names.
    let grid_dir = tmp.path().join("grid");
    let l = crate::load_world(grid_dir.to_str().unwrap(), &trusted).unwrap();
    assert_eq!(l.grid.unwrap().root_sha256, Some(root_sha));
    // A root nobody here trusts: a warning for a local build, refused with
    // --require-signed.
    let stranger = opts(tmp.path(), TrustStore::default());
    assert!(
        !crate::load_world(spec, &stranger)
            .unwrap()
            .trust
            .is_trusted()
    );
    let strict = LoadOptions {
        require_signed: true,
        ..stranger
    };
    assert!(crate::load_world(spec, &strict).is_err());
    // A tile file changed: its hash is not the block manifest's.
    let t = &zone.tiles[0];
    let tp = vd.join(&t.path);
    let good = std::fs::read(&tp).unwrap();
    let mut bad = good.clone();
    bad[(t.record.offset + 9) as usize] ^= 0xff;
    std::fs::write(&tp, &bad).unwrap();
    let e = crate::load_world(spec, &trusted).unwrap_err().to_string();
    assert!(e.contains("SHA-256") || e.contains("does not match"), "{e}");
    std::fs::write(&tp, &good).unwrap();
    // A block file changed.
    let b = &zone.blocks[0];
    let bp = vd.join(&b.path);
    let good_b = std::fs::read(&bp).unwrap();
    let mut bad_b = good_b.clone();
    let n = bad_b.len();
    bad_b[n - 3] ^= 0x01;
    std::fs::write(&bp, &bad_b).unwrap();
    let e = crate::load_world(spec, &trusted).unwrap_err().to_string();
    assert!(e.contains("block manifest"), "{e}");
    std::fs::write(&bp, &good_b).unwrap();
    // A root changed by one byte: refused even for a local build.
    let changed = String::from_utf8(root_bytes)
        .unwrap()
        .replacen("2026.12.06", "2026.12.07", 1);
    std::fs::write(vd.join(root::ROOT_FILE), changed).unwrap();
    let e = crate::load_world(spec, &trusted).unwrap_err().to_string();
    assert!(e.contains("signature"), "{e}");
    // Without its root key nothing can tell a changed root from a stranger's:
    // a local build's warning, as for packages (never trusted).
    let w = crate::load_world(spec, &opts(tmp.path(), TrustStore::default())).unwrap();
    assert!(!w.trust.is_trusted());
}

/// Spec 4.7.4 *One world version per ride*: a ride pins the version
/// `latest` named when it started and reads only that version's files
/// while `latest` moves on; the next ride opens the new one – and, with
/// the content-addressed cache, fetches only the tile that changed.
#[test]
fn a_ride_keeps_its_version_while_latest_moves_on() {
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(41);
    let p = params(TrustStore::new([rk.public()]));
    write_version(tmp.path(), "2026.12.05", Some(&key), false);
    let spec = format!("{}/grid/latest", tmp.path().display());
    let files = LocalFiles::default();
    let a = ready(open_base(&files, &spec, &p, None::<&MemoryStore>)).unwrap();
    assert_eq!(a.version.version, "2026.12.05");
    assert!(a.version.trust.is_trusted());
    // A newer version is published and `latest` moves on mid-ride.
    write_version(tmp.path(), "2026.12.06", Some(&key), true);
    let gf = a.fetch(LocalFiles::default());
    for c in &a.base.file.chunks {
        let r = ready(gf.get(&a.base.file_url, Some(c.offset..c.offset + c.size))).unwrap();
        assert_eq!(sha256(&r.body), c.sha256, "{}: still version A's", c.name);
    }
    // The next ride: the new version, one tile changed.
    let b = ready(open_base(&files, &spec, &p, None::<&MemoryStore>)).unwrap();
    assert_eq!(b.version.version, "2026.12.06");
    assert_ne!(b.version.root_sha256, a.version.root_sha256);
    assert_ne!(b.world_id(), a.world_id());
    let changed = a
        .base
        .file
        .chunks
        .iter()
        .zip(&b.base.file.chunks)
        .filter(|(x, y)| x.sha256 != y.sha256)
        .count();
    assert_eq!(changed, 1);
    // Content-addressed: version B's ride finds every unchanged tile in
    // the cache version A's ride filled, and fetches one.
    let store = MemoryStore::default();
    let cache = ready(ChunkCache::open(&store, 1 << 30));
    let all: Vec<usize> = (0..a.base.file.chunks.len()).collect();
    let (_, sa) = ready(load_chunks(
        &gf,
        Some(&cache),
        &a.base.manifest,
        &a.base.file,
        &a.base.file_url,
        &all,
        RangeParams::default(),
        &mut |_, _| {},
    ))
    .unwrap();
    assert_eq!(sa.network_chunks as usize, all.len());
    let gb = b.fetch(LocalFiles::default());
    let (got, sb) = ready(load_chunks(
        &gb,
        Some(&cache),
        &b.base.manifest,
        &b.base.file,
        &b.base.file_url,
        &all,
        RangeParams::default(),
        &mut |_, _| {},
    ))
    .unwrap();
    assert_eq!(
        (sb.cache_chunks as usize, sb.network_chunks),
        (all.len() - 1, 1)
    );
    assert_eq!(got.len(), all.len());
    assert_eq!(
        cache.index().entries.len(),
        all.len() + 1,
        "stored once each"
    );
}

/// No network.
struct Down;

impl RangeFetch for Down {
    async fn get(&self, url: &str, _: Option<Range<u64>>) -> Result<HttpResponse, String> {
        Err(format!("{url}: offline"))
    }
    fn online(&self) -> bool {
        false
    }
}

/// The version a ride pinned starts offline from the kept copy (the root,
/// the block manifests and the blocks in the device's store; the
/// signature checked again); nothing kept, a damaged copy or a key no
/// longer trusted: no ride.
#[test]
fn a_pinned_version_starts_offline_from_the_kept_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(51);
    let p = params(TrustStore::new([rk.public()]));
    write_version(tmp.path(), "2026.12.05", Some(&key), false);
    let spec = format!("{}/grid/latest#32N", tmp.path().display());
    let keep = MemoryStore::default();
    let online = ready(open_base(&LocalFiles::default(), &spec, &p, Some(&keep))).unwrap();
    assert!(!online.version.offline);
    let off = ready(open_base(&Down, &spec, &p, Some(&keep))).unwrap();
    assert!(off.version.offline);
    assert_eq!(off.version.root_sha256, online.version.root_sha256);
    assert_eq!(off.base.file, online.base.file);
    assert_eq!(
        off.base.package.base().graph,
        online.base.package.base().graph
    );
    // Nothing kept: no ride.
    assert!(ready(open_base(&Down, &spec, &p, Some(&MemoryStore::default()))).is_err());
    // The kept root is checked again.
    let e = ready(open_base(
        &Down,
        &spec,
        &params(TrustStore::default()),
        Some(&keep),
    ))
    .err()
    .unwrap();
    assert!(e.contains("unknown root"), "{e}");
    // A damaged kept root: not used.
    let sha = online.version.root_sha256.unwrap().to_string();
    keep.files.lock().unwrap().get_mut(&sha).unwrap().push(b' ');
    assert!(ready(open_base(&Down, &spec, &p, Some(&keep))).is_err());
}

/// Specs: a signed root, a grid's `latest`, the unsigned index.
#[test]
fn grid_sources() {
    let s = source_of("https://h.invalid/worlds/grid/2026.12.06/root.json#32N").unwrap();
    assert_eq!(s.kind, IndexKind::Root);
    assert_eq!(s.zone.as_deref(), Some("32N"));
    assert_eq!(s.dir, "https://h.invalid/worlds/grid/2026.12.06/");
    assert_eq!(
        source_of("https://h.invalid/worlds/grid/latest")
            .unwrap()
            .kind,
        IndexKind::Latest
    );
    // A package's `latest` is not a grid.
    assert!(source_of("https://h.invalid/worlds/pkg/li/latest").is_none());
    assert_eq!(source_of("g/grid.json").unwrap().kind, IndexKind::Unsigned);
    assert!(source_of("g/manifest.json").is_none());
    assert!(is_grid_url("w/root.json"));
    assert_ne!(pin_name("a"), pin_name("b"));
}

/// The session's version of a hosted grid (spec 4.7.4 S-3e): the same
/// site and grid, that version's root, the zone kept; nothing for a
/// folder that is no grid's, unsigned indexes, packages or bad names.
#[test]
fn the_sessions_version_of_a_hosted_grid() {
    let latest = "https://h.invalid:44433/worlds/grid/latest";
    assert_eq!(
        version_spec(latest, "2026.12.05").as_deref(),
        Some("https://h.invalid:44433/worlds/grid/2026.12.05/root.json")
    );
    assert_eq!(
        version_spec(
            "https://h.invalid/worlds/grid/2026.12.06/root.json#32N",
            "2026.12.05"
        )
        .as_deref(),
        Some("https://h.invalid/worlds/grid/2026.12.05/root.json#32N")
    );
    assert!(version_spec("https://h.invalid/worlds/x/2026.12.06/root.json", "a").is_none());
    assert!(version_spec("https://h.invalid/worlds/grid/v/grid.json", "a").is_none());
    assert!(version_spec(latest, "../etc").is_none());
    assert!(version_spec(latest, "").is_none());
    assert!(version_spec("https://h.invalid/worlds/pkg/li/manifest.json", "a").is_none());
}

/// A hosted grid streams over HTTP (spec 4.7.4 S-3e, the desktop's
/// `open_url` of a grid): `…/grid/latest` pins the newest version, its
/// signed root, manifests and blocks checked and its tiles streamed into
/// the content-addressed disk cache; the session's older version opens
/// by its root's hash from the same site (another root refused before a
/// block is read) and fetches only the tile the two versions do not
/// share; with the site down the last pinned version starts offline; an
/// untrusted root is refused (never an unsigned grid from the network).
#[test]
fn a_hosted_grid_streams_over_http_and_follows_the_sessions_version() {
    use crate::stream::file::tests::take_n;
    use crate::stream::file::{HttpOpen, OpenParams, open_grid_http};
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(41);
    write_version(tmp.path(), "2026.12.05", Some(&key), false);
    let (vb, _) = write_version(tmp.path(), "2026.12.06", Some(&key), true);
    let root_a = sha256(&std::fs::read(tmp.path().join("grid/2026.12.05/root.json")).unwrap());
    let root_b = sha256(&std::fs::read(vb.join(root::ROOT_FILE)).unwrap());
    let server = crate::serve::RangeServer::dir(tmp.path(), "127.0.0.1:0").unwrap();
    let cache = tmp.path().join("cache");
    let open = |spec: &str, trust: TrustStore, expect| {
        open_grid_http(
            spec,
            HttpOpen {
                trust,
                now_unix_s: NOW,
                cache_dir: cache.join(crate::stream::disk::STREAM_DIR),
                cache_budget: 1 << 30,
                pinned: None,
                http: crate::http::HttpRangeFetch::new(crate::http::HttpConfig::fast(
                    crate::http::HostList::local_only(),
                )),
            },
            OpenParams::default(),
            expect,
            &mut |_| {},
        )
    };
    let trust = TrustStore::new([rk.public()]);
    let latest = format!("{}/grid/latest", server.url());
    // Untrusted: refused.
    assert!(open(&latest, TrustStore::default(), None).is_err());
    // The newest version, pinned.
    let mut b = open(&latest, trust.clone(), None).unwrap();
    assert!(b.world.trust.is_trusted(), "{}", b.world.trust);
    assert_eq!(b.world.identity.content_hash, root_b);
    let gb = b.world.grid.clone().unwrap();
    assert_eq!(
        (gb.version.as_str(), gb.root_sha256),
        ("2026.12.06", Some(root_b))
    );
    let all: Vec<(ocw_world::package::TileKey, usize)> =
        crate::stream::plan::tile_chunks(&b.base.file)
            .iter()
            .map(|(k, i)| (*k, *i))
            .collect();
    let tiles =
        |log: &[crate::serve::Logged]| log.iter().filter(|l| l.path.ends_with(".ocwtile")).count();
    let svc = b.serve();
    svc.request(&all);
    for (k, r) in take_n(&svc, all.len()) {
        assert!(r.is_ok(), "tile {k:?}: {r:?}");
    }
    drop(svc);
    let reads_b = tiles(&server.log());
    assert!(
        reads_b >= all.len(),
        "{reads_b} reads for {} tiles",
        all.len()
    );
    // The session's version A by its root's hash; another root for that
    // spec is refused.
    let spec_a = version_spec(&latest, "2026.12.05").unwrap();
    let e = open(&spec_a, trust.clone(), Some(root_b)).err().unwrap();
    assert!(e.contains("not the session's world version"), "{e}");
    let mut a = open(&spec_a, trust.clone(), Some(root_a)).unwrap();
    assert_eq!(a.world.identity.content_hash, root_a);
    assert_eq!(a.world.grid.as_ref().unwrap().version, "2026.12.05");
    let svc = a.serve();
    svc.request(&all);
    for (k, r) in take_n(&svc, all.len()) {
        assert!(r.is_ok(), "tile {k:?}: {r:?}");
    }
    drop(svc);
    // Only the tile rebuilt in B differs: the others came from the
    // content-addressed cache.
    let reads_a = tiles(&server.log()) - reads_b;
    assert!(
        (1..all.len()).contains(&reads_a),
        "{reads_a} tile reads for version A ({} tiles)",
        all.len()
    );
    // Offline: the version `latest` pinned last starts from the kept copy.
    server.set_down(true);
    let off = open(&latest, trust, None).unwrap();
    assert_eq!(off.world.identity.content_hash, root_b);
}

/// Spec 4.7.4 *The browser's lean grid ride*: a free ride opens a signed
/// grid zone with only the graph blocks around its start (the root and
/// manifests checked as for the whole zone), the progress counting
/// them; the next block comes as the rider nears it – fetched, checked
/// against the block manifest, kept – and the part grows to the whole
/// graph, its road ending at the block line until then (a frontier) and
/// named by the zone's road identity throughout (what the server speaks,
/// spec 4.7.5 E1); a block that does not match its manifest is refused.
#[test]
fn a_lean_ride_opens_the_blocks_around_its_start_and_grows() {
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(61);
    let p = params(TrustStore::new([rk.public()]));
    let (vd, zone) = write_version(tmp.path(), "2026.12.14", Some(&key), false);
    assert_eq!(zone.blocks.len(), 2);
    let spec = format!("{}#32N", vd.join(root::ROOT_FILE).display());
    let keep = MemoryStore::default();
    let mut seen = Vec::new();
    let (g, lean, mut part) = ready(open_lean(
        &LocalFiles::default(),
        &spec,
        &p,
        Some(&keep),
        None,
        Some([100.0, 1500.0]),
        &mut |b| {
            seen.push((
                b.done,
                b.wanted.len(),
                b.done_bytes,
                b.zone_blocks,
                b.line(),
            ))
        },
    ))
    .unwrap();
    assert!(g.version.trust.is_trusted());
    assert!(!g.whole_graph);
    assert_eq!(part.blocks().len(), 1, "only the start's block");
    assert_eq!(seen.first().map(|s| (s.0, s.1, s.3)), Some((0, 1, 2)));
    let last = seen.last().unwrap().clone();
    assert_eq!((last.0, last.1), (1, 1));
    assert!(last.2 > 0, "its bytes counted");
    assert!(
        last.4.contains(": map blocks 1 of 1, ") && last.4.ends_with("(0 from cache)"),
        "{}",
        last.4
    );
    // The base: the part's graph (the road up to the block line, where
    // it waits for the next block), its tiles stream as the whole zone's.
    let whole = crate::stream::file::tests::grid_graph(&grid_package());
    let base_graph = g.base.package.base().graph.clone().unwrap();
    assert_eq!(base_graph.edges.len(), 1);
    assert_eq!(whole.edges.len(), 2, "the road in two pieces");
    assert_eq!(part.frontier().len(), 1, "the cut point at the line");
    assert_eq!(g.base.package.head.tile_count as usize, zone.tiles.len());
    assert_eq!(part.numbering().fingerprint, zone.road_identity());
    // The rider nears the next block.
    let want = lean.wanted(&part, [1900.0, 1500.0]);
    assert_eq!(want.len(), 1);
    assert!(lean.wanted(&part, [100.0, 1500.0]).len() <= 1);
    let b = &lean.zone.blocks[want[0]];
    let (bytes, cached) = ready(fetch_block(
        &LocalFiles::default(),
        &lean.base_url,
        b,
        Some(&keep),
        true,
    ))
    .unwrap();
    assert!(!cached, "fetched");
    assert!(keep.names().contains(&b.sha256.to_string()), "kept");
    let (_, again) = ready(fetch_block(
        &LocalFiles::default(),
        &lean.base_url,
        b,
        Some(&keep),
        true,
    ))
    .unwrap();
    assert!(again, "the second time from the store");
    let mut base = g.base.package;
    let (_, grew) = ocw_world::grid::assemble::grow_part_into(
        &mut part,
        &mut base,
        lean.read(&[bytes]).unwrap(),
    )
    .unwrap();
    assert!(grew && part.is_whole());
    assert!(lean.wanted(&part, [1900.0, 1500.0]).is_empty());
    let net = ocw_world::RoadNetwork::new(base.base().graph.clone().unwrap())
        .with_wire_numbering(Some(std::sync::Arc::new(part.numbering().clone())));
    assert_eq!(net.fingerprint(), zone.road_identity());
    let grown = base.base().graph.clone().unwrap();
    assert_eq!(grown.edges.len(), whole.edges.len());
    assert!((grown.total_length_m() - whole.total_length_m()).abs() < 1e-6);
    // A block file changed on the site: refused.
    let bp = vd.join(&b.path);
    let mut bad = std::fs::read(&bp).unwrap();
    let n = bad.len();
    bad[n - 3] ^= 0x01;
    std::fs::write(&bp, &bad).unwrap();
    let e = ready(fetch_block(
        &LocalFiles::default(),
        &lean.base_url,
        b,
        None::<&MemoryStore>,
        true,
    ))
    .unwrap_err();
    assert!(e.contains("block manifest"), "{e}");
}

/// A route stored as `ocw-graph-route` text on the whole grid zone (spec
/// 4.7.4 *The route list in the root*: what a route library can ship for a
/// grid) loads unchanged in a lean load of the same version – the same
/// stable edge ids, the same graph fingerprint – and the root's route list
/// is read from the root alone, before any block manifest or block.
#[test]
fn a_graph_route_of_the_whole_zone_loads_unchanged_in_a_lean_load() {
    use ocw_world::graph_route::{GraphRoute, RouteStep};
    let tmp = tempfile::tempdir().unwrap();
    let (rk, key) = keys(63);
    let p = params(TrustStore::new([rk.public()]));
    let (vd, zone) = write_version(tmp.path(), "2026.12.15", Some(&key), false);
    let spec = format!("{}#32N", vd.join(root::ROOT_FILE).display());
    // The whole zone: the route matched there, kept as text with the
    // whole graph's name and fingerprint.
    let whole = ready(open_base(
        &LocalFiles::default(),
        &spec,
        &p,
        None::<&MemoryStore>,
    ))
    .unwrap();
    assert!(whole.whole_graph);
    let whole_net = ocw_world::RoadNetwork::new(whole.base.package.base().graph.clone().unwrap())
        .with_package_junctions(whole.base.package.base());
    // The road's piece in the start's block (it is cut at the 8 km line,
    // spec 4.7.5 E1; a route reaching past it needs the next block).
    let first = whole_net
        .graph()
        .edges
        .iter()
        .find(|e| e.points[0] == [100.0, 1500.0])
        .unwrap()
        .id;
    let route = GraphRoute {
        name: "Ada's ride to the line".into(),
        steps: vec![RouteStep::Edge {
            id: first,
            from_m: 200.0,
            to_m: 1800.0,
        }],
        is_loop: false,
        off_road: Default::default(),
    };
    let plan = route.resolve(&whole_net).unwrap();
    let stored = GraphRoute::from_plan(&plan, &whole_net);
    let text = stored.to_text(Some((&zone.name, whole_net.fingerprint())));
    // A lean load around the route's start: one block of two.
    let keep = MemoryStore::default();
    let (g, _lean, part) = ready(open_lean(
        &LocalFiles::default(),
        &spec,
        &p,
        Some(&keep),
        None,
        Some([300.0, 1500.0]),
        &mut |_| {},
    ))
    .unwrap();
    assert_eq!(part.blocks().len(), 1, "only the start's block");
    let lean_net = ocw_world::RoadNetwork::new(g.base.package.base().graph.clone().unwrap())
        .with_wire_numbering(Some(std::sync::Arc::new(part.numbering().clone())));
    let (loaded, package) = GraphRoute::parse(&text).unwrap();
    let (name, fp) = package.expect("the text names its graph");
    assert_eq!(name, zone.name);
    assert_eq!(fp, lean_net.fingerprint(), "the same graph fingerprint");
    assert_eq!(loaded.steps, stored.steps, "the same edge ids and metres");
    let lean_plan = loaded
        .resolve(&lean_net)
        .expect("resolves on the lean load");
    assert!((lean_plan.length_m() - plan.length_m()).abs() < 1e-6);
    assert_eq!(
        GraphRoute::from_plan(&lean_plan, &lean_net).to_text(Some((&name, fp))),
        text,
        "unchanged"
    );
    // The root's route list alone: no block manifest, no block read.
    let files = LocalFiles::default();
    let r = ready(root_routes(&files, &spec, &p, None::<&MemoryStore>)).unwrap();
    let root_len = std::fs::metadata(vd.join(root::ROOT_FILE)).unwrap().len();
    assert_eq!(
        files.read_bytes.load(std::sync::atomic::Ordering::Relaxed),
        root_len,
        "the root only"
    );
    assert_eq!(r.version, "2026.12.15");
    assert_eq!(r.zone, "32N");
    assert_eq!(r.routes, zone.routes, "the cut's list, signed in the root");
    assert_eq!(
        r.world_id,
        world_id_of(&zone, "2026.12.15", Some(r.root_sha256))
    );
    assert_eq!(
        g.base.manifest.id, r.world_id,
        "the ride's id is the list's"
    );
    // An untrusted root: refused.
    let e = ready(root_routes(
        &LocalFiles::default(),
        &spec,
        &params(TrustStore::default()),
        None::<&MemoryStore>,
    ))
    .unwrap_err();
    assert!(e.contains("root manifest"), "{e}");
}
