//! The browser's GPX import (spec 2.7 *GPX routes for hosted rides*,
//! stage 3; G7 (b): the browser imports for its own ride): Navi → Routes
//! → *Import GPX …* opens the page's file chooser (a `.gpx` file dropped
//! onto the page does the same); the file is matched onto the page's grid
//! world in the background – only the graph blocks its track crosses are
//! fetched over the page's `fetch()` and kept in its chunk store (OPFS),
//! the shared core `ocw_worldstore::stream::grid::gpx::import_gpx` –,
//! while the preview page (`ocw_ui::gpx_preview`, the same as the
//! desktop's) says "fetching N of M map blocks"; then the map, the report,
//! the name and *Trim near home*. *Ride this route* keeps the route with
//! its stripped GPX in the page's storage (`ocw_ui::browser::gpx_routes`)
//! and starts the page again on it (`?route=gpx:KEY`), as a library route
//! does; Navi → Routes lists the kept routes of the page's world.
//!
//! G6 (a): at the start, every kept route of the page's world matched on
//! another version of it is matched again from its kept GPX
//! (`rematch_on_grid`) and its text replaced; a ride on such a route waits
//! for that. A GPX outside every known world gets `choose_zone`'s error,
//! naming the nearest world.
//!
//! The jobs run as `spawn_local` tasks in the browser; natively (the
//! tests) over [`NativeGpxSite`]'s in-memory fetch and store.

use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_client::menu::gpx_preview::{
    GpxPhase, GpxPreview, IMPORT_FILE_COMMAND, IMPORTED_COMMAND, ImportedEntry,
};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, ConsoleState, Permission};
use ocw_ui::browser::gpx_routes::{GpxRouteStore, KeptRoute, NewRoute, source_file};
use ocw_ui::browser::storage::PageStorage;
use ocw_ui::gpx_preview::{GpxPreviewMenu, GpxRequest};
use ocw_world::gpx_import::{ImportOptions, rename_route_text};
use ocw_worldstore::stream::grid::gpx::GridGpxImport;
use ocw_worldstore::stream::grid::{BlockProgress, IndexParams};
use ocw_worldstore::stream::{ChunkStore, RangeFetch};

/// `?route=gpx:KEY`: the page rides the kept imported route KEY.
pub const ROUTE_PREFIX: &str = "gpx:";
/// The console command that forgets a kept imported route.
pub const DELETE_COMMAND: &str = "ride.imported-delete";
/// The page's hidden file input.
pub const INPUT_ID: &str = "ocw-gpx-file";

/// Whether `?route=` names a kept imported route.
pub fn is_imported(route: &str) -> bool {
    route.starts_with(ROUTE_PREFIX)
}

/// `gpx:KEY`.
pub fn route_param(key: &str) -> String {
    format!("{ROUTE_PREFIX}{key}")
}

/// A kept imported route, ready for the ride's start.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedRide {
    pub key: String,
    pub name: String,
    /// The world it was matched on.
    pub world: String,
    /// The route's file text (the shared route text with its origin).
    pub route_text: String,
}

/// The imported route the page's `?route=gpx:KEY` names.
#[derive(Debug, Clone, Default, PartialEq)]
pub enum StartImported {
    #[default]
    None,
    /// Being checked against the world's version (matched again if need
    /// be).
    Waiting(String),
    Ready(ImportedRide),
    Failed(String),
}

/// A job for the import's task.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    /// Match `text` (the file `file`) onto the page's grid world.
    Import {
        generation: u64,
        file: String,
        text: String,
        opts: ImportOptions,
    },
    /// G6: match the kept routes of the page's world again where it has a
    /// new version; then the start route.
    Rematch { start: Option<String> },
}

/// What the task shares with the app.
#[derive(Default)]
struct Inner {
    /// Bumped by every new import and by *Cancel*: a task's result of an
    /// older one is dropped.
    generation: u64,
    /// The import's new phase, for the menu (next frame).
    phase: Option<GpxPhase>,
    /// The last finished import, and the file and text it came from.
    result: Option<GridGpxImport>,
    source: Option<(String, String)>,
    start: StartImported,
    jobs: Vec<Job>,
    /// Lines for the console (rematched or skipped routes).
    lines: Vec<String>,
    /// A route was kept: the page starts again on it.
    chosen: Option<String>,
}

/// The page's GPX import and its kept routes.
#[derive(Resource, Clone)]
pub struct WebGpx {
    /// The page's grid world (`…/root.json#ZONE`); `None`: not a grid
    /// (the import needs one).
    pub spec: Option<String>,
    pub store: GpxRouteStore,
    /// The page's world options (the index's trust and unsigned switch).
    options: Arc<crate::world::WorldOptions>,
    state: Arc<Mutex<Inner>>,
}

impl WebGpx {
    /// The import on the page's world `options` (a grid) with the routes
    /// in `storage`.
    pub fn new(options: &crate::world::WorldOptions, storage: PageStorage) -> Self {
        let spec =
            ocw_worldstore::stream::grid::is_grid_url(&options.spec).then(|| options.spec.clone());
        let start = options
            .route
            .as_deref()
            .filter(|r| !options.free_ride && is_imported(r))
            .map(|r| r[ROUTE_PREFIX.len()..].to_string());
        let store = GpxRouteStore(storage);
        let any = spec.is_some() && !store.list().is_empty();
        let inner = Inner {
            start: start
                .clone()
                .map_or(StartImported::None, StartImported::Waiting),
            jobs: if any || start.is_some() {
                vec![Job::Rematch { start }]
            } else {
                Vec::new()
            },
            ..Inner::default()
        };
        Self {
            spec,
            store,
            options: Arc::new(options.clone()),
            state: Arc::new(Mutex::new(inner)),
        }
    }

    /// The start route, once it is no longer being checked.
    pub fn start(&self) -> StartImported {
        self.state.lock().expect("not poisoned").start.clone()
    }

    /// The kept routes of the world `world_id` as Navi → Routes lists
    /// them.
    pub fn entries(&self, world_id: &str) -> Vec<ImportedEntry> {
        self.store
            .for_world(world_id)
            .into_iter()
            .map(|r| ImportedEntry {
                key: r.key,
                name: r.name,
                length_m: r.length_m,
                climb_m: r.climb_m,
            })
            .collect()
    }
}

/// Where the page keeps the imported routes (tests put a memory map
/// shared by two "pages"; default: the page's `localStorage`).
#[derive(Resource, Clone)]
pub struct GpxStorage(pub PageStorage);

/// The tests' grid site: an in-memory fetch and the page's chunk store.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource, Default)]
pub struct NativeGpxSite {
    pub fetch: ocw_worldstore::stream::MemoryFetch,
    pub store: Arc<ocw_worldstore::stream::MemoryStore>,
}

/// Files the page's chooser or a drop brought: (name, text or error).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
static PICKED: Mutex<Vec<(String, Result<String, String>)>> = Mutex::new(Vec::new());

/// Natively (the tests): the files "chosen" for this app (the global
/// queue is the page's; tests run side by side).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Resource, Default)]
pub struct NativePicked(pub Vec<(String, Result<String, String>)>);

/// Hands a read file to the app (the chooser, a drop, the test hook).
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub fn picked(name: &str, text: Result<String, String>) {
    PICKED
        .lock()
        .expect("not poisoned")
        .push((name.to_string(), text));
}

/// `window.ocw.importGpx(name, text)`: a GPX file's text as if it was
/// chosen (the browser test, other pages' glue).
#[cfg(target_arch = "wasm32")]
#[wasm_bindgen::prelude::wasm_bindgen(js_name = importGpx)]
pub fn page_import_gpx(name: &str, text: &str) {
    picked(name, Ok(text.to_string()));
}

/// The index's checks as the world's (its trust, the page's user keys,
/// the unsigned switch).
fn index_params(world: &World, gpx: &WebGpx) -> Option<IndexParams> {
    let user = world
        .get_resource::<ocw_ui::trust::TrustedKeys>()
        .map(|k| k.roots())
        .unwrap_or_default();
    let now = ocw_server::unix_now_ms() / 1000;
    let config = gpx.options.stream_config_with(now, &user).ok()?;
    Some(IndexParams {
        trust: config.trust,
        now_unix_s: now,
        policy: config.policy,
    })
}

/// Starts importing `text` (the file `file`): the preview page opens and
/// shows the progress.
pub fn start_import(world: &mut World, file: &str, text: String) -> Result<String, String> {
    let gpx = world
        .get_resource::<WebGpx>()
        .cloned()
        .ok_or("no world on this page: a GPX is matched onto its roads")?;
    if gpx.spec.is_none() {
        return Err(
            "this page's world is not a streamed grid world: a GPX is imported onto a grid world"
                .into(),
        );
    }
    crate::routes::alone(world)?;
    let opts = ImportOptions::default();
    {
        let mut s = gpx.state.lock().expect("not poisoned");
        s.generation += 1;
        s.result = None;
        s.source = Some((file.to_string(), text.clone()));
        s.phase = None;
        let generation = s.generation;
        s.jobs.push(Job::Import {
            generation,
            file: file.to_string(),
            text,
            opts,
        });
    }
    world.resource_mut::<GpxPreviewMenu>().start(file);
    ocw_ui::gpx_preview::open_page(world);
    Ok(format!("importing {file} onto this world's roads"))
}

/// The progress of the import `generation` (dropped once it is old).
fn progress(state: &Mutex<Inner>, generation: u64, file: &str, b: &BlockProgress) {
    let mut s = state.lock().expect("not poisoned");
    if s.generation == generation {
        s.phase = Some(GpxPhase::Fetching {
            file: file.to_string(),
            done: b.done,
            total: b.wanted.len(),
        });
    }
}

async fn import<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    keep: Option<&S>,
    spec: &str,
    params: &IndexParams,
    state: &Mutex<Inner>,
    job: (u64, String, String, ImportOptions),
) {
    let (generation, file, text, opts) = job;
    let got = ocw_worldstore::stream::grid::gpx::import_gpx(
        fetch,
        &[spec.to_string()],
        params,
        keep,
        &text,
        &opts,
        &mut |b: &BlockProgress| progress(state, generation, &file, b),
    )
    .await;
    let mut s = state.lock().expect("not poisoned");
    if s.generation != generation {
        return;
    }
    match got {
        Ok(imp) => {
            info!("GPX import: {}", imp.summary().replace('\n', "; "));
            s.phase = Some(GpxPhase::Ready(Box::new(GpxPreview::of_grid(
                &imp,
                &file,
                opts.trim_near_home,
            ))));
            s.result = Some(imp);
        }
        Err(error) => {
            warn!("GPX import of {file}: {error}");
            s.phase = Some(GpxPhase::Failed { file, error });
        }
    }
}

/// G6: the kept routes of the page's world matched again where the world
/// has a new version, then the start route.
async fn rematch<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    keep: Option<&S>,
    spec: Option<&str>,
    params: Option<&IndexParams>,
    gpx: &WebGpx,
    start: Option<String>,
) {
    let mut lines = Vec::new();
    if let (Some(spec), Some(params)) = (spec, params) {
        match ocw_worldstore::stream::grid::open_index(fetch, spec, params, keep).await {
            Ok(v) => {
                let ids: Vec<String> = v
                    .index
                    .zones
                    .iter()
                    .map(|z| {
                        ocw_worldstore::stream::grid::world_id_of(z, &v.version, v.root_sha256)
                    })
                    .collect();
                for r in gpx.store.list() {
                    let ours = ids
                        .iter()
                        .any(|id| ocw_world::grid::same_world(&r.world, id));
                    if !ours || r.version == v.version {
                        continue;
                    }
                    lines.extend(rematch_one(fetch, keep, spec, params, gpx, &r).await);
                }
            }
            // Offline: the kept routes ride as they are.
            Err(e) => warn!("imported routes not checked against the world's version: {e}"),
        }
    }
    let start = start.map(|key| match (gpx.store.get(&key), gpx.store.route_text(&key)) {
        (Some(r), Some(text)) => StartImported::Ready(ImportedRide {
            key,
            name: r.name,
            world: r.world,
            route_text: text,
        }),
        _ => StartImported::Failed(format!(
            "imported route {key:?}: this browser does not keep it (Navi -> Routes lists the ones it keeps)"
        )),
    });
    let mut s = gpx.state.lock().expect("not poisoned");
    s.lines.extend(lines);
    if let Some(st) = start {
        s.start = st;
    }
}

/// One kept route matched again (its line for the console).
async fn rematch_one<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    keep: Option<&S>,
    spec: &str,
    params: &IndexParams,
    gpx: &WebGpx,
    r: &KeptRoute,
) -> Option<String> {
    let (Some(text), Some(kept)) = (gpx.store.route_text(&r.key), gpx.store.kept_gpx(&r.key))
    else {
        return Some(format!(
            "imported route {}: its texts are missing (skipped)",
            r.name
        ));
    };
    let line = match ocw_worldstore::stream::grid::gpx::rematch_on_grid(
        fetch, spec, params, keep, &text, &kept,
    )
    .await
    {
        Ok(Some((new_text, imp))) => {
            let new_text = rename_route_text(&new_text, &r.name);
            match gpx.store.replace(
                &r.key,
                &imp.version,
                &new_text,
                imp.import.length_m(),
                imp.import.climb_m,
            ) {
                Ok(()) => format!(
                    "imported route {} matched again on version {} of {}",
                    r.name, imp.version, imp.world_name
                ),
                Err(e) => format!(
                    "imported route {}: not kept after matching again: {e}",
                    r.name
                ),
            }
        }
        Ok(None) => return None,
        Err(e) => format!(
            "imported route {} could not be matched again on the world's new version (skipped): {e}",
            r.name
        ),
    };
    info!("{line}");
    Some(line)
}

/// Runs the jobs.
fn run_jobs(world: &mut World) {
    let Some(gpx) = world.get_resource::<WebGpx>().cloned() else {
        return;
    };
    let jobs = std::mem::take(&mut gpx.state.lock().expect("not poisoned").jobs);
    if jobs.is_empty() {
        return;
    }
    let params = index_params(world, &gpx);
    #[cfg(target_arch = "wasm32")]
    for job in jobs {
        let gpx = gpx.clone();
        let params = params.clone();
        wasm_bindgen_futures::spawn_local(async move {
            // The world's chunk store: the blocks fetched here ride from it.
            let store = crate::browser::OpfsStore::open().await.ok();
            run(
                &crate::browser::BrowserFetch,
                store.as_ref(),
                &gpx,
                params.as_ref(),
                job,
            )
            .await;
        });
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(site) = world.get_resource::<NativeGpxSite>() else {
            let mut s = gpx.state.lock().expect("not poisoned");
            for job in jobs {
                match job {
                    Job::Import { file, .. } => {
                        s.phase = Some(GpxPhase::Failed {
                            file,
                            error: "no grid site here".into(),
                        });
                    }
                    Job::Rematch { start: Some(key) } => {
                        s.start = StartImported::Failed(format!("{key}: no grid site here"));
                    }
                    Job::Rematch { start: None } => {}
                }
            }
            return;
        };
        for job in jobs {
            bevy::tasks::block_on(run(
                &site.fetch,
                Some(&site.store),
                &gpx,
                params.as_ref(),
                job,
            ));
        }
    }
}

async fn run<F: RangeFetch, S: ChunkStore>(
    fetch: &F,
    keep: Option<&S>,
    gpx: &WebGpx,
    params: Option<&IndexParams>,
    job: Job,
) {
    match job {
        Job::Import {
            generation,
            file,
            text,
            opts,
        } => {
            let (Some(spec), Some(params)) = (gpx.spec.as_deref(), params) else {
                gpx.state.lock().expect("not poisoned").phase = Some(GpxPhase::Failed {
                    file,
                    error: "no grid world on this page".into(),
                });
                return;
            };
            import(
                fetch,
                keep,
                spec,
                params,
                &gpx.state,
                (generation, file, text, opts),
            )
            .await;
        }
        Job::Rematch { start } => {
            rematch(fetch, keep, gpx.spec.as_deref(), params, gpx, start).await;
        }
    }
}

/// The files read, the task's news into the menu, the preview's requests.
fn frame(world: &mut World) {
    #[cfg(target_arch = "wasm32")]
    let files = std::mem::take(&mut *PICKED.lock().expect("not poisoned"));
    #[cfg(not(target_arch = "wasm32"))]
    let files = world
        .get_resource_mut::<NativePicked>()
        .map(|mut p| std::mem::take(&mut p.0))
        .unwrap_or_default();
    for (name, text) in files {
        let line = match text {
            Ok(text) => start_import(world, &name, text),
            Err(e) => Err(format!("{name}: {e}")),
        };
        print(world, line.unwrap_or_else(|e| e));
    }
    let Some(gpx) = world.get_resource::<WebGpx>().cloned() else {
        return;
    };
    let (phase, lines) = {
        let mut s = gpx.state.lock().expect("not poisoned");
        (s.phase.take(), std::mem::take(&mut s.lines))
    };
    for l in lines {
        print(world, l);
    }
    if let Some(p) = phase
        && let Some(mut m) = world.get_resource_mut::<GpxPreviewMenu>()
    {
        m.set_phase(p);
    }
    let requests = world
        .get_resource_mut::<GpxPreviewMenu>()
        .map(|mut m| m.take_requests())
        .unwrap_or_default();
    for r in requests {
        match r {
            GpxRequest::Cancel => {
                let mut s = gpx.state.lock().expect("not poisoned");
                s.generation += 1;
                s.result = None;
                s.phase = None;
            }
            GpxRequest::Reimport {
                trim_near_home,
                gap,
            } => {
                let mut s = gpx.state.lock().expect("not poisoned");
                let Some((file, text)) = s.source.clone() else {
                    continue;
                };
                s.generation += 1;
                let generation = s.generation;
                s.jobs.push(Job::Import {
                    generation,
                    file: file.clone(),
                    text,
                    opts: ImportOptions {
                        trim_near_home,
                        gap,
                        ..ImportOptions::default()
                    },
                });
                drop(s);
                world
                    .resource_mut::<GpxPreviewMenu>()
                    .set_phase(GpxPhase::Reading { file });
            }
            GpxRequest::Ride {
                name,
                trim_near_home,
            } => {
                let line = keep(world, &gpx, &name, trim_near_home);
                if let Err(e) = &line {
                    if let Some(mut m) = world.get_resource_mut::<GpxPreviewMenu>() {
                        m.state.note = Some(format!("Not ridden: {e}."));
                    }
                    // The preview again (its *Ride* row closed the menu).
                    ocw_ui::gpx_preview::open_page(world);
                }
                print(world, line.unwrap_or_else(|e| e));
            }
        }
    }
    let chosen = gpx.state.lock().expect("not poisoned").chosen.take();
    if let Some(key) = chosen
        && let Err(e) = crate::routes::open_route(world, &route_param(&key))
    {
        warn!("imported route: {e}");
    }
}

fn print(world: &mut World, line: String) {
    if line.is_empty() {
        return;
    }
    if let Some(mut c) = world.get_resource_mut::<ConsoleState>() {
        c.print(line);
    }
}

/// *Ride this route*: the finished import kept under `name` (with its
/// kept GPX and origin lines) in the page's storage; the page then starts
/// again on it.
fn keep(world: &World, gpx: &WebGpx, name: &str, trim_near_home: bool) -> Result<String, String> {
    crate::routes::alone(world)?;
    let imp = gpx
        .state
        .lock()
        .expect("not poisoned")
        .result
        .clone()
        .ok_or("the import is not finished")?;
    let key = gpx.store.free_key(name);
    let text = rename_route_text(
        &imp.route_file_text(&source_file(&key), trim_near_home),
        name,
    );
    let kept = gpx.store.keep(
        &key,
        &NewRoute {
            name,
            world: &imp.world_id,
            version: &imp.version,
            length_m: imp.import.length_m(),
            climb_m: imp.import.climb_m,
            route_text: &text,
            kept_gpx: &imp.import.kept_gpx,
        },
    )?;
    gpx.state.lock().expect("not poisoned").chosen = Some(kept.key.clone());
    Ok(format!(
        "{} kept in this browser ({}): the page starts again on it",
        kept.name,
        gpx.store.0.0.describe()
    ))
}

/// `ride.imported-route KEY`: rides a kept imported route (the page
/// starts again on it).
pub fn ride_imported(world: &mut World, key: &str) -> Result<String, String> {
    crate::routes::alone(world)?;
    let gpx = world
        .get_resource::<WebGpx>()
        .cloned()
        .ok_or("no world on this page")?;
    let r = gpx
        .store
        .get(key)
        .ok_or_else(|| format!("no imported route {key:?} in this browser"))?;
    crate::routes::open_route(world, &route_param(key))?;
    Ok(format!("riding {}: the page starts again on it", r.name))
}

/// Opens the page's file chooser (in the key press or click that ran it:
/// the browser allows it then).
#[cfg(target_arch = "wasm32")]
fn choose_file() -> Result<String, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let doc = web_sys::window()
        .and_then(|w| w.document())
        .ok_or("no document")?;
    let input: web_sys::HtmlInputElement = match doc.get_element_by_id(INPUT_ID) {
        Some(e) => e.dyn_into().map_err(|_| "the GPX input is not an input")?,
        None => {
            let e: web_sys::HtmlInputElement = doc
                .create_element("input")
                .map_err(|_| "no input element")?
                .dyn_into()
                .map_err(|_| "no input element")?;
            e.set_type("file");
            e.set_accept(".gpx,application/gpx+xml");
            e.set_id(INPUT_ID);
            let _ = e.set_attribute("style", "display:none");
            let el = e.clone();
            let on = Closure::<dyn FnMut()>::new(move || {
                if let Some(f) = el.files().and_then(|l| l.get(0)) {
                    read_file(f);
                }
            });
            e.set_onchange(Some(on.as_ref().unchecked_ref()));
            on.forget();
            doc.body()
                .ok_or("no page body")?
                .append_child(&e)
                .map_err(|_| "the GPX input could not be added")?;
            e
        }
    };
    input.set_value("");
    input.click();
    Ok("choose a GPX file (or drop one onto the page)".into())
}

#[cfg(not(target_arch = "wasm32"))]
fn choose_file() -> Result<String, String> {
    Err("no file chooser outside the browser".into())
}

/// Reads a chosen or dropped file's text.
#[cfg(target_arch = "wasm32")]
fn read_file(f: web_sys::File) {
    let name = f.name();
    // The limits (G4) are on the track; a file far over them is refused
    // before it is read whole.
    if f.size() > 64.0 * 1024.0 * 1024.0 {
        picked(&name, Err("the file is over 64 MB".into()));
        return;
    }
    wasm_bindgen_futures::spawn_local(async move {
        let text = wasm_bindgen_futures::JsFuture::from(f.text())
            .await
            .ok()
            .and_then(|v| v.as_string())
            .ok_or_else(|| "the file could not be read".to_string());
        picked(&name, text);
    });
}

/// A `.gpx` file dropped onto the page is imported.
#[cfg(target_arch = "wasm32")]
fn listen_for_drops() {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let Some(window) = web_sys::window() else {
        return;
    };
    let over = Closure::<dyn FnMut(web_sys::DragEvent)>::new(|e: web_sys::DragEvent| {
        if e.data_transfer().is_some_and(|d| {
            d.types()
                .iter()
                .any(|t| t.as_string().as_deref() == Some("Files"))
        }) {
            e.prevent_default();
        }
    });
    let drop = Closure::<dyn FnMut(web_sys::DragEvent)>::new(|e: web_sys::DragEvent| {
        let Some(f) = e
            .data_transfer()
            .and_then(|d| d.files())
            .and_then(|l| l.get(0))
        else {
            return;
        };
        e.prevent_default();
        read_file(f);
    });
    let _ = window.add_event_listener_with_callback("dragover", over.as_ref().unchecked_ref());
    let _ = window.add_event_listener_with_callback("drop", drop.as_ref().unchecked_ref());
    over.forget();
    drop.forget();
}

/// The GPX import of a page with a world.
pub struct WebGpxPlugin {
    pub options: crate::world::WorldOptions,
}

impl Plugin for WebGpxPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<ocw_ui::gpx_preview::GpxPreviewPlugin>() {
            app.add_plugins(ocw_ui::gpx_preview::GpxPreviewPlugin);
        }
        let storage = app
            .world()
            .get_resource::<GpxStorage>()
            .map_or_else(PageStorage::local, |s| s.0.clone());
        app.insert_resource(WebGpx::new(&self.options, storage))
            .add_systems(PreUpdate, run_jobs.before(crate::world::stream_world))
            .add_systems(Update, frame);
        #[cfg(target_arch = "wasm32")]
        app.add_systems(Startup, listen_for_drops);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(IMPORT_FILE_COMMAND).about(
                "Import a GPX file onto this world's roads (Navi -> Routes -> Import GPX ...; the browser's file chooser, or drop the file onto the page)",
            ),
            |_, _| choose_file(),
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(IMPORTED_COMMAND)
                .about("Ride a GPX route imported in this browser (Navi -> Routes): the page starts again on it")
                .arg(Arg::new("key").required(true)),
            |world, m| {
                let key = m.get_one::<String>("key").expect("required").clone();
                ride_imported(world, &key)
            },
        ))
        .console_command(ConsoleCommand::new(
            Permission::User,
            Command::new(DELETE_COMMAND)
                .about("Forget a GPX route imported in this browser (its kept GPX too)")
                .arg(Arg::new("key").required(true)),
            |world, m| {
                let key = m.get_one::<String>("key").expect("required").clone();
                let gpx = world
                    .get_resource::<WebGpx>()
                    .ok_or("no world on this page")?;
                gpx.store.remove(&key)?;
                Ok(format!("imported route {key:?} forgotten"))
            },
        ));
    }
}

#[cfg(test)]
mod tests;
