//! The frame-time recorder (spec 11.4.2 S5): every drawn frame's wall-clock
//! time with what happened in it, and the summary the frame-rate rules of
//! 11.4.2 *Pass / fail rules (Frame rate)* are applied to.
//!
//! Pure and wasm-safe; both apps fill it through `ocw_ui::perf` (one frame
//! a drawn frame, the markers from the streaming budget, the pipeline
//! compile log, uploads, the ride's snapshots and corrections, world
//! switches, teleports, weather and time changes, the menu). It keeps
//!
//! - a **ring of frames** ([`RING_FRAMES`], five minutes at 60 fps): the
//!   wall-clock frame time, the game time step, the quality level, the
//!   render distance, the riders drawn and the frame's streaming work;
//! - a **ring of markers** ([`RING_MARKERS`]): what happened in a frame
//!   ([`MarkerKind`]), with its time (ms) and a value (bytes, metres,
//!   ticks); a pipeline compile carries its name;
//! - **memory samples** (RAM, VRAM; every few seconds) and the headset's
//!   frame counts in VR.
//!
//! Recording a frame allocates nothing (the rings are allocated once);
//! the summary sorts a copy of the frame times when it is asked for.
//!
//! **The measures** ([`Summary`]): frame time p50 / p95 / p99 / max, the
//! 1 % low (the frame rate of the slowest 1 % of frames), hitches (a frame
//! longer than [`HITCH_FACTOR`] × the target period) and big hitches
//! (> [`BIG_HITCH_MS`]), hitches a minute, the pacing jitter (RMS of the
//! change from one frame time to the next), the hitch causes (a cause
//! marker in the frame or the one before; none: *unexplained*), pipeline
//! compiles after the warm-up, the streaming work per frame, the drift of
//! a long ride and the memory. **The rules** ([`checks`]): with a real GPU
//! the absolute ones (median ≤ 1.05 × the target period, p99 ≤ 2 ×, ≤ 2
//! hitches a minute, no big hitch but at a marked teleport or world
//! switch); on a software rasteriser (lavapipe) only the relative ones –
//! a hitch is then a frame longer than twice the median – and on both no
//! compile after the warm-up, the streaming budget held, hitches
//! explained, the soak's drift and memory, VR's missed frames. The
//! baseline bands (a run against its machine's earlier one) are applied
//! by `scripts/perf_baseline.py`.

use std::collections::{BTreeMap, VecDeque};

use serde::{Deserialize, Serialize};

pub mod gpu;

/// Frames kept (five minutes at 60 fps).
pub const RING_FRAMES: usize = 5 * 60 * 60;
/// Markers kept.
pub const RING_MARKERS: usize = 16_384;
/// Memory samples kept (two hours at one every 5 s).
pub const RING_MEMORY: usize = 1_440;
/// A frame longer than this many target periods is a hitch.
pub const HITCH_FACTOR: f64 = 2.0;
/// A frame longer than this is a big hitch – a visible freeze (ms).
pub const BIG_HITCH_MS: f64 = 100.0;
/// The warm-up of a render run left out of the summary (s): loading,
/// the first tiles, the pipelines' compiles.
pub const WARMUP_S: f64 = 20.0;
/// The median frame time may be this many target periods.
pub const MEDIAN_FACTOR: f64 = 1.05;
/// The p99 frame time may be this many target periods.
pub const P99_FACTOR: f64 = 2.0;
/// Hitches a minute allowed.
pub const HITCHES_PER_MIN: f64 = 2.0;
/// Unexplained hitches allowed per five minutes.
pub const UNEXPLAINED_PER_5_MIN: f64 = 1.0;
/// A soak's last five minutes' p50 may be this many times that of its
/// minutes 1 – 5.
pub const DRIFT_FACTOR: f64 = 1.1;
/// A soak's drift is measured from this length on (s).
pub const DRIFT_MIN_S: f64 = 10.0 * 60.0;
/// Spec 15's memory budget (MB).
pub const RAM_BUDGET_MB: f64 = 2048.0;
pub const VRAM_BUDGET_MB: f64 = 1536.0;
/// Memory must not grow over a soak's last this many seconds …
pub const MEMORY_FLAT_S: f64 = 15.0 * 60.0;
/// … by more than this (MB; allocator noise, caches filling).
pub const MEMORY_GROWTH_MB: f64 = 64.0;
/// VR: at most this share of the headset's frames missed.
pub const VR_MISSED_SHARE: f64 = 0.001;
/// The worst hitches listed in the summary.
pub const WORST_LISTED: usize = 20;

/// Which app and screen the target frame rate is for (11.4.2 Q1 (a)).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PerfApp {
    Desktop,
    Kiosk,
    /// The browser on WebGPU.
    WebGpu,
    /// The browser on WebGL 2 (30 fps where 60 is not reachable today).
    WebGl2,
    /// A phone's browser.
    Phone,
    /// A headset at its own rate (Hz).
    Vr(u16),
}

impl PerfApp {
    /// The target frame rate (11.4.2 Q1 (a)): desktop, kiosk and the
    /// browser on WebGPU 60, WebGL 2 and phones 30, a headset its rate.
    pub fn target_fps(self) -> f64 {
        match self {
            Self::Desktop | Self::Kiosk | Self::WebGpu => 60.0,
            Self::WebGl2 | Self::Phone => 30.0,
            Self::Vr(hz) => f64::from(hz.max(1)),
        }
    }

    /// The streaming budget a frame (ms; 11.4.2 S4).
    pub fn budget_ms(self) -> f32 {
        match self {
            Self::WebGpu | Self::WebGl2 | Self::Phone => {
                ocw_render::stream_budget::BROWSER_BUDGET_MS
            }
            _ => ocw_render::stream_budget::DESKTOP_BUDGET_MS,
        }
    }

    pub fn name(self) -> String {
        match self {
            Self::Desktop => "desktop".into(),
            Self::Kiosk => "kiosk".into(),
            Self::WebGpu => "webgpu".into(),
            Self::WebGl2 => "webgl2".into(),
            Self::Phone => "phone".into(),
            Self::Vr(hz) => format!("vr-{hz}hz"),
        }
    }
}

/// What happened in a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum MarkerKind {
    /// A package tile built into the world (11.4.2 S4's markers).
    Tile,
    /// Ground detail taken from the task pool.
    GroundDetail,
    /// The far terrain taken.
    FarTerrain,
    /// A vegetation block taken.
    Vegetation,
    /// A large mesh or texture upload (value: bytes; label: which of them).
    Upload,
    /// A pipeline compiled (from the compile log; label: its name).
    Compile,
    /// A burst of allocations.
    Alloc,
    /// The world switched.
    WorldSwitch,
    /// The rider teleported or restarted (a jump of the drawn rider).
    Teleport,
    /// The weather changed.
    Weather,
    /// The world clock jumped (the time machine).
    TimeChange,
    /// The menu opened.
    Menu,
    /// A named piece of main-thread work that took long (label: what;
    /// e.g. the ride photographer's planning).
    Work,
    /// A snapshot came (value: how many in the frame). Not a hitch cause.
    Snapshot,
    /// A snapshot corrected the own prediction (value: m). Not a cause.
    Correction,
    /// The recorder saved its files (on its own thread).
    Save,
    /// Anything else (label). Not a cause.
    Note,
}

impl MarkerKind {
    pub const ALL: [MarkerKind; 17] = [
        Self::Tile,
        Self::GroundDetail,
        Self::FarTerrain,
        Self::Vegetation,
        Self::Upload,
        Self::Compile,
        Self::Alloc,
        Self::WorldSwitch,
        Self::Teleport,
        Self::Weather,
        Self::TimeChange,
        Self::Menu,
        Self::Work,
        Self::Snapshot,
        Self::Correction,
        Self::Save,
        Self::Note,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Tile => "tile",
            Self::GroundDetail => "ground-detail",
            Self::FarTerrain => "far-terrain",
            Self::Vegetation => "vegetation",
            Self::Upload => "upload",
            Self::Compile => "compile",
            Self::Alloc => "alloc",
            Self::WorldSwitch => "world-switch",
            Self::Teleport => "teleport",
            Self::Weather => "weather",
            Self::TimeChange => "time-change",
            Self::Menu => "menu",
            Self::Work => "work",
            Self::Snapshot => "snapshot",
            Self::Correction => "correction",
            Self::Save => "save",
            Self::Note => "note",
        }
    }

    /// Explains a hitch in its frame or the next.
    pub fn is_cause(self) -> bool {
        !matches!(self, Self::Snapshot | Self::Correction | Self::Note)
    }

    /// A big hitch at this is allowed (a world switch or a teleport loads
    /// the world anew).
    pub fn excuses_big_hitch(self) -> bool {
        matches!(self, Self::WorldSwitch | Self::Teleport)
    }

    /// The marker of a streaming job (`ocw_render::stream_budget`).
    pub fn from_stream(kind: ocw_render::stream_budget::StreamKind) -> Self {
        use ocw_render::stream_budget::StreamKind as K;
        match kind {
            K::Tile => Self::Tile,
            K::GroundDetail => Self::GroundDetail,
            K::FarTerrain => Self::FarTerrain,
            K::Vegetation => Self::Vegetation,
            K::Upload => Self::Upload,
        }
    }
}

/// One thing that happened in frame `frame`.
#[derive(Debug, Clone, PartialEq)]
pub struct Marker {
    pub frame: u64,
    pub kind: MarkerKind,
    /// How long it took (ms; 0: not timed).
    pub ms: f32,
    /// Bytes, metres, a count (by kind).
    pub value: f32,
    /// Urgent streaming work (after a jump).
    pub urgent: bool,
    /// A compile's pipeline, a note's text.
    pub label: Option<Box<str>>,
}

/// What the app measured in one frame.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct FrameSample {
    /// The wall-clock frame time (ms).
    pub dt_ms: f32,
    /// The game time step (ms; differs with frame capture or a clamp).
    pub game_ms: f32,
    /// The quality level (0 low, 1 medium, 2 high, 3 the Quest 1's).
    pub quality: u8,
    /// The render distance (km; 0: unlimited).
    pub view_km: f32,
    /// Riders drawn.
    pub riders: u16,
    /// Main-thread streaming work of the frame (ms), its jobs and whether
    /// one was urgent.
    pub stream_ms: f32,
    pub stream_jobs: u16,
    pub stream_urgent: bool,
    /// What the frame drew (spec 11.4.2 *Render counters*).
    pub render: RenderSample,
    /// What it cost besides drawing (spec 11.4.2 *Upload pacing*).
    pub load: LoadSample,
}

/// A frame's load (spec 11.4.2 *Upload pacing*; taken by
/// `ocw_render::frame_load`), one value per [`LOAD_COLUMNS`] name: the main
/// world's time, the render thread's preparation, passes and mesh allocator
/// (ms; the render thread's last finished frame), the meshes uploaded, their
/// and the textures' MB, the MB of mesh slabs made or grown and copied for
/// it, the entities alive, the world materials changed (each is uploaded
/// again and its entities are specialised again).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct LoadSample(pub [f32; LOAD_COLUMNS.len()]);

/// [`LoadSample`]'s values: `frames.json`'s columns after the render
/// counters'.
pub const LOAD_COLUMNS: [&str; 11] = [
    "main_ms",
    "prepare_ms",
    "passes_ms",
    "alloc_ms",
    "meshes_up",
    "mesh_mb",
    "image_mb",
    "slab_mb",
    "slab_copied_mb",
    "entities",
    "materials",
];

impl LoadSample {
    /// A value by its [`LOAD_COLUMNS`] name.
    pub fn get(&self, name: &str) -> f64 {
        let i = LOAD_COLUMNS.iter().position(|c| *c == name);
        i.map_or(0.0, |i| f64::from(self.0[i]))
    }
}

/// A frame that sends more than this to the GPU counts as an upload frame
/// (MB; the *upload* marker's limit).
pub const UPLOAD_FRAME_MB: f64 = 0.25;

/// What the counted frames sent to the GPU (from [`LoadSample`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct UploadSummary {
    /// Frames that sent more than [`UPLOAD_FRAME_MB`].
    pub frames: u64,
    pub mesh_mb: f64,
    pub texture_mb: f64,
    /// The largest frame's meshes and textures.
    pub max_mb: f64,
    /// The most entities that appeared from one frame to the next.
    pub max_new_entities: u64,
}

/// The uploads of `frames` (`None`: no frame has a load, an older file).
pub fn upload_summary(frames: &[&Frame]) -> Option<UploadSummary> {
    let mut u = UploadSummary::default();
    let mut before = None;
    for f in frames {
        let (mesh, image) = (f.s.load.get("mesh_mb"), f.s.load.get("image_mb"));
        u.mesh_mb += mesh;
        u.texture_mb += image;
        u.max_mb = u.max_mb.max(mesh + image);
        u.frames += u64::from(mesh + image > UPLOAD_FRAME_MB);
        let entities = f.s.load.get("entities") as u64;
        let new = entities.saturating_sub(before.unwrap_or(entities));
        u.max_new_entities = u.max_new_entities.max(new);
        before = Some(entities);
    }
    before.is_some_and(|e| e > 0).then_some(u)
}

/// What a frame drew (spec 11.4.2 *Render counters*; counted by
/// `ocw_render::render_counts`): triangles and meshes of the main view and
/// the shadow maps (`counted`: taken this frame – they cost a pass, so
/// only while asked for), draw calls (CPU commands and the draws they stand
/// for) by pass class, the plants in view by level and the GPU memory the
/// app made.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct RenderSample {
    pub counted: bool,
    pub tris_main: u32,
    pub tris_shadow: u32,
    pub meshes_main: u32,
    pub meshes_shadow: u32,
    pub calls_main: u32,
    pub calls_shadow: u32,
    pub calls_other: u32,
    pub draws_main: u32,
    pub draws_shadow: u32,
    pub draws_other: u32,
    pub plants_near: u32,
    pub plants_far: u32,
    /// A close plant level (detailed close trees): 0 until one is built.
    pub plants_close: u32,
    /// The textures and buffers the app made (MB).
    pub gpu_mb: f32,
}

/// The render counters by name: those taken only with `counted`, then the
/// draw calls and the GPU memory (always). The names are `frames.json`'s
/// columns and the summary's keys.
pub const RENDER_COUNTED: [&str; 7] = [
    "tris_main",
    "tris_shadow",
    "meshes_main",
    "meshes_shadow",
    "plants_near",
    "plants_far",
    "plants_close",
];
pub const RENDER_ALWAYS: [&str; 7] = [
    "calls_main",
    "calls_shadow",
    "calls_other",
    "draws_main",
    "draws_shadow",
    "draws_other",
    "gpu_mb",
];

impl RenderSample {
    /// A counter by its name ([`RENDER_COUNTED`], [`RENDER_ALWAYS`], and the
    /// sums `tris_total`, `draws_total`, `calls_total`).
    pub fn get(&self, name: &str) -> Option<f64> {
        let v = match name {
            "tris_main" => self.tris_main,
            "tris_shadow" => self.tris_shadow,
            "tris_total" => self.tris_main.saturating_add(self.tris_shadow),
            "meshes_main" => self.meshes_main,
            "meshes_shadow" => self.meshes_shadow,
            "plants_near" => self.plants_near,
            "plants_far" => self.plants_far,
            "plants_close" => self.plants_close,
            "calls_main" => self.calls_main,
            "calls_shadow" => self.calls_shadow,
            "calls_other" => self.calls_other,
            "calls_total" => self.calls_main + self.calls_shadow + self.calls_other,
            "draws_main" => self.draws_main,
            "draws_shadow" => self.draws_shadow,
            "draws_other" => self.draws_other,
            "draws_total" => self.draws_main + self.draws_shadow + self.draws_other,
            "gpu_mb" => return Some(f64::from(self.gpu_mb)),
            _ => return None,
        };
        Some(f64::from(v))
    }

    /// Sets a counter by its name (reading `frames.json` back).
    pub fn set(&mut self, name: &str, v: f64) {
        let u = v.max(0.0).min(f64::from(u32::MAX)) as u32;
        match name {
            "tris_main" => self.tris_main = u,
            "tris_shadow" => self.tris_shadow = u,
            "meshes_main" => self.meshes_main = u,
            "meshes_shadow" => self.meshes_shadow = u,
            "plants_near" => self.plants_near = u,
            "plants_far" => self.plants_far = u,
            "plants_close" => self.plants_close = u,
            "calls_main" => self.calls_main = u,
            "calls_shadow" => self.calls_shadow = u,
            "calls_other" => self.calls_other = u,
            "draws_main" => self.draws_main = u,
            "draws_shadow" => self.draws_shadow = u,
            "draws_other" => self.draws_other = u,
            "gpu_mb" => self.gpu_mb = v as f32,
            _ => {}
        }
    }
}

/// A render counter over the counted frames.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct CounterStat {
    pub p50: f64,
    pub p95: f64,
    pub max: f64,
    /// The frames it was taken in.
    pub frames: u64,
}

/// The render counters' statistics over the counted frames (after the
/// warm-up): [`RENDER_COUNTED`] over the frames that took them,
/// [`RENDER_ALWAYS`] and the sums `tris_total`, `calls_total`,
/// `draws_total` – a key is left out when no frame had it.
pub fn render_stats<'a>(
    frames: impl IntoIterator<Item = &'a Frame>,
) -> BTreeMap<String, CounterStat> {
    let frames: Vec<&Frame> = frames.into_iter().collect();
    let mut out = BTreeMap::new();
    let mut stat = |name: &str, only_counted: bool| {
        let mut v: Vec<f64> = frames
            .iter()
            .filter(|f| !only_counted || f.s.render.counted)
            .filter_map(|f| f.s.render.get(name))
            .collect();
        if v.is_empty() {
            return;
        }
        v.sort_by(f64::total_cmp);
        out.insert(
            name.to_string(),
            CounterStat {
                p50: percentile(&v, 0.5),
                p95: percentile(&v, 0.95),
                max: v[v.len() - 1],
                frames: v.len() as u64,
            },
        );
    };
    for n in RENDER_COUNTED.iter().chain(["tris_total"].iter()) {
        stat(n, true);
    }
    // The draw counts and the memory: frames where the render world
    // reported (a frame with no draw at all is a frame before the first).
    let reported = frames
        .iter()
        .any(|f| f.s.render.calls_main + f.s.render.calls_other > 0);
    if reported {
        for n in RENDER_ALWAYS
            .iter()
            .chain(["calls_total", "draws_total"].iter())
        {
            stat(n, false);
        }
    }
    out
}

/// A recorded frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub index: u64,
    /// When it ended (s since the recording started).
    pub t_s: f64,
    pub s: FrameSample,
}

/// RAM and VRAM at a time (MB; `None`: not known on this platform).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct MemorySample {
    pub t_s: f64,
    pub ram_mb: Option<f64>,
    pub vram_mb: Option<f64>,
}

/// The headset's frame loop (OpenXR: `vr status`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct VrStats {
    pub frames: u64,
    pub missed: u64,
    /// The display's period (ms).
    pub period_ms: f64,
    /// The slowest frame of the last seconds (ms).
    pub max_ms: f64,
}

/// The recorder (a resource of both apps through `ocw_ui::perf`).
#[derive(Debug, Clone)]
pub struct Recorder {
    frames: VecDeque<Frame>,
    markers: VecDeque<Marker>,
    memory: VecDeque<MemorySample>,
    frame_cap: usize,
    marker_cap: usize,
    next: u64,
    t_s: f64,
    on: bool,
    /// Frames that fell out of the ring.
    pub dropped: u64,
    pub vr: Option<VrStats>,
    /// The GPU's time per pass (spec 11.4.2 *GPU pass times*).
    pub gpu: gpu::GpuRecord,
    /// The p50 frame time of every whole minute recorded (ms; for a
    /// soak's drift after its first minutes left the ring).
    minutes: Vec<f64>,
}

/// Room for one more in a ring that keeps `cap`: in steps of an eighth of
/// it, never beyond it (doubled, a browser's ring of 18,000 frames grew to
/// 28,000 frames' room in the ride's fifth minute, 4.5 MB for 2.8).
fn room_for_next<T>(ring: &mut VecDeque<T>, cap: usize) {
    if ring.len() == ring.capacity() {
        let more = cap.saturating_sub(ring.len());
        ring.reserve_exact(more.min(cap.div_ceil(8)).max(1));
    }
}

impl Default for Recorder {
    fn default() -> Self {
        Self::new(RING_FRAMES, RING_MARKERS)
    }
}

impl Recorder {
    /// A recorder keeping `frames` frames and `markers` markers (on).
    pub fn new(frames: usize, markers: usize) -> Self {
        // The rings whole from the start, so a frame never waits for them to
        // grow; in a browser as they fill (3 MB of a phone's page that the
        // ride's start, its fullest moment, has no use for).
        let room = |n: usize| {
            if cfg!(target_arch = "wasm32") {
                0
            } else {
                n.max(1)
            }
        };
        Self {
            frames: VecDeque::with_capacity(room(frames)),
            markers: VecDeque::with_capacity(room(markers)),
            memory: VecDeque::with_capacity(RING_MEMORY),
            frame_cap: frames.max(1),
            marker_cap: markers.max(1),
            next: 0,
            t_s: 0.0,
            on: true,
            dropped: 0,
            vr: None,
            gpu: gpu::GpuRecord::default(),
            minutes: Vec::new(),
        }
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    /// Records again (`perf start`): a new recording from an empty ring.
    pub fn start(&mut self) {
        self.clear();
        self.on = true;
    }

    /// Stops recording (`perf stop`): the frames stay for the summary.
    pub fn stop(&mut self) {
        self.on = false;
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.markers.clear();
        self.memory.clear();
        self.t_s = 0.0;
        self.dropped = 0;
        self.vr = None;
        self.gpu.clear();
        self.minutes.clear();
    }

    /// The index the next frame gets (markers now go to it).
    pub fn current_frame(&self) -> u64 {
        self.next
    }

    /// Seconds recorded.
    pub fn seconds(&self) -> f64 {
        self.t_s
    }

    /// Something happened in the frame being drawn.
    pub fn mark(&mut self, kind: MarkerKind, ms: f32, value: f32, label: Option<&str>) {
        self.mark_full(kind, ms, value, false, label);
    }

    pub fn mark_full(
        &mut self,
        kind: MarkerKind,
        ms: f32,
        value: f32,
        urgent: bool,
        label: Option<&str>,
    ) {
        if !self.on {
            return;
        }
        if self.markers.len() == self.marker_cap {
            self.markers.pop_front();
        }
        room_for_next(&mut self.markers, self.marker_cap);
        self.markers.push_back(Marker {
            frame: self.next,
            kind,
            ms,
            value,
            urgent,
            label: label.map(Into::into),
        });
    }

    /// The frame ended.
    pub fn frame(&mut self, s: FrameSample) {
        if !self.on {
            return;
        }
        if self.frames.len() == self.frame_cap {
            self.frames.pop_front();
            self.dropped += 1;
        }
        room_for_next(&mut self.frames, self.frame_cap);
        let before = self.t_s;
        self.t_s += f64::from(s.dt_ms.max(0.0)) / 1000.0;
        self.frames.push_back(Frame {
            index: self.next,
            t_s: self.t_s,
            s,
        });
        self.next += 1;
        // A minute ended: its p50 (once a minute; the frames are still in
        // the ring, which holds five).
        if (self.t_s / 60.0).floor() > (before / 60.0).floor() {
            let m = (before / 60.0).floor();
            let mut t: Vec<f64> = self
                .frames
                .iter()
                .filter(|f| (f.t_s / 60.0).floor() == m)
                .map(|f| f64::from(f.s.dt_ms))
                .collect();
            t.sort_by(f64::total_cmp);
            self.minutes.push(percentile(&t, 0.5));
        }
        // Markers of frames no longer kept go too.
        let oldest = self.frames.front().map_or(0, |f| f.index);
        while self.markers.front().is_some_and(|m| m.frame < oldest) {
            self.markers.pop_front();
        }
    }

    /// The GPU's times of the frame `index` came back (a few frames after
    /// it): each pass by its path, the passes that could not be timed, the
    /// time from the first pass to the last (ms). A frame not kept (any
    /// more) is dropped.
    pub fn gpu_times(
        &mut self,
        index: u64,
        passes: &[(String, f32)],
        untimed: &[String],
        total: f32,
    ) {
        let Some(first) = self.frames.front().map(|f| f.index) else {
            return;
        };
        let at = index
            .checked_sub(first)
            .and_then(|i| self.frames.get(i as usize));
        if let Some(t_s) = at.map(|f| f.t_s) {
            let warm = t_s > WARMUP_S;
            self.gpu
                .push(index, passes, untimed, total, self.frame_cap, warm);
        }
    }

    /// RAM and VRAM now.
    pub fn memory(&mut self, ram_mb: Option<f64>, vram_mb: Option<f64>) {
        if !self.on || (ram_mb.is_none() && vram_mb.is_none()) {
            return;
        }
        if self.memory.len() == RING_MEMORY {
            self.memory.pop_front();
        }
        self.memory.push_back(MemorySample {
            t_s: self.t_s,
            ram_mb,
            vram_mb,
        });
    }

    pub fn frames(&self) -> impl ExactSizeIterator<Item = &Frame> + DoubleEndedIterator {
        self.frames.iter()
    }

    pub fn markers(&self) -> impl Iterator<Item = &Marker> {
        self.markers.iter()
    }

    pub fn memory_samples(&self) -> impl Iterator<Item = &MemorySample> {
        self.memory.iter()
    }

    /// The capacities, for the no-allocation test.
    pub fn capacities(&self) -> (usize, usize) {
        (self.frames.capacity(), self.markers.capacity())
    }

    /// The summary of what is recorded.
    pub fn summary(&self, opts: &SummaryOptions) -> Summary {
        let mut s = summarize(
            self.frames.iter().copied(),
            self.markers.iter(),
            self.memory.iter().copied(),
            self.vr,
            Some(&self.minutes),
            opts,
        );
        let mut counted = self.frames.iter().filter(|f| f.t_s > opts.warmup_s);
        let from = counted.next().map_or(u64::MAX, |f| f.index);
        s.gpu_times = Some(self.gpu.summary(from));
        s
    }
}

/// How a summary is taken.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SummaryOptions {
    pub target_fps: f64,
    /// Left out at the start (s).
    pub warmup_s: f64,
    /// The streaming budget a frame (ms).
    pub budget_ms: f32,
    /// Only the relative rules (a software rasteriser: lavapipe).
    pub relative: bool,
}

impl SummaryOptions {
    pub fn for_app(app: PerfApp, relative: bool) -> Self {
        Self {
            target_fps: app.target_fps(),
            warmup_s: WARMUP_S,
            budget_ms: app.budget_ms(),
            relative,
        }
    }

    pub fn period_ms(&self) -> f64 {
        1000.0 / self.target_fps.max(1.0)
    }
}

/// A hitch with what happened then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Hitch {
    pub frame: u64,
    pub t_s: f64,
    pub ms: f64,
    /// The cause markers of the frame and the one before (empty:
    /// unexplained).
    pub causes: Vec<String>,
}

/// The measures of a recording (11.4.2 *2. The frame rate*).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// Frames and seconds recorded, and those counted (after the warm-up).
    pub frames: u64,
    pub seconds: f64,
    pub counted_frames: u64,
    pub counted_s: f64,
    pub mean_fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    /// The frame rate of the slowest 1 % of frames.
    pub low1_fps: f64,
    /// A frame longer than this is a hitch (ms).
    pub hitch_ms: f64,
    pub hitches: u64,
    pub big_hitches: u64,
    /// Big hitches at a marked world switch or teleport.
    pub big_hitches_excused: u64,
    pub hitches_per_min: f64,
    pub unexplained: u64,
    /// RMS of the change of the frame time from one frame to the next (ms).
    pub jitter_ms: f64,
    pub p99_over_p50: f64,
    /// Pipeline compiles in all and after the warm-up.
    pub compiles: u64,
    pub compiles_after_warmup: u64,
    /// The largest main-thread streaming work of a frame without urgent
    /// work (ms), frames over the budget with one job (allowed: it runs
    /// alone) and with more than one (the budget broken).
    pub stream_max_ms: f64,
    pub stream_over_alone: u64,
    pub stream_over_budget: u64,
    /// Hitches by cause.
    pub causes: BTreeMap<String, u64>,
    /// The worst hitches.
    pub worst: Vec<Hitch>,
    /// A long ride: the p50 of its last five minutes over that of minutes
    /// 1 – 5.
    pub drift: Option<f64>,
    pub ram_max_mb: Option<f64>,
    pub vram_max_mb: Option<f64>,
    /// How much RAM / VRAM grew over the last [`MEMORY_FLAT_S`] (MB).
    pub ram_growth_mb: Option<f64>,
    pub vram_growth_mb: Option<f64>,
    pub vr: Option<VrStats>,
    /// The render counters (spec 11.4.2 *Render counters*): p50 / p95 /
    /// max of each over the counted frames ([`render_stats`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub render: BTreeMap<String, CounterStat>,
    /// The GPU's time per pass, or why there is none (spec 11.4.2 *GPU pass
    /// times*; `None`: a file from before them).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gpu_times: Option<gpu::GpuSummary>,
    /// What the frames sent to the GPU (`None`: a file from before it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uploads: Option<UploadSummary>,
}

/// The frame time below which a share `q` of the sorted times lie (ms,
/// nearest rank).
pub fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (q.clamp(0.0, 1.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

/// The frame rate of the slowest 1 % (at least one frame).
pub fn low1_fps(sorted: &[f64]) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let n = (sorted.len() / 100).max(1);
    let slow = &sorted[sorted.len() - n..];
    let mean = slow.iter().sum::<f64>() / n as f64;
    if mean > 0.0 { 1000.0 / mean } else { 0.0 }
}

/// The summary of frames, markers and memory samples (any source: the
/// recorder, a `frames.json`).
pub fn summarize<'a>(
    frames: impl IntoIterator<Item = Frame>,
    markers: impl IntoIterator<Item = &'a Marker>,
    memory: impl IntoIterator<Item = MemorySample>,
    vr: Option<VrStats>,
    minutes: Option<&[f64]>,
    opts: &SummaryOptions,
) -> Summary {
    let frames: Vec<Frame> = frames.into_iter().collect();
    let mut by_frame: BTreeMap<u64, Vec<&Marker>> = BTreeMap::new();
    for m in markers {
        by_frame.entry(m.frame).or_default().push(m);
    }
    // Times count from the recording's start (t = 0), also when its first
    // frames left the ring: the warm-up is the recording's.
    let first = frames
        .first()
        .map_or(0.0, |f| f.t_s - f64::from(f.s.dt_ms) / 1000.0);
    let mut s = Summary {
        frames: frames.len() as u64,
        seconds: frames.last().map_or(0.0, |f| f.t_s) - first,
        vr,
        ..Summary::default()
    };
    let counted: Vec<&Frame> = frames.iter().filter(|f| f.t_s > opts.warmup_s).collect();
    s.compiles = by_frame
        .values()
        .flatten()
        .filter(|m| m.kind == MarkerKind::Compile)
        .count() as u64;
    if let Some(first) = counted.first() {
        s.compiles_after_warmup = by_frame
            .range(first.index..)
            .flat_map(|(_, v)| v)
            .filter(|m| m.kind == MarkerKind::Compile)
            .count() as u64;
    }
    let mut times: Vec<f64> = counted.iter().map(|f| f64::from(f.s.dt_ms)).collect();
    s.counted_frames = times.len() as u64;
    s.counted_s = times.iter().sum::<f64>() / 1000.0;
    if !times.is_empty() {
        let mut d2 = 0.0;
        for w in times.windows(2) {
            d2 += (w[1] - w[0]).powi(2);
        }
        s.jitter_ms = (d2 / (times.len() - 1).max(1) as f64).sqrt();
        times.sort_by(f64::total_cmp);
        s.p50_ms = percentile(&times, 0.50);
        s.p95_ms = percentile(&times, 0.95);
        s.p99_ms = percentile(&times, 0.99);
        s.max_ms = times[times.len() - 1];
        s.low1_fps = low1_fps(&times);
        s.mean_fps = if s.counted_s > 0.0 {
            times.len() as f64 / s.counted_s
        } else {
            0.0
        };
        s.p99_over_p50 = if s.p50_ms > 0.0 {
            s.p99_ms / s.p50_ms
        } else {
            0.0
        };
    }
    // A hitch: twice the target period, or twice the median on a software
    // rasteriser (its frames are all slower than any target).
    s.hitch_ms = if opts.relative {
        HITCH_FACTOR * s.p50_ms
    } else {
        HITCH_FACTOR * opts.period_ms()
    };
    let causes_of = |index: u64| -> Vec<&Marker> {
        by_frame
            .range(index.saturating_sub(1)..=index)
            .flat_map(|(_, v)| v.iter().copied())
            .filter(|m| m.kind.is_cause())
            .collect()
    };
    let mut hitches: Vec<Hitch> = Vec::new();
    for f in &counted {
        let ms = f64::from(f.s.dt_ms);
        // Streaming work of the frame.
        let stream = f64::from(f.s.stream_ms);
        if !f.s.stream_urgent && stream > f64::from(opts.budget_ms) {
            if f.s.stream_jobs > 1 {
                s.stream_over_budget += 1;
            } else {
                s.stream_over_alone += 1;
            }
        }
        if !f.s.stream_urgent {
            s.stream_max_ms = s.stream_max_ms.max(stream);
        }
        if s.hitch_ms <= 0.0 || ms <= s.hitch_ms {
            continue;
        }
        let ms_causes = causes_of(f.index);
        let mut names: Vec<String> = ms_causes
            .iter()
            .map(|m| m.kind.name().to_string())
            .collect();
        names.sort();
        names.dedup();
        s.hitches += 1;
        if names.is_empty() {
            s.unexplained += 1;
            *s.causes.entry("unexplained".into()).or_default() += 1;
        }
        for n in &names {
            *s.causes.entry(n.clone()).or_default() += 1;
        }
        if ms > BIG_HITCH_MS {
            if ms_causes.iter().any(|m| m.kind.excuses_big_hitch()) {
                s.big_hitches_excused += 1;
            } else {
                s.big_hitches += 1;
            }
        }
        hitches.push(Hitch {
            frame: f.index,
            t_s: f.t_s,
            ms,
            causes: names,
        });
    }
    if s.counted_s > 0.0 {
        s.hitches_per_min = s.hitches as f64 / (s.counted_s / 60.0);
    }
    hitches.sort_by(|a, b| b.ms.total_cmp(&a.ms));
    hitches.truncate(WORST_LISTED);
    s.worst = hitches;
    s.render = render_stats(counted.iter().copied());
    s.uploads = upload_summary(&counted);
    // Drift: a long ride's last five minutes against its minutes 1 – 5
    // (the mean of the whole minutes' p50).
    let own;
    let minutes = match minutes {
        Some(m) => m,
        None => {
            own = minute_p50s(&frames);
            &own
        }
    };
    if minutes.len() as f64 * 60.0 >= DRIFT_MIN_S {
        let mean = |m: &[f64]| m.iter().sum::<f64>() / m.len().max(1) as f64;
        let early = mean(&minutes[1..5]);
        let late = mean(&minutes[minutes.len() - 5..]);
        if early > 0.0 {
            s.drift = Some(late / early);
        }
    }
    let memory: Vec<MemorySample> = memory.into_iter().collect();
    let max_of = |f: fn(&MemorySample) -> Option<f64>| memory.iter().filter_map(f).reduce(f64::max);
    s.ram_max_mb = max_of(|m| m.ram_mb);
    s.vram_max_mb = max_of(|m| m.vram_mb);
    if let Some(last) = memory.last()
        && last.t_s - memory[0].t_s >= MEMORY_FLAT_S
    {
        let from = last.t_s - MEMORY_FLAT_S;
        let growth = |f: fn(&MemorySample) -> Option<f64>| {
            let at_start = memory.iter().rev().filter(|m| m.t_s <= from).find_map(f)?;
            let tail_min = memory
                .iter()
                .filter(|m| m.t_s >= from)
                .filter_map(f)
                .reduce(f64::min)?;
            let end = f(last)?;
            // Growth that stays: the end against the smaller of the start
            // and the window's minimum (a dip is no growth).
            Some(end - at_start.min(tail_min))
        };
        s.ram_growth_mb = growth(|m| m.ram_mb);
        s.vram_growth_mb = growth(|m| m.vram_mb);
    }
    s
}

/// The p50 frame time of each whole minute of `frames` (ms).
pub fn minute_p50s(frames: &[Frame]) -> Vec<f64> {
    let mut by: BTreeMap<u64, Vec<f64>> = BTreeMap::new();
    for f in frames {
        by.entry((f.t_s / 60.0).floor() as u64)
            .or_default()
            .push(f64::from(f.s.dt_ms));
    }
    let last = frames.last().map_or(0, |f| (f.t_s / 60.0).floor() as u64);
    by.into_iter()
        .filter(|(m, _)| *m < last)
        .map(|(_, mut t)| {
            t.sort_by(f64::total_cmp);
            percentile(&t, 0.5)
        })
        .collect()
}

/// One rule applied.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    pub pass: bool,
    pub value: f64,
    pub limit: f64,
    pub unit: String,
}

impl Check {
    fn new(name: &str, value: f64, limit: f64, unit: &str, pass: bool) -> Self {
        Self {
            name: name.into(),
            pass,
            value,
            limit,
            unit: unit.into(),
        }
    }

    /// "median 16.9 ms ≤ 17.5 ms: ok".
    pub fn line(&self) -> String {
        format!(
            "{}: {:.2} {} (limit {:.2}) {}",
            self.name,
            self.value,
            self.unit,
            self.limit,
            if self.pass { "ok" } else { "FAIL" }
        )
    }
}

/// The frame-rate rules (11.4.2 *Pass / fail rules (Frame rate)*): the
/// absolute ones only with a real GPU (`!opts.relative`).
pub fn checks(s: &Summary, opts: &SummaryOptions) -> Vec<Check> {
    let mut out = Vec::new();
    let period = opts.period_ms();
    if s.counted_frames == 0 {
        out.push(Check::new(
            "frames after the warm-up",
            0.0,
            1.0,
            "frames",
            false,
        ));
        return out;
    }
    if !opts.relative {
        let limit = MEDIAN_FACTOR * period;
        out.push(Check::new(
            "median frame time",
            s.p50_ms,
            limit,
            "ms",
            s.p50_ms <= limit,
        ));
        let limit = P99_FACTOR * period;
        out.push(Check::new(
            "p99 frame time",
            s.p99_ms,
            limit,
            "ms",
            s.p99_ms <= limit,
        ));
        out.push(Check::new(
            "hitches a minute",
            s.hitches_per_min,
            HITCHES_PER_MIN,
            "/min",
            s.hitches_per_min <= HITCHES_PER_MIN,
        ));
        out.push(Check::new(
            "big hitches (> 100 ms)",
            s.big_hitches as f64,
            0.0,
            "",
            s.big_hitches == 0,
        ));
    }
    out.push(Check::new(
        "pipeline compiles after the warm-up",
        s.compiles_after_warmup as f64,
        0.0,
        "",
        s.compiles_after_warmup == 0,
    ));
    out.push(Check::new(
        "frames over the streaming budget with more than one job",
        s.stream_over_budget as f64,
        0.0,
        "",
        s.stream_over_budget == 0,
    ));
    let allowed = (UNEXPLAINED_PER_5_MIN * (s.counted_s / 300.0).ceil()).max(UNEXPLAINED_PER_5_MIN);
    out.push(Check::new(
        "unexplained hitches",
        s.unexplained as f64,
        allowed,
        "",
        s.unexplained as f64 <= allowed,
    ));
    if let Some(d) = s.drift {
        out.push(Check::new(
            "soak drift (p50 last 5 min / min 1-5)",
            d,
            DRIFT_FACTOR,
            "x",
            d <= DRIFT_FACTOR,
        ));
    }
    if let Some(r) = s.ram_max_mb {
        out.push(Check::new(
            "RAM",
            r,
            RAM_BUDGET_MB,
            "MB",
            r <= RAM_BUDGET_MB,
        ));
    }
    if let Some(v) = s.vram_max_mb {
        out.push(Check::new(
            "VRAM",
            v,
            VRAM_BUDGET_MB,
            "MB",
            v <= VRAM_BUDGET_MB,
        ));
    }
    if let Some(g) = s.ram_growth_mb {
        out.push(Check::new(
            "RAM growth (last 15 min)",
            g,
            MEMORY_GROWTH_MB,
            "MB",
            g <= MEMORY_GROWTH_MB,
        ));
    }
    if let Some(g) = s.vram_growth_mb {
        out.push(Check::new(
            "VRAM growth (last 15 min)",
            g,
            MEMORY_GROWTH_MB,
            "MB",
            g <= MEMORY_GROWTH_MB,
        ));
    }
    if let Some(vr) = s.vr.filter(|v| v.frames > 0) {
        let share = vr.missed as f64 / vr.frames as f64;
        out.push(Check::new(
            "VR missed headset frames",
            share * 100.0,
            VR_MISSED_SHARE * 100.0,
            "%",
            share <= VR_MISSED_SHARE,
        ));
        if vr.period_ms > 0.0 {
            let limit = 2.0 * vr.period_ms;
            out.push(Check::new(
                "VR slowest frame",
                vr.max_ms,
                limit,
                "ms",
                vr.max_ms <= limit,
            ));
        }
    }
    out
}

/// PASS when every check passes.
pub fn verdict(checks: &[Check]) -> &'static str {
    if checks.iter().all(|c| c.pass) {
        "PASS"
    } else {
        "FAIL"
    }
}

/// What a recording ran on (the head of `perf.json`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PerfMeta {
    /// `desktop`, `kiosk`, `webgpu`, `webgl2`, `phone`, `vr-72hz`.
    pub app: String,
    pub target_fps: f64,
    /// `real`, `software` (lavapipe, llvmpipe, SwiftShader) or `unknown`.
    pub gpu: String,
    pub adapter: String,
    pub preset: String,
    pub window: String,
    pub build: String,
}

/// Whether an adapter is a software rasteriser (lavapipe, llvmpipe,
/// SwiftShader, WARP): only the relative rules count there.
pub fn is_software_adapter(name: &str, device_type_cpu: bool) -> bool {
    let n = name.to_lowercase();
    device_type_cpu
        || [
            "llvmpipe",
            "lavapipe",
            "swiftshader",
            "softpipe",
            "microsoft basic render",
        ]
        .iter()
        .any(|s| n.contains(s))
}

/// `perf.json`: the head, the summary, the checks and the verdict.
pub fn perf_json(meta: &PerfMeta, opts: &SummaryOptions, s: &Summary) -> serde_json::Value {
    let checks = checks(s, opts);
    serde_json::json!({
        "schema": 1,
        "meta": meta,
        "options": opts,
        "summary": s,
        "checks": checks,
        "verdict": verdict(&checks),
    })
}

/// `frames.json`'s frame columns: the recorder's, then the render
/// counters' (`counted` and [`RENDER_COUNTED`], then [`RENDER_ALWAYS`]),
/// then the load's ([`LOAD_COLUMNS`]).
pub const FRAME_COLUMNS: [&str; 36] = [
    "index",
    "t_s",
    "dt_ms",
    "game_ms",
    "quality",
    "view_km",
    "riders",
    "stream_ms",
    "stream_jobs",
    "stream_urgent",
    "counted",
    "tris_main",
    "tris_shadow",
    "meshes_main",
    "meshes_shadow",
    "plants_near",
    "plants_far",
    "plants_close",
    "calls_main",
    "calls_shadow",
    "calls_other",
    "draws_main",
    "draws_shadow",
    "draws_other",
    "gpu_mb",
    "main_ms",
    "prepare_ms",
    "passes_ms",
    "alloc_ms",
    "meshes_up",
    "mesh_mb",
    "image_mb",
    "slab_mb",
    "slab_copied_mb",
    "entities",
    "materials",
];

/// `frames.json`: every frame and marker kept (columns named once).
pub fn frames_json(rec: &Recorder) -> serde_json::Value {
    let frames: Vec<serde_json::Value> = rec
        .frames()
        .map(|f| {
            let mut row = serde_json::json!([
                f.index,
                (f.t_s * 1000.0).round() / 1000.0,
                round2(f.s.dt_ms),
                round2(f.s.game_ms),
                f.s.quality,
                round2(f.s.view_km),
                f.s.riders,
                round2(f.s.stream_ms),
                f.s.stream_jobs,
                f.s.stream_urgent,
                f.s.render.counted,
                f.s.render.tris_main,
                f.s.render.tris_shadow,
                f.s.render.meshes_main,
                f.s.render.meshes_shadow,
                f.s.render.plants_near,
                f.s.render.plants_far,
                f.s.render.plants_close,
                f.s.render.calls_main,
                f.s.render.calls_shadow,
                f.s.render.calls_other,
                f.s.render.draws_main,
                f.s.render.draws_shadow,
                f.s.render.draws_other,
                round2(f.s.render.gpu_mb),
            ]);
            if let Some(row) = row.as_array_mut() {
                row.extend(f.s.load.0.iter().map(|&v| round2(v).into()));
            }
            row
        })
        .collect();
    let markers: Vec<serde_json::Value> = rec
        .markers()
        .map(|m| {
            serde_json::json!([
                m.frame,
                m.kind.name(),
                round2(m.ms),
                m.value,
                m.urgent,
                m.label.as_deref().unwrap_or(""),
            ])
        })
        .collect();
    let memory: Vec<&MemorySample> = rec.memory_samples().collect();
    serde_json::json!({
        "schema": 1,
        "frame_columns": &FRAME_COLUMNS[..],
        "marker_columns": ["frame", "kind", "ms", "value", "urgent", "label"],
        "frames": frames,
        "markers": markers,
        "memory": memory,
        "gpu": gpu::gpu_json(&rec.gpu),
        "dropped": rec.dropped,
    })
}

fn round2(v: f32) -> f64 {
    (f64::from(v) * 100.0).round() / 100.0
}

/// Reads a `frames.json` back (tests, re-summarising a run with other
/// options).
pub fn read_frames_json(
    v: &serde_json::Value,
) -> Option<(Vec<Frame>, Vec<Marker>, Vec<MemorySample>)> {
    let f = |a: &serde_json::Value, i: usize| {
        a.get(i).and_then(serde_json::Value::as_f64).unwrap_or(0.0)
    };
    let frames = v
        .get("frames")?
        .as_array()?
        .iter()
        .map(|a| Frame {
            index: f(a, 0) as u64,
            t_s: f(a, 1),
            s: FrameSample {
                dt_ms: f(a, 2) as f32,
                game_ms: f(a, 3) as f32,
                quality: f(a, 4) as u8,
                view_km: f(a, 5) as f32,
                riders: f(a, 6) as u16,
                stream_ms: f(a, 7) as f32,
                stream_jobs: f(a, 8) as u16,
                stream_urgent: a
                    .get(9)
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                // The render counters (older files have none).
                render: {
                    let mut r = RenderSample {
                        counted: a
                            .get(10)
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(false),
                        ..RenderSample::default()
                    };
                    for (i, name) in FRAME_COLUMNS.iter().enumerate().skip(11) {
                        r.set(name, f(a, i));
                    }
                    r
                },
                load: LoadSample(std::array::from_fn(|i| {
                    f(a, FRAME_COLUMNS.len() - LOAD_COLUMNS.len() + i) as f32
                })),
            },
        })
        .collect();
    let markers = v
        .get("markers")?
        .as_array()?
        .iter()
        .filter_map(|a| {
            let name = a.get(1)?.as_str()?;
            let kind = MarkerKind::ALL.into_iter().find(|k| k.name() == name)?;
            let label = a
                .get(5)
                .and_then(serde_json::Value::as_str)
                .filter(|s| !s.is_empty());
            Some(Marker {
                frame: f(a, 0) as u64,
                kind,
                ms: f(a, 2) as f32,
                value: f(a, 3) as f32,
                urgent: a
                    .get(4)
                    .and_then(serde_json::Value::as_bool)
                    .unwrap_or(false),
                label: label.map(Into::into),
            })
        })
        .collect();
    let memory = v
        .get("memory")
        .and_then(|m| serde_json::from_value(m.clone()).ok())
        .unwrap_or_default();
    Some((frames, markers, memory))
}

/// The console's `perf summary` and the report's head: a few lines.
pub fn summary_text(meta: &PerfMeta, opts: &SummaryOptions, s: &Summary) -> String {
    let checks = checks(s, opts);
    let mut lines = vec![
        format!(
            "{} at {:.0} fps target ({} GPU{}): {} frames in {:.0} s, {} counted after {:.0} s",
            meta.app,
            opts.target_fps,
            meta.gpu,
            if opts.relative {
                ", relative rules"
            } else {
                ""
            },
            s.frames,
            s.seconds,
            s.counted_frames,
            opts.warmup_s
        ),
        format!(
            "frame time p50 {:.1} / p95 {:.1} / p99 {:.1} / max {:.1} ms; {:.1} fps, 1 % low {:.1} fps; jitter {:.2} ms",
            s.p50_ms, s.p95_ms, s.p99_ms, s.max_ms, s.mean_fps, s.low1_fps, s.jitter_ms
        ),
        format!(
            "hitches (> {:.1} ms) {} ({:.2}/min), big {} (+{} at a jump), unexplained {}; compiles {} ({} after the warm-up); streaming max {:.1} ms",
            s.hitch_ms,
            s.hitches,
            s.hitches_per_min,
            s.big_hitches,
            s.big_hitches_excused,
            s.unexplained,
            s.compiles,
            s.compiles_after_warmup,
            s.stream_max_ms
        ),
    ];
    if !s.causes.is_empty() {
        let c: Vec<String> = s.causes.iter().map(|(k, v)| format!("{k} {v}")).collect();
        lines.push(format!("causes: {}", c.join(", ")));
    }
    if let Some(r) = render_line(&s.render) {
        lines.push(format!("render (p50): {r}"));
    }
    if let Some(g) = s.gpu_times.as_ref().filter(|g| g.status != "not asked") {
        lines.push(g.line());
    }
    for c in checks.iter().filter(|c| !c.pass) {
        lines.push(c.line());
    }
    lines.push(format!("verdict: {}", verdict(&checks)));
    lines.join("\n")
}

/// A UTC time as `20261203-011700` (file names; no time-zone data).
pub fn utc_stamp(unix_s: i64) -> String {
    let days = unix_s.div_euclid(86_400);
    let secs = unix_s.rem_euclid(86_400);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}{m:02}{d:02}-{:02}{:02}{:02}",
        secs / 3600,
        secs / 60 % 60,
        secs % 60
    )
}

/// The performance graph's text, one kind of number a line, so the lines
/// stay where they are while the numbers change and each fits the graph's
/// width (`ocw_render::perf_graph::GRAPH_CHARS`): the frame times; the
/// hitches; with the render counters ([`render_line`]) the triangles, the
/// draws with the GPU memory, and the plants.
pub fn graph_text(s: &Summary) -> String {
    let c = render_parts(&s.render, true);
    let draws: Vec<String> = [c.draws, c.gpu].into_iter().flatten().collect();
    [
        Some(format!(
            "p50 {:.1} ms  p99 {:.1} ms  1% low {:.0} fps",
            s.p50_ms, s.p99_ms, s.low1_fps
        )),
        Some(format!("hitches {:.1}/min", s.hitches_per_min)),
        c.tris,
        (!draws.is_empty()).then(|| draws.join("  ")),
        c.plants,
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n")
}

/// A count in short (`1.23 M`, `45.6 k`, `789`).
pub fn short_count(v: f64) -> String {
    if v >= 1e6 {
        format!("{:.2} M", v / 1e6)
    } else if v >= 1e4 {
        format!("{:.1} k", v / 1e3)
    } else {
        format!("{v:.0}")
    }
}

/// The render counters' medians in words, by kind (`None`: not taken).
#[derive(Default)]
struct RenderParts {
    tris: Option<String>,
    draws: Option<String>,
    plants: Option<String>,
    meshes: Option<String>,
    gpu: Option<String>,
}

/// `short`: the graph's compact form, without the draw calls.
fn render_parts(r: &BTreeMap<String, CounterStat>, short: bool) -> RenderParts {
    let p = |k: &str| r.get(k).map(|c| c.p50);
    RenderParts {
        tris: p("tris_main")
            .zip(p("tris_shadow"))
            .map(|(m, sh)| format!("tris {} / {} sh", short_count(m), short_count(sh))),
        draws: p("draws_main").zip(p("draws_shadow")).map(|(m, sh)| {
            let calls = match (p("calls_main"), p("calls_shadow")) {
                (Some(cm), Some(cs)) if !short => format!(" ({cm:.0} / {cs:.0} calls)"),
                _ => String::new(),
            };
            format!("draws {m:.0} / {sh:.0} sh{calls}")
        }),
        plants: p("plants_near").zip(p("plants_far")).map(|(n, f)| {
            format!(
                "plants {} near {} far {} close",
                short_count(n),
                short_count(f),
                short_count(p("plants_close").unwrap_or(0.0))
            )
        }),
        meshes: p("meshes_main")
            .zip(p("meshes_shadow"))
            .map(|(m, sh)| format!("meshes {m:.0} / {sh:.0} sh")),
        gpu: p("gpu_mb").map(|g| format!("GPU {g:.0} MB")),
    }
}

/// The render counters' medians in a line (`None`: none taken):
/// triangles and draws of the main view / the shadow maps, the plants by
/// level, the meshes, the GPU memory.
pub fn render_line(r: &BTreeMap<String, CounterStat>) -> Option<String> {
    let c = render_parts(r, false);
    let parts: Vec<String> = [c.tris, c.draws, c.plants, c.meshes, c.gpu]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join("  "))
}

#[cfg(test)]
#[path = "perf/tests.rs"]
mod tests;
