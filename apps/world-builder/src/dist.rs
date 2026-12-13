//! Distribution subcommands (spec §4.7, §12): keys, manifests, signing,
//! verification, the published directory layout and rebuild diffs.

use std::path::{Path, PathBuf};

use ocw_world::manifest::{
    Attribution, Manifest, PatchFile, PatchStatus, RootKeyPair, SignedManifest, SigningKeyPair,
    UnsignedPolicy, apply_policy, sha256,
};
use ocw_worldstore::keys::{
    default_key_dir, random_seed, read_root_secret, read_signing_key, write_new,
};
use ocw_worldstore::trust::TrustConfig;
use ocw_worldstore::{manifest_path_for, now_unix_s};

pub const GENERATOR: &str = concat!("world-builder ", env!("CARGO_PKG_VERSION"));
const DAY_S: i64 = 86_400;

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

/// `<package>.manifest.json`.
pub fn sidecar(package: &Path) -> PathBuf {
    let mut s = package.as_os_str().to_owned();
    s.push(".manifest.json");
    PathBuf::from(s)
}

/// Lower-case id from a region name ("Liechtenstein" → "liechtenstein").
pub fn id_from_name(name: &str) -> String {
    let s: String = name
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() { "world".into() } else { s }
}

/// YYYY-MM-DD (UTC) of a Unix time.
pub fn date(unix_s: i64) -> String {
    // Days to civil date (H. Hinnant's algorithm).
    let z = unix_s.div_euclid(DAY_S) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The DEM attribution: SRTM, a known high-resolution DTM (spec §4.3,
/// Phase 8A licences) by its short name, or a custom notice.
pub fn dem_attribution(notice: Option<&str>) -> Attribution {
    let known = |source: &str, licence: &str, notice: &str, url: &str| Attribution {
        source: source.into(),
        licence: licence.into(),
        notice: notice.into(),
        url: Some(url.into()),
    };
    match notice {
        None | Some("srtm") => Attribution::srtm(),
        Some("lgl-dgm1") => known(
            "LGL DGM1 Baden-Württemberg",
            "dl-de/by-2-0",
            "Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0 (Digitales Geländemodell DGM1, \
             averaged to 2 m and adapted to the roads)",
            "https://www.govdata.de/dl-de/by-2-0",
        ),
        Some("swissalti3d") => known(
            "swissALTI3D",
            "swisstopo OGD (open use, source must be named)",
            "© swisstopo: swissALTI3D (2 m, adapted to the roads)",
            "https://www.swisstopo.admin.ch/en/terms-of-use-free-geodata-and-geoservices",
        ),
        Some("ign-mdt05") => known(
            "IGN MDT05 (Spain, Canary Islands)",
            "CC BY 4.0",
            "MDT05-cob1 2008-2015 CC-BY 4.0 scne.es (Instituto Geográfico Nacional de España; \
             derived work: moved onto the 5 m lattice and adapted to the roads)",
            "https://creativecommons.org/licenses/by/4.0/",
        ),
        // The peninsula's MDT05 (UTM 30N), which covers Andorra too.
        Some("ign-mdt05-pb") => known(
            "IGN MDT05 (Spain, peninsula and Pyrenees, with Andorra)",
            "CC BY 4.0",
            "MDT05 2008-2015 CC-BY 4.0 scne.es (Instituto Geográfico Nacional de España; \
             derived work: moved onto the 5 m lattice and adapted to the roads)",
            "https://creativecommons.org/licenses/by/4.0/",
        ),
        Some(n) => Attribution {
            source: "Elevation model".into(),
            licence: "see notice".into(),
            notice: n.into(),
            url: None,
        },
    }
}

/// The attributions of the imagery sources in a package's palette section
/// and of its forest cover (spec §13, Phase 8A, T3): one per source, its
/// notice as given by the fetch script (licence, holder, year).
pub fn imagery_attribution(pkg: &ocw_world::WorldPackage) -> Vec<Attribution> {
    let forest = pkg
        .look
        .forest
        .as_ref()
        .map_or(&[][..], |f| f.sources.as_slice());
    // The measured crop maps of the vegetation (section VEGE).
    let crops = pkg
        .look
        .vegetation
        .as_ref()
        .map_or(&[][..], |v| v.sources.as_slice());
    pkg.look
        .sources()
        .iter()
        .chain(forest)
        .chain(crops)
        .map(|s| Attribution {
            source: s.name.clone(),
            licence: s.licence.clone(),
            notice: s.notice.clone(),
            url: (!s.url.is_empty()).then(|| s.url.clone()),
        })
        .collect()
}

/// What to put into a new manifest.
pub struct ManifestArgs {
    pub id: Option<String>,
    pub name: Option<String>,
    pub version: Option<u64>,
    /// Elevation sources (empty: keep the old manifest's, else SRTM).
    pub dem_attribution: Vec<String>,
    /// The world patches the package was built with, already next to it
    /// ([`place_patches`]; `package` sets them, also to none); `None`
    /// keeps the old manifest's record (a later step on the same build).
    pub patches: Option<Vec<PatchFile>>,
}

/// Writes (or rewrites) `<package>.manifest.json` for `package`, signed
/// with `key` if given. Fields not given are taken from an existing
/// manifest; a new build of the same id gets the next version.
pub fn write_manifest(
    package: &Path,
    args: &ManifestArgs,
    key: Option<&SigningKeyPair>,
) -> SignedManifest {
    write_manifest_with(package, args, key, None)
}

/// The source names of the traffic counts' attributions (spec 18E T11).
pub const TRAFFIC_COUNTS_SOURCE: &str = "Traffic counts: ";

/// [`write_manifest`], and with `counts` the traffic counts' sources
/// replace the old manifest's (`world-builder traffic-counts`, spec 18E
/// T11; their notices go into the credits and LICENSE-DATA.md).
pub fn write_manifest_with(
    package: &Path,
    args: &ManifestArgs,
    key: Option<&SigningKeyPair>,
    counts: Option<&[Attribution]>,
) -> SignedManifest {
    let bytes =
        std::fs::read(package).unwrap_or_else(|e| fail(format!("{}: {e}", package.display())));
    let pkg = ocw_world::WorldPackage::from_bytes(&bytes)
        .unwrap_or_else(|e| fail(format!("{}: {e}", package.display())));
    let side = sidecar(package);
    let old = std::fs::read_to_string(&side)
        .ok()
        .and_then(|t| SignedManifest::parse(&t).ok())
        .map(|s| s.manifest);
    let name = args
        .name
        .clone()
        .or_else(|| old.as_ref().map(|m| m.name.clone()))
        .unwrap_or_else(|| pkg.name.clone());
    let id = args
        .id
        .clone()
        .or_else(|| old.as_ref().map(|m| m.id.clone()))
        .unwrap_or_else(|| id_from_name(&name));
    let file = package
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_else(|| fail("package path has no file name"));
    let version = args.version.unwrap_or_else(|| match &old {
        // Same content: keep the version (re-signing); new content: next one.
        Some(m) if m.id == id && m.file(file).is_some_and(|f| f.sha256 == sha256(&bytes)) => {
            m.version
        }
        Some(m) if m.id == id => m.version + 1,
        _ => 1,
    });
    let mut attribution = vec![Attribution::openstreetmap()];
    match (args.dem_attribution.as_slice(), &old) {
        ([], Some(m)) => attribution.extend(
            m.attribution
                .iter()
                .filter(|a| a.source != "OpenStreetMap")
                .cloned(),
        ),
        ([], None) => attribution.push(dem_attribution(None)),
        (dems, _) => attribution.extend(dems.iter().map(|d| dem_attribution(Some(d)))),
    }
    // The imagery the package's look was measured in (section PALT, spec
    // §14 Phase 8 T3): its notices go into the credits and LICENSE-DATA.md.
    for a in imagery_attribution(&pkg) {
        if !attribution.iter().any(|b| b.source == a.source) {
            attribution.push(a);
        }
    }
    if let Some(counts) = counts {
        attribution.retain(|a| !a.source.starts_with(TRAFFIC_COUNTS_SOURCE));
        attribution.extend(counts.iter().cloned());
    }
    let mut m = Manifest::new(&id, &name, version, now_unix_s(), GENERATOR, attribution)
        .unwrap_or_else(|e| fail(e));
    m.add_file(file, &bytes).unwrap_or_else(|e| fail(e));
    let kept = args.patches.is_none();
    m.patches = args
        .patches
        .clone()
        .or_else(|| old.as_ref().map(|o| o.patches.clone()))
        .unwrap_or_default();
    // The build recipe (16H Q17): kept by the later steps like the
    // patches; a new package build starts without one (`recipe write`
    // records the new one).
    if kept {
        m.recipe = old.as_ref().and_then(|o| o.recipe.clone());
    }
    let signed = match key {
        Some(k) => SignedManifest::signed(&m, k),
        None => SignedManifest::unsigned(&m),
    };
    std::fs::write(&side, signed.to_json())
        .unwrap_or_else(|e| fail(format!("{}: {e}", side.display())));
    println!(
        "manifest: {} ({}@{}, {}, {} chunks)",
        side.display(),
        m.id,
        m.version,
        if key.is_some() { "signed" } else { "unsigned" },
        m.files[0].chunks.len()
    );
    // A later step keeps the record: say if the file beside it no longer
    // matches it (the build report; never a failure, 16H Q9).
    if kept {
        report_patches(package, &m);
        crate::recipe_cmd::report(package, &m);
    }
    signed
}

/// The file name of the `index`-th patch of a stack next to `package`:
/// `<package>.ocwpatch`, then `<package>.2.ocwpatch`, … (spec 16H Q9).
pub fn patch_file_name(package: &Path, index: usize) -> String {
    let stem = package
        .file_stem()
        .map_or_else(|| "world".into(), |s| s.to_string_lossy().into_owned());
    let ext = ocw_world::patch::EXTENSION;
    if index == 0 {
        format!("{stem}.{ext}")
    } else {
        format!("{stem}.{}.{ext}", index + 1)
    }
}

/// Puts the patch stack a package was built with next to it (spec 16H Q9:
/// the patch travels as its own file `<package>.ocwpatch`) and returns
/// their records for the manifest. A different file already there is kept
/// as `….bak`; a patch that already is that file stays. Without patches, a
/// patch file lying next to the package is noted as not recorded.
pub fn place_patches(package: &Path, patches: &[PathBuf]) -> Vec<PatchFile> {
    let dir = package.parent().unwrap_or(Path::new("."));
    if patches.is_empty() {
        let lying = dir.join(patch_file_name(package, 0));
        if lying.exists() {
            println!(
                "patch: {} lies next to the package but was not used in this build (not recorded in the manifest)",
                lying.display()
            );
        }
        return Vec::new();
    }
    let mut out = Vec::new();
    for (i, src) in patches.iter().enumerate() {
        let name = patch_file_name(package, i);
        let dest = dir.join(&name);
        let bytes = std::fs::read(src).unwrap_or_else(|e| fail(format!("{}: {e}", src.display())));
        let same_file = match (src.canonicalize(), dest.canonicalize()) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        if !same_file {
            if let Ok(old) = std::fs::read(&dest)
                && old != bytes
            {
                let mut bak = dest.as_os_str().to_owned();
                bak.push(".bak");
                std::fs::rename(&dest, &bak)
                    .unwrap_or_else(|e| fail(format!("{}: {e}", dest.display())));
                println!(
                    "patch: the other {} kept as {}",
                    dest.display(),
                    PathBuf::from(bak).display()
                );
            }
            std::fs::write(&dest, &bytes)
                .unwrap_or_else(|e| fail(format!("{}: {e}", dest.display())));
        }
        let record = PatchFile::of(&name, &bytes).unwrap_or_else(|e| fail(e));
        println!(
            "patch: {} -> {} (sha256 {}, recorded in the manifest)",
            src.display(),
            dest.display(),
            record.sha256
        );
        out.push(record);
    }
    out
}

/// Each recorded patch of `m` against the file next to `package`.
pub fn patch_statuses(package: &Path, m: &Manifest) -> Vec<(PatchFile, PatchStatus)> {
    let dir = package.parent().unwrap_or(Path::new("."));
    m.patches
        .iter()
        .map(|p| {
            let found = std::fs::read(dir.join(&p.path)).ok();
            (p.clone(), p.status(found.as_deref()))
        })
        .collect()
}

/// Prints the patch lines of the build / publish report: OK ones on
/// stdout, a missing or changed one as a warning. Returns the number of
/// warnings.
pub fn report_patches(package: &Path, m: &Manifest) -> usize {
    let mut warnings = 0;
    for (p, status) in patch_statuses(package, m) {
        let line = p.describe(&status);
        if status == PatchStatus::Same {
            println!("  {line}");
        } else {
            warnings += 1;
            eprintln!("warning: {line}");
        }
    }
    warnings
}

/// For a step that writes its result to another file than its input
/// (`--out`): the input's manifest and the patches it records go along,
/// so the result keeps both next to it.
pub fn carry_manifest(world: &Path, out: &Path) {
    if world == out {
        return;
    }
    let _ = std::fs::copy(sidecar(world), sidecar(out));
    let Some(m) = std::fs::read_to_string(sidecar(world))
        .ok()
        .and_then(|t| SignedManifest::parse(&t).ok())
        .map(|s| s.manifest)
    else {
        return;
    };
    let (from, to) = (
        world.parent().unwrap_or(Path::new(".")),
        out.parent().unwrap_or(Path::new(".")),
    );
    if from == to {
        return;
    }
    for p in m.patches.iter().chain(&m.recipe) {
        let _ = std::fs::copy(from.join(&p.path), to.join(&p.path));
    }
}

pub fn keys_init_root(name: &str, dir: Option<PathBuf>) {
    let dir = dir.unwrap_or_else(default_key_dir);
    let root = RootKeyPair::from_seed(name, random_seed().unwrap_or_else(|e| fail(e)));
    let (secret, public) = (dir.join("root.key"), dir.join("root.pub.json"));
    write_new(&secret, &root.to_json(), true).unwrap_or_else(|e| fail(e));
    write_new(&public, &root.public().to_json(), false).unwrap_or_else(|e| fail(e));
    println!(
        "root key {} ({}):\n  secret: {}  <- keep OFFLINE, never commit\n  public: {}  <- clients trust this",
        root.public().key_id,
        name,
        secret.display(),
        public.display()
    );
}

/// `keys init-user`: a user's own root and a signing key that embeds it
/// (spec §4.7 *User keys*).
pub fn keys_init_user(name: &str, dir: Option<PathBuf>, days: u32) {
    let dir = dir.unwrap_or_else(default_key_dir);
    // The same files OCW Studio makes on its first *Build package*.
    let made =
        ocw_worldstore::keys::init_user(&dir, name, days, now_unix_s()).unwrap_or_else(|e| fail(e));
    let (secret, public, signing) = (&made.root_secret, &made.root_public, &made.signing);
    let fp = made.fingerprint();
    let name = &made.root.name;
    println!(
        "your key '{name}' (key id {}):\n  fingerprint: {fp}\n  root secret: {}  <- keep it safe, never share or commit\n  signing key: {}  <- world-builder sign --key {}\n  public key:  {}  <- others may add it: world trust add FILE\nTell others the fingerprint over a channel they trust (in person, a call); only it identifies your key.",
        made.root.key_id,
        secret.display(),
        signing.display(),
        signing.display(),
        public.display()
    );
}

/// `keys fingerprint FILE`: a key's fingerprint (spec §4.7 *User keys*).
pub fn keys_fingerprint(file: &Path) {
    let arg = file.to_string_lossy();
    let key = ocw_worldstore::userkeys::read_key(&arg).or_else(|e| {
        // A signing key file: its embedded root.
        read_signing_key(file).ok().and_then(|k| k.root).ok_or(e)
    });
    match key {
        Ok(k) => println!(
            "'{}' (the name the key claims)\n  fingerprint: {}\n  key id:      {}",
            k.name,
            k.fingerprint(),
            k.key_id
        ),
        Err(e) => fail(format!("{}: {e}", file.display())),
    }
}

pub fn keys_new_signing(root: Option<PathBuf>, name: &str, days: u32, out: Option<PathBuf>) {
    let dir = default_key_dir();
    let root_path = root.unwrap_or_else(|| dir.join("root.key"));
    let root = read_root_secret(&root_path).unwrap_or_else(|e| fail(e));
    let seed = random_seed().unwrap_or_else(|e| fail(e));
    let now = now_unix_s();
    // Valid from an hour ago (clock skew between machines).
    let cert = root.certify(
        name,
        SigningKeyPair::public_key_of(seed),
        now - 3600,
        now + i64::from(days) * DAY_S,
    );
    let key = SigningKeyPair::new(seed, cert).unwrap_or_else(|e| fail(e));
    let out = out.unwrap_or_else(|| {
        root_path
            .parent()
            .unwrap_or(Path::new("."))
            .join(format!("{}.key", id_from_name(name)))
    });
    write_new(&out, &key.to_json(), true).unwrap_or_else(|e| fail(e));
    let c = key.claims();
    println!(
        "signing key {} ({name}), signed by root {}, valid {} .. {}:\n  {}",
        c.key_id,
        c.root_key_id,
        date(c.valid_from_unix_s),
        date(c.valid_until_unix_s),
        out.display()
    );
}

pub fn sign(package: &Path, key: &Path, args: &ManifestArgs) {
    let key = read_signing_key(key).unwrap_or_else(|e| fail(e));
    let c = key.claims();
    let now = now_unix_s();
    if now > c.valid_until_unix_s || now < c.valid_from_unix_s {
        fail(format!(
            "signing key {} is not valid now (valid {} .. {}); create a new one with `world-builder keys new-signing`",
            c.key_id,
            date(c.valid_from_unix_s),
            date(c.valid_until_unix_s)
        ));
    }
    write_manifest(package, args, Some(&key));
}

/// Verifies a package and its manifest; exits 1 unless it is intact and
/// signed by a trusted root (`allow_unsigned`: intact is enough).
pub fn verify(package: &Path, trust_roots: Vec<PathBuf>, dev_root: bool, allow_unsigned: bool) {
    let trust = TrustConfig {
        dev_roots: dev_root,
        root_files: trust_roots,
        ..TrustConfig::for_build()
    }
    .trust_store()
    .unwrap_or_else(|e| fail(e));
    let Some(mp) = manifest_path_for(package) else {
        fail(format!(
            "{}: no manifest ({} missing); create one with `world-builder sign`",
            package.display(),
            sidecar(package).display()
        ));
    };
    let text =
        std::fs::read_to_string(&mp).unwrap_or_else(|e| fail(format!("{}: {e}", mp.display())));
    let signed =
        SignedManifest::parse(&text).unwrap_or_else(|e| fail(format!("{}: {e}", mp.display())));
    let m = &signed.manifest;
    println!(
        "package {}@{} \"{}\" ({}), created {} by {}",
        m.id,
        m.version,
        m.name,
        m.package_format,
        date(m.created_unix_s),
        m.generator
    );
    let dir = mp.parent().unwrap_or(Path::new("."));
    let mut ok = true;
    for f in &m.files {
        let path = dir.join(&f.path);
        let result = std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|b| m.verify_file(&f.path, &b).map_err(|e| e.to_string()));
        ok &= result.is_ok();
        println!(
            "  {} {:.1} MB, {} chunks, sha256 {}: {}",
            f.path,
            f.size as f64 / 1e6,
            f.chunks.len(),
            f.sha256,
            result.err().unwrap_or_else(|| "OK".into())
        );
    }
    for a in &m.attribution {
        println!("  attribution: {} ({})", a.notice, a.licence);
    }
    // The patches it was built with (16H Q9) and its build recipe (Q17):
    // reported, never a failure.
    report_patches(&mp, m);
    crate::recipe_cmd::report(&mp, m);
    let policy = if allow_unsigned {
        UnsignedPolicy::Warn
    } else {
        UnsignedPolicy::Refuse
    };
    match apply_policy(signed.verify_signature(&trust, now_unix_s()), policy) {
        Ok(t) => println!("  signature: {t}"),
        Err(e) => {
            ok = false;
            println!("  signature: REFUSED: {e}");
            if let Some(k) = signed.signing_key() {
                println!(
                    "  (signing key {} \"{}\" of root {})",
                    k.key_id, k.name, k.root_key_id
                );
            }
        }
    }
    if !ok {
        std::process::exit(1);
    }
}

/// Copies a verified package into `<out>/<id>/<version>/` (manifest.json
/// and the files), the layout clients download from.
pub fn publish(package: &Path, out: &Path) {
    let Some(mp) = manifest_path_for(package) else {
        fail(format!(
            "{}: no manifest; run `world-builder sign` first",
            package.display()
        ));
    };
    let text = std::fs::read_to_string(&mp).unwrap_or_else(|e| fail(e));
    let signed = SignedManifest::parse(&text).unwrap_or_else(|e| fail(e));
    let m = &signed.manifest;
    if !signed.is_signed() {
        eprintln!("warning: publishing an unsigned package (clients refuse it by default)");
    }
    let dest = out.join(&m.id).join(m.version.to_string());
    std::fs::create_dir_all(&dest).unwrap_or_else(|e| fail(format!("{}: {e}", dest.display())));
    let src = mp.parent().unwrap_or(Path::new("."));
    for f in &m.files {
        let bytes =
            std::fs::read(src.join(&f.path)).unwrap_or_else(|e| fail(format!("{}: {e}", f.path)));
        m.verify_file(&f.path, &bytes).unwrap_or_else(|e| fail(e));
        std::fs::write(dest.join(&f.path), &bytes).unwrap_or_else(|e| fail(e));
    }
    // The world patches it was built with (16H Q9, the ODbL offer of the
    // changes): copied when they match the manifest; a missing or changed
    // one is a warning in the report and not copied (it is not the patch
    // the package was built with).
    for (p, status) in patch_statuses(&mp, m) {
        if status == PatchStatus::Same {
            std::fs::copy(src.join(&p.path), dest.join(&p.path))
                .unwrap_or_else(|e| fail(format!("{}: {e}", p.path)));
            println!("  patch {} published (sha256 {})", p.path, p.sha256);
        } else {
            eprintln!("warning: {} – not published", p.describe(&status));
        }
    }
    // Its build recipe (16H Q17), the same way.
    if let Some((r, status)) = crate::recipe_cmd::status(&mp, m) {
        if status == PatchStatus::Same {
            std::fs::copy(src.join(&r.path), dest.join(&r.path))
                .unwrap_or_else(|e| fail(format!("{}: {e}", r.path)));
            println!("  recipe {} published (sha256 {})", r.path, r.sha256);
        } else {
            eprintln!(
                "warning: {} – not published",
                crate::recipe_cmd::describe(&r, &status)
            );
        }
    }
    std::fs::write(dest.join(ocw_worldstore::cache::MANIFEST_FILE), &text)
        .unwrap_or_else(|e| fail(e));
    // `<id>/latest`: the newest version, for clients that name the world by
    // id only (the browser app's `?world=ID`, spec §14 Phase 10 B2). An
    // older version published later leaves it alone.
    let latest = out.join(&m.id).join(ocw_worldstore::stream::LATEST_FILE);
    let newer = std::fs::read_to_string(&latest)
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
        .is_none_or(|v| m.version >= v);
    if newer {
        std::fs::write(&latest, format!("{}\n", m.version)).unwrap_or_else(|e| fail(e));
    }
    println!(
        "published {}@{} to {}\n  clients: ocw-desktop --fetch-world <base URL>/{}/{}/manifest.json",
        m.id,
        m.version,
        dest.display(),
        m.id,
        m.version
    );
}

/// Compares the road graphs of two builds by stable edge ID (spec §4.4).
pub fn diff(old: &Path, new: &Path) {
    let read = |p: &Path| {
        let bytes = std::fs::read(p).unwrap_or_else(|e| fail(format!("{}: {e}", p.display())));
        ocw_world::WorldPackage::from_bytes(&bytes)
            .unwrap_or_else(|e| fail(format!("{}: {e}", p.display())))
            .graph
            .unwrap_or_else(|| fail(format!("{}: no road graph", p.display())))
    };
    let (a, b) = (read(old), read(new));
    let d = ocw_worldgen::diff::GraphDiff::between(&a, &b);
    println!("{}", d.summary());
    let describe = |g: &ocw_world::graph::RoadGraph, id| {
        g.edges
            .iter()
            .find(|e| e.id == id)
            .map(|e| {
                format!(
                    "{:?} {} ({:.0} m, way {})",
                    e.class,
                    e.name.as_deref().unwrap_or("unnamed"),
                    e.length_m(),
                    e.osm_way
                )
            })
            .unwrap_or_default()
    };
    for (id, off) in d.moved.iter().take(20) {
        println!("  moved {:>20}  {:.1} m  {}", id.0, off, describe(&b, *id));
    }
    for id in d.removed.iter().take(20) {
        println!("  removed {:>18}  {}", id.0, describe(&a, *id));
    }
    for id in d.added.iter().take(20) {
        println!("  added {:>20}  {}", id.0, describe(&b, *id));
    }
}

/// After a command rewrote `package` (routes added or removed, `gpx`,
/// `route --world`, `routes`): the manifest beside it, if any, lists the old
/// SHA-256, so every client would refuse the package as damaged (spec §4.7).
/// Writes it again for the new content (same id, name and attribution, next
/// version). A signature cannot be renewed without the key: the new
/// manifest is unsigned and a note says to sign it again. Returns whether
/// a manifest was rewritten.
pub fn refresh_manifest(package: &Path) -> bool {
    let side = sidecar(package);
    let Some(old) = std::fs::read_to_string(&side)
        .ok()
        .and_then(|t| SignedManifest::parse(&t).ok())
    else {
        return false;
    };
    write_manifest(
        package,
        &ManifestArgs {
            id: None,
            name: None,
            version: None,
            dem_attribution: Vec::new(),
            patches: None,
        },
        None,
    );
    if old.is_signed() {
        println!(
            "note: the manifest was signed; sign it again: world-builder sign --key KEY {}",
            package.display()
        );
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: `world-builder route --world` (and `gpx`, `routes`) wrote
    /// the package but left the manifest with the old hash, so the client
    /// refused the package with the new routes as damaged.
    #[test]
    fn a_rewritten_package_gets_a_matching_manifest() {
        let dir = std::env::temp_dir().join(format!("ocw-wb-refresh-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.ocwpkg");
        let mut pkg = ocw_world::WorldPackage {
            name: "Test".into(),
            origin: (47.9, 7.9),
            tile_size_m: 1000.0,
            samples: 3,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![],
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        std::fs::write(&path, pkg.to_bytes()).unwrap();
        // No manifest yet: nothing to refresh.
        assert!(!refresh_manifest(&path));
        let args = ManifestArgs {
            id: Some("test/refresh".into()),
            name: None,
            version: None,
            dem_attribution: Vec::new(),
            patches: None,
        };
        write_manifest(&path, &args, None);
        // The package changes (a route is added) after the manifest was written.
        pkg.put_route(ocw_world::GraphRoute {
            name: "R".into(),
            is_loop: false,
            off_road: Default::default(),
            steps: vec![],
        });
        let bytes = pkg.to_bytes();
        std::fs::write(&path, &bytes).unwrap();
        let read = |p: &Path| {
            SignedManifest::parse(&std::fs::read_to_string(sidecar(p)).unwrap())
                .unwrap()
                .manifest
        };
        assert_ne!(read(&path).file("p.ocwpkg").unwrap().sha256, sha256(&bytes));
        assert!(refresh_manifest(&path));
        let m = read(&path);
        assert_eq!(m.file("p.ocwpkg").unwrap().sha256, sha256(&bytes));
        assert_eq!((m.id.as_str(), m.version), ("test/refresh", 2));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `publish` writes `<id>/<version>/` and `<id>/latest` (the browser
    /// app's `?world=ID`, spec §14 Phase 10 B2); an older version
    /// published later does not lower `latest`.
    #[test]
    fn publish_writes_the_version_and_latest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.ocwpkg");
        let pkg = ocw_world::WorldPackage {
            name: "Test".into(),
            origin: (47.9, 7.9),
            tile_size_m: 1000.0,
            samples: 3,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![],
            region: None,
            time_zone: Some("Europe/Vaduz".into()),
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        std::fs::write(&path, pkg.to_bytes()).unwrap();
        let out = dir.path().join("worlds");
        for version in [4, 3] {
            let args = ManifestArgs {
                id: Some("test/pub".into()),
                name: None,
                version: Some(version),
                dem_attribution: Vec::new(),
                patches: None,
            };
            write_manifest(&path, &args, None);
            publish(&path, &out);
            let d = out.join("test/pub").join(version.to_string());
            assert!(d.join("manifest.json").is_file());
            assert!(d.join("p.ocwpkg").is_file());
        }
        assert_eq!(
            std::fs::read_to_string(out.join("test/pub/latest")).unwrap(),
            "4\n"
        );
    }

    fn tiny_package(dir: &Path) -> PathBuf {
        let path = dir.join("p.ocwpkg");
        let pkg = ocw_world::WorldPackage {
            name: "Test".into(),
            origin: (47.9, 7.9),
            tile_size_m: 1000.0,
            samples: 3,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![],
            region: None,
            time_zone: None,
            look: Default::default(),
            obstacles: None,
            places: None,
            junctions: None,
            traffic: None,
            aero: None,
            projection: None,
        };
        std::fs::write(&path, pkg.to_bytes()).unwrap();
        path
    }

    fn read_manifest(p: &Path) -> Manifest {
        SignedManifest::parse(&std::fs::read_to_string(sidecar(p)).unwrap())
            .unwrap()
            .manifest
    }

    const PATCH: &str = "ocwpatch = 1\npackage = \"test/patched\"\n";

    /// 16H Q9: `package --patch` puts the patch next to the package as
    /// `<package>.ocwpatch` and records its SHA-256; later steps keep the
    /// record; a build without a patch records none.
    #[test]
    fn a_patched_build_records_its_patch() {
        let dir = tempfile::tempdir().unwrap();
        let path = tiny_package(dir.path());
        let src_dir = dir.path().join("worlds").join("test").join("patches");
        std::fs::create_dir_all(&src_dir).unwrap();
        let (a, b) = (src_dir.join("fix.ocwpatch"), src_dir.join("more.ocwpatch"));
        std::fs::write(&a, PATCH).unwrap();
        std::fs::write(&b, format!("{PATCH}title = \"more\"\n")).unwrap();
        // A user's own patch already lying there is kept as .bak.
        std::fs::write(dir.path().join("p.ocwpatch"), "mine").unwrap();
        let placed = place_patches(&path, &[a, b]);
        assert_eq!(
            placed.iter().map(|p| p.path.as_str()).collect::<Vec<_>>(),
            ["p.ocwpatch", "p.2.ocwpatch"]
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("p.ocwpatch")).unwrap(),
            PATCH
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("p.ocwpatch.bak")).unwrap(),
            "mine"
        );
        let args = ManifestArgs {
            id: Some("test/patched".into()),
            name: None,
            version: None,
            dem_attribution: Vec::new(),
            patches: Some(placed.clone()),
        };
        write_manifest(&path, &args, None);
        let m = read_manifest(&path);
        assert_eq!(m.patches, placed);
        assert_eq!(m.patches[0].sha256, sha256(PATCH.as_bytes()));
        assert_eq!(report_patches(&path, &m), 0);
        // A later step (routes, calibration, signing) keeps the record.
        write_manifest(
            &path,
            &ManifestArgs {
                patches: None,
                ..args
            },
            None,
        );
        assert_eq!(read_manifest(&path).patches, placed);
        // A step writing elsewhere (`--out`) takes manifest and patches along.
        let other = dir.path().join("out");
        std::fs::create_dir_all(&other).unwrap();
        let out = other.join("p.ocwpkg");
        std::fs::copy(&path, &out).unwrap();
        carry_manifest(&path, &out);
        assert_eq!(
            std::fs::read_to_string(other.join("p.ocwpatch")).unwrap(),
            PATCH
        );
        assert_eq!(report_patches(&out, &read_manifest(&out)), 0);
        // The patch placed from its own place stays as it is.
        let again = place_patches(&path, &[dir.path().join("p.ocwpatch")]);
        assert_eq!(again[0].sha256, placed[0].sha256);
        // A build without a patch records none.
        let none = place_patches(&path, &[]);
        write_manifest(
            &path,
            &ManifestArgs {
                id: None,
                name: None,
                version: None,
                dem_attribution: Vec::new(),
                patches: Some(none),
            },
            None,
        );
        assert!(read_manifest(&path).patches.is_empty());
    }

    /// 16H Q9: `publish` copies the patch next to the published package;
    /// a patch changed after the build is a warning and not published
    /// (it is not the patch the package was built with), never a failure.
    #[test]
    fn publish_copies_the_patch_and_warns_on_a_changed_one() {
        let dir = tempfile::tempdir().unwrap();
        let path = tiny_package(dir.path());
        let patch = dir.path().join("p.ocwpatch");
        std::fs::write(&patch, PATCH).unwrap();
        let placed = place_patches(&path, std::slice::from_ref(&patch));
        let out = dir.path().join("worlds");
        let args = |version| ManifestArgs {
            id: Some("test/patched".into()),
            name: None,
            version: Some(version),
            dem_attribution: Vec::new(),
            patches: Some(placed.clone()),
        };
        write_manifest(&path, &args(1), None);
        publish(&path, &out);
        let d1 = out.join("test/patched/1");
        assert_eq!(
            std::fs::read_to_string(d1.join("p.ocwpatch")).unwrap(),
            PATCH
        );
        let published = SignedManifest::parse(
            &std::fs::read_to_string(d1.join(ocw_worldstore::cache::MANIFEST_FILE)).unwrap(),
        )
        .unwrap();
        assert_eq!(published.manifest.patches, placed);
        // The user edits the patch after the build: reported, not copied.
        std::fs::write(&patch, format!("{PATCH}title = \"edited\"\n")).unwrap();
        write_manifest(&path, &args(2), None);
        let m = read_manifest(&path);
        assert!(matches!(
            patch_statuses(&path, &m)[0].1,
            PatchStatus::Changed { .. }
        ));
        assert_eq!(report_patches(&path, &m), 1);
        publish(&path, &out);
        let d2 = out.join("test/patched/2");
        assert!(d2.join("p.ocwpkg").is_file());
        assert!(!d2.join("p.ocwpatch").exists());
        // Gone: the same.
        std::fs::remove_file(&patch).unwrap();
        assert_eq!(patch_statuses(&path, &m)[0].1, PatchStatus::Missing);
        write_manifest(&path, &args(3), None);
        publish(&path, &out);
        assert!(out.join("test/patched/3/p.ocwpkg").is_file());
    }

    /// 16H Q17 (a): the build recipe's record is kept by the later steps
    /// (routes, calibration, signing), dropped by a new package build,
    /// carried along with `--out`, and published when it matches.
    #[test]
    fn the_recipe_is_kept_carried_and_published() {
        let dir = tempfile::tempdir().unwrap();
        let path = tiny_package(dir.path());
        let first = ManifestArgs {
            id: Some("test/recipe".into()),
            name: None,
            version: None,
            dem_attribution: Vec::new(),
            patches: Some(Vec::new()),
        };
        write_manifest(&path, &first, None);
        let pbf = dir.path().join("p.osm.pbf");
        std::fs::write(&pbf, b"osm").unwrap();
        let log = dir.path().join("build.log");
        std::fs::write(
            &log,
            crate::recipe_cmd::log_line(&[
                "package".into(),
                "--pbf".into(),
                pbf.display().to_string(),
                "--out".into(),
                path.display().to_string(),
            ]) + "\n",
        )
        .unwrap();
        crate::recipe_cmd::write(&path, &log, None, None, None);
        let rec = read_manifest(&path).recipe.expect("recorded");
        // A later step keeps it.
        let later = ManifestArgs {
            patches: None,
            ..first
        };
        write_manifest(&path, &later, None);
        assert_eq!(read_manifest(&path).recipe.as_ref(), Some(&rec));
        // Published next to the package.
        let out = dir.path().join("worlds");
        publish(&path, &out);
        let v = read_manifest(&path).version;
        let published = out.join("test/recipe").join(v.to_string());
        assert!(published.join("p.recipe.toml").is_file());
        // Carried along by a step with `--out` into another folder.
        let other = dir.path().join("o");
        std::fs::create_dir(&other).unwrap();
        let moved = other.join("p.ocwpkg");
        std::fs::copy(&path, &moved).unwrap();
        carry_manifest(&path, &moved);
        assert!(other.join("p.recipe.toml").is_file());
        // A changed recipe is not published.
        std::fs::write(dir.path().join("p.recipe.toml"), "edited").unwrap();
        let out2 = dir.path().join("worlds2");
        publish(&path, &out2);
        assert!(
            !out2
                .join("test/recipe")
                .join(v.to_string())
                .join("p.recipe.toml")
                .exists()
        );
        // A new package build starts without it.
        write_manifest(
            &path,
            &ManifestArgs {
                patches: Some(Vec::new()),
                ..later
            },
            None,
        );
        assert_eq!(read_manifest(&path).recipe, None);
    }

    /// Spec §13, Phase 8A: every imagery source of a calibrated package is
    /// credited in its manifest (and so in LICENSE-DATA.md and on the
    /// credits screen), once, next to OSM and the elevation model.
    #[test]
    fn imagery_sources_are_credited_in_the_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("p.ocwpkg");
        let source =
            |id: &str, name: &str, licence: &str, notice: &str| ocw_world::look::ImagerySource {
                id: id.into(),
                name: name.into(),
                licence: licence.into(),
                notice: notice.into(),
                url: String::new(),
                date: "2025".into(),
                resolution_m: 0.5,
            };
        let pkg = ocw_world::WorldPackage {
            obstacles: None,
            places: None,
            junctions: None,
            name: "Test".into(),
            origin: (47.9, 7.9),
            tile_size_m: 1000.0,
            samples: 3,
            tiles: Default::default(),
            graph: None,
            landuse: None,
            buildings: None,
            bridges: None,
            routes: vec![],
            region: None,
            time_zone: None,
            look: ocw_world::look::RegionLook {
                palette: Some(ocw_world::look::Palette {
                    sources: vec![
                        source(
                            "lgl-dop20",
                            "LGL DOP20",
                            "dl-de/by-2-0",
                            "Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0",
                        ),
                        source(
                            "sentinel-2",
                            "Copernicus Sentinel-2",
                            "Copernicus Sentinel data licence",
                            "Contains modified Copernicus Sentinel data 2023-2025",
                        ),
                    ],
                    entries: vec![],
                }),
                // The forest cover's sources (spec §14 Phase 8 T3).
                forest: Some(ocw_world::forest::ForestCover {
                    cells: 1,
                    sources: vec![source(
                        "hrl-dlt-2018",
                        "Copernicus HRL Dominant Leaf Type 2018",
                        "Copernicus Land Monitoring Service data policy",
                        "© European Union, Copernicus Land Monitoring Service 2018, European Environment Agency (EEA)",
                    )],
                    tiles: Default::default(),
                }),
                ..Default::default()
            },
            traffic: None,
            aero: None,
            projection: None,
        };
        std::fs::write(&path, pkg.to_bytes()).unwrap();
        let args = ManifestArgs {
            id: Some("test/imagery".into()),
            name: None,
            version: None,
            dem_attribution: vec!["lgl-dgm1".into()],
            patches: None,
        };
        let m = write_manifest(&path, &args, None).manifest;
        let sources: Vec<&str> = m.attribution.iter().map(|a| a.source.as_str()).collect();
        assert_eq!(
            sources,
            [
                "OpenStreetMap",
                "LGL DGM1 Baden-Württemberg",
                "LGL DOP20",
                "Copernicus Sentinel-2",
                "Copernicus HRL Dominant Leaf Type 2018"
            ]
        );
        assert_eq!(m.attribution[3].licence, "Copernicus Sentinel data licence");
        // A rewrite keeps them once.
        assert!(refresh_manifest(&path));
        let again = SignedManifest::parse(&std::fs::read_to_string(sidecar(&path)).unwrap())
            .unwrap()
            .manifest;
        assert_eq!(again.attribution, m.attribution);
    }

    #[test]
    fn helpers() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_700_000_000), "2023-11-14");
        assert_eq!(date(951_782_400), "2000-02-29");
        assert_eq!(id_from_name("Liechtenstein"), "liechtenstein");
        assert_eq!(id_from_name("Vaduz – Malbun"), "vaduz---malbun");
        assert_eq!(id_from_name("!!"), "world");
        assert_eq!(
            sidecar(Path::new("a/b.ocwpkg")),
            Path::new("a/b.ocwpkg.manifest.json")
        );
        assert_eq!(dem_attribution(None).source, "SRTM elevation data");
        assert_eq!(dem_attribution(Some("© X")).notice, "© X");
        assert_eq!(dem_attribution(Some("srtm")).source, "SRTM elevation data");
        let lgl = dem_attribution(Some("lgl-dgm1"));
        assert_eq!(lgl.licence, "dl-de/by-2-0");
        assert!(
            lgl.notice
                .starts_with("Datenquelle: LGL, www.lgl-bw.de, dl-de/by-2-0")
        );
        let pb = dem_attribution(Some("ign-mdt05-pb"));
        assert_eq!(pb.licence, "CC BY 4.0");
        assert!(pb.notice.starts_with("MDT05 2008-2015 CC-BY 4.0 scne.es"));
        assert!(pb.source.contains("Andorra"));
        let ign = dem_attribution(Some("ign-mdt05"));
        assert_eq!(ign.licence, "CC BY 4.0");
        assert!(
            ign.notice
                .starts_with("MDT05-cob1 2008-2015 CC-BY 4.0 scne.es")
        );
        assert!(
            dem_attribution(Some("swissalti3d"))
                .notice
                .contains("swisstopo")
        );
    }
}
