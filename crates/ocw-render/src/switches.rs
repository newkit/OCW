//! Switches that each turn off one part of the renderer, to find what
//! makes a phone's browser close the page (spec 14 Phase 10, 10G
//! *Bisecting a phone's crash*): the iPhone of 2026-11-27 lost the page
//! within two seconds of the first frames, on the test route at Low.
//!
//! The browser app sets them from its address (`nosee=1`, `noshadow=1`, …,
//! `ios=safe` for all, `ocw_web::bisect`); the desktop leaves them off.
//! [`RenderSwitches`] is inserted before [`crate::OcwRenderPlugins`]; the
//! material extensions read the shader switches through [`install`] (their
//! shader functions have no world).
//!
//! Besides, the pipeline cache's compile budget and compile log
//! (`vendor/bevy_render`, a small patch): at most N pipelines start
//! compiling per frame (WebGL 2 compiles them on the page's thread, all of
//! a frame's at once before), and each compile is logged with its time.
//! Every compile also goes to the frame-time recorder (spec 11.4.2 S5:
//! [`take_compiles`], a *compile* marker with its name and time), whether
//! the log is on or not.

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use bevy::prelude::*;
use bevy::render::render_resource::{PipelineCache, PipelineCompileReport};
use bevy::render::{Render, RenderApp, RenderSystems};

/// What is turned off (all `false` / `None`: everything as built).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RenderSwitches {
    /// Trees without their see-through shader (`see_through.wesl`): Bevy's
    /// standard material shaders (no fade, sway or snow).
    pub no_see: bool,
    /// Road, ground, houses and gear without their texture-array shaders
    /// (`road.wesl`, `ground.wesl`, `building.wesl`, `gear.wesl`): the
    /// standard shaders of their base colours.
    pub no_arrays: bool,
    /// Water and the far terrain with the standard shaders too (with
    /// [`Self::no_see`] and [`Self::no_arrays`]: no shader of ours in the
    /// world).
    pub plain: bool,
    /// No shadow maps (sun, moon, lamps).
    pub no_shadow: bool,
    /// Why [`Self::no_shadow`] is on (the switch, or the default of iOS
    /// WebKit on WebGL 2).
    pub shadows_off_why: ShadowsOffWhy,
    /// `shadowmap=N`: the sun's shadow map at most N² (wins over a
    /// phone's memory cap; `None`: the preset's within that cap).
    pub shadow_map: Option<usize>,
    /// `shadowfix=…`: changes to the shadow pass to try on a phone.
    pub shadow_fix: ShadowFix,
    /// `photofix=…`: changes to the ride photographer's capture to try on
    /// a phone (spec 10G: the first photo closed the page on an iPhone).
    pub photo_fix: PhotoFix,
    /// No multisampling on any camera.
    pub no_msaa: bool,
    /// The simplest sky: no cloud dome, no night sky (stars, moon).
    pub no_sky: bool,
    /// No egui (the console's overlay): commands still run (the page's
    /// `window.ocw.console`).
    pub no_egui: bool,
    /// At most this many pipelines start compiling per frame (`None`: all
    /// at once).
    pub compile_budget: Option<usize>,
    /// Log every pipeline compile (name, shader, ms).
    pub log_pipelines: bool,
    /// The cameras stop drawing after this many frames (`Some(0)`: none
    /// is drawn).
    pub frames: Option<u32>,
}

impl RenderSwitches {
    /// The switches that are on, as the address names them (for the log).
    pub fn names(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (on, name) in [
            (self.no_see, "nosee"),
            (self.no_arrays, "noarrays"),
            (self.plain, "plain"),
            (self.no_shadow, "noshadow"),
            (self.no_msaa, "nomsaa"),
            (self.no_sky, "nosky"),
            (self.no_egui, "noegui"),
        ] {
            if on {
                out.push(name.to_string());
            }
        }
        if let Some(n) = self.shadow_map {
            out.push(format!("shadowmap={n}"));
        }
        if self.shadow_fix.any() {
            out.push(format!("shadowfix={}", self.shadow_fix.name()));
        }
        if self.photo_fix.any() {
            out.push(format!("photofix={}", self.photo_fix.name()));
        }
        if let Some(n) = self.compile_budget {
            out.push(format!("{n} pipeline(s) per frame"));
        }
        if let Some(n) = self.frames {
            out.push(format!("frames={n}"));
        }
        out
    }
}

/// Why the shadows are off.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ShadowsOffWhy {
    /// The address's `noshadow=1` (or `ios=safe`).
    #[default]
    Switch,
    /// The default on iOS / iPadOS WebKit with WebGL 2 (spec 14 Phase 10,
    /// 10G: the shadow pass closed the page on an iPhone).
    IosWebKit,
}

impl ShadowsOffWhy {
    /// For the quality line and the log.
    pub fn long(self) -> &'static str {
        match self {
            Self::Switch => "noshadow=1",
            Self::IosWebKit => IOS_SHADOWS_WHY,
        }
    }

    /// For the Settings row.
    pub fn short(self) -> &'static str {
        match self {
            Self::Switch => "off (noshadow=1)",
            Self::IosWebKit => "off on iOS (WebGL 2)",
        }
    }
}

/// The reason of the iOS default (the page log, the quality line).
pub const IOS_SHADOWS_WHY: &str =
    "iOS WebKit with WebGL 2: the shadow pass closed the page on an iPhone (iOS 18.7)";

/// The page log's line of the iOS default.
pub fn ios_shadows_line() -> String {
    format!("shadows off on {IOS_SHADOWS_WHY}; noshadow=0 or shadowmap=N turns them on")
}

/// The sizes `shadowmap=` takes.
pub const SHADOW_MAP_SIZES: [usize; 5] = [256, 512, 1024, 2048, 4096];

/// How far the sun's shadows reach with `shadowfix=near` (m; Low: 70).
pub const NEAR_SHADOW_M: f32 = 30.0;

/// `shadowfix=` (comma-separated): changes to the shadow pass that could
/// keep a phone's page alive, to test on the phone before any becomes a
/// default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ShadowFix {
    /// `hw2x2`: one hardware comparison sample per pixel instead of the
    /// 9-tap Gaussian filter (`ShadowFilteringMethod::Hardware2x2`).
    pub hw2x2: bool,
    /// `near`: the shadows reach [`NEAR_SHADOW_M`] (fewer casters drawn
    /// into the map).
    pub near: bool,
    /// `wide`: the one map covers a wide view to its far corners, as before
    /// [`crate::shadow_fit`] (to compare).
    pub wide: bool,
}

impl ShadowFix {
    /// `hw2x2`, `near`, `wide`, `hw2x2,near`, `all`, `none` (`None`: a word it
    /// does not know).
    pub fn parse(value: &str) -> Option<Self> {
        let mut f = Self::default();
        for w in value.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            match w {
                "hw2x2" => f.hw2x2 = true,
                "near" => f.near = true,
                "wide" => f.wide = true,
                "all" => {
                    f = Self {
                        hw2x2: true,
                        near: true,
                        wide: false,
                    }
                }
                "none" | "0" => f = Self::default(),
                _ => return None,
            }
        }
        Some(f)
    }

    pub fn any(&self) -> bool {
        self.hw2x2 || self.near || self.wide
    }

    /// As the address names it ("hw2x2,near").
    pub fn name(&self) -> String {
        let mut w = Vec::new();
        if self.hw2x2 {
            w.push("hw2x2");
        }
        if self.near {
            w.push("near");
        }
        if self.wide {
            w.push("wide");
        }
        w.join(",")
    }
}

/// `photofix=` (comma-separated): changes to the ride photographer's
/// capture (`crate::photographer`) that could keep a phone's page alive –
/// tests on the phone before any becomes a default there (spec 14 Phase
/// 10, 10G: the first ride photo closed the page on an iPhone).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhotoFix {
    /// `small`: the photo at 640 × 360
    /// ([`crate::photographer::PhotoSize::SMALL`]).
    pub small: bool,
    /// `once`: the photo camera draws two frames (captured on its second)
    /// instead of five.
    pub once: bool,
    /// `screen`: no second camera – the window's own picture at the
    /// shutter (the rider's view, with the HUD) is the photo.
    pub screen: bool,
    /// `nosave`: the photo is not encoded or saved (the HUD's preview
    /// only).
    pub nosave: bool,
    /// `bgra`: the photo's target in BGRA as before v6.86 (WebGL 2 now
    /// renders it in RGBA, the canvas's format).
    pub bgra: bool,
}

impl PhotoFix {
    /// The words, in the order [`Self::name`] gives them.
    const WORDS: [&'static str; 5] = ["small", "once", "screen", "nosave", "bgra"];

    /// `small`, `once`, `screen`, `nosave`, `bgra` (comma-separated),
    /// `all` (`small,once,nosave`), `none` (`None`: a word it does not
    /// know).
    pub fn parse(value: &str) -> Option<Self> {
        let mut f = Self::default();
        for w in value.split(',').map(str::trim).filter(|w| !w.is_empty()) {
            match w {
                "small" => f.small = true,
                "once" => f.once = true,
                "screen" => f.screen = true,
                "nosave" => f.nosave = true,
                "bgra" => f.bgra = true,
                "all" => {
                    f.small = true;
                    f.once = true;
                    f.nosave = true;
                }
                "none" | "0" => f = Self::default(),
                _ => return None,
            }
        }
        Some(f)
    }

    pub fn any(&self) -> bool {
        *self != Self::default()
    }

    /// As the address names it ("small,once").
    pub fn name(&self) -> String {
        let on = [self.small, self.once, self.screen, self.nosave, self.bgra];
        Self::WORDS
            .iter()
            .zip(on)
            .filter(|(_, on)| *on)
            .map(|(w, _)| *w)
            .collect::<Vec<_>>()
            .join(",")
    }
}

static PLAIN_TREES: AtomicBool = AtomicBool::new(false);
static PLAIN_ARRAYS: AtomicBool = AtomicBool::new(false);
static PLAIN_OTHER: AtomicBool = AtomicBool::new(false);

/// Hands the shader switches to the material extensions (call before the
/// render plugins are added; the browser app does).
pub fn install(s: &RenderSwitches) {
    PLAIN_TREES.store(s.no_see || s.plain, Ordering::Relaxed);
    PLAIN_ARRAYS.store(s.no_arrays || s.plain, Ordering::Relaxed);
    PLAIN_OTHER.store(s.plain, Ordering::Relaxed);
}

/// The trees take Bevy's standard shaders ([`RenderSwitches::no_see`]).
pub fn plain_trees() -> bool {
    PLAIN_TREES.load(Ordering::Relaxed)
}

/// Road, ground, houses and gear take the standard shaders
/// ([`RenderSwitches::no_arrays`]).
pub fn plain_arrays() -> bool {
    PLAIN_ARRAYS.load(Ordering::Relaxed)
}

/// Water and the far terrain take the standard shaders
/// ([`RenderSwitches::plain`]).
pub fn plain_other() -> bool {
    PLAIN_OTHER.load(Ordering::Relaxed)
}

/// `shader`, or Bevy's default where `plain` says so.
pub fn shader_or_default(plain: bool, shader: bevy::shader::ShaderRef) -> bevy::shader::ShaderRef {
    if plain {
        bevy::shader::ShaderRef::Default
    } else {
        shader
    }
}

/// With a budget ([`RenderSwitches::compile_budget`]) a frame starts no
/// further pipeline after this long: on a Quest 3 four in one frame took up
/// to 4.4 s (2026-12-26), and the world's loader, which goes on between
/// the frames of the page's one thread, stood still for it.
pub const COMPILE_SLICE: std::time::Duration = std::time::Duration::from_millis(50);

pub struct SwitchesPlugin;

impl Plugin for SwitchesPlugin {
    fn build(&self, app: &mut App) {
        let s = *app
            .world_mut()
            .get_resource_or_insert_with(RenderSwitches::default);
        install(&s);
        app.init_resource::<FramesDrawn>().add_systems(
            PostUpdate,
            apply_switches.after(crate::quality::apply_quality),
        );
        if s.no_sky {
            app.add_systems(Update, no_clouds);
        }
        // The compile log always runs: the recorder's markers (11.4.2 S5);
        // the log lines only with `log_pipelines`.
        LOG_PIPELINES.store(s.log_pipelines, Ordering::Relaxed);
        let budget = s.compile_budget;
        if let Some(render) = app.get_sub_app_mut(RenderApp) {
            render.add_systems(
                Render,
                (move |cache: Option<ResMut<PipelineCache>>| {
                    if let Some(mut cache) = cache {
                        if cache.compile_budget != budget || cache.compile_log.is_none() {
                            cache.compile_budget = budget;
                            cache.compile_slice = budget.map(|_| COMPILE_SLICE);
                            cache.compile_log = Some(on_compile as fn(&PipelineCompileReport));
                        }
                        PENDING.store(cache.waiting_pipelines().count(), Ordering::Relaxed);
                        describe_compiles(&cache);
                    }
                })
                .in_set(RenderSystems::PrepareAssets),
            );
        }
        if !s.names().is_empty() {
            let names = s.names().join(", ");
            app.add_systems(Startup, move || info!("render switches: {names}"));
        }
    }
}

/// The frames the app has run (for [`RenderSwitches::frames`]).
#[derive(Resource, Debug, Default)]
pub struct FramesDrawn(pub u32);

/// Shadows, multisampling and the cameras, every frame after the quality
/// preset (which would turn them on again); the shadow maps also stay off
/// with a preset without them (`QualityPreset::sun_shadows`, the
/// `headset` level).
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn apply_switches(
    s: Res<RenderSwitches>,
    mut frames: ResMut<FramesDrawn>,
    mut commands: Commands,
    mut suns: Query<&mut DirectionalLight>,
    mut points: Query<&mut PointLight>,
    mut spots: Query<&mut SpotLight>,
    mut cams: Query<(
        Entity,
        &mut Camera,
        Option<&Msaa>,
        Option<&bevy::light::ShadowFilteringMethod>,
    )>,
    mut cascades: Query<&mut bevy::light::CascadeShadowConfig, With<crate::sky::Sun>>,
    quality: Option<Res<crate::quality::RenderQuality>>,
) {
    frames.0 = frames.0.saturating_add(1);
    // The `headset` level draws no shadow maps either (spec 14I).
    if s.no_shadow || quality.is_some_and(|q| !q.0.sun_shadows) {
        for mut l in &mut suns {
            if l.shadow_maps_enabled {
                l.shadow_maps_enabled = false;
            }
        }
        for mut l in &mut points {
            if l.shadow_maps_enabled {
                l.shadow_maps_enabled = false;
            }
        }
        for mut l in &mut spots {
            if l.shadow_maps_enabled {
                l.shadow_maps_enabled = false;
            }
        }
    }
    let stop = s.frames.is_some_and(|n| frames.0 > n);
    if stop && s.frames.is_some_and(|n| frames.0 == n + 1) {
        info!(
            "frames={}: the cameras stop drawing",
            s.frames.unwrap_or_default()
        );
    }
    if s.shadow_fix.near {
        let near = near_cascades();
        for mut c in &mut cascades {
            if c.bounds != near.bounds {
                *c = near.clone();
            }
        }
    }
    for (e, mut cam, msaa, filter) in &mut cams {
        if s.no_msaa && msaa != Some(&Msaa::Off) {
            commands.entity(e).insert(Msaa::Off);
        }
        if s.shadow_fix.hw2x2
            && filter.is_some_and(|f| *f != bevy::light::ShadowFilteringMethod::Hardware2x2)
        {
            commands
                .entity(e)
                .insert(bevy::light::ShadowFilteringMethod::Hardware2x2);
        }
        if stop && cam.is_active {
            cam.is_active = false;
        }
    }
}

/// The sun's one cascade of `shadowfix=near`.
pub fn near_cascades() -> bevy::light::CascadeShadowConfig {
    bevy::light::CascadeShadowConfigBuilder {
        num_cascades: 1,
        minimum_distance: 0.1,
        maximum_distance: NEAR_SHADOW_M,
        first_cascade_far_bound: NEAR_SHADOW_M,
        overlap_proportion: 0.3,
    }
    .build()
}

/// No cloud dome and no sky dome ([`RenderSwitches::no_sky`]).
fn no_clouds(
    fx: Option<ResMut<crate::weather::WeatherFx>>,
    sky: Option<ResMut<crate::sky::SkySettings>>,
) {
    if let Some(mut s) = sky
        && s.dome
    {
        s.dome = false;
    }
    if let Some(mut fx) = fx
        && fx.clouds
    {
        fx.clouds = false;
    }
}

/// How long every pipeline compile is logged (s from the first).
pub const LOG_ALL_S: f32 = 30.0;

/// The pipelines already reported as waiting for a shader (once each).
static WAITING: Mutex<Option<HashSet<usize>>> = Mutex::new(None);

/// Log the compiles ([`RenderSwitches::log_pipelines`]).
static LOG_PIPELINES: AtomicBool = AtomicBool::new(false);

/// One compile for the frame-time recorder: the pipeline's label (or
/// shader), its time (ms) and whether it failed.
#[derive(Debug, Clone, PartialEq)]
pub struct CompileMarker {
    pub name: String,
    pub ms: f32,
    pub error: bool,
}

/// Compiles not taken by the recorder yet (bounded: nobody may read them,
/// e.g. a test app without the recorder).
static COMPILES: Mutex<Vec<CompileMarker>> = Mutex::new(Vec::new());
/// At most this many compiles wait.
pub const COMPILES_KEPT: usize = 256;

/// Takes the compiles since the last call (the recorder, once a frame).
pub fn take_compiles(out: &mut Vec<CompileMarker>) {
    let mut q = COMPILES.lock().unwrap_or_else(|e| e.into_inner());
    if !q.is_empty() {
        out.append(&mut q);
    }
}

/// Queues a compile for [`take_compiles`] (also the tests').
pub fn push_compile(m: CompileMarker) {
    let mut q = COMPILES.lock().unwrap_or_else(|e| e.into_inner());
    if q.len() >= COMPILES_KEPT {
        q.remove(0);
    }
    q.push(m);
}

/// Pipelines compiled since the start (finished or failed; for the WebXR
/// warm-up's check, 14I).
static COMPILED: AtomicU64 = AtomicU64::new(0);

/// The time they took (µs), and the slowest since [`take_slowest_compile`].
static COMPILE_US: AtomicU64 = AtomicU64::new(0);
static SLOWEST: Mutex<Option<(String, f32)>> = Mutex::new(None);

/// The time all compiles took since the app started (ms; the VR profile,
/// 14I).
pub fn compile_ms_total() -> f64 {
    COMPILE_US.load(Ordering::Relaxed) as f64 / 1000.0
}

/// The slowest compile since the last call: its name and time (ms).
pub fn take_slowest_compile() -> Option<(String, f32)> {
    SLOWEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// How many render pipelines were compiled since the app started.
pub fn compiled_total() -> u64 {
    COMPILED.load(Ordering::Relaxed)
}

/// Pipelines queued or compiling in the last frame (the WebXR page's
/// "Preparing the headset view", spec 14I *The headset level*).
static PENDING: AtomicUsize = AtomicUsize::new(0);

/// How many render pipelines wait to be compiled (as of the last frame).
pub fn pipelines_pending() -> usize {
    PENDING.load(Ordering::Relaxed)
}

/// Compiles whose variant is not described yet: (ordinal, pipeline id,
/// name, ms); [`describe_compiles`] adds their shader defs.
static UNDESCRIBED: Mutex<Vec<(u64, usize, String, f32)>> = Mutex::new(Vec::new());

/// The last [`COMPILES_KEPT`] compiles with what made their variant
/// (ordinal, line): [`compiles_since`].
static DESCRIBED: Mutex<Vec<(u64, String)>> = Mutex::new(Vec::new());

/// The compiles after the `ordinal`-th (a [`compiled_total`] taken
/// earlier), each as "name (shader) [defs] ms" – the start cover's list
/// of what compiled after it went (spec 14 Phase 10, 10G *Pipelines
/// under the cover*). Only the last [`COMPILES_KEPT`] are kept.
pub fn compiles_since(ordinal: u64) -> Vec<String> {
    DESCRIBED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(n, _)| *n > ordinal)
        .map(|(_, l)| l.clone())
        .collect()
}

/// What decided a pipeline's variant: its shader defs (both stages, the
/// `true` and valued ones, sorted), multisampling and the vertex layout.
pub fn variant_defs(d: &bevy::render::render_resource::RenderPipelineDescriptor) -> String {
    use bevy::shader::ShaderDefVal;
    let mut defs: Vec<String> = d
        .vertex
        .shader_defs
        .iter()
        .chain(d.fragment.iter().flat_map(|f| f.shader_defs.iter()))
        .filter_map(|v| match v {
            ShaderDefVal::Bool(n, true) => Some(n.to_string()),
            ShaderDefVal::Bool(_, false) => None,
            ShaderDefVal::Int(n, i) => Some(format!("{n}={i}")),
            ShaderDefVal::UInt(n, u) => Some(format!("{n}={u}")),
        })
        .collect();
    defs.sort();
    defs.dedup();
    let attrs: usize = d.vertex.buffers.iter().map(|b| b.attributes.len()).sum();
    defs.push(format!("msaa={}", d.multisample.count));
    defs.push(format!("cull={:?}", d.primitive.cull_mode));
    if let Some(ds) = &d.depth_stencil {
        defs.push(format!(
            "depth={:?}/{:?}/{}",
            ds.depth_compare, ds.depth_write_enabled, ds.bias.constant
        ));
    }
    if let Some(b) = d
        .fragment
        .as_ref()
        .and_then(|f| f.targets.first())
        .and_then(|t| t.as_ref())
        .and_then(|t| t.blend)
    {
        defs.push(format!("blend={:?}", b.color.dst_factor));
    }
    defs.push(format!("attrs={attrs}"));
    defs.join(" ")
}

/// Adds the shader defs of the last frames' compiles ([`compiles_since`]).
fn describe_compiles(cache: &PipelineCache) {
    let todo = std::mem::take(&mut *UNDESCRIBED.lock().unwrap_or_else(|e| e.into_inner()));
    if todo.is_empty() {
        return;
    }
    let pipelines: Vec<_> = cache.pipelines().collect();
    let mut out = DESCRIBED.lock().unwrap_or_else(|e| e.into_inner());
    for (n, id, name, ms) in todo {
        let defs = match pipelines.get(id).map(|p| &p.descriptor) {
            Some(bevy::render::render_resource::PipelineDescriptor::RenderPipelineDescriptor(
                d,
            )) => variant_defs(d),
            _ => String::new(),
        };
        if out.len() >= COMPILES_KEPT {
            out.remove(0);
        }
        out.push((n, format!("{name} [{defs}] {ms:.0} ms")));
    }
}

/// The pipeline cache's compile log: every compile to the recorder, and
/// to the log with [`RenderSwitches::log_pipelines`].
fn on_compile(r: &PipelineCompileReport) {
    if r.outcome != "waiting" {
        let n = COMPILED.fetch_add(1, Ordering::Relaxed) + 1;
        let name = if r.label.is_empty() {
            r.shader
        } else {
            r.label
        };
        {
            let mut q = UNDESCRIBED.lock().unwrap_or_else(|e| e.into_inner());
            if q.len() < COMPILES_KEPT {
                let shader = if r.label.is_empty() || r.shader.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", r.shader)
                };
                q.push((n, r.id, format!("{name}{shader}"), r.ms as f32));
            }
        }
        COMPILE_US.fetch_add((r.ms.max(0.0) * 1000.0) as u64, Ordering::Relaxed);
        {
            let mut slowest = SLOWEST.lock().unwrap_or_else(|e| e.into_inner());
            if slowest.as_ref().is_none_or(|s| r.ms as f32 > s.1) {
                *slowest = Some((name.to_string(), r.ms as f32));
            }
        }
        push_compile(CompileMarker {
            name: name.to_string(),
            ms: r.ms as f32,
            error: r.outcome == "error",
        });
    }
    if LOG_PIPELINES.load(Ordering::Relaxed) {
        log_compile(r);
    }
}

/// The pipeline cache's compile log ([`RenderSwitches::log_pipelines`]).
fn log_compile(r: &PipelineCompileReport) {
    // Every compile in the first LOG_ALL_S, later only slow ones and
    // failures (a new material in a long ride).
    static START: std::sync::OnceLock<bevy::platform::time::Instant> = std::sync::OnceLock::new();
    let early = START
        .get_or_init(bevy::platform::time::Instant::now)
        .elapsed()
        .as_secs_f32()
        < LOG_ALL_S;
    if !early && r.outcome != "error" && r.ms < 50.0 {
        return;
    }
    if r.outcome == "waiting" {
        let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        if !w.get_or_insert_with(HashSet::new).insert(r.id) {
            return;
        }
    }
    info!("{}", compile_line(r));
}

/// One compile as a log line: "pipeline 12 ok in 85 ms: pbr_opaque_mesh_pipeline
/// (embedded://ocw_render/road.wesl), 4 more queued".
pub fn compile_line(r: &PipelineCompileReport) -> String {
    let what = if r.label.is_empty() {
        "(no label)"
    } else {
        r.label
    };
    let shader = if r.shader.is_empty() {
        String::new()
    } else {
        format!(" ({})", r.shader)
    };
    let outcome = match r.outcome {
        "waiting" => "waits for a shader or import".to_string(),
        o => format!("{o} in {:.0} ms", r.ms),
    };
    format!(
        "pipeline {} {outcome}: {what}{shader}, {} more queued",
        r.id, r.queued
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame compiles its budget of quick pipelines, but no second one
    /// after a slow one: the page's thread gets back to the loader.
    #[test]
    fn a_slow_pipeline_ends_the_frames_compiles() {
        use bevy::render::render_resource::may_compile;
        let ms = std::time::Duration::from_millis;
        let started = |each: u64| {
            (0..)
                .take_while(|n| may_compile(*n, 4, ms(each * *n as u64), Some(COMPILE_SLICE)))
                .count()
        };
        assert_eq!(started(5), 4);
        assert_eq!(started(30), 2);
        assert_eq!(started(1100), 1);
        assert!(
            may_compile(3, 4, ms(9000), None),
            "no slice: by number only"
        );
    }

    /// The plugin gives the renderer's pipeline cache the budget and its
    /// time limit (a device without a GPU: `wgpu`'s "noop").
    #[test]
    fn the_plugin_limits_the_frames_compiles() {
        use bevy::render::renderer::RenderDevice;
        let limits = |budget| {
            let (device, _) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
            let mut render = SubApp::new();
            render.add_schedule(Render::base_schedule());
            render.insert_resource(PipelineCache::new(RenderDevice::from(device), true));
            let mut app = App::new();
            app.insert_sub_app(RenderApp, render);
            app.insert_resource(RenderSwitches {
                compile_budget: budget,
                ..default()
            })
            .add_plugins(SwitchesPlugin);
            let w = app.sub_app_mut(RenderApp).world_mut();
            w.run_schedule(Render);
            let c = w.resource::<PipelineCache>();
            (c.compile_budget, c.compile_slice)
        };
        assert_eq!(limits(Some(4)), (Some(4), Some(COMPILE_SLICE)));
        assert_eq!(limits(None), (None, None));
    }

    #[test]
    fn nothing_is_off_by_default() {
        let s = RenderSwitches::default();
        assert!(s.names().is_empty());
        install(&s);
        assert!(!plain_trees() && !plain_arrays() && !plain_other());
        let custom = || bevy::shader::ShaderRef::Path("embedded://x.wesl".into());
        assert!(matches!(
            shader_or_default(false, custom()),
            bevy::shader::ShaderRef::Path(_)
        ));
        assert!(matches!(
            shader_or_default(true, custom()),
            bevy::shader::ShaderRef::Default
        ));
    }

    #[test]
    fn names_list_what_is_on() {
        let s = RenderSwitches {
            no_see: true,
            no_shadow: true,
            compile_budget: Some(1),
            frames: Some(10),
            ..default()
        };
        assert_eq!(
            s.names(),
            ["nosee", "noshadow", "1 pipeline(s) per frame", "frames=10"]
        );
    }

    #[test]
    fn a_compile_reads_as_one_line() {
        let r = PipelineCompileReport {
            id: 12,
            label: "pbr_opaque_mesh_pipeline",
            shader: "embedded://ocw_render/road.wesl",
            ms: 85.4,
            outcome: "ok",
            queued: 4,
        };
        assert_eq!(
            compile_line(&r),
            "pipeline 12 ok in 85 ms: pbr_opaque_mesh_pipeline (embedded://ocw_render/road.wesl), 4 more queued"
        );
        let w = PipelineCompileReport {
            outcome: "waiting",
            label: "",
            shader: "",
            ..r
        };
        assert_eq!(
            compile_line(&w),
            "pipeline 12 waits for a shader or import: (no label), 4 more queued"
        );
    }

    /// The switches act on the scene: shadows off, no MSAA, the cameras
    /// stop after N frames.
    #[test]
    fn shadows_msaa_and_frames() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RenderSwitches {
                no_shadow: true,
                no_msaa: true,
                frames: Some(2),
                ..default()
            })
            .init_resource::<FramesDrawn>()
            .add_systems(Update, apply_switches);
        let sun = app
            .world_mut()
            .spawn(DirectionalLight {
                shadow_maps_enabled: true,
                ..default()
            })
            .id();
        let cam = app
            .world_mut()
            .spawn((Camera::default(), Msaa::Sample4))
            .id();
        app.update();
        let w = app.world();
        assert!(!w.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
        assert_eq!(w.get::<Msaa>(cam), Some(&Msaa::Off));
        assert!(w.get::<Camera>(cam).unwrap().is_active);
        app.update();
        assert!(app.world().get::<Camera>(cam).unwrap().is_active);
        app.update();
        assert!(
            !app.world().get::<Camera>(cam).unwrap().is_active,
            "after 2 frames"
        );
    }

    #[test]
    fn shadowfix_parses_and_names() {
        assert_eq!(ShadowFix::parse(""), Some(ShadowFix::default()));
        let hw = ShadowFix::parse("hw2x2").unwrap();
        assert!(hw.hw2x2 && !hw.near);
        let both = ShadowFix::parse("hw2x2,near").unwrap();
        assert!(both.hw2x2 && both.near);
        assert_eq!(ShadowFix::parse("all"), Some(both));
        assert_eq!(ShadowFix::parse("none"), Some(ShadowFix::default()));
        assert_eq!(ShadowFix::parse("depth16"), None);
        assert_eq!(both.name(), "hw2x2,near");
        let s = RenderSwitches {
            shadow_map: Some(512),
            shadow_fix: both,
            ..default()
        };
        assert_eq!(s.names(), ["shadowmap=512", "shadowfix=hw2x2,near"]);
        assert!(
            ShadowsOffWhy::IosWebKit
                .long()
                .contains("iPhone (iOS 18.7)")
        );
        assert_eq!(ShadowsOffWhy::default().long(), "noshadow=1");
    }

    #[test]
    fn photofix_parses_and_names() {
        assert_eq!(PhotoFix::parse(""), Some(PhotoFix::default()));
        let small = PhotoFix::parse("small").unwrap();
        assert!(small.small && !small.once && !small.screen);
        let f = PhotoFix::parse("screen, nosave,bgra").unwrap();
        assert!(f.screen && f.nosave && f.bgra && !f.small);
        assert_eq!(f.name(), "screen,nosave,bgra");
        let all = PhotoFix::parse("all").unwrap();
        assert_eq!(all.name(), "small,once,nosave");
        assert_eq!(PhotoFix::parse("small,none"), Some(PhotoFix::default()));
        assert_eq!(PhotoFix::parse("tiny"), None);
        let s = RenderSwitches {
            photo_fix: small,
            ..default()
        };
        assert_eq!(s.names(), ["photofix=small"]);
        assert!(!PhotoFix::default().any() && small.any());
    }

    /// `shadowfix=hw2x2,near`: the cameras filter with one hardware
    /// sample, the sun's one cascade reaches 30 m.
    #[test]
    fn shadowfix_acts_on_the_cameras_and_the_sun() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RenderSwitches {
                shadow_fix: ShadowFix::parse("all").unwrap(),
                ..default()
            })
            .init_resource::<FramesDrawn>()
            .add_systems(Update, apply_switches);
        let sun = app
            .world_mut()
            .spawn((
                crate::sky::Sun,
                DirectionalLight {
                    shadow_maps_enabled: true,
                    ..default()
                },
                crate::quality::QualityPreset::of(crate::quality::QualityLevel::Low).cascades(),
            ))
            .id();
        let cam = app
            .world_mut()
            .spawn((
                Camera::default(),
                bevy::light::ShadowFilteringMethod::Gaussian,
            ))
            .id();
        app.update();
        let w = app.world();
        assert_eq!(
            w.get::<bevy::light::ShadowFilteringMethod>(cam),
            Some(&bevy::light::ShadowFilteringMethod::Hardware2x2)
        );
        let c = w.get::<bevy::light::CascadeShadowConfig>(sun).unwrap();
        assert_eq!(c.bounds, near_cascades().bounds);
        assert_eq!(c.bounds.len(), 1);
        assert!((c.bounds[0] - NEAR_SHADOW_M).abs() < 1e-3);
        // The shadows stay on.
        assert!(w.get::<DirectionalLight>(sun).unwrap().shadow_maps_enabled);
    }
}
