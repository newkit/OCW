//! The light grid (global illumination, stage GI2): probes around the
//! rider in two or three levels, each measuring the light from the sky and
//! from everything the sun lights, by rays through the light's geometry
//! ([`super::map`]).
//!
//! - **Levels:** the same number of probes each, 2 m, 8 m and 32 m apart.
//!   They follow the rider in steps of a cell; the arrays wrap round, so a
//!   step only touches the probes that are new, and these start with the
//!   light of the coarser level.
//! - **Work:** [`LightGrid::work`] measures the most urgent probes, as many
//!   as the caller's budget allows. At the start once all that are near
//!   something that can be seen, with few rays, from the coarse level to
//!   the fine; then those near the rider first, new ones before those that
//!   only lack a further bounce, the empty air last. With a small budget
//!   the outer probes keep the coarser level's light until the rider comes
//!   nearer. With nothing new it does nothing. When the light comes from
//!   elsewhere (the sun moved [`TURN_DEG`], clouds, wet or white land) or
//!   the geometry changed, the probes go round again. When the moon takes
//!   over from the sun or the sun from the moon, the one's part is forgotten
//!   and the other's comes in as it is measured.
//! - **Shown light:** [`LightGrid::blend`] moves what the graphics card
//!   gets ([`LightGrid::texels`]) towards what was measured, never faster
//!   than [`FASTEST`].
//! - **No threads, no clock:** the caller gives a number of probes and the
//!   time. Probes are measured in batches of [`BATCH`] that only read the
//!   grid ([`LightGrid::batch`], [`LightGrid::measure`],
//!   [`LightGrid::apply`]), so the result does not depend on how the work
//!   was cut or on how many threads did it.

use std::sync::Arc;

use glam::{IVec3, Vec3};

use super::columns::{Columns, SKIP, SKIPS, SolidKind};
use super::map::LightMap;
use super::probe::{Measured, Parts, Source, directions};
use super::texels::{Dirty, Layout, Patch, pack, unpack};
use super::trace::Lighting;

/// The size and the care of a grid.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridSpec {
    /// Distance of the probes per level (m), finest first.
    pub cells: &'static [f32],
    /// Probes along x, y, z.
    pub probes: [i32; 3],
    /// How many of the layers are below the rider.
    pub below: i32,
    /// Rays of a probe the first time, and from then on.
    pub first: u32,
    pub full: u32,
    /// How often a probe near something is measured at most: each round adds
    /// a bounce, and it goes on while the light still changes (tunnels and
    /// narrow yards need the most, open land two).
    pub rounds: u8,
    /// How far off a surface its light is read (cells): never from the
    /// probes behind it.
    pub lift: f32,
}

impl GridSpec {
    /// 3 levels of 48 × 16 × 48 probes: 96, 384 and 1,536 m wide.
    pub const DESKTOP: Self = Self {
        cells: &[2.0, 8.0, 32.0],
        probes: [48, 16, 48],
        below: 5,
        first: 64,
        full: 256,
        rounds: 10,
        lift: 0.5,
    };
    /// 2 levels of 32 × 12 × 32 probes: 64 and 256 m wide.
    pub const BROWSER: Self = Self {
        cells: &[2.0, 8.0],
        probes: [32, 12, 32],
        below: 4,
        first: 32,
        full: 128,
        rounds: 10,
        lift: 0.5,
    };

    /// How far a level reaches below and above the rider, in its cells, where
    /// ever its window is: that follows up to a cell late.
    pub fn reach(&self) -> [Vec3; 2] {
        let n = IVec3::from(self.probes).as_vec3();
        let low = Vec3::new(n.x * 0.5, self.below as f32 + 0.5, n.z * 0.5) - 1.0;
        [low, n - 3.0 - low]
    }

    fn count(&self) -> usize {
        self.probes.iter().map(|&n| n as usize).product()
    }
}

/// Probes measured together.
pub const BATCH: usize = 16;
/// The rays go again when the sun or moon has moved this far (degrees; two
/// minutes of the day).
pub const TURN_DEG: f32 = 0.5;
/// … at once, without finishing the round before, from here on (the time
/// machine).
const JUMP_DEG: f32 = 3.0;
/// The sky's bright side (the twilight's, the moon's) has moved this far
/// (degrees): it is soft, so later than for the light itself.
const SKY_TURN_DEG: f32 = 2.0;
/// … and from this many steps on also when the round before is not through.
const LAG: f32 = 3.0;
/// … or when the cloud cover, the wetness or the snow changed by this.
const WEATHER_STEP: f32 = 0.04;
/// Level by level, how many such steps later its rays go again while
/// something more urgent waits: far away it is not seen.
const RENEW: [u16; 3] = [1, 2, 4];
/// … and for the light in the empty air, where only things in flight are.
const RENEW_AIR: u16 = 8;
/// The shown light follows the measured in about this time (s) …
const FOLLOW_S: f32 = 0.4;
/// … and changes in a second at most by this share of the brighter of the
/// two.
pub const FASTEST: f32 = 0.6;
/// The shown light moves in steps of this share, which nobody sees, and not
/// more often than every [`TICK_S`]: only then its texels go to the graphics
/// card. What is left to go after [`LATE_S`] is less than a step: it goes at
/// once.
const STEP: f32 = 0.008;
pub const TICK_S: f32 = 1.0 / 30.0;
const LATE_S: f32 = 0.5;
/// A difference below this share is not shown at all (the format's own
/// steps are 0.2 – 0.4 %).
const UNSEEN: f32 = 0.003;
/// Probes along x and z that are shown together: a pane, over the window's
/// whole height.
const PANE: [i32; 2] = [8, 4];
/// How far the light's strength may change (a share of it) while the first
/// light goes to the graphics card; the shown light follows after that.
const HAND_OVER: f32 = 0.5;
/// Texels that go to the graphics card in a call while nothing is shown yet.
const FILL_TEXELS: usize = 1 << 16;
/// The grid takes over from the flat light in this time (s).
const TAKE_OVER_S: f32 = 1.5;
/// Cells over which a level fades into the next, sideways and up, as the
/// rider moves: nothing jumps when the window does, and a probe new in it
/// is not seen yet.
pub const FADE: [f32; 3] = [4.0, 2.0, 4.0];
/// A direction that counts less than this on a surface is not read, and the
/// others count that much less too (the shader: one read on level ground).
pub const LEAST: f32 = 0.01;
/// Probes farther than this many cells above everything are "in the air".
const NEAR_CELLS: f32 = 1.6;
/// Land that comes this near the rider (m) covers sky their probes saw: they
/// are measured once more.
const HORIZON_M: f32 = 500.0;
/// At the start the grid is shown when the finest level is measured this far
/// round the rider, and the next one this far (cells). What is farther has
/// the light of the open land until its turn comes.
const START: [usize; 2] = [12, 16];

/// A probe to measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub level: u8,
    pub care: Care,
    /// One of the most urgent.
    core: bool,
    /// Its number along x, y, z, counted from the map's origin.
    pub probe: IVec3,
    /// Under which light it is measured: what comes back after a jump of
    /// the time does not count any more.
    epoch: u16,
}

/// How a probe is measured.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Care {
    /// Not at all: it takes the coarser level's light (the empty air).
    Copy,
    /// With the few rays of the first time.
    Few,
    /// With all rays.
    All,
}

/// One bit per direction still approaching its target. A new measurement
/// or strength wakes all six. A slow face need not keep the other five busy.
const MOVING: u16 = 0b11_1111;
/// Deep inside something solid.
const CLOSED: u16 = 1 << 6;
/// The last round changed its light: once more.
const AGAIN: u16 = 1 << 7;
/// The land there changed since.
const GROUND: u16 = 1 << 8;
/// It has the coarser level's light.
const COPIED: u16 = 1 << 9;
/// Changes that ask for another round, as a share of the probe's light:
/// after the first round with all rays (the few of the round before were
/// noisier), and from then on.
const FIRST_CHANGE: f32 = 0.06;
const CHANGE: f32 = 0.015;
/// Darker than this share of the open land's light a change does not count.
const DARK: f32 = 0.01;

pub(crate) struct Level {
    pub cell: f32,
    inv: f32,
    /// Where probe 0 is (less than a cell from the map's origin).
    phase: Vec3,
    /// The first probe of the window.
    min: IVec3,
    n: IVec3,
    /// Measured light per probe, direction, source (RGB9E5).
    light: Vec<[[u32; 2]; 6]>,
    /// How often measured since the geometry there last changed.
    rounds: Vec<u8>,
    /// Under which light.
    epoch: Vec<u16>,
    flags: Vec<u16>,
    /// Per probe column: the lowest thing at its place (a tunnel's floor),
    /// the ground, the highest thing.
    columns: Vec<[f32; 3]>,
}

impl Level {
    fn new(spec: &GridSpec, cell: f32, phase: Vec3) -> Self {
        let n = spec.count();
        Self {
            cell,
            inv: 1.0 / cell,
            phase: phase * cell,
            min: IVec3::ZERO,
            n: IVec3::from(spec.probes),
            light: vec![[[0; 2]; 6]; n],
            rounds: vec![0; n],
            epoch: vec![0; n],
            flags: vec![0; n],
            columns: vec![
                [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY];
                (spec.probes[0] * spec.probes[2]) as usize
            ],
        }
    }

    pub fn at(&self, probe: IVec3) -> Vec3 {
        self.phase + probe.as_vec3() * self.cell
    }

    /// Position in the window (0: the first probe).
    #[inline(always)]
    fn place(&self, p: Vec3) -> Vec3 {
        (p - self.phase) * self.inv - self.min.as_vec3()
    }

    #[inline(always)]
    fn wrap(&self, probe: IVec3) -> IVec3 {
        probe.rem_euclid(self.n)
    }

    #[inline(always)]
    fn slot(&self, w: IVec3) -> usize {
        ((w.z * self.n.y + w.y) * self.n.x + w.x) as usize
    }

    #[inline(always)]
    fn column(&self, x: i32, z: i32) -> usize {
        (z.rem_euclid(self.n.z) * self.n.x + x.rem_euclid(self.n.x)) as usize
    }

    fn has(&self, probe: IVec3) -> bool {
        let d = probe - self.min;
        d.cmpge(IVec3::ZERO).all() && d.cmplt(self.n).all()
    }

    /// The light at `p` between its eight probes.
    #[inline]
    pub fn mixed(&self, p: Vec3, faces: [f32; 6]) -> Option<Parts> {
        let u = self.place(p);
        let last = (self.n - IVec3::ONE).as_vec3();
        if !(u.cmpge(Vec3::ZERO).all() && u.cmplt(last).all()) {
            return None;
        }
        let lo = u.floor();
        let f = u - lo;
        let a = self.wrap(self.min + lo.as_ivec3());
        let mut b = a + IVec3::ONE;
        b = IVec3::select(b.cmpeq(self.n), IVec3::ZERO, b);
        let mut out = [[0.0f32; 3]; 2];
        for corner in 0..8 {
            let far = |bit: i32| corner >> bit & 1 == 1;
            let pick =
                |bit: i32, a: i32, b: i32, f: f32| if far(bit) { (b, f) } else { (a, 1.0 - f) };
            let ((x, wx), (y, wy), (z, wz)) = (
                pick(0, a.x, b.x, f.x),
                pick(1, a.y, b.y, f.y),
                pick(2, a.z, b.z, f.z),
            );
            let w = wx * wy * wz;
            if w <= 0.0 {
                continue;
            }
            let l = &self.light[self.slot(IVec3::new(x, y, z))];
            for (face, k) in l.iter().zip(faces) {
                if k > 0.0 {
                    for (o, v) in out.iter_mut().zip(face) {
                        for (o, v) in o.iter_mut().zip(unpack(*v)) {
                            *o += w * k * v;
                        }
                    }
                }
            }
        }
        Some(out)
    }
}

/// What the shader needs to know of a level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LevelView {
    /// Distance of the probes (m).
    pub cell_m: f32,
    /// Where the first probe of the window is (map metres).
    pub first: Vec3,
    /// Its texel along x and z, and its row in a direction's band (without
    /// the repeated one).
    pub wrap: [u32; 3],
}

/// The light on a surface out of the grid, and how much the grid has to say
/// there (1 inside; it fades to 0 at the edge of the coarsest level, where
/// the far field's light takes over).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Shade {
    pub rgb: [f32; 3],
    pub weight: f32,
}

/// What a call of [`LightGrid::work`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Work {
    pub probes: usize,
    /// Rays, without those to the sun.
    pub rays: usize,
}

/// Work on the displayed texture in one blend step, before coalescing
/// patches, duplicating wrapped rows or applying an upload budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlendWork {
    pub probes: usize,
    /// Directions blended, out of six per visited probe.
    pub directions: usize,
    /// Directions whose packed value actually changed.
    pub changed: usize,
}

/// A square of the map as the grid last saw it.
type Known = (bool, i32, i32, Arc<Columns>);

/// The probes around the rider.
pub struct LightGrid {
    pub(crate) spec: GridSpec,
    pub(crate) levels: Vec<Level>,
    pub(crate) first_rays: Vec<Vec3>,
    pub(crate) full_rays: Vec<Vec3>,
    /// The light the probes are being measured under.
    pub(crate) source: Source,
    /// The key light in the probes is the moon's (or was, when neither is
    /// up).
    moon: bool,
    epoch: u16,
    started: bool,
    /// The probes round the rider are measured at least once ([`START`]).
    filled: bool,
    /// … and have all their bounces.
    ready: bool,
    known: Vec<Known>,
    /// Probes to measure, the most urgent last.
    queue: Vec<u32>,
    stale: bool,
    /// The batch being measured, and what is known of it already.
    half: Vec<Job>,
    /// How long the queue is when the start's probes are measured, when the
    /// most urgent is done, when only that is left which can wait.
    fill_end: usize,
    core_end: usize,
    late_end: usize,
    known_half: Vec<Option<Measured>>,
    /// Measured probes want another bounce, and how long the queue is when
    /// those come first.
    again: bool,
    core_again: bool,
    turn: usize,
    /// Land that was missing came near the rider: what was measured without
    /// it saw the sky there.
    horizon: bool,
    /// Nothing is left to do.
    idle: bool,
    // --- What is shown.
    layout: Layout,
    texels: Vec<u32>,
    /// Where the texture was written since last asked.
    dirty: Dirty,
    /// … and nothing was left then.
    sent: bool,
    /// Where the rider is (map metres): the levels fade out around them, not
    /// around their window, which moves a whole cell at a time.
    middle: Vec3,
    /// Follows the rider some metres behind: from there to them is ahead.
    trail: Vec3,
    mix: f32,
    /// The sky's mean, the key light and the base the shown light was added
    /// up with.
    strength: Option<Strength>,
    /// By level, then along x and z ([`PANE`]).
    panes: Vec<Pane>,
}

/// A piece of a level whose shown light moves on together.
#[derive(Debug, Clone, Copy, Default)]
struct Pane {
    /// Something in it is on its way.
    moving: bool,
    /// Since it last moved (s).
    waited_s: f32,
    /// The farthest a probe in it has to go (share of its light).
    far: f32,
}

impl Pane {
    /// Something in it has `far` to go; its time begins `later`.
    fn wake(&mut self, far: f32, later: f32) {
        if !self.moving {
            self.moving = true;
            self.waited_s = -later;
            self.far = 0.0;
        }
        self.far = self.far.max(far);
    }

    /// How large its next step would be, in steps nobody sees (from 1 on it
    /// is time).
    fn due(&self) -> f32 {
        if !self.moving || self.waited_s < TICK_S * 0.99 {
            return 0.0;
        }
        let step =
            (self.far * (1.0 - (-self.waited_s / FOLLOW_S).exp())).min(FASTEST * self.waited_s);
        (step / STEP).max(self.waited_s / LATE_S)
    }
}

const SLOT_BITS: u32 = 28;
/// In the queue: with all rays; none, the coarser level's light.
const FULL: u32 = 1 << 27;
const COPY: u32 = 1 << 26;
const SLOT: u32 = COPY - 1;
/// Distances the queue tells apart (cells).
const RINGS: usize = 32;
/// Steps of urgency while riding: the distance in cells …
/// (behind the rider twice of it) …
const KEYS: usize = 2 * RINGS + 16;
/// … and what is added to it: a coarser level can wait, so can another
/// bounce, and light from a little beside the sun; the longer ago, the less.
/// The few rays of a coarser level's new probe come early.
const COARSER: i32 = 4;
const FEW: i32 = -16;
const BOUNCE: [i32; 2] = [13, 5];
/// This near the rider (cells) the finest probes have all rays at once.
const CLOSE: i32 = 3;
const OLD: i32 = 3;
const OLDER: i32 = 4;
/// How far behind the rider the point follows that tells where they go (m).
const TRAIL_M: f32 = 6.0;
/// Farther behind the rider than this (m) every cell counts twice.
const BEHIND_M: f32 = 8.0;
/// On land with nothing on it the coarser level's light is nearly right.
const PLAIN: i32 = 4;
/// The light may be renewed when all that is more urgent than this is done.
const CORE: usize = 12;

impl LightGrid {
    pub fn new(spec: GridSpec) -> Self {
        Self::shifted(spec, Vec3::ZERO)
    }

    /// With the probes moved by `phase` (0 – 1 cells): where the probes are
    /// must not matter.
    pub fn shifted(spec: GridSpec, phase: Vec3) -> Self {
        assert!(spec.probes.iter().all(|&n| n >= 8));
        let layout = Layout {
            probes: spec.probes.map(|n| n as u32),
            levels: spec.cells.len() as u32,
        };
        let panes = spec.cells.len() * (pane_count(&spec)[0] * pane_count(&spec)[1]) as usize;
        Self {
            levels: spec
                .cells
                .iter()
                .map(|&c| Level::new(&spec, c, phase))
                .collect(),
            first_rays: directions(spec.first),
            full_rays: directions(spec.full),
            source: Source {
                key: None,
                moon: false,
                sky: super::trace::Sky::Even([0.0; 3]),
                weather: Default::default(),
                beyond: [0.1; 3],
            },
            moon: false,
            epoch: 0,
            started: false,
            filled: false,
            ready: false,
            known: Vec::new(),
            queue: Vec::new(),
            stale: true,
            half: Vec::new(),
            fill_end: 0,
            core_end: 0,
            late_end: 0,
            known_half: Vec::new(),
            again: false,
            core_again: false,
            turn: 0,
            horizon: false,
            idle: false,
            layout,
            texels: vec![0; layout.texels()],
            dirty: Dirty::all(&layout, PANE),
            sent: false,
            middle: Vec3::ZERO,
            trail: Vec3::ZERO,
            mix: 0.0,
            strength: None,
            panes: vec![Pane::default(); panes],
            spec,
        }
    }

    pub fn spec(&self) -> &GridSpec {
        &self.spec
    }

    /// Bytes in memory, the texture's copy included.
    pub fn bytes(&self) -> usize {
        let probes: usize = self
            .levels
            .iter()
            .map(|l| l.light.len() * (48 + 5) + l.columns.len() * 12)
            .sum();
        probes
            + self.texels.len() * 4
            + self.queue.capacity() * 4
            + self.panes.len() * std::mem::size_of::<Pane>()
    }

    // --- Where -------------------------------------------------------------

    /// Brings the grid to the rider at `p` (map metres), takes the light
    /// and the map's changes in. Call before [`LightGrid::batch`];
    /// [`LightGrid::work`] does.
    pub fn follow(&mut self, map: &LightMap, light: &Lighting, p: Vec3) {
        self.relight(map, light);
        self.geometry(map, p);
        // Until something is shown, changes are weighed in this light.
        self.strength.get_or_insert(strength(light));
        let half = Vec3::new(
            self.spec.probes[0] as f32 * 0.5,
            self.spec.below as f32 + 0.5,
            self.spec.probes[2] as f32 * 0.5,
        );
        for i in (0..self.levels.len()).rev() {
            let l = &self.levels[i];
            let off = l.place(p) - half;
            let step = IVec3::select(
                off.abs().cmpgt(Vec3::ONE),
                off.round().as_ivec3(),
                IVec3::ZERO,
            );
            if self.started && step == IVec3::ZERO {
                continue;
            }
            self.step(map, i, step);
        }
        // Where the rider goes to: from a point some metres behind them.
        let way = (p - self.trail).with_y(0.0);
        if !self.started || way.length() > 100.0 {
            self.trail = p;
        } else if way.length() > TRAIL_M {
            self.trail = p - way * (TRAIL_M / way.length());
        }
        self.started = true;
        self.middle = p;
    }

    /// Moves level `i` by `step` probes; what is new starts with the light
    /// of the coarser level.
    fn step(&mut self, map: &LightMap, i: usize, step: IVec3) {
        let first = !self.started;
        let l = &mut self.levels[i];
        let old = l.min;
        l.min += step;
        let (min, n) = (l.min, l.n);
        let gone = first || step.abs().cmpge(n).any();
        if gone && i == self.levels.len() - 1 {
            // Somewhere else altogether.
            self.filled = false;
            self.ready = false;
            self.sent = false;
            self.mix = 0.0;
        }
        for z in min.z..min.z + n.z {
            for x in min.x..min.x + n.x {
                let new = gone
                    || !(old.x..old.x + n.x).contains(&x)
                    || !(old.z..old.z + n.z).contains(&z);
                if new {
                    let l = &mut self.levels[i];
                    let c = l.column(x, z);
                    let at = l.at(IVec3::new(x, 0, z));
                    l.columns[c] = reach(map, at.x, at.z);
                }
                for y in min.y..min.y + n.y {
                    if new || !(old.y..old.y + n.y).contains(&y) {
                        self.enter(i, IVec3::new(x, y, z));
                    }
                }
            }
        }
        self.stale = true;
    }

    /// A probe new in the window.
    fn enter(&mut self, i: usize, probe: IVec3) {
        let six = self.coarser(i, probe);
        let l = &mut self.levels[i];
        let s = l.slot(l.wrap(probe));
        l.light[s] = six.map(|d| d.map(pack));
        l.rounds[s] = 0;
        l.epoch[s] = self.epoch;
        l.flags[s] = MOVING;
        if let Some(strength) = self.strength {
            self.show(i, s, 1.0, 1.0, &strength);
        }
    }

    /// The light the coarser levels have where the probe is.
    pub(super) fn coarser(&self, i: usize, probe: IVec3) -> [Parts; 6] {
        let p = self.levels[i].at(probe);
        // In a tunnel and deep in the ground it is dark until light is
        // found: the coarser level may only know the land above, and light
        // once believed takes many bounces to die out.
        let [lo, ground, _] = self.levels[i].columns[self.levels[i].column(probe.x, probe.z)];
        let dark = lo < ground - 1.0 && p.y < ground || p.y < ground - self.levels[i].cell;
        std::array::from_fn(|f| {
            if dark {
                return [[0.0; 3]; 2];
            }
            let mut faces = [0.0; 6];
            faces[f] = 1.0;
            self.levels[i + 1..]
                .iter()
                .find_map(|l| l.mixed(p, faces))
                .unwrap_or_else(|| self.source.open(super::trace::SIX[f]))
        })
    }

    /// The map got another origin (`by`: the new origin in the old map's
    /// metres): the probes stay where they are in the world.
    pub fn rebase(&mut self, by: Vec3) {
        for l in &mut self.levels {
            // The window's first probe keeps its slot: whole turns of the
            // window only, the rest goes into the phase.
            let turn = l.n.as_vec3() * l.cell;
            let turns = (by / turn).round();
            l.min -= turns.as_ivec3() * l.n;
            l.phase += turns * turn - by;
        }
        self.middle -= by;
        self.trail -= by;
        // The same squares, counted from the new origin.
        for (_, x, z, c) in &mut self.known {
            let side = c.side_m();
            *x -= (by.x / side).round() as i32;
            *z -= (by.z / side).round() as i32;
        }
        self.stale = true;
    }

    /// Takes in what is new in the map: the probes there are measured
    /// again. Of a square made anew (a neighbour tile came whose trees reach
    /// into it) only those near what changed in it.
    fn geometry(&mut self, map: &LightMap, p: Vec3) {
        let mut now: Vec<Known> = Vec::with_capacity(self.known.len());
        let mut changed = Vec::new();
        for (near, w) in [(true, &map.near), (false, &map.far)] {
            for (i, c) in w.slots.iter().enumerate() {
                let Some(c) = c else { continue };
                let (x, z) = (w.x0 + i as i32 % w.w, w.z0 + i as i32 / w.w);
                let was = self.known.iter().find(|k| (k.0, k.1, k.2) == (near, x, z));
                if was.is_none_or(|k| !Arc::ptr_eq(&k.3, c)) {
                    let corner = [x as f32 * w.side, z as f32 * w.side];
                    let parts = was.map(|k| c.changed(&k.3));
                    if parts.as_ref().is_none_or(|p| p.contains(&true)) {
                        let gap = |v: f32, lo: f32| (lo - v).max(v - lo - w.side).max(0.0);
                        let away = gap(p.x, corner[0]).max(gap(p.z, corner[1]));
                        self.horizon |= !near && was.is_none() && away < HORIZON_M;
                        changed.push((near, corner, w.side, parts));
                    }
                }
                now.push((near, x, z, c.clone()));
            }
        }
        self.known = now;
        if !self.started {
            self.horizon = false;
            return;
        }
        for (near, [x0, z0], side, parts) in changed {
            self.stale = true;
            for l in &mut self.levels {
                // The coarsest probes stand too far apart for what the 1 m
                // cells show beyond the 8 m ones.
                let fine = near && l.cell > NEW_GROUND_M;
                for z in l.min.z..l.min.z + l.n.z {
                    for x in l.min.x..l.min.x + l.n.x {
                        let p = l.at(IVec3::new(x, 0, z));
                        // How far outside the square.
                        let gap = |v: f32, lo: f32| (lo - v).max(v - lo - side).max(0.0);
                        let d = gap(p.x, x0).max(gap(p.z, z0));
                        if d > NEW_GROUND_M {
                            continue;
                        }
                        if d <= 0.0 {
                            let c = l.column(x, z);
                            l.columns[c] = reach(map, p.x, p.z);
                        }
                        let touched = parts
                            .as_ref()
                            .is_none_or(|m| touches(m, side, p.x - x0, p.z - z0));
                        if fine || !touched {
                            continue;
                        }
                        for y in 0..l.n.y {
                            let s = l.slot(l.wrap(IVec3::new(x, y, z)));
                            l.rounds[s] = l.rounds[s].min(1);
                            l.flags[s] |= GROUND;
                        }
                    }
                }
            }
        }
    }

    /// Whether the rays must go again for `light`, and if so, that they do.
    fn relight(&mut self, map: &LightMap, light: &Lighting) {
        let new = Source::new(light, map);
        if !self.started {
            self.moon = new.moon;
            self.source = new;
            return;
        }
        let was = &{ self.source };
        let turned = match (was.key, new.key) {
            (Some(a), Some(b)) => a.dot(b).clamp(-1.0, 1.0).acos().to_degrees(),
            (None, None) => 0.0,
            // Rising or setting: weak light from the horizon.
            _ => TURN_DEG,
        };
        let step = |a: f32, b: f32| (a - b).abs() / WEATHER_STEP;
        let snow = |s: &Source, y: f32| s.weather.snow_at(y);
        let height = |i: usize| {
            self.levels[0]
                .at(self.levels[0].min + IVec3::Y * i as i32)
                .y
        };
        let weather = step(was.weather.wet, new.weather.wet)
            .max(step(snow(was, height(0)), snow(&new, height(0))))
            .max(step(snow(was, height(12)), snow(&new, height(12))))
            .max(step(overcast(&was.sky), overcast(&new.sky)));
        let how = (turned / TURN_DEG).max(weather);
        let ready = !self.stale && self.queue.len() <= self.core_end;
        let jump = how >= JUMP_DEG / TURN_DEG;
        let how = if self.horizon { how.max(1.0) } else { how };
        let how = how.max(sides_apart(&was.sky, &new.sky) / SKY_TURN_DEG);
        // The moon after the sun or the sun after the moon: what the one
        // lit says nothing about the other. The shown light goes from the
        // one to the other as it is measured ([`FASTEST`]).
        let other = new.key.is_some() && new.moon != self.moon;
        if other {
            self.moon = new.moon;
            self.forget_key();
        }
        let how = if other { how.max(LAG) } else { how };
        // Until the grid is ready, only a jump or the other light starts
        // over: in a quick dusk the sun moves on before all bounces are
        // through, again and again, and nothing would be shown till night.
        let soon = other || self.ready && (ready || how >= LAG);
        if how >= 1.0 && (soon || jump) {
            self.source = new;
            self.horizon = false;
            // After a jump nothing can wait.
            let by = if jump { RENEW_AIR } else { 1 };
            self.epoch = self.epoch.wrapping_add(by);
            self.stale = true;
        }
    }

    /// Takes the key light's part out of every probe.
    fn forget_key(&mut self) {
        for l in &mut self.levels {
            for six in &mut l.light {
                six.iter_mut().for_each(|d| d[1] = pack([0.0; 3]));
            }
            l.flags.iter_mut().for_each(|f| *f |= MOVING);
        }
        self.panes.iter_mut().for_each(|p| p.wake(1.0, 0.0));
    }

    // --- Measuring ---------------------------------------------------------

    /// Finds what is to do, the most urgent last.
    fn plan(&mut self) {
        // Buckets: what the start needs (the 8 m level round the rider, its
        // light for all of the finest, then that round the rider), what is
        // near something by its urgency, what can wait.
        const FILL: usize = 2 * RINGS + 1;
        const LATE: usize = FILL + KEYS;
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); LATE + 2 * RINGS];
        let way = (self.middle - self.trail).with_y(0.0).normalize_or_zero();
        let coarsest = self.levels.len() - 1;
        for (i, l) in self.levels.iter().enumerate() {
            let mid = (l.n / 2).with_y(self.spec.below);
            let renew = RENEW[i.min(RENEW.len() - 1)];
            for z in 0..l.n.z {
                for x in 0..l.n.x {
                    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                    let mut plain = true;
                    for (dx, dz) in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (a, b))) {
                        let (a, b) = (x + dx, z + dz);
                        if (0..l.n.x).contains(&a) && (0..l.n.z).contains(&b) {
                            let c = l.columns[l.column(l.min.x + a, l.min.z + b)];
                            lo = lo.min(c[0]);
                            hi = hi.max(c[2]);
                            plain &= c[0] == c[2];
                        }
                    }
                    let (dx, dz) = (x - mid.x, z - mid.z);
                    let away = dx.abs().max(dz.abs());
                    // The camera is a little behind the rider.
                    let back = -(dx as f32 * way.x + dz as f32 * way.z) - BEHIND_M * l.inv;
                    let away = away + back.max(0.0) as i32;
                    let open = if plain { PLAIN } else { 0 };
                    for y in 0..l.n.y {
                        let probe = l.min + IVec3::new(x, y, z);
                        let s = l.slot(l.wrap(probe));
                        let v = (i as u32) << SLOT_BITS | s as u32;
                        let h = l.phase.y + probe.y as f32 * l.cell;
                        let near = h > lo - NEAR_CELLS * l.cell && h < hi + NEAR_CELLS * l.cell;
                        let has = |f: u16| l.flags[s] & f != 0;
                        let far = away.max((y - mid.y).abs());
                        let ring = (far as usize).min(RINGS - 1);
                        let age = self.epoch.wrapping_sub(l.epoch[s]);
                        let new = l.rounds[s] == 0;
                        if !near {
                            // The empty air: a copy of the coarser level's
                            // light, the coarsest with few rays.
                            let there = i < coarsest && has(COPIED);
                            if new && !there || has(GROUND) || age >= RENEW_AIR {
                                let copy = if i < coarsest { COPY } else { 0 };
                                buckets[LATE + RINGS + ring].push(v | copy);
                            }
                            continue;
                        }
                        if !self.filled && new {
                            if i == 1 && ring <= START[1] {
                                buckets[ring].push(v);
                                continue;
                            }
                            if i == 0 {
                                if coarsest > 0 && !has(COPIED) {
                                    buckets[RINGS].push(v | COPY);
                                }
                                if ring <= START[0] {
                                    buckets[RINGS + 1 + ring].push(v);
                                    continue;
                                }
                            }
                        }
                        let old = has(GROUND) || age >= renew;
                        let again = has(AGAIN) && l.rounds[s] < self.spec.rounds;
                        if new || old || !has(CLOSED) && (l.rounds[s] < 2 || again) {
                            // New ones start with few rays, but right round
                            // the rider: four are done in the time of one,
                            // so the light is there farther ahead. Those of a
                            // coarser level come early, the finer level
                            // starts with their light.
                            let few = new && (i > 0 || far > CLOSE);
                            let later = if few && i > 0 {
                                FEW
                            } else if new {
                                open
                            } else if old {
                                OLD - OLDER * i32::from(age / renew).clamp(1, 8) + OLDER
                            } else {
                                BOUNCE[i.min(1)] + open
                            };
                            let key = far + COARSER * i as i32 + later;
                            let full = if few { 0 } else { FULL };
                            buckets[FILL + (key.max(0) as usize).min(KEYS - 1)].push(v | full);
                        } else if age > 0 {
                            // Hardly another light: when there is time.
                            buckets[LATE + ring].push(v | FULL);
                        }
                    }
                }
            }
        }
        // They are in the new order again.
        self.half.clear();
        self.known_half.clear();
        self.queue.clear();
        self.late_end = 0;
        for (i, b) in buckets.iter().enumerate().rev() {
            if i + 1 == LATE {
                self.late_end = self.queue.len();
            }
            self.queue.extend(b.iter().rev());
            if i == FILL + CORE {
                self.core_end = self.queue.len();
            }
            if i == FILL {
                self.fill_end = self.queue.len();
            }
        }
        self.stale = false;
        self.again = false;
        self.core_again = false;
        self.idle = self.queue.is_empty();
        self.next_plan();
    }

    /// Where in the queue the next bounce of what was measured comes before
    /// the rest.
    fn next_plan(&mut self) {
        let n = self.queue.len();
        self.turn = [self.fill_end, self.core_end, self.late_end]
            .into_iter()
            .find(|&e| n > e)
            .unwrap_or(0);
    }

    /// The number of the probe that is in slot `s` of level `l` now.
    fn probe(l: &Level, s: usize) -> IVec3 {
        let s = s as i32;
        let w = IVec3::new(s % l.n.x, s / l.n.x % l.n.y, s / (l.n.x * l.n.y));
        l.min + (w - l.min).rem_euclid(l.n)
    }

    /// The next probes to measure ([`BATCH`] at most; none: all is done).
    pub fn batch(&mut self) -> Vec<Job> {
        let left = self.queue.len();
        let filled = self.filled;
        if !self.stale && !self.known.is_empty() {
            self.filled |= left <= self.fill_end;
            self.ready |= filled && left <= self.core_end && !self.core_again;
        }
        if left <= self.turn {
            // (`again`: some of them want another bounce.)
            self.stale |= if left > self.late_end {
                self.core_again
            } else {
                self.again
            };
            self.next_plan();
        }
        if self.stale || left == 0 && !self.idle {
            self.plan();
        }
        let from = self.queue.len().saturating_sub(BATCH);
        let core = self.core_end;
        self.queue
            .drain(from..)
            .enumerate()
            .rev()
            .map(|(i, v)| {
                let level = v >> SLOT_BITS;
                let l = &self.levels[level as usize];
                Job {
                    level: level as u8,
                    care: match (v & COPY != 0, v & FULL != 0) {
                        (true, _) => Care::Copy,
                        (_, true) => Care::All,
                        _ => Care::Few,
                    },
                    core: from + i >= core,
                    probe: Self::probe(l, (v & SLOT) as usize),
                    epoch: self.epoch,
                }
            })
            .collect()
    }

    /// Keeps what [`LightGrid::measure`] found for `job`.
    pub fn apply(&mut self, job: Job, got: Option<Measured>) {
        let i = usize::from(job.level);
        let l = &mut self.levels[i];
        if !l.has(job.probe) || job.epoch != self.epoch {
            return;
        }
        let s = l.slot(l.wrap(job.probe));
        let copy = job.care == Care::Copy;
        // With all rays at once, on the coarser level's light: that was the
        // round of few rays.
        let first = job.care == Care::All && l.rounds[s] == 0;
        if !copy {
            if l.epoch[s] != self.epoch {
                // Another light: its bounces count anew.
                l.rounds[s] = l.rounds[s].min(2);
            }
            l.rounds[s] = l.rounds[s].saturating_add(1 + u8::from(first));
        }
        l.epoch[s] = self.epoch;
        l.flags[s] &= !(CLOSED | AGAIN | GROUND | COPIED);
        let Some(m) = got else {
            l.flags[s] |= CLOSED;
            return;
        };
        let strength = self.strength.unwrap_or([[1.0; 3], [1.0; 3], [0.0; 3]]);
        let base: f32 = strength[2].iter().sum();
        let (mut change, mut sum) = (0.0f32, 6.0 * base);
        for (new, old) in m.six.iter().zip(&l.light[s]) {
            for j in 0..2 {
                let old = unpack(old[j]);
                for c in 0..3 {
                    change += (new[j][c] - old[c]).abs() * strength[j][c];
                    sum += new[j][c] * strength[j][c];
                }
            }
        }
        let open: f32 = strength.iter().flatten().sum::<f32>() * 3.0;
        let limit = match l.rounds[s] {
            0 | 1 => 0.0,
            2 if !first => FIRST_CHANGE,
            _ => CHANGE,
        };
        let big = change > limit * sum.max(DARK * open);
        if copy {
            l.flags[s] |= COPIED;
        } else if big {
            l.flags[s] |= AGAIN;
        }
        if !copy && big && l.rounds[s] < self.spec.rounds {
            self.again = true;
            self.core_again |= job.core;
        }
        l.light[s] = m.six.map(|d| d.map(pack));
        l.flags[s] |= MOVING;
        let pane = self.pane(i, s);
        self.panes[pane].wake((change / sum.max(1e-9)).min(1.0), 0.0);
    }

    /// Follows the rider at `p` and measures `probes` probes, or fewer if
    /// nothing is left to do.
    pub fn work(&mut self, map: &LightMap, light: &Lighting, p: Vec3, probes: usize) -> Work {
        let mut left = probes;
        self.work_while(map, light, p, || {
            left = left.wrapping_sub(1);
            left != usize::MAX
        })
    }

    /// The same as long as `more` says so, asked before every probe: for a
    /// budget by the clock. A batch begun is finished in the next call; what
    /// comes out does not depend on where it was cut.
    pub fn work_while(
        &mut self,
        map: &LightMap,
        light: &Lighting,
        p: Vec3,
        mut more: impl FnMut() -> bool,
    ) -> Work {
        self.follow(map, light, p);
        let mut done = Work::default();
        loop {
            if self.stale || self.half.is_empty() {
                self.half = self.batch();
                if self.half.is_empty() {
                    return done;
                }
            }
            while let Some(&job) = self.half.get(self.known_half.len()) {
                if !more() {
                    return done;
                }
                let m = self.measure(map, job);
                done.probes += 1;
                done.rays += m.map_or(0, |m| m.rays as usize);
                self.known_half.push(m);
            }
            let got = std::mem::take(&mut self.known_half);
            for (j, m) in std::mem::take(&mut self.half).into_iter().zip(got) {
                self.apply(j, m);
            }
        }
    }

    /// Whether the probes round the rider were measured since the start or the
    /// last jump to another place ([`START`]): the grid is shown.
    pub fn filled(&self) -> bool {
        self.filled
    }

    /// Whether since then they also had all their bounces, with all the land
    /// round them.
    pub fn measured(&self) -> bool {
        self.ready && !self.horizon
    }

    /// … and the grid is shown in full: a picture taken now shows its light.
    pub fn ready(&self) -> bool {
        self.measured() && self.mix >= 1.0
    }

    /// Whether everything is measured under the present light.
    pub fn settled(&mut self) -> bool {
        if self.stale || self.queue.is_empty() && !self.idle {
            self.plan();
        }
        self.queue.is_empty() && self.half.is_empty()
    }

    /// Probes waiting in the present round, without those that can wait (the
    /// empty air, a hardly changed light far away) and those.
    pub fn waiting(&self) -> [usize; 2] {
        let all = self.queue.len() + self.half.len() - self.known_half.len();
        let late = self.late_end.min(all);
        [all - late, late]
    }

    /// The probes waiting by what they wait for, per level: never measured,
    /// under an older light, for another bounce; then those of each that can
    /// wait. Goes through the whole queue: for comparisons.
    pub fn waiting_for(&self) -> [[[usize; 3]; 3]; 2] {
        let mut out = [[[0; 3]; 3]; 2];
        for (at, v) in self.queue.iter().enumerate() {
            let (i, s) = ((v >> SLOT_BITS) as usize, (v & SLOT) as usize);
            let l = &self.levels[i];
            let old = l.epoch[s] != self.epoch || l.flags[s] & GROUND != 0;
            let what = match (l.rounds[s], !old) {
                (0, _) => 0,
                (_, false) => 1,
                _ => 2,
            };
            out[usize::from(at < self.late_end)][what][i.min(2)] += 1;
        }
        out
    }

    // --- Showing -----------------------------------------------------------

    /// Moves the shown light of a probe by `share` of the way, at most
    /// `most` of the brighter of the two; how far it is then still to go (a
    /// share of its light) and which packed directions changed.
    #[inline]
    fn show(
        &mut self,
        i: usize,
        s: usize,
        share: f32,
        most: f32,
        strength: &Strength,
    ) -> (f32, u8) {
        let l = &self.levels[i];
        let n = self.layout.probes;
        let s32 = s as u32;
        let cell = [s32 % n[0], s32 / n[0] % n[1], s32 / (n[0] * n[1])];
        let mut left = 0.0f32;
        let mut pending = 0;
        let mut changed = 0u8;
        let moving = l.flags[s] & MOVING;
        for (f, parts) in l.light[s].iter().enumerate() {
            if moving & (1 << f) == 0 {
                continue;
            }
            let [sky, key] = parts.map(unpack);
            let want: [f32; 3] = std::array::from_fn(|j| {
                sky[j] * strength[0][j] + key[j] * strength[1][j] + strength[2][j]
            });
            let at = self.layout.texel(i as u32, f as u32, cell);
            let old = self.texels[at];
            let mut next = want;
            let mut remaining = 0.0;
            if share < 1.0 {
                let shown = unpack(old);
                let top = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
                let way: [f32; 3] = std::array::from_fn(|j| want[j] - shown[j]);
                let far = top(way.map(f32::abs)) / top(shown).max(top(want)).max(1e-9);
                if far < UNSEEN {
                    continue;
                }
                // The last bit nobody sees at once.
                let k = share.min(most / far);
                if far > STEP && far * (1.0 - k) > UNSEEN {
                    // Above STEP only a saturated or very dark target
                    // can round to the old RGB9E5 value.
                    if old >> 27 == 31 && old == pack(want) {
                        continue;
                    }
                    next = std::array::from_fn(|j| shown[j] + way[j] * k);
                    remaining = far * (1.0 - k);
                }
            }
            let mut new = pack(next);
            if remaining > 0.0 {
                if new == old && old >> 27 == 0 {
                    // At the smallest exponent one count is 2^-24. A
                    // fade to black can round back to the same value
                    // forever, keeping the whole pane awake. Finish
                    // only this sub-texel step in the darkest band.
                    new = pack(want);
                } else {
                    left = left.max(remaining);
                    pending |= 1 << f;
                }
            }
            if new != old {
                self.layout
                    .put(&mut self.texels, i as u32, f as u32, cell, new);
                changed |= 1 << f;
            }
        }
        if changed != 0 {
            self.dirty.add(&self.layout, i, cell, changed);
        }
        self.levels[i].flags[s] = (l.flags[s] & !MOVING) | pending;
        (left, changed)
    }

    /// The pane a probe is in.
    #[inline(always)]
    fn pane(&self, i: usize, s: usize) -> usize {
        let [w, d] = pane_count(&self.spec);
        let [n, h, _] = self.spec.probes;
        let (x, z) = (s as i32 % n, s as i32 / (n * h));
        (i as i32 * w * d + z / PANE[1] * w + x / PANE[0]) as usize
    }

    /// Moves the shown light on by `dt` seconds under `light` (its strength
    /// counts at once, its direction when the probes were measured), at
    /// most some `probes` probes in this call: pane by pane, each when its
    /// next step is large enough to be sent.
    pub fn blend(&mut self, light: &Lighting, dt: f32, probes: usize) {
        self.blend_counted(light, dt, probes);
    }

    /// [`Self::blend`] with the probe and texture work for the profiler.
    pub fn blend_counted(&mut self, light: &Lighting, dt: f32, probes: usize) -> BlendWork {
        let mut work = BlendWork::default();
        if !self.started {
            return work;
        }
        let now = strength(light);
        // Before the grid counts, the light may jump.
        let cut = self.mix <= 0.0;
        for p in &mut self.panes {
            p.waited_s += dt;
        }
        let far = self.strength.map_or(1.0, |was| apart(&was, &now));
        // What goes to the card before the grid counts goes there in one
        // piece: in a quick dusk it would begin anew all the time.
        let still = if cut && self.filled { HAND_OVER } else { STEP };
        if far > still {
            self.strength = Some(now);
            for l in &mut self.levels {
                l.flags.iter_mut().for_each(|f| *f |= MOVING);
            }
            // Spread over the time their step takes.
            for (i, p) in self.panes.iter_mut().enumerate() {
                let turn = (i * 7 % 16) as f32 / 16.0;
                p.wake(far, turn * LATE_S * (STEP / far));
            }
        }
        let strength = self.strength.unwrap_or(now);
        let mut due: Vec<(f32, usize)> = self
            .panes
            .iter()
            .enumerate()
            .filter(|(_, p)| if cut { p.moving } else { p.due() >= 1.0 })
            .map(|(i, p)| (p.due(), i))
            .collect();
        due.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut left = probes;
        for (_, pane) in due {
            if left == 0 {
                break;
            }
            let p = self.panes[pane];
            let (share, most) = if cut {
                (1.0, 1.0)
            } else {
                (1.0 - (-p.waited_s / FOLLOW_S).exp(), FASTEST * p.waited_s)
            };
            let mut far = 0.0f32;
            let [w, d] = pane_count(&self.spec);
            let (i, at) = (pane as i32 / (w * d), pane as i32 % (w * d));
            let [nx, ny, nz] = self.spec.probes;
            let (x0, z0) = (at % w * PANE[0], at / w * PANE[1]);
            for z in z0..(z0 + PANE[1]).min(nz) {
                for y in 0..ny {
                    for x in x0..(x0 + PANE[0]).min(nx) {
                        let s = ((z * ny + y) * nx + x) as usize;
                        let i = i as usize;
                        let moving = self.levels[i].flags[s] & MOVING;
                        if moving == 0 {
                            continue;
                        }
                        left = left.saturating_sub(1);
                        let (distance, changed) = self.show(i, s, share, most, &strength);
                        far = far.max(distance);
                        work.probes += 1;
                        work.directions += moving.count_ones() as usize;
                        work.changed += changed.count_ones() as usize;
                    }
                }
            }
            self.panes[pane] = Pane {
                moving: far > 0.0,
                waited_s: 0.0,
                far,
            };
        }
        if self.filled && (!cut || self.sent && !self.panes.iter().any(|p| p.moving)) {
            self.mix = (self.mix + dt / TAKE_OVER_S).min(1.0);
        }
        work
    }

    /// Shows the grid at once if it is filled, without taking over softly
    /// (pictures).
    pub fn show_at_once(&mut self) {
        if self.filled {
            self.mix = 1.0;
        }
    }

    /// How much the grid's light counts yet (0 – 1); the rest is today's
    /// flat light. 0 at the start and after a jump to another place, until
    /// every probe near something is measured.
    pub fn mix(&self) -> f32 {
        self.mix
    }

    /// Where the levels fade out around (map metres; [`GridSpec::reach`]).
    pub fn middle(&self) -> Vec3 {
        self.middle
    }

    /// The texture's layout.
    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// The shown light, RGB9E5.
    pub fn texels(&self) -> &[u32] {
        &self.texels
    }

    /// The parts of the texture written since the last call. They belong to
    /// [`LightGrid::views`] of the same moment: a step puts new probes in
    /// the place of old ones. While nothing is shown yet they come a little
    /// at a time, and the grid is shown when all are out.
    pub fn take_patches(&mut self) -> Vec<Patch> {
        let most = if self.mix > 0.0 {
            usize::MAX
        } else {
            FILL_TEXELS
        };
        let out = self.dirty.take(&self.layout, &self.texels, most);
        self.sent = self.dirty.is_clean();
        out
    }

    /// The probes of `level` near `p` (at most `cells` away each way) that
    /// are in the open: where, and the light they measured (added up for
    /// `light`), for comparisons.
    pub fn near(
        &self,
        level: usize,
        p: Vec3,
        cells: i32,
        map: &LightMap,
        light: &Lighting,
    ) -> Vec<(Vec3, [[f32; 3]; 6])> {
        let l = &self.levels[level];
        let mid = l.min + l.place(p).round().as_ivec3();
        let strength = strength(light);
        let mut out = Vec::new();
        for z in -cells..=cells {
            for y in -cells..=cells {
                for x in -cells..=cells {
                    let probe = mid + IVec3::new(x, y, z);
                    if !l.has(probe) {
                        continue;
                    }
                    if let Some(at) = super::probe::open_place(map, l.at(probe), l.cell) {
                        let six = l.light[l.slot(l.wrap(probe))].map(|d| {
                            let [a, b] = d.map(unpack);
                            std::array::from_fn(|j| {
                                a[j] * strength[0][j] + b[j] * strength[1][j] + strength[2][j]
                            })
                        });
                        out.push((at, six));
                    }
                }
            }
        }
        out
    }

    /// The levels as the shader needs them, finest first.
    pub fn views(&self) -> impl Iterator<Item = LevelView> + '_ {
        self.levels.iter().map(|l| LevelView {
            cell_m: l.cell,
            first: l.at(l.min),
            wrap: l.wrap(l.min).to_array().map(|v| v as u32),
        })
    }

    /// The shown light on a surface at `p` facing `n`, read `lift` cells
    /// off it: what the shader does, texel by texel. Surfaces of the world
    /// take the spec's lift, small things standing free (riders) none.
    pub fn shade(&self, p: Vec3, n: Vec3, lift: f32) -> Shade {
        let (mut rgb, mut left) = ([0.0f32; 3], 1.0f32);
        let share = (n * n - LEAST).max(Vec3::ZERO);
        let share = (share / share.element_sum().max(1e-6)).to_array();
        for (i, v) in self.views().enumerate() {
            let u = (p + n * (lift * v.cell_m) - v.first) / v.cell_m;
            let c = (p + n * (lift * v.cell_m) - self.middle) / v.cell_m;
            let [low, high] = self.spec.reach();
            let edge = (c + low).min(high - c) / Vec3::from(FADE);
            let w = left * edge.min_element().clamp(0.0, 1.0);
            if w <= 0.0 {
                continue;
            }
            for (axis, c) in [n.x, n.y, n.z].into_iter().enumerate() {
                let k = w * share[axis];
                if k > 0.0 {
                    let face = (axis * 2 + usize::from(c < 0.0)) as u32;
                    let t = self.filtered(i as u32, face, u, v.wrap);
                    for (o, t) in rgb.iter_mut().zip(t) {
                        *o += k * t;
                    }
                }
            }
            left -= w;
        }
        let weight = 1.0 - left;
        Shade {
            rgb: rgb.map(|v| v / weight.max(1e-6)),
            weight,
        }
    }

    /// The texture's filter: x and z repeat, y runs over the band's
    /// repeated texels.
    fn filtered(&self, level: u32, face: u32, u: Vec3, wrap: [u32; 3]) -> [f32; 3] {
        let n = self.layout.probes;
        let row = (u.y + wrap[1] as f32) % n[1] as f32;
        let lo = Vec3::new(u.x.floor(), row.floor(), u.z.floor());
        let f = Vec3::new(u.x, row, u.z) - lo;
        let [w, h, _] = self.layout.size();
        let band = (level * 6 + face) * self.layout.band() + 1;
        let mut out = [0.0f32; 3];
        for c in 0..8u32 {
            let b = [c & 1, c >> 1 & 1, c >> 2];
            let k = (0..3)
                .map(|a| if b[a] == 1 { f[a] } else { 1.0 - f[a] })
                .product::<f32>();
            let x = (lo.x as u32 + wrap[0] + b[0]) % n[0];
            let y = band + lo.y as u32 + b[1];
            let z = (lo.z as u32 + wrap[2] + b[2]) % n[2];
            let t = unpack(self.texels[((z * h + y) * w + x) as usize]);
            for (o, t) in out.iter_mut().zip(t) {
                *o += k * t;
            }
        }
        out
    }
}

/// Probes this near a new square of the map are measured again (m).
const NEW_GROUND_M: f32 = 24.0;

fn overcast(s: &super::trace::Sky) -> f32 {
    match s {
        super::trace::Sky::Even(_) => 0.0,
        super::trace::Sky::Clear { overcast, .. } => *overcast,
    }
}

/// The angle between two skies' bright sides (degrees).
fn sides_apart(a: &super::trace::Sky, b: &super::trace::Sky) -> f32 {
    use super::trace::Sky::Clear;
    match (a, b) {
        // The same one is no turn, also when it is no direction at all (a
        // sky that is not there yet): with a turn here the measuring would
        // start over for ever.
        (Clear { sun: a, .. }, Clear { sun: b, .. }) if a != b => {
            let far = a.normalize_or_zero().dot(b.normalize_or_zero());
            far.clamp(-1.0, 1.0).acos().to_degrees()
        }
        _ => 0.0,
    }
}

/// How strong the light's two sources are, and the light on every side
/// ([`Lighting::base`]).
type Strength = [[f32; 3]; 3];

/// Of `light`.
fn strength(light: &Lighting) -> Strength {
    let key = light.key.filter(|k| k.dir.y > 0.0);
    [
        light.sky.mean(),
        key.map_or([0.0; 3], |k| k.white),
        light.base,
    ]
}

/// How far two strengths are apart (a share of the brighter).
fn apart(a: &Strength, b: &Strength) -> f32 {
    let most = a.iter().chain(b).flatten().fold(1e-9f32, |m, v| m.max(*v));
    let far = a
        .iter()
        .flatten()
        .zip(b.iter().flatten())
        .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
    far / most
}

/// How many panes a level has along x and z.
fn pane_count(spec: &GridSpec) -> [i32; 2] {
    let of = |n: i32, side: i32| (n + side - 1) / side;
    [of(spec.probes[0], PANE[0]), of(spec.probes[2], PANE[1])]
}

/// Whether one of the changed parts of a square (`side` metres, its parts
/// row by row) is within [`NEW_GROUND_M`] of (x, z) in it.
fn touches(parts: &[bool], side: f32, x: f32, z: f32) -> bool {
    let part = side * SKIP as f32 / super::columns::CELLS as f32;
    let span = |v: f32| {
        let at = |v: f32| ((v / part).floor() as i32).clamp(0, SKIPS as i32 - 1) as usize;
        at(v - NEW_GROUND_M)..=at(v + NEW_GROUND_M)
    };
    span(z).any(|k| span(x).any(|i| parts[k * SKIPS + i]))
}

/// The lowest thing, the ground and the highest thing at (x, z).
fn reach(map: &LightMap, x: f32, z: f32) -> [f32; 3] {
    let Some((c, x, z)) = map.at(x, z) else {
        return [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY];
    };
    let cell = |v: f32| ((v / c.cell_m) as usize).min(super::columns::CELLS - 1);
    let (i, k) = (cell(x), cell(z));
    let ground = c.height(x, z);
    let (mut lo, mut hi) = (ground, ground);
    for s in c.solids(i, k) {
        match s.kind {
            SolidKind::Void => lo = lo.min(s.lo),
            _ => hi = hi.max(s.hi),
        }
    }
    if let Some(w) = c.crown(i, k) {
        hi = hi.max(c.middle(i, k) + w.hi);
    }
    [lo, ground, hi]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small() -> LightGrid {
        let mut g = LightGrid::new(GridSpec {
            cells: &[2.0],
            probes: [8; 3],
            ..GridSpec::BROWSER
        });
        g.take_patches();
        g
    }

    #[test]
    fn settled_directions_sleep_until_the_light_changes() {
        let mut g = small();
        let light = [[1.0; 3], [1.0; 3], [0.0; 3]];
        g.levels[0].flags[0] = MOVING | AGAIN;
        g.levels[0].light[0][4][1] = pack([100.0; 3]);
        let (distance, changed) = g.show(0, 0, 0.1, 1.0, &light);
        assert!(distance > 0.0);
        assert_eq!(changed, 1 << 4);
        assert_eq!(g.levels[0].flags[0], AGAIN | (1 << 4));
        assert_eq!(g.show(0, 0, 1.0, 1.0, &light), (0.0, 1 << 4));
        assert_eq!(g.levels[0].flags[0], AGAIN);
        let at = g.layout.texel(0, 4, [0; 3]);
        assert_eq!(unpack(g.texels[at]), [100.0; 3]);
        g.forget_key();
        assert_eq!(g.levels[0].flags[0], MOVING | AGAIN);
        g.show(0, 0, 1.0, 1.0, &light);
        assert_eq!(g.texels[at], 0);
    }

    #[test]
    fn a_fade_below_the_smallest_exponent_settles_without_waking_its_pane() {
        let mut g = small();
        let step = 1.0 / (1u32 << 24) as f32;
        let at = g.layout.texel(0, 0, [0; 3]);
        let dark = [[0.0; 3]; 3];
        let share = 1.0 - (-TICK_S / FOLLOW_S).exp();
        for (start, end) in [(16., 0.), (0., 8.)] {
            let mut light = dark;
            light[2] = [end * step; 3];
            g.levels[0].flags[0] = 1;
            g.texels[at] = pack([start * step; 3]);
            assert_eq!(g.show(0, 0, share, FASTEST * TICK_S, &light), (0.0, 1));
            assert_eq!(unpack(g.texels[at]), light[2]);
            assert_eq!(g.levels[0].flags[0], 0);
        }
        // A visible fade still follows the speed limit.
        g.levels[0].flags[0] = 1;
        g.texels[at] = pack([1.; 3]);
        assert!(g.show(0, 0, share, FASTEST * TICK_S, &dark).0 > 0.0);
        assert!(unpack(g.texels[at])[0] > 0.97);
        assert_eq!(g.levels[0].flags[0], 1);
    }

    #[test]
    fn rounded_black_and_saturated_white_do_not_keep_a_pane_awake() {
        let mut g = small();
        for value in [1e-8, 1e6] {
            let light = [[0.0; 3], [0.0; 3], [value; 3]];
            g.levels[0].flags[0] = MOVING;
            g.show(0, 0, 1.0, 1.0, &light);
            g.take_patches();
            g.levels[0].flags[0] = MOVING;
            assert_eq!(g.show(0, 0, 0.1, 1.0, &light), (0.0, 0));
            assert_eq!(g.levels[0].flags[0], 0);
            assert!(g.take_patches().is_empty());
        }
    }
}
