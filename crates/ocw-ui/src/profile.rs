//! The frame profile in both apps (spec 14I *Profiling*): where a frame's
//! time goes, written to the log – a few `prof` lines every 10 s and a
//! summary when the VR session (or the desktop app) ends. Made first for a
//! headset in the browser, whose rider can only copy the page log; the
//! desktop (flat and PC VR) writes the same lines to its log.
//!
//! In the WebXR build it is on by default (`vrprofile=0` turns it off),
//! elsewhere the address's `vrprofile=1` or the desktop's `--frame-profile`
//! turns it on; `sweep` also turns parts of the scene off one after the
//! other and logs a table. Parts are left out for a run with the address's
//! `noplants=1` … or `--profile-off plants,…`; the console's `vrprofile`
//! does the same while it runs.
//!
//! Measured here: the time per part of the frame (marks between Bevy's main
//! schedules and the render schedule's sets; with pipelined rendering the
//! renderer's thread is listed beside the main thread), the streaming work,
//! the pipeline compiles, the visible meshes by category. The GPU's time per
//! pass comes from Bevy's timestamp queries natively and from
//! `web/ocw-profile.js` in the browser, which also counts the GL draw calls
//! and triangles ([`ProfileHost`]). In a PC headset the OpenXR frame loop's
//! numbers are added, and the wait for the headset (`xrWaitFrame`) counts
//! as time outside the app. The aggregation is [`ocw_client::profile`].

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use bevy::app::MainScheduleOrder;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::platform::time::Instant;
use bevy::prelude::*;
use bevy::render::mesh::{RenderMesh, RenderMeshBufferInfo};
use bevy::render::render_asset::RenderAssets;
use bevy::render::{Render, RenderApp, RenderSystems};
use clap::{Arg, Command};
use ocw_client::profile::{
    self as prof, Frame, GlWindow, Mode, Off, Options, REPORT_EVERY_S, Scene, Sweep, SweepEvent,
    Window as Frames,
};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};
use ocw_render::profile::{Category, HiddenParts};
use ocw_render::vr::{VrConfig, VrState};

/// The sweep starts this long after the VR session did (or, outside the VR
/// build, after the ride is drawn): the first pipelines and tiles are in.
pub const SWEEP_AFTER_S: f64 = 20.0;

/// The marks of a frame, in order; a part lies between two of them. The
/// first [`MAIN_MARKS`] are the main world's, the rest the renderer's.
const MARKS: usize = 12;
const MAIN_MARKS: usize = 6;

/// What the two worlds share: the frame's marks and the meshes' triangle
/// counts.
#[derive(Resource, Clone, Default)]
struct Marks(Arc<Shared>);

#[derive(Default)]
struct Shared {
    stamps: Mutex<[Option<Instant>; MARKS]>,
    /// The renderer has a thread of its own (pipelined rendering).
    pipelined: AtomicBool,
    /// Its parts of the last frame it finished (pipelined rendering).
    rendered: Mutex<[f32; prof::PART_COUNT]>,
    /// The render world fills the meshes' triangle counts when asked.
    want_triangles: AtomicBool,
    triangles: Mutex<Option<HashMap<AssetId<Mesh>, u64>>>,
}

impl Marks {
    fn stamp(&self, i: usize) {
        if let Ok(mut s) = self.0.stamps.lock() {
            s[i] = Some(Instant::now());
        }
    }

    /// The renderer's last mark of a frame; with a thread of its own it
    /// takes its parts now, before its next frame overwrites the marks.
    fn stamp_rendered(&self) {
        self.stamp(MARKS - 1);
        if self.0.pipelined.load(Relaxed)
            && let Ok(mut s) = self.0.stamps.lock()
        {
            let mut mine = [None; MARKS];
            mine[MAIN_MARKS..].copy_from_slice(&s[MAIN_MARKS..]);
            s[MAIN_MARKS..].fill(None);
            if let Ok(mut r) = self.0.rendered.lock() {
                *r = parts_between(&mine);
            }
        }
    }

    /// The marks of the frame that ended, and the next one's first mark.
    fn next_frame(&self) -> [Option<Instant>; MARKS] {
        let taken = self.0.stamps.lock().map_or([None; MARKS], |mut s| {
            let taken = *s;
            // The renderer's own thread keeps its marks.
            let main = if self.0.pipelined.load(Relaxed) {
                MAIN_MARKS
            } else {
                MARKS
            };
            s[..main].fill(None);
            taken
        });
        self.stamp(0);
        taken
    }

    fn want_triangles(&self) {
        self.0.want_triangles.store(true, Relaxed);
    }
}

/// The system that takes mark `i`.
fn mark(i: usize) -> impl FnMut(Res<Marks>) {
    move |m: Res<Marks>| m.stamp(i)
}

/// A schedule of our own between two of Bevy's, to take the time there.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct Mark(u8);

/// The parts' times between the marks (ms); a mark that did not run takes
/// no time.
fn parts_between(stamps: &[Option<Instant>; MARKS]) -> [f32; prof::PART_COUNT] {
    let mut parts = [0.0; prof::PART_COUNT];
    let mut last = stamps[0];
    for i in 1..MARKS {
        if let (Some(a), Some(b)) = (last, stamps[i]) {
            parts[i - 1] = b.saturating_duration_since(a).as_secs_f32() * 1000.0;
        }
        last = stamps[i].or(last);
    }
    parts
}

/// With a render thread: the main world's marks give its parts, the time
/// from its last one to the next frame is the wait for the renderer and the
/// extraction, and the renderer's parts are its own last frame's.
fn pipelined_parts(
    main: &[Option<Instant>; MARKS],
    now: Instant,
    rendered: &[f32; prof::PART_COUNT],
) -> [f32; prof::PART_COUNT] {
    let mut own = [None; MARKS];
    own[..MAIN_MARKS].copy_from_slice(&main[..MAIN_MARKS]);
    let mut parts = parts_between(&own);
    parts[prof::EXTRACT] = own[MAIN_MARKS - 1].map_or(0.0, |t| {
        now.saturating_duration_since(t).as_secs_f32() * 1000.0
    });
    for (i, p) in parts.iter_mut().enumerate() {
        if prof::on_render_thread(i) {
            *p = rendered[i];
        }
    }
    parts
}

/// The last frame's counts from the page.
#[derive(Debug, Clone, Copy, Default)]
pub struct HostFrame {
    pub copy_ms: f32,
    pub draws: u32,
    pub tris: u64,
}

/// What differs between the apps.
#[derive(Resource, Clone, Copy)]
pub struct ProfileHost {
    /// The WebXR build: on by default, and the sweep and the summary are
    /// about the VR session only.
    pub vr_build: bool,
    /// An immersive session runs.
    pub in_vr: fn(&World) -> bool,
    /// The page's counts of the frame before.
    pub frame: fn() -> HostFrame,
    /// The page's counts per pass since the last call (`None`: no page;
    /// the GPU's times come from Bevy).
    pub take: fn() -> Option<GlWindow>,
    /// The render scale changed (`touched`: it was changed before, so 1
    /// must be asked for too).
    pub scale: fn(f32, bool),
    /// Whether the render scale can be lowered now.
    pub can_scale: fn(&mut World) -> bool,
}

impl ProfileHost {
    /// The desktop: the headset from OpenXR, the GPU from Bevy, the render
    /// scale as a smaller window ([`scale_window`]).
    pub fn desktop() -> Self {
        Self {
            vr_build: false,
            in_vr: headset_shows,
            frame: HostFrame::default,
            take: || None,
            scale: |_, _| {},
            can_scale: windowed_flat,
        }
    }
}

/// A PC headset's session shows our frames.
fn headset_shows(world: &World) -> bool {
    world
        .get_resource::<VrState>()
        .and_then(|s| s.session.as_ref())
        .is_some_and(|s| s.frame_loop() && s.visible())
}

/// A flat view in a window: its size can be changed (a headset's eye
/// images cannot, `--vr-render-scale` sets them at the start).
fn windowed_flat(world: &mut World) -> bool {
    !world.contains_resource::<VrConfig>()
        && world
            .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
            .iter(world)
            .next()
            .is_some_and(|w| w.mode == bevy::window::WindowMode::Windowed)
}

/// The profile's state.
#[derive(Resource)]
pub struct Profile {
    pub active: bool,
    /// The options' switches.
    options: Off,
    /// Turned off by the console.
    console: Off,
    window: Frames,
    session: Frames,
    /// The GL counts of the session so far.
    session_gl: GlWindow,
    /// The meshes' triangle counts were asked for the next report.
    triangles_asked: bool,
    sweep: Option<Sweep>,
    sweep_wanted: bool,
    /// The render distance as it was before the sweep held it still.
    view_before: Option<crate::view_distance::ViewDistanceState>,
    /// Seconds in VR (the VR build) or riding (the others).
    eligible_s: f64,
    in_vr: bool,
    /// The session being summed up is a VR session.
    session_vr: bool,
    frame_start: Option<Instant>,
    compiles: u64,
    compile_ms: f64,
    /// The waits for the headset in the window (ms).
    waited_ms: f64,
    /// The profile's own time on the main thread: per frame, per report.
    own_ms: f64,
    own_frames: u64,
    report_ms: f64,
    applied: Option<Off>,
    pub reports: u32,
}

impl Profile {
    fn new(options: Options, mode: Mode) -> Self {
        Self {
            active: mode != Mode::Off,
            options: options.off,
            console: Off::default(),
            window: Frames::default(),
            session: Frames::default(),
            session_gl: GlWindow::default(),
            triangles_asked: false,
            sweep: None,
            sweep_wanted: mode == Mode::Sweep,
            view_before: None,
            eligible_s: 0.0,
            in_vr: false,
            session_vr: false,
            frame_start: None,
            compiles: 0,
            compile_ms: 0.0,
            waited_ms: 0.0,
            own_ms: 0.0,
            own_frames: 0,
            report_ms: 0.0,
            applied: None,
            reports: 0,
        }
    }

    /// What is off now: the options', the console's and the sweep step's.
    pub fn off(&self) -> Off {
        let step = self
            .sweep
            .as_ref()
            .and_then(Sweep::current)
            .map_or_else(Off::default, |s| s.1);
        self.options.with(self.console).with(step)
    }
}

/// The render scale while the profile lowers it: the browser lowers the
/// canvas's pixel ratio, the desktop its window ([`scale_window`]).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct ProfileScale(pub f32);

/// The GPU's time per pass from Bevy's timestamp queries (native), summed
/// since the last report.
#[derive(Resource, Default)]
struct GpuSamples {
    /// The newest measurement taken.
    seen: Option<Instant>,
    frames: u32,
    passes: BTreeMap<String, f64>,
    /// The renderer reports its passes' CPU times but no GPU times.
    cpu_only: bool,
}

impl GpuSamples {
    fn take(&mut self) -> GlWindow {
        let mut g = GlWindow::default();
        g.gpu.supported = self.frames > 0 || !self.cpu_only;
        if !g.gpu.supported {
            g.gpu.why = "this GPU or driver has no timestamp queries".into();
        }
        g.gpu.frames = std::mem::take(&mut self.frames);
        g.gpu.passes = std::mem::take(&mut self.passes);
        g
    }
}

/// The group of a render pass in the `prof gpu` line.
pub fn gpu_group(pass: &str) -> &'static str {
    let has = |words: &[&str]| words.iter().any(|w| pass.contains(w));
    if has(&["shadow"]) {
        "shadow maps"
    } else if has(&[
        "opaque",
        "transparent",
        "transmissive",
        "prepass",
        "deferred",
    ]) {
        "scene"
    } else if has(&["sky", "atmosphere", "lightprobe"]) {
        "sky and atmosphere"
    } else if has(&[
        "ui",
        "tonemapping",
        "upscaling",
        "bloom",
        "fxaa",
        "smaa",
        "taa",
        "oit",
    ]) {
        "post and UI"
    } else {
        "compute and other"
    }
}

/// The passes with a GPU time and no passes inside them (a span around
/// others would be counted twice).
fn leaves<'a>(names: &[&'a str]) -> Vec<&'a str> {
    names
        .iter()
        .filter(|n| {
            !names.iter().any(|o| {
                o.strip_prefix(**n)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .copied()
        .collect()
}

/// Takes the GPU times that arrived since the last frame.
fn sample_gpu(world: &mut World) {
    let Some(store) = world.get_resource::<bevy::diagnostic::DiagnosticsStore>() else {
        return;
    };
    let seen = world.get_resource::<GpuSamples>().and_then(|g| g.seen);
    let mut newest = seen;
    let (sums, cpu_only) = gpu_times(store, &mut newest);
    let Some(mut g) = world.get_resource_mut::<GpuSamples>() else {
        return;
    };
    g.cpu_only = cpu_only;
    if !sums.is_empty() {
        g.frames += 1;
        for (group, ms) in sums {
            *g.passes.entry(group.to_string()).or_default() += ms;
        }
    }
    g.seen = newest;
}

/// GPU leaf passes in ms since this reader's cursor, and whether only CPU
/// timings were reported. Independent readers can profile the same run.
pub fn gpu_times(
    store: &bevy::diagnostic::DiagnosticsStore,
    cursor: &mut Option<Instant>,
) -> (Vec<(&'static str, f64)>, bool) {
    let seen = *cursor;
    let mut newest = seen;
    let mut times: Vec<(&str, f64)> = Vec::new();
    let mut cpu = false;
    let mut names: Vec<&str> = Vec::new();
    for d in store.iter() {
        let path = d.path().as_str();
        let Some(name) = path
            .strip_prefix("render/")
            .and_then(|p| p.strip_suffix("/elapsed_gpu"))
        else {
            cpu |= path.starts_with("render/") && path.ends_with("/elapsed_cpu");
            continue;
        };
        names.push(name);
        for m in d.measurements() {
            if seen.is_none_or(|s| m.time > s) {
                times.push((name, m.value));
                newest = newest.max(Some(m.time));
            }
        }
    }
    let leaf = leaves(&names);
    let sums: Vec<(&'static str, f64)> = times
        .iter()
        .filter(|t| leaf.contains(&t.0))
        .map(|t| (gpu_group(t.0), t.1))
        .collect();
    *cursor = newest;
    (sums, cpu && names.is_empty())
}

pub struct ProfilePlugin {
    pub options: Options,
    pub host: ProfileHost,
}

/// Optional access to the existing schedule marks for a native recorder.
/// The main thread just finished the preceding frame. With pipelining,
/// the render thread supplies its own most recently completed frame.
#[derive(Resource, Default)]
pub struct FrameStages {
    pub ms: Option<[f32; prof::PART_COUNT]>,
    pub pipelined: bool,
}

impl Plugin for ProfilePlugin {
    fn build(&self, app: &mut App) {
        let mode = self.options.mode_in(self.host.vr_build);
        let marks = Marks::default();
        app.insert_resource(Profile::new(self.options, mode))
            .insert_resource(marks.clone())
            .insert_resource(self.host)
            .add_systems(Mark(0), frame_start)
            .add_systems(Mark(1), mark(1))
            .add_systems(Mark(2), mark(2))
            .add_systems(Mark(3), mark(3))
            .add_systems(Mark(4), mark(4))
            .add_systems(Mark(5), mark(5))
            .add_systems(Update, apply_off)
            .add_systems(Last, summary_at_exit);
        if let Some(mut order) = app.world_mut().get_resource_mut::<MainScheduleOrder>() {
            order.insert_before(First, Mark(0));
            order.insert_after(PreUpdate, Mark(1));
            order.insert_after(RunFixedMainLoop, Mark(2));
            order.insert_before(PostUpdate, Mark(3));
            order.insert_after(PostUpdate, Mark(4));
            order.insert_after(Last, Mark(5));
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            marks.0.pipelined.store(
                app.is_plugin_added::<bevy::render::pipelined_rendering::PipelinedRenderingPlugin>(
                ),
                Relaxed,
            );
            // Timestamp queries cost a little every frame: only when the
            // profile is asked for at the start.
            if mode != Mode::Off && app.get_sub_app(RenderApp).is_some() {
                use bevy::render::diagnostic::RenderDiagnosticsPlugin;
                // The perf log's GPU times use it too.
                if !app.is_plugin_added::<RenderDiagnosticsPlugin>() {
                    app.add_plugins(RenderDiagnosticsPlugin);
                }
                app.init_resource::<GpuSamples>();
            }
        }
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.insert_resource(marks).add_systems(
                Render,
                (
                    mark(6).before(RenderSystems::ExtractCommands),
                    mark(7)
                        .after(RenderSystems::PrepareViews)
                        .before(RenderSystems::Queue),
                    mark(8)
                        .after(RenderSystems::PhaseSort)
                        .before(RenderSystems::Prepare),
                    mark(9)
                        .after(RenderSystems::Prepare)
                        .before(RenderSystems::Render),
                    mark(10)
                        .after(RenderSystems::Render)
                        .before(RenderSystems::Cleanup),
                    (|m: Res<Marks>| m.stamp_rendered()).after(RenderSystems::PostCleanup),
                    count_triangles.in_set(RenderSystems::Cleanup),
                ),
            );
        }
        register_commands(app);
    }
}

/// The triangles of every mesh on the GPU, when a report asks.
fn count_triangles(meshes: Res<RenderAssets<RenderMesh>>, marks: Res<Marks>) {
    if !marks.0.want_triangles.swap(false, Relaxed) {
        return;
    }
    let table = meshes
        .iter()
        .map(|(id, m)| {
            let n = match m.buffer_info {
                RenderMeshBufferInfo::Indexed { count, .. } => count,
                RenderMeshBufferInfo::NonIndexed => m.vertex_count,
            };
            (id, u64::from(n / 3))
        })
        .collect();
    if let Ok(mut t) = marks.0.triangles.lock() {
        *t = Some(table);
    }
}

/// The frame before ended: take it, report when it is time.
fn frame_start(world: &mut World) {
    let now = Instant::now();
    let marks = world.resource::<Marks>().clone();
    let pipelined = marks.0.pipelined.load(Relaxed);
    let stamps = marks.next_frame();
    let active = world.resource::<Profile>().active;
    let mut stages = world.get_resource_mut::<FrameStages>();
    let mut parts = if !active && stages.is_none() {
        [0.0; prof::PART_COUNT]
    } else if pipelined {
        let rendered = marks
            .0
            .rendered
            .lock()
            .map_or([0.0; prof::PART_COUNT], |r| *r);
        pipelined_parts(&stamps, now, &rendered)
    } else {
        parts_between(&stamps)
    };
    if let Some(output) = stages.as_mut() {
        output.ms = stamps[0].map(|_| parts);
        output.pipelined = pipelined;
    }
    if !active {
        world.resource_mut::<Profile>().frame_start = None;
        return;
    }
    let host = *world.resource::<ProfileHost>();
    // The page's GL counts of the frame before and the copy into the XR
    // layer (starts the counting on the first call).
    let page = (host.frame)();
    sample_gpu(world);
    let compiles = ocw_render::switches::compiled_total();
    let compile_ms = ocw_render::switches::compile_ms_total();
    let slowest = ocw_render::switches::take_slowest_compile();
    let stream_ms = world
        .get_resource::<ocw_render::stream_budget::FrameBudget>()
        .map_or(0.0, |b| b.current().spent_ms);
    let causes: Vec<String> = world
        .get_resource::<crate::perf::Perf>()
        .map(|p| {
            let last = p.rec.current_frame().saturating_sub(1);
            p.rec
                .markers()
                .filter(|m| m.frame == last && m.kind.is_cause())
                .filter(|m| m.kind != ocw_client::perf::MarkerKind::Compile)
                .map(|m| match &m.label {
                    // "work: planning the next photo": which work.
                    Some(l) => format!("{} \"{l}\"", m.kind.name()),
                    None => m.kind.name().to_string(),
                })
                .collect()
        })
        .unwrap_or_default();
    // The frame before waited this long for the headset.
    let wait_ms = world.get_resource::<VrState>().map_or(0.0, |s| s.wait_ms);
    let vr = (host.in_vr)(world);
    let riding = world.contains_resource::<ocw_render::RideView>();
    let was_vr = world.resource::<Profile>().in_vr;
    if vr != was_vr {
        if vr {
            session_started(world);
        } else {
            session_ended(world);
        }
    }
    let mut p = world.resource_mut::<Profile>();
    p.in_vr = vr;
    let start = p.frame_start.replace(now);
    let (new_compiles, new_ms) = (compiles - p.compiles, compile_ms - p.compile_ms);
    p.compiles = compiles;
    p.compile_ms = compile_ms;
    let Some(start) = start else {
        return;
    };
    parts[prof::XR_COPY] = page.copy_ms;
    // `xrWaitFrame` blocks in the first part: that is the headset's pacing.
    parts[prof::SIM] = (parts[prof::SIM] - wait_ms).max(0.0);
    p.waited_ms += f64::from(wait_ms);
    let frame = Frame {
        dt_ms: now.saturating_duration_since(start).as_secs_f32() * 1000.0,
        parts,
        pipelined,
        stream_ms,
        compiles: new_compiles.min(u64::from(u32::MAX)) as u32,
        compile_ms: new_ms as f32,
        slowest_compile: slowest.filter(|_| new_compiles > 0),
        causes,
        draws: page.draws,
        tris: page.tris,
    };
    let dt_s = f64::from(frame.dt_ms) / 1000.0;
    // A session shows frames only in VR; the other builds ride flat.
    let eligible = if host.vr_build { vr } else { riding };
    if eligible {
        p.eligible_s += dt_s;
    }
    if p.sweep_wanted && p.sweep.is_none() && p.eligible_s >= SWEEP_AFTER_S {
        start_sweep(world, &host);
    }
    let mut p = world.resource_mut::<Profile>();
    let mut sweep_done = false;
    match p.sweep.as_mut().map(|s| s.frame(&frame)) {
        Some(SweepEvent::Next(name, _)) => info!("prof sweep: now \"{name}\""),
        Some(SweepEvent::Done(table)) => {
            for line in table {
                info!("{line}");
            }
            sweep_done = true;
        }
        _ => {}
    }
    p.window.push(frame.clone());
    // The WebXR build sums up its VR sessions; the desktop everything.
    if vr || !host.vr_build {
        p.session.push(frame);
    }
    if p.window.seconds() >= REPORT_EVERY_S - 1.0 && !p.triangles_asked {
        p.triangles_asked = true;
        marks.want_triangles();
    }
    let due = p.window.seconds() >= REPORT_EVERY_S && p.window.len() >= 2;
    p.own_ms += now.elapsed().as_secs_f64() * 1000.0;
    p.own_frames += 1;
    if sweep_done {
        release_view(world);
    }
    if due {
        report(world);
    }
}

fn start_sweep(world: &mut World, host: &ProfileHost) {
    let can_scale = (host.can_scale)(world);
    let mut p = world.resource_mut::<Profile>();
    p.sweep_wanted = false;
    let sweep = Sweep::new(can_scale);
    info!(
        "prof sweep: starts, {} steps of about 10 – 25 s each; stop pedalling and look ahead, so every step draws the same view",
        sweep.steps()
    );
    if !can_scale {
        info!(
            "prof sweep: no render scale step here (a headset's eyes and a full-screen window keep their size)"
        );
    }
    p.sweep = Some(sweep);
    p.window.clear();
    hold_view(world);
}

/// The render distance stays where it is while the sweep runs: the dynamic
/// mode would change it from step to step and the steps would not compare.
fn hold_view(world: &mut World) {
    let Some(before) = world
        .get_resource::<crate::view_distance::ViewDistanceState>()
        .cloned()
    else {
        return;
    };
    let mut words = vec!["auto".to_string(), "off".to_string()];
    if let Some(m) = before.distance {
        words.insert(0, format!("{:.1}", m / 1000.0));
    }
    match crate::view_distance::view_command(world, &words) {
        Ok(()) => {
            info!("prof sweep: the render distance held ({})", words.join(" "));
            world.resource_mut::<Profile>().view_before = Some(before);
        }
        Err(e) => info!("prof sweep: the render distance not held: {e}"),
    }
}

fn release_view(world: &mut World) {
    if let Some(before) = world.resource_mut::<Profile>().view_before.take() {
        world.insert_resource(before);
        crate::view_distance::apply(world);
    }
}

/// The visible scene now (with the triangle counts last asked for).
fn scene(world: &mut World) -> Scene {
    let triangles = world
        .resource::<Marks>()
        .0
        .triangles
        .lock()
        .ok()
        .and_then(|t| t.clone())
        .unwrap_or_default();
    let categories = ocw_render::profile::count_visible(world, &triangles)
        .into_iter()
        .map(|c| prof::Category {
            name: c.category.name(),
            entities: c.entities,
            meshes: c.meshes,
            tris: c.triangles,
        })
        .collect();
    let entities = world.query::<Entity>().iter(world).count() as u64;
    let ui_nodes = world.query::<&bevy::ui::Node>().iter(world).count() as u64;
    Scene {
        categories,
        entities,
        ui_nodes,
    }
}

/// What the window showed with: view, quality, size, what is off.
fn setup_line(world: &mut World) -> String {
    let quality = world
        .get_resource::<crate::quality::QualityChoice>()
        .map_or("?".into(), |q| q.level.to_string());
    let view = world
        .get_resource::<crate::view_distance::ViewDistanceState>()
        .and_then(|v| v.distance)
        .map_or("unlimited".into(), |m| format!("{:.1} km", m / 1000.0));
    let size = world
        .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next()
        .map_or("?".into(), |w| {
            format!("{}×{}", w.physical_width(), w.physical_height())
        });
    let eyes = world.get_resource::<VrConfig>().map_or(String::new(), |c| {
        format!(", VR eyes {}×{}", c.eye_px.x, c.eye_px.y)
    });
    let p = world.resource::<Profile>();
    format!(
        "prof setup: quality {quality}, view {view}, canvas {size}{eyes}, off: {} | the profile costs {:.2} ms a frame and {:.0} ms per report",
        p.off().describe(),
        p.own_ms / p.own_frames.max(1) as f64,
        p.report_ms
    )
}

/// A PC headset's frame loop (OpenXR): its own numbers and the wait.
fn headset_lines(world: &World, waited_ms: f64, frames: usize) -> Vec<String> {
    let Some(s) = world.get_resource::<VrState>() else {
        return Vec::new();
    };
    if s.session.is_none() {
        return Vec::new();
    }
    let mut lines = vec![format!(
        "prof xr: {} | {} | waited for the headset {:.1} ms a frame",
        s.stats.summary().line(),
        s.submitted.line(),
        waited_ms / frames.max(1) as f64
    )];
    if !s.loop_line.is_empty() {
        lines.push(format!("prof xr loop: {}", s.loop_line));
    }
    lines
}

fn merge(into: &mut GlWindow, g: &GlWindow) {
    into.frames += g.frames;
    for (k, v) in &g.passes {
        let p = into.passes.entry(k.clone()).or_default();
        p.draws += v.draws;
        p.tris += v.tris;
    }
    into.gpu.supported = g.gpu.supported;
    into.gpu.why.clone_from(&g.gpu.why);
    into.gpu.frames += g.gpu.frames;
    for (k, v) in &g.gpu.passes {
        *into.gpu.passes.entry(k.clone()).or_default() += v;
    }
}

/// The counts since the last report: the page's, else the GPU's times from
/// Bevy.
fn take_gl(world: &mut World) -> Option<GlWindow> {
    let host = *world.resource::<ProfileHost>();
    (host.take)().or_else(|| world.get_resource_mut::<GpuSamples>().map(|mut g| g.take()))
}

fn report(world: &mut World) {
    let t = Instant::now();
    let gl = take_gl(world);
    let scene = scene(world);
    let setup = setup_line(world);
    let p = world.resource::<Profile>();
    let xr = headset_lines(world, p.waited_ms, p.window.len());
    let mut p = world.resource_mut::<Profile>();
    p.reports += 1;
    let title = if p.in_vr { "VR" } else { "flat view" };
    let lines = p.window.lines(title, gl.as_ref(), Some(&scene));
    for line in lines.into_iter().chain(xr) {
        info!("{line}");
    }
    info!("{setup}");
    if let Some(g) = &gl {
        merge(&mut p.session_gl, g);
    }
    p.window.clear();
    p.waited_ms = 0.0;
    p.triangles_asked = false;
    p.report_ms = t.elapsed().as_secs_f64() * 1000.0;
}

fn session_started(world: &mut World) {
    let _ = take_gl(world);
    let mut p = world.resource_mut::<Profile>();
    p.window.clear();
    p.session.clear();
    p.session_gl = GlWindow::default();
    p.session_vr = true;
    p.eligible_s = 0.0;
    p.waited_ms = 0.0;
    // A session shorter than a report has the triangles too.
    world.resource::<Marks>().want_triangles();
    info!(
        "prof: VR session – a report every {REPORT_EVERY_S:.0} s, a summary at the end; copy this log after leaving VR (lines starting with \"prof\")"
    );
}

/// The summary of the session (VR, or the desktop's whole run) and the
/// sweep's table so far.
fn session_ended(world: &mut World) {
    let gl = take_gl(world);
    let scene = scene(world);
    let setup = setup_line(world);
    let mut p = world.resource_mut::<Profile>();
    if let Some(g) = &gl {
        merge(&mut p.session_gl, g);
    }
    if p.session.is_empty() {
        return;
    }
    let (heading, title) = if p.session_vr {
        ("VR session summary", "VR session")
    } else {
        ("run summary", "whole run")
    };
    info!("prof ===== {heading} =====");
    for line in p.session.lines(title, Some(&p.session_gl), Some(&scene)) {
        info!("{line}");
    }
    info!("{setup}");
    if let Some(s) = &p.sweep
        && !s.results.is_empty()
    {
        for line in s.table() {
            info!("{line}");
        }
    }
    info!("prof ===== end of the summary =====");
    p.window.clear();
    p.session.clear();
    p.session_gl = GlWindow::default();
    p.session_vr = false;
    // A sweep the session cut short ends here (its table is above).
    p.sweep = None;
    release_view(world);
}

/// The app quits while profiling: the summary of what it has.
fn summary_at_exit(world: &mut World) {
    let quits = world
        .get_resource::<Messages<AppExit>>()
        .is_some_and(|m| !m.is_empty());
    if quits && world.resource::<Profile>().active {
        // Takes the frames: a second exit message finds none.
        session_ended(world);
    }
}

/// Applies what is off: the hidden categories, the shadows, the render
/// scale.
fn apply_off(
    mut commands: Commands,
    mut profile: ResMut<Profile>,
    host: Res<ProfileHost>,
    mut hidden: ResMut<HiddenParts>,
) {
    let off = profile.off();
    if profile.applied == Some(off) {
        return;
    }
    let changed_before = profile.applied.is_some();
    profile.applied = Some(off);
    let want = HiddenParts {
        categories: [
            (off.plants, Category::Plants),
            (off.buildings, Category::Buildings),
            (off.riders, Category::Riders),
            (off.traffic, Category::Traffic),
            (off.far, Category::Far),
        ]
        .into_iter()
        .filter_map(|(o, c)| o.then_some(c))
        .collect(),
        shadows: off.shadows,
    };
    hidden.set_if_neq(want);
    match off.scale {
        Some(s) => commands.insert_resource(ProfileScale(s)),
        None => commands.remove_resource::<ProfileScale>(),
    }
    (host.scale)(
        off.scale.unwrap_or(1.0),
        off.scale.is_some() || changed_before,
    );
    if off != Off::default() || changed_before {
        info!("prof: switched off: {}", off.describe());
    }
}

/// The window's scale factor before the profile lowered it.
#[derive(Debug, Clone, Copy)]
pub struct ScaleBefore(Option<f32>);

/// The desktop's render scale: the window keeps its layout and gets fewer
/// pixels (it shrinks on the screen). Full screen and VR keep their size.
pub fn scale_window(
    scale: Option<Res<ProfileScale>>,
    vr: Option<Res<VrConfig>>,
    mut before: Local<Option<ScaleBefore>>,
    mut applied: Local<Option<f32>>,
    mut windows: Query<&mut Window, With<bevy::window::PrimaryWindow>>,
) {
    let want = scale.map(|s| s.0);
    if want == *applied {
        return;
    }
    *applied = want;
    for mut w in &mut windows {
        match want {
            Some(s) => {
                if vr.is_some() || w.mode != bevy::window::WindowMode::Windowed {
                    info!("prof: the render scale stays (VR or full screen)");
                    continue;
                }
                let was = *before.get_or_insert(ScaleBefore(w.resolution.scale_factor_override()));
                let full = was.0.unwrap_or(w.resolution.base_scale_factor());
                let logical = Vec2::new(w.resolution.width(), w.resolution.height());
                w.resolution.set_scale_factor_override(Some(full * s));
                // Without a window system that resizes it for us (tests).
                w.resolution.set(logical.x, logical.y);
            }
            None => {
                if let Some(was) = before.take() {
                    let logical = Vec2::new(w.resolution.width(), w.resolution.height());
                    w.resolution.set_scale_factor_override(was.0);
                    w.resolution.set(logical.x, logical.y);
                }
            }
        }
    }
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("vrprofile")
            .about("The frame profile in the log, VR or not (spec 14I): status (default), on, off, sweep (turn parts off one after the other, a table), hide PART, show PART (shadows, plants, buildings, riders, traffic, far), scale 0.2–1")
            .arg(Arg::new("action").value_parser(["status", "on", "off", "sweep", "hide", "show", "scale"]))
            .arg(Arg::new("arg")),
        |world, m| {
            let action = m.get_one::<String>("action").map_or("status", String::as_str);
            let arg = m.get_one::<String>("arg").map(String::as_str);
            let mut p = world.resource_mut::<Profile>();
            match action {
                "on" => p.active = true,
                "off" => {
                    p.active = false;
                    p.sweep = None;
                    p.sweep_wanted = false;
                    release_view(world);
                    return Ok("vrprofile off".into());
                }
                "sweep" => {
                    p.active = true;
                    p.sweep = None;
                    p.sweep_wanted = true;
                    p.eligible_s = SWEEP_AFTER_S;
                }
                "hide" | "show" => {
                    let part = arg.ok_or("which part?")?;
                    if !p.console.set(part, action == "hide") {
                        return Err(format!("no part {part} ({})", prof::OFF_WORDS.join(", ")));
                    }
                }
                "scale" => {
                    let s: f32 = arg
                        .and_then(|a| a.parse().ok())
                        .filter(|s| prof::SCALE_RANGE.contains(s))
                        .ok_or("a scale from 0.2 to 1")?;
                    p.console.scale = (s < 1.0).then_some(s);
                }
                _ => {}
            }
            Ok(format!(
                "vrprofile {}, off: {}",
                if p.active { "on" } else { "off" },
                p.off().describe()
            ))
        },
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn the_parts_are_the_gaps_between_the_marks() {
        let t = Instant::now();
        let mut s = [None; MARKS];
        for (i, s) in s.iter_mut().enumerate() {
            *s = Some(t + Duration::from_millis(i as u64 * (i as u64 + 1) / 2));
        }
        let parts = parts_between(&s);
        for (i, p) in parts.iter().take(MARKS - 1).enumerate() {
            assert!((p - (i + 1) as f32).abs() < 0.01, "{i}: {p}");
        }
        assert_eq!(parts[prof::XR_COPY], 0.0);
        // A mark missing: its time goes to the next part.
        s[2] = None;
        let parts = parts_between(&s);
        assert_eq!(parts[1], 0.0);
        assert!((parts[2] - 5.0).abs() < 0.01);
    }

    #[test]
    fn a_render_thread_has_parts_of_its_own() {
        let t = Instant::now();
        let ms = |n| Some(t + Duration::from_millis(n));
        let mut main = [None; MARKS];
        for (i, m) in main.iter_mut().take(MAIN_MARKS).enumerate() {
            *m = ms(i as u64);
        }
        let mut rendered = [0.0; prof::PART_COUNT];
        rendered[prof::SUBMIT] = 9.0;
        rendered[prof::UPDATE] = 99.0;
        let parts = pipelined_parts(&main, t + Duration::from_millis(12), &rendered);
        assert!((parts[prof::UPDATE] - 1.0).abs() < 0.01);
        // From the last main mark (5 ms) to the next frame (12 ms).
        assert!((parts[prof::EXTRACT] - 7.0).abs() < 0.01);
        assert_eq!(parts[prof::SUBMIT], 9.0);
    }

    #[test]
    fn gpu_passes_are_grouped_and_counted_once() {
        assert_eq!(
            leaves(&["a", "a/shadow", "a/shadow/x", "b", "bb"]),
            ["a/shadow/x", "b", "bb"]
        );
        assert_eq!(gpu_group("per_view_shadow_pass/shadow sun"), "shadow maps");
        assert_eq!(gpu_group("main_opaque_pass_3d"), "scene");
        assert_eq!(gpu_group("tonemapping"), "post and UI");
        assert_eq!(gpu_group("ui"), "post and UI");
        assert_eq!(gpu_group("clustering"), "compute and other");
    }

    /// An app like the desktop's, without a renderer.
    fn app(options: Options) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_plugins(ocw_render::console::ConsoleCorePlugin)
            .init_resource::<HiddenParts>()
            .add_plugins(ProfilePlugin {
                options,
                host: ProfileHost::desktop(),
            })
            .add_systems(Update, scale_window)
            .add_systems(Update, || {
                std::thread::sleep(Duration::from_millis(5));
            });
        app
    }

    /// The marks sit between Bevy's schedules and the profile reports; the
    /// switches of the options and the console hide the categories.
    #[test]
    fn the_plugin_profiles_and_switches() {
        let mut options = Options::default();
        assert!(options.set("vrprofile", "1") && options.set("noplants", "1"));
        let mut app = app(options);
        for _ in 0..5 {
            app.update();
        }
        let p = app.world().resource::<Profile>();
        assert!(p.active && !p.window.is_empty());
        // The desktop sums up the whole run, VR or not.
        assert_eq!(p.session.len(), p.window.len());
        let parts = p.window.parts_by_cost();
        let update = parts
            .iter()
            .find(|p| p.0 == prof::PARTS[prof::UPDATE])
            .unwrap();
        assert!(update.1 >= 4.0, "{parts:?}");
        let hidden = app.world().resource::<HiddenParts>();
        assert!(hidden.categories.contains(&Category::Plants) && !hidden.shadows);
        let out = run(&mut app, "vrprofile hide shadows");
        assert!(out.contains("off: shadows, plants"), "{out}");
        app.update();
        assert!(app.world().resource::<HiddenParts>().shadows);
        let out = run(&mut app, "vrprofile scale 0.5");
        assert!(out.contains("render scale 0.5"), "{out}");
        app.update();
        assert_eq!(
            app.world().get_resource::<ProfileScale>(),
            Some(&ProfileScale(0.5))
        );
        // The app quits: the summary takes the frames.
        app.world_mut().write_message(AppExit::Success);
        app.update();
        assert!(app.world().resource::<Profile>().session.is_empty());
        run(&mut app, "vrprofile off");
        assert!(!app.world().resource::<Profile>().active);
    }

    /// Off unless asked for; the console turns it on in a running app.
    #[test]
    fn the_desktop_profiles_only_when_asked() {
        let mut app = app(Options::default());
        for _ in 0..3 {
            app.update();
        }
        assert!(app.world().resource::<Profile>().window.is_empty());
        run(&mut app, "vrprofile on");
        for _ in 0..3 {
            app.update();
        }
        assert!(!app.world().resource::<Profile>().window.is_empty());
    }

    #[test]
    fn the_render_scale_gives_the_window_fewer_pixels_and_back() {
        let mut app = app(Options::default());
        let window = app
            .world_mut()
            .spawn((
                Window {
                    resolution: bevy::window::WindowResolution::new(1000, 600),
                    ..default()
                },
                bevy::window::PrimaryWindow,
            ))
            .id();
        let size = |app: &App| app.world().get::<Window>(window).unwrap().physical_size();
        app.update();
        run(&mut app, "vrprofile scale 0.5");
        app.update();
        app.update();
        assert_eq!(size(&app), UVec2::new(500, 300));
        run(&mut app, "vrprofile scale 1");
        app.update();
        app.update();
        assert_eq!(size(&app), UVec2::new(1000, 600));
    }

    fn run(app: &mut App, line: &str) -> String {
        crate::menu_walk::run(app, line, Permission::User).join("\n")
    }
}
