//! The far view's loader for both apps (spec 4.7.4 S-3b): reads the
//! pyramid's `lod.json`, fetches the L1 tiles within 30 km and the L2
//! tiles within 120 km of the rider (or the unicorn) as the rider moves,
//! checks each file against the index and hands it to the renderer's
//! [`FarView`]; tiles left behind are dropped. The app gives the fetcher
//! (files and HTTP on the desktop, `fetch()` in the browser).

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_render::far_view::FarView;
use ocw_render::package::PackageWorld;
use ocw_world::lod::LodName;
use ocw_world::lod::index::LodIndex;
use ocw_worldstore::farview::{FarViewPlan, base_of};

/// Answered fetches: key and bytes (or why not).
pub type Answers = Vec<(String, Result<Vec<u8>, String>)>;

/// Fetches go here when they are answered.
#[derive(Clone, Default)]
pub struct Inbox(Arc<Mutex<Answers>>);

impl Inbox {
    pub fn put(&self, key: String, r: Result<Vec<u8>, String>) {
        if let Ok(mut v) = self.0.lock() {
            v.push((key, r));
        }
    }

    /// Everything answered so far.
    pub fn take_all(&self) -> Answers {
        self.take()
    }

    fn take(&self) -> Answers {
        self.0
            .lock()
            .map(|mut v| std::mem::take(&mut *v))
            .unwrap_or_default()
    }
}

/// How the app fetches a file (a path or a URL): it answers into `inbox`
/// under `key`, later (a thread, a future).
pub trait LodFetch: Send + Sync + 'static {
    fn request(&self, key: String, url: String, inbox: Inbox);
}

/// The key of the index's fetch.
const INDEX_KEY: &str = "lod.json";
/// The key of a signed root's fetch (after a `latest`).
const ROOT_KEY: &str = "root.json";
/// The keys of the block manifests' fetches: `manifest:<n>`.
const MANIFEST_KEY: &str = "manifest:";
/// Files asked for at once.
pub const IN_FLIGHT: usize = 12;

/// The loader: the index URL, the plan once the index came.
#[derive(Resource)]
pub struct FarViewLoader {
    fetch: Box<dyn LodFetch>,
    pub index_url: String,
    plan: Option<FarViewPlan>,
    inbox: Inbox,
    asked_index: bool,
    in_flight: usize,
    /// What it did last ("far view: …"), or why it stopped.
    pub status: String,
    /// The licences' notices of the loaded index.
    pub attributions: Vec<String>,
    /// Kept files by SHA-256 (a region kept for offline rides): read
    /// before the network.
    local: Option<Local>,
    /// The levels' radii from the render distance's upper limit (spec
    /// 4.7.4 Q12; `None`: the plan's default, 400 km).
    radii: Option<[f64; 3]>,
    /// How a signed root is checked (spec 4.7.4 S-3c) and whether an
    /// unsigned `lod.json` may load (with a warning).
    params: ocw_worldstore::stream::grid::IndexParams,
    /// A signed root being read: it, its URL and the block manifests come
    /// so far.
    root: Option<RootRead>,
    /// The root a grid's `latest` named, while it is fetched.
    latest_root: Option<String>,
    /// The index is signed by a trusted key (`far.status`).
    pub signed: bool,
}

/// A root manifest whose block manifests are being fetched.
struct RootRead {
    url: String,
    opened: ocw_world::grid::root::OpenedRoot,
    got: std::collections::BTreeMap<usize, ocw_world::grid::root::BlockManifest>,
}

/// A lookup of kept files by their SHA-256 (hex).
pub type Local = Box<dyn Fn(&str) -> Option<Vec<u8>> + Send + Sync>;

impl FarViewLoader {
    pub fn new(index_url: impl Into<String>, fetch: Box<dyn LodFetch>) -> Self {
        Self {
            fetch,
            index_url: index_url.into(),
            plan: None,
            inbox: Inbox::default(),
            asked_index: false,
            in_flight: 0,
            status: "far view: waiting for its index".into(),
            attributions: Vec::new(),
            local: None,
            radii: None,
            params: ocw_worldstore::stream::grid::IndexParams {
                trust: Default::default(),
                now_unix_s: 0,
                policy: ocw_world::manifest::UnsignedPolicy::Warn,
            },
            root: None,
            latest_root: None,
            signed: false,
        }
    }

    /// Reads kept files (by SHA-256) before fetching.
    pub fn with_local(mut self, local: Local) -> Self {
        self.local = Some(local);
        self
    }

    /// Checks a signed root (`root.json`, a grid's `latest`) against
    /// `params.trust` at `params.now_unix_s`; under
    /// [`ocw_world::manifest::UnsignedPolicy::Refuse`] an unsigned
    /// `lod.json` or an untrusted root is refused (spec 4.7.4 S-3c: never an
    /// unsigned index from the network).
    pub fn with_params(mut self, params: ocw_worldstore::stream::grid::IndexParams) -> Self {
        self.params = params;
        self
    }

    fn planned(&mut self, ix: LodIndex, base: String) {
        self.attributions = ix.licences.iter().map(|l| l.attribution.clone()).collect();
        info!(
            "far view: {} tiles in {} ({}{})",
            ix.tiles.len(),
            self.index_url,
            ix.source,
            if self.signed { ", signed" } else { "" }
        );
        let mut plan = FarViewPlan::new(ix, base);
        if let Some(r) = self.radii {
            plan.set_radii(r);
        }
        self.plan = Some(plan);
    }

    /// The far view's data out to the render distance's upper limit
    /// `view_m` (m, `None`: unlimited = 400 km; spec 4.7.4 Q12).
    pub fn set_reach(&mut self, view_m: Option<f64>) {
        let r = ocw_world::lod::index::fetch_radii(view_m);
        if self.radii != Some(r) {
            self.radii = Some(r);
            if let Some(p) = self.plan.as_mut() {
                p.set_radii(r);
            }
        }
    }

    fn failed(&mut self, e: String) {
        warn!("far view: {}: {e}", self.index_url);
        self.status = format!("far view: no index ({e})");
    }

    /// A root manifest came (`url`): checked, its block manifests asked
    /// for.
    fn root_came(&mut self, url: String, bytes: &[u8]) {
        let p = &self.params;
        match ocw_world::grid::root::open_root(bytes, &p.trust, p.now_unix_s, p.policy) {
            Ok(opened) => {
                self.signed = opened.trust.is_trusted();
                if !self.signed {
                    warn!("far view: {url}: {}", opened.trust);
                }
                let base = base_of(&url);
                for (i, m) in opened.root.manifests.iter().enumerate() {
                    self.fetch.request(
                        format!("{MANIFEST_KEY}{i}"),
                        ocw_worldstore::farview::join(&base, &m.path),
                        self.inbox.clone(),
                    );
                }
                let done = opened.root.manifests.is_empty();
                self.root = Some(RootRead {
                    url,
                    opened,
                    got: Default::default(),
                });
                if done {
                    self.root_done();
                }
            }
            Err(e) => self.failed(e.to_string()),
        }
    }

    /// Every block manifest came: the pyramid's index from them.
    fn root_done(&mut self) {
        let Some(r) = self.root.take() else {
            return;
        };
        let ms: Vec<_> = r.got.into_values().collect();
        match r.opened.index(&ms) {
            Ok(ix) => match ix.lod {
                Some(lod) => self.planned(lod, base_of(&r.url)),
                None => self.failed("the root lists no far view".into()),
            },
            Err(e) => self.failed(e),
        }
    }

    /// An index answer (`key` one of the index keys).
    fn index_came(&mut self, key: &str, r: Result<Vec<u8>, String>) {
        let bytes = match r {
            Ok(b) => b,
            Err(e) => {
                self.root = None;
                return self.failed(e);
            }
        };
        if let Some(i) = key.strip_prefix(MANIFEST_KEY) {
            let Some(root) = self.root.as_mut() else {
                return;
            };
            let Some((i, m)) = i
                .parse::<usize>()
                .ok()
                .and_then(|i| Some((i, root.opened.root.manifests.get(i)?.clone())))
            else {
                return;
            };
            match root.opened.manifest(&m, &bytes) {
                Ok(bm) => {
                    root.got.insert(i, bm);
                    if root.got.len() == root.opened.root.manifests.len() {
                        self.root_done();
                    }
                }
                Err(e) => {
                    self.root = None;
                    self.failed(e);
                }
            }
            return;
        }
        if key == ROOT_KEY {
            let url = self.latest_root.take().unwrap_or_default();
            return self.root_came(url, &bytes);
        }
        // The first answer: what the index URL names.
        let url = self.index_url.clone();
        let name = url.rsplit(['/', '\\']).next().unwrap_or_default();
        if name == ocw_world::grid::root::LATEST_FILE {
            match ocw_world::grid::root::read_latest(&String::from_utf8_lossy(&bytes)) {
                Ok(v) => {
                    let root_url = ocw_worldstore::farview::join(
                        &ocw_worldstore::farview::join(&base_of(&url), &v),
                        ocw_world::grid::root::ROOT_FILE,
                    );
                    self.status = format!("far view: reading {root_url}");
                    self.latest_root = Some(root_url.clone());
                    self.fetch
                        .request(ROOT_KEY.into(), root_url, self.inbox.clone());
                }
                Err(e) => self.failed(e),
            }
        } else if name == ocw_world::grid::root::ROOT_FILE {
            self.root_came(url, &bytes);
        } else {
            // An unsigned `lod.json` (local builds): only with the switch.
            if let Err(e) = ocw_world::manifest::apply_policy(
                Err(ocw_world::manifest::VerifyError::Unsigned),
                self.params.policy,
            ) {
                return self.failed(format!("{e} (an unsigned lod.json)"));
            }
            match LodIndex::from_json(&String::from_utf8_lossy(&bytes)) {
                Ok(ix) => self.planned(ix, base_of(&url)),
                Err(e) => self.failed(e),
            }
        }
    }

    /// The plan (tests, status).
    pub fn plan(&self) -> Option<&FarViewPlan> {
        self.plan.as_ref()
    }

    /// The index, once it came (the globe's near view plans with it).
    pub fn index(&self) -> Option<&LodIndex> {
        self.plan.as_ref().map(|p| &p.index)
    }

    /// The app's fetcher.
    pub fn fetch(&self) -> &dyn LodFetch {
        &*self.fetch
    }

    /// One step: answers in, then the tiles around `at` (lat, lon) asked
    /// for; tiles are put into / dropped from `view`.
    pub fn step(&mut self, at: Option<(f64, f64)>, view: &mut FarView) {
        if !self.asked_index {
            self.asked_index = true;
            self.fetch
                .request(INDEX_KEY.into(), self.index_url.clone(), self.inbox.clone());
        }
        for (key, r) in self.inbox.take() {
            if key == INDEX_KEY || key == ROOT_KEY || key.starts_with(MANIFEST_KEY) {
                self.index_came(&key, r);
                continue;
            }
            self.in_flight = self.in_flight.saturating_sub(1);
            let Some(name) = LodName::parse(&key) else {
                continue;
            };
            let Some(plan) = self.plan.as_mut() else {
                continue;
            };
            match r {
                Ok(bytes) => match plan.arrived(name, &bytes) {
                    Ok(t) => view.insert(t),
                    Err(e) => warn!("far view: {e}"),
                },
                Err(e) => {
                    debug!("far view: {key}: {e}");
                    plan.fetch_failed(name);
                }
            }
        }
        let (Some(plan), Some((lat, lon))) = (self.plan.as_mut(), at) else {
            return;
        };
        let step = plan.update(lat, lon, IN_FLIGHT.saturating_sub(self.in_flight));
        for n in &step.evict {
            view.remove(n);
        }
        for (name, url) in step.fetch {
            let kept = self.local.as_ref().and_then(|l| {
                let e = plan.index.entry(&name)?;
                l(&e.sha256.to_string())
            });
            self.in_flight += 1;
            match kept {
                Some(b) => self.inbox.put(name.name(), Ok(b)),
                None => self.fetch.request(name.name(), url, self.inbox.clone()),
            }
        }
        let (w, h, p, f) = plan.counts();
        self.status = format!(
            "far view: {h} of {w} tiles here, {p} on the way, {f} failed, {} held ({})",
            view.len(),
            self.index_url
        );
    }
}

/// How far the far view's data are fetched (m; `None`: unlimited = 400
/// km): the render distance's upper limit (spec 4.7.4 Q12;
/// `crate::view_distance::apply` keeps it).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct FarFetchReach(pub Option<f64>);

/// Drives the loader every frame (added by [`plugin`]).
pub fn drive_far_view(
    loader: Option<ResMut<FarViewLoader>>,
    world: Option<Res<PackageWorld>>,
    view: Option<Res<ocw_render::RideView>>,
    far_view: Option<ResMut<FarView>>,
    reach: Option<Res<FarFetchReach>>,
    mut commands: Commands,
) {
    let Some(mut loader) = loader else {
        return;
    };
    if let Some(r) = reach.as_deref() {
        loader.set_reach(r.0);
    }
    let Some(mut far_view) = far_view else {
        commands.insert_resource(FarView::default());
        return;
    };
    let at = match (world.as_deref(), view.as_deref()) {
        (Some(w), Some(v)) => ocw_render::flight_world::stream_focus(v).map(|f| {
            let home = w.set.home();
            home.projection.unproject(f.centre)
        }),
        _ => None,
    };
    loader.step(at, &mut far_view);
}

/// Files and HTTP(S) on a thread per request (the desktop, the tools).
/// With `keep` (the stream's `meta` folder, spec 4.7.4 S-3c) the small
/// files of a site – a root, its block manifests, `latest` – are kept when
/// they come and read from there when the site does not answer, so a world
/// kept for offline rides has its far view's index at hand; their checks
/// run on every use.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub struct NativeFetch {
    pub keep: Option<std::path::PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl LodFetch for NativeFetch {
    fn request(&self, key: String, url: String, inbox: Inbox) {
        let keep = self.keep.clone();
        std::thread::spawn(move || {
            let r = if url.starts_with("http://") || url.starts_with("https://") {
                let small = url.ends_with(".json") || url.ends_with("/latest");
                let got = ocw_worldstore::fetch::transport_for(&url)
                    .get(&url, 0)
                    .and_then(|mut resp| {
                        if resp.status != 200 {
                            return Err(format!("{url}: HTTP {}", resp.status));
                        }
                        let mut b = Vec::new();
                        std::io::Read::read_to_end(&mut resp.body, &mut b)
                            .map_err(|e| format!("{url}: {e}"))?;
                        Ok(b)
                    });
                match (got, keep.filter(|_| small)) {
                    (Ok(b), Some(dir)) => {
                        let _ = ocw_worldstore::stream::file::keep_meta(&dir, &url, &b);
                        Ok(b)
                    }
                    (Err(e), Some(dir)) => {
                        ocw_worldstore::stream::file::kept_meta(&dir, &url).ok_or(e)
                    }
                    (r, _) => r,
                }
            } else {
                std::fs::read(&url).map_err(|e| format!("{url}: {e}"))
            };
            inbox.put(key, r);
        });
    }
}

/// The far view's loader in an app (and `far.status`); the app inserts
/// [`FarViewLoader`] when its world has a `lod.json`.
pub struct FarViewPlugin;

impl Plugin for FarViewPlugin {
    fn build(&self, app: &mut App) {
        plugin(app);
    }
}

fn plugin(app: &mut App) {
    use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
    app.add_systems(Update, drive_far_view);
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.goto")
            .about("Unicorn mode at a place (spec 4.7.4 S-3b, far-view comparisons): LAT LON (degrees), HEIGHT m above the ground, YAW (deg, 0 = north) and PITCH (deg); runs god.pose there (after god on)")
            .arg(clap::Arg::new("lat").required(true).allow_negative_numbers(true).value_parser(clap::value_parser!(f64)))
            .arg(clap::Arg::new("lon").required(true).allow_negative_numbers(true).value_parser(clap::value_parser!(f64)))
            .arg(clap::Arg::new("height").required(true).value_parser(clap::value_parser!(f64)))
            .arg(clap::Arg::new("yaw").allow_negative_numbers(true).value_parser(clap::value_parser!(f64)))
            .arg(clap::Arg::new("pitch").allow_negative_numbers(true).value_parser(clap::value_parser!(f64))),
        |world, m| {
            let lat = *m.get_one::<f64>("lat").expect("required");
            let lon = *m.get_one::<f64>("lon").expect("required");
            let h = *m.get_one::<f64>("height").expect("required");
            let yaw = m.get_one::<f64>("yaw").copied().unwrap_or(0.0);
            let pitch = m.get_one::<f64>("pitch").copied().unwrap_or(-5.0);
            let Some(w) = world.get_resource::<PackageWorld>() else {
                return Err("no world".into());
            };
            let p = w.set.home().projection.project(lat, lon);
            // `god.pose` counts from the loaded ground; where the level-0
            // tiles are not here yet (a streamed world), from the far
            // view's height there, so the unicorn is not put into a
            // mountain.
            let loaded = world
                .get_resource::<ocw_render::Ground>()
                .and_then(|g| (g.0)(p[0], p[1]))
                .is_some();
            let far = world
                .get_resource::<ocw_render::far_view::FarView>()
                .and_then(|f| f.height_at(lat, lon));
            let h = match (loaded, far) {
                (false, Some(g)) => h + f64::from(g),
                _ => h,
            };
            let mut c = world.resource_mut::<ocw_render::console::ConsoleState>();
            c.queue(format!("god.pose {:.1} {:.1} {h:.0} {yaw} {pitch}", p[0], p[1]));
            Ok(format!("far.goto: home metres {:.0} {:.0}", p[0], p[1]))
        },
    ));
    app.console_command(ConsoleCommand::new(
        Permission::User,
        clap::Command::new("far.status")
            .about("The far view's loader (spec 4.7.4 S-3b): its lod.json and the tiles fetched"),
        |world, _| {
            Ok(world.get_resource::<FarViewLoader>().map_or(
                "far view: no lod.json for this world".into(),
                |l| {
                    let mut s = l.status.clone();
                    if !l.attributions.is_empty() {
                        s.push_str("; ");
                        s.push_str(&l.attributions.join("; "));
                    }
                    s
                },
            ))
        },
    ));
}

/// Where a world's far view index is looked for (spec 4.7.4 S-3b, S-3c):
/// a signed grid's own `root.json` or `grid/latest`; beside an unsigned
/// grid's `grid.json` (a `grid.json#ZONE` URL or path, or a grid folder) or
/// a local package file its `lod.json`; beside a package on a files site
/// (`https://…/manifest.json`) its signed `root.json` (never an unsigned
/// index from the network).
pub fn index_beside(world: &str) -> String {
    let w = world.split('#').next().unwrap_or(world);
    let w = w.trim_end_matches(['/', '\\']);
    let name = w.rsplit(['/', '\\']).next().unwrap_or_default();
    if name == ocw_world::grid::root::ROOT_FILE
        || (name == ocw_world::grid::root::LATEST_FILE
            && ocw_worldstore::stream::grid::source_of(w).is_some())
    {
        return w.to_string();
    }
    let dir = if w.ends_with(".json") || w.ends_with(".ocwpkg") || w.ends_with(".ocwtile") {
        base_of(w)
    } else {
        w.to_string()
    };
    let remote = w.starts_with("http://") || w.starts_with("https://");
    let file = if remote && name != ocw_world::grid::files::INDEX_FILE {
        ocw_world::grid::root::ROOT_FILE
    } else {
        ocw_world::lod::index::LOD_INDEX_FILE
    };
    ocw_worldstore::farview::join(&dir, file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_world::geo::UtmZone;
    use ocw_world::lod::index::LodEntry;
    use ocw_world::lod::{Level, LodTile};
    use std::collections::HashMap;

    /// Answers at once from memory.
    struct Mem(HashMap<String, Vec<u8>>);

    impl LodFetch for Mem {
        fn request(&self, key: String, url: String, inbox: Inbox) {
            let r = self.0.get(&url).cloned().ok_or_else(|| "404".to_string());
            inbox.put(key, r);
        }
    }

    #[test]
    fn the_loader_reads_the_index_and_fills_the_far_view_around_the_rider() {
        let zone = UtmZone::new(32, false).unwrap();
        let (e, n) = zone.forward(47.1, 9.5);
        let mut files = HashMap::new();
        let mut tiles = Vec::new();
        for (level, r) in [(Level::L1, 35_000.0), (Level::L2, 130_000.0)] {
            for name in ocw_world::lod::tiles_within(level, zone, e, n, r) {
                let bytes = LodTile::empty(name).encode();
                tiles.push(LodEntry {
                    name: name.name(),
                    path: name.path(),
                    size: bytes.len() as u64,
                    sha256: ocw_world::manifest::sha256(&bytes),
                    from: "dem".into(),
                    sea: false,
                });
                files.insert(format!("data/grid/{}", name.path()), bytes);
            }
        }
        let ix = LodIndex {
            tiles,
            ..LodIndex::default()
        };
        files.insert("data/grid/lod.json".into(), ix.to_json().into_bytes());
        let mut loader = FarViewLoader::new(
            index_beside("data/grid/grid.json#32N"),
            Box::new(Mem(files)),
        );
        assert_eq!(loader.index_url, "data/grid/lod.json");
        let mut view = FarView::default();
        for _ in 0..200 {
            loader.step(Some((47.1, 9.5)), &mut view);
        }
        let (w, h, p, f) = loader.plan().unwrap().counts();
        assert_eq!((h, p, f), (w, 0, 0));
        assert_eq!(view.len(), w);
        assert!(view.names().any(|n| n.level == Level::L2));
        assert!(loader.status.contains("tiles here"));
        assert_eq!(index_beside("w/blackforest.ocwpkg"), "w/lod.json");
        // Over the network only a signed root (spec 4.7.4 S-3c).
        assert_eq!(
            index_beside("https://h.invalid/grid/1/"),
            "https://h.invalid/grid/1/root.json"
        );
        assert_eq!(
            index_beside("https://h.invalid/w/li/21/manifest.json"),
            "https://h.invalid/w/li/21/root.json"
        );
        assert_eq!(
            index_beside("https://h.invalid/grid/1/root.json#32N"),
            "https://h.invalid/grid/1/root.json"
        );
        assert_eq!(
            index_beside("https://h.invalid/worlds/grid/latest"),
            "https://h.invalid/worlds/grid/latest"
        );
    }

    /// Spec 4.7.4 S-3c: the far view's index from a signed root (directly
    /// or through a grid's `latest`): the root's signature, then each block
    /// manifest's hash, then the tiles'; a tampered manifest, an untrusted
    /// root or – without the switch – an unsigned `lod.json` give no far
    /// view.
    #[test]
    fn the_loader_reads_a_signed_root_and_refuses_what_is_not() {
        use ocw_world::manifest::{RootKeyPair, SigningKeyPair, TrustStore, UnsignedPolicy};
        const NOW: i64 = 1_800_000_000;
        let zone = UtmZone::new(32, false).unwrap();
        let (e, n) = zone.forward(47.1, 9.5);
        let mut files = HashMap::new();
        let mut tiles = Vec::new();
        for (level, r) in [(Level::L1, 9_000.0), (Level::L2, 40_000.0)] {
            for name in ocw_world::lod::tiles_within(level, zone, e, n, r) {
                let bytes = LodTile::empty(name).encode();
                tiles.push(LodEntry {
                    name: name.name(),
                    path: name.path(),
                    size: bytes.len() as u64,
                    sha256: ocw_world::manifest::sha256(&bytes),
                    from: "dem".into(),
                    sea: false,
                });
                files.insert(format!("site/grid/v2/{}", name.path()), bytes);
            }
        }
        let ix = LodIndex {
            tiles,
            ..LodIndex::default()
        };
        let root_key = RootKeyPair::from_seed("Fictional root", [21; 32]);
        let cert = root_key.certify(
            "fictional signing",
            SigningKeyPair::public_key_of([22; 32]),
            NOW - 10,
            NOW + 100,
        );
        let key = SigningKeyPair::new([22; 32], cert).unwrap();
        let built = ocw_world::grid::root::build(None, Some(&ix), "v2", NOW).unwrap();
        for (p, b) in &built.files {
            files.insert(format!("site/grid/v2/{p}"), b.clone());
        }
        files.insert(
            "site/grid/v2/root.json".into(),
            ocw_world::grid::root::to_signed_json(&built.root, &key).into_bytes(),
        );
        files.insert("site/grid/latest".into(), b"v2\n".to_vec());
        files.insert("site/grid/v2/lod.json".into(), ix.to_json().into_bytes());
        let params = |trust: TrustStore, policy| ocw_worldstore::stream::grid::IndexParams {
            trust,
            now_unix_s: NOW,
            policy,
        };
        let trusted = TrustStore::new([root_key.public()]);
        let run = |index: &str, files: &HashMap<String, Vec<u8>>, p| {
            let mut loader = FarViewLoader::new(index, Box::new(Mem(files.clone()))).with_params(p);
            let mut view = FarView::default();
            for _ in 0..100 {
                loader.step(Some((47.1, 9.5)), &mut view);
            }
            (loader, view)
        };
        for index in ["site/grid/v2/root.json", "site/grid/latest"] {
            let (loader, view) = run(
                index,
                &files,
                params(trusted.clone(), UnsignedPolicy::Refuse),
            );
            let (w, h, _, f) = loader.plan().expect(index).counts();
            assert!(w > 0 && h == w && f == 0, "{index}: {w} {h} {f}");
            assert_eq!(view.len(), w);
            assert!(loader.signed);
        }
        // An untrusted root: refused (no far view).
        let (loader, view) = run(
            "site/grid/v2/root.json",
            &files,
            params(TrustStore::default(), UnsignedPolicy::Refuse),
        );
        assert!(
            loader.plan().is_none() && view.is_empty(),
            "{}",
            loader.status
        );
        // A block manifest changed on the site: refused.
        let mut bad = files.clone();
        let m = format!("site/grid/v2/{}", built.root.manifests[0].path);
        bad.get_mut(&m).unwrap().push(b' ');
        let (loader, _) = run(
            "site/grid/v2/root.json",
            &bad,
            params(trusted.clone(), UnsignedPolicy::Refuse),
        );
        assert!(loader.plan().is_none());
        assert!(loader.status.contains("SHA-256"), "{}", loader.status);
        // An unsigned lod.json: only with the switch.
        let (loader, _) = run(
            "site/grid/v2/lod.json",
            &files,
            params(trusted.clone(), UnsignedPolicy::Refuse),
        );
        assert!(loader.plan().is_none(), "{}", loader.status);
        let (loader, _) = run(
            "site/grid/v2/lod.json",
            &files,
            params(trusted, UnsignedPolicy::Warn),
        );
        assert!(loader.plan().is_some());
    }
}
