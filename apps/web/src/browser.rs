//! The browser's side of worlds over HTTP (spec §14 Phase 10 B2; wasm32
//! only, kept thin – the logic is in `ocw_worldstore::stream` and
//! `crate::world`, unit-tested natively):
//!
//! - [`BrowserFetch`]: `fetch()` with a `Range` header;
//! - [`OpfsStore`]: the chunk cache's files in the Origin Private File
//!   System (`navigator.storage.getDirectory()`, folder `ocw-worlds`);
//! - [`OpfsFits`]: the training history's FIT files there (folder
//!   `ocw-rides`, spec 14 Phase 7, 7A; the logic in `crate::fitstore`);
//! - the storage estimate and persistence request (`navigator.storage`);
//! - the driver task: [`StreamDriver::step`] in a `spawn_local` loop,
//!   sleeping while idle;
//! - the loading screen: the page's `#ocw-status` shows the progress lines.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use bevy::prelude::*;
use js_sys::{Promise, Reflect, Uint8Array};
use ocw_worldstore::stream::driver::{StreamDriver, StreamShared};
use ocw_worldstore::stream::later::LaterStore;
use ocw_worldstore::stream::progress::Stage;
use ocw_worldstore::stream::{ChunkStore, HttpResponse, RangeFetch};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::{
    FileSystemDirectoryHandle, FileSystemFileHandle, FileSystemGetDirectoryOptions,
    FileSystemGetFileOptions, FileSystemWritableFileStream, Headers, Request, RequestInit,
    Response,
};

use crate::world::{WorldOptions, WorldStream};

/// The OPFS folder of the chunk cache.
pub const OPFS_DIR: &str = "ocw-worlds";

/// A JS error as text.
pub(crate) fn js(e: JsValue) -> String {
    if let Some(err) = e.dyn_ref::<js_sys::Error>() {
        return String::from(err.message());
    }
    if let Some(d) = e.dyn_ref::<web_sys::DomException>() {
        return format!("{}: {}", d.name(), d.message());
    }
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

fn not_found(e: &JsValue) -> bool {
    e.dyn_ref::<web_sys::DomException>()
        .is_some_and(|d| d.name() == "NotFoundError")
}

/// The page's decision for this ride (`window.ocwRideLevel`, JSON;
/// `crate::memory::page_choice`); empty without one.
pub fn ride_level() -> String {
    web_sys::window()
        .and_then(|w| Reflect::get(&w, &"ocwRideLevel".into()).ok())
        .and_then(|v| v.as_string())
        .unwrap_or_default()
}

/// The rider chose another graphics quality in the ride: the page's memory
/// of its rides goes by it (`window.ocwRideMemory.quality`, ocw-gpu.js
/// `ocwLight`; spec 14 Phase 10, 10G *The light version*).
pub fn quality_chosen(name: &str) {
    let get = |of: &JsValue, key: &str| Reflect::get(of, &key.into()).ok();
    let Some(memory) = web_sys::window().and_then(|w| get(&w, "ocwRideMemory")) else {
        return;
    };
    if let Some(f) = get(&memory, "quality").and_then(|f| f.dyn_into::<js_sys::Function>().ok()) {
        let _ = f.call1(&memory, &name.into());
    }
}

/// The wasm module's memory in bytes.
pub fn memory_bytes() -> u64 {
    wasm_bindgen::memory()
        .dyn_into::<js_sys::WebAssembly::Memory>()
        .ok()
        .and_then(|m| m.buffer().dyn_into::<js_sys::ArrayBuffer>().ok())
        .map_or(0, |b| u64::from(b.byte_length()))
}

/// Calls the page's `window.<object>.<method>(args…)` (`object` empty: a
/// function on `window`).
pub(crate) fn call_page(object: &str, method: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let window: JsValue = web_sys::window().ok_or("no window")?.into();
    let this = if object.is_empty() {
        window
    } else {
        Reflect::get(&window, &object.into()).map_err(js)?
    };
    let f = Reflect::get(&this, &method.into())
        .map_err(js)?
        .dyn_into::<js_sys::Function>()
        .map_err(|_| format!("the page has no {object}.{method}()"))?;
    f.apply(&this, &args.iter().collect::<js_sys::Array>())
        .map_err(js)
}

/// A download (spec §14 Phase 10, B6: captures and the ride's FIT file):
/// the page's `window.ocwDownload(name, mime, bytes)` saves it as a file
/// of the browser's downloads.
pub fn download(name: &str, mime: &str, bytes: &[u8]) {
    let data: JsValue = Uint8Array::from(bytes).into();
    if let Err(e) = call_page("", "ocwDownload", &[name.into(), mime.into(), data]) {
        error!("download {name}: {e}");
    }
}

/// A short vibration of `ms` milliseconds (spec 3.2.3 *Haptics*, TS6):
/// `navigator.vibrate(ms)` where the browser has it (Chrome and Firefox on
/// Android). Looked up first, so a browser without the Vibration API (iOS
/// Safari, most desktops) gets nothing and nothing throws; a call the
/// browser refuses (no user gesture yet, a page in the background) is
/// ignored too.
pub fn vibrate(ms: u32) {
    let Some(nav) = web_sys::window().map(|w| w.navigator()) else {
        return;
    };
    let Ok(f) = Reflect::get(&nav, &"vibrate".into()) else {
        return;
    };
    if let Some(f) = f.dyn_ref::<js_sys::Function>() {
        let _ = f.call1(&nav, &JsValue::from(ms));
    }
}

/// Opens `url` in a new tab (the simple Strava upload, spec §2.8.1). The
/// key or click that chose the menu row a frame before still counts as
/// the user's gesture (browsers allow a few seconds); `Err` when the
/// browser blocked it anyway.
pub fn open_tab(url: &str) -> Result<(), String> {
    let window = web_sys::window().ok_or("no window")?;
    match window.open_with_url_and_target(url, "_blank") {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("the browser blocked the new tab".into()),
        Err(e) => Err(js(e)),
    }
}

/// The page's folder (File System Access API, `window.ocwActivities`):
/// the activities folder, the one folder for everything (spec §2.8.1
/// *Where an S recording is written*, v4.82).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageFolder {
    Activities,
}

impl PageFolder {
    fn object(self) -> &'static str {
        match self {
            Self::Activities => "ocwActivities",
        }
    }
}

/// Saves a file into the folder the rider chose (a `/` in `path` makes
/// subfolders), else as a download (named by the file). Returns where it
/// went (`"folder:OCW"`, `"download"`).
pub fn folder_save(f: PageFolder, path: &str, mime: &str, bytes: &[u8]) -> String {
    let data: JsValue = Uint8Array::from(bytes).into();
    match call_page(f.object(), "save", &[path.into(), mime.into(), data]) {
        Ok(v) => v.as_string().unwrap_or_else(|| "download".into()),
        Err(e) => {
            warn!("{path}: {e}; downloading it");
            download(path.rsplit('/').next().unwrap_or(path), mime, bytes);
            "download".into()
        }
    }
}

/// The folder's name while it may be written (`None`: no folder chosen,
/// or its permission is to be asked again).
pub fn folder_name(f: PageFolder) -> Option<String> {
    call_page(f.object(), "folder", &[])
        .ok()
        .and_then(|v| v.as_string())
}

/// Whether the browser can keep a folder (File System Access API).
pub fn folder_supported(f: PageFolder) -> bool {
    call_page(f.object(), "supported", &[])
        .ok()
        .and_then(|v| v.as_bool())
        .unwrap_or(false)
}

/// Asks for the folder (needs the user's gesture: a key or click a
/// moment ago).
pub fn folder_choose(f: PageFolder) -> Result<(), String> {
    call_page(f.object(), "choose", &[]).map(|_| ())
}

/// Forgets the folder (downloads again).
pub fn folder_forget(f: PageFolder) -> Result<(), String> {
    call_page(f.object(), "forget", &[]).map(|_| ())
}

/// Tells the page that the renderer stopped (spec §14 Phase 10 B7,
/// `window.ocwRenderFailed(kind, description)`): on WebGPU the page falls
/// back to the WebGL 2 build, else it shows the error.
pub fn render_failed(kind: &str, description: &str) {
    if let Err(e) = call_page("", "ocwRenderFailed", &[kind.into(), description.into()]) {
        error!("the page was not told of the renderer error: {e}");
    }
}

/// Starts the page's video recorder on the canvas (`window.ocwVideo`).
pub fn video_start(name: &str) -> Result<(), String> {
    call_page("ocwVideo", "start", &[name.into()]).map(|_| ())
}

/// Stops it; the page downloads the video.
pub fn video_stop() -> Result<(), String> {
    call_page("ocwVideo", "stop", &[]).map(|_| ())
}

/// Milliseconds since the page started.
pub(crate) fn now_ms() -> f64 {
    web_sys::window()
        .and_then(|w| w.performance())
        .map_or(0.0, |p| p.now())
}

pub(crate) async fn sleep(ms: i32) {
    let p = Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = JsFuture::from(p).await;
}

/// GET `url` as text, not from the cache (a rejoin's join info, spec 6.2
/// *Rejoin*: the server's certificate may be new after a restart).
pub(crate) async fn fetch_text(url: &str) -> Result<String, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = RequestInit::new();
    init.set_method("GET");
    // Past any cache (the server sends no-store; a query is the simplest
    // way without a CORS preflight).
    let sep = if url.contains('?') { '&' } else { '?' };
    let fresh = format!("{url}{sep}t={}", js_sys::Date::now() as u64);
    let req = Request::new_with_str_and_init(&fresh, &init).map_err(js)?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|e| format!("join info {url}: {}", js(e)))?
        .dyn_into()
        .map_err(js)?;
    if !resp.ok() {
        return Err(format!("join info {url}: HTTP {}", resp.status()));
    }
    JsFuture::from(resp.text().map_err(js)?)
        .await
        .map_err(|e| format!("join info {url}: {}", js(e)))?
        .as_string()
        .ok_or_else(|| format!("join info {url}: no text"))
}

/// Where the last world list is kept (`localStorage`).
const WORLD_LIST_KEY: &str = "ocw.world-list";

fn world_list_cache() -> ocw_worldstore::world_list::ListCache {
    ocw_ui::browser::storage::PageStorage::local()
        .0
        .get(WORLD_LIST_KEY)
        .map(|t| ocw_worldstore::world_list::ListCache::from_json(&t))
        .unwrap_or_default()
}

/// The list kept from an earlier visit (shown until the server's comes,
/// and offline).
pub(crate) fn kept_world_list(
    url: &str,
    trust: &ocw_worldstore::world_list::ListTrust,
) -> Option<ocw_ui::world_list::KeptList> {
    let cache = world_list_cache();
    Some(ocw_ui::world_list::KeptList {
        worlds: cache.list(url, trust)?.worlds,
        fetched_unix_s: cache.fetched_unix_s,
    })
}

/// The server's world list (World → Where to ride, spec 3.2.1) with
/// `fetch()`, one file after the other, each revalidated by the browser's
/// cache (`no-cache`: a conditional request, 304 when nothing changed);
/// the answer goes to `inbox`, what to keep of it into the page's storage.
pub(crate) fn fetch_world_list(
    url: String,
    inbox: ocw_ui::world_list::Inbox,
    mut trust: ocw_worldstore::world_list::ListTrust,
) {
    use ocw_worldstore::world_list::{Answer, ListFetch};
    wasm_bindgen_futures::spawn_local(async move {
        let now = (js_sys::Date::now() / 1000.0) as i64;
        trust.now_unix_s = now;
        let kept = world_list_cache();
        let mut f = ListFetch::with(&url, trust, kept.clone());
        while let Some(u) = f.next_url() {
            let a = match get(&u, None, Some(web_sys::RequestCache::NoCache)).await {
                Ok(r) => Answer::of_status(&u, r.status, r.body),
                Err(e) => Answer::Failed(e),
            };
            f.feed(a);
        }
        if let Some(new) = f.cache(now)
            && new != kept
            && let Err(e) = ocw_ui::browser::storage::PageStorage::local()
                .0
                .set(WORLD_LIST_KEY, &new.to_json())
        {
            warn!("the world list is not kept: {e}");
        }
        let got = f
            .result()
            .cloned()
            .unwrap_or_else(|| Err(format!("{url}: unfinished")));
        if let Ok(mut g) = inbox.lock() {
            *g = Some(got);
        }
    });
}

/// GETs a small text for [`ocw_ui::rooms`], fresh from the server.
pub(crate) fn fetch_room_text(url: String, inbox: ocw_ui::rooms::TextInbox) {
    wasm_bindgen_futures::spawn_local(async move {
        let got = get(&url, None, Some(web_sys::RequestCache::NoStore))
            .await
            .map(|r| (r.status, String::from_utf8_lossy(&r.body).into_owned()));
        if let Ok(mut g) = inbox.lock() {
            *g = Some(got);
        }
    });
}

/// The far view's files (spec 4.7.4 S-3b) with `fetch()`.
pub struct FarViewFetch;

impl ocw_ui::far_view::LodFetch for FarViewFetch {
    fn request(&self, key: String, url: String, inbox: ocw_ui::far_view::Inbox) {
        wasm_bindgen_futures::spawn_local(async move {
            use ocw_ui::far_view::FetchFail;
            let r = match BrowserFetch.get(&url, None).await {
                Ok(resp) if resp.status == 200 => Ok(resp.body),
                Ok(resp) => Err(FetchFail::status(&url, resp.status)),
                Err(e) => Err(e.into()),
            };
            inbox.put(key, r);
        });
    }
}

/// A file of the material library's texture set (`crate::materials`), its
/// SHA-256 checked by the browser (`integrity`); `index.json` is
/// revalidated, the packs carry their hash in their name.
pub(crate) fn fetch_material(
    url: String,
    integrity: Option<String>,
    request: ocw_render::material_stream::Request,
    inbox: ocw_render::material_stream::Inbox,
) {
    wasm_bindgen_futures::spawn_local(async move {
        let cache = integrity
            .is_none()
            .then_some(web_sys::RequestCache::NoCache);
        let r = get_checked(&url, None, cache, integrity.as_deref()).await;
        let r = r.and_then(|resp| match resp.status {
            200 => Ok(resp.body),
            s => Err(format!("{url}: HTTP {s}")),
        });
        inbox.put(request, r);
    });
}

/// A colour table for `look.table` (`ocw_render::colour`): the address is
/// relative to the page.
pub(crate) fn fetch_colour_table(url: String, inbox: ocw_render::colour::TableInbox) {
    wasm_bindgen_futures::spawn_local(async move {
        let r = get(&url, None, Some(web_sys::RequestCache::NoCache)).await;
        let r = r.and_then(|resp| match resp.status {
            200 => Ok(resp.body),
            s => Err(format!("HTTP {s}")),
        });
        inbox.put(url, r);
    });
}

/// `fetch()` with `Range: bytes=a-b`.
pub struct BrowserFetch;

impl RangeFetch for BrowserFetch {
    async fn get(&self, url: &str, range: Option<Range<u64>>) -> Result<HttpResponse, String> {
        get(url, range, None).await
    }
}

async fn get(
    url: &str,
    range: Option<Range<u64>>,
    cache: Option<web_sys::RequestCache>,
) -> Result<HttpResponse, String> {
    get_checked(url, range, cache, None).await
}

/// [`get`]; with an `integrity` (`sha256-…`) the browser refuses other
/// bytes.
async fn get_checked(
    url: &str,
    range: Option<Range<u64>>,
    cache: Option<web_sys::RequestCache>,
    integrity: Option<&str>,
) -> Result<HttpResponse, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = RequestInit::new();
    init.set_method("GET");
    if let Some(c) = cache {
        init.set_cache(c);
    }
    if let Some(i) = integrity {
        init.set_integrity(i);
    }
    let headers = Headers::new().map_err(js)?;
    if let Some(r) = &range {
        headers
            .set(
                "Range",
                &format!("bytes={}-{}", r.start, r.end.saturating_sub(1)),
            )
            .map_err(js)?;
    }
    init.set_headers(&headers);
    let req = Request::new_with_str_and_init(url, &init).map_err(js)?;
    let resp: Response = JsFuture::from(window.fetch_with_request(&req))
        .await
        .map_err(|e| format!("{url}: {}", js(e)))?
        .dyn_into()
        .map_err(js)?;
    let status = resp.status();
    // A whole file (no range) is a graph block or small file: refuse one
    // over the block limit before reading it (it is held twice in memory
    // while it is copied out of the response).
    if range.is_none()
        && let Some(n) = resp
            .headers()
            .get("Content-Length")
            .ok()
            .flatten()
            .and_then(|v| v.parse::<u64>().ok())
        && n > ocw_worldstore::stream::MAX_BLOCK_BYTES
    {
        return Err(format!(
            "{url}: {} MB is over the {} MB limit for a whole file",
            n.div_ceil(1 << 20),
            ocw_worldstore::stream::MAX_BLOCK_BYTES >> 20
        ));
    }
    let buf = JsFuture::from(resp.array_buffer().map_err(js)?)
        .await
        .map_err(|e| format!("{url}: {}", js(e)))?;
    Ok(HttpResponse {
        status,
        body: Uint8Array::new(&buf).to_vec(),
    })
}

/// The chunk files in the Origin Private File System.
pub struct OpfsStore {
    dir: FileSystemDirectoryHandle,
}

impl OpfsStore {
    pub async fn open() -> Result<Self, String> {
        Self::open_dir(OPFS_DIR).await
    }

    /// The folder `name` of the Origin Private File System (made if
    /// needed).
    pub async fn open_dir(name: &str) -> Result<Self, String> {
        if !opfs_supported() {
            return Err("this browser has no Origin Private File System".into());
        }
        let window = web_sys::window().ok_or("no window")?;
        let root: FileSystemDirectoryHandle =
            JsFuture::from(window.navigator().storage().get_directory())
                .await
                .map_err(js)?
                .dyn_into()
                .map_err(js)?;
        let opts = FileSystemGetDirectoryOptions::new();
        opts.set_create(true);
        let dir = JsFuture::from(root.get_directory_handle_with_options(name, &opts))
            .await
            .map_err(js)?
            .dyn_into()
            .map_err(js)?;
        Ok(Self { dir })
    }
}

impl ChunkStore for OpfsStore {
    async fn read(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        let handle = match JsFuture::from(self.dir.get_file_handle(name)).await {
            Ok(h) => h,
            Err(e) if not_found(&e) => return Ok(None),
            Err(e) => return Err(js(e)),
        };
        let handle: FileSystemFileHandle = handle.dyn_into().map_err(js)?;
        let file: web_sys::File = JsFuture::from(handle.get_file())
            .await
            .map_err(js)?
            .dyn_into()
            .map_err(js)?;
        let buf = JsFuture::from(file.array_buffer()).await.map_err(js)?;
        Ok(Some(Uint8Array::new(&buf).to_vec()))
    }

    async fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        let opts = FileSystemGetFileOptions::new();
        opts.set_create(true);
        let handle: FileSystemFileHandle =
            JsFuture::from(self.dir.get_file_handle_with_options(name, &opts))
                .await
                .map_err(js)?
                .dyn_into()
                .map_err(js)?;
        let w: FileSystemWritableFileStream = JsFuture::from(handle.create_writable())
            .await
            .map_err(js)?
            .dyn_into()
            .map_err(js)?;
        // A copy owned by JS: the stream may read it after wasm memory grew.
        let data = Uint8Array::from(bytes);
        JsFuture::from(w.write_with_js_u8_array(&data).map_err(js)?)
            .await
            .map_err(js)?;
        JsFuture::from(w.close()).await.map_err(js)?;
        Ok(())
    }

    async fn remove(&self, name: &str) -> Result<(), String> {
        match JsFuture::from(self.dir.remove_entry(name)).await {
            Ok(_) => Ok(()),
            Err(e) if not_found(&e) => Ok(()),
            Err(e) => Err(js(e)),
        }
    }
}

/// Whether the page has `navigator.storage.getDirectory` (OPFS; not in
/// older browsers or pages that are not a secure context).
pub fn opfs_supported() -> bool {
    let Some(window) = web_sys::window() else {
        return false;
    };
    let nav: JsValue = window.navigator().into();
    Reflect::get(&nav, &"storage".into())
        .ok()
        .filter(|s| !s.is_undefined() && !s.is_null())
        .and_then(|s| Reflect::get(&s, &"getDirectory".into()).ok())
        .is_some_and(|f| f.is_function())
}

/// The training history's FIT files in OPFS (spec 14 Phase 7, 7A): each
/// operation opens the folder and runs on its own task; what finished
/// waits in `done` for `crate::fitstore::apply_fits`.
pub struct OpfsFits {
    done: Arc<Mutex<Vec<crate::fitstore::FitDone>>>,
}

impl OpfsFits {
    /// `None` where the browser has no OPFS (the fallback).
    pub fn new() -> Option<Self> {
        opfs_supported().then(|| Self {
            done: Arc::default(),
        })
    }

    fn run(&self, op: impl std::future::Future<Output = crate::fitstore::FitDone> + 'static) {
        let done = self.done.clone();
        wasm_bindgen_futures::spawn_local(async move {
            let d = op.await;
            done.lock().expect("not poisoned").push(d);
        });
    }
}

impl crate::fitstore::FitBackend for OpfsFits {
    fn probe(&self) {
        self.run(async {
            // A write and a remove: a private window may refuse them.
            let r = async {
                let s = OpfsStore::open_dir(crate::fitstore::FITS_DIR).await?;
                s.write(".probe", b"ok").await?;
                s.remove(".probe").await
            }
            .await;
            crate::fitstore::FitDone::Probed(r)
        });
    }

    fn save(&self, id: &str, bytes: Vec<u8>) {
        let id = id.to_string();
        self.run(async move {
            let name = crate::fitstore::file_name(&id);
            let result = async {
                let s = OpfsStore::open_dir(crate::fitstore::FITS_DIR).await?;
                s.write(&name, &bytes).await
            }
            .await;
            crate::fitstore::FitDone::Saved { id, result }
        });
    }

    fn read(&self, id: &str) {
        let id = id.to_string();
        self.run(async move {
            let name = crate::fitstore::file_name(&id);
            let result = async {
                let s = OpfsStore::open_dir(crate::fitstore::FITS_DIR).await?;
                s.read(&name).await
            }
            .await;
            crate::fitstore::FitDone::Read { id, result }
        });
    }

    fn remove(&self, id: &str) {
        let id = id.to_string();
        self.run(async move {
            let name = crate::fitstore::file_name(&id);
            let result = async {
                let s = OpfsStore::open_dir(crate::fitstore::FITS_DIR).await?;
                s.remove(&name).await
            }
            .await;
            crate::fitstore::FitDone::Removed { id, result }
        });
    }

    fn take_done(&self) -> Vec<crate::fitstore::FitDone> {
        std::mem::take(&mut self.done.lock().expect("not poisoned"))
    }
}

/// The browser's quota for the origin and whether its storage persists
/// (asks for persistence first).
async fn storage_estimate(ask: bool) -> (Option<u64>, Option<bool>) {
    let Some(window) = web_sys::window() else {
        return (None, None);
    };
    let storage = window.navigator().storage();
    if ask && let Ok(p) = storage.persist() {
        let _ = JsFuture::from(p).await;
    }
    let quota = match storage.estimate() {
        Ok(p) => JsFuture::from(p)
            .await
            .ok()
            .and_then(|e| Reflect::get(&e, &"quota".into()).ok())
            .and_then(|q| q.as_f64())
            .map(|q| q as u64),
        Err(_) => None,
    };
    let persisted = match storage.persisted() {
        Ok(p) => JsFuture::from(p).await.ok().and_then(|v| v.as_bool()),
        Err(_) => None,
    };
    (quota, persisted)
}

/// The brand font (spec 3.2.7 *Brand font*): the page fetches it from the
/// public server's `/fonts/` (`window.ocwBrandFont`, a `Uint8Array`;
/// `false` when it is not there – the open fallback stays) while the module
/// starts; the first frame that sees it hands it to the text.
fn take_brand_font(mut extra: ResMut<ocw_render::font::ExtraFonts>, mut done: Local<bool>) {
    if *done {
        return;
    }
    let Some(window) = web_sys::window() else {
        *done = true;
        return;
    };
    let window: JsValue = window.into();
    let Ok(v) = Reflect::get(&window, &"ocwBrandFont".into()) else {
        *done = true;
        return;
    };
    if v.is_undefined() || v.is_null() {
        return; // still on its way (or no page support: stays at the fallback)
    }
    *done = true;
    if let Some(bytes) = v.dyn_ref::<Uint8Array>() {
        let source = Reflect::get(&window, &"ocwBrandFontUrl".into())
            .ok()
            .and_then(|u| u.as_string())
            .unwrap_or_else(|| "the page".into());
        extra.queue.push(ocw_render::font::FontFile {
            source,
            bytes: bytes.to_vec(),
        });
        // The page's copy is not needed any more.
        let _ = Reflect::set(&window, &"ocwBrandFont".into(), &JsValue::FALSE);
    }
}

/// Starts the world's driver task (with `?world=`) and the loading screen.
pub fn start_world(app: &mut App, mut world: Option<WorldOptions>) {
    // The place's name for the loading screen's title until the map says
    // its own (the page has it from the address or the join info).
    if let Some(w) = world.as_mut() {
        w.place = web_sys::window()
            .and_then(|w| Reflect::get(&w, &"ocwPlace".into()).ok())
            .and_then(|v| v.as_string())
            .filter(|p| !p.is_empty());
    }
    app.insert_resource(crate::loading::PageClock(|| now_ms() / 1000.0))
        .add_systems(
            Update,
            (
                loading_screen.after(crate::loading::step_loading_screen),
                mark_the_workshop,
                take_brand_font,
            ),
        );
    // The globe's and *Where I am*'s roads also on a page without a world.
    let opts = world.clone().unwrap_or_else(|| WorldOptions::new(""));
    let now_unix_s = (js_sys::Date::now() / 1000.0) as i64;
    let user = user_roots(app.world());
    // Change world's globe: the roads of the graph blocks under its view
    // close in (spec 3.2.1), checked as this ride's and kept in its store.
    app.insert_resource(ocw_ui::globe_roads::GlobeBlockFetch(Box::new(
        GlobeBlocksWeb {
            params: ocw_worldstore::stream::grid::IndexParams {
                trust: ocw_worldstore::userkeys::with_user_keys(opts.trust_store(), &user),
                now_unix_s,
                policy: opts.list_trust().policy,
            },
            source: Arc::new(Default::default()),
            use_cache: opts.use_cache,
        },
    )));
    if let Some(opts) = world {
        drive_world(app.world_mut(), &opts);
    }
}

/// The user keys this browser trusts (spec §4.7 *User keys*).
fn user_roots(world: &World) -> Vec<ocw_world::manifest::RootKey> {
    let mut keys = world
        .get_resource::<ocw_ui::trust::TrustedKeys>()
        .map(|k| k.roots())
        .unwrap_or_default();
    keys.extend(ocw_worldstore::userkeys::once_roots());
    keys
}

/// The address without a load (nothing of the page's history changes).
pub fn replace_query(query: &str) {
    let Some(w) = web_sys::window() else { return };
    let path = w.location().pathname().unwrap_or_default();
    if let Ok(h) = w.history() {
        let _ = h.replace_state_with_url(&JsValue::NULL, "", Some(&format!("{path}{query}")));
    }
}

/// Starts the driver task of the [`WorldStream`] there is.
pub fn drive_world(world: &mut World, opts: &WorldOptions) {
    let Some((shared, remote)) = world
        .get_resource::<WorldStream>()
        .map(|s| (s.shared.clone(), s.session.remote.is_some()))
    else {
        return;
    };
    let now_unix_s = (js_sys::Date::now() / 1000.0) as i64;
    let user = user_roots(world);
    let config = match opts.stream_config_with(now_unix_s, &user) {
        Ok(c) => c,
        Err(e) => {
            let mut s = shared.lock().expect("not poisoned");
            s.progress.stage = Stage::Failed;
            s.progress.error = Some(e);
            return;
        }
    };
    let roads = opts.roads_to_open(remote);
    wasm_bindgen_futures::spawn_local(drive(shared, config, opts.use_cache, roads));
}

/// The Change world globe's graph blocks in the browser (spec 3.2.1
/// *Start point on the globe*): `fetch()` from the page, each block from
/// the Origin Private File System by its SHA-256 first, else fetched,
/// checked against the signed block manifest and kept there – the store a
/// ride from there reads. A block no longer under the view when its turn
/// comes is skipped.
struct GlobeBlocksWeb {
    params: ocw_worldstore::stream::grid::IndexParams,
    source: Arc<ocw_worldstore::globe_blocks::BlockSource>,
    use_cache: bool,
}

impl ocw_ui::globe_roads::BlockFetch for GlobeBlocksWeb {
    fn request(
        &self,
        ask: ocw_worldstore::globe_blocks::BlockAsk,
        jobs: ocw_worldstore::globe_blocks::BlockJobs,
    ) {
        let (params, source, use_cache) =
            (self.params.clone(), self.source.clone(), self.use_cache);
        wasm_bindgen_futures::spawn_local(async move {
            if !jobs.wanted(&ask.key) {
                return;
            }
            let store = if use_cache {
                OpfsStore::open().await.ok()
            } else {
                None
            };
            let got = source
                .lines(&BrowserFetch, &ask, &params, store.as_ref())
                .await;
            jobs.put(ask.key, got);
        });
    }
}

async fn drive(
    shared: Arc<Mutex<StreamShared>>,
    config: ocw_worldstore::stream::driver::StreamConfig,
    use_cache: bool,
    roads: crate::world::RoadsToOpen,
) {
    let store = if use_cache {
        match OpfsStore::open().await {
            Ok(s) => Some(s),
            Err(e) => {
                warn!("no OPFS ({e}): the world is not cached");
                None
            }
        }
    } else {
        None
    };
    // Written between the tiles: nothing waits for the device's store.
    let limit = match config.keep {
        Some(_) => PHONE_WAITING_BYTES,
        None => WAITING_BYTES,
    };
    let store = store.map(|s| Arc::new(LaterStore::new(s, limit)));
    let (quota, persisted) = storage_estimate(store.is_some()).await;
    {
        let mut s = shared.lock().expect("not poisoned");
        s.quota = quota;
        s.persisted = persisted;
    }
    // The earth (spec 4.7.5: `?world=…/earth/root.json#LAT,LON`), a local
    // build's grid (`…/root.json[#ZONE]`, the unsigned `…/grid.json`) or
    // the one a server names (4.7.4 S-3c): its signed root and
    // block manifests checked, its blocks joined into the base here, its
    // tiles through the same driver from the tile files. The root, the
    // manifests and the blocks are kept in OPFS beside the tiles, so the
    // version the last ride pinned starts offline too.
    if ocw_worldstore::stream::grid::is_grid_url(&config.world) {
        let params = ocw_worldstore::stream::grid::IndexParams {
            trust: config.trust.clone(),
            now_unix_s: config.now_unix_s,
            policy: config.policy,
        };
        // The loading screen counts the graph blocks (spec 4.7.4 *The
        // browser's lean grid ride*).
        let progress = shared.clone();
        let mut on_block = move |b: &ocw_worldstore::stream::grid::BlockProgress| {
            progress
                .lock()
                .expect("not poisoned")
                .progress
                .set_blocks(b);
        };
        let opened = crate::world::open_grid(
            &BrowserFetch,
            &config.world,
            &params,
            store.as_ref(),
            &roads,
            &mut on_block,
        )
        .await;
        let (g, lean) = match opened {
            Ok(g) => g,
            Err(e) => {
                let mut s = shared.lock().expect("not poisoned");
                s.progress.stage = Stage::Failed;
                s.progress.error = Some(e);
                return;
            }
        };
        let loaded = lean.as_ref().map(|(_, p, _)| p.blocks().len());
        info!(
            "grid zone {}: {} blocks, {} tiles{}",
            g.zone.zone,
            g.zone.blocks.len(),
            g.zone.tiles.len(),
            match loaded {
                Some(n) => format!(
                    " – the graph blocks around the start loaded ({n}), the others as the rider nears them"
                ),
                None if g.whole_graph => String::new(),
                None => " (a part: joined at the cut ends)".to_string(),
            }
        );
        if lean.is_some() {
            wasm_bindgen_futures::spawn_local(fetch_blocks(shared.clone(), store.clone()));
        }
        let later = store.clone();
        let d = crate::world::grid_driver(
            &shared,
            g,
            lean,
            BrowserFetch,
            store,
            config,
            Box::new(now_ms),
        );
        run(d, shared, later).await;
        return;
    }
    let later = store.clone();
    let d = StreamDriver::new(BrowserFetch, store, config, Box::new(now_ms));
    run(d, shared, later).await;
}

/// The device's store, written between the tiles.
type Later = Arc<LaterStore<OpfsStore>>;

/// The most bytes that wait to be written (a phone's memory: a few
/// tiles); a write beyond it writes the oldest first.
const WAITING_BYTES: u64 = 32 << 20;
const PHONE_WAITING_BYTES: u64 = 2 << 20;

/// A lean grid ride's next graph blocks (spec 4.7.4 *The browser's lean
/// grid ride*): those the app asks for (`StreamShared::block_requests`,
/// `world::grow_lean`) are fetched one at a time – from the device's
/// store, else over the network, checked against their SHA-256 in the
/// signed block manifest – and handed back (`blocks_arrived`).
async fn fetch_blocks(shared: Arc<Mutex<StreamShared>>, store: Option<Later>) {
    loop {
        let next = {
            let mut s = shared.lock().expect("not poisoned");
            if s.ended || s.progress.stage == Stage::Failed {
                return;
            }
            let zone = s.lean_zone.clone();
            match (zone, s.block_requests.is_empty()) {
                (Some(z), false) => Some((z, s.block_requests.remove(0))),
                _ => None,
            }
        };
        let Some((zone, i)) = next else {
            sleep(250).await;
            continue;
        };
        let Some(entry) = zone.zone.blocks.get(i) else {
            continue;
        };
        let got = ocw_worldstore::stream::grid::fetch_block(
            &BrowserFetch,
            &zone.base_url,
            entry,
            store.as_ref(),
            zone.signed,
        )
        .await
        .map(|(b, _)| b);
        shared
            .lock()
            .expect("not poisoned")
            .blocks_arrived
            .push((i, got));
    }
}

/// Steps the driver until it fails (the page lives as long as the ride).
async fn run<F: RangeFetch, S: ChunkStore>(
    mut d: StreamDriver<F, S>,
    shared: Arc<Mutex<StreamShared>>,
    later: Option<Later>,
) {
    let mut idle = 0u32;
    loop {
        // Another ride began in this page.
        if shared.lock().expect("not poisoned").ended {
            return;
        }
        let busy = d.step(&shared).await;
        if busy {
            idle = 0;
            continue;
        }
        // One by one while the ride asks for no tile.
        if let Some(l) = &later
            && l.flush_one().await
        {
            if let Some(e) = l.take_error() {
                warn!("world: a file was not kept on this device: {e}");
            }
            idle = 0;
            continue;
        }
        if d.failed() {
            break;
        }
        idle += 1;
        // The storage line now and then (other tabs use the quota too).
        if idle.is_multiple_of(200) {
            let (quota, persisted) = storage_estimate(false).await;
            let mut s = shared.lock().expect("not poisoned");
            s.quota = quota;
            s.persisted = persisted;
        }
        sleep(25).await;
    }
}

/// The workshop and the dressing room show no ride HUD (the user,
/// 2026-12-01: "in the dressing room and the workshop, do not show any
/// hud"; 4C *Dressing room*, v7.96): while the scene is open the page's
/// root carries `data-scene="workshop"`, and the page's own ride
/// controls (the preview's line, the devices button and panel) are hidden
/// by its style sheet.
fn mark_the_workshop(
    state: Option<Res<ocw_ui::workshop::WorkshopState>>,
    mut shown: Local<Option<bool>>,
) {
    let open = state.is_some_and(|s| s.scene.is_some());
    if *shown == Some(open) {
        return;
    }
    *shown = Some(open);
    let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    else {
        return;
    };
    let _ = if open {
        root.set_attribute("data-scene", "workshop")
    } else {
        root.remove_attribute("data-scene")
    };
}

/// The page's status element shows the one loading screen until the ride
/// shows (`crate::loading`: the world's lines, the connect notice, the
/// cover's line, the time since the page started and the still-working
/// note; 10G *One loading screen*), and the error if loading failed. A
/// message the page wrote itself (`data-owner="page"`: a GPU failure, a
/// start that failed) is left alone.
fn loading_screen(loading: Option<Res<crate::loading::Loading>>, mut shown: Local<Option<String>>) {
    use ocw_ui::loading_screen::LoadingScreen;
    let Some(loading) = loading else {
        return;
    };
    let class = match &loading.screen {
        LoadingScreen::Hidden => "",
        LoadingScreen::Loading { .. } => "loading",
        LoadingScreen::Error(_) => "error",
    };
    let html = loading.screen.html();
    let key = format!("{class}|{html}");
    if shown.as_deref() == Some(key.as_str()) {
        return;
    }
    let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id("ocw-status"))
    else {
        return;
    };
    if el.get_attribute("data-owner").as_deref() == Some("page") {
        return;
    }
    let _ = el.set_attribute("data-owner", "app");
    if class.is_empty() {
        let _ = el.set_attribute("hidden", "");
    } else {
        let _ = el.remove_attribute("hidden");
        let html = match (&loading.screen, crate::ui::page_query()) {
            (LoadingScreen::Error(_), q) => format!("{html}{}", crate::ui::alone_link(&q)),
            _ => html,
        };
        el.set_inner_html(&html);
        let _ = el.set_attribute("class", class);
    }
    *shown = Some(key);
}
