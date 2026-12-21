//! Regional weather (spec 4.7.5 *E6*, W6 (b)): on a long ride the weather
//! changes along the way. The world is cut into 25 km cells on a UTM grid
//! of the room's zone ([`CellKey`]); each cell has its own weather – the
//! real weather of its middle, or its own run of the seeded simulation
//! ([`simulated_cell`]) –, while a preset or the room's custom weather
//! holds in every cell. A rider sees the cells around it blended over
//! 5 km at each border ([`weights`], [`blend`]), so riding from sun into
//! rain has no jump, and the temperature at its own place and altitude
//! ([`TempRef`], [`adjusted_temperature`]).
//!
//! Pure maths: the server and every client compute the same weather from
//! the same cells (the server for the physics, the client for its
//! prediction and the picture).

use crate::ground::Ground;
use crate::session::{ClimateAir, SessionWeather, held_by_precip};
use crate::state::WeatherState;

/// A cell's side (m).
pub const CELL_M: f64 = 25_000.0;
/// Neighbouring cells are blended over this band, half on each side of
/// their border (m).
pub const BLEND_M: f64 = 5_000.0;
/// The cells within this distance of a rider are kept, fetched and sent
/// (m): its own and the neighbours it will blend into within the next
/// 2.5 km.
pub const REACH_M: f64 = 5_000.0;
/// A cell no rider needs any more is kept this long (s of session time),
/// so a rider riding along a border does not make it come and go.
pub const KEEP_S: f64 = 120.0;
/// A cell's simulation catches up from the simulation's start in steps of
/// this length (s).
const CATCH_UP_STEP_S: f64 = 5.0;

/// A 25 km cell of a UTM zone's grid: the zone (1 – 60, negative on the
/// southern hemisphere) and the cell's index east and north
/// (`floor(easting / 25 km)`, `floor(northing / 25 km)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CellKey {
    pub zone: i8,
    pub east: i32,
    pub north: i32,
}

/// A position on a zone's grid (UTM easting and northing, m).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridPos {
    pub zone: i8,
    pub east_m: f64,
    pub north_m: f64,
}

impl CellKey {
    /// The cell `p` lies in.
    pub fn of(p: GridPos) -> Self {
        Self {
            zone: p.zone,
            east: (p.east_m / CELL_M).floor() as i32,
            north: (p.north_m / CELL_M).floor() as i32,
        }
    }

    /// The cell's middle (easting, northing, m).
    pub fn middle(&self) -> (f64, f64) {
        (
            (f64::from(self.east) + 0.5) * CELL_M,
            (f64::from(self.north) + 0.5) * CELL_M,
        )
    }

    /// The seed of this cell's simulation from the room's `seed`: every
    /// cell its own, the same on every server with the same seed.
    pub fn seed(&self, seed: u64) -> u64 {
        let a = (i64::from(self.zone) as u64) << 48
            ^ ((self.east as u32 as u64) << 24)
            ^ u64::from(self.north as u32);
        (crate::lightning::unit(seed, a, 0x57_45_41) * (1u64 << 53) as f64) as u64
            ^ seed.rotate_left(13)
    }

    /// The neighbour `de` cells east and `dn` north.
    pub fn offset(&self, de: i32, dn: i32) -> Self {
        Self {
            zone: self.zone,
            east: self.east + de,
            north: self.north + dn,
        }
    }
}

/// The cells within `reach_m` of `p`: its own first, then the neighbours
/// whose square comes that close.
pub fn near(p: GridPos, reach_m: f64) -> Vec<CellKey> {
    let own = CellKey::of(p);
    let (lo_e, lo_n) = (f64::from(own.east) * CELL_M, f64::from(own.north) * CELL_M);
    let de = |x: f64, lo: f64| -> Vec<i32> {
        let mut v = vec![0];
        if x - lo < reach_m {
            v.push(-1);
        }
        if lo + CELL_M - x < reach_m {
            v.push(1);
        }
        v
    };
    let mut out = Vec::new();
    for e in de(p.east_m, lo_e) {
        for n in de(p.north_m, lo_n) {
            let k = own.offset(e, n);
            if !out.contains(&k) {
                out.push(k);
            }
        }
    }
    out
}

fn smooth01(x: f64) -> f64 {
    let t = x.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Along one axis: the own cell index with its weight and the neighbour
/// across the nearer border with the rest (0 outside the blend band).
fn axis(x: f64) -> [(i32, f64); 2] {
    let i = (x / CELL_M).floor();
    let lo = i * CELL_M;
    let hi = lo + CELL_M;
    let half = BLEND_M / 2.0;
    let i = i as i32;
    if x - lo < half {
        let s = smooth01((x - lo + half) / BLEND_M);
        [(i, s), (i - 1, 1.0 - s)]
    } else if hi - x < half {
        let s = smooth01((hi - x + half) / BLEND_M);
        [(i, s), (i + 1, 1.0 - s)]
    } else {
        [(i, 1.0), (i, 0.0)]
    }
}

/// The cells a rider at `p` sees and their weights (summing to 1, the
/// heaviest first – its own cell, or at a border the nearer one): one
/// cell inside, two along a border, four at a corner. At a border both
/// sides weigh 0.5; the weights change smoothly over [`BLEND_M`].
pub fn weights(p: GridPos) -> Vec<(CellKey, f32)> {
    let mut out: Vec<(CellKey, f32)> = Vec::with_capacity(4);
    for (e, we) in axis(p.east_m) {
        for (n, wn) in axis(p.north_m) {
            let w = we * wn;
            if w <= 1e-9 {
                continue;
            }
            let k = CellKey {
                zone: p.zone,
                east: e,
                north: n,
            };
            match out.iter_mut().find(|(c, _)| *c == k) {
                Some((_, v)) => *v += w as f32,
                None => out.push((k, w as f32)),
            }
        }
    }
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// What a rider sees of one cell (or the blend of several).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub state: WeatherState,
    pub ground: Ground,
    /// The scene height (m) the cell's pressure holds at (spec 14 Phase
    /// 9, S6).
    pub pressure_y_m: f64,
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// The weighted blend of `parts` (weights summing to 1, in the order of
/// [`weights`]): states eased into each other as in a transition, the
/// ground and the pressure height mixed. `None` without parts.
pub fn blend(parts: &[(Sample, f32)]) -> Option<Sample> {
    let (first, w0) = parts.first()?;
    let mut acc = *first;
    let mut total = *w0;
    for (s, w) in &parts[1..] {
        if *w <= 0.0 {
            continue;
        }
        total += w;
        let k = w / total;
        acc = Sample {
            state: acc.state.lerp(&s.state, k),
            ground: Ground {
                water_mm: mix(acc.ground.water_mm, s.ground.water_mm, k),
                puddle_mm: mix(acc.ground.puddle_mm, s.ground.puddle_mm, k),
                snow_mm: mix(acc.ground.snow_mm, s.ground.snow_mm, k),
            },
            pressure_y_m: acc.pressure_y_m + (s.pressure_y_m - acc.pressure_y_m) * f64::from(k),
        };
    }
    Some(acc)
}

/// How a weather's temperature becomes a rider's own (spec 14 Phase 9,
/// 9E / 9K: the temperature by place and altitude).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Adjust {
    /// As given (a temperature set on purpose: custom `temp=`).
    #[default]
    None,
    /// It follows the climate: the difference of the place's air between
    /// the reference ([`TempRef`]) and the rider's place and altitude.
    Place,
    /// A measurement (real weather) at the reference's altitude: only the
    /// difference of the air between that altitude and the rider's.
    Altitude,
}

/// Where a weather's temperature holds and how a rider elsewhere finds
/// its own.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct TempRef {
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f32,
    pub adjust: Adjust,
}

impl TempRef {
    /// The place whose climatological air is the reference for a rider
    /// at (`lat`, `lon`): the reference itself ([`Adjust::Place`]), or the
    /// rider's place at the reference's altitude ([`Adjust::Altitude`]);
    /// `None`: no adjustment.
    pub fn reference_for(&self, lat: f64, lon: f64) -> Option<(f64, f64, f32)> {
        match self.adjust {
            Adjust::None => None,
            Adjust::Place => Some((self.lat, self.lon, self.alt_m)),
            Adjust::Altitude => Some((lat, lon, self.alt_m)),
        }
    }
}

/// The temperature `state` shows at a rider whose air is `here`, when the
/// state's own temperature holds where the air is `reference`: shifted by
/// the difference, then held near freezing by what falls (as
/// [`SessionWeather`] does). `None` reference: unchanged.
pub fn adjusted_temperature(
    state: &WeatherState,
    reference: Option<ClimateAir>,
    here: ClimateAir,
) -> f32 {
    let Some(r) = reference else {
        return state.temperature_c;
    };
    let d = here.temperature_c(state.cloud_cover) - r.temperature_c(state.cloud_cover);
    if d.abs() < 1e-4 {
        return state.temperature_c;
    }
    held_by_precip(state.precip, state.precip_mm_h, state.temperature_c + d).clamp(-60.0, 60.0)
}

/// Cell `key`'s own weather at session time `t` when the room's weather
/// `room` is simulated (spec 4.7.5 W6 (b)): the room's weather where the
/// simulation started, then its own run of the simulation, seeded by the
/// room's simulation seed and the cell ([`CellKey::seed`]), caught up to
/// `t`. The same on every server with the same seed. `None`: the room's
/// weather is not simulated.
pub fn simulated_cell(room: &SessionWeather, key: CellKey, t: f64) -> Option<SessionWeather> {
    let (t0, origin) = room.sim_origin()?;
    let mut w = origin.clone();
    w.simulate(t0, key.seed(room.sim_seed()));
    let mut s = t0;
    while s < t {
        w.tick(s);
        s += CATCH_UP_STEP_S;
    }
    w.tick(t.max(t0));
    Some(w)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presets::preset;

    fn pos(e: f64, n: f64) -> GridPos {
        GridPos {
            zone: 32,
            east_m: e,
            north_m: n,
        }
    }

    #[test]
    fn cells_are_25_km_squares_of_the_zone() {
        let k = CellKey::of(pos(538_000.0, 5_221_000.0));
        assert_eq!((k.zone, k.east, k.north), (32, 21, 208));
        assert_eq!(k.middle(), (537_500.0, 5_212_500.0));
        // Neighbours only near a border.
        assert_eq!(near(pos(537_500.0, 5_212_500.0), REACH_M), [k]);
        let n = near(pos(537_500.0, 5_221_000.0), REACH_M);
        assert_eq!(n, [k, k.offset(0, 1)]);
        let corner = near(pos(549_000.0, 5_224_000.0), REACH_M);
        assert_eq!(corner.len(), 4);
        assert_eq!(corner[0], k);
        // Each cell its own seed.
        assert_ne!(k.seed(5), k.offset(1, 0).seed(5));
        assert_ne!(k.seed(5), k.seed(6));
        assert_eq!(k.seed(5), CellKey::of(pos(538_000.0, 5_221_000.0)).seed(5));
    }

    /// The 5 km blend is continuous: crossing a border, along a border
    /// and through a corner, the weights change by little per metre and
    /// always sum to 1; inside a cell only the cell counts.
    #[test]
    fn the_blend_is_continuous_over_5_km() {
        let inside = weights(pos(537_500.0, 5_212_500.0));
        assert_eq!(inside.len(), 1);
        assert_eq!(inside[0].1, 1.0);
        let border = weights(pos(550_000.0, 5_212_500.0));
        assert_eq!(border.len(), 2);
        assert!((border[0].1 - 0.5).abs() < 1e-6);
        // 2.5 km before the border: still only the own cell.
        assert_eq!(weights(pos(547_400.0, 5_212_500.0)).len(), 1);
        let rain = preset("rain").unwrap();
        let clear = preset("clear").unwrap();
        let sample = |k: CellKey| Sample {
            state: if k.east >= 22 { rain } else { clear },
            ground: Ground {
                water_mm: if k.east >= 22 { 1.0 } else { 0.0 },
                ..Ground::default()
            },
            pressure_y_m: 0.0,
        };
        let at = |e: f64, n: f64| {
            let w = weights(pos(e, n));
            let total: f32 = w.iter().map(|(_, v)| v).sum();
            assert!((total - 1.0).abs() < 1e-5, "{total}");
            let parts: Vec<(Sample, f32)> = w.iter().map(|(k, v)| (sample(*k), *v)).collect();
            blend(&parts).unwrap()
        };
        for n in [5_212_500.0, 5_224_900.0, 5_225_000.0] {
            let mut prev = at(540_000.0, n);
            let mut e = 540_000.0;
            while e < 560_000.0 {
                e += 10.0;
                let s = at(e, n);
                assert!(
                    (s.state.cloud_cover - prev.state.cloud_cover).abs() < 0.01,
                    "cloud jump at {e}"
                );
                assert!(
                    (s.state.precip_mm_h - prev.state.precip_mm_h).abs() < 0.05,
                    "rain jump at {e}: {} -> {}",
                    prev.state.precip_mm_h,
                    s.state.precip_mm_h
                );
                assert!((s.ground.water_mm - prev.ground.water_mm).abs() < 0.01);
                prev = s;
            }
        }
        // Before the band clear, after it rain, at the border half.
        assert_eq!(at(547_000.0, 5_212_500.0).state, clear);
        assert_eq!(at(553_000.0, 5_212_500.0).state, rain);
        let mid = at(550_000.0, 5_212_500.0);
        assert!((mid.ground.water_mm - 0.5).abs() < 1e-4);
    }

    #[test]
    fn the_temperature_moves_with_the_air_of_the_place() {
        let w = preset("fair").unwrap().with_temperature(10.0);
        let reference = ClimateAir {
            mean_c: 10.0,
            swing: 0.0,
        };
        let higher = ClimateAir {
            mean_c: 4.0,
            swing: 0.0,
        };
        assert!((adjusted_temperature(&w, Some(reference), higher) - 4.0).abs() < 1e-4);
        assert_eq!(adjusted_temperature(&w, None, higher), 10.0);
        // Rain holds the air at +1 °C at least.
        let r = preset("rain").unwrap().with_temperature(3.0);
        assert_eq!(adjusted_temperature(&r, Some(reference), higher), 1.0);
        let t = TempRef {
            lat: 47.0,
            lon: 9.0,
            alt_m: 500.0,
            adjust: Adjust::Altitude,
        };
        assert_eq!(t.reference_for(48.0, 8.0), Some((48.0, 8.0, 500.0)));
    }

    /// Simulated cells are deterministic from the seed: two servers with
    /// the same seed give a cell the same weather; neighbouring cells go
    /// their own ways from the same start.
    #[test]
    fn simulated_cells_are_deterministic_from_the_seed() {
        let mut room = SessionWeather::with(preset("fair").unwrap(), 7);
        room.tick(0.0);
        room.simulate(10.0, 42);
        let k = CellKey::of(pos(537_500.0, 5_212_500.0));
        let far = k.offset(2, 0);
        let t = 10.0 + 3.0 * 3600.0;
        let a = simulated_cell(&room, k, t).unwrap();
        let b = simulated_cell(&room, k, t).unwrap();
        assert_eq!(a.now(t), b.now(t));
        assert_eq!(a.ground(), b.ground());
        // At the start every cell is the room's weather.
        let start = simulated_cell(&room, far, 10.0).unwrap();
        assert_eq!(start.now(10.0), room.now(10.0));
        // Hours later the cells differ somewhere along the way.
        let differ = (1..=12).any(|h| {
            let t = 10.0 + f64::from(h) * 1800.0;
            simulated_cell(&room, k, t).unwrap().now(t)
                != simulated_cell(&room, far, t).unwrap().now(t)
        });
        assert!(differ, "neighbouring cells go their own ways");
        // A cell made later agrees with one that ran along all the time.
        let mut along = simulated_cell(&room, k, 10.0).unwrap();
        let mut s = 10.0;
        while s < t {
            s += 0.5;
            along.tick(s);
        }
        let late = simulated_cell(&room, k, t).unwrap();
        assert_eq!(along.target().condition(), late.target().condition());
        // A fixed room has no cells of its own.
        let fixed = SessionWeather::with(preset("rain").unwrap(), 7);
        assert!(simulated_cell(&fixed, k, t).is_none());
    }
}
