//! The signed root and block manifests of a version (spec 4.7.4 S-3c), on
//! the made-up package of the grid's tests.

use super::*;
use crate::grid::root::{
    self, BlockManifest, ROOT_FORMAT, RootError, Square, build, changed_files, open_root,
    to_signed_json, to_unsigned_json,
};
use crate::lod::index::{LodEntry, LodIndex, licence_srtm};
use crate::lod::{Level, LodName};
use crate::manifest::{
    RootKeyPair, SigningKeyPair, TrustStore, UnsignedPolicy, VerifyError, sha256,
};

const NOW: i64 = 1_800_000_000;

fn keys(seed: u8) -> (RootKeyPair, SigningKeyPair) {
    let root = RootKeyPair::from_seed("Fictional root", [seed; 32]);
    let s = [seed.wrapping_add(1); 32];
    let cert = root.certify(
        "fictional signing",
        SigningKeyPair::public_key_of(s),
        NOW - 100,
        NOW + 1000,
    );
    (root, SigningKeyPair::new(s, cert).unwrap())
}

fn grid() -> GridIndex {
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let (zone, _) = grid_files(&pkg).unwrap();
    GridIndex {
        format: INDEX_FORMAT,
        version: "test".into(),
        source: pkg.name,
        zones: vec![zone],
    }
}

/// A pyramid with tiles in two squares (one of them away from the level-0
/// tiles: the DEM's far view).
fn pyramid() -> LodIndex {
    let mut tiles = Vec::new();
    for (level, e, n) in [
        (Level::L1, 456, 5424),
        (Level::L1, 460, 5424),
        (Level::L2, 448, 5424),
        (Level::L2, 512, 5424),
    ] {
        let name = LodName {
            level,
            zone: z32(),
            e_km: e,
            n_km: n,
        };
        let bytes = format!("made-up far tile {}", name.name()).into_bytes();
        tiles.push(LodEntry {
            name: name.name(),
            path: name.path(),
            size: bytes.len() as u64,
            sha256: sha256(&bytes),
            from: "dem".into(),
            sea: false,
        });
    }
    tiles.sort_by(|a, b| a.name.cmp(&b.name));
    LodIndex {
        source: "Fictional Far + SRTM".into(),
        licences: vec![licence_srtm()],
        tiles,
        ..LodIndex::default()
    }
}

fn manifests(built: &root::BuiltRoot) -> BTreeMap<String, Vec<u8>> {
    built.files.iter().cloned().collect()
}

fn open_all(
    bytes: &[u8],
    files: &BTreeMap<String, Vec<u8>>,
    trust: &TrustStore,
    policy: UnsignedPolicy,
) -> Result<root::RootIndex, String> {
    let o = open_root(bytes, trust, NOW, policy)?;
    let mut ms = Vec::new();
    for r in &o.root.manifests {
        ms.push(o.manifest(r, &files[&r.path])?);
    }
    o.index(&ms)
}

/// The root and block manifests of a version give back exactly the grid's
/// and the pyramid's indexes, signed by a trusted key; the squares are
/// 64 km on the zone's lines.
#[test]
fn a_signed_root_gives_back_the_grid_and_the_pyramid() {
    let (root_key, key) = keys(3);
    let trust = TrustStore::new([root_key.public()]);
    let (g, l) = (grid(), pyramid());
    let built = build(Some(&g), Some(&l), "2026.12.06", NOW).unwrap();
    let mut want_squares: BTreeSet<String> = g.zones[0]
        .tiles
        .iter()
        .map(|t| Square::of_tile(&GridTile::parse(&t.name).unwrap()).name())
        .collect();
    want_squares.extend(
        l.tiles
            .iter()
            .map(|t| Square::of_lod(&LodName::parse(&t.name).unwrap()).name()),
    );
    assert!(want_squares.contains("32N/512/5376/64"));
    assert_eq!(
        built
            .root
            .manifests
            .iter()
            .map(|m| m.square.clone())
            .collect::<BTreeSet<_>>(),
        want_squares,
        "one manifest per square with files"
    );
    let json = to_signed_json(&built.root, &key);
    let files = manifests(&built);
    let back = open_all(json.as_bytes(), &files, &trust, UnsignedPolicy::Refuse).unwrap();
    let mut want = g.clone();
    want.version = "2026.12.06".into();
    want.source = format!("{} + {}", g.source, l.source);
    assert_eq!(back.grid.as_ref(), Some(&want));
    let lod = back.lod.unwrap();
    assert_eq!(lod.tiles, l.tiles);
    assert_eq!(lod.licences, l.licences);
    let o = open_root(json.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap();
    assert!(o.trust.is_trusted(), "{}", o.trust);
    assert_eq!(o.sha256, sha256(json.as_bytes()));
    // Squares: names and their round trip.
    let sq = Square::of_tile(&GridTile::parse("32N/456/5427").unwrap());
    assert_eq!(sq.name(), "32N/448/5376/64");
    assert_eq!(Square::parse(&sq.name()), Some(sq));
    assert_eq!(Square::parse("32N/450/5376/64"), None, "off the lines");
    // A pyramid alone (a package world's far view) is a root too.
    let only = build(None, Some(&l), "lod-only", NOW).unwrap();
    let j = to_signed_json(&only.root, &key);
    let back = open_all(
        j.as_bytes(),
        &manifests(&only),
        &trust,
        UnsignedPolicy::Refuse,
    )
    .unwrap();
    assert!(back.grid.is_none());
    assert_eq!(back.lod.unwrap().tiles, l.tiles);
}

/// A changed byte in the root, a root by an unknown or revoked key, an
/// unsigned root without the switch, a block manifest that is not the
/// root's or lists a file outside its square: refused.
#[test]
fn tampered_untrusted_or_unsigned_roots_and_manifests_are_refused() {
    let (root_key, key) = keys(3);
    let trust = TrustStore::new([root_key.public()]);
    let built = build(Some(&grid()), Some(&pyramid()), "v1", NOW).unwrap();
    let files = manifests(&built);
    let json = to_signed_json(&built.root, &key);
    // A changed byte in the signed part: a bad signature, refused even with
    // the unsigned switch.
    let bad = json.replacen("\"v1\"", "\"v2\"", 1);
    assert_ne!(bad, json);
    for policy in [UnsignedPolicy::Refuse, UnsignedPolicy::Warn] {
        let e = open_root(bad.as_bytes(), &trust, NOW, policy).unwrap_err();
        assert!(
            matches!(e, RootError::Verify(VerifyError::BadSignature(_))),
            "{e}"
        );
    }
    // An unknown root: refused, a warning only with the switch.
    let (other, other_key) = keys(40);
    let foreign = to_signed_json(&built.root, &other_key);
    let e = open_root(foreign.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap_err();
    assert!(
        matches!(e, RootError::Verify(VerifyError::UnknownRoot(_))),
        "{e}"
    );
    let o = open_root(foreign.as_bytes(), &trust, NOW, UnsignedPolicy::Warn).unwrap();
    assert!(!o.trust.is_trusted());
    // A revoked key: refused always.
    let revoked = TrustStore {
        roots: vec![root_key.public(), other.public()],
        revoked: vec![key.claims().key_id],
    };
    for policy in [UnsignedPolicy::Refuse, UnsignedPolicy::Warn] {
        let e = open_root(json.as_bytes(), &revoked, NOW, policy).unwrap_err();
        assert!(
            matches!(e, RootError::Verify(VerifyError::Revoked(_))),
            "{e}"
        );
    }
    // Unsigned: only with the switch.
    let plain = to_unsigned_json(&built.root);
    let e = open_root(plain.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap_err();
    assert!(matches!(e, RootError::Verify(VerifyError::Unsigned)), "{e}");
    assert!(open_all(plain.as_bytes(), &files, &trust, UnsignedPolicy::Warn).is_ok());
    // A block manifest changed by one byte: not the root's.
    let o = open_root(json.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap();
    let r = o.root.manifests.iter().find(|m| m.tiles > 0).unwrap();
    let mut m = files[&r.path].clone();
    let i = m.iter().position(|&b| b == b'0').unwrap();
    m[i] = b'1';
    assert!(o.manifest(r, &m).unwrap_err().contains("SHA-256"));
    // The other square's manifest in this one's place.
    let other = o
        .root
        .manifests
        .iter()
        .find(|m| m.square != r.square)
        .unwrap();
    let other_m = &files[&other.path];
    assert!(o.manifest(r, other_m).is_err());
    // A manifest that lists a tile outside its square (a forged one under a
    // root that names it): refused.
    let mut forged: BlockManifest = serde_json::from_slice(&files[&r.path]).unwrap();
    forged.tiles[0].name = "32N/600/5427".into();
    let fb = forged.to_bytes();
    let mut fr = r.clone();
    fr.size = fb.len() as u64;
    fr.sha256 = sha256(&fb);
    assert!(o.manifest(&fr, &fb).unwrap_err().contains("outside"));
    // A missing manifest: no index.
    let first = o.manifest(r, &files[&r.path]).unwrap();
    assert!(o.index(&[first]).unwrap_err().contains("missing"));
    // A newer format: "please update".
    let mut newer = built.root.clone();
    newer.format = ROOT_FORMAT + 1;
    let e = open_root(
        to_signed_json(&newer, &key).as_bytes(),
        &trust,
        NOW,
        UnsignedPolicy::Warn,
    )
    .unwrap_err();
    assert!(e.to_string().contains("update"), "{e}");
}

/// A block manifest holds no version: a square whose files did not change
/// has the same manifest (and hash) in the next version, and a client on
/// the old version fetches only the files that changed.
#[test]
fn an_unchanged_square_keeps_its_manifest_and_only_changed_files_are_new() {
    let (g, l) = (grid(), pyramid());
    let a = build(Some(&g), Some(&l), "2026.12.05", NOW).unwrap();
    let mut g2 = g.clone();
    let changed = &mut g2.zones[0].tiles[3];
    changed.sha256 = sha256(b"a rebuilt tile");
    let changed_path = changed.path.clone();
    let b = build(Some(&g2), Some(&l), "2026.12.06", NOW + 10).unwrap();
    let sq = |x: &root::BuiltRoot, s: &str| {
        x.root
            .manifests
            .iter()
            .find(|m| m.square == s)
            .unwrap()
            .clone()
    };
    let changed_sq = Square::of_tile(&GridTile::parse(&g2.zones[0].tiles[3].name).unwrap()).name();
    assert_ne!(sq(&a, &changed_sq).sha256, sq(&b, &changed_sq).sha256);
    assert_eq!(
        sq(&a, "32N/512/5376/64"),
        sq(&b, "32N/512/5376/64"),
        "the far square did not change"
    );
    let parse = |x: &root::BuiltRoot| -> Vec<BlockManifest> {
        x.files
            .iter()
            .map(|(_, b)| serde_json::from_slice(b).unwrap())
            .collect()
    };
    let diff = changed_files(&parse(&a), &parse(&b));
    assert_eq!(diff.len(), 1);
    assert_eq!(diff[0].0, changed_path);
    // The same build again gives the same root.
    let again = build(Some(&g), Some(&l), "2026.12.05", NOW).unwrap();
    assert_eq!(again.root, a.root);
    assert!(root::check_version("../x").is_err());
    assert_eq!(root::read_latest("2026.12.06\n").unwrap(), "2026.12.06");
}

/// Spec 4.7.5 E4: the name index of a version is listed in the root by
/// square and level beside the square manifests, which keep their bytes
/// and hashes (an app before it reads the same manifests and ignores the
/// names); each file is the root's by SHA-256 and reads back.
#[test]
fn the_name_index_is_listed_beside_unchanged_square_manifests() {
    use crate::grid::names;
    let (root_key, key) = keys(3);
    let trust = TrustStore::new([root_key.public()]);
    let (g, l) = (grid(), pyramid());
    let plain = build(Some(&g), Some(&l), "v1", NOW).unwrap();
    let mut with = build(Some(&g), Some(&l), "v1", NOW).unwrap();
    let pkg = WorldPackage::from_bytes(&package().to_bytes()).unwrap();
    let frame = super::cut::grid_frame(&pkg).unwrap();
    let files = names::build(&frame, pkg.graph.as_deref(), pkg.places.as_ref());
    assert!(!files.is_empty());
    with.add_names(&files);
    assert_eq!(
        with.root.manifests, plain.root.manifests,
        "square manifests unchanged"
    );
    assert_eq!(with.root.names.len(), files.len());
    let json = to_signed_json(&with.root, &key);
    let o = open_root(json.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap();
    assert_eq!(o.root.names, with.root.names);
    let all = manifests(&with);
    for r in &o.root.names {
        let b = &all[&r.path];
        assert_eq!((b.len() as u64, sha256(b)), (r.size, r.sha256));
        let f = names::read(b).unwrap();
        assert_eq!(f.square.name(), r.square);
        assert_eq!(f.level.code(), r.level);
        assert_eq!(
            (f.places.len() as u32, f.roads.len() as u32),
            (r.places, r.roads)
        );
    }
    assert!(o.root.names.iter().any(|r| r.places > 0) && o.root.names.iter().any(|r| r.roads > 0));
    // A root without names (signed before) reads with none.
    let old = to_signed_json(&plain.root, &key);
    assert!(!old.contains("\"names\""));
    let o = open_root(old.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap();
    assert!(o.root.names.is_empty());
}
