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
//!   the geometry changed, the probes go round again.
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

use super::columns::{Columns, SolidKind};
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
/// … or when the cloud cover, the wetness or the snow changed by this.
const WEATHER_STEP: f32 = 0.04;
/// The shown light follows the measured in about this time (s) …
const FOLLOW_S: f32 = 0.4;
/// … and changes in a second at most by this share of the brighter of the
/// two.
pub const FASTEST: f32 = 0.6;
/// The grid takes over from the flat light in this time (s).
const TAKE_OVER_S: f32 = 1.5;
/// The sources' strength is added up anew from this change on (share).
const STRENGTH_STEP: f32 = 0.004;
/// Cells over which a level fades into the next, sideways and up, as the
/// rider moves: nothing jumps when the window does, and a probe new in it
/// is not seen yet.
pub const FADE: [f32; 3] = [4.0, 2.0, 4.0];
/// Probes farther than this many cells above everything are "in the air".
const NEAR_CELLS: f32 = 1.6;

/// A probe to measure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub level: u8,
    /// All rays, or the few of the first time.
    pub full: bool,
    /// Its number along x, y, z, counted from the map's origin.
    pub probe: IVec3,
    /// Under which light it is measured: what comes back after a jump of
    /// the time does not count any more.
    epoch: u8,
}

const MOVING: u8 = 1;
/// Deep inside something solid.
const CLOSED: u8 = 2;
/// The last round changed its light: once more.
const AGAIN: u8 = 4;
/// Changes that ask for another round, as a share of the probe's light:
/// after the first round with all rays (the few of the round before were
/// noisier), and from then on.
const FIRST_CHANGE: f32 = 0.12;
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
    epoch: Vec<u8>,
    flags: Vec<u8>,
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
    epoch: u8,
    started: bool,
    /// All probes near something are measured at least once.
    filled: bool,
    known: Vec<Known>,
    /// Probes to measure, the most urgent last.
    queue: Vec<u32>,
    stale: bool,
    /// The batch being measured, and what is known of it already.
    half: Vec<Job>,
    /// How long the queue is when everything near something is measured
    /// once, and when the most urgent is done.
    fill_end: usize,
    core_end: usize,
    known_half: Vec<Option<Measured>>,
    /// Nothing is left to do.
    idle: bool,
    // --- What is shown.
    layout: Layout,
    texels: Vec<u32>,
    /// Where the texture was written since last asked.
    dirty: Dirty,
    /// Where the rider is (map metres): the levels fade out around them, not
    /// around their window, which moves a whole cell at a time.
    middle: Vec3,
    mix: f32,
    /// The sky's mean and the key light the shown light was added up with.
    strength: Option<[[f32; 3]; 2]>,
    moving: Vec<u32>,
    sweep: Vec<u32>,
    sweep_s: f32,
    waited_s: f32,
}

const SLOT_BITS: u32 = 28;
/// In the queue: with all rays.
const FULL: u32 = 1 << 27;
const SLOT: u32 = FULL - 1;
/// Distances the queue tells apart (cells).
const RINGS: usize = 32;
/// Steps of urgency while riding: the distance in cells …
const KEYS: usize = RINGS + 16;
/// … and what is added to it: a coarser level can wait, so can another
/// bounce, and light from a little beside the sun; the longer ago, the less.
const COARSER: i32 = 4;
const BOUNCE: i32 = 5;
const OLD: i32 = 3;
const OLDER: i32 = 4;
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
                sky: super::trace::Sky::Even([0.0; 3]),
                weather: Default::default(),
                beyond: [0.1; 3],
            },
            epoch: 0,
            started: false,
            filled: false,
            known: Vec::new(),
            queue: Vec::new(),
            stale: true,
            half: Vec::new(),
            fill_end: 0,
            core_end: 0,
            known_half: Vec::new(),
            idle: false,
            layout,
            texels: vec![0; layout.texels()],
            dirty: Dirty::all(&layout),
            middle: Vec3::ZERO,
            mix: 0.0,
            strength: None,
            moving: Vec::new(),
            sweep: Vec::new(),
            sweep_s: 0.0,
            waited_s: 0.0,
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
            .map(|l| l.light.len() * (48 + 3) + l.columns.len() * 12)
            .sum();
        probes
            + self.texels.len() * 4
            + (self.queue.capacity() + self.moving.capacity() + self.sweep.capacity()) * 4
    }

    // --- Where -------------------------------------------------------------

    /// Brings the grid to the rider at `p` (map metres), takes the light
    /// and the map's changes in. Call before [`LightGrid::batch`];
    /// [`LightGrid::work`] does.
    pub fn follow(&mut self, map: &LightMap, light: &Lighting, p: Vec3) {
        self.relight(map, light);
        self.geometry(map);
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
        let p = self.levels[i].at(probe);
        // In a tunnel and deep in the ground it is dark until light is
        // found: the coarser level may only know the land above, and light
        // once believed takes many bounces to die out.
        let [lo, ground, _] = self.levels[i].columns[self.levels[i].column(probe.x, probe.z)];
        let dark = lo < ground - 1.0 && p.y < ground || p.y < ground - self.levels[i].cell;
        let six: [Parts; 6] = std::array::from_fn(|f| {
            if dark {
                return [[0.0; 3]; 2];
            }
            let mut faces = [0.0; 6];
            faces[f] = 1.0;
            self.levels[i + 1..]
                .iter()
                .find_map(|l| l.mixed(p, faces))
                .unwrap_or_else(|| self.source.open(super::trace::SIX[f]))
        });
        let l = &mut self.levels[i];
        let s = l.slot(l.wrap(probe));
        l.light[s] = six.map(|d| d.map(pack));
        l.rounds[s] = 0;
        l.epoch[s] = self.epoch;
        l.flags[s] = 0;
        if let Some(strength) = self.strength {
            self.show(i, s, |_, want| want, &strength);
        }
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
        // The same squares, counted from the new origin.
        for (_, x, z, c) in &mut self.known {
            let side = c.side_m();
            *x -= (by.x / side).round() as i32;
            *z -= (by.z / side).round() as i32;
        }
        self.stale = true;
    }

    /// Takes in what is new in the map: the probes there are measured
    /// again.
    fn geometry(&mut self, map: &LightMap) {
        let mut now: Vec<Known> = Vec::with_capacity(self.known.len());
        let mut changed = Vec::new();
        for (near, w) in [(true, &map.near), (false, &map.far)] {
            for (i, c) in w.slots.iter().enumerate() {
                let Some(c) = c else { continue };
                let (x, z) = (w.x0 + i as i32 % w.w, w.z0 + i as i32 / w.w);
                let same = self
                    .known
                    .iter()
                    .any(|k| (k.0, k.1, k.2) == (near, x, z) && Arc::ptr_eq(&k.3, c));
                if !same {
                    changed.push(([x as f32 * w.side, z as f32 * w.side], w.side));
                }
                now.push((near, x, z, c.clone()));
            }
        }
        self.known = now;
        if !self.started {
            return;
        }
        let old = self.epoch.wrapping_sub(1);
        for ([x0, z0], side) in changed {
            self.stale = true;
            for l in &mut self.levels {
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
                        for y in 0..l.n.y {
                            let s = l.slot(l.wrap(IVec3::new(x, y, z)));
                            l.rounds[s] = l.rounds[s].min(u8::from(self.filled));
                            l.epoch[s] = old;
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
            self.source = new;
            return;
        }
        let was = &self.source;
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
        if how >= 1.0 && (ready || how >= JUMP_DEG / TURN_DEG) {
            self.source = new;
            self.epoch = self.epoch.wrapping_add(1);
            self.stale = true;
        }
    }

    // --- Measuring ---------------------------------------------------------

    /// Finds what is to do, the most urgent last.
    fn plan(&mut self) {
        // Buckets: what the first fill needs (from coarse to fine: the
        // finer levels read the coarser ones; then by distance), what is
        // near something by its urgency, the empty air.
        let levels = self.levels.len();
        let (keys, air) = (levels * RINGS, levels * RINGS + KEYS);
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); air + 2 * RINGS];
        for (i, l) in self.levels.iter().enumerate() {
            let mid = (l.n / 2).with_y(self.spec.below);
            for z in 0..l.n.z {
                for x in 0..l.n.x {
                    let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                    for (dx, dz) in (-1..=1).flat_map(|a| (-1..=1).map(move |b| (a, b))) {
                        let (a, b) = (x + dx, z + dz);
                        if (0..l.n.x).contains(&a) && (0..l.n.z).contains(&b) {
                            let c = l.columns[l.column(l.min.x + a, l.min.z + b)];
                            lo = lo.min(c[0]);
                            hi = hi.max(c[2]);
                        }
                    }
                    let away = (x - mid.x).abs().max((z - mid.z).abs());
                    for y in 0..l.n.y {
                        let probe = l.min + IVec3::new(x, y, z);
                        let s = l.slot(l.wrap(probe));
                        let h = l.phase.y + probe.y as f32 * l.cell;
                        let near = h > lo - NEAR_CELLS * l.cell && h < hi + NEAR_CELLS * l.cell;
                        let closed = l.flags[s] & CLOSED != 0;
                        let again = l.flags[s] & AGAIN != 0 && l.rounds[s] < self.spec.rounds;
                        let new = l.rounds[s] == 0;
                        let old = l.epoch[s] != self.epoch;
                        let ring = (away.max((y - mid.y).abs()) as usize).min(RINGS - 1);
                        let mut full = 0;
                        let bucket = if near && new && !self.filled {
                            (levels - 1 - i) * RINGS + ring
                        } else if near && (new || old || !closed && (l.rounds[s] < 2 || again)) {
                            // New ones of a coarser level come at once, but
                            // with few rays: the finer level lives on them
                            // where it is not measured yet.
                            let quick = new && i > 0;
                            full = if quick { 0 } else { FULL };
                            let later = if quick {
                                -(KEYS as i32)
                            } else if new {
                                0
                            } else if old {
                                let age = i32::from(self.epoch.wrapping_sub(l.epoch[s]));
                                OLD - OLDER * (age - 1)
                            } else {
                                BOUNCE
                            };
                            let key = ring as i32 + COARSER * i as i32 + later;
                            keys + (key.max(0) as usize).min(KEYS - 1)
                        } else if new {
                            air + ring
                        } else if old {
                            air + RINGS + ring
                        } else {
                            continue;
                        };
                        buckets[bucket].push((i as u32) << SLOT_BITS | full | s as u32);
                    }
                }
            }
        }
        // They are in the new order again.
        self.half.clear();
        self.known_half.clear();
        self.queue.clear();
        for (i, b) in buckets.iter().enumerate().rev() {
            self.queue.extend(b.iter().rev());
            if i == keys + CORE {
                self.core_end = self.queue.len();
            }
            if i == keys {
                self.fill_end = self.queue.len();
            }
        }
        self.stale = false;
        self.idle = self.queue.is_empty();
    }

    /// The number of the probe that is in slot `s` of level `l` now.
    fn probe(l: &Level, s: usize) -> IVec3 {
        let s = s as i32;
        let w = IVec3::new(s % l.n.x, s / l.n.x % l.n.y, s / (l.n.x * l.n.y));
        l.min + (w - l.min).rem_euclid(l.n)
    }

    /// The next probes to measure ([`BATCH`] at most; none: all is done).
    pub fn batch(&mut self) -> Vec<Job> {
        if self.stale || self.queue.is_empty() && !self.idle {
            self.plan();
        }
        self.filled |= self.queue.len() <= self.fill_end && !self.known.is_empty();
        let from = self.queue.len().saturating_sub(BATCH);
        self.queue
            .drain(from..)
            .rev()
            .map(|v| {
                let level = v >> SLOT_BITS;
                let l = &self.levels[level as usize];
                Job {
                    level: level as u8,
                    full: v & FULL != 0,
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
        if l.epoch[s] != self.epoch {
            // Another light: its bounces count anew.
            l.rounds[s] = l.rounds[s].min(2);
        }
        // With all rays at once, on the coarser level's light: that was the
        // round of few rays.
        let first = job.full && l.rounds[s] == 0;
        l.rounds[s] = l.rounds[s].saturating_add(1 + u8::from(first));
        l.epoch[s] = self.epoch;
        let Some(m) = got else {
            l.flags[s] |= CLOSED;
            return;
        };
        l.flags[s] &= !(CLOSED | AGAIN);
        let strength = self.strength.unwrap_or([[1.0; 3]; 2]);
        let (mut change, mut sum) = (0.0f32, 0.0f32);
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
            2 => FIRST_CHANGE,
            _ => CHANGE,
        };
        if change > limit * sum.max(DARK * open) {
            l.flags[s] |= AGAIN;
        }
        l.light[s] = m.six.map(|d| d.map(pack));
        if l.flags[s] & MOVING == 0 {
            l.flags[s] |= MOVING;
            self.moving.push((i as u32) << SLOT_BITS | s as u32);
        }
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

    /// Whether every probe near something was measured since the start or the
    /// last jump to another place.
    pub fn filled(&self) -> bool {
        self.filled
    }

    /// Whether everything is measured under the present light.
    pub fn settled(&mut self) -> bool {
        if self.stale || self.queue.is_empty() && !self.idle {
            self.plan();
        }
        self.queue.is_empty() && self.half.is_empty()
    }

    /// Probes waiting in the present round.
    pub fn waiting(&self) -> usize {
        self.queue.len() + self.half.len() - self.known_half.len()
    }

    // --- Showing -----------------------------------------------------------

    /// Moves the shown light of a probe by `how` (shown, wanted) → shown.
    /// Whether it is there.
    #[inline]
    fn show(
        &mut self,
        i: usize,
        s: usize,
        how: impl Fn([f32; 3], [f32; 3]) -> [f32; 3],
        strength: &[[f32; 3]; 2],
    ) -> bool {
        let l = &self.levels[i];
        let n = self.layout.probes;
        let s32 = s as u32;
        let cell = [s32 % n[0], s32 / n[0] % n[1], s32 / (n[0] * n[1])];
        let mut there = true;
        for (f, parts) in l.light[s].iter().enumerate() {
            let [sky, key] = parts.map(unpack);
            let want: [f32; 3] =
                std::array::from_fn(|j| sky[j] * strength[0][j] + key[j] * strength[1][j]);
            let goal = pack(want);
            let at = self.layout.texel(i as u32, f as u32, cell);
            let old = self.texels[at];
            if old == goal {
                continue;
            }
            let mut new = pack(how(unpack(old), want));
            if new == old {
                // Less than a step of the format: there.
                new = goal;
            }
            there &= new == goal;
            self.layout
                .put(&mut self.texels, i as u32, f as u32, cell, new);
            self.dirty.add(i, cell);
        }
        there
    }

    /// Moves the shown light on by `dt` seconds under `light` (its strength
    /// counts at once, its direction when the probes were measured), at
    /// most `probes` probes in this call.
    pub fn blend(&mut self, light: &Lighting, dt: f32, probes: usize) {
        if !self.started {
            return;
        }
        let now = strength(light);
        // Before the grid counts, the light may jump.
        let cut = self.mix <= 0.0;
        if self.filled {
            self.mix = (self.mix + dt / TAKE_OVER_S).min(1.0);
        }
        self.waited_s += dt;
        if self.strength.is_none_or(|was| differs(&was, &now)) {
            self.strength = Some(now);
            // All of them; those on their way already stay in their turn.
            for (i, l) in self.levels.iter_mut().enumerate() {
                for (s, f) in l.flags.iter_mut().enumerate() {
                    if *f & MOVING == 0 {
                        *f |= MOVING;
                        self.moving.push((i as u32) << SLOT_BITS | s as u32);
                    }
                }
            }
        }
        let strength = self.strength.unwrap_or(now);
        for _ in 0..probes {
            if self.sweep.is_empty() {
                if self.waited_s <= 0.0 && !cut {
                    // This time is spent.
                    break;
                }
                std::mem::swap(&mut self.sweep, &mut self.moving);
                self.sweep_s = self.waited_s;
                self.waited_s = 0.0;
            }
            let Some(v) = self.sweep.pop() else { break };
            let (i, s) = ((v >> SLOT_BITS) as usize, (v & SLOT) as usize);
            let dt = self.sweep_s;
            let share = 1.0 - (-dt / FOLLOW_S).exp();
            let there = self.show(
                i,
                s,
                |a, b| {
                    if cut {
                        return b;
                    }
                    let most = |c: [f32; 3]| c[0].max(c[1]).max(c[2]);
                    let far = most(std::array::from_fn(|j| (b[j] - a[j]).abs()));
                    let limit = FASTEST * dt * most(a).max(most(b));
                    let k = share.min(limit / far.max(1e-9));
                    std::array::from_fn(|j| a[j] + (b[j] - a[j]) * k)
                },
                &strength,
            );
            if there {
                self.levels[i].flags[s] &= !MOVING;
            } else {
                self.moving.push(v);
            }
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

    /// The parts of the texture written since the last call (all of it the
    /// first time). They belong to [`LightGrid::views`] of the same moment:
    /// a step puts new probes in the place of old ones.
    pub fn take_patches(&mut self) -> Vec<Patch> {
        self.dirty.take(&self.layout, &self.texels)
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
        let strength = [light.sky.mean(), light.key.map_or([0.0; 3], |k| k.white)];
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
                            std::array::from_fn(|j| a[j] * strength[0][j] + b[j] * strength[1][j])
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
                let k = w * c * c;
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

/// How strong the light's two sources are.
fn strength(light: &Lighting) -> [[f32; 3]; 2] {
    let key = light.key.filter(|k| k.dir.y > 0.0);
    [light.sky.mean(), key.map_or([0.0; 3], |k| k.white)]
}

fn differs(a: &[[f32; 3]; 2], b: &[[f32; 3]; 2]) -> bool {
    let most = b.iter().flatten().fold(0.0f32, |m, v| m.max(*v));
    let far = a
        .iter()
        .flatten()
        .zip(b.iter().flatten())
        .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
    far > STRENGTH_STEP * most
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
