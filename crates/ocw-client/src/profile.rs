//! The frame profile (spec 14I *Profiling*): where a frame's time goes, as
//! a few lines of the log every [`REPORT_EVERY_S`] and a summary when the
//! VR session (or, on the desktop, the app) ends – made first for a headset
//! whose rider can only copy the page log, and the same in every app. This
//! module is the pure part: the frames ([`Frame`]), their aggregation into
//! the lines ([`Window`]), the long frames and their causes, the options
//! ([`Options`]) and the A/B sweep that turns parts of the scene off one
//! after the other ([`Sweep`]). Both apps measure with
//! `ocw_ui::profile`; in the browser `web/ocw-profile.js` counts the GL
//! draw calls and times the GPU.

use std::collections::BTreeMap;

use crate::perf::percentile;

/// A report this often (s).
pub const REPORT_EVERY_S: f64 = 10.0;
/// A frame is long above twice the window's median, and at least this (ms).
pub const LONG_FRAME_MS: f64 = 100.0;
/// The frames the session's summary keeps at most (the newest).
pub const SESSION_FRAMES: usize = 40_000;

/// The parts of a frame on the page's thread, in the order they run.
pub const PARTS: [&str; PART_COUNT] = [
    "input+sim+net",
    "fixed-step sim",
    "update (game systems)",
    "transforms+visibility+UI layout",
    "end of frame",
    "render extract",
    "render prepare (assets, specialize)",
    "render queue+sort",
    "render buffers+bind groups",
    "draw submission (with pipeline compiles)",
    "render cleanup",
    "copy into the XR layer",
];
pub const PART_COUNT: usize = 12;
/// Indices into [`PARTS`].
pub const SIM: usize = 0;
pub const FIXED: usize = 1;
pub const UPDATE: usize = 2;
pub const POST: usize = 3;
pub const LAST: usize = 4;
pub const EXTRACT: usize = 5;
pub const PREPARE: usize = 6;
pub const QUEUE: usize = 7;
pub const BUFFERS: usize = 8;
pub const SUBMIT: usize = 9;
pub const CLEANUP: usize = 10;
pub const XR_COPY: usize = 11;
/// The name of the rest of a frame.
pub const OUTSIDE: &str = "outside the app (GPU/display wait, browser or system, async tasks)";
/// [`EXTRACT`] where the renderer has a thread of its own: the main thread
/// waits there for it.
pub const EXTRACT_PIPELINED: &str = "wait for the render thread + render extract";

/// The parts that run on the renderer's own thread with pipelined
/// rendering (the desktop), beside the main thread's.
pub fn on_render_thread(part: usize) -> bool {
    (PREPARE..=CLEANUP).contains(&part)
}

/// One frame as measured.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Frame {
    /// From this frame's start to the next one's (ms).
    pub dt_ms: f32,
    /// The time per part (ms), [`PARTS`].
    pub parts: [f32; PART_COUNT],
    /// The renderer runs on a thread of its own: its parts
    /// ([`on_render_thread`]) run beside the main thread's and are not
    /// part of the frame's time.
    pub pipelined: bool,
    /// Of the update: tile loading and mesh building (the streaming
    /// budget's jobs).
    pub stream_ms: f32,
    /// Pipelines compiled in the frame and their time.
    pub compiles: u32,
    pub compile_ms: f32,
    pub slowest_compile: Option<(String, f32)>,
    /// What the frame-time recorder marked in it (tile, upload, …).
    pub causes: Vec<String>,
    /// GL draw calls and triangles of the frame (0: not counted).
    pub draws: u32,
    pub tris: u64,
}

impl Frame {
    /// The main (in the browser: the page's) thread's time in the app (ms).
    pub fn busy_ms(&self) -> f32 {
        self.parts
            .iter()
            .enumerate()
            .filter(|(i, _)| !(self.pipelined && on_render_thread(*i)))
            .map(|(_, ms)| ms)
            .sum()
    }

    /// The rest of the frame (ms).
    pub fn outside_ms(&self) -> f32 {
        (self.dt_ms - self.busy_ms()).max(0.0)
    }

    /// Why a long frame was long: a pipeline compile, what the recorder
    /// marked, else the largest part.
    pub fn cause(&self, median_ms: f64) -> String {
        let over = (f64::from(self.dt_ms) - median_ms).max(1.0);
        if self.compiles > 0 && f64::from(self.compile_ms) >= 0.3 * over {
            return "pipeline compile".into();
        }
        if f64::from(self.stream_ms) >= 0.3 * over {
            return "tile loading / mesh building".into();
        }
        let mut best = (self.outside_ms(), OUTSIDE);
        for (ms, name) in self.parts.iter().zip(PARTS) {
            if *ms > best.0 {
                best = (*ms, name);
            }
        }
        match self.causes.first() {
            Some(c) => format!("{c}, in {}", best.1),
            None => format!("in {}", best.1),
        }
    }
}

/// What the GL layer counted over a window, per pass
/// (`window.ocwProfile.take()`).
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct GlWindow {
    /// Frames counted.
    pub frames: u32,
    pub passes: BTreeMap<String, GlPass>,
    pub gpu: GpuTimes,
}

#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct GlPass {
    pub draws: u64,
    pub tris: u64,
}

/// `EXT_disjoint_timer_query_webgl2`'s results.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize)]
#[serde(default)]
pub struct GpuTimes {
    pub supported: bool,
    /// Why not.
    pub why: String,
    /// Frames sampled.
    pub frames: u32,
    /// GPU time per pass over the sampled frames (ms).
    pub passes: BTreeMap<String, f64>,
}

/// The visible meshes of one category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub name: &'static str,
    /// Visible entities, distinct meshes among them (about the draw calls
    /// they need with instancing) and their triangles.
    pub entities: u64,
    pub meshes: u64,
    pub tris: u64,
}

/// The scene at the time of a report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scene {
    pub categories: Vec<Category>,
    pub entities: u64,
    pub ui_nodes: u64,
}

fn big(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.2} M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.0} k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

/// The frames of a stretch of time.
#[derive(Debug, Clone, Default)]
pub struct Window {
    frames: std::collections::VecDeque<Frame>,
    seconds: f64,
}

impl Window {
    pub fn push(&mut self, f: Frame) {
        self.seconds += f64::from(f.dt_ms) / 1000.0;
        if self.frames.len() == SESSION_FRAMES
            && let Some(old) = self.frames.pop_front()
        {
            self.seconds -= f64::from(old.dt_ms) / 1000.0;
        }
        self.frames.push_back(f);
    }

    pub fn len(&self) -> usize {
        self.frames.len()
    }

    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    pub fn seconds(&self) -> f64 {
        self.seconds
    }

    pub fn clear(&mut self) {
        self.frames.clear();
        self.seconds = 0.0;
    }

    fn sorted(&self, value: impl Fn(&Frame) -> f32) -> Vec<f64> {
        let mut v: Vec<f64> = self.frames.iter().map(|f| f64::from(value(f))).collect();
        v.sort_by(f64::total_cmp);
        v
    }

    fn pipelined(&self) -> bool {
        self.frames.iter().any(|f| f.pipelined)
    }

    fn mean_part(&self, i: usize) -> f64 {
        let n = self.frames.len().max(1) as f64;
        self.frames
            .iter()
            .map(|f| f64::from(f.parts[i]))
            .sum::<f64>()
            / n
    }

    /// The mean of each part of the main thread and of the rest (ms), the
    /// largest first. Without pipelined rendering that is every part.
    pub fn parts_by_cost(&self) -> Vec<(&'static str, f64)> {
        let n = self.frames.len().max(1) as f64;
        let pipelined = self.pipelined();
        let mut out: Vec<(&'static str, f64)> = (0..PART_COUNT)
            .filter(|i| !(pipelined && on_render_thread(*i)))
            .map(|i| {
                let name = if pipelined && i == EXTRACT {
                    EXTRACT_PIPELINED
                } else {
                    PARTS[i]
                };
                (name, self.mean_part(i))
            })
            .collect();
        let outside: f64 = self
            .frames
            .iter()
            .map(|f| f64::from(f.outside_ms()))
            .sum::<f64>();
        out.push((OUTSIDE, outside / n));
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    /// With pipelined rendering: the renderer's thread's parts (ms), the
    /// largest first; else empty.
    pub fn render_thread_by_cost(&self) -> Vec<(&'static str, f64)> {
        if !self.pipelined() {
            return Vec::new();
        }
        let mut out: Vec<(&'static str, f64)> = (0..PART_COUNT)
            .filter(|i| on_render_thread(*i))
            .map(|i| (PARTS[i], self.mean_part(i)))
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }

    /// Frame rate and frame time.
    pub fn frame_line(&self, title: &str) -> String {
        let t = self.sorted(|f| f.dt_ms);
        let busy = self.sorted(Frame::busy_ms);
        let fps = if self.seconds > 0.0 {
            self.frames.len() as f64 / self.seconds
        } else {
            0.0
        };
        format!(
            "prof {title}: {fps:.1} fps over {:.0} s ({} frames) | frame ms p50 {:.0} p95 {:.0} p99 {:.0} max {:.0} | of it in the app p50 {:.0} p95 {:.0}",
            self.seconds,
            self.frames.len(),
            percentile(&t, 0.50),
            percentile(&t, 0.95),
            percentile(&t, 0.99),
            t.last().copied().unwrap_or(0.0),
            percentile(&busy, 0.50),
            percentile(&busy, 0.95),
        )
    }

    /// The parts, the largest first; those under 0.05 ms left out.
    pub fn cpu_line(&self) -> String {
        let join = |parts: &[(&'static str, f64)]| {
            let total: f64 = parts.iter().map(|p| p.1).sum();
            parts
                .iter()
                .filter(|p| p.1 >= 0.05)
                .map(|(name, ms)| format!("{name} {ms:.1} ({:.0}%)", 100.0 * ms / total.max(0.001)))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        let mut list = join(&self.parts_by_cost());
        let render = self.render_thread_by_cost();
        if !render.is_empty() {
            let total: f64 = render.iter().map(|p| p.1).sum();
            list += &format!(
                " | render thread, beside it: {total:.1} = {}",
                join(&render)
            );
        }
        let n = self.frames.len().max(1) as f64;
        let stream: f64 = self
            .frames
            .iter()
            .map(|f| f64::from(f.stream_ms))
            .sum::<f64>()
            / n;
        format!(
            "prof cpu ms/frame: {list} | of the update, tile loading + mesh building {stream:.1}"
        )
    }

    /// Compiles and long frames with their causes.
    pub fn spikes_line(&self) -> String {
        let compiles: u32 = self.frames.iter().map(|f| f.compiles).sum();
        let compile_ms: f64 = self.frames.iter().map(|f| f64::from(f.compile_ms)).sum();
        let slowest = self
            .frames
            .iter()
            .filter_map(|f| f.slowest_compile.as_ref())
            .max_by(|a, b| a.1.total_cmp(&b.1));
        let mut line = format!(
            "prof pipelines compiled: {compiles} ({:.1} s)",
            compile_ms / 1000.0
        );
        if let Some((name, ms)) = slowest {
            line += &format!(", slowest {ms:.0} ms {name}");
        }
        let median = percentile(&self.sorted(|f| f.dt_ms), 0.5);
        let limit = (2.0 * median).max(LONG_FRAME_MS);
        // Cause → (count, worst ms).
        let mut causes: BTreeMap<String, (u32, f64)> = BTreeMap::new();
        for f in &self.frames {
            let ms = f64::from(f.dt_ms);
            if ms > limit {
                let c = causes.entry(f.cause(median)).or_default();
                c.0 += 1;
                c.1 = c.1.max(ms);
            }
        }
        let count: u32 = causes.values().map(|c| c.0).sum();
        line += &format!(" | long frames (> {limit:.0} ms): {count}");
        let mut by_count: Vec<_> = causes.into_iter().collect();
        by_count.sort_by(|a, b| b.1.1.total_cmp(&a.1.1));
        let list: Vec<String> = by_count
            .iter()
            .take(4)
            .map(|(c, (n, worst))| format!("{n}× {c} (worst {worst:.0} ms)"))
            .collect();
        if !list.is_empty() {
            line += &format!(" – {}", list.join("; "));
        }
        line
    }

    /// The report's lines.
    pub fn lines(&self, title: &str, gl: Option<&GlWindow>, scene: Option<&Scene>) -> Vec<String> {
        let mut out = vec![self.frame_line(title), self.cpu_line()];
        if let Some(gl) = gl {
            out.push(gpu_line(&gl.gpu));
            out.push(gl_line(gl));
        }
        if let Some(s) = scene {
            out.push(scene_line(s));
        }
        out.push(self.spikes_line());
        out
    }
}

/// The GPU time per pass, or that this browser cannot measure it.
pub fn gpu_line(g: &GpuTimes) -> String {
    if !g.supported {
        let why = if g.why.is_empty() {
            "no EXT_disjoint_timer_query_webgl2"
        } else {
            &g.why
        };
        return format!("prof gpu: not measurable here ({why})");
    }
    if g.frames == 0 {
        return "prof gpu: timer queries available, no result yet".into();
    }
    let n = f64::from(g.frames);
    let mut passes: Vec<(&String, f64)> = g.passes.iter().map(|(k, v)| (k, v / n)).collect();
    passes.sort_by(|a, b| b.1.total_cmp(&a.1));
    let total: f64 = passes.iter().map(|p| p.1).sum();
    let list: Vec<String> = passes
        .iter()
        .map(|(k, ms)| format!("{k} {ms:.1}"))
        .collect();
    format!(
        "prof gpu ms/frame: {total:.1} in all = {} ({} frames sampled)",
        list.join(" · "),
        g.frames
    )
}

/// Draw calls and triangles per pass.
pub fn gl_line(g: &GlWindow) -> String {
    if g.frames == 0 {
        return "prof gl: draw calls not counted (only the WebGL 2 browser build counts them; see the visible meshes)".into();
    }
    let n = u64::from(g.frames);
    let draws: u64 = g.passes.values().map(|p| p.draws).sum();
    let tris: u64 = g.passes.values().map(|p| p.tris).sum();
    let mut passes: Vec<_> = g.passes.iter().collect();
    passes.sort_by_key(|p| std::cmp::Reverse(p.1.tris));
    let list: Vec<String> = passes
        .iter()
        .map(|(k, p)| format!("{k} {} / {}", p.draws / n, big(p.tris / n)))
        .collect();
    format!(
        "prof gl per frame: {} draw calls, {} triangles | by pass (draws / triangles): {}",
        draws / n,
        big(tris / n),
        list.join(" · ")
    )
}

/// The visible meshes by category, the most triangles first.
pub fn scene_line(s: &Scene) -> String {
    let mut c: Vec<&Category> = s.categories.iter().filter(|c| c.entities > 0).collect();
    c.sort_by_key(|c| std::cmp::Reverse(c.tris));
    let list: Vec<String> = c
        .iter()
        .map(|c| {
            format!(
                "{} {} ent / {} meshes / {} tris",
                c.name,
                c.entities,
                c.meshes,
                big(c.tris)
            )
        })
        .collect();
    format!(
        "prof visible: {} | {} entities in all, {} UI nodes",
        list.join(" · "),
        s.entities,
        s.ui_nodes
    )
}

/// What is turned off.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Off {
    pub shadows: bool,
    pub plants: bool,
    pub buildings: bool,
    pub riders: bool,
    pub traffic: bool,
    pub far: bool,
    /// The render scale (`None`: as built).
    pub scale: Option<f32>,
}

/// The words of [`Off::set`].
pub const OFF_WORDS: [&str; 6] = ["shadows", "plants", "buildings", "riders", "traffic", "far"];

/// The render scales the page takes.
pub const SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.2..=1.0;

impl Off {
    /// Turns the part `word` off (or on again); `false`: no such part.
    pub fn set(&mut self, word: &str, off: bool) -> bool {
        match word {
            "shadows" => self.shadows = off,
            "plants" => self.plants = off,
            "buildings" => self.buildings = off,
            "riders" => self.riders = off,
            "traffic" => self.traffic = off,
            "far" => self.far = off,
            _ => return false,
        }
        true
    }

    /// Both: what either turns off, and the smaller scale.
    pub fn with(self, other: Off) -> Off {
        Off {
            shadows: self.shadows || other.shadows,
            plants: self.plants || other.plants,
            buildings: self.buildings || other.buildings,
            riders: self.riders || other.riders,
            traffic: self.traffic || other.traffic,
            far: self.far || other.far,
            scale: match (self.scale, other.scale) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            },
        }
    }

    /// "plants, buildings, render scale 0.5" or "nothing".
    pub fn describe(&self) -> String {
        let on = [
            self.shadows,
            self.plants,
            self.buildings,
            self.riders,
            self.traffic,
            self.far,
        ];
        let mut w: Vec<String> = OFF_WORDS
            .iter()
            .zip(on)
            .filter(|(_, on)| *on)
            .map(|(w, _)| (*w).to_string())
            .collect();
        if let Some(s) = self.scale {
            w.push(format!("render scale {s}"));
        }
        if w.is_empty() {
            "nothing".into()
        } else {
            w.join(", ")
        }
    }
}

/// Whether the profile is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Off,
    On,
    /// On, and the A/B sweep once.
    Sweep,
}

/// The page's options.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Options {
    /// `vrprofile=0|1|sweep` (`None`: the build's default – on in the VR
    /// build).
    pub mode: Option<Mode>,
    /// `noplants=1`, `nobuildings=1`, `noriders=1`, `notraffic=1`,
    /// `nofar=1`, `renderscale=0.5` (`noshadow=1` is the bisect switch).
    pub off: Off,
}

/// The keys [`Options::set`] reads.
pub const KEYS: [&str; 7] = [
    "vrprofile",
    "noplants",
    "nobuildings",
    "noriders",
    "notraffic",
    "nofar",
    "renderscale",
];

impl Options {
    /// One option of the address; `false`: a value it does not know.
    pub fn set(&mut self, key: &str, value: &str) -> bool {
        let value = value.trim();
        let flag = match value {
            "" | "1" | "on" | "true" | "yes" => Some(true),
            "0" | "off" | "false" | "no" => Some(false),
            _ => None,
        };
        match key {
            "vrprofile" => {
                self.mode = match (value, flag) {
                    ("sweep", _) => Some(Mode::Sweep),
                    (_, Some(true)) => Some(Mode::On),
                    (_, Some(false)) => Some(Mode::Off),
                    _ => return false,
                };
                true
            }
            "renderscale" => match value.parse::<f32>() {
                Ok(s) if SCALE_RANGE.contains(&s) => {
                    self.off.scale = Some(s);
                    true
                }
                _ => false,
            },
            k => match (k.strip_prefix("no"), flag) {
                (Some(word), Some(on)) => self.off.set(word, on),
                _ => false,
            },
        }
    }

    /// A list of parts to leave out, as a command line takes it:
    /// `plants,shadows,renderscale=0.5`.
    pub fn leave_out(&mut self, list: &str) -> Result<(), String> {
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            let known = match item.split_once('=') {
                Some(("renderscale", v)) => self.set("renderscale", v),
                Some(_) => false,
                None => self.off.set(item, true),
            };
            if !known {
                return Err(format!(
                    "{item}: expected {} or renderscale=0.2…1",
                    OFF_WORDS.join(", ")
                ));
            }
        }
        Ok(())
    }

    /// The mode, `vr_build` deciding when the address does not say.
    pub fn mode_in(&self, vr_build: bool) -> Mode {
        self.mode
            .unwrap_or(if vr_build { Mode::On } else { Mode::Off })
    }
}

/// A step settles at least this long (s) …
pub const SETTLE_S: f64 = 3.0;
/// … and until no pipeline compiled for this long, but at most this long.
pub const QUIET_S: f64 = 1.5;
pub const SETTLE_MAX_S: f64 = 20.0;
/// Then it measures this long (s) and at least this many frames.
pub const MEASURE_S: f64 = 6.0;
pub const MEASURE_FRAMES: usize = 20;

/// The sweep's steps: what each turns off.
pub fn sweep_steps() -> Vec<(&'static str, Off)> {
    let off = |f: fn(&mut Off)| {
        let mut o = Off::default();
        f(&mut o);
        o
    };
    vec![
        ("everything on", Off::default()),
        ("no shadows", off(|o| o.shadows = true)),
        ("no plants", off(|o| o.plants = true)),
        ("no buildings", off(|o| o.buildings = true)),
        (
            "no riders, no traffic",
            off(|o| {
                o.riders = true;
                o.traffic = true;
            }),
        ),
        ("no far terrain", off(|o| o.far = true)),
        ("render scale 0.5", off(|o| o.scale = Some(0.5))),
        (
            "all of these off",
            Off {
                shadows: true,
                plants: true,
                buildings: true,
                riders: true,
                traffic: true,
                far: true,
                scale: Some(0.5),
            },
        ),
        ("everything on again", Off::default()),
    ]
}

/// A step's result.
#[derive(Debug, Clone, PartialEq)]
pub struct SweepResult {
    pub name: &'static str,
    pub frames: usize,
    pub fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub busy_p50_ms: f64,
    pub submit_ms: f64,
    pub draws: u64,
    pub tris: u64,
}

/// What a frame did to the sweep.
#[derive(Debug, Clone, PartialEq)]
pub enum SweepEvent {
    None,
    /// The next step: turn this off (and the rest on).
    Next(&'static str, Off),
    /// All measured: the table.
    Done(Vec<String>),
}

/// The A/B sweep: each step turns something off, lets it settle (new
/// pipelines compile) and measures.
#[derive(Debug, Clone)]
pub struct Sweep {
    steps: Vec<(&'static str, Off)>,
    at: usize,
    in_step_s: f64,
    since_compile_s: f64,
    measured: Window,
    settled: bool,
    pub results: Vec<SweepResult>,
}

impl Sweep {
    /// The sweep; without `can_scale` (a headset's eye images and a
    /// full-screen window keep their size) the render scale stays: its
    /// step is left out and "all of these off" does not lower it.
    pub fn new(can_scale: bool) -> Self {
        let mut sweep = Self::default();
        if !can_scale {
            sweep
                .steps
                .retain(|(_, o)| o.scale.is_none() || Off { scale: None, ..*o } != Off::default());
            for (_, o) in &mut sweep.steps {
                o.scale = None;
            }
        }
        sweep
    }
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            steps: sweep_steps(),
            at: 0,
            in_step_s: 0.0,
            since_compile_s: 0.0,
            measured: Window::default(),
            settled: false,
            results: Vec::new(),
        }
    }
}

impl Sweep {
    /// The step now: its name and what it turns off.
    pub fn current(&self) -> Option<(&'static str, Off)> {
        self.steps.get(self.at).copied()
    }

    pub fn steps(&self) -> usize {
        self.steps.len()
    }

    pub fn frame(&mut self, f: &Frame) -> SweepEvent {
        let Some((name, _)) = self.current() else {
            return SweepEvent::None;
        };
        let dt = f64::from(f.dt_ms) / 1000.0;
        self.in_step_s += dt;
        self.since_compile_s = if f.compiles > 0 {
            0.0
        } else {
            self.since_compile_s + dt
        };
        if !self.settled {
            let quiet = self.since_compile_s >= QUIET_S;
            self.settled = (self.in_step_s >= SETTLE_S && quiet) || self.in_step_s >= SETTLE_MAX_S;
            return SweepEvent::None;
        }
        self.measured.push(f.clone());
        if self.measured.seconds() < MEASURE_S || self.measured.len() < MEASURE_FRAMES {
            return SweepEvent::None;
        }
        self.results.push(self.result(name));
        self.at += 1;
        self.in_step_s = 0.0;
        self.since_compile_s = 0.0;
        self.settled = false;
        self.measured.clear();
        match self.current() {
            Some((n, off)) => SweepEvent::Next(n, off),
            None => SweepEvent::Done(self.table()),
        }
    }

    fn result(&self, name: &'static str) -> SweepResult {
        let m = &self.measured;
        let t = m.sorted(|f| f.dt_ms);
        let busy = m.sorted(Frame::busy_ms);
        let n = m.len().max(1) as u64;
        SweepResult {
            name,
            frames: m.len(),
            fps: m.len() as f64 / m.seconds().max(0.001),
            p50_ms: percentile(&t, 0.5),
            p95_ms: percentile(&t, 0.95),
            busy_p50_ms: percentile(&busy, 0.5),
            submit_ms: m
                .frames
                .iter()
                .map(|f| f64::from(f.parts[SUBMIT]))
                .sum::<f64>()
                / n as f64,
            draws: m.frames.iter().map(|f| u64::from(f.draws)).sum::<u64>() / n,
            tris: m.frames.iter().map(|f| f.tris).sum::<u64>() / n,
        }
    }

    /// The results so far against the first step.
    pub fn table(&self) -> Vec<String> {
        let mut out = vec![format!(
            "prof sweep ({} of {} steps): step | fps | frame ms p50 / p95 | change of p50 | in the app p50 | draw submission | draw calls | triangles",
            self.results.len(),
            self.steps.len()
        )];
        let base = self.results.first().map_or(0.0, |r| r.p50_ms);
        // Not counted (the desktop): a dash.
        let count = |n: u64| if n == 0 { "–".to_string() } else { big(n) };
        for r in &self.results {
            let change = if base > 0.0 {
                format!("{:+.0}%", 100.0 * (r.p50_ms - base) / base)
            } else {
                "–".into()
            };
            out.push(format!(
                "prof sweep: {:<22} | {:5.1} | {:5.0} / {:5.0} | {change:>5} | {:5.0} | {:5.1} | {:5} | {}",
                r.name,
                r.fps,
                r.p50_ms,
                r.p95_ms,
                r.busy_p50_ms,
                r.submit_ms,
                count(r.draws),
                count(r.tris)
            ));
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(dt: f32, update: f32, submit: f32) -> Frame {
        let mut f = Frame {
            dt_ms: dt,
            draws: 100,
            tris: 50_000,
            ..Frame::default()
        };
        f.parts[UPDATE] = update;
        f.parts[SUBMIT] = submit;
        f
    }

    #[test]
    fn a_window_ranks_the_parts_and_keeps_the_rest() {
        let mut w = Window::default();
        for _ in 0..100 {
            w.push(frame(100.0, 10.0, 40.0));
        }
        let parts = w.parts_by_cost();
        assert_eq!(parts[0].0, OUTSIDE);
        assert!((parts[0].1 - 50.0).abs() < 1e-6);
        assert_eq!(parts[1], (PARTS[SUBMIT], 40.0));
        assert_eq!(parts[2], (PARTS[UPDATE], 10.0));
        let line = w.frame_line("VR");
        assert!(
            line.starts_with("prof VR: 10.0 fps over 10 s (100 frames)"),
            "{line}"
        );
        assert!(
            line.contains("p50 100 p95 100") && line.contains("in the app p50 50"),
            "{line}"
        );
        assert!(
            w.cpu_line()
                .contains("draw submission (with pipeline compiles) 40.0 (40%)")
        );
        let all = w.lines("VR", None, None);
        assert_eq!(all.len(), 3);
        assert!(all.iter().all(|l| l.starts_with("prof ")));
    }

    #[test]
    fn long_frames_name_their_cause() {
        let mut w = Window::default();
        for _ in 0..50 {
            w.push(frame(70.0, 20.0, 30.0));
        }
        let mut compile = frame(900.0, 20.0, 850.0);
        compile.compiles = 1;
        compile.compile_ms = 820.0;
        compile.slowest_compile = Some(("pbr_opaque_mesh_pipeline".into(), 820.0));
        w.push(compile);
        let mut tile = frame(400.0, 330.0, 30.0);
        tile.stream_ms = 300.0;
        w.push(tile);
        let mut upload = frame(300.0, 20.0, 250.0);
        upload.causes = vec!["upload".into()];
        w.push(upload);
        w.push(frame(500.0, 20.0, 30.0));
        let line = w.spikes_line();
        assert!(
            line.contains("pipelines compiled: 1 (0.8 s), slowest 820 ms pbr_opaque"),
            "{line}"
        );
        assert!(line.contains("long frames (> 140 ms): 4"), "{line}");
        assert!(
            line.contains("1× pipeline compile (worst 900 ms)"),
            "{line}"
        );
        assert!(
            line.contains("1× tile loading / mesh building (worst 400 ms)"),
            "{line}"
        );
        assert!(line.contains("1× upload, in draw submission"), "{line}");
        assert!(
            line.contains(&format!("1× in {OUTSIDE} (worst 500 ms)")),
            "{line}"
        );
    }

    #[test]
    fn the_gl_counts_come_from_the_page() {
        let g: GlWindow = serde_json::from_str(
            r#"{"frames":10,"passes":{"scene":{"draws":4000,"tris":12000000},"shadow":{"draws":1000,"tris":2000000}},
                "gpu":{"supported":true,"why":"","frames":2,"passes":{"scene":80.0,"shadow":20.0}}}"#,
        )
        .unwrap();
        assert_eq!(
            gl_line(&g),
            "prof gl per frame: 500 draw calls, 1.40 M triangles | by pass (draws / triangles): scene 400 / 1.20 M · shadow 100 / 200 k"
        );
        assert_eq!(
            gpu_line(&g.gpu),
            "prof gpu ms/frame: 50.0 in all = scene 40.0 · shadow 10.0 (2 frames sampled)"
        );
        let none: GlWindow = serde_json::from_str("{}").unwrap();
        assert!(
            gpu_line(&none.gpu)
                .contains("not measurable here (no EXT_disjoint_timer_query_webgl2)")
        );
        assert!(gl_line(&none).contains("not counted"));
    }

    #[test]
    fn the_scene_lists_the_most_triangles_first() {
        let s = Scene {
            categories: vec![
                Category {
                    name: "roads",
                    entities: 9,
                    meshes: 9,
                    tris: 20_000,
                },
                Category {
                    name: "plants",
                    entities: 200,
                    meshes: 40,
                    tris: 600_000,
                },
                Category {
                    name: "traffic",
                    entities: 0,
                    meshes: 0,
                    tris: 0,
                },
            ],
            entities: 5000,
            ui_nodes: 120,
        };
        assert_eq!(
            scene_line(&s),
            "prof visible: plants 200 ent / 40 meshes / 600 k tris · roads 9 ent / 9 meshes / 20 k tris | 5000 entities in all, 120 UI nodes"
        );
    }

    #[test]
    fn the_address_switches_the_profile_and_the_parts() {
        let mut o = Options::default();
        assert_eq!(o.mode_in(true), Mode::On);
        assert_eq!(o.mode_in(false), Mode::Off);
        assert!(o.set("vrprofile", "sweep"));
        assert_eq!(o.mode_in(false), Mode::Sweep);
        assert!(o.set("vrprofile", "0"));
        assert_eq!(o.mode_in(true), Mode::Off);
        for k in ["noplants", "nobuildings", "noriders", "notraffic", "nofar"] {
            assert!(KEYS.contains(&k));
            assert!(o.set(k, "1"), "{k}");
        }
        assert!(o.set("renderscale", "0.5"));
        assert_eq!(
            o.off.describe(),
            "plants, buildings, riders, traffic, far, render scale 0.5"
        );
        assert!(o.set("noplants", "0") && !o.off.plants);
        assert!(!o.set("renderscale", "9"));
        assert!(!o.set("vrprofile", "maybe"));
        assert!(!o.set("noplants", "maybe"));
        assert_eq!(Off::default().describe(), "nothing");
        let both = Off {
            plants: true,
            scale: Some(0.8),
            ..Off::default()
        }
        .with(Off {
            shadows: true,
            scale: Some(0.5),
            ..Off::default()
        });
        assert!(both.plants && both.shadows && both.scale == Some(0.5));
    }

    #[test]
    fn a_render_thread_runs_beside_the_main_thread() {
        let mut w = Window::default();
        for _ in 0..10 {
            let mut f = frame(20.0, 4.0, 15.0);
            f.parts[EXTRACT] = 12.0;
            f.pipelined = true;
            // The renderer's 15 ms are not added to the frame.
            assert_eq!(f.busy_ms(), 16.0);
            assert_eq!(f.outside_ms(), 4.0);
            w.push(f);
        }
        assert_eq!(w.parts_by_cost()[0], (EXTRACT_PIPELINED, 12.0));
        assert_eq!(w.render_thread_by_cost()[0], (PARTS[SUBMIT], 15.0));
        let line = w.cpu_line();
        assert!(
            line.contains("render thread, beside it: 15.0 = draw submission"),
            "{line}"
        );
    }

    #[test]
    fn a_command_line_leaves_parts_out() {
        let mut o = Options::default();
        o.leave_out("plants, shadows,renderscale=0.5").unwrap();
        assert_eq!(o.off.describe(), "shadows, plants, render scale 0.5");
        assert!(o.leave_out("clouds").unwrap_err().starts_with("clouds:"));
        assert!(o.leave_out("renderscale=7").is_err());
    }

    #[test]
    fn a_sweep_that_cannot_scale_leaves_the_scale_alone() {
        let all = Sweep::new(true);
        let fixed = Sweep::new(false);
        assert_eq!(fixed.steps(), all.steps() - 1);
        assert!(fixed.steps.iter().all(|(_, o)| o.scale.is_none()));
        assert!(fixed.steps.iter().all(|s| s.0 != "render scale 0.5"));
        assert!(fixed.steps.iter().any(|s| s.0 == "all of these off"));
    }

    #[test]
    fn the_sweep_settles_measures_and_makes_a_table() {
        let mut s = Sweep::default();
        let steps = s.steps();
        let mut names = Vec::new();
        let mut table = None;
        for _ in 0..100_000 {
            let Some((name, off)) = s.current() else {
                break;
            };
            // Without plants the frames are half as long.
            let f = frame(if off.plants { 50.0 } else { 100.0 }, 10.0, 20.0);
            match s.frame(&f) {
                SweepEvent::Next(n, _) => {
                    names.push(name);
                    assert_ne!(n, name);
                }
                SweepEvent::Done(t) => table = Some(t),
                SweepEvent::None => {}
            }
        }
        assert_eq!(names.len(), steps - 1);
        let table = table.expect("done");
        assert_eq!(table.len(), steps + 1);
        let plants = table.iter().find(|l| l.contains("no plants ")).unwrap();
        assert!(
            plants.contains("-50%") && plants.contains("20.0"),
            "{plants}"
        );
        assert!(table[1].contains("everything on") && table[1].contains("+0%"));
    }

    #[test]
    fn a_step_waits_for_the_compiles_to_stop() {
        let mut s = Sweep::default();
        let mut compiling = frame(100.0, 1.0, 1.0);
        compiling.compiles = 1;
        // Compiling on and on: only after SETTLE_MAX_S it measures anyway.
        let mut n = 0;
        while s.results.is_empty() {
            s.frame(&compiling);
            n += 1;
        }
        let seconds = n as f64 * 0.1;
        assert!(
            (SETTLE_MAX_S + MEASURE_S - 0.5..SETTLE_MAX_S + MEASURE_S + 1.0).contains(&seconds),
            "{seconds}"
        );
    }
}
