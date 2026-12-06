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
    assert_eq!(w.package.to_bytes(), grid_package().to_bytes());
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
