//! The frame-time recorder in both apps (spec 11.4.2 S5): every drawn
//! frame into `ocw_client::perf::Recorder` with its markers, the console's
//! `perf`, `--perf-log` (the desktop) and `window.ocw.frames()` (the
//! browser, through [`frames_page_json`]), the performance graph and
//! *Save performance report* (11.4.2 Q6 (c)).
//!
//! The markers come from
//!
//! - the streaming budget (`ocw_render::stream_budget::FrameBudget`: tile,
//!   ground detail, far terrain, vegetation, upload – with their time),
//! - the pipeline cache's compile log (`ocw_render::switches::take_compiles`),
//! - estimated update bytes for distinct renderable images and meshes
//!   totalling at least [`UPLOAD_MARK_BYTES`] in a frame (the marker's label
//!   says *meshes*, *textures* or both),
//! - the ride: snapshots arrived and own corrections (`ClientCore`'s
//!   network measure), a jump of the drawn place (teleport, restart), a new
//!   route or world, the world clock jumping (the time machine), the
//!   weather's kind changing, the menu opening.
//!
//! The GPU's time per pass (spec 11.4.2 *GPU pass times*) is taken only in
//! an app that adds [`GpuTimesPlugin`] at its start: a perf run.
//!
//! The app says what it is with [`PerfContext`] (the desktop's kiosk, a
//! headset's rate) and how memory is read and a report saved with
//! [`PerfHost`] (the browser: the wasm memory and a download).

use std::path::PathBuf;

use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::ExtractSchedule;
use bevy::render::diagnostic::gpu_frames;
use clap::{Arg, Command};
use ocw_client::perf::gpu::GpuState;
use ocw_client::perf::{
    FrameSample, LoadSample, MarkerKind, PerfApp, PerfMeta, Recorder, RenderSample, SummaryOptions,
    VrStats,
};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::perf_graph::{GRAPH_BARS, PerfGraph};

/// Image and mesh uploads of a frame above this many bytes are a marker.
pub const UPLOAD_MARK_BYTES: usize = 256 * 1024;
/// Memory is sampled this often (s).
pub const MEMORY_EVERY_S: f64 = 5.0;
/// `--perf-log` writes its files this often (s; on its own thread).
pub const LOG_EVERY_S: f64 = 10.0;
/// The graph's numbers come from this many last frames, renewed twice a
/// second.
const GRAPH_TEXT_FRAMES: usize = 600;
/// A jump of the drawn place this far in a frame is a teleport (m).
const JUMP_M: f64 = 200.0;
/// The world clock moving more than this in a frame jumped (ms).
const CLOCK_JUMP_MS: i64 = 15 * 60 * 1000;

/// What runs: the app (`None`: from the GPU API and the headset), the
/// build, and whether the GPU is a software rasteriser.
#[derive(Resource, Debug, Clone, Default)]
pub struct PerfContext {
    /// The desktop app as a kiosk (`ocw-kiosk.sh`'s args), …
    pub app: Option<PerfApp>,
    pub build: String,
}

/// How the app reads its memory and saves a report.
#[derive(Resource, Clone, Copy)]
pub struct PerfHost {
    /// RAM and VRAM in MB (`None`: not known here).
    pub memory: fn() -> (Option<f64>, Option<f64>),
    /// Saves a report (name, JSON bytes): where it went, or why not.
    pub save: fn(&str, &[u8]) -> Result<String, String>,
}

impl Default for PerfHost {
    fn default() -> Self {
        Self {
            memory: native_memory,
            save: native_save,
        }
    }
}

/// `--perf-log PATH`: `perf.json` and `frames.json` written there every
/// [`LOG_EVERY_S`] and at the exit (PATH a directory, or the `perf.json`
/// file with `frames.json` beside it).
#[derive(Resource, Debug, Clone)]
pub struct PerfLog {
    pub path: PathBuf,
    #[cfg(not(target_arch = "wasm32"))]
    next_s: f64,
}

impl PerfLog {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            #[cfg(not(target_arch = "wasm32"))]
            next_s: LOG_EVERY_S,
        }
    }

    /// The two files' paths.
    pub fn files(&self) -> (PathBuf, PathBuf) {
        perf_files(&self.path)
    }
}

/// `perf.json` and `frames.json` for a `perf save` / `--perf-log` path.
pub fn perf_files(path: &std::path::Path) -> (PathBuf, PathBuf) {
    if path.extension().is_some_and(|e| e == "json") {
        let dir = path.parent().map(PathBuf::from).unwrap_or_default();
        (path.to_path_buf(), dir.join("frames.json"))
    } else {
        (path.join("perf.json"), path.join("frames.json"))
    }
}

/// The recorder and what it watches between frames.
#[derive(Resource)]
pub struct Perf {
    pub rec: Recorder,
    last: Option<Instant>,
    compiles: Vec<ocw_render::switches::CompileMarker>,
    snapshots: Option<u64>,
    corrections: Option<u64>,
    place: Option<[f64; 2]>,
    clock_ms: Option<i64>,
    weather: Option<(u8, u8)>,
    route: Option<String>,
    menu_open: bool,
    next_memory_s: f64,
    next_text_s: f64,
    /// The image and mesh events read so far (uploads).
    images: bevy::ecs::message::MessageCursor<AssetEvent<Image>>,
    meshes: bevy::ecs::message::MessageCursor<AssetEvent<Mesh>>,
}

impl Default for Perf {
    fn default() -> Self {
        Self {
            rec: Recorder::default(),
            last: None,
            compiles: Vec::with_capacity(64),
            snapshots: None,
            corrections: None,
            place: None,
            clock_ms: None,
            weather: None,
            route: None,
            menu_open: false,
            next_memory_s: 0.0,
            next_text_s: 0.0,
            images: Default::default(),
            meshes: Default::default(),
        }
    }
}

pub struct PerfPlugin;

/// `perf counters on|off|auto`: the render counters' entity sums (they cost
/// a pass a frame) taken always (`Some(true)`), never, or (`None`, the
/// default) while `--perf-log` writes or the graph shows.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CountersAsked(pub Option<bool>);

/// Whether the render counters' entity sums are taken this frame.
pub fn counters_wanted(asked: Option<bool>, logging: bool, graph: bool) -> bool {
    asked.unwrap_or(logging || graph)
}

fn counters_on(
    asked: Res<CountersAsked>,
    log: Option<Res<PerfLog>>,
    graph: Option<Res<PerfGraph>>,
    mut on: ResMut<ocw_render::render_counts::RenderCountsOn>,
) {
    let want = counters_wanted(asked.0, log.is_some(), graph.is_some_and(|g| g.show));
    if on.0 != want {
        on.0 = want;
    }
}

/// The frame's render counters as the recorder keeps them.
pub fn render_sample(c: &ocw_render::render_counts::RenderCounts) -> RenderSample {
    let u = |v: u64| v.min(u64::from(u32::MAX)) as u32;
    RenderSample {
        counted: c.counted,
        tris_main: u(c.tris_main),
        tris_shadow: u(c.tris_shadow),
        meshes_main: c.meshes_main,
        meshes_shadow: c.meshes_shadow,
        calls_main: c.calls_main,
        calls_shadow: c.calls_shadow,
        calls_other: c.calls_other,
        draws_main: c.draws_main,
        draws_shadow: c.draws_shadow,
        draws_other: c.draws_other,
        plants_near: c.plants_near,
        plants_far: c.plants_far,
        plants_close: c.plants_close,
        gpu_mb: (c.gpu_bytes as f64 / (1024.0 * 1024.0)) as f32,
    }
}

/// Takes the GPU's time per pass with timestamp queries (spec 11.4.2 *GPU
/// pass times*). They cost a little in every frame, so an app adds it only
/// when a perf run asks (`--perf-log`, the page's `gputimes=1`), after the
/// render plugins and [`crate::profile::ProfilePlugin`], which uses the same
/// queries.
pub struct GpuTimesPlugin;

impl Plugin for GpuTimesPlugin {
    fn build(&self, app: &mut App) {
        use bevy::render::diagnostic::RenderDiagnosticsPlugin;
        app.init_resource::<Perf>();
        app.world_mut().resource_mut::<Perf>().rec.gpu.state =
            GpuState::NotAvailable("nothing is drawn by a GPU here".into());
        if app.get_sub_app(bevy::render::RenderApp).is_none() {
            return;
        }
        if !app.is_plugin_added::<RenderDiagnosticsPlugin>() {
            app.add_plugins(RenderDiagnosticsPlugin);
        }
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            // The number of the frame being handed to the renderer: its
            // times come back with it.
            render.add_systems(
                ExtractSchedule,
                |perf: bevy::render::Extract<Option<Res<Perf>>>| {
                    if let Some(p) = perf.as_ref() {
                        gpu_frames::set_app_frame(p.rec.current_frame().saturating_sub(1));
                    }
                },
            );
        }
        app.add_systems(
            Last,
            take_gpu_times
                .in_set(PerfSet)
                .after(record_frame)
                .before(write_log),
        );
    }

    fn finish(&self, app: &mut App) {
        let Some(device) = app
            .world()
            .get_resource::<bevy::render::renderer::RenderDevice>()
        else {
            return;
        };
        let state = gpu_state(device.features());
        app.world_mut().resource_mut::<Perf>().rec.gpu.state = state;
    }
}

/// Whether a device with these features can time its passes.
pub fn gpu_state(features: bevy::render::settings::WgpuFeatures) -> GpuState {
    if features.contains(bevy::render::settings::WgpuFeatures::TIMESTAMP_QUERY) {
        GpuState::On
    } else {
        GpuState::NotAvailable("this GPU, driver or browser has no timestamp queries".into())
    }
}

fn take_gpu_times(mut perf: ResMut<Perf>) {
    for f in gpu_frames::take() {
        perf.rec
            .gpu_times(f.app_frame, &f.passes, &f.untimed, f.total_ms);
    }
}

/// The frame's load as the recorder keeps it.
pub fn load_sample(l: &ocw_render::frame_load::FrameLoad) -> LoadSample {
    let mb = |b: u64| (b as f64 / (1024.0 * 1024.0)) as f32;
    LoadSample([
        l.main_ms,
        l.prepare_ms,
        l.passes_ms,
        l.alloc_ms,
        l.meshes as f32,
        mb(l.mesh_bytes),
        mb(l.image_bytes),
        mb(l.slab_bytes),
        mb(l.slab_copied_bytes),
        l.entities as f32,
        l.materials as f32,
    ])
}

/// The recorder's systems (Last): what reads its record runs after.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct PerfSet;

impl Plugin for PerfPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Perf>()
            .init_resource::<PerfContext>()
            .init_resource::<PerfHost>()
            .init_resource::<PerfGraph>()
            .init_resource::<CountersAsked>()
            .add_systems(
                Last,
                (record_frame, graph, write_log, exit_log)
                    .chain()
                    .in_set(PerfSet),
            );
        // The render counters (spec 11.4.2 *Render counters*), read by the
        // recorder after they are taken.
        if !app.is_plugin_added::<ocw_render::render_counts::RenderCountsPlugin>() {
            app.add_plugins(ocw_render::render_counts::RenderCountsPlugin);
        }
        if !app.is_plugin_added::<ocw_render::frame_load::FrameLoadPlugin>() {
            app.add_plugins(ocw_render::frame_load::FrameLoadPlugin);
        }
        app.configure_sets(
            Last,
            PerfSet
                .after(ocw_render::render_counts::RenderCountsSet)
                .after(ocw_render::frame_load::FrameLoadSet),
        )
        .add_systems(
            Last,
            counters_on.before(ocw_render::render_counts::RenderCountsSet),
        );
        register_commands(app);
    }
}

/// The app now: the context's, else from the GPU API and the headset.
pub fn perf_app(world: &World) -> PerfApp {
    if let Some(a) = world.get_resource::<PerfContext>().and_then(|c| c.app) {
        return a;
    }
    if let Some(hz) = world
        .get_resource::<crate::view_distance::ViewDistanceContext>()
        .and_then(|c| c.headset_hz)
    {
        return PerfApp::Vr(hz.round().clamp(1.0, 1000.0) as u16);
    }
    let ctx = world.get_resource::<crate::quality::QualityContext>();
    match ctx.map(|c| (c.api, c.device.mobile)) {
        Some((_, true)) => PerfApp::Phone,
        Some((ocw_client::quality::GpuApi::WebGpu, _)) => PerfApp::WebGpu,
        Some((ocw_client::quality::GpuApi::WebGl2, _)) => PerfApp::WebGl2,
        _ => PerfApp::Desktop,
    }
}

/// The adapter's name and whether it is a software rasteriser.
fn adapter(world: &World) -> (String, Option<bool>) {
    match world.get_resource::<bevy::render::renderer::RenderAdapterInfo>() {
        Some(a) => (
            a.name.clone(),
            Some(ocw_client::perf::is_software_adapter(
                &a.name,
                format!("{:?}", a.device_type) == "Cpu",
            )),
        ),
        None => (String::new(), None),
    }
}

/// The head of `perf.json` and the summary's options.
pub fn meta_and_options(world: &World) -> (PerfMeta, SummaryOptions) {
    let app = perf_app(world);
    let (adapter, software) = adapter(world);
    let opts = SummaryOptions::for_app(app, software.unwrap_or(false));
    let preset = world
        .get_resource::<crate::quality::QualityChoice>()
        .map(|q| format!("{:?}", q.level).to_lowercase())
        .unwrap_or_default();
    let window = world
        .try_query::<&Window>()
        .and_then(|mut q| {
            q.iter(world)
                .next()
                .map(|w| format!("{}x{}", w.width() as u32, w.height() as u32))
        })
        .unwrap_or_default();
    let meta = PerfMeta {
        app: app.name(),
        target_fps: opts.target_fps,
        gpu: match software {
            Some(true) => "software".into(),
            Some(false) => "real".into(),
            None => "unknown".into(),
        },
        adapter,
        preset,
        window,
        build: world
            .get_resource::<PerfContext>()
            .map(|c| c.build.clone())
            .unwrap_or_default(),
    };
    (meta, opts)
}

/// `perf.json` of the recording now.
pub fn perf_json(world: &World) -> serde_json::Value {
    let (meta, opts) = meta_and_options(world);
    let perf = world.resource::<Perf>();
    ocw_client::perf::perf_json(&meta, &opts, &perf.rec.summary(&opts))
}

/// `window.ocw.frames()`: the summary and the last `n` frames (ms) with
/// their markers – what a browser test reads.
pub fn frames_page_json(world: &World, n: usize) -> serde_json::Value {
    let mut v = perf_json(world);
    let perf = world.resource::<Perf>();
    let frames: Vec<f64> = perf
        .rec
        .frames()
        .rev()
        .take(n)
        .map(|f| (f64::from(f.s.dt_ms) * 100.0).round() / 100.0)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let first = perf.rec.frames().len().saturating_sub(n);
    let from = perf.rec.frames().nth(first).map_or(0, |f| f.index);
    let markers: Vec<serde_json::Value> = perf
        .rec
        .markers()
        .filter(|m| m.frame >= from && m.kind.is_cause())
        .map(|m| {
            serde_json::json!([
                m.frame - from,
                m.kind.name(),
                m.ms,
                m.label.as_deref().unwrap_or("")
            ])
        })
        .collect();
    v["frames_ms"] = serde_json::json!(frames);
    v["markers"] = serde_json::json!(markers);
    v["recorded_s"] = serde_json::json!(perf.rec.seconds());
    v
}

/// One drawn frame into the recorder (Last: after the frame's streaming
/// work, before the next frame's).
fn record_frame(world: &mut World) {
    let now = Instant::now();
    let game_ms = world
        .get_resource::<Time<Virtual>>()
        .map_or(0.0, |t| t.delta_secs() * 1000.0);
    let dt_ms = {
        let mut perf = world.resource_mut::<Perf>();
        let Some(last) = perf.last.replace(now) else {
            return;
        };
        if !perf.rec.is_on() {
            return;
        }
        now.duration_since(last).as_secs_f32() * 1000.0
    };
    // What the frame drew.
    let quality = world
        .get_resource::<crate::quality::QualityChoice>()
        .map_or(0, |q| q.level as u8);
    let view_km = world
        .get_resource::<crate::view_distance::ViewDistanceState>()
        .and_then(|v| v.distance)
        .map_or(0.0, |m| m / 1000.0);
    let (riders, place, clock_ms, weather, route) =
        match world.get_resource::<ocw_render::RideView>() {
            Some(v) => (
                v.riders.len().min(u16::MAX as usize) as u16,
                ocw_render::flight_world::travel_focus(v).map(|f| f.centre),
                v.sky.as_ref().map(|s| s.sky.instant),
                v.weather
                    .as_ref()
                    .map(|w| (w.state.precip as u8, w.state.cloud_type as u8)),
                // A new route's id (allocated only when it changed).
                (world.resource::<Perf>().route.as_deref() != Some(v.route.id()))
                    .then(|| v.route.id().to_string()),
            ),
            None => (0, None, None, None, None),
        };
    let menu_open = world
        .get_resource::<crate::menu::MenuState>()
        .is_some_and(|m| m.menu.is_open());
    let net = crate::client(world).map(|c| {
        let m = c.net_meter();
        (m.snapshots, m.corrections, m.last_correction_m)
    });
    let stream = world
        .get_resource::<ocw_render::stream_budget::FrameBudget>()
        .map(|b| {
            let cur = b.current();
            let markers: Vec<ocw_render::stream_budget::StreamMarker> = b
                .markers()
                .rev()
                .take_while(|m| m.frame == cur.frame)
                .copied()
                .collect();
            (cur, markers)
        });
    let mut compiles = std::mem::take(&mut world.resource_mut::<Perf>().compiles);
    ocw_render::switches::take_compiles(&mut compiles);
    let uploads = upload_bytes(world);
    let vr = vr_stats(world);
    let render = world
        .get_resource::<ocw_render::render_counts::RenderCounts>()
        .map(render_sample)
        .unwrap_or_default();
    let load = world
        .get_resource::<ocw_render::frame_load::FrameLoad>()
        .map(load_sample)
        .unwrap_or_default();
    let mut perf = world.resource_mut::<Perf>();
    let p = &mut *perf;
    let rec = &mut p.rec;
    // Markers of the frame.
    let mut sample = FrameSample {
        dt_ms,
        game_ms,
        quality,
        view_km,
        riders,
        render,
        load,
        ..FrameSample::default()
    };
    if let Some((cur, markers)) = stream {
        sample.stream_ms = cur.spent_ms;
        sample.stream_jobs = cur.jobs.min(u32::from(u16::MAX)) as u16;
        sample.stream_urgent = cur.urgent > 0;
        for m in markers.iter().rev() {
            rec.mark_full(MarkerKind::from_stream(m.kind), m.ms, 0.0, m.urgent, None);
        }
    }
    for c in compiles.drain(..) {
        let label = if c.error {
            format!("{} (error)", c.name)
        } else {
            c.name
        };
        rec.mark(MarkerKind::Compile, c.ms, 0.0, Some(&label));
    }
    p.compiles = compiles;
    for (what, ms) in ocw_render::frame_load::take_work() {
        if ms >= WORK_MARK_MS {
            rec.mark(MarkerKind::Work, ms, 0.0, Some(what));
        }
    }
    if uploads.total() >= UPLOAD_MARK_BYTES {
        rec.mark(
            MarkerKind::Upload,
            0.0,
            uploads.total() as f32,
            Some(uploads.label()),
        );
    }
    if let Some((snaps, corr, last_m)) = net {
        if let Some(prev) = p.snapshots
            && snaps > prev
        {
            rec.mark(MarkerKind::Snapshot, 0.0, (snaps - prev) as f32, None);
        }
        if let Some(prev) = p.corrections
            && corr > prev
        {
            rec.mark(MarkerKind::Correction, 0.0, last_m as f32, None);
        }
        p.snapshots = Some(snaps);
        p.corrections = Some(corr);
    }
    if let (Some(a), Some(b)) = (p.place, place)
        && (a[0] - b[0]).hypot(a[1] - b[1]) > JUMP_M
    {
        rec.mark(
            MarkerKind::Teleport,
            0.0,
            (a[0] - b[0]).hypot(a[1] - b[1]) as f32,
            None,
        );
    }
    p.place = place.or(p.place);
    if let (Some(a), Some(b)) = (p.clock_ms, clock_ms)
        && (a - b).abs() > CLOCK_JUMP_MS
    {
        rec.mark(MarkerKind::TimeChange, 0.0, ((b - a) / 60_000) as f32, None);
    }
    p.clock_ms = clock_ms.or(p.clock_ms);
    if p.weather.is_some() && weather.is_some() && p.weather != weather {
        rec.mark(MarkerKind::Weather, 0.0, 0.0, None);
    }
    p.weather = weather.or(p.weather);
    if p.route.is_some() && route.is_some() {
        rec.mark(MarkerKind::WorldSwitch, 0.0, 0.0, route.as_deref());
    }
    if route.is_some() {
        p.route = route;
    }
    if menu_open && !p.menu_open {
        rec.mark(MarkerKind::Menu, 0.0, 0.0, None);
    }
    p.menu_open = menu_open;
    // The headset's counts as they stand; its slowest frame since the
    // warm-up (the stats keep only the last seconds).
    if let Some(mut v) = vr {
        v.max_ms = if rec.seconds() > ocw_client::perf::WARMUP_S {
            v.max_ms.max(rec.vr.map_or(0.0, |o| o.max_ms))
        } else {
            0.0
        };
        rec.vr = Some(v);
    }
    rec.frame(sample);
    if rec.seconds() >= p.next_memory_s {
        p.next_memory_s = rec.seconds() + MEMORY_EVERY_S;
        let read = world.resource::<PerfHost>().memory;
        let (ram, vram) = read();
        world.resource_mut::<Perf>().rec.memory(ram, vram);
    }
}

/// Estimate changed image data and mesh vertex attributes once per asset.
/// This does not measure GPU traffic or transfer duration.
fn upload_bytes(world: &mut World) -> Uploads {
    world.resource_scope::<Perf, _>(|world, mut perf| {
        let perf = &mut *perf;
        let images = updated_assets(world, &mut perf.images);
        let meshes = updated_assets(world, &mut perf.meshes);
        let mut up = Uploads::default();
        if let Some(assets) = world.get_resource::<Assets<Image>>() {
            for id in images {
                up.textures += assets
                    .get(id)
                    .filter(|i| {
                        i.asset_usage
                            .contains(bevy::asset::RenderAssetUsages::RENDER_WORLD)
                    })
                    .and_then(|i| i.data.as_ref().map(Vec::len))
                    .unwrap_or(0);
            }
        }
        // A mesh kept only for the render world has no data here after its
        // extraction (`try_attributes` fails): nothing to count, no panic.
        if let Some(assets) = world.get_resource::<Assets<Mesh>>() {
            for id in meshes {
                up.meshes += assets
                    .get(id)
                    .filter(|m| {
                        m.asset_usage
                            .contains(bevy::asset::RenderAssetUsages::RENDER_WORLD)
                    })
                    .and_then(|m| m.try_attributes().ok())
                    .map_or(0, |attrs| attrs.map(|(_, v)| v.get_bytes().len()).sum());
            }
        }
        up
    })
}

/// A frame's estimated uploads (bytes).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Uploads {
    meshes: usize,
    textures: usize,
}

impl Uploads {
    fn total(self) -> usize {
        self.meshes + self.textures
    }

    /// What most of the bytes are; both when neither is under a quarter.
    fn label(self) -> &'static str {
        let quarter = self.total() / 4;
        if self.textures < quarter {
            "meshes"
        } else if self.meshes < quarter {
            "textures"
        } else {
            "meshes and textures"
        }
    }
}

/// Match Bevy's extract_render_asset. Several edits (e.g. one for each
/// new glyph in an atlas) result in one extraction of the final asset.
fn updated_assets<A: Asset>(
    world: &World,
    cursor: &mut bevy::ecs::message::MessageCursor<AssetEvent<A>>,
) -> bevy::platform::collections::HashSet<AssetId<A>> {
    let mut ids = bevy::platform::collections::HashSet::default();
    if let Some(events) = world.get_resource::<Messages<AssetEvent<A>>>() {
        for event in cursor.read(events) {
            match event {
                AssetEvent::Added { id } | AssetEvent::Modified { id } => {
                    ids.insert(*id);
                }
                AssetEvent::Unused { id } => {
                    ids.remove(id);
                }
                _ => {}
            }
        }
    }
    ids
}

/// The headset's frame counts (a real headset only).
fn vr_stats(world: &World) -> Option<VrStats> {
    let st = world.get_resource::<ocw_render::vr::VrState>()?;
    let s = st.stats.summary();
    (s.frames > 0).then(|| VrStats {
        frames: s.frames,
        missed: s.missed,
        period_ms: f64::from(s.period_ms),
        max_ms: f64::from(s.max_ms),
    })
}

/// The performance graph's bars and text while it shows.
fn graph(world: &mut World) {
    if !world.get_resource::<PerfGraph>().is_some_and(|g| g.show) {
        return;
    }
    let (_, opts) = meta_and_options(world);
    let perf = world.resource::<Perf>();
    let n = perf.rec.frames().len();
    let bars: Vec<f32> = perf
        .rec
        .frames()
        .skip(n.saturating_sub(GRAPH_BARS))
        .map(|f| f.s.dt_ms)
        .collect();
    let now = perf.rec.seconds();
    let text = (now >= perf.next_text_s).then(|| {
        let frames: Vec<ocw_client::perf::Frame> = perf
            .rec
            .frames()
            .skip(n.saturating_sub(GRAPH_TEXT_FRAMES))
            .copied()
            .collect();
        let short = SummaryOptions {
            warmup_s: 0.0,
            ..opts
        };
        let s =
            ocw_client::perf::summarize(frames, perf.rec.markers(), [], None, Some(&[]), &short);
        ocw_client::perf::graph_text(&s)
    });
    if text.is_some() {
        world.resource_mut::<Perf>().next_text_s = now + 0.5;
    }
    let period = opts.period_ms() as f32;
    let mut g = world.resource_mut::<PerfGraph>();
    g.bars = bars;
    g.target_ms = period;
    g.hitch_ms = if opts.relative {
        f32::MAX
    } else {
        2.0 * period
    };
    if let Some(t) = text {
        g.text = t;
    }
}

/// Only one writer may own the two .part files. A periodic save never
/// waits on a slow disk. An explicit save and shutdown finish in order.
#[derive(Resource)]
struct PendingLog(std::thread::JoinHandle<()>);

fn finish_log(world: &mut World) {
    if let Some(writer) = world.remove_resource::<PendingLog>()
        && writer.0.join().is_err()
    {
        warn!("perf log: writer stopped unexpectedly");
    }
}

fn exiting(world: &World) -> bool {
    world
        .get_resource::<Messages<AppExit>>()
        .is_some_and(|m| !m.is_empty())
}

/// `--perf-log`: the files every [`LOG_EVERY_S`]. Only copy the bounded
/// ring on the frame. Summarising and building JSON for several thousand
/// frames caused periodic hitches even with file I/O on another thread.
#[cfg(not(target_arch = "wasm32"))]
fn write_log(world: &mut World) {
    let Some(log) = world.get_resource::<PerfLog>() else {
        return;
    };
    let now = world.resource::<Perf>().rec.seconds();
    if now < log.next_s
        || exiting(world)
        || world
            .get_resource::<PendingLog>()
            .is_some_and(|w| !w.0.is_finished())
    {
        return;
    }
    let files = log.files();
    finish_log(world);
    world.resource_mut::<PerfLog>().next_s = now + LOG_EVERY_S;
    let (meta, opts) = meta_and_options(world);
    let rec = world.resource::<Perf>().rec.clone();
    let writer = std::thread::Builder::new()
        .name("ocw-perf-log".into())
        .spawn(move || {
            let perf = ocw_client::perf::perf_json(&meta, &opts, &rec.summary(&opts));
            let frames = ocw_client::perf::frames_json(&rec);
            save_files(files, perf, frames);
        });
    match writer {
        Ok(handle) => world.insert_resource(PendingLog(handle)),
        Err(e) => {
            warn!("perf log: cannot start writer: {e}");
            return;
        }
    }
    world
        .resource_mut::<Perf>()
        .rec
        .mark(MarkerKind::Save, 0.0, 0.0, None);
}

#[cfg(target_arch = "wasm32")]
fn write_log(_: &mut World) {}

/// `--perf-log`: the last files at the app's exit (at once).
fn exit_log(world: &mut World) {
    if !exiting(world) {
        return;
    }
    finish_log(world);
    let Some(log) = world.get_resource::<PerfLog>() else {
        return;
    };
    let files = log.files();
    let perf = perf_json(world);
    let frames = ocw_client::perf::frames_json(&world.resource::<Perf>().rec);
    save_files(files, perf, frames);
}

#[cfg(not(target_arch = "wasm32"))]
fn save_files(files: (PathBuf, PathBuf), perf: serde_json::Value, frames: serde_json::Value) {
    let res = (|| -> std::io::Result<()> {
        if let Some(d) = files.0.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(d)?;
        }
        // Written beside and renamed: a reader never sees half a file.
        for (path, v) in [(&files.1, &frames), (&files.0, &perf)] {
            let tmp = path.with_extension("json.part");
            std::fs::write(&tmp, serde_json::to_vec(v).unwrap_or_default())?;
            std::fs::rename(&tmp, path)?;
        }
        Ok(())
    })();
    if let Err(e) = res {
        warn!("perf log {}: {e}", files.0.display());
    }
}

#[cfg(target_arch = "wasm32")]
fn save_files(_: (PathBuf, PathBuf), _: serde_json::Value, _: serde_json::Value) {}

/// RSS and VRAM as last read by the memory thread (native): a read of
/// amdgpu's sysfs can wake a sleeping GPU and take long, so it is never
/// made on the frame's thread.
fn native_memory() -> (Option<f64>, Option<f64>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::sync::{Mutex, OnceLock};
        static LAST: Mutex<(Option<f64>, Option<f64>)> = Mutex::new((None, None));
        static THREAD: OnceLock<()> = OnceLock::new();
        // OCW_PERF_NO_MEMORY=1: no memory samples (to rule the reads out).
        if std::env::var_os("OCW_PERF_NO_MEMORY").is_some_and(|v| v == "1") {
            return (None, None);
        }
        THREAD.get_or_init(|| {
            let spawned = std::thread::Builder::new()
                .name("ocw-perf-memory".into())
                .spawn(|| {
                    loop {
                        let m = read_memory();
                        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = m;
                        std::thread::sleep(std::time::Duration::from_secs_f64(MEMORY_EVERY_S));
                    }
                });
            if let Err(e) = spawned {
                warn!("perf: no memory thread: {e}");
            }
        });
        *LAST.lock().unwrap_or_else(|e| e.into_inner())
    }
    #[cfg(target_arch = "wasm32")]
    {
        (None, None)
    }
}

/// RSS and the GPU's VRAM in use (Linux; elsewhere not known). Slow: on
/// the memory thread only.
#[cfg(not(target_arch = "wasm32"))]
fn read_memory() -> (Option<f64>, Option<f64>) {
    #[cfg(target_os = "linux")]
    {
        let ram = std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<f64>().ok())
            .map(|pages| pages * 4096.0 / (1024.0 * 1024.0));
        // This process's VRAM from its DRM clients (fdinfo); where the
        // driver gives none, amdgpu's VRAM in use (system-wide: other apps
        // count too – on leela the readings moved by 500 MB between two
        // world switches, 2026-12-22).
        let vram = process_vram_mb().or_else(system_vram_mb);
        (ram, vram)
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None)
    }
}

/// RSS, this process's VRAM and the GPU's VRAM in use (all apps), MB.
fn memory_now() -> (Option<f64>, Option<f64>, Option<f64>) {
    #[cfg(target_os = "linux")]
    {
        let (ram, _) = read_memory();
        (ram, process_vram_mb(), system_vram_mb())
    }
    #[cfg(not(target_os = "linux"))]
    {
        (None, None, None)
    }
}

/// The VRAM this process's DRM clients hold (MB; Linux fdinfo:
/// `drm-resident-vram`, else `drm-memory-vram`, once per client id);
/// `None` without a DRM client that reports it (lavapipe, old kernels).
#[cfg(target_os = "linux")]
fn process_vram_mb() -> Option<f64> {
    let dir = std::fs::read_dir("/proc/self/fdinfo").ok()?;
    let infos = dir
        .flatten()
        .filter_map(|e| std::fs::read_to_string(e.path()).ok());
    drm_vram_bytes(infos).map(|b| b as f64 / (1024.0 * 1024.0))
}

/// The VRAM of the DRM clients in these fdinfo texts (bytes), each client
/// id counted once; `None` if none reports VRAM.
pub fn drm_vram_bytes(infos: impl IntoIterator<Item = String>) -> Option<u64> {
    let mut seen = std::collections::HashSet::new();
    let mut total = None;
    for info in infos {
        let field = |key: &str| {
            info.lines()
                .find_map(|l| l.strip_prefix(key).map(str::trim))
                .map(str::to_owned)
        };
        let Some(client) = field("drm-client-id:") else {
            continue;
        };
        let driver = field("drm-driver:").unwrap_or_default();
        if !seen.insert((driver, client)) {
            continue;
        }
        let Some(v) = field("drm-resident-vram:").or_else(|| field("drm-memory-vram:")) else {
            continue;
        };
        let mut parts = v.split_whitespace();
        let Some(n) = parts.next().and_then(|n| n.parse::<u64>().ok()) else {
            continue;
        };
        let unit = match parts.next() {
            Some("KiB") => 1024,
            Some("MiB") => 1024 * 1024,
            Some("GiB") => 1024 * 1024 * 1024,
            _ => 1,
        };
        *total.get_or_insert(0) += n * unit;
    }
    total
}

/// amdgpu's VRAM in use (MB; system-wide).
#[cfg(target_os = "linux")]
fn system_vram_mb() -> Option<f64> {
    std::fs::read_dir("/sys/class/drm").ok().and_then(|d| {
        d.flatten()
            .filter_map(|e| {
                std::fs::read_to_string(e.path().join("device/mem_info_vram_used"))
                    .ok()?
                    .trim()
                    .parse::<f64>()
                    .ok()
            })
            .map(|b| b / (1024.0 * 1024.0))
            .reduce(f64::max)
    })
}

/// A report into `<data dir>/ocw/perf/` (the desktop).
fn native_save(name: &str, bytes: &[u8]) -> Result<String, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let dir = dirs::data_dir()
            .ok_or("no data folder")?
            .join("ocw")
            .join("perf");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(name);
        std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
        Ok(path.display().to_string())
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (name, bytes);
        Err("no files in the browser".into())
    }
}

/// Main-thread work longer than this is a *work* marker (ms).
pub const WORK_MARK_MS: f32 = 4.0;

/// A system's own long work into the frame being drawn (a *work* marker
/// with what it was; a hitch it causes is then explained): the shared
/// systems time their heavy steps with it.
pub fn mark_work(world: &mut World, what: &str, ms: f32) {
    if ms < WORK_MARK_MS {
        return;
    }
    if let Some(mut p) = world.get_resource_mut::<Perf>() {
        p.rec.mark(MarkerKind::Work, ms, 0.0, Some(what));
    }
}

/// The report of *Save performance report*: `perf.json` with the frames
/// (one file for a bug report).
pub fn report_json(world: &World) -> serde_json::Value {
    let mut v = perf_json(world);
    v["frames"] = ocw_client::perf::frames_json(&world.resource::<Perf>().rec);
    v
}

/// The report's file name: `ocw-perf-20261203-011700.json` (UTC).
pub fn report_name(unix_s: i64) -> String {
    format!("ocw-perf-{}.json", ocw_client::perf::utc_stamp(unix_s))
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("perf")
            .about("The frame-time recorder (spec 11.4.2 S5): summary (default), start, stop, save PATH (perf.json and frames.json; a folder or a .json file), report (Save performance report), graph [on|off] (the performance graph, setting display.perf_graph), memory (RSS, VRAM, entities, assets and the worlds still alive), counters [on|off|auto|kinds] (the render counters' triangles, meshes and plants: auto while --perf-log writes or the graph shows; kinds: the last frame's triangles / meshes by mesh kind), gpu (the GPU's time per pass, taken in a run with --perf-log)")
            .arg(Arg::new("action").value_parser(["summary", "start", "stop", "save", "report", "graph", "memory", "counters", "gpu"]))
            .arg(Arg::new("arg")),
        |world, m| {
            let action = m.get_one::<String>("action").map_or("summary", String::as_str);
            let arg = m.get_one::<String>("arg").map(String::as_str);
            match action {
                "summary" => {
                    let (meta, opts) = meta_and_options(world);
                    let s = world.resource::<Perf>().rec.summary(&opts);
                    Ok(ocw_client::perf::summary_text(&meta, &opts, &s))
                }
                "start" => {
                    let mut p = world.resource_mut::<Perf>();
                    p.rec.start();
                    p.last = None;
                    Ok("perf: recording from now".into())
                }
                "stop" => {
                    world.resource_mut::<Perf>().rec.stop();
                    Ok("perf: stopped (perf summary, perf save PATH)".into())
                }
                "save" => {
                    let path = arg.ok_or("perf save PATH")?;
                    if cfg!(target_arch = "wasm32") {
                        return Err("perf save: no files in the browser (perf report downloads one)".into());
                    }
                    finish_log(world);
                    let files = perf_files(std::path::Path::new(path));
                    let perf = perf_json(world);
                    let frames = ocw_client::perf::frames_json(&world.resource::<Perf>().rec);
                    save_files(files.clone(), perf, frames);
                    Ok(format!("perf: {} and {}", files.0.display(), files.1.display()))
                }
                "report" => {
                    let bytes = serde_json::to_vec_pretty(&report_json(world)).unwrap_or_default();
                    let unix = web_time::SystemTime::now()
                        .duration_since(web_time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs() as i64);
                    let save = world.resource::<PerfHost>().save;
                    let at = save(&report_name(unix), &bytes)?;
                    Ok(format!("Performance report saved: {at}"))
                }
                "graph" => {
                    let mut g = world.resource_mut::<PerfGraph>();
                    g.show = match arg {
                        Some("on") => true,
                        Some("off") => false,
                        Some(o) => return Err(format!("perf graph on|off, not {o}")),
                        None => !g.show,
                    };
                    Ok(format!("performance graph {}", if g.show { "on" } else { "off" }))
                }
                "memory" => {
                    // Read now (a console line, not the frame's thread):
                    // RSS, this process's VRAM and the GPU's (all apps).
                    let (ram, process, gpu) = memory_now();
                    let mb = |v: Option<f64>| v.map_or("?".to_string(), |v| format!("{v:.0} MB"));
                    let c = ocw_render::memory::census(world);
                    let slabs = ocw_render::memory::slab_lines(&ocw_render::memory::slab_uses());
                    Ok(format!(
                        "memory: RSS {}, VRAM {} (this process), GPU VRAM {} (all apps); {}{}\n{slabs}",
                        mb(ram),
                        mb(process),
                        mb(gpu),
                        ocw_render::memory::census_line(&c),
                        crate::quality::graphics_memory_line(world)
                    ))
                }
                "gpu" => {
                    let (_, opts) = meta_and_options(world);
                    let s = world.resource::<Perf>().rec.summary(&opts);
                    let g = s.gpu_times.unwrap_or_default();
                    let passes = g
                        .passes
                        .iter()
                        .map(|(n, p)| format!("\n  {n}: {:.3} ms (max {:.2})", p.mean, p.max));
                    Ok(format!("{}{}", g.line(), passes.collect::<String>()))
                }
                "counters" if arg == Some("kinds") => Ok(format!(
                    "render counters by kind (triangles/meshes): {}",
                    ocw_render::render_counts::kinds_line(&ocw_render::render_counts::by_kind(world))
                )),
                "counters" => {
                    let asked = match arg {
                        Some("on") => Some(true),
                        Some("off") => Some(false),
                        Some("auto") | None => None,
                        Some(o) => return Err(format!("perf counters on|off|auto|kinds, not {o}")),
                    };
                    world.resource_mut::<CountersAsked>().0 = asked;
                    let c = world
                        .get_resource::<ocw_render::render_counts::RenderCounts>()
                        .copied()
                        .unwrap_or_default();
                    let mode = match asked {
                        Some(true) => "on",
                        Some(false) => "off",
                        None => "auto",
                    };
                    Ok(format!(
                        "render counters {mode}; last frame: {} triangles ({} shadow), {} / {} draws (main / shadow; {} / {} calls), plants {} near {} far {} close, GPU {:.0} MB",
                        c.tris_main,
                        c.tris_shadow,
                        c.draws_main,
                        c.draws_shadow,
                        c.calls_main,
                        c.calls_shadow,
                        c.plants_near,
                        c.plants_far,
                        c.plants_close,
                        c.gpu_bytes as f64 / (1024.0 * 1024.0)
                    ))
                }
                _ => unreachable!("clap checks the actions"),
            }
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_render::console::ConsoleCorePlugin;

    /// The compile queue is the process's: one test at a time.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn run_line(app: &mut App, line: &str) -> Vec<String> {
        crate::menu_walk::run(app, line, Permission::User)
    }

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(ConsoleCorePlugin)
            .add_plugins(PerfPlugin);
        app
    }

    #[test]
    fn frames_are_recorded_with_their_markers() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        app.insert_resource(ocw_render::stream_budget::FrameBudget::new(4.0));
        for i in 0..30 {
            if i == 10 {
                let mut b = app
                    .world_mut()
                    .resource_mut::<ocw_render::stream_budget::FrameBudget>();
                b.begin_frame();
                b.spent(ocw_render::stream_budget::StreamKind::Tile, 5.0, false);
                ocw_render::switches::push_compile(ocw_render::switches::CompileMarker {
                    name: "road".into(),
                    ms: 12.0,
                    error: false,
                });
            }
            app.update();
            if i == 10 {
                app.world_mut()
                    .resource_mut::<ocw_render::stream_budget::FrameBudget>()
                    .begin_frame();
            }
        }
        let p = app.world().resource::<Perf>();
        // The first update starts the clock.
        assert_eq!(p.rec.frames().len(), 29);
        let kinds: Vec<MarkerKind> = p.rec.markers().map(|m| m.kind).collect();
        assert!(kinds.contains(&MarkerKind::Tile), "{kinds:?}");
        assert!(kinds.contains(&MarkerKind::Compile), "{kinds:?}");
        let tile_frame = p
            .rec
            .markers()
            .find(|m| m.kind == MarkerKind::Tile)
            .unwrap()
            .frame;
        let f = p.rec.frames().find(|f| f.index == tile_frame).unwrap();
        assert_eq!((f.s.stream_ms, f.s.stream_jobs), (5.0, 1));
    }

    /// The process's VRAM (spec 11.4.2 S9): the DRM clients' fdinfo, each
    /// client once (a dup'ed fd repeats its id), resident before the
    /// older `drm-memory-vram`; files of other kinds and clients without
    /// VRAM add nothing.
    #[test]
    fn vram_is_read_from_the_processs_drm_clients() {
        let amd = |id: u32, vram: &str| {
            format!(
                "pos:\t0\nflags:\t02100002\ndrm-driver:\tamdgpu\ndrm-client-id:\t{id}\ndrm-memory-gtt: \t2048 KiB\n{vram}\n"
            )
        };
        let infos = vec![
            "pos:\t0\nflags:\t02\nmnt_id:\t15\n".to_string(),
            amd(7, "drm-memory-vram:\t1024 KiB"),
            amd(7, "drm-memory-vram:\t1024 KiB"),
            amd(9, "drm-resident-vram:\t2 MiB\ndrm-memory-vram:\t9 MiB"),
            "drm-driver:\ti915\ndrm-client-id:\t3\ndrm-total-system0:\t5 MiB\n".to_string(),
        ];
        assert_eq!(drm_vram_bytes(infos), Some(3 * 1024 * 1024));
        assert_eq!(drm_vram_bytes(vec!["pos:\t0\n".to_string()]), None);
    }

    #[test]
    fn the_console_command_starts_stops_and_summarises() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        for _ in 0..5 {
            app.update();
        }
        let out = run_line(&mut app, "perf");
        assert!(out.iter().any(|l| l.contains("verdict:")), "{out:?}");
        run_line(&mut app, "perf stop");
        let n = app.world().resource::<Perf>().rec.frames().len();
        app.update();
        assert_eq!(app.world().resource::<Perf>().rec.frames().len(), n);
        run_line(&mut app, "perf start");
        app.update();
        assert_eq!(app.world().resource::<Perf>().rec.frames().len(), 1);
        let out = run_line(&mut app, "perf graph on");
        assert!(
            out.iter().any(|l| l.contains("performance graph on")),
            "{out:?}"
        );
        let g = app.world().resource::<PerfGraph>();
        assert!(g.show && !g.bars.is_empty());
        assert!(g.text.starts_with("p50"), "{}", g.text);
        run_line(&mut app, "perf graph off");
        assert!(!app.world().resource::<PerfGraph>().show);
    }

    #[test]
    fn a_report_goes_through_the_apps_save() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        fn save(name: &str, bytes: &[u8]) -> Result<String, String> {
            let v: serde_json::Value = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            assert!(v["frames"]["frames"].is_array());
            assert!(v["verdict"].is_string());
            Ok(format!("downloads/{name}"))
        }
        app.insert_resource(PerfHost {
            memory: || (Some(100.0), None),
            save,
        });
        for _ in 0..3 {
            app.update();
        }
        let out = run_line(&mut app, "perf report");
        assert!(
            out.iter()
                .any(|l| l.contains("Performance report saved: downloads/ocw-perf-")),
            "{out:?}"
        );
        assert_eq!(report_name(0), "ocw-perf-19700101-000000.json");
        // Memory is sampled from the first frame.
        assert!(
            app.world()
                .resource::<Perf>()
                .rec
                .memory_samples()
                .next()
                .is_some()
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_perf_log_writes_both_files() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("ocw-perf-log-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = app();
        app.insert_resource(PerfLog::new(dir.clone()));
        for _ in 0..3 {
            app.update();
        }
        // A console save to the same folder must finish after the
        // periodic writer, even when both use frames.json.part.
        app.world_mut().resource_mut::<PerfLog>().next_s = 0.0;
        app.update();
        assert!(app.world().contains_resource::<PendingLog>());
        run_line(
            &mut app,
            &format!("perf save {}", dir.join("x.json").display()),
        );
        assert!(!app.world().contains_resource::<PendingLog>());
        let perf: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("x.json")).unwrap()).unwrap();
        assert_eq!(perf["schema"], 1);
        let frames: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("frames.json")).unwrap()).unwrap();
        assert!(frames["frames"].as_array().is_some_and(|f| !f.is_empty()));
        // Start another background save and exit on the next frame.
        // The last file must include the final frame.
        app.world_mut().resource_mut::<PerfLog>().next_s = 0.0;
        app.update();
        assert!(app.world().contains_resource::<PendingLog>());
        app.world_mut()
            .resource_mut::<Messages<AppExit>>()
            .write(AppExit::Success);
        app.update();
        assert!(dir.join("perf.json").exists());
        assert!(!app.world().contains_resource::<PendingLog>());
        let final_frames = std::fs::read(dir.join("frames.json")).unwrap();
        assert_eq!(
            final_frames,
            serde_json::to_vec(&ocw_client::perf::frames_json(
                &app.world().resource::<Perf>().rec
            ))
            .unwrap()
        );
        assert!(!dir.join("frames.json.part").exists());
        assert!(!dir.join("perf.json.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn upload_estimate_counts_each_live_render_asset_once_per_frame() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        app.add_plugins(bevy::asset::AssetPlugin::default())
            .init_asset::<Image>()
            .init_asset::<Mesh>();
        let world = app.world_mut();
        let mut images = world.resource_mut::<Assets<Image>>();
        let mut image = Image {
            data: Some(vec![0; 4]),
            ..Default::default()
        };
        let live = images.add(image.clone());
        let unused = images.add(image.clone());
        image.asset_usage = bevy::asset::RenderAssetUsages::MAIN_WORLD;
        let staged = images.add(image);
        for id in [live.id(), unused.id(), staged.id()] {
            world.write_message(AssetEvent::Added { id });
            world.write_message(AssetEvent::Modified { id });
        }
        world.write_message(AssetEvent::Unused { id: unused.id() });
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::default(),
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
        let mesh = world.resource_mut::<Assets<Mesh>>().add(mesh);
        world.write_message(AssetEvent::Added { id: mesh.id() });
        world.write_message(AssetEvent::Modified { id: mesh.id() });
        // One RGBA pixel and three 12-byte positions, each counted once.
        let up = |meshes, textures| Uploads { meshes, textures };
        assert_eq!(upload_bytes(world), up(36, 4));
        assert_eq!(upload_bytes(world), up(0, 0));
        world.write_message(AssetEvent::Modified { id: live.id() });
        assert_eq!(upload_bytes(world), up(0, 4));
        assert_eq!(up(36, 4).label(), "meshes");
        assert_eq!(up(4, 36).label(), "textures");
        assert_eq!(up(30, 40).label(), "meshes and textures");
    }

    /// A mesh or image kept only for the render world (its data gone from
    /// the main world after the upload) must not panic the recorder: the
    /// lavapipe run of 2026-12-03 died in `Mesh::count_vertices` there.
    #[test]
    fn uploads_of_render_world_only_assets_do_not_panic() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        app.add_plugins(bevy::asset::AssetPlugin::default())
            .init_asset::<Mesh>()
            .init_asset::<Image>();
        app.update();
        let mut mesh = Mesh::new(
            bevy::mesh::PrimitiveTopology::TriangleList,
            bevy::asset::RenderAssetUsages::RENDER_WORLD,
        );
        mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 30_000]);
        let big = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(mesh.clone());
        app.update();
        // As the render world leaves it after the extraction.
        let mut taken = mesh;
        let _ = taken.take_gpu_data();
        let extracted = app.world_mut().resource_mut::<Assets<Mesh>>().add(taken);
        app.update();
        app.update();
        let p = app.world().resource::<Perf>();
        let uploads: Vec<f32> = p
            .rec
            .markers()
            .filter(|m| m.kind == MarkerKind::Upload)
            .map(|m| m.value)
            .collect();
        // 30,000 positions of 12 bytes: one upload marker; the extracted
        // mesh counts nothing.
        assert_eq!(uploads, vec![360_000.0], "{uploads:?}");
        let _ = (big, extracted);
    }

    #[test]
    fn paths_name_the_two_files() {
        let (p, f) = perf_files(std::path::Path::new("out/run1"));
        assert_eq!(
            (p, f),
            (
                PathBuf::from("out/run1/perf.json"),
                PathBuf::from("out/run1/frames.json")
            )
        );
        let (p, f) = perf_files(std::path::Path::new("out/a.json"));
        assert_eq!(
            (p, f),
            (
                PathBuf::from("out/a.json"),
                PathBuf::from("out/frames.json")
            )
        );
    }

    /// The GPU's times (spec 11.4.2 *GPU pass times*): not asked for in a
    /// normal ride, and without a GPU or its timestamp queries the console
    /// and the files say so.
    #[test]
    fn gpu_times_are_asked_for_and_say_when_there_are_none() {
        use bevy::render::settings::WgpuFeatures;
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut app = app();
        app.update();
        let line = |app: &mut App| run_line(app, "perf gpu").join("\n");
        assert!(line(&mut app).contains("GPU pass times: not asked"));
        app.add_plugins(GpuTimesPlugin);
        app.update();
        app.update();
        let out = line(&mut app);
        assert!(out.contains("not available (nothing is drawn"), "{out}");
        let v = perf_json(app.world());
        assert_eq!(v["summary"]["gpu_times"]["status"], "not available");
        assert!(v["summary"]["gpu_times"].get("total").is_none());
        assert_eq!(gpu_state(WgpuFeatures::TIMESTAMP_QUERY), GpuState::On);
        assert!(matches!(
            gpu_state(WgpuFeatures::empty()),
            GpuState::NotAvailable(_)
        ));
    }

    /// The render counters (spec 11.4.2 *Render counters*): their entity
    /// sums only while asked for, the frame's counts in the recorder,
    /// `perf counters`.
    #[test]
    fn the_render_counters_follow_the_log_the_graph_and_the_command() {
        let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        assert!(!counters_wanted(None, false, false));
        assert!(counters_wanted(None, true, false));
        assert!(counters_wanted(None, false, true));
        assert!(!counters_wanted(Some(false), true, true));
        assert!(counters_wanted(Some(true), false, false));
        let mut app = app();
        app.update();
        let on = |app: &App| {
            app.world()
                .resource::<ocw_render::render_counts::RenderCountsOn>()
                .0
        };
        assert!(!on(&app));
        run_line(&mut app, "perf graph on");
        app.update();
        assert!(on(&app), "the graph shows the counters");
        let out = run_line(&mut app, "perf counters off");
        app.update();
        assert!(!on(&app));
        assert!(
            out.iter().any(|l| l.contains("render counters off")),
            "{out:?}"
        );
        let out = run_line(&mut app, "perf counters kinds");
        assert!(
            out.iter().any(|l| l.contains("render counters by kind")),
            "{out:?}"
        );
        run_line(&mut app, "perf counters auto");
        run_line(&mut app, "perf graph off");
        app.insert_resource(PerfLog::new(PathBuf::from("unused")));
        app.update();
        assert!(on(&app), "--perf-log takes them");
        // The frame's counts reach the recorder's frame.
        app.world_mut()
            .resource_mut::<ocw_render::render_counts::RenderCountsOn>()
            .0 = true;
        app.update();
        let last = app
            .world()
            .resource::<Perf>()
            .rec
            .frames()
            .last()
            .copied()
            .unwrap();
        assert!(last.s.render.counted);
        let c = ocw_render::render_counts::RenderCounts {
            counted: true,
            tris_main: 5_000_000_000,
            draws_shadow: 70,
            gpu_bytes: 3 << 20,
            ..Default::default()
        };
        let r = render_sample(&c);
        assert_eq!(r.tris_main, u32::MAX, "clamped");
        assert_eq!(r.draws_shadow, 70);
        assert_eq!(r.gpu_mb, 3.0);
    }
}
