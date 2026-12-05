//! The streaming work's time budget per frame (spec 11.4.2 S4): the
//! main-thread part of world streaming – a package tile uploaded, ground
//! detail or the far terrain taken from the task pool, vegetation, mesh
//! and texture uploads – shares one budget of milliseconds a frame
//! ([`DESKTOP_BUDGET_MS`], [`BROWSER_BUDGET_MS`]) instead of only counts
//! (one tile a frame). Pure (no Bevy types but the resource derive), so
//! it is tested on fake costs.
//!
//! The rules ([`FrameBudget::allows`]):
//!
//! - a job is taken while its estimated cost fits what is left of the
//!   frame's budget;
//! - the first job of a frame is always taken, even one estimated over
//!   the whole budget (a tile can cost more than 4 ms; it then runs
//!   alone in its frame, marked *over budget*);
//! - **urgent** jobs (the tiles under the rider after a jump, spec 4.7)
//!   are always taken: only such frames may exceed the budget with more
//!   than one job;
//! - a kind refused [`STARVE_FRAMES`] frames in a row gets the next
//!   frame to itself (the others wait until it ran), so no kind waits
//!   for ever behind another and the budget still holds;
//! - a non-urgent tile at most once a frame (the memory rule of
//!   `package`: built tiles hold their meshes until uploaded).
//!
//! The estimate of each kind follows its measured cost
//! ([`FrameBudget::spent`], an exponential average). Every job taken is
//! a [`StreamMarker`] in a bounded log, and every frame a
//! [`StreamFrame`]: the frame-time recorder of S5 reads them as the
//! hitch causes *tile built*, *ground detail / far terrain taken*,
//! *upload*.

use std::collections::VecDeque;

/// The streaming budget a frame on the desktop (ms).
pub const DESKTOP_BUDGET_MS: f32 = 4.0;
/// … and in the browser (ms; one thread does everything there).
pub const BROWSER_BUDGET_MS: f32 = 6.0;
/// A kind refused this many frames in a row is taken next.
pub const STARVE_FRAMES: u32 = 8;
/// Markers and frames kept in the log (some seconds at 60 fps).
pub const LOG_MARKERS: usize = 1024;
pub const LOG_FRAMES: usize = 600;
/// Weight of a new measurement in a kind's estimate.
const EWMA: f32 = 0.25;

/// What kind of streaming work a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum StreamKind {
    /// A package tile's meshes put into the world (`package`).
    Tile,
    /// A ground-detail chunk's meshes taken from the task pool.
    GroundDetail,
    /// The far terrain taken from the task pool.
    FarTerrain,
    /// A vegetation block taken.
    Vegetation,
    /// A large mesh or texture upload.
    Upload,
}

impl StreamKind {
    pub const ALL: [StreamKind; 5] = [
        Self::Tile,
        Self::GroundDetail,
        Self::FarTerrain,
        Self::Vegetation,
        Self::Upload,
    ];

    fn index(self) -> usize {
        self as usize
    }

    /// The first guess of a job's cost before one was measured (ms).
    pub fn default_cost_ms(self) -> f32 {
        match self {
            Self::Tile => 6.0,
            Self::GroundDetail => 1.5,
            Self::FarTerrain => 8.0,
            Self::Vegetation => 1.0,
            Self::Upload => 1.0,
        }
    }

    /// At most this many non-urgent jobs of the kind a frame.
    fn per_frame(self) -> u32 {
        match self {
            Self::Tile => 1,
            _ => u32::MAX,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Tile => "tile",
            Self::GroundDetail => "ground detail",
            Self::FarTerrain => "far terrain",
            Self::Vegetation => "vegetation",
            Self::Upload => "upload",
        }
    }
}

/// One job taken (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct StreamMarker {
    pub frame: u64,
    pub kind: StreamKind,
    pub ms: f32,
    pub urgent: bool,
}

/// One frame's streaming work.
#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct StreamFrame {
    pub frame: u64,
    pub spent_ms: f32,
    pub jobs: u32,
    /// Urgent jobs in it (after a jump).
    pub urgent: u32,
    /// The budget was exceeded.
    pub over_budget: bool,
}

/// The budget and its log (a Bevy resource of the apps).
#[derive(bevy::prelude::Resource, Debug, Clone)]
pub struct FrameBudget {
    pub budget_ms: f32,
    estimates: [f32; StreamKind::ALL.len()],
    frame: StreamFrame,
    taken: [u32; StreamKind::ALL.len()],
    refused: [u32; StreamKind::ALL.len()],
    refused_now: [bool; StreamKind::ALL.len()],
    markers: VecDeque<StreamMarker>,
    frames: VecDeque<StreamFrame>,
}

impl Default for FrameBudget {
    fn default() -> Self {
        Self::new(if cfg!(target_arch = "wasm32") {
            BROWSER_BUDGET_MS
        } else {
            DESKTOP_BUDGET_MS
        })
    }
}

impl FrameBudget {
    pub fn new(budget_ms: f32) -> Self {
        Self {
            budget_ms,
            estimates: StreamKind::ALL.map(StreamKind::default_cost_ms),
            frame: StreamFrame::default(),
            taken: [0; StreamKind::ALL.len()],
            refused: [0; StreamKind::ALL.len()],
            refused_now: [false; StreamKind::ALL.len()],
            markers: VecDeque::with_capacity(LOG_MARKERS),
            frames: VecDeque::with_capacity(LOG_FRAMES),
        }
    }

    /// Starts a new frame (the app's `First`): the last one goes into the
    /// log, the starvation counters move on.
    pub fn begin_frame(&mut self) {
        let next = self.frame.frame + 1;
        if self.frames.len() == LOG_FRAMES {
            self.frames.pop_front();
        }
        self.frames.push_back(self.frame);
        for k in 0..self.refused.len() {
            self.refused[k] = if self.taken[k] > 0 || !self.refused_now[k] {
                // Taken, or nothing asked: not waiting.
                0
            } else {
                self.refused[k].saturating_add(1)
            };
        }
        self.frame = StreamFrame {
            frame: next,
            ..Default::default()
        };
        self.taken = [0; StreamKind::ALL.len()];
        self.refused_now = [false; StreamKind::ALL.len()];
    }

    /// The estimated cost of a job of `kind` (ms).
    pub fn estimate(&self, kind: StreamKind) -> f32 {
        self.estimates[kind.index()]
    }

    /// What is left of this frame's budget (ms, never negative).
    pub fn left_ms(&self) -> f32 {
        (self.budget_ms - self.frame.spent_ms).max(0.0)
    }

    /// May a job of `kind` run in this frame? (No side effect but the
    /// starvation count of a refusal; the job reports with [`Self::spent`].)
    pub fn allows(&mut self, kind: StreamKind, urgent: bool) -> bool {
        let k = kind.index();
        let starving = |i: usize| self.refused[i] >= STARVE_FRAMES && self.taken[i] == 0;
        // Another kind has waited too long: it gets the next empty frame,
        // nothing else runs before it.
        let other_starves = (0..self.refused.len()).any(|i| i != k && starving(i));
        let ok = urgent
            || (self.frame.jobs == 0 && (starving(k) || !other_starves))
            || (!other_starves
                && self.taken[k] < kind.per_frame()
                && self.estimates[k] <= self.left_ms() + 1e-6);
        if !ok {
            self.refused_now[k] = true;
        }
        ok
    }

    /// A job of `kind` ran for `ms`.
    pub fn spent(&mut self, kind: StreamKind, ms: f32, urgent: bool) {
        let k = kind.index();
        self.taken[k] += 1;
        self.refused[k] = 0;
        self.frame.spent_ms += ms;
        self.frame.jobs += 1;
        self.frame.urgent += u32::from(urgent);
        self.frame.over_budget = self.frame.spent_ms > self.budget_ms;
        if ms.is_finite() && ms >= 0.0 {
            self.estimates[k] += (ms - self.estimates[k]) * EWMA;
        }
        if self.markers.len() == LOG_MARKERS {
            self.markers.pop_front();
        }
        self.markers.push_back(StreamMarker {
            frame: self.frame.frame,
            kind,
            ms,
            urgent,
        });
    }

    /// The frame being filled.
    pub fn current(&self) -> StreamFrame {
        self.frame
    }

    /// The last frames, oldest first.
    pub fn frames(&self) -> impl Iterator<Item = &StreamFrame> {
        self.frames.iter()
    }

    /// The last markers, oldest first.
    pub fn markers(&self) -> impl DoubleEndedIterator<Item = &StreamMarker> {
        self.markers.iter()
    }
}

/// Starts each frame's budget.
pub fn begin_frame(mut budget: bevy::prelude::ResMut<FrameBudget>) {
    budget.begin_frame();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A queue of streaming jobs fed frame by frame, with fake costs.
    struct Sim {
        budget: FrameBudget,
        /// (kind, cost ms, urgent, frame queued)
        queue: VecDeque<(StreamKind, f32, bool, u64)>,
        frame: u64,
        /// Per frame: (spent ms, jobs, urgent jobs).
        log: Vec<(f32, u32, u32)>,
        longest_wait: u64,
    }

    impl Sim {
        fn new(budget_ms: f32) -> Self {
            Self {
                budget: FrameBudget::new(budget_ms),
                queue: VecDeque::new(),
                frame: 0,
                log: Vec::new(),
                longest_wait: 0,
            }
        }

        fn add(&mut self, kind: StreamKind, cost: f32, urgent: bool) {
            self.queue.push_back((kind, cost, urgent, self.frame));
        }

        /// One frame: each queued job in order asks the budget (urgent
        /// ones first, as `package` puts them at the front).
        fn frame(&mut self) {
            self.budget.begin_frame();
            self.frame += 1;
            let mut rest = VecDeque::new();
            let mut jobs: Vec<_> = self.queue.drain(..).collect();
            jobs.sort_by_key(|j| !j.2);
            for job @ (kind, cost, urgent, at) in jobs {
                if self.budget.allows(kind, urgent) {
                    self.budget.spent(kind, cost, urgent);
                    self.longest_wait = self.longest_wait.max(self.frame - at);
                } else {
                    rest.push_back(job);
                }
            }
            self.queue = rest;
            let f = self.budget.current();
            self.log.push((f.spent_ms, f.jobs, f.urgent));
        }

        /// The frames that broke the rule: over the budget with more than
        /// one job and no urgent one.
        fn broken(&self, budget: f32) -> Vec<(usize, (f32, u32, u32))> {
            self.log
                .iter()
                .copied()
                .enumerate()
                .filter(|(_, (ms, jobs, urgent))| *ms > budget + 1e-4 && *jobs > 1 && *urgent == 0)
                .collect()
        }
    }

    /// A teleport floods the queue: the 3 × 3 tiles under the rider are
    /// urgent and go at once (only that frame exceeds the budget), then
    /// the ring around them, their ground detail and the far terrain
    /// come at most one budget a frame.
    #[test]
    fn a_teleport_flood_keeps_the_budget_after_the_urgent_frame() {
        for budget in [DESKTOP_BUDGET_MS, BROWSER_BUDGET_MS] {
            let mut sim = Sim::new(budget);
            for _ in 0..9 {
                sim.add(StreamKind::Tile, 6.0, true);
            }
            for _ in 0..16 {
                sim.add(StreamKind::Tile, 6.0, false);
            }
            for _ in 0..200 {
                sim.add(StreamKind::GroundDetail, 1.5, false);
            }
            sim.add(StreamKind::FarTerrain, 8.0, false);
            for _ in 0..40 {
                sim.add(StreamKind::Vegetation, 1.0, false);
            }
            let mut frames = 0;
            while !sim.queue.is_empty() {
                sim.frame();
                frames += 1;
                assert!(frames < 1000, "the queue drains");
            }
            // The urgent frame: all nine tiles.
            assert_eq!(sim.log[0].2, 9, "{:?}", sim.log[0]);
            assert!(sim.log[0].0 >= 54.0);
            assert!(
                sim.broken(budget).is_empty(),
                "{budget}: {:?}",
                sim.broken(budget)
            );
            // No frame after it holds more than the budget or one job.
            for (ms, jobs, _) in &sim.log[1..] {
                assert!(*ms <= budget + 1e-4 || *jobs == 1, "{ms} {jobs}");
            }
            // Nothing starves: every job waited at most a few dozen frames
            // and the 16 tiles took at least 16 frames (one a frame).
            assert!(sim.longest_wait < 200, "{}", sim.longest_wait);
            assert!(frames >= 16);
        }
    }

    /// A fast descent: new jobs every frame (a tile row every 20 frames,
    /// ground detail patches, vegetation) for 30 s at 60 fps; the budget
    /// holds in every frame, the backlog stays bounded.
    #[test]
    fn a_fast_descent_holds_the_budget_every_frame() {
        let mut sim = Sim::new(DESKTOP_BUDGET_MS);
        let mut max_queue = 0;
        for f in 0..1800u32 {
            if f % 20 == 0 {
                for _ in 0..3 {
                    sim.add(StreamKind::Tile, 3.0, false);
                }
            }
            if f % 3 == 0 {
                sim.add(StreamKind::GroundDetail, 1.5, false);
            }
            if f % 10 == 0 {
                sim.add(StreamKind::Vegetation, 0.8, false);
            }
            if f == 900 {
                sim.add(StreamKind::FarTerrain, 8.0, false);
            }
            sim.frame();
            max_queue = max_queue.max(sim.queue.len());
        }
        assert!(sim.broken(DESKTOP_BUDGET_MS).is_empty());
        // The work per second (3 tiles / 20 frames · 3 ms, …) fits the budget,
        // so the queue never grows.
        assert!(max_queue < 20, "{max_queue}");
        assert!(sim.longest_wait < 30, "{}", sim.longest_wait);
        let over: Vec<_> = sim
            .log
            .iter()
            .filter(|(ms, _, _)| *ms > DESKTOP_BUDGET_MS)
            .collect();
        // Only the far terrain's frame is over (alone in its frame).
        assert_eq!(over.len(), 1, "{over:?}");
        assert_eq!(over[0].1, 1);
    }

    /// The estimates follow the measured costs: tiles that really take
    /// 1 ms are still one a frame (the memory rule), ground detail that
    /// takes 3 ms instead of 1.5 ms is taken one a frame, not two.
    #[test]
    fn estimates_follow_the_measured_costs() {
        let mut b = FrameBudget::new(DESKTOP_BUDGET_MS);
        for _ in 0..30 {
            b.begin_frame();
            assert!(b.allows(StreamKind::GroundDetail, false));
            b.spent(StreamKind::GroundDetail, 3.0, false);
        }
        assert!((b.estimate(StreamKind::GroundDetail) - 3.0).abs() < 0.01);
        b.begin_frame();
        assert!(b.allows(StreamKind::GroundDetail, false));
        b.spent(StreamKind::GroundDetail, 3.0, false);
        assert!(!b.allows(StreamKind::GroundDetail, false), "3 + 3 > 4 ms");
        assert!(b.allows(StreamKind::GroundDetail, true), "urgent always");
        for _ in 0..30 {
            b.begin_frame();
            b.spent(StreamKind::Tile, 1.0, false);
        }
        b.begin_frame();
        assert!(b.allows(StreamKind::Tile, false));
        b.spent(StreamKind::Tile, 1.0, false);
        assert!(!b.allows(StreamKind::Tile, false), "one tile a frame");
        assert!(b.allows(StreamKind::Vegetation, false));
    }

    /// A kind refused for [`STARVE_FRAMES`] frames goes next even when the
    /// budget is used up by another kind.
    #[test]
    fn no_kind_starves() {
        let mut b = FrameBudget::new(DESKTOP_BUDGET_MS);
        let mut waited = 0;
        loop {
            b.begin_frame();
            // Ground detail fills the budget every frame first.
            while b.allows(StreamKind::GroundDetail, false) {
                b.spent(StreamKind::GroundDetail, 1.5, false);
                if b.current().jobs > 10 {
                    break;
                }
            }
            if b.allows(StreamKind::FarTerrain, false) {
                b.spent(StreamKind::FarTerrain, 8.0, false);
                break;
            }
            waited += 1;
            assert!(waited < 20);
        }
        assert_eq!(waited, STARVE_FRAMES);
    }

    /// The log keeps markers and frames for the recorder, bounded.
    #[test]
    fn the_log_is_bounded_and_marks_each_job() {
        let mut b = FrameBudget::new(DESKTOP_BUDGET_MS);
        for i in 0..(LOG_FRAMES + 50) {
            b.begin_frame();
            b.spent(StreamKind::Tile, 2.0, i == 3);
            b.spent(StreamKind::Upload, 0.5, false);
        }
        assert_eq!(b.frames().count(), LOG_FRAMES);
        assert_eq!(b.markers().count(), LOG_MARKERS);
        let last = b.markers().last().unwrap();
        assert_eq!(last.kind, StreamKind::Upload);
        assert_eq!(last.frame, b.current().frame);
        assert!(b.frames().all(|f| f.jobs == 2 && !f.over_budget));
        let mut c = FrameBudget::new(DESKTOP_BUDGET_MS);
        c.begin_frame();
        c.spent(StreamKind::FarTerrain, 9.0, false);
        assert!(c.current().over_budget);
        assert_eq!(c.left_ms(), 0.0);
    }
}
