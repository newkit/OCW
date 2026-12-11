//! The VR profile in the browser app (spec 14I *Profiling*): where a
//! frame's time goes on a headset, written to the page log – a few `prof`
//! lines every 10 s and a summary when the VR session ends, because the
//! page log is what a rider in a headset can copy and send. On by default
//! in the WebXR build (`vrprofile=0` turns it off), `vrprofile=1` turns it
//! on in the others; `vrprofile=sweep` also turns parts of the scene off
//! one after the other and logs a table. `noplants=1`, `nobuildings=1`,
//! `noriders=1`, `notraffic=1`, `nofar=1`, `renderscale=0.5` (and the
//! bisect switch `noshadow=1`) turn one part off for the visit; the console's
//! `vrprofile` does the same while it runs.
//!
//! Measured here: the page thread's time per part of the frame (marks
//! between Bevy's main schedules and the render schedule's sets), the
//! streaming work, the pipeline compiles, the visible meshes by category.
//! `web/ocw-profile.js` counts the GL draw calls and triangles per pass,
//! times the GPU where the browser has `EXT_disjoint_timer_query_webgl2`,
//! and times the copy into the XR layer. The aggregation is
//! [`ocw_client::profile`].

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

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

/// The sweep starts this long after the VR session did (or, outside the VR
/// build, after the ride is drawn): the first pipelines and tiles are in.
pub const SWEEP_AFTER_S: f64 = 20.0;

/// The marks of a frame, in order; a part lies between two of them.
const MARKS: usize = 12;
static STAMPS: Mutex<[Option<Instant>; MARKS]> = Mutex::new([None; MARKS]);
/// The render world fills the meshes' triangle counts when asked.
static WANT_TRIANGLES: AtomicBool = AtomicBool::new(false);
static TRIANGLES: Mutex<Option<HashMap<AssetId<Mesh>, u64>>> = Mutex::new(None);

fn stamp(i: usize) {
    if let Ok(mut s) = STAMPS.lock() {
        s[i] = Some(Instant::now());
    }
}

/// A schedule of our own between two of Bevy's, to take the time there.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
struct Mark(u8);

/// The parts' times between the marks (ms); a mark that did not run takes
/// no time.
pub fn parts_between(stamps: &[Option<Instant>; MARKS]) -> [f32; prof::PART_COUNT] {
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

/// The profile's state.
#[derive(Resource)]
pub struct Profile {
    options: Options,
    pub active: bool,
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
    view_before: Option<ocw_ui::view_distance::ViewDistanceState>,
    /// Seconds in VR (the VR build) or riding (the others).
    eligible_s: f64,
    in_vr: bool,
    frame_start: Option<Instant>,
    compiles: u64,
    compile_ms: f64,
    /// The profile's own time on the page's thread: per frame, per report.
    own_ms: f64,
    own_frames: u64,
    report_ms: f64,
    applied: Option<Off>,
    pub reports: u32,
}

impl Profile {
    fn new(options: Options) -> Self {
        let mode = options.mode_in(cfg!(feature = "webxr"));
        Self {
            options,
            active: mode != Mode::Off,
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
            frame_start: None,
            compiles: 0,
            compile_ms: 0.0,
            own_ms: 0.0,
            own_frames: 0,
            report_ms: 0.0,
            applied: None,
            reports: 0,
        }
    }

    /// What is off now: the address's, the console's and the sweep step's.
    pub fn off(&self) -> Off {
        let step = self
            .sweep
            .as_ref()
            .and_then(Sweep::current)
            .map_or_else(Off::default, |s| s.1);
        self.options.off.with(self.console).with(step)
    }
}

/// The flat view's render scale while the profile lowers it (the canvas's
/// pixel ratio, `cap_pixel_ratio`).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct ProfileScale(pub f32);

pub struct ProfilePlugin {
    pub options: Options,
}

impl Plugin for ProfilePlugin {
    fn build(&self, app: &mut App) {
        app.insert_resource(Profile::new(self.options))
            .add_systems(Mark(0), frame_start)
            .add_systems(Mark(1), || stamp(1))
            .add_systems(Mark(2), || stamp(2))
            .add_systems(Mark(3), || stamp(3))
            .add_systems(Mark(4), || stamp(4))
            .add_systems(Mark(5), || stamp(5))
            .add_systems(Update, apply_off);
        if let Some(mut order) = app.world_mut().get_resource_mut::<MainScheduleOrder>() {
            order.insert_before(First, Mark(0));
            order.insert_after(PreUpdate, Mark(1));
            order.insert_after(RunFixedMainLoop, Mark(2));
            order.insert_before(PostUpdate, Mark(3));
            order.insert_after(PostUpdate, Mark(4));
            order.insert_after(Last, Mark(5));
        }
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(
                Render,
                (
                    (|| stamp(6)).before(RenderSystems::ExtractCommands),
                    (|| stamp(7))
                        .after(RenderSystems::PrepareViews)
                        .before(RenderSystems::Queue),
                    (|| stamp(8))
                        .after(RenderSystems::PhaseSort)
                        .before(RenderSystems::Prepare),
                    (|| stamp(9))
                        .after(RenderSystems::Prepare)
                        .before(RenderSystems::Render),
                    (|| stamp(10))
                        .after(RenderSystems::Render)
                        .before(RenderSystems::Cleanup),
                    (|| stamp(11)).after(RenderSystems::PostCleanup),
                    count_triangles.in_set(RenderSystems::Cleanup),
                ),
            );
        }
        register_commands(app);
    }
}

/// The triangles of every mesh on the GPU, when a report asks.
fn count_triangles(meshes: Res<RenderAssets<RenderMesh>>) {
    if !WANT_TRIANGLES.swap(false, Relaxed) {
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
    if let Ok(mut t) = TRIANGLES.lock() {
        *t = Some(table);
    }
}

fn in_vr(world: &World) -> bool {
    #[cfg(feature = "webxr")]
    {
        world
            .get_resource::<crate::webxr::WebXr>()
            .is_some_and(|x| x.state.in_session())
    }
    #[cfg(not(feature = "webxr"))]
    {
        let _ = world;
        false
    }
}

/// The frame before ended: take it, report when it is time.
fn frame_start(world: &mut World) {
    let now = Instant::now();
    let stamps = STAMPS
        .lock()
        .map(|mut s| std::mem::replace(&mut *s, [None; MARKS]))
        .unwrap_or([None; MARKS]);
    stamp(0);
    if !world.resource::<Profile>().active {
        world.resource_mut::<Profile>().frame_start = None;
        return;
    }
    // The page's GL counts of the frame before and the copy into the XR
    // layer (starts the counting on the first call).
    let page = page::frame();
    let compiles = ocw_render::switches::compiled_total();
    let compile_ms = ocw_render::switches::compile_ms_total();
    let slowest = ocw_render::switches::take_slowest_compile();
    let stream_ms = world
        .get_resource::<ocw_render::stream_budget::FrameBudget>()
        .map_or(0.0, |b| b.current().spent_ms);
    let causes: Vec<String> = world
        .get_resource::<ocw_ui::perf::Perf>()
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
    let vr = in_vr(world);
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
    let mut parts = parts_between(&stamps);
    parts[prof::XR_COPY] = page.copy_ms;
    let frame = Frame {
        dt_ms: now.saturating_duration_since(start).as_secs_f32() * 1000.0,
        parts,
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
    let eligible = if cfg!(feature = "webxr") { vr } else { riding };
    if eligible {
        p.eligible_s += dt_s;
    }
    let start_sweep = p.sweep_wanted && p.sweep.is_none() && p.eligible_s >= SWEEP_AFTER_S;
    if start_sweep {
        p.sweep_wanted = false;
        let sweep = Sweep::default();
        info!(
            "prof sweep: starts, {} steps of about 10 – 25 s each; stop pedalling and look ahead, so every step draws the same view",
            sweep.steps()
        );
        p.sweep = Some(sweep);
        p.window.clear();
    }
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
    if vr {
        p.session.push(frame);
    }
    if p.window.seconds() >= REPORT_EVERY_S - 1.0 && !p.triangles_asked {
        p.triangles_asked = true;
        WANT_TRIANGLES.store(true, Relaxed);
    }
    let due = p.window.seconds() >= REPORT_EVERY_S && p.window.len() >= 2;
    p.own_ms += now.elapsed().as_secs_f64() * 1000.0;
    p.own_frames += 1;
    if start_sweep {
        hold_view(world);
    }
    if sweep_done {
        release_view(world);
    }
    if due {
        report(world);
    }
}

/// The render distance stays where it is while the sweep runs: the dynamic
/// mode would change it from step to step and the steps would not compare.
fn hold_view(world: &mut World) {
    let Some(before) = world
        .get_resource::<ocw_ui::view_distance::ViewDistanceState>()
        .cloned()
    else {
        return;
    };
    let mut words = vec!["auto".to_string(), "off".to_string()];
    if let Some(m) = before.distance {
        words.insert(0, format!("{:.1}", m / 1000.0));
    }
    match ocw_ui::view_distance::view_command(world, &words) {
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
        ocw_ui::view_distance::apply(world);
    }
}

/// The visible scene now (with the triangle counts last asked for).
fn scene(world: &mut World) -> Scene {
    let triangles = TRIANGLES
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
        .get_resource::<ocw_ui::quality::QualityChoice>()
        .map_or("?".into(), |q| q.level.to_string());
    let view = world
        .get_resource::<ocw_ui::view_distance::ViewDistanceState>()
        .and_then(|v| v.distance)
        .map_or("unlimited".into(), |m| format!("{:.1} km", m / 1000.0));
    let size = world
        .query_filtered::<&Window, With<bevy::window::PrimaryWindow>>()
        .iter(world)
        .next()
        .map_or("?".into(), |w| {
            format!("{}×{}", w.physical_width(), w.physical_height())
        });
    let p = world.resource::<Profile>();
    format!(
        "prof setup: quality {quality}, view {view}, canvas {size}, off: {} | the profile costs {:.2} ms a frame and {:.0} ms per report",
        p.off().describe(),
        p.own_ms / p.own_frames.max(1) as f64,
        p.report_ms
    )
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

fn report(world: &mut World) {
    let t = Instant::now();
    let gl = page::take();
    let scene = scene(world);
    let setup = setup_line(world);
    let mut p = world.resource_mut::<Profile>();
    p.reports += 1;
    let title = if p.in_vr { "VR" } else { "flat view" };
    for line in p.window.lines(title, gl.as_ref(), Some(&scene)) {
        info!("{line}");
    }
    info!("{setup}");
    if let Some(g) = &gl
        && p.in_vr
    {
        merge(&mut p.session_gl, g);
    }
    p.window.clear();
    p.triangles_asked = false;
    p.report_ms = t.elapsed().as_secs_f64() * 1000.0;
}

fn session_started(world: &mut World) {
    let mut p = world.resource_mut::<Profile>();
    p.window.clear();
    p.session.clear();
    p.session_gl = GlWindow::default();
    p.eligible_s = 0.0;
    let _ = page::take();
    // A session shorter than a report has the triangles too.
    WANT_TRIANGLES.store(true, Relaxed);
    info!(
        "prof: VR session – a report every {REPORT_EVERY_S:.0} s, a summary at the end; copy this log after leaving VR (lines starting with \"prof\")"
    );
}

/// The session's summary: all of it, and the sweep's table so far.
fn session_ended(world: &mut World) {
    let gl = page::take();
    let scene = scene(world);
    let setup = setup_line(world);
    let mut p = world.resource_mut::<Profile>();
    if let Some(g) = &gl {
        merge(&mut p.session_gl, g);
    }
    if p.session.is_empty() {
        return;
    }

    info!("prof ===== VR session summary =====");
    for line in p
        .session
        .lines("VR session", Some(&p.session_gl), Some(&scene))
    {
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
    // A sweep the session cut short ends here (its table is above).
    p.sweep = None;
    release_view(world);
}

/// Applies what is off: the hidden categories, the shadows, the render
/// scale (the XR viewport's in VR, the canvas's flat).
fn apply_off(
    mut commands: Commands,
    mut profile: ResMut<Profile>,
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
    page::scale(
        off.scale.unwrap_or(1.0),
        off.scale.is_some() || changed_before,
    );
    if off != Off::default() || changed_before {
        info!("prof: switched off: {}", off.describe());
    }
}

fn register_commands(app: &mut App) {
    app.console_command(ConsoleCommand::new(
        Permission::User,
        Command::new("vrprofile")
            .about("The VR profile in the page log (spec 14I): status (default), on, off, sweep (turn parts off one after the other, a table), hide PART, show PART (shadows, plants, buildings, riders, traffic, far), scale 0.2–1")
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

/// `web/ocw-profile.js`.
mod page {
    use ocw_client::profile::GlWindow;

    #[derive(Default)]
    pub struct PageFrame {
        pub copy_ms: f32,
        pub draws: u32,
        pub tris: u64,
    }

    #[cfg(target_arch = "wasm32")]
    mod js {
        use wasm_bindgen::prelude::*;

        #[wasm_bindgen]
        extern "C" {
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], catch)]
            pub fn frame() -> Result<String, JsValue>;
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], catch)]
            pub fn take() -> Result<String, JsValue>;
            #[wasm_bindgen(js_namespace = ["window", "ocwProfile"], js_name = setScale, catch)]
            pub fn set_scale(scale: f64) -> Result<(), JsValue>;
        }
    }

    /// The last frame's counts: "copy_ms draws triangles".
    pub fn frame() -> PageFrame {
        #[cfg(target_arch = "wasm32")]
        {
            let text = js::frame().unwrap_or_default();
            let mut n = text.split(' ').map(|v| v.parse::<f64>().unwrap_or(0.0));
            PageFrame {
                copy_ms: n.next().unwrap_or(0.0) as f32,
                draws: n.next().unwrap_or(0.0) as u32,
                tris: n.next().unwrap_or(0.0) as u64,
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        PageFrame::default()
    }

    /// The counts per pass since the last call.
    pub fn take() -> Option<GlWindow> {
        #[cfg(target_arch = "wasm32")]
        {
            serde_json::from_str(&js::take().ok()?).ok()
        }
        #[cfg(not(target_arch = "wasm32"))]
        None
    }

    /// The XR viewports' scale (`XRView.requestViewportScale`); `touched`:
    /// it was changed, so 1 must be asked for too.
    pub fn scale(scale: f32, touched: bool) {
        #[cfg(target_arch = "wasm32")]
        if touched {
            let _ = js::set_scale(f64::from(scale));
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = (scale, touched);
    }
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

    /// The marks sit between Bevy's schedules and the profile reports; the
    /// switches of the address and the console hide the categories.
    #[test]
    fn the_plugin_profiles_and_switches() {
        let mut app = App::new();
        let mut options = Options::default();
        assert!(options.set("vrprofile", "1") && options.set("noplants", "1"));
        app.add_plugins(MinimalPlugins)
            .add_plugins(ocw_render::console::ConsoleCorePlugin)
            .init_resource::<HiddenParts>()
            .add_plugins(ProfilePlugin { options })
            .add_systems(Update, || {
                std::thread::sleep(Duration::from_millis(5));
            });
        for _ in 0..5 {
            app.update();
        }
        let p = app.world().resource::<Profile>();
        assert!(p.active && !p.window.is_empty());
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
        run(&mut app, "vrprofile off");
        assert!(!app.world().resource::<Profile>().active);
    }

    fn run(app: &mut App, line: &str) -> String {
        ocw_ui::menu_walk::run(app, line, Permission::User).join("\n")
    }
}
