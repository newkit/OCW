//! The earth root (spec 4.7.5 *E4b – built*): its format, the merge of
//! regions and the checks of a reader, on made-up regions.

use std::collections::BTreeMap;

use crate::geo::UtmZone;
use crate::grid::earth::{
    self, BorderVertex, BuiltStamp, CoverageBitmap, EarthMerge, EarthRoot, EarthVersion,
    RegionSquares, SuperKey, check_super, merge, open_earth, parse_contracts,
};
use crate::grid::files::{BlockEntry, Part, TileEntry};
use crate::grid::root::{BlockManifest, RootError, Square, check_manifest};
use crate::lod::index::{LodEntry, licence_srtm};
use crate::lod::{Level, LodName};
use crate::manifest::{
    RootKeyPair, Sha256Hash, SigningKeyPair, TrustStore, UnsignedPolicy, VerifyError, sha256,
};

const NOW: i64 = 1_800_000_000; // 2027-01-15

fn keys() -> (RootKeyPair, SigningKeyPair) {
    let root = RootKeyPair::from_seed("Fictional earth root", [41; 32]);
    let s = [42; 32];
    let cert = root.certify(
        "fictional earth signing",
        SigningKeyPair::public_key_of(s),
        NOW - 100,
        NOW + 100_000,
    );
    (root, SigningKeyPair::new(s, cert).unwrap())
}

fn zone(s: &str) -> UtmZone {
    UtmZone::parse(s).unwrap()
}

fn sha_of(text: &str) -> Sha256Hash {
    sha256(text.as_bytes())
}

/// A made-up square manifest: 8 km blocks and the tiles of their first
/// row, an L1 far tile over another corner; `tag` changes the files'
/// content (a rebuild).
fn square(z: &str, e: i32, n: i32, blocks: &[(i32, i32)], tag: &str) -> BlockManifest {
    let sq = Square::containing(zone(z), e, n);
    let mut m = BlockManifest::empty(&sq);
    for &(be, bn) in blocks {
        let name = format!("{z}/{be}/{bn}/8");
        m.blocks.push(BlockEntry {
            path: format!("blocks/{z}/{be}_{bn}_8.ocwblock"),
            size: 100,
            sha256: sha_of(&format!("{name} {tag}")),
            tiles: 64,
            name,
        });
        for i in 0..2 {
            let name = format!("{z}/{}/{bn}", be + i);
            let part = Part {
                offset: 0,
                size: 10,
                sha256: sha_of(&name),
            };
            m.tiles.push(TileEntry {
                path: format!("tiles/{z}/{}_{bn}.ocwtile", be + i),
                size: 50,
                sha256: sha_of(&format!("{name} {tag}")),
                record: part,
                sections: part,
                ortho: None,
                stream: None,
                overlap: false,
                name,
            });
        }
    }
    let far = LodName {
        level: Level::L1,
        zone: zone(z),
        e_km: sq.e_km + 60,
        n_km: sq.n_km + 60,
    };
    m.lod.push(LodEntry {
        name: far.name(),
        path: far.path(),
        size: 20,
        sha256: sha_of(&format!("{} {tag}", far.name())),
        from: "dem".into(),
        sea: false,
    });
    m.set_min_app();
    m
}

fn region(name: &str, manifests: Vec<BlockManifest>, enrich: bool) -> RegionSquares {
    RegionSquares {
        name: name.into(),
        title: format!("Fictional {name}"),
        routes: Vec::new(),
        version: format!("{name}-v1"),
        root_sha256: sha_of(name),
        source: format!("Fictional {name}"),
        manifests: manifests
            .into_iter()
            .map(|m| {
                let b = m.to_bytes();
                (m, b)
            })
            .collect(),
        names: Vec::new(),
        licences: vec![licence_srtm()],
        border: Vec::new(),
        built: Some(BuiltStamp {
            osm: "2026-12-14".into(),
            dem: "Fictional DEM".into(),
            builder: "0.2.14".into(),
            region: name.into(),
            region_version: format!("{name}-v1"),
        }),
        enrich,
    }
}

/// An earth folder in memory: the files and the newest root.
#[derive(Default)]
struct Folder {
    files: BTreeMap<String, Vec<u8>>,
    root: Option<(EarthRoot, Sha256Hash)>,
}

impl Folder {
    fn merge(&mut self, r: &RegionSquares, at: i64) -> EarthMerge {
        let files = self.files.clone();
        let mut read = |p: &str| files.get(p).cloned().ok_or_else(|| format!("{p}: missing"));
        let out = merge(self.root.as_ref().map(|(r, s)| (r, *s)), &mut read, r, at).unwrap();
        for (p, b) in &out.files {
            self.files.insert(p.clone(), b.clone());
        }
        let (_, key) = keys();
        let json = earth::to_signed_json(&out.root, &key);
        self.root = Some((out.root.clone(), sha256(json.as_bytes())));
        self.files.insert("root.json".into(), json.into_bytes());
        out
    }

    fn open(&self) -> earth::OpenedEarth {
        let (rk, _) = keys();
        open_earth(
            &self.files["root.json"],
            &TrustStore::new([rk.public()]),
            NOW,
            UnsignedPolicy::Refuse,
        )
        .unwrap()
    }

    /// Every square manifest of the earth, checked from the root down.
    fn manifests(&self) -> BTreeMap<String, (Sha256Hash, BlockManifest)> {
        let o = self.open();
        let mut out = BTreeMap::new();
        for s in &o.root.supers {
            let sup = o.super_square(s, &self.files[&s.path]).unwrap();
            for r in &sup.squares {
                let m = o.manifest(r, &self.files[&r.path]).unwrap();
                out.insert(r.square.clone(), (r.sha256, m));
            }
        }
        out
    }

    fn super_hash(&self, key: &str) -> Option<Sha256Hash> {
        let (r, _) = self.root.as_ref()?;
        r.supers.iter().find(|s| s.key == key).map(|s| s.sha256)
    }
}

#[test]
fn versions_are_monotonic_by_day_and_number() {
    let v = EarthVersion::parse("2026.12.20.3").unwrap();
    assert_eq!(v.to_string(), "2026.12.20.3");
    for bad in [
        "2026.12.20",
        "2026.13.01.1",
        "2026.12.20.0",
        "x.1.1.1",
        "2026.12.20.1.1",
    ] {
        assert_eq!(EarthVersion::parse(bad), None, "{bad}");
    }
    // 2027-01-15 (NOW): a new day starts at .1; the same day, or a clock
    // behind, counts on.
    assert_eq!(EarthVersion::next(None, NOW).to_string(), "2027.01.15.1");
    assert_eq!(EarthVersion::next(Some(v), NOW).to_string(), "2027.01.15.1");
    let today = EarthVersion::next(None, NOW);
    assert_eq!(
        EarthVersion::next(Some(today), NOW + 60).to_string(),
        "2027.01.15.2"
    );
    let ahead = EarthVersion::parse("2027.02.01.4").unwrap();
    assert_eq!(
        EarthVersion::next(Some(ahead), NOW).to_string(),
        "2027.02.01.5"
    );
    assert!(EarthVersion::next(Some(ahead), NOW) > ahead);
}

#[test]
fn super_squares_are_zone_times_eight_degree_bands() {
    // The Black Forest north (48.5° N) and Andorra (42.5° N), Tenerife (28° N).
    let bf = Square::containing(zone("32N"), 448, 5376);
    assert_eq!(SuperKey::of_square(&bf).name(), "32N/48");
    let ad = Square::containing(zone("31N"), 377, 4706);
    assert_eq!(SuperKey::of_square(&ad).name(), "31N/40");
    let tf = Square::containing(zone("28N"), 350, 3130);
    assert_eq!(SuperKey::of_square(&tf).name(), "28N/24");
    for s in [bf, ad, tf] {
        let k = SuperKey::of_square(&s);
        assert!(k.holds(&s));
        assert_eq!(SuperKey::parse(&k.name()), Some(k));
    }
    assert!(!SuperKey::of_square(&bf).holds(&ad));
    assert_eq!(SuperKey::parse("32N/47"), None);
    assert_eq!(SuperKey::parse("32n/48"), None);
}

#[test]
fn the_format_round_trips_signed_from_the_root_down() {
    let mut f = Folder::default();
    let mut r = region(
        "fictional-north",
        vec![square("32N", 448, 5376, &[(448, 5376), (456, 5376)], "a")],
        true,
    );
    r.border = parse_contracts(
        "ocw-border-contracts 1\nblock 32N/448/5376/8\n\
         c 00000000000000aa 456000000 5380000000 512345 -12000\n\
         c 00000000000000ab 456000000 5381000000 513000 -\n",
    )
    .unwrap();
    let out = f.merge(&r, NOW);
    assert!(out.changed);
    assert_eq!(out.root.version, "2027.01.15.1");
    assert_eq!(out.root.min_app.as_deref(), Some("0.2.15"));
    assert_eq!(out.squares_written, ["32N/448/5376/64"]);
    let o = f.open();
    assert_eq!(o.root, out.root);
    assert_eq!(o.root.supers.len(), 1);
    assert_eq!(o.root.regions[0].squares, ["32N/448/5376/64"]);
    let ms = f.manifests();
    let (_, m) = &ms["32N/448/5376/64"];
    assert_eq!(m.min_app.as_deref(), Some("0.2.15"));
    assert_eq!(m.blocks.len(), 2);
    assert_eq!(m.tiles.len(), 4);
    assert_eq!(m.border.len(), 2);
    assert_eq!(m.border[0].grade_e6, Some(-12000));
    assert_eq!(m.border[1].grade_e6, None);
    assert_eq!(m.built.as_ref().unwrap().osm, "2026-12-14");
    // The coverage bitmap: the four tiles built, the L1 tile's 16 far-only,
    // the rest unknown.
    let c = CoverageBitmap::from_hex(m.coverage.as_ref().unwrap()).unwrap();
    assert_eq!(c.get(0, 0), 3);
    assert_eq!(c.get(9, 0), 3);
    assert_eq!(c.get(2, 0), 0);
    assert_eq!(c.get(61, 62), 2);
    assert_eq!(c.to_hex().len(), 2048);
    assert_eq!(CoverageBitmap::from_hex(&c.to_hex()).unwrap(), c);
    // Written as text and read back, a manifest is the same.
    let back: BlockManifest = serde_json::from_slice(&m.to_bytes()).unwrap();
    assert_eq!(&back, m);
}

#[test]
fn an_unknown_field_is_ignored_and_still_covered_by_the_signature() {
    let mut f = Folder::default();
    let out = f.merge(
        &region(
            "fictional-north",
            vec![square("32N", 448, 5376, &[(448, 5376)], "a")],
            true,
        ),
        NOW,
    );
    let (rk, key) = keys();
    let trust = TrustStore::new([rk.public()]);
    let mut v = serde_json::to_value(&out.root).unwrap();
    v["future_field"] = serde_json::json!({"made_up": "by a newer builder"});
    let doc = key.sign_document(earth::EARTH_CONTEXT, &v);
    let json = serde_json::to_string_pretty(&doc).unwrap();
    let o = open_earth(json.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).unwrap();
    assert_eq!(o.root, out.root);
    // A changed byte in the field the reader ignores still fails.
    let tampered = json.replace("by a newer builder", "by a newer bvilder");
    assert!(matches!(
        open_earth(tampered.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse),
        Err(RootError::Verify(VerifyError::BadSignature(_)))
    ));
    // In a super-square and a manifest, the field is covered by the hash.
    let s = &o.root.supers[0];
    let sup = check_super(s, &f.files[&s.path]).unwrap();
    let mut sv = serde_json::to_value(&sup).unwrap();
    sv["future_field"] = serde_json::json!(7);
    let sb = serde_json::to_vec(&sv).unwrap();
    let r = earth::SuperRef {
        size: sb.len() as u64,
        sha256: sha256(&sb),
        ..s.clone()
    };
    assert_eq!(check_super(&r, &sb).unwrap(), sup);
    let mr = &sup.squares[0];
    let mut mv: serde_json::Value = serde_json::from_slice(&f.files[&mr.path]).unwrap();
    mv["future_field"] = serde_json::json!([1, 2]);
    let mb = serde_json::to_vec(&mv).unwrap();
    let r2 = crate::grid::root::ManifestRef {
        size: mb.len() as u64,
        sha256: sha256(&mb),
        ..mr.clone()
    };
    assert!(check_manifest(&r2, &mb).is_ok());
    // A min_app above this app: "please update", before anything else.
    let mut v = serde_json::to_value(&out.root).unwrap();
    v["min_app"] = serde_json::json!("999.0");
    v["supers"] = serde_json::json!("a newer type");
    let json = serde_json::to_string(&key.sign_document(earth::EARTH_CONTEXT, &v)).unwrap();
    assert!(matches!(
        open_earth(json.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse),
        Err(RootError::NeedsUpdate(_))
    ));
    // Unsigned: refused, or let through with the unsigned switch.
    let un = earth::to_unsigned_json(&out.root);
    assert!(open_earth(un.as_bytes(), &trust, NOW, UnsignedPolicy::Refuse).is_err());
    assert!(open_earth(un.as_bytes(), &trust, NOW, UnsignedPolicy::Warn).is_ok());
}

#[test]
fn a_tampered_super_square_or_manifest_fails() {
    let mut f = Folder::default();
    f.merge(
        &region(
            "fictional-north",
            vec![square("32N", 448, 5376, &[(448, 5376)], "a")],
            true,
        ),
        NOW,
    );
    let o = f.open();
    let s = &o.root.supers[0];
    let mut b = f.files[&s.path].clone();
    let i = b.iter().position(|&c| c == b'6').unwrap();
    b[i] = b'7';
    assert!(o.super_square(s, &b).unwrap_err().contains("SHA-256"));
    let sup = o.super_square(s, &f.files[&s.path]).unwrap();
    let r = &sup.squares[0];
    let mut mb = f.files[&r.path].clone();
    mb.push(b' ');
    assert!(o.manifest(r, &mb).is_err());
    // A super-square listing a square of another band, signed in properly:
    // refused all the same.
    let mut bad = sup.clone();
    bad.squares[0].square = "32N/448/4672/64".into();
    let bb = bad.to_bytes();
    let br = earth::SuperRef {
        size: bb.len() as u64,
        sha256: sha256(&bb),
        ..s.clone()
    };
    assert!(check_super(&br, &bb).unwrap_err().contains("outside"));
}

#[test]
fn merging_region_b_keeps_region_a_s_files_and_hashes() {
    let mut f = Folder::default();
    let a = region(
        "fictional-north",
        vec![
            square("32N", 448, 5376, &[(448, 5376)], "a"),
            square("32N", 448, 5312, &[(448, 5368)], "a"),
        ],
        true,
    );
    f.merge(&a, NOW);
    let before = f.manifests();
    let super_a = f.super_hash("32N/48").unwrap();
    // B in another zone and band (Andorra-like): A's super-square is not
    // touched.
    let b = region(
        "fictional-south",
        vec![square("31N", 320, 4672, &[(376, 4704)], "b")],
        true,
    );
    let out = f.merge(&b, NOW + 60);
    assert_eq!(out.root.version, "2027.01.15.2");
    assert_eq!(out.supers_written, ["31N/40"]);
    assert_eq!(out.supers_kept, 1);
    assert_eq!(f.super_hash("32N/48"), Some(super_a));
    let after = f.manifests();
    for (sq, (sha, _)) in &before {
        assert_eq!(after[sq].0, *sha, "{sq} kept its hash");
    }
    assert_eq!(after.len(), 3);
    let root = &f.open().root;
    assert_eq!(root.regions.len(), 2);
    assert_eq!(root.previous.as_ref().unwrap().version, "2027.01.15.1");
    // Only the changed files were written: one manifest, one super-square.
    assert_eq!(out.files.len(), 2);
    // The same region merged again: nothing changed, nothing to sign.
    let again = f.merge(&b, NOW + 120);
    assert!(!again.changed);
    assert!(again.files.is_empty());
    assert_eq!(again.squares_kept, ["31N/320/4672/64"]);
}

#[test]
fn a_region_spanning_two_zones_writes_one_super_square_each() {
    let mut f = Folder::default();
    let r = region(
        "fictional-seam",
        vec![
            square("32N", 256, 5376, &[(280, 5376)], "s"),
            square("31N", 704, 5376, &[(712, 5376)], "s"),
        ],
        true,
    );
    let out = f.merge(&r, NOW);
    let mut keys = out.supers_written.clone();
    keys.sort();
    assert_eq!(keys, ["31N/48", "32N/48"]);
    assert_eq!(f.manifests().len(), 2);
}

#[test]
fn two_regions_share_a_super_square_and_a_square() {
    let mut f = Folder::default();
    let a = region(
        "fictional-north",
        vec![square("32N", 448, 5376, &[(448, 5376)], "a")],
        true,
    );
    f.merge(&a, NOW);
    let a_hash = f.manifests()["32N/448/5376/64"].0;
    let super_a = f.super_hash("32N/48").unwrap();
    // B: a square of its own in the same super-square, and the 8 km block
    // east of A's in A's square.
    let b = region(
        "fictional-east",
        vec![
            square("32N", 512, 5376, &[(512, 5376)], "b"),
            square("32N", 448, 5376, &[(456, 5376)], "b"),
        ],
        true,
    );
    let out = f.merge(&b, NOW + 60);
    assert_eq!(out.supers_written, ["32N/48"]);
    assert_ne!(f.super_hash("32N/48"), Some(super_a));
    let ms = f.manifests();
    assert_eq!(ms.len(), 2);
    let (shared_hash, shared) = &ms["32N/448/5376/64"];
    assert_ne!(*shared_hash, a_hash);
    // Both regions' blocks and tiles are in the shared square.
    let blocks: Vec<&str> = shared.blocks.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(blocks, ["32N/448/5376/8", "32N/456/5376/8"]);
    assert_eq!(shared.tiles.len(), 4);
    // A rebuilt without its second tile: A's own entries replaced, B's kept.
    let mut a2 = square("32N", 448, 5376, &[(448, 5376)], "a2");
    a2.tiles.pop();
    let out = f.merge(&region("fictional-north", vec![a2], true), NOW + 120);
    assert_eq!(out.squares_written, ["32N/448/5376/64"]);
    let ms = f.manifests();
    let shared = &ms["32N/448/5376/64"].1;
    let tiles: Vec<&str> = shared.tiles.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(tiles, ["32N/448/5376", "32N/456/5376", "32N/457/5376"]);
    assert_eq!(shared.blocks[0].sha256, sha_of("32N/448/5376/8 a2"));
    assert_eq!(shared.blocks[1].sha256, sha_of("32N/456/5376/8 b"));
    // B's own square is untouched by A's rebuild.
    assert_eq!(f.open().root.regions.len(), 2);
}

#[test]
fn min_app_is_written_only_where_the_new_fields_appear() {
    // A region's own manifests (the per-region root's): no min_app.
    let plain = square("32N", 448, 5376, &[(448, 5376)], "a");
    assert_eq!(plain.min_app, None);
    assert!(!plain.has_earth_fields());
    // Merged without the earth's fields: referenced byte for byte, no
    // min_app.
    let mut f = Folder::default();
    let r = region("fictional-north", vec![plain.clone()], false);
    f.merge(&r, NOW);
    let (sha, m) = &f.manifests()["32N/448/5376/64"];
    assert_eq!(*sha, sha256(&plain.to_bytes()));
    assert_eq!(m.min_app, None);
    assert!(m.coverage.is_none());
    // With them: 0.2.15 (LENIENT_INDEXES), in that manifest only.
    let mut g = Folder::default();
    g.merge(&region("fictional-north", vec![plain.clone()], true), NOW);
    g.merge(
        &region(
            "fictional-plain",
            vec![square("31N", 320, 4672, &[(376, 4704)], "b")],
            false,
        ),
        NOW + 60,
    );
    let ms = g.manifests();
    assert_eq!(ms["32N/448/5376/64"].1.min_app.as_deref(), Some("0.2.15"));
    assert_eq!(ms["31N/320/4672/64"].1.min_app, None);
    // Each field alone is enough.
    let mut one = plain.clone();
    one.border.push(BorderVertex {
        key: "00000000000000aa".into(),
        e_mm: 456_000_000,
        n_mm: 5_380_000_000,
        h_mm: 500_000,
        grade_e6: None,
        block: "32N/448/5376/8".into(),
    });
    one.set_min_app();
    assert_eq!(one.min_app.as_deref(), Some("0.2.15"));
}

#[test]
fn border_contract_files_parse_and_go_to_the_setter_block_s_square() {
    let text = "ocw-border-contracts 1\nblock 32N/456/5376/8\n\
                c 00000000000000ff 464000000 5377000123 498765 2500\n";
    let v = parse_contracts(text).unwrap();
    assert_eq!(v[0].block, "32N/456/5376/8");
    assert_eq!(v[0].n_mm, 5_377_000_123);
    assert!(parse_contracts("ocw-border-contracts 1\nblock nowhere\n").is_err());
    assert!(parse_contracts("something else\n").is_err());
    assert!(parse_contracts("ocw-border-contracts 1\nblock 32N/456/5376/8\nc 1 2 3\n").is_err());
    let mut r = region(
        "fictional-north",
        vec![square("32N", 448, 5376, &[(456, 5376)], "a")],
        true,
    );
    r.border = v;
    // And one whose block is in no square of the region: left out, counted.
    r.border.push(BorderVertex {
        block: "32N/1000/5376/8".into(),
        ..r.border[0].clone()
    });
    let mut f = Folder::default();
    let out = f.merge(&r, NOW);
    assert_eq!(out.border_unplaced, 1);
    assert_eq!(f.manifests()["32N/448/5376/64"].1.border.len(), 1);
}

/// E4e: two regions of one zone whose far views reach into each other's
/// squares: whichever is merged last, a far tile drawn from built land
/// stays, the square keeps the `built` stamp of the region that built land
/// in it, and the root says which region built where, its title and its
/// routes.
#[test]
fn a_far_view_reaching_into_another_region_takes_nothing_from_it() {
    let mut north = square("32N", 448, 5376, &[(448, 5376)], "north");
    north.lod[0].from = "level0+dem".into();
    // The south's own land, and its far view (elevation only) of the
    // north's corner.
    let south = square("32N", 512, 5184, &[(536, 5216)], "south");
    let mut far = square("32N", 448, 5376, &[], "south");
    far.lod[0].from = "dem".into();
    let route = crate::grid::routes::ZoneRoute {
        name: "Made-up climb".into(),
        slug: "made-up-climb".into(),
        length_km: 12.3,
        climb_m: 456.0,
        start_block: "32N/448/5376/8".into(),
        start: (48.5, 8.3),
        end: (48.6, 8.3),
        edges_sha256: None,
    };
    let n = RegionSquares {
        routes: vec![route.clone()],
        ..region("north", vec![north.clone()], true)
    };
    let s = region("south", vec![south, far], true);
    for order in [[&n, &s], [&s, &n]] {
        let mut f = Folder::default();
        f.merge(order[0], NOW);
        let out = f.merge(order[1], NOW + 60);
        let ms = f.manifests();
        let m = &ms["32N/448/5376/64"].1;
        assert_eq!(m.lod.len(), 1);
        assert_eq!(m.lod[0].sha256, north.lod[0].sha256, "the built one");
        assert_eq!(m.built.as_ref().unwrap().region, "north");
        assert_eq!(m.blocks.len(), 1);
        let r = &out.root;
        assert_eq!(
            r.region_in("32N/448/5376/64").unwrap().label(),
            "Fictional north"
        );
        assert_eq!(r.region_in("32N/512/5184/64").unwrap().name, "south");
        assert_eq!(r.region_in("32N/512/5184/64").unwrap().built.len(), 1);
        assert_eq!(r.regions[0].routes, std::slice::from_ref(&route));
        // Merged again unchanged: nothing to sign.
        assert!(!f.merge(&n, NOW + 120).changed);
        assert!(!f.merge(&s, NOW + 180).changed);
    }
}

/// E4e: a ride reads the built squares that hang together with its
/// start's, not those of a region apart; the far view's lists reach the
/// squares within its distance.
#[test]
fn a_ride_reads_the_built_land_that_hangs_together() {
    use crate::grid::earth::{AROUND_REACH_M, square_within, squares_around, squares_connected};
    let z = zone("32N");
    let sq = |e, n| Square::containing(z, e, n);
    let built: std::collections::BTreeSet<Square> = [
        sq(384, 5312),
        sq(384, 5376),
        sq(448, 5440),
        // Apart by a square: another region.
        sq(512, 5184),
    ]
    .into();
    let (lat, lon) = z.inverse(410_000.0, 5_320_000.0);
    let s = squares_connected(lat, lon, &built);
    assert!(!squares_around(lat, lon, AROUND_REACH_M).contains(&sq(448, 5440)));
    assert!(s.contains(&sq(448, 5440)), "the far end of the region");
    assert!(!s.contains(&sq(512, 5184)));
    let (lat, lon) = z.inverse(540_000.0, 5_220_000.0);
    let t = squares_connected(lat, lon, &built);
    assert!(t.contains(&sq(512, 5184)) && !t.contains(&sq(384, 5376)));
    assert!(square_within(&sq(448, 5440), lat, lon, 400_000.0));
    assert!(!square_within(&sq(448, 5440), lat, lon, 100_000.0));
}

/// E4c: the squares a ride reads around its start reach across a zone
/// seam and a band edge; the coverage of the squares read answers each
/// tile's state (a square not read: unknown).
#[test]
fn squares_around_a_start_cross_seams_and_bands_and_coverage_reads_them() {
    use crate::coverage::{Coverage, CoverageState};
    use crate::grid::earth::{AROUND_REACH_M, EarthCoverage, squares_around};
    // Near 12° E: both zones' squares.
    let s = squares_around(47.2, 11.9, AROUND_REACH_M);
    let zones: std::collections::BTreeSet<String> = s.iter().map(|q| q.zone.label()).collect();
    assert!(zones.contains("32N") && zones.contains("33N"), "{zones:?}");
    // Near 48° N: the squares of two super-squares (bands 40 and 48).
    let bands: std::collections::BTreeSet<i32> = squares_around(48.05, 9.0, AROUND_REACH_M)
        .iter()
        .map(|q| SuperKey::of_square(q).band)
        .collect();
    assert_eq!(bands.into_iter().collect::<Vec<_>>(), [40, 48]);
    // A small reach: the start's square, one in each neighbouring zone.
    let one = squares_around(47.0, 9.0, 1.0);
    assert_eq!(one.len(), 3);
    assert_eq!(one.iter().filter(|q| q.zone == zone("32N")).count(), 1);
    let m = square("32N", 448, 5376, &[(448, 5376)], "a");
    let mut cov = EarthCoverage::new();
    cov.add(&m).unwrap();
    let t = |e, n| crate::grid::GridTile {
        zone: zone("32N"),
        e_km: e,
        n_km: n,
    };
    assert_eq!(cov.state(t(448, 5376)), CoverageState::Built);
    assert!(cov.tile_built("32N/449/5376"));
    assert!(!cov.tile_built("32N/450/5380"));
    assert_eq!(cov.state(t(1000, 5376)), CoverageState::Unknown);
    // A bitmap in the manifest wins over its tiles.
    let mut bits = CoverageBitmap::of_manifest(&m).unwrap();
    bits.set(0, 0, 1);
    let mut m2 = m.clone();
    m2.coverage = Some(bits.to_hex());
    let mut cov2 = EarthCoverage::new();
    cov2.add(&m2).unwrap();
    assert_eq!(cov2.state(t(448, 5376)), CoverageState::Sea);
}
