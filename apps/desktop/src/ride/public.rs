//! Ride → Join → *Public server* on the desktop (spec 11.5 *The public
//! server as the default*, 3.2.1 *Join*): the server every app offers
//! first, the deploy server since spec 11.6 Q1 (b) (`ocw_client::public`).
//!
//! `join public` (the page's first row, the start room's *Open rooms*, `--join public`)
//! fetches the server's join info in the background (10 s, at most 256 kB),
//! checks its world as the kiosk does – an installed package of the
//! server's id whose SHA-256 is the server's, else its id and version –
//! and then joins its desktop link like any `join LINK`. A missing world
//! is said on the page before any connection is opened; when the join info
//! names a download (`world_manifest`) the page offers *Download the world
//! and join* (`join.public --download`), else it says what to install.
//! `net.public_server` (default / off / another join info URL) changes or
//! clears the server without a rebuild; off removes the rows.
//!
//! **Download on join** (spec 4.7.1, W1): with `worlds.download_on_join`
//! auto (the default) a missing world downloads by itself – from the join
//! info's `world_manifest`, else from the signed world catalogue's world
//! with the server's SHA-256, else from the public mirror's copy of the
//! server's world by its id and version ([`public::PUBLIC_WORLD_MIRROR`],
//! checked to name the server's SHA-256 before any package byte) – through `ocw_worldstore::download` (pinned
//! hosts, resume, the mirror, the disk check), its progress on the page;
//! above `worlds.ask_above_mb` (250 MB) or from a site that is not pinned
//! it asks first (*Download the world and join*); `off` only says what is
//! missing.
//!
//! **Stream on join** (spec 4.7.4 Q4 (a), T2): with `worlds.streaming` on
//! (the default) a missing world is not downloaded first: the manifest
//! found as above (the join info's `world_manifest`, the catalogue's, the
//! mirror's) is handed to the join ([`super::join::StreamJoin`]), which
//! rides it as `ocw-desktop --world https://…/manifest.json` does – the
//! chunks streamed into the disk cache (S-2), the ride started once the
//! first 5 km are there. `off`, and the rider's *Download the world and
//! join* (which keeps the whole world for offline rides), download as
//! before.

use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use ocw_client::menu::join::{PublicJoin, PublicState};
use ocw_client::public::{self, Installed, JoinInfo, WorldMatch};
use ocw_render::console::ConsoleState;
use ocw_ui::join::JoinUi;

use super::RideCatalog;
use crate::Args;

/// How the join info is fetched: HTTPS with ureq; tests put in their own
/// (no test touches the network).
#[derive(Resource, Clone)]
pub struct PublicFetcher(pub Arc<FetchFn>);

/// GET a URL as text.
pub type FetchFn = dyn Fn(&str) -> Result<String, String> + Send + Sync;

impl Default for PublicFetcher {
    fn default() -> Self {
        Self(Arc::new(fetch_https))
    }
}

/// GET `url` ([`fetch_status`]); an answer that is not a 200 is an error.
fn fetch_https(url: &str) -> Result<String, String> {
    match fetch_status(url)? {
        (200..=299, text) => Ok(text),
        (status, _) => Err(format!(
            "join info {url} not fetched: http status: {status}"
        )),
    }
}

/// GET `url` (https, or http on this computer: a local test server's
/// `--join-http`): the status and at most [`public::MAX_JOIN_INFO_BYTES`].
pub fn fetch_status(url: &str) -> Result<(u16, String), String> {
    use std::io::Read;
    if !url.starts_with("https://") && !public::valid_manifest_url(url) {
        return Err(format!("{url}: not an https:// URL"));
    }
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(std::time::Duration::from_secs(
            public::FETCH_TIMEOUT_S,
        )))
        .http_status_as_error(false)
        .user_agent(concat!("OpenCyclingWorld/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    let resp = agent
        .get(url)
        .header("Cache-Control", "no-store")
        .call()
        .map_err(|e| format!("join info {url} not fetched: {e}"))?;
    let status = resp.status().as_u16();
    let mut text = String::new();
    resp.into_body()
        .into_reader()
        .take(public::MAX_JOIN_INFO_BYTES)
        .read_to_string(&mut text)
        .map_err(|e| format!("join info {url}: {e}"))?;
    Ok((status, text))
}

/// What the background step found.
enum Outcome {
    /// A download is going on: the world and its progress line.
    Progress(String, String),
    /// Join its link (the world is here, or none is needed).
    Join(JoinInfo),
    /// Join its link, streaming the missing world from this manifest URL
    /// (`worlds.streaming` on, spec 4.7.4 Q4 (a)).
    Stream(JoinInfo, String),
    Missing {
        why: String,
        download: Option<String>,
        hint: String,
    },
    Failed(String),
}

/// The background step in progress.
#[derive(Resource)]
struct Task {
    outcome: Mutex<Receiver<Outcome>>,
    /// The join info asked: the server's, or its room's.
    url: String,
    /// The room and the place in it the rider picked.
    pick: Option<Pick>,
}

/// A room of the public server and where to start in it (degrees; spec
/// 3.2.1 *Riding with others at a place*; `None`: where the room does).
#[derive(Debug, Clone, PartialEq)]
pub struct Pick {
    pub room: String,
    pub at: Option<(f64, f64)>,
}

impl Pick {
    /// The room's link, with the place in it.
    fn link(&self, link: &str) -> Result<String, String> {
        let mut l = ocw_protocol::join::JoinLink::parse(link)?;
        if !ocw_client::menu::rooms::is_main(&self.room) {
            l.room = Some(self.room.clone());
        }
        l.start = (self.at).and_then(|(lat, lon)| ocw_protocol::join::LinkPlace::new(lat, lon));
        Ok(l.to_link())
    }
}

/// Whether a room of the public server refused by itself: closed, gone, or
/// not open yet.
fn closed_room(pick: Option<&Pick>, why: &str) -> bool {
    pick.is_some_and(|p| !ocw_client::menu::rooms::is_main(&p.room))
        && why.contains("http status: 4")
}

/// How the join of a room went ([`start_room`]; `None`: under way).
pub fn joined(world: &World) -> Option<Result<(), String>> {
    use ocw_client::join::JoinState;
    if world.contains_resource::<Task>() {
        return None;
    }
    let info = &world.get_resource::<JoinUi>()?.info;
    match info.public.as_ref().map(|p| &p.state) {
        Some(PublicState::Failed(e)) => return Some(Err(e.clone())),
        Some(PublicState::Missing { why, .. }) => return Some(Err(why.clone())),
        _ => {}
    }
    match &info.flow.state {
        JoinState::Connecting { .. } | JoinState::Loading { .. } => None,
        JoinState::Joined { .. } => Some(Ok(())),
        JoinState::Failed { why, .. } => Some(Err(why.message())),
        JoinState::Idle => Some(Err("not joined".into())),
    }
}

/// What the start room's strip says while the public server is asked or its
/// world downloaded (spec 3.2.8).
pub(super) fn loading(world: &World) -> Option<ocw_client::menu::room::LoadStrip> {
    let task = world.get_resource::<Task>()?;
    let state = world
        .get_resource::<JoinUi>()
        .and_then(|j| j.info.public.as_ref())
        .map(|p| &p.state);
    let (place, step) = match state {
        Some(PublicState::Downloading {
            world, progress, ..
        }) => (
            world.clone(),
            match progress.as_str() {
                "" => "downloading".to_owned(),
                p => format!("downloading, {p}"),
            },
        ),
        _ => match &task.pick {
            Some(p) => (
                super::again::room_name(world, &p.room),
                "asking the server what it rides".into(),
            ),
            None => ("Public server".into(), "asking it what it rides".into()),
        },
    };
    Some(ocw_client::menu::room::LoadStrip {
        place,
        step,
        fraction: None,
    })
}

/// Stops waiting for the public server (its thread's answer is not read).
pub(super) fn cancel(world: &mut World) {
    if world.remove_resource::<Task>().is_some()
        && let Some(p) = world.resource_mut::<JoinUi>().info.public.as_mut()
    {
        p.state = PublicState::Idle;
    }
}

/// Joins `pick`'s room of the public server at its place (`room.join`).
pub fn start_room(world: &mut World, pick: Pick) -> Result<String, String> {
    start_with(world, false, Some(pick))
}

/// The public server's join info URL (`net.public_server`; without the
/// settings – tests – the built-in default).
pub fn url(world: &World) -> Option<String> {
    let v = world
        .get_resource::<ocw_ui::settings::UserSettings>()
        .map_or_else(
            || "default".to_owned(),
            |s| s.value(public::SETTING).to_string(),
        );
    public::resolve_or_default(&v)
}

pub fn build(app: &mut App) {
    app.init_resource::<PublicFetcher>()
        .add_systems(Update, (follow_setting, pump));
}

/// Keeps the Join page's public row in step with the setting.
fn follow_setting(world: &mut World) {
    let url = url(world);
    let Some(mut ui) = world.get_resource_mut::<JoinUi>() else {
        return;
    };
    let now = ui.info.public.as_ref().map(|p| p.url.clone());
    if now != url {
        ui.info.public = url.as_deref().map(PublicJoin::new);
    }
}

/// The installed rideable packages (the World list's).
fn installed(world: &mut World) -> Vec<Installed> {
    super::refresh_catalog(world);
    world
        .resource::<RideCatalog>()
        .0
        .worlds
        .iter()
        .flat_map(ocw_worldstore::discover::WorldEntry::members)
        .filter(|e| e.is_rideable())
        .map(|e| Installed {
            spec: e.spec.clone(),
            id: e.id.clone(),
            version: e.version,
            path: e.path.clone(),
        })
        .collect()
}

/// The SHA-256 of a file (hex), read in pieces.
fn sha256_file(path: &Path) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// How a join gets a missing world (the settings, spec 4.7.1).
#[derive(Clone)]
pub struct JoinWorld {
    pub mode: String,
    pub ask_above_mb: u64,
    /// `worlds.streaming`: on streams a missing world (spec 4.7.4 Q4).
    pub streaming: String,
    pub extra_hosts: String,
    /// The selected server (`net.server`): its files host is trusted for
    /// streaming and downloads like the built-in hosts (spec 4.7.4).
    pub server: public::Server,
    /// The signed world catalogue (`OCW_WORLD_CATALOGUE` for a test
    /// site).
    pub catalogue_url: String,
    /// The public world mirror, when neither the join info nor the
    /// catalogue offers the server's world (`OCW_WORLD_MIRROR` for a test
    /// site, else [`public::PUBLIC_WORLD_MIRROR`]; empty: none).
    pub mirror_url: String,
}

/// A test app's world sites (the catalogue and the mirror instead of
/// the public ones; no test touches the network).
#[derive(Resource, Clone)]
pub struct WorldSites {
    pub catalogue_url: String,
    pub mirror_url: String,
}

impl JoinWorld {
    pub fn of(world: &World) -> Self {
        let sites = world.get_resource::<WorldSites>();
        let get = |k: &str, d: &str| {
            world
                .get_resource::<ocw_ui::settings::UserSettings>()
                .map_or_else(|| d.to_owned(), |s| s.value(k).to_string())
        };
        Self {
            mode: get(public::DOWNLOAD_ON_JOIN, "auto"),
            streaming: get(public::STREAMING, "on"),
            ask_above_mb: get(public::ASK_ABOVE_MB, "250").parse().unwrap_or(250),
            extra_hosts: get("worlds.extra_hosts", "none").replace("none", ""),
            server: public::selected(),
            catalogue_url: sites.map_or_else(
                || {
                    std::env::var("OCW_WORLD_CATALOGUE")
                        .unwrap_or_else(|_| ocw_worldstore::http::DEFAULT_CATALOGUE_URL.into())
                },
                |s| s.catalogue_url.clone(),
            ),
            mirror_url: sites.map_or_else(
                || {
                    std::env::var("OCW_WORLD_MIRROR")
                        .unwrap_or_else(|_| public::PUBLIC_WORLD_MIRROR.into())
                },
                |s| s.mirror_url.clone(),
            ),
        }
    }

    fn hosts(&self) -> ocw_worldstore::http::HostList {
        public::world_hosts_for(self.server, &self.extra_hosts)
    }
}

/// The download engine of the join's world sites.
fn engine(
    plan: &JoinWorld,
    opts: &ocw_worldstore::LoadOptions,
) -> ocw_worldstore::download::Engine {
    ocw_worldstore::download::Engine::new(
        ocw_worldstore::http::HttpConfig {
            hosts: plan.hosts(),
            ..Default::default()
        },
        opts.cache.clone(),
        opts.trust.clone(),
        opts.now_unix_s,
    )
}

/// Where the server's missing world comes from: the join info's manifest
/// (`manifest`), else the catalogue's world of the server's package, else
/// the public mirror's copy; `Err`: what to say (nothing offers it).
fn find_source(
    info: &JoinInfo,
    why: &str,
    manifest: Option<&str>,
    plan: &JoinWorld,
    engine: &ocw_worldstore::download::Engine,
) -> Result<ocw_worldstore::download::DownloadRequest, Box<Outcome>> {
    use ocw_worldstore::download::DownloadRequest;
    let hint = public::install_hint(&info.world_spec().unwrap_or_default());
    let missing = |why: String| Outcome::Missing {
        why,
        download: None,
        hint: hint.clone(),
    };
    Ok(match manifest {
        Some(m) => DownloadRequest {
            manifest_url: m.to_owned(),
            ..DownloadRequest::default()
        },
        None => {
            let Some(sha) = &info.world_sha256 else {
                return Err(Box::new(missing(why.to_owned())));
            };
            let found = engine.catalogue(&plan.catalogue_url).map(|c| {
                c.by_sha256(sha)
                    .filter(|(_, prev)| prev.is_none())
                    .map(|(w, _)| DownloadRequest::of_catalogue(&plan.catalogue_url, w))
            });
            let offered = match found {
                Ok(Some(r)) => Ok(r),
                Ok(None) => Err("the world catalogue does not offer this build".to_owned()),
                Err(e) => {
                    warn!("world catalogue {}: {e}", plan.catalogue_url);
                    Err("the world catalogue cannot be read".to_owned())
                }
            };
            match offered {
                Ok(r) => r,
                // The public mirror's copy of the server's world (the
                // server's SHA-256 is checked before any package byte).
                Err(e) => match info.mirror_manifest(&plan.mirror_url) {
                    Some(m) => {
                        info!("{e}: the world from the public mirror {m}");
                        DownloadRequest {
                            manifest_url: m,
                            ..DownloadRequest::default()
                        }
                    }
                    None => return Err(Box::new(missing(format!("{why} ({e})")))),
                },
            }
        }
    })
}

/// Gets the server's missing world for the join: with `worlds.streaming`
/// on (spec 4.7.4 Q4 (a)) its manifest is found as for a download and
/// the join streams it (the stream starts with the ride, as `--world
/// URL`); streaming off, the rider's *Download the world and join*
/// (`explicit`, kept for offline rides) or no source at all: downloaded
/// as before ([`download_world`], which also says what is missing).
fn get_world(
    info: JoinInfo,
    why: String,
    manifest: Option<String>,
    explicit: bool,
    plan: &JoinWorld,
    opts: &ocw_worldstore::LoadOptions,
    progress: &dyn Fn(String, String),
) -> Outcome {
    let manifest = manifest.or_else(|| info.manifest_for(None));
    let may_stream = public::join_world_way(&plan.streaming, Some(""), explicit)
        != public::JoinWorldWay::Download;
    if may_stream
        && let Ok(req) = find_source(&info, &why, manifest.as_deref(), plan, &engine(plan, opts))
        && let public::JoinWorldWay::Stream(url) =
            public::join_world_way(&plan.streaming, Some(&req.manifest_url), explicit)
    {
        // A site that is not pinned (`worlds.extra_hosts` adds one) is
        // never streamed from: the download asks first, as before.
        if let Err(e) = plan.hosts().check(&url) {
            info!("not streamed: {e}");
            return download_world(info, why, manifest, explicit, plan, opts, progress);
        }
        info!("the server's world streams on join from {url} (worlds.streaming on)");
        return Outcome::Stream(info, url);
    }
    download_world(info, why, manifest, explicit, plan, opts, progress)
}

/// Downloads the server's missing world (`explicit`: the rider asked;
/// else as the settings say) and joins, or says what is missing.
fn download_world(
    info: JoinInfo,
    why: String,
    manifest: Option<String>,
    explicit: bool,
    plan: &JoinWorld,
    opts: &ocw_worldstore::LoadOptions,
    progress: &dyn Fn(String, String),
) -> Outcome {
    use ocw_worldstore::download::{Control, DownloadError};
    let hint = public::install_hint(&info.world_spec().unwrap_or_default());
    let missing = |why: String, download: Option<String>| Outcome::Missing {
        why,
        download,
        hint: hint.clone(),
    };
    let mode = public::join_download(&plan.mode, plan.ask_above_mb, true);
    if !explicit && mode == public::JoinDownload::Off {
        return missing(why, manifest);
    }
    let hosts = plan.hosts();
    let engine = engine(plan, opts);
    let mut req = match find_source(&info, &why, manifest.as_deref(), plan, &engine) {
        Ok(r) => r,
        Err(o) => return *o,
    };
    req.expect_sha256 = info.world_sha256.clone();
    let offer = Some(req.manifest_url.clone());
    if !explicit {
        let pinned = hosts.check(&req.manifest_url).is_ok();
        match public::join_download(&plan.mode, plan.ask_above_mb, pinned) {
            public::JoinDownload::Off => return missing(why, offer),
            public::JoinDownload::Auto { ask_above } => req.ask_above = Some(ask_above),
        }
    }
    let world = info.world_spec().unwrap_or_default();
    progress(world.clone(), String::new());
    let mut last = std::time::Instant::now();
    match engine.download(&req, &Control::default(), &mut |p| {
        if last.elapsed().as_millis() >= 250 {
            last = std::time::Instant::now();
            progress(world.clone(), p.line());
        }
    }) {
        Ok(f) => {
            info!(
                "downloaded {}@{} for the join ({} bytes)",
                f.entry.id, f.entry.version, f.downloaded
            );
            Outcome::Join(info)
        }
        Err(DownloadError::Ask { world, mb }) => missing(
            format!("{why}; {world} is {mb} MB – download it to join?"),
            offer,
        ),
        Err(e) => Outcome::Failed(format!(
            "the world was not downloaded: {}: {e}",
            req.manifest_url
        )),
    }
}

/// The join info → what to do (the background step's core, without the
/// network: `fetch` gets the text). `grid_here`: the grid world ridden
/// now, if any.
fn resolve(
    url: &str,
    fetch: &dyn Fn(&str) -> Result<String, String>,
    installed: &[Installed],
    grid_here: Option<&ocw_protocol::v1::WorldGridId>,
) -> Outcome {
    let info = match fetch(url)
        .and_then(|t| JoinInfo::parse(&t).map_err(|e| format!("join info {url}: {e}")))
    {
        Ok(i) => i,
        Err(e) => return Outcome::Failed(e),
    };
    // The earth root the session pins (spec 4.7.5 *E4c – built*, W7):
    // that version streamed from the start place, before any per-region
    // grid the join info names beside it.
    if let Some(root) = info.earth_root_url(url) {
        info!(earth = %root, "the public server rides the earth root");
        return Outcome::Stream(info, root);
    }
    if info.world_grid_version.is_some() {
        return grid_outcome(info, grid_here);
    }
    match public::match_world(&info, installed, &mut sha256_file) {
        WorldMatch::NotNeeded | WorldMatch::Installed(_) => Outcome::Join(info),
        WorldMatch::Missing { why, download } => Outcome::Missing {
            why,
            download,
            hint: public::install_hint(&info.world_spec().unwrap_or_default()),
        },
    }
}

/// A server on a grid world (spec 4.7.4 *The join of a grid world*): no
/// package to find. The grid ridden here when it is the server's version
/// and root (the join info's `world_grid_version` and `world_sha256`),
/// else that version streamed from the address the server names
/// ([`JoinInfo::grid_root`]; none is guessed); the join checks the loaded
/// root against the server's. Goes with the release after the last room
/// on a per-region grid (spec 4.7.5).
fn grid_outcome(info: JoinInfo, grid_here: Option<&ocw_protocol::v1::WorldGridId>) -> Outcome {
    let version = info.world_grid_version.clone().unwrap_or_default();
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect::<String>();
    if let Some(g) = grid_here
        && g.version == version
        && info
            .world_sha256
            .as_deref()
            .is_none_or(|sha| sha == hex(&g.root_sha256))
    {
        info!(version = %version, "the public server rides the grid loaded here");
        return Outcome::Join(info);
    }
    let spec = info.world_spec().unwrap_or_default();
    match info.grid_root() {
        Some(root) => Outcome::Stream(info, root),
        None => Outcome::Missing {
            why: format!(
                "the public server rides an older map ({spec}) and does not say where it is"
            ),
            download: None,
            hint: NO_ADDRESS.into(),
        },
    }
}

/// What to do about a server on a map without an address.
pub(super) const NO_ADDRESS: &str = "ride somewhere else: World -> Where to ride, or another room";

/// The grid world streamed on join, if it may be (`worlds.streaming` on,
/// a pinned host); else what to say – a grid is never downloaded whole.
fn grid_stream(info: JoinInfo, root: String, plan: &JoinWorld) -> Outcome {
    let spec = info.world_spec().unwrap_or_default();
    if plan.streaming.trim() == "off" {
        return Outcome::Missing {
            why: format!(
                "the public server rides the grid world {spec}, which is streamed, and worlds.streaming is off"
            ),
            download: None,
            hint: "turn worlds.streaming on and join again".into(),
        };
    }
    if let Err(e) = plan.hosts().check(&root) {
        return Outcome::Missing {
            why: format!("the public server rides the grid world {spec}: {e}"),
            download: None,
            hint: "add its host to worlds.extra_hosts and join again".into(),
        };
    }
    info!("the server's grid world streams on join from {root}");
    Outcome::Stream(info, root)
}

/// `join public` / `join.public [--download]`.
pub fn start(world: &mut World, download: bool) -> Result<String, String> {
    start_with(world, download, None)
}

fn start_with(world: &mut World, download: bool, pick: Option<Pick>) -> Result<String, String> {
    let url = url(world).ok_or(
        "no public server: net.public_server is off (set net.public_server default to offer it again)",
    )?;
    if world.contains_resource::<Task>() {
        return Err("already finding the public server".into());
    }
    if world.contains_resource::<super::host::Hosting>() {
        return Err("you host a shared ride: stop hosting before joining another".into());
    }
    if world.resource::<JoinUi>().info.flow.busy() {
        return Err(world.resource::<JoinUi>().info.flow.busy_message());
    }
    let offered = matches!(
        world
            .resource::<JoinUi>()
            .info
            .public
            .as_ref()
            .map(|p| &p.state),
        Some(PublicState::Missing {
            download: Some(_),
            ..
        })
    );
    if download && !offered {
        return Err("the public server names no download for its world".into());
    }
    let installed = installed(world);
    let grid_here = world
        .get_resource::<crate::connection::ClientState>()
        .and_then(|c| c.0.world_grid().cloned());
    let fetch = world.resource::<PublicFetcher>().0.clone();
    let opts = crate::worlds::load_options(world.resource::<Args>())?;
    let plan = JoinWorld::of(world);
    let now = world
        .get_resource::<Time>()
        .map_or(0, |t| t.elapsed_secs_f64() as u64);
    let (tx, rx) = channel();
    let task_url = pick.as_ref().map_or_else(
        || url.clone(),
        |p| ocw_client::room_wait::poll_url(&url, &p.room, None),
    );
    let asked = task_url.clone();
    std::thread::Builder::new()
        .name("ocw-public-join".into())
        .spawn(move || {
            let outcome = match resolve(&task_url, &*fetch, &installed, grid_here.as_ref()) {
                Outcome::Stream(info, root) => grid_stream(info, root, &plan),
                Outcome::Missing {
                    why, download: m, ..
                } => match fetch(&task_url).and_then(|t| JoinInfo::parse(&t)) {
                    Ok(info) => {
                        let tx2 = tx.clone();
                        let progress = move |w, l| {
                            let _ = tx2.send(Outcome::Progress(w, l));
                        };
                        get_world(info, why, m, download, &plan, &opts, &progress)
                    }
                    Err(e) => Outcome::Failed(format!("join info {task_url}: {e}")),
                },
                other => other,
            };
            let _ = tx.send(outcome);
        })
        .map_err(|e| format!("cannot start: {e}"))?;
    world.insert_resource(Task {
        outcome: Mutex::new(rx),
        url: asked,
        pick,
    });
    let host = public::host_of(&url).to_owned();
    if let Some(p) = world.resource_mut::<JoinUi>().info.public.as_mut() {
        p.state = if download {
            PublicState::Downloading {
                world: "the server's world".into(),
                since_s: now,
                progress: String::new(),
            }
        } else {
            PublicState::Fetching { since_s: now }
        };
    }
    info!(server = %host, "finding the public server");
    Ok(format!("finding the public server ({host}) …"))
}

/// Each frame: the background step's answer.
fn pump(world: &mut World) {
    let Some(task) = world.get_resource::<Task>() else {
        return;
    };
    let got = task.outcome.lock().expect("not poisoned").try_recv();
    let outcome = match got {
        Ok(Outcome::Progress(w, line)) => {
            if let Some(p) = world.resource_mut::<JoinUi>().info.public.as_mut() {
                let since_s = match &p.state {
                    PublicState::Downloading { since_s, .. }
                    | PublicState::Fetching { since_s } => *since_s,
                    _ => 0,
                };
                p.state = PublicState::Downloading {
                    world: w,
                    since_s,
                    progress: line,
                };
            }
            return;
        }
        Ok(o) => o,
        Err(std::sync::mpsc::TryRecvError::Empty) => return,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            Outcome::Failed("finding the public server stopped".into())
        }
    };
    let Some(Task { url, pick, .. }) = world.remove_resource::<Task>() else {
        return;
    };
    let state = match outcome {
        Outcome::Join(_) | Outcome::Stream(..) => {
            if let Some(p) = world.resource_mut::<JoinUi>().info.public.as_mut() {
                p.state = PublicState::Idle;
            }
            let info = match outcome {
                Outcome::Stream(info, manifest) => {
                    info!(manifest = %manifest, "joining; the server's world streams on join");
                    world
                        .resource_mut::<ConsoleState>()
                        .print(format!("streaming the server's world from {manifest}"));
                    world.insert_resource(super::join::StreamJoin(manifest));
                    info
                }
                Outcome::Join(info) => {
                    info!("the public server's world is here: joining");
                    info
                }
                _ => unreachable!("matched above"),
            };
            let link = match &pick {
                Some(p) => p.link(&info.link),
                None => Ok(info.link.clone()),
            };
            let went = link.and_then(|l| ocw_ui::join::join_line(world, &l, ""));
            let msg = match went {
                Ok(m) => {
                    // A rejoin fetches this join info again (spec 6.2
                    // *Rejoin*: a new certificate after a restart).
                    crate::reconnect::joined_by_info(world, &url, &info);
                    // *Ride again* goes there the same way.
                    world.insert_resource(super::again::JoinedPublic(pick.clone()));
                    m
                }
                Err(e) => {
                    world.remove_resource::<super::join::StreamJoin>();
                    if ocw_ui::room::in_room(world) {
                        ocw_ui::room::failed(world, e.clone());
                    }
                    format!("not joined: {e}")
                }
            };
            world.resource_mut::<ConsoleState>().print(msg);
            return;
        }
        Outcome::Missing {
            why,
            download,
            hint,
        } => {
            warn!("public server: {why}");
            PublicState::Missing {
                why,
                download,
                hint,
            }
        }
        // The room's own answer is only a status here.
        Outcome::Failed(e) if closed_room(pick.as_ref(), &e) => {
            warn!("public server: {e}");
            PublicState::Failed("This room is not open any more.".into())
        }
        Outcome::Failed(e) => {
            warn!("public server: {e}");
            PublicState::Failed(e)
        }
        Outcome::Progress(..) => unreachable!("handled above"),
    };
    let line = PublicJoin {
        url: String::new(),
        state: state.clone(),
    }
    .status_line(0.0)
    .unwrap_or_default();
    if let Some(p) = world.resource_mut::<JoinUi>().info.public.as_mut() {
        p.state = state;
    }
    if ocw_ui::room::in_room(world) {
        ocw_ui::room::failed(world, line.clone());
    }
    world.resource_mut::<ConsoleState>().print(line);
}

#[cfg(test)]
mod tests {
    use super::*;

    const FP: &str = "0ae1fb51a5eacb8fb1beb577b107b5fa5f7b177f89ccd4cae299c8e23a86ff77";

    #[test]
    fn the_join_info_becomes_a_join_or_a_missing_world() {
        let info = format!(
            r#"{{"join": "ocw://203.0.113.7?cert={FP}&world=liechtenstein@10",
                "world": "liechtenstein", "world_version": 10}}"#
        );
        let fetch = |u: &str| {
            assert_eq!(u, public::PUBLIC_JOIN_INFO);
            Ok(info.clone())
        };
        let here = [Installed {
            spec: "liechtenstein@10".into(),
            id: "liechtenstein".into(),
            version: 10,
            path: None,
        }];
        match resolve(public::PUBLIC_JOIN_INFO, &fetch, &here, None) {
            Outcome::Join(i) => assert!(i.link.starts_with("ocw://203.0.113.7?cert=")),
            _ => panic!("expected a join"),
        }
        match resolve(public::PUBLIC_JOIN_INFO, &fetch, &[], None) {
            Outcome::Missing {
                why,
                download,
                hint,
            } => {
                assert!(why.contains("liechtenstein@10") && download.is_none());
                assert!(hint.contains("install the package liechtenstein@10"));
            }
            _ => panic!("expected the world missing"),
        }
        let down = |_: &str| Err("join info not fetched: timed out".to_string());
        assert!(matches!(
            resolve(public::PUBLIC_JOIN_INFO, &down, &here, None),
            Outcome::Failed(e) if e.contains("timed out")
        ));
    }

    /// Spec 4.7.1 *Download on join*, at the join's layer: the missing
    /// world of the server is found in the signed catalogue by its
    /// SHA-256 and downloaded by itself (auto) when small; above
    /// `worlds.ask_above_mb` the page asks and nothing of the package is
    /// fetched; off says what is missing.
    #[test]
    fn a_missing_world_downloads_on_join_or_asks() {
        use ocw_world::manifest::{Manifest, RootKeyPair, SignedManifest, SigningKeyPair};
        use ocw_worldstore::catalogue::{Catalogue, CatalogueWorld};
        use ocw_worldstore::serve::RangeServer;
        let now = 1_800_000_000;
        let root = RootKeyPair::from_seed("Test root", [5; 32]);
        let cert = root.certify(
            "s",
            SigningKeyPair::public_key_of([6; 32]),
            now - 10,
            now + 1000,
        );
        let key = SigningKeyPair::new([6; 32], cert).unwrap();
        let pkg: Vec<u8> = (0..300_000u32).map(|i| (i % 253) as u8).collect();
        let sha = ocw_world::manifest::sha256(&pkg).to_string();
        let mut m = Manifest::new(
            "test/valley",
            "Fictional Valley",
            4,
            now - 5,
            "test",
            vec![],
        )
        .unwrap();
        m.add_file("valley.ocwpkg", &pkg).unwrap();
        let world: CatalogueWorld = serde_json::from_value(serde_json::json!({
            "id": "test/valley", "name": "Fictional Valley", "version": 4,
            "package": {"path": "test/valley/4/valley.ocwpkg", "size": pkg.len(), "sha256": sha},
            "manifest": {"path": "test/valley/4/manifest.json", "size": 1, "sha256": "00"},
        }))
        .unwrap();
        let site = RangeServer::memory([
            (
                "w/catalogue.json".to_string(),
                Catalogue::new(now - 5, vec![world])
                    .to_signed_json(&key)
                    .into_bytes(),
            ),
            (
                "w/test/valley/4/manifest.json".to_string(),
                SignedManifest::signed(&m, &key).to_json().into_bytes(),
            ),
            ("w/test/valley/4/valley.ocwpkg".to_string(), pkg.clone()),
        ]);
        let info = JoinInfo::parse(&format!(
            r#"{{"join": "ocw://203.0.113.7?cert={FP}&world=valley@4", "world": "valley",
                "world_version": 4, "world_sha256": "{sha}"}}"#
        ))
        .unwrap();
        let dir = std::env::temp_dir().join(format!("ocw-join-download-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let opts = ocw_worldstore::LoadOptions {
            now_unix_s: now,
            ..ocw_worldstore::LoadOptions::new(
                ocw_world::manifest::TrustStore::new([root.public()]),
                ocw_worldstore::WorldCache::new(dir.clone()),
            )
        };
        let plan = |mode: &str, mb: u64| JoinWorld {
            mode: mode.into(),
            ask_above_mb: mb,
            streaming: "off".into(),
            extra_hosts: String::new(),
            server: public::Server::Production,
            catalogue_url: format!("{}/w/catalogue.json", site.url()),
            mirror_url: String::new(),
        };
        let pkg_requests = || {
            site.log()
                .iter()
                .filter(|l| l.path.ends_with(".ocwpkg"))
                .count()
        };
        // off: only what is missing.
        let o = download_world(
            info.clone(),
            "missing".into(),
            None,
            false,
            &plan("off", 250),
            &opts,
            &|_, _| {},
        );
        assert!(matches!(o, Outcome::Missing { .. }));
        assert_eq!(site.log().len(), 0);
        // auto, but over the limit (0 MB): asks, no package byte.
        let o = download_world(
            info.clone(),
            "missing".into(),
            None,
            false,
            &plan("auto", 0),
            &opts,
            &|_, _| {},
        );
        match o {
            Outcome::Missing { why, download, .. } => {
                assert!(
                    why.contains("Fictional Valley is 1 MB – download it to join?"),
                    "{why}"
                );
                assert!(
                    download
                        .unwrap()
                        .ends_with("/w/test/valley/4/manifest.json")
                );
            }
            _ => panic!("expected the question"),
        }
        assert_eq!(pkg_requests(), 0);
        // worlds.streaming on (spec 4.7.4 Q4 (a)): the catalogue's
        // manifest goes to the join, no package byte before the ride.
        let streaming = JoinWorld {
            streaming: "on".into(),
            ..plan("auto", 0)
        };
        let o = get_world(
            info.clone(),
            "missing".into(),
            None,
            false,
            &streaming,
            &opts,
            &|_, _| {},
        );
        match o {
            Outcome::Stream(i, url) => {
                assert_eq!(i, info);
                assert!(url.ends_with("/w/test/valley/4/manifest.json"), "{url}");
            }
            _ => panic!("expected the stream"),
        }
        assert_eq!(pkg_requests(), 0);
        // The selected server's files host streams with no
        // `worlds.extra_hosts` entry (spec 4.7.4); the same host with the
        // production server selected falls back to the download.
        let on_test_host = "https://ocw-test.newk.it/worlds/test/valley/4/manifest.json";
        let testing = JoinWorld {
            server: public::Server::Testing,
            ..streaming.clone()
        };
        let o = get_world(
            info.clone(),
            "missing".into(),
            Some(on_test_host.into()),
            false,
            &testing,
            &opts,
            &|_, _| {},
        );
        assert!(
            matches!(&o, Outcome::Stream(_, url) if url == on_test_host),
            "testing selected: streams from its own host"
        );
        let o = get_world(
            info.clone(),
            "missing".into(),
            Some(on_test_host.into()),
            false,
            &streaming,
            &opts,
            &|_, _| {},
        );
        assert!(
            !matches!(o, Outcome::Stream(..)),
            "production selected: the test host is not trusted"
        );
        assert_eq!(pkg_requests(), 0);
        // Streaming off: today's download (here: asks, 0 MB limit).
        let off = JoinWorld {
            streaming: "off".into(),
            ..plan("auto", 0)
        };
        let o = get_world(
            info.clone(),
            "missing".into(),
            None,
            false,
            &off,
            &opts,
            &|_, _| {},
        );
        assert!(matches!(
            o,
            Outcome::Missing {
                download: Some(_),
                ..
            }
        ));
        assert_eq!(pkg_requests(), 0);
        // The rider's *Download the world and join* downloads the whole
        // world (kept for offline rides) even with streaming on.
        let o = get_world(
            info.clone(),
            "missing".into(),
            None,
            true,
            &JoinWorld {
                streaming: "on".into(),
                ..plan("auto", 250)
            },
            &opts,
            &|_, _| {},
        );
        assert!(matches!(o, Outcome::Join(_)));
        assert_eq!(pkg_requests(), 1);
        assert!(opts.cache.resolve("test/valley@4").is_some());
        let _ = std::fs::remove_dir_all(&dir);
        // auto under the limit: downloaded, then the join.
        let o = download_world(
            info.clone(),
            "missing".into(),
            None,
            false,
            &plan("auto", 250),
            &opts,
            &|_, _| {},
        );
        assert!(matches!(o, Outcome::Join(_)));
        assert_eq!(pkg_requests(), 2);
        assert!(opts.cache.resolve("test/valley@4").is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_file_hash_is_the_sha256() {
        let dir = std::env::temp_dir().join(format!("ocw-public-sha-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.ocwpkg");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            sha256_file(&p).as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert_eq!(sha256_file(&dir.join("missing")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
