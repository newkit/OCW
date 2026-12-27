//! The work behind the drawn light grid, without Bevy: the light's geometry
//! around the rider from the package's tiles ([`ocw_world::light::map`]),
//! the probes in it ([`ocw_world::light::grid`]) and what of them the
//! graphics card is missing.
//!
//! [`Engine::step`] goes on within a budget. What the rider sees first comes
//! first: at the start the geometry, from the rider outwards, then the
//! probes; on a ride both share the time. A square of the map is made anew
//! when the look of a tile it shows changed (the season) or a neighbour tile
//! came whose houses and trees reach into it.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bevy::platform::time::Instant;
use ocw_world::WorldPackage;
use ocw_world::light::grid::{GridSpec, LevelView};
use ocw_world::light::map::{BlockKey, Reach};
use ocw_world::light::raster::{Around, ColumnsJob, NEIGHBOURS};
use ocw_world::light::shapes::{REACH_M, ShapesJob};
use ocw_world::light::texels::Patch;
use ocw_world::light::trace::Lighting;
use ocw_world::light::{LightGrid, LightLook, LightMap, TileShapes};
use ocw_world::package::TileKey;

/// The map's metres are counted anew when the rider is this far from their
/// origin (m): `f32` stays exact to a millimetre.
const NEW_ORIGIN_M: f32 = 8_000.0;
/// Steps of a piece of a square's columns (about 1 ms, 5 ms in a browser).
const PIECE: usize = if cfg!(target_arch = "wasm32") {
    8_000
} else {
    40_000
};
/// While riding, new geometry takes at most this share of the time.
const GEOMETRY_SHARE: f32 = 0.6;
/// The probes start when the 1 m blocks and the tiles this near are there
/// (m): the first ones shown lie within.
const FIRST_M: [f64; 2] = [60.0, 140.0];
/// The whole grid may be shown anew this often a second: it bounds what is
/// sent (22 MB a second, 5 in the browser) when all the light changes fast.
const SWEEPS: f32 = 8.0;

/// How much a step may do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Budget {
    /// This long.
    Time(Duration),
    /// The same on every machine, however long it takes (pictures, videos,
    /// tests): all of the geometry, at the start the probes round the rider
    /// with all their bounces, shown at once, and this many a step from then
    /// on.
    Probes(usize),
}

/// The size of a grid and of the map it measures in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size {
    pub grid: GridSpec,
    pub reach: Reach,
}

impl Size {
    /// This platform's.
    pub const HERE: Self = if cfg!(target_arch = "wasm32") {
        Self::BROWSER
    } else {
        Self::DESKTOP
    };
    pub const DESKTOP: Self = Self {
        grid: GridSpec::DESKTOP,
        reach: Reach::DESKTOP,
    };
    pub const BROWSER: Self = Self {
        grid: GridSpec::BROWSER,
        reach: Reach::BROWSER,
    };
}

/// What a step works on.
#[derive(Clone)]
pub struct Order {
    pub pkg: Arc<WorldPackage>,
    pub look: Arc<LightLook>,
    /// Counts the looks.
    pub look_version: u64,
    /// Another number: another world or package, everything starts anew.
    pub scene: u64,
    /// The rider (or whoever is looked at) in the package's metres.
    pub at: [f64; 3],
    pub light: Lighting,
    /// Seconds since the last order.
    pub dt: f32,
    pub budget: Budget,
}

/// What a step hands to the shaders. Views and patches belong together.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    pub scene: u64,
    /// The map's (0, 0) in the package's metres (x, z).
    pub origin: [f64; 2],
    /// Where the levels are (map metres).
    pub views: Vec<LevelView>,
    /// Where they fade out around (map metres).
    pub middle: bevy::math::Vec3,
    /// How much the grid counts yet (0 – 1).
    pub mix: f32,
    /// All the land was there, the probes round the rider have all their
    /// bounces and the grid counts in full (since the start in this place).
    pub ready: bool,
    pub patches: Vec<Patch>,
    pub stats: Stats,
}

/// What the engine did and holds (`light.grid`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Stats {
    /// Milliseconds of the step.
    pub ms: f32,
    /// Of that step, blending and assembling the texture patches (ms).
    pub show_ms: f32,
    pub blend: ocw_world::light::grid::BlendWork,
    pub probes: usize,
    /// Probes waiting, and those of whose light nobody misses anything.
    pub waiting: [usize; 2],
    /// Squares of the map there and wanted.
    pub squares: [usize; 2],
    /// Bytes of the map, the tiles' shapes and the grid.
    pub bytes: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Square {
    Near(BlockKey),
    Far(TileKey),
}

/// The tiles a square shows and the look they had.
type Sources = Vec<(TileKey, u64)>;

struct Shaping {
    key: TileKey,
    version: u64,
    pkg: Arc<WorldPackage>,
    look: Arc<LightLook>,
    job: ShapesJob,
}

struct Drawing {
    square: Square,
    of: Sources,
    /// The square's tile first.
    tiles: Vec<Arc<TileShapes>>,
    job: ColumnsJob,
}

/// The light around one rider.
pub struct Engine {
    size: Size,
    scene: Option<u64>,
    map: LightMap,
    grid: LightGrid,
    shapes: BTreeMap<TileKey, (u64, Arc<TileShapes>)>,
    built: BTreeMap<Square, Sources>,
    shaping: Option<Shaping>,
    drawing: Option<Drawing>,
    /// The geometry round the rider is there ([`FIRST_M`]): the probes may
    /// start.
    open: bool,
    /// All of it was there once.
    whole: bool,
    /// Something was shown.
    shown: bool,
    /// What showing the light took in the last step.
    showing: Duration,
    squares: [usize; 2],
}

/// Distance of `v` from the span of `size` at `lo`.
fn gap(v: f64, lo: f64, size: f64) -> f64 {
    (lo - v).max(v - lo - size).max(0.0)
}

impl Engine {
    pub fn new(size: Size) -> Self {
        Self {
            size,
            scene: None,
            map: LightMap::new(TileKey { x: 0, z: 0 }, 1000.0, size.reach),
            grid: LightGrid::new(size.grid),
            shapes: BTreeMap::new(),
            built: BTreeMap::new(),
            shaping: None,
            drawing: None,
            open: false,
            whole: false,
            shown: false,
            showing: Duration::ZERO,
            squares: [0; 2],
        }
    }

    pub fn grid(&self) -> &LightGrid {
        &self.grid
    }

    pub fn map(&self) -> &LightMap {
        &self.map
    }

    /// Goes on with `o` within its budget.
    pub fn step(&mut self, o: &Order) -> Shown {
        let t0 = Instant::now();
        self.place(o);
        let p = self.map.local(o.at);
        let mut stats = Stats::default();
        match o.budget {
            Budget::Time(time) => {
                // Showing it belongs to the time.
                let time = time.saturating_sub(self.showing);
                while !self.open && t0.elapsed() < time {
                    self.open = !self.geometry(o, true);
                }
                if self.open {
                    // The first light first, then the land farther off.
                    let share = if self.grid.filled() || self.map.is_empty() {
                        GEOMETRY_SHARE
                    } else {
                        0.0
                    };
                    let geometry = time.mul_f32(share);
                    while t0.elapsed() < geometry {
                        if !self.geometry(o, false) {
                            self.whole = true;
                            break;
                        }
                    }
                    let more = || t0.elapsed() < time;
                    let w = self.grid.work_while(&self.map, &o.light, p, more);
                    stats.probes = w.probes;
                }
            }
            Budget::Probes(n) => {
                while self.geometry(o, false) {}
                (self.open, self.whole) = (true, true);
                while !self.grid.measured() && !self.map.is_empty() {
                    let w = self.grid.work(&self.map, &o.light, p, 1024);
                    stats.probes += w.probes;
                    if w.probes == 0 {
                        break;
                    }
                }
                stats.probes += self.grid.work(&self.map, &o.light, p, n).probes;
            }
        }
        let began = Instant::now();
        if self.open {
            let probes: i32 = self.size.grid.probes.iter().product();
            let all = probes as f32 * self.size.grid.cells.len() as f32;
            let some = all * SWEEPS * o.dt.clamp(0.004, 0.1);
            stats.blend = self.grid.blend_counted(&o.light, o.dt, some as usize);
            if !self.shown && matches!(o.budget, Budget::Probes(_)) {
                self.grid.show_at_once();
            }
            self.shown |= self.grid.mix() > 0.0;
        }
        let patches = self.grid.take_patches();
        self.showing = began.elapsed();
        stats.waiting = self.grid.waiting();
        stats.squares = self.squares;
        stats.bytes = self.map.bytes()
            + self.grid.bytes()
            + self.shapes.values().map(|s| s.1.bytes()).sum::<usize>();
        Shown {
            scene: o.scene,
            origin: self.map.origin.origin(f64::from(self.map.tile_m)),
            views: self.grid.views().collect(),
            middle: self.grid.middle(),
            mix: self.grid.mix(),
            ready: self.whole && self.grid.ready(),
            patches,
            stats: Stats {
                ms: t0.elapsed().as_secs_f32() * 1000.0,
                show_ms: self.showing.as_secs_f32() * 1000.0,
                ..stats
            },
        }
    }

    /// Brings the map to the rider: a new one in another scene, a new
    /// origin far from the old one, the squares and tiles left behind
    /// dropped.
    fn place(&mut self, o: &Order) {
        let size = f64::from(o.pkg.tile_size_m);
        let here = TileKey::containing([o.at[0], o.at[2]], size);
        if self.scene != Some(o.scene) {
            *self = Self {
                scene: Some(o.scene),
                shown: self.shown,
                map: LightMap::new(here, o.pkg.tile_size_m, self.size.reach),
                ..Self::new(self.size)
            };
        }
        let p = self.map.local(o.at);
        if p.x.abs().max(p.z.abs()) > NEW_ORIGIN_M {
            let by = self.map.rebase(here);
            self.grid.rebase(by);
        }
        let p = self.map.local(o.at);
        self.map.follow(p);
        let r = self.size.reach.far;
        let kept = |k: &TileKey| (k.x - here.x).abs().max((k.z - here.z).abs()) <= r;
        self.shapes.retain(|k, _| kept(k));
        if self.shaping.as_ref().is_some_and(|s| !kept(&s.key)) {
            self.shaping = None;
        }
        let wanted = self.wanted(o, here);
        self.built.retain(|k, _| wanted.contains(k));
        if self
            .drawing
            .as_ref()
            .is_some_and(|d| !wanted.contains(&d.square))
        {
            self.drawing = None;
        }
        // Somewhere else: the geometry first again.
        let mine = wanted.iter().find(|s| matches!(s, Square::Near(_)));
        self.open &= mine.is_none_or(|m| self.built.contains_key(m));
        self.squares = [self.built.len(), wanted.len()];
    }

    /// The squares the map covers whose tile is there: those the first light
    /// needs, then the others, each nearest first, the fine ones before the
    /// coarse.
    fn wanted(&self, o: &Order, here: TileKey) -> Vec<Square> {
        let (at, size) = ([o.at[0], o.at[2]], f64::from(o.pkg.tile_size_m));
        let (near, far) = (self.size.reach.near, self.size.reach.far);
        let ring = |r: i32| (-r..=r).flat_map(move |z| (-r..=r).map(move |x| (x, z)));
        let block = size / f64::from(ocw_world::light::columns::BLOCKS_PER_TILE);
        let mine = |v: f64| (v / block).floor() as i32;
        let blocks = ring(near)
            .map(|(x, z)| BlockKey {
                x: mine(at[0]) + x,
                z: mine(at[1]) + z,
            })
            .filter(|b| o.pkg.tiles.contains_key(&b.tile().0))
            .map(Square::Near);
        let tiles = ring(far)
            .map(|(x, z)| TileKey {
                x: here.x + x,
                z: here.z + z,
            })
            .filter(|k| o.pkg.tiles.contains_key(k))
            .map(Square::Far);
        let away = |s: &Square| {
            let ([x, z], side) = corner(s, size);
            gap(at[0], x, side).hypot(gap(at[1], z, side))
        };
        let mut b: Vec<Square> = blocks.collect();
        let mut t: Vec<Square> = tiles.collect();
        b.sort_by(|a, b| away(a).total_cmp(&away(b)));
        t.sort_by(|a, b| away(a).total_cmp(&away(b)));
        b.extend(t);
        // What the first light needs before all (the sort keeps the rest's
        // order).
        b.sort_by_key(|s| !first(s, away(s)));
        b
    }

    /// The tiles whose things a square shows: its own and the neighbours
    /// that reach into it, as far as they are there. A coarse square away
    /// from the rider does without the neighbours' few metres.
    fn sources(&self, o: &Order, here: TileKey, s: &Square) -> Sources {
        let size = f64::from(o.pkg.tile_size_m);
        let own = tile_of(s);
        let mut out = vec![(own, o.look_version)];
        if matches!(s, Square::Far(k) if *k != here) {
            return out;
        }
        let ([x, z], side) = corner(s, size);
        let reach = self.size.reach.far;
        for (dx, dz) in NEIGHBOURS {
            let k = TileKey {
                x: own.x + dx,
                z: own.z + dz,
            };
            let [tx, tz] = k.origin(size);
            // Between the two spans on each axis.
            let apart = |a: f64, b: f64| (b - a - side).max(a - b - size).max(0.0);
            if apart(x, tx).max(apart(z, tz)) < f64::from(REACH_M)
                && (k.x - here.x).abs().max((k.z - here.z).abs()) <= reach
                && o.pkg.tiles.contains_key(&k)
            {
                out.push((k, o.look_version));
            }
        }
        out
    }

    /// A piece of geometry; false: all of it (`first`: what the first light
    /// needs) is there.
    fn geometry(&mut self, o: &Order, first: bool) -> bool {
        if let Some(s) = &mut self.shaping {
            if s.job.step(&s.pkg, s.pkg.graph.as_deref(), &s.look)
                && let Some(s) = self.shaping.take()
            {
                self.shapes
                    .insert(s.key, (s.version, Arc::new(s.job.done())));
            }
            return true;
        }
        if let Some(d) = &mut self.drawing {
            let around = Around::new(&d.tiles[0], |k| {
                d.tiles[1..].iter().find(|t| t.key == k).map(|t| &**t)
            });
            if let Some(c) = d.job.step(&around, PIECE)
                && let Some(d) = self.drawing.take()
            {
                let c = Arc::new(c);
                match d.square {
                    Square::Near(k) => self.map.put_near(k, c),
                    Square::Far(k) => self.map.put_far(k, c),
                };
                self.built.insert(d.square, d.of);
            }
            return true;
        }
        self.next_piece(o, first)
    }

    /// Chooses what is made next; false: nothing is missing.
    fn next_piece(&mut self, o: &Order, only_first: bool) -> bool {
        let here = TileKey::containing([o.at[0], o.at[2]], f64::from(o.pkg.tile_size_m));
        let wanted = self.wanted(o, here);
        let (at, size) = ([o.at[0], o.at[2]], f64::from(o.pkg.tile_size_m));
        for s in &wanted {
            let ([x, z], side) = corner(s, size);
            let away = gap(at[0], x, side).hypot(gap(at[1], z, side));
            if only_first && !first(s, away) {
                return false;
            }
            let of = self.sources(o, here, s);
            let there = self.built.get(s);
            if there.is_some_and(|b| of.iter().all(|t| b.contains(t))) {
                continue;
            }
            let has = |t: &(TileKey, u64)| self.shapes.get(&t.0).is_some_and(|s| s.0 == t.1);
            if let Some(&(key, version)) = of.iter().find(|t| !has(t)) {
                let Some(job) = ShapesJob::new(&o.pkg, key) else {
                    continue;
                };
                self.shaping = Some(Shaping {
                    key,
                    version,
                    pkg: o.pkg.clone(),
                    look: o.look.clone(),
                    job,
                });
                return true;
            }
            let tiles: Vec<_> = of.iter().map(|t| self.shapes[&t.0].1.clone()).collect();
            let job = match s {
                Square::Near(k) => ColumnsJob::near(&tiles[0], k.tile().1),
                Square::Far(_) => ColumnsJob::far(&tiles[0]),
            };
            self.drawing = Some(Drawing {
                square: *s,
                of,
                tiles,
                job,
            });
            return true;
        }
        false
    }
}

/// Whether the first light needs the square, `away` metres from the rider.
fn first(s: &Square, away: f64) -> bool {
    match s {
        Square::Near(_) => away < FIRST_M[0],
        Square::Far(_) => away < FIRST_M[1],
    }
}

fn tile_of(s: &Square) -> TileKey {
    match s {
        Square::Near(b) => b.tile().0,
        Square::Far(k) => *k,
    }
}

/// A square's corner (package metres) and its side.
fn corner(s: &Square, size: f64) -> ([f64; 2], f64) {
    match s {
        Square::Near(b) => {
            let side = size / f64::from(ocw_world::light::columns::BLOCKS_PER_TILE);
            ([f64::from(b.x) * side, f64::from(b.z) * side], side)
        }
        Square::Far(k) => (k.origin(size), size),
    }
}
