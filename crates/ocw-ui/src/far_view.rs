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
            status: "far view: waiting for lod.json".into(),
            attributions: Vec::new(),
            local: None,
        }
    }

    /// Reads kept files (by SHA-256) before fetching.
    pub fn with_local(mut self, local: Local) -> Self {
        self.local = Some(local);
        self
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
            if key == INDEX_KEY {
                match r.and_then(|b| {
                    LodIndex::from_json(&String::from_utf8_lossy(&b)).map_err(|e| e.to_string())
                }) {
                    Ok(ix) => {
                        self.attributions =
                            ix.licences.iter().map(|l| l.attribution.clone()).collect();
                        info!(
                            "far view: {} tiles in {} ({})",
                            ix.tiles.len(),
                            self.index_url,
                            ix.source
                        );
                        self.plan = Some(FarViewPlan::new(ix, base_of(&self.index_url)));
                    }
                    Err(e) => {
                        warn!("far view: {}: {e}", self.index_url);
                        self.status = format!("far view: no index ({e})");
                    }
                }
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

/// Drives the loader every frame (added by [`plugin`]).
pub fn drive_far_view(
    loader: Option<ResMut<FarViewLoader>>,
    world: Option<Res<PackageWorld>>,
    view: Option<Res<ocw_render::RideView>>,
    far_view: Option<ResMut<FarView>>,
    mut commands: Commands,
) {
    let Some(mut loader) = loader else {
        return;
    };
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
#[cfg(not(target_arch = "wasm32"))]
pub struct NativeFetch;

#[cfg(not(target_arch = "wasm32"))]
impl LodFetch for NativeFetch {
    fn request(&self, key: String, url: String, inbox: Inbox) {
        std::thread::spawn(move || {
            let r = if url.starts_with("http://") || url.starts_with("https://") {
                ocw_worldstore::fetch::transport_for(&url)
                    .get(&url, 0)
                    .and_then(|mut resp| {
                        if resp.status != 200 {
                            return Err(format!("{url}: HTTP {}", resp.status));
                        }
                        let mut b = Vec::new();
                        std::io::Read::read_to_end(&mut resp.body, &mut b)
                            .map_err(|e| format!("{url}: {e}"))?;
                        Ok(b)
                    })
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

/// Where a world's `lod.json` is looked for: beside a grid's `grid.json`
/// (a `grid.json#ZONE` URL or path, or a grid folder) or beside a package
/// file.
pub fn index_beside(world: &str) -> String {
    let w = world.split('#').next().unwrap_or(world);
    let w = w.trim_end_matches(['/', '\\']);
    let dir = if w.ends_with(".json") || w.ends_with(".ocwpkg") || w.ends_with(".ocwtile") {
        base_of(w)
    } else {
        w.to_string()
    };
    ocw_worldstore::farview::join(&dir, ocw_world::lod::index::LOD_INDEX_FILE)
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
        assert_eq!(
            index_beside("https://h.invalid/grid/1/"),
            "https://h.invalid/grid/1/lod.json"
        );
    }
}
