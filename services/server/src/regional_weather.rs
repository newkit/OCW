//! Regional weather on the game server (spec 4.7.5 *E6*, W6 (b); decided
//! in chat 2026-12-21): on a long ride every rider gets the weather of its
//! own place.
//!
//! - **A preset holds for the whole room**: the host's preset, the room's
//!   preset or custom weather and an event's fixed weather are the same in
//!   every cell, the whole world (no drift away from it). Only the
//!   temperature is each rider's own, by place and altitude (9E / 9K).
//! - **Simulated weather**: each 25 km cell of the room zone's UTM grid
//!   runs its own simulation, seeded by the room's seed and the cell,
//!   starting from the room's weather where the simulation started
//!   ([`ocw_weather::region::simulated_cell`]).
//! - **Real weather**: each cell has the real weather of its middle, from
//!   the providers through the server's fetcher and its cache (the
//!   per-host rate limit stays). Only the cells with riders and the
//!   neighbours they will blend into are asked for – never a rider's
//!   position, never the whole world.
//! - Every rider rides (the physics: wind, rain, a wet road) and sees the
//!   cells around it blended over 5 km at each border
//!   ([`ocw_weather::region::weights`]); the snapshot carries the cells
//!   near the riders (`SessionWeather.cells`) so each client blends the
//!   same at its own place. Older clients get their own rider's weather
//!   in `Snapshot.weather`.

use std::collections::BTreeMap;

use ocw_core::RiderId;
use ocw_protocol::v1;
use ocw_weather::SessionWeather;
use ocw_weather::real::Place;
use ocw_weather::region::{
    self, Adjust, CellKey, GridPos, KEEP_S, REACH_M, Sample, TempRef, adjusted_temperature,
};

use crate::{ConnectionId, GameServer, realweather};

/// What the cells were made for: a change makes them anew.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Regime {
    /// The same weather in every cell (a preset, custom, an event's).
    #[default]
    Uniform,
    /// Each cell its own simulation from the room's start.
    Simulated { seed: u64, start_t: f64 },
    /// Each cell the real weather of its middle.
    Real { started: u32 },
}

/// One cell's weather on the server.
#[derive(Debug, Clone)]
pub struct RegionCell {
    pub weather: SessionWeather,
    /// Real weather's feed for the cell's middle (real weather only).
    pub real: Option<realweather::RealSession>,
    /// Where its temperature holds: the middle, at the altitude of the
    /// rider who first needed it (in 200 m bands).
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f32,
    /// The scene height its pressure holds at (S6).
    pub pressure_y_m: f64,
    last_wanted_t: f64,
}

impl RegionCell {
    /// How a rider elsewhere finds its temperature from this cell's.
    pub fn temp_ref(&self) -> TempRef {
        TempRef {
            lat: self.lat,
            lon: self.lon,
            alt_m: self.alt_m,
            adjust: adjust_of(&self.weather),
        }
    }
}

/// How a weather's temperature follows the place: real weather's
/// measurement by the altitude, a climate weather by the place, a
/// temperature set on purpose not at all.
pub fn adjust_of(w: &SessionWeather) -> Adjust {
    match (w.mode(), w.temperature_rule()) {
        (ocw_weather::Mode::Real, _) => Adjust::Altitude,
        (_, ocw_weather::Temperature::Climate { .. }) => Adjust::Place,
        (_, ocw_weather::Temperature::Set) => Adjust::None,
    }
}

/// The cell a rider left and when (session time, s).
type Left = Option<(CellKey, f64)>;

/// Where a rider is and the air there (refreshed once a second).
#[derive(Debug, Clone)]
pub struct RiderSpot {
    pub place: Place,
    pub pos: Option<GridPos>,
    /// The climatological air at the rider's place and altitude.
    here: ocw_weather::ClimateAir,
    /// The air at each reference the rider's temperature is found from
    /// (the cells it sees; `None`: the room's weather).
    refs: BTreeMap<Option<CellKey>, Option<ocw_weather::ClimateAir>>,
    /// The cell it saw most of before the one now, and when it left it:
    /// its strikes until then are still the rider's (older apps; new ones
    /// do the same themselves).
    left: Option<(CellKey, f64)>,
}

/// The regional weather's state (see the module docs).
#[derive(Debug, Clone, Default)]
pub struct Regional {
    pub regime: Regime,
    pub cells: BTreeMap<CellKey, RegionCell>,
    pub riders: BTreeMap<RiderId, RiderSpot>,
    next_second_t: f64,
    /// Counts the starts of real weather (a new start makes new cells).
    real_starts: u32,
    /// The host's cell and its revision the room's weather was last
    /// taken from (real weather).
    mirrored: Option<(CellKey, u32)>,
}

impl Regional {
    /// Real weather was (re)started: new cells.
    pub fn real_started(&mut self) {
        self.real_starts = self.real_starts.wrapping_add(1);
    }

    /// Whether the weather differs by region now.
    pub fn regional(&self) -> bool {
        self.regime != Regime::Uniform
    }

    /// The cell a rider sees most of (`None`: the room's weather).
    pub fn main_cell(&self, rider: RiderId) -> Option<CellKey> {
        if !self.regional() {
            return None;
        }
        let pos = self.riders.get(&rider)?.pos?;
        region::weights(pos)
            .into_iter()
            .map(|(k, _)| k)
            .find(|k| self.cells.contains_key(k))
    }
}

fn to_air(a: ocw_sky::season::ClimateAir) -> ocw_weather::ClimateAir {
    ocw_weather::ClimateAir {
        mean_c: a.mean_c as f32,
        swing: a.swing as f32,
    }
}

impl GameServer {
    /// The climatological air at (`lat`, `lon`, `alt_m`) at the world
    /// clock's moment at session time `t`.
    fn air_at(&self, lat: f64, lon: f64, alt_m: f32, t: f64) -> ocw_weather::ClimateAir {
        to_air(ocw_sky::season::ClimateAir::at(
            lat,
            lon,
            f64::from(alt_m),
            self.clock.now(t),
        ))
    }

    /// The regional weather's zone: the room's place's (the geographic
    /// origin; test routes: Vaduz, as for the sun).
    pub fn weather_zone(&self) -> i8 {
        let (lat, lon) = self.geo_origin.unwrap_or(ocw_sky::zone::DEFAULT_PLACE);
        ocw_protocol::weather_zone(lat, lon)
    }

    /// Where rider `id` is on the globe and its height (as
    /// [`GameServer::weather_place`] for the host).
    pub fn rider_place(&self, id: RiderId) -> Option<Place> {
        let known = self.geo_origin.is_some();
        let origin = self.geo_origin.unwrap_or(ocw_sky::zone::DEFAULT_PLACE);
        let s = self.session.rider_state(id)?;
        let p = self
            .session
            .track(id)
            .sample(s.distance)
            .offset_position(s.lateral_offset);
        let (lat, lon) = self
            .geo_projection()
            .unwrap_or_else(|| ocw_world::geo::Projection::local(origin.0, origin.1))
            .unproject([p[0], p[2]]);
        Some(Place {
            lat,
            lon,
            alt_m: if known {
                p[1] as f32
            } else {
                455.0 + p[1] as f32
            },
        })
    }

    /// The regional weather's state.
    pub fn regional_weather(&self) -> &Regional {
        &self.regional
    }

    fn regime_now(&self) -> Regime {
        if self.real.is_some() {
            return Regime::Real {
                started: self.regional.real_starts,
            };
        }
        match self.weather.sim_origin() {
            Some((start_t, _)) => Regime::Simulated {
                seed: self.weather.sim_seed(),
                start_t,
            },
            None => Regime::Uniform,
        }
    }

    /// The regional weather's step at session time `t` (after the room's
    /// weather's): the riders' places and the cells they need once a
    /// second, each cell's climate, simulation or real weather.
    pub(crate) fn regional_tick(&mut self, t: f64) {
        let regime = self.regime_now();
        if regime != self.regional.regime {
            self.regional.cells.clear();
            self.regional.mirrored = None;
            self.regional.regime = regime;
            self.regional.next_second_t = f64::NEG_INFINITY;
        }
        if t >= self.regional.next_second_t {
            self.regional.next_second_t = t + 1.0;
            self.regional_second(t);
        }
        for c in self.regional.cells.values_mut() {
            c.weather.tick(t);
        }
        if let Regime::Real { .. } = regime {
            self.regional_real(t);
        }
    }

    /// Once a second: where the riders are, which cells they need (made
    /// when new, dropped [`KEEP_S`] after the last rider left them), the
    /// cells' climate and the air at each rider.
    fn regional_second(&mut self, t: f64) {
        let zone = self.weather_zone();
        let ids: Vec<RiderId> = self.session.snapshot().iter().map(|r| r.id).collect();
        let mut spots: BTreeMap<RiderId, (Place, Option<GridPos>)> = BTreeMap::new();
        for id in ids {
            if let Some(p) = self.rider_place(id) {
                let pos = ocw_protocol::grid_pos(zone, p.lat, p.lon);
                spots.insert(id, (p, pos));
            }
        }
        let regional = self.regional.regional();
        if regional {
            let mut wanted: BTreeMap<CellKey, f32> = BTreeMap::new();
            for (p, pos) in spots.values() {
                let Some(pos) = pos else { continue };
                for k in region::near(*pos, REACH_M) {
                    wanted.entry(k).or_insert(p.alt_m);
                }
            }
            for (k, alt) in &wanted {
                if let Some(c) = self.regional.cells.get_mut(k) {
                    c.last_wanted_t = t;
                    continue;
                }
                if let Some(c) = self.new_cell(*k, *alt, t) {
                    self.regional.cells.insert(*k, c);
                }
            }
            self.regional
                .cells
                .retain(|_, c| c.last_wanted_t >= t - KEEP_S);
            let airs: Vec<(CellKey, ocw_weather::ClimateAir)> = self
                .regional
                .cells
                .iter()
                .map(|(k, c)| (*k, self.air_at(c.lat, c.lon, c.alt_m, t)))
                .collect();
            for (k, air) in airs {
                if let Some(c) = self.regional.cells.get_mut(&k) {
                    c.weather.set_climate(Some(air));
                }
            }
        }
        // The air at each rider and at the references it sees.
        let host = self.weather_place();
        let base_ref = TempRef {
            lat: host.lat,
            lon: host.lon,
            alt_m: host.alt_m,
            adjust: adjust_of(&self.weather),
        };
        let before: BTreeMap<RiderId, (Option<CellKey>, Left)> = self
            .regional
            .riders
            .iter()
            .map(|(id, s)| (*id, (self.regional.main_cell(*id), s.left)))
            .collect();
        let mut riders = BTreeMap::new();
        for (id, (place, pos)) in spots {
            let here = self.air_at(place.lat, place.lon, place.alt_m, t);
            let mut refs = BTreeMap::new();
            let air_of = |r: TempRef| {
                r.reference_for(place.lat, place.lon)
                    .map(|(la, lo, al)| self.air_at(la, lo, al, t))
            };
            refs.insert(None, air_of(base_ref));
            if regional && let Some(pos) = pos {
                for (k, _) in region::weights(pos) {
                    if let Some(c) = self.regional.cells.get(&k) {
                        refs.insert(Some(k), air_of(c.temp_ref()));
                    }
                }
            }
            riders.insert(
                id,
                RiderSpot {
                    place,
                    pos,
                    here,
                    refs,
                    left: None,
                },
            );
        }
        self.regional.riders = riders;
        for (id, (main, left)) in before {
            let now = self.regional.main_cell(id);
            if let Some(s) = self.regional.riders.get_mut(&id) {
                s.left = match main {
                    Some(k) if now != main => Some((k, t)),
                    _ => left.filter(|(_, at)| t - at < ocw_weather::session::STRIKE_KEEP_S),
                };
            }
        }
    }

    /// A new cell `key` at session time `t` (its temperature at `alt_m`,
    /// in 200 m bands).
    fn new_cell(&self, key: CellKey, alt_m: f32, t: f64) -> Option<RegionCell> {
        let (lat, lon) = ocw_protocol::cell_middle(key)?;
        let alt_m =
            (alt_m.max(0.0) / ocw_weather::real::BAND_M).round() * ocw_weather::real::BAND_M;
        let weather = match self.regional.regime {
            Regime::Uniform => return None,
            Regime::Simulated { .. } => region::simulated_cell(&self.weather, key, t)?,
            // Until its data arrive: the room's weather.
            Regime::Real { .. } => self.weather.clone(),
        };
        let real = match (self.regional.regime, &self.real) {
            (Regime::Real { .. }, Some(r)) => Some(realweather::RealSession::new(
                r.feed.choice(),
                r.first_transition_s(),
            )),
            _ => None,
        };
        Some(RegionCell {
            weather,
            real,
            lat,
            lon,
            alt_m,
            pressure_y_m: self.pressure_y_m(),
            last_wanted_t: t,
        })
    }

    /// Real weather's step for every cell: answers in, requests for the
    /// cells' middles out (the fetcher's cache and rate limit), each cell
    /// set from its data; the room's weather follows the host's cell (for
    /// the status and older clients).
    fn regional_real(&mut self, t: f64) {
        let at_ms = self.clock.now(t);
        let now_ms = self.clock.real(t);
        let offset = if self.geo_origin.is_some() {
            0.0
        } else {
            455.0
        };
        let Some(Ok(fetcher)) = self.fetcher.as_mut().map(std::sync::Mutex::get_mut) else {
            return;
        };
        // Every cell's feed sees every answer (the fetcher's answers are
        // not addressed): a cell takes what it asked for.
        let answers = fetcher.poll();
        let seed = self.weather.seed();
        for (k, c) in self.regional.cells.iter_mut() {
            let Some(real) = c.real.as_mut() else {
                continue;
            };
            let place = Place {
                lat: c.lat,
                lon: c.lon,
                alt_m: c.alt_m,
            };
            let mut shared = realweather::Shared {
                inner: fetcher.as_mut(),
                answers: &answers,
            };
            match real.step(t, at_ms, now_ms, Some(place), &mut shared) {
                realweather::Apply::Keep => {}
                realweather::Apply::Set {
                    state,
                    transition_s,
                    settle,
                } => {
                    c.weather.set_real(t, state, transition_s, settle);
                    c.pressure_y_m = f64::from(c.alt_m) - offset;
                }
                realweather::Apply::Simulate => {
                    c.weather.simulate(t, k.seed(seed.rotate_left(29)));
                }
            }
        }
        // The room's weather: the host's cell.
        let host = self
            .host()
            .or_else(|| self.regional.riders.keys().next().copied());
        let Some(key) = host.and_then(|h| self.regional.main_cell(h)) else {
            return;
        };
        let Some(c) = self.regional.cells.get(&key) else {
            return;
        };
        if let (Some(r), Some(cr)) = (self.real.as_mut(), &c.real) {
            r.info = cr.info.clone();
        }
        let rev = c.weather.revision();
        if self.regional.mirrored != Some((key, rev)) {
            self.regional.mirrored = Some((key, rev));
            let had_data = c.real.as_ref().is_some_and(|r| r.applied())
                || c.weather.mode() != ocw_weather::Mode::Fixed;
            if had_data {
                let mut w = c.weather.clone();
                // The room keeps its own seed and climate.
                w.set_climate(self.weather.climate());
                self.weather = w;
                self.real_pressure_y_m = Some(c.pressure_y_m);
            }
        }
    }

    /// Each rider's own weather at session time `t` (spec 4.7.5 W6 (b)):
    /// the cells around it blended, the temperature at its place and
    /// altitude; `None` for riders without a place (the room's weather).
    pub fn rider_weather_sample(&self, rider: RiderId, t: f64) -> Option<Sample> {
        let spot = self.regional.riders.get(&rider)?;
        let room = || -> Sample {
            let mut state = self.weather.now(t);
            state.temperature_c =
                adjusted_temperature(&state, spot.refs.get(&None).copied().flatten(), spot.here);
            Sample {
                state,
                ground: self.weather.ground(),
                pressure_y_m: self.pressure_y_m(),
            }
        };
        if !self.regional.regional() {
            return Some(room());
        }
        let Some(pos) = spot.pos else {
            return Some(room());
        };
        let parts: Vec<(Sample, f32)> = region::weights(pos)
            .into_iter()
            .map(|(k, w)| {
                let s = match self.regional.cells.get(&k) {
                    Some(c) => {
                        let mut state = c.weather.now(t);
                        state.temperature_c = adjusted_temperature(
                            &state,
                            spot.refs.get(&Some(k)).copied().flatten(),
                            spot.here,
                        );
                        Sample {
                            state,
                            ground: c.weather.ground(),
                            pressure_y_m: c.pressure_y_m,
                        }
                    }
                    None => room(),
                };
                (s, w)
            })
            .collect();
        region::blend(&parts).or_else(|| Some(room()))
    }

    /// Every rider's own weather physics at session time `t` (S6 with W6
    /// (b)): what the session rides each rider in.
    pub(crate) fn rider_weather_physics(
        &self,
        t: f64,
    ) -> BTreeMap<RiderId, ocw_weather::WeatherPhysics> {
        let seed = self.weather.seed();
        self.regional
            .riders
            .keys()
            .filter_map(|id| {
                let s = self.rider_weather_sample(*id, t)?;
                Some((
                    *id,
                    ocw_weather::WeatherPhysics::at(&s.state, seed, t, &s.ground, s.pressure_y_m),
                ))
            })
            .collect()
    }

    /// The cells for the clients (the cells near the riders, each with
    /// its weather and where its temperature holds); empty while the
    /// weather is the same everywhere.
    pub(crate) fn weather_cells(&self, t: f64) -> Vec<v1::WeatherCell> {
        if !self.regional.regional() {
            return Vec::new();
        }
        let access = self.weather_access();
        let rule = ocw_protocol::physics_rule_to_wire(&self.physics_rule());
        self.regional
            .cells
            .iter()
            .map(|(k, c)| {
                let mut m = ocw_protocol::session_weather_with(
                    &c.weather,
                    t,
                    access,
                    c.real.as_ref().map(|r| &r.info),
                );
                m.temperature_at = Some(ocw_protocol::temperature_at_to_wire(&c.temp_ref()));
                m.physics = Some(v1::WeatherPhysics {
                    pressure_y_m: c.pressure_y_m as f32,
                    ..rule
                });
                ocw_protocol::weather_cell_to_wire(*k, m)
            })
            .collect()
    }

    /// Where the room's weather's temperature holds (the host's place).
    pub(crate) fn room_temperature_at(&self) -> v1::TemperatureAt {
        let p = self.weather_place();
        ocw_protocol::temperature_at_to_wire(&TempRef {
            lat: p.lat,
            lon: p.lon,
            alt_m: p.alt_m,
            adjust: adjust_of(&self.weather),
        })
    }

    /// Into its cell since the last messages: the strikes of the cell the
    /// rider left, up to then, each once (their ids agree).
    fn add_left_strikes(&self, m: &mut v1::SessionWeather, rider: RiderId, t: f64) {
        let left = self.regional.riders.get(&rider).and_then(|s| s.left);
        let Some((k, at)) = left else { return };
        let Some(c) = self.regional.cells.get(&k) else {
            return;
        };
        let old = ocw_protocol::session_weather(&c.weather, t, self.weather_access());
        for s in old.strikes {
            if s.at_s <= at && m.strikes.iter().all(|o| o.id != s.id) {
                m.strikes.push(s);
            }
        }
    }

    /// Rider `rider`'s own weather message for a client that does not
    /// blend the cells itself (an older app): the room's message with the
    /// rider's weather, ground and its cell's strikes.
    fn own_weather_message(&self, base: &v1::SessionWeather, rider: RiderId) -> v1::SessionWeather {
        let t = self.session_time_s();
        let mut m = v1::SessionWeather {
            cells: Vec::new(),
            temperature_at: None,
            ..base.clone()
        };
        // In the host's cell: the room's weather is that cell's.
        let host_cell = self.host().and_then(|h| self.regional.main_cell(h));
        if host_cell.is_some() && self.regional.main_cell(rider) == host_cell {
            self.add_left_strikes(&mut m, rider, t);
            return m;
        }
        let Some(s) = self.rider_weather_sample(rider, t) else {
            return m;
        };
        let main = self
            .regional
            .main_cell(rider)
            .and_then(|k| self.regional.cells.get(&k));
        if let Some(c) = main {
            let own = ocw_protocol::session_weather(&c.weather, t, self.weather_access());
            m.revision = own.revision;
            m.immediate = own.immediate;
            m.strikes = own.strikes;
            self.add_left_strikes(&mut m, rider, t);
            m.target = None;
            m.transition_left_s = 0.0;
        }
        m.now = Some(ocw_protocol::weather_to_wire(&s.state));
        m.wetness = s.ground.wetness();
        m.puddles = s.ground.puddles();
        m.snow_cover = s.ground.snow_cover();
        if let Some(p) = m.physics.as_mut() {
            p.pressure_y_m = s.pressure_y_m as f32;
        }
        m
    }

    /// The room's message with only the cells near the rider at `pos`
    /// (at most four, [`REACH_M`]): what its app blends and will need
    /// next. The other riders' cells stay out – the message does not grow
    /// with the riders scattered over the room.
    pub(crate) fn with_cells_near(
        base: &v1::SessionWeather,
        pos: Option<GridPos>,
    ) -> v1::SessionWeather {
        let near = pos.map_or(Vec::new(), |p| region::near(p, REACH_M));
        v1::SessionWeather {
            cells: base
                .cells
                .iter()
                .filter(|c| {
                    near.iter().any(|k| {
                        (k.east, k.north) == (c.east, c.north) && i32::from(k.zone) == c.zone
                    })
                })
                .cloned()
                .collect(),
            strikes: base.strikes.clone(),
            real: base.real.clone(),
            ..*base
        }
    }

    /// Rider `id`'s place on the regional grid now.
    pub(crate) fn rider_grid_pos(&self, id: RiderId) -> Option<GridPos> {
        let p = self.rider_place(id)?;
        ocw_protocol::grid_pos(self.weather_zone(), p.lat, p.lon)
    }

    /// Each connection's own weather message while the weather differs by
    /// region: the cells near its rider, or for an older app its rider's
    /// weather. Empty when the weather is the same everywhere.
    pub(crate) fn own_weather_messages(
        &self,
        base: Option<&v1::SessionWeather>,
    ) -> BTreeMap<ConnectionId, v1::SessionWeather> {
        let Some(base) = base.filter(|_| self.regional.regional()) else {
            return BTreeMap::new();
        };
        self.riders
            .iter()
            .map(|(c, r)| {
                let m = if self.cell_clients.contains(c) {
                    Self::with_cells_near(base, self.rider_grid_pos(*r))
                } else {
                    self.own_weather_message(base, *r)
                };
                (*c, m)
            })
            .collect()
    }
}

/// Test fixtures shared with the clients' tests: a ride east from
/// Baden-Baden (Black Forest north) and real weather answered from the
/// recorded Open-Meteo forecast – dry in the west, made rainy in the east
/// (no network).
#[doc(hidden)]
pub mod fixtures {
    use ocw_world::Route;

    /// The ride's start (Baden-Baden).
    pub const ORIGIN: (f64, f64) = (48.76, 8.24);
    /// When the recorded answers were made (14 Nov 2026 11:40 UTC).
    pub const RECORDED_MS: i64 = 1_794_656_400_000;
    /// The recorded Open-Meteo forecast.
    pub const OM_FORECAST: &str =
        include_str!("../../../crates/ocw-weather/tests/data/openmeteo-forecast-vaduz.json");
    /// Cells whose middle lies east of this longitude get rain (about
    /// 20 km east of the start).
    pub const RAIN_EAST_OF: f64 = 8.51;

    /// A straight, flat ride 46 km east from [`ORIGIN`] at 200 m.
    pub fn east_route() -> Route {
        let points: Vec<[f64; 3]> = (0..=920)
            .map(|i| [f64::from(i) * 50.0, 200.0, 0.0])
            .collect();
        Route::from_points("east", "Baden-Baden east", points, false, 7.0)
            .expect("a route")
            .with_geo_origin(ORIGIN)
    }

    /// The recorded answer with rain every hour: overcast, 4 mm/h.
    pub fn rainy(json: &str) -> String {
        let mut v: serde_json::Value = serde_json::from_str(json).expect("json");
        let hourly = v["hourly"].as_object_mut().expect("hourly");
        for (key, value) in hourly.iter_mut() {
            let set = match key.as_str() {
                "precipitation" | "rain" => Some(4.0),
                "showers" | "snowfall" => Some(0.0),
                "cloud_cover" | "cloud_cover_low" | "cloud_cover_mid" => Some(100.0),
                "weather_code" => Some(63.0),
                "visibility" => Some(8000.0),
                _ => None,
            };
            if let (Some(x), Some(a)) = (set, value.as_array_mut()) {
                for e in a {
                    *e = serde_json::json!(x);
                }
            }
        }
        v.to_string()
    }

    /// The longitude a request asks for.
    pub fn longitude(url: &str) -> f64 {
        url.split("longitude=")
            .nth(1)
            .and_then(|s| s.split('&').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(f64::NAN)
    }

    /// The latitude a request asks for.
    pub fn latitude(url: &str) -> f64 {
        url.split("latitude=")
            .nth(1)
            .and_then(|s| s.split('&').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(f64::NAN)
    }

    /// A fetcher answering the recorded forecast, rainy east of
    /// [`RAIN_EAST_OF`].
    pub fn fetcher() -> crate::realweather::FnFetcher<
        impl FnMut(&ocw_weather::real::feed::Fetch) -> Result<String, String> + Send,
    > {
        split_fetcher(RAIN_EAST_OF, 0)
    }

    /// The recorded answer with a thunderstorm of WMO code `code`
    /// every hour (95: 2 strikes a minute, 99 with hail: 5).
    pub fn stormy(json: &str, code: u32) -> String {
        let mut v: serde_json::Value = serde_json::from_str(&rainy(json)).expect("json");
        if let Some(a) = v["hourly"]["weather_code"].as_array_mut() {
            a.iter_mut().for_each(|e| *e = serde_json::json!(code));
        }
        v.to_string()
    }

    /// A fetcher answering thunderstorms everywhere: a weak one west of
    /// [`RAIN_EAST_OF`], a strong one east of it.
    pub fn storm_fetcher() -> crate::realweather::FnFetcher<
        impl FnMut(&ocw_weather::real::feed::Fetch) -> Result<String, String> + Send,
    > {
        let (weak, strong) = (stormy(OM_FORECAST, 95), stormy(OM_FORECAST, 99));
        crate::realweather::FnFetcher::new(move |f: &ocw_weather::real::feed::Fetch| {
            Ok(if longitude(&f.url) > RAIN_EAST_OF {
                strong.clone()
            } else {
                weak.clone()
            })
        })
    }

    /// Where [`east_route`] crosses the cell border between the two
    /// weathers (m): 475 km east on the zone's grid.
    pub fn border_m() -> f64 {
        let p = ocw_world::geo::Projection::local(ORIGIN.0, ORIGIN.1);
        (0..460)
            .map(|i| f64::from(i) * 100.0)
            .find(|x| {
                let (lat, lon) = p.unproject([*x, 0.0]);
                ocw_protocol::grid_pos(32, lat, lon).is_some_and(|g| g.east_m >= 475_000.0)
            })
            .expect("the route crosses 475 km E")
    }

    /// The recorded answer moved by `shift_s` (its hours another day).
    pub fn shifted(json: &str, shift_s: i64) -> String {
        if shift_s == 0 {
            return json.to_owned();
        }
        let mut v: serde_json::Value = serde_json::from_str(json).expect("json");
        if let Some(a) = v["hourly"]["time"].as_array_mut() {
            for e in a {
                if let Some(t) = e.as_i64() {
                    *e = serde_json::json!(t + shift_s);
                }
            }
        }
        v.to_string()
    }

    /// A fetcher answering the recorded forecast moved by `shift_s`, rainy
    /// east of `lon` (cells whose middle lies further east).
    pub fn split_fetcher(
        lon: f64,
        shift_s: i64,
    ) -> crate::realweather::FnFetcher<
        impl FnMut(&ocw_weather::real::feed::Fetch) -> Result<String, String> + Send,
    > {
        let dry = shifted(OM_FORECAST, shift_s);
        let rain = rainy(&dry);
        crate::realweather::FnFetcher::new(move |f: &ocw_weather::real::feed::Fetch| {
            Ok(if longitude(&f.url) > lon {
                rain.clone()
            } else {
                dry.clone()
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;
    use crate::{ClockAccess, ServerConfig};
    use ocw_protocol::v1::{client_message::Msg as C, server_message::Msg as S};
    use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, encode};
    use ocw_weather::presets::preset;
    use ocw_weather::real::{Choice, Provider};

    type Log = std::sync::Arc<std::sync::Mutex<Vec<ocw_weather::real::feed::Fetch>>>;

    fn server(real: bool) -> (GameServer, Log) {
        let config = ServerConfig {
            real_epoch_ms: Some(RECORDED_MS),
            weather_seed: Some(5),
            weather_access: ClockAccess::Host,
            weather_physics: true,
            ..Default::default()
        };
        let mut s = GameServer::new(east_route(), config);
        let f = fetcher();
        let log = f.log.clone();
        if real {
            s.set_weather_fetcher(Box::new(f));
        }
        (s, log)
    }

    fn join(s: &mut GameServer, name: &str, cells: bool, compact: bool) -> (ConnectionId, RiderId) {
        let conn = s.connect();
        let reply = s.handle(
            conn,
            &encode(&client_message(C::Hello(v1::Hello {
                protocol_version: PROTOCOL_VERSION,
                display_name: name.into(),
                weather_cells: cells,
                probes_silent_path: false,
                traffic_edge_ids: false,
                wild_positions: false,
                roundabout_exit: 0,
                start_at: None,
                compact_snapshots: compact,
                route_tracks: true,
                takes_route_edges: true,
                ..Default::default()
            }))),
        );
        match decode_server(&reply[0]).unwrap() {
            S::Welcome(w) => (conn, RiderId(w.rider_id)),
            other => panic!("expected a welcome, got {other:?}"),
        }
    }

    fn ask(s: &mut GameServer, conn: ConnectionId, c: ocw_protocol::WeatherChange) -> String {
        let reply = s.handle(conn, &encode(&ocw_protocol::weather_request(&c)));
        match decode_server(&reply[0]).unwrap() {
            S::DevResult(r) => {
                assert!(r.ok, "{}", r.message);
                r.message
            }
            other => panic!("expected a result, got {other:?}"),
        }
    }

    /// Runs `seconds`; the last snapshot each connection got (broadcast
    /// to all, or directed).
    fn run(s: &mut GameServer, seconds: f64) -> BTreeMap<Option<ConnectionId>, v1::Snapshot> {
        let mut last = BTreeMap::new();
        for _ in 0..(seconds * 50.0) as usize {
            for b in s.tick() {
                if let Ok(S::Snapshot(m)) = decode_server(&b)
                    && m.weather.is_some()
                {
                    last.insert(None, m);
                }
            }
            for (c, b) in s.take_directed() {
                if let Ok(S::Snapshot(m)) = decode_server(&b)
                    && m.weather.is_some()
                {
                    last.insert(Some(c), m);
                }
            }
        }
        last
    }

    /// Two riders 40 km apart: Ada at 1 km, Bea at 41 km.
    fn apart(s: &mut GameServer) -> [(ConnectionId, RiderId); 2] {
        let a = join(s, "Ada Rider", true, true);
        let b = join(s, "Bea Climber", true, true);
        s.session_mut_for_tests().teleport(a.1, 1_000.0);
        s.session_mut_for_tests().teleport(b.1, 41_000.0);
        [a, b]
    }

    fn real(choice: Choice) -> ocw_protocol::WeatherChange {
        ocw_protocol::WeatherChange {
            real: Some(choice),
            ..Default::default()
        }
    }

    /// A preset holds for the whole room: no cells, both riders 40 km
    /// apart in the same weather (only the temperature their own); the
    /// simulation gives each cell its own; a preset again ends it.
    #[test]
    fn a_preset_covers_all_cells() {
        let (mut s, _) = server(false);
        let [(host, a), (_, b)] = apart(&mut s);
        let rain = preset("heavy-rain").unwrap();
        ask(
            &mut s,
            host,
            ocw_protocol::WeatherChange {
                target: Some(rain),
                settle_ground: true,
                ..Default::default()
            },
        );
        let last = run(&mut s, 3.0);
        assert!(!s.regional_weather().regional());
        assert!(s.regional_weather().cells.is_empty());
        assert!(
            last.values()
                .all(|m| m.weather.as_ref().unwrap().cells.is_empty())
        );
        let t = s.session_time_s();
        for r in [a, b] {
            let w = s.rider_weather_sample(r, t).unwrap();
            assert_eq!(w.state.with_temperature(rain.temperature_c), rain, "{r}");
            assert!(w.ground.wetness() > 0.9);
            let p = s.session().rider_active_weather(r).unwrap();
            assert!(p.wetness > 0.9, "the physics' wet road for {r}");
        }
        // The simulation: every cell its own, the riders in different ones.
        ask(
            &mut s,
            host,
            ocw_protocol::WeatherChange {
                simulate: Some(77),
                ..Default::default()
            },
        );
        let last = run(&mut s, 2.0);
        let reg = s.regional_weather();
        assert!(reg.regional());
        let (ca, cb) = (reg.main_cell(a).unwrap(), reg.main_cell(b).unwrap());
        assert_ne!(ca, cb, "40 km apart: two cells");
        let cells = &last
            .get(&Some(host))
            .or(last.get(&None))
            .and_then(|m| m.weather.as_ref())
            .expect("a weather")
            .cells;
        assert!(cells.len() >= 2 && cells.len() <= 8, "{}", cells.len());
        // Only the cells near the riders.
        let zone = s.weather_zone();
        for c in cells {
            let k = CellKey {
                zone,
                east: c.east,
                north: c.north,
            };
            let near = [a, b].iter().any(|r| {
                let p = reg.riders[r].pos.unwrap();
                region::near(p, REACH_M).contains(&k)
            });
            assert!(near, "{k:?}");
        }
        // A preset again: the whole room.
        ask(
            &mut s,
            host,
            ocw_protocol::WeatherChange {
                target: Some(preset("fog").unwrap()),
                ..Default::default()
            },
        );
        run(&mut s, 1.0);
        assert!(s.regional_weather().cells.is_empty());
    }

    /// Real weather at each rider's place: two riders 40 km apart get
    /// different weather – dry at Ada's, rain and a wet road at Bea's, in
    /// the physics too –, and the server asks only for the middles of the
    /// cells the riders are in or will blend into.
    #[test]
    fn real_weather_at_each_riders_place() {
        let (mut s, log) = server(true);
        let [(host, a), (_, b)] = apart(&mut s);
        let said = ask(&mut s, host, real(Choice::Only(Provider::OpenMeteo)));
        assert!(said.contains("at each rider's place"), "{said}");
        run(&mut s, 5.0);
        let t = s.session_time_s();
        let wa = s.rider_weather_sample(a, t).unwrap();
        let wb = s.rider_weather_sample(b, t).unwrap();
        assert_eq!(wa.state.precip_mm_h, 0.0, "{:?}", wa.state);
        assert!(wb.state.precip_mm_h > 2.0, "{:?}", wb.state);
        let (pa, pb) = (
            s.session().rider_active_weather(a).unwrap(),
            s.session().rider_active_weather(b).unwrap(),
        );
        assert!(pb.wetness > 0.5 && pa.wetness < 0.1, "{pa:?} {pb:?}");
        // Only the cells with riders or next to them.
        let reg = s.regional_weather();
        let zone = s.weather_zone();
        let wanted: Vec<CellKey> = [a, b]
            .iter()
            .flat_map(|r| region::near(reg.riders[r].pos.unwrap(), REACH_M))
            .collect();
        let asked = log.lock().unwrap().clone();
        assert!(!asked.is_empty());
        for f in &asked {
            let (lat, lon) = (latitude(&f.url), longitude(&f.url));
            let k = CellKey::of(ocw_protocol::grid_pos(zone, lat, lon).unwrap());
            assert!(wanted.contains(&k), "{} not near a rider", f.url);
        }
        let cells: std::collections::BTreeSet<String> = asked
            .iter()
            .map(|f| format!("{:.2},{:.2}", latitude(&f.url), longitude(&f.url)))
            .collect();
        assert!(cells.len() >= 2 && cells.len() <= wanted.len(), "{cells:?}");
        // Asked once per cell, then from the cache for a minute.
        let n = log.lock().unwrap().len();
        run(&mut s, 60.0);
        assert_eq!(log.lock().unwrap().len(), n, "cached");
        // The room's weather (the status, older apps) is the host's.
        assert_eq!(s.weather().mode(), ocw_weather::Mode::Real);
        assert_eq!(s.weather().now(s.session_time_s()).precip_mm_h, 0.0);
    }

    /// Older apps get their own rider's weather in `Snapshot.weather`
    /// (compact or not), new apps the cells to blend themselves.
    #[test]
    fn old_clients_get_their_own_weather_in_the_snapshot() {
        let (mut s, _) = server(true);
        let (host, a) = join(&mut s, "Ada Rider", true, true);
        let (old, b) = join(&mut s, "Cleo Sprinter", false, true);
        let (older, c) = join(&mut s, "Dora Descender", false, false);
        s.session_mut_for_tests().teleport(a, 1_000.0);
        s.session_mut_for_tests().teleport(b, 41_000.0);
        s.session_mut_for_tests().teleport(c, 42_000.0);
        ask(&mut s, host, real(Choice::Only(Provider::OpenMeteo)));
        let last = run(&mut s, 5.0);
        for conn in [old, older] {
            let w = last[&Some(conn)].weather.as_ref().unwrap();
            assert!(w.cells.is_empty(), "no cells for an older app");
            let info = ocw_protocol::weather_info(w);
            assert!(info.now.precip_mm_h > 2.0, "its own rain: {:?}", info.now);
            assert!(info.ground.wetness() > 0.5);
            assert_eq!(info.mode, ocw_weather::Mode::Real);
        }
        // The host's (and every new app's) message: the host's weather
        // and the cells.
        let mine = last
            .get(&Some(host))
            .or(last.get(&None))
            .and_then(|m| m.weather.as_ref())
            .unwrap();
        let info = ocw_protocol::weather_info(mine);
        assert_eq!(info.now.precip_mm_h, 0.0);
        assert!(info.cells.len() >= 2);
    }

    /// An older app gets every strike of its rider's own cell, each with
    /// one id, though its rider keeps changing cells.
    #[test]
    fn an_older_app_gets_every_strike_across_cells() {
        let (mut s, _) = server(false);
        s.set_weather_fetcher(Box::new(storm_fetcher()));
        let (old, r) = join(&mut s, "Cleo Sprinter", false, true);
        ask(&mut s, old, real(Choice::Only(Provider::OpenMeteo)));
        run(&mut s, 5.0);
        let border = border_m();
        let mut fell: BTreeMap<u64, u32> = BTreeMap::new();
        let mut got: BTreeMap<u64, std::collections::BTreeSet<u32>> = BTreeMap::new();
        for leg in 0..160 {
            let side = if leg % 2 == 0 { 300.0 } else { -300.0 };
            s.session_mut_for_tests().teleport(r, border + side);
            for _ in 0..170 {
                let t0 = s.session_time_s();
                let mut out = s.tick();
                out.extend(s.take_directed().into_iter().map(|(_, b)| b));
                let t = s.session_time_s();
                let k = CellKey::of(s.rider_grid_pos(r).unwrap());
                if let Some(c) = s.regional_weather().cells.get(&k) {
                    for x in c.weather.strikes() {
                        if x.at_s > t0 && x.at_s <= t {
                            fell.insert(x.at_s.to_bits(), x.id);
                        }
                    }
                }
                for b in out {
                    let Ok(S::Snapshot(m)) = decode_server(&b) else {
                        continue;
                    };
                    for x in m.weather.iter().flat_map(|w| &w.strikes) {
                        got.entry(x.at_s.to_bits()).or_default().insert(x.id);
                    }
                }
            }
        }
        assert!(fell.len() > 10, "{} strikes", fell.len());
        run(&mut s, 2.0);
        // The last second's may still be on the way.
        let end = s.session_time_s() - 4.0;
        for (at, id) in &fell {
            if f64::from_bits(*at) < end {
                assert_eq!(
                    got.get(at).map(|i| i.iter().copied().collect::<Vec<_>>()),
                    Some(vec![*id]),
                    "the strike at {}",
                    f64::from_bits(*at)
                );
            }
        }
    }

    /// The weather a client gets does not grow with the riders scattered
    /// over the room: only the cells near its own rider. Prints the bytes
    /// (`--nocapture`) beside the message with every rider's cells.
    #[test]
    fn a_clients_weather_does_not_grow_with_scattered_riders() {
        // Ten cells east, ten south: 225 km each way, every 25 km a rider.
        let mut points = Vec::new();
        for row in 0..5 {
            for i in 0..=450 {
                let x = f64::from(if row % 2 == 0 { i } else { 450 - i }) * 500.0;
                points.push([x, 200.0, f64::from(row) * 50_000.0]);
            }
        }
        let route = ocw_world::Route::from_points("grid", "Scattered", points, false, 7.0)
            .expect("a route")
            .with_geo_origin(ORIGIN);
        let length = route.length();
        let mut per_client = Vec::new();
        for riders in [1usize, 10, 50] {
            let config = ServerConfig {
                real_epoch_ms: Some(RECORDED_MS),
                weather_seed: Some(5),
                weather_access: ClockAccess::Host,
                ..Default::default()
            };
            let mut s = GameServer::new(route.clone(), config);
            s.set_weather_fetcher(Box::new(fetcher()));
            let joined: Vec<_> = (0..riders)
                .map(|i| join(&mut s, &format!("Rider {i}"), true, true))
                .collect();
            for (i, (_, r)) in joined.iter().enumerate() {
                let d = 1_000.0 + length * i as f64 / 50.0;
                s.session_mut_for_tests().teleport(*r, d);
            }
            ask(&mut s, joined[0].0, real(Choice::Only(Provider::OpenMeteo)));
            run(&mut s, 5.0);
            let cells = s.regional_weather().cells.len();
            let union = prost::Message::encoded_len(&s.weather_message());
            let (mut weather, mut all, mut messages, mut most) = (0, 0, 0, 0);
            const SECONDS: usize = 10;
            for _ in 0..SECONDS * 50 {
                let mut mine = s.tick();
                mine.extend(
                    s.take_directed()
                        .into_iter()
                        .filter(|(c, _)| *c == joined[0].0)
                        .map(|(_, b)| b),
                );
                for b in mine {
                    all += b.len();
                    if let Ok(S::Snapshot(m)) = decode_server(&b)
                        && let Some(w) = &m.weather
                    {
                        messages += 1;
                        weather += prost::Message::encoded_len(w);
                        most = most.max(w.cells.len());
                    }
                }
            }
            println!(
                "{riders} riders, {cells} cells: {} weather bytes/s in {} messages/s \
                 (at most {most} cells) of {} bytes/s; one message {} bytes, with every \
                 rider's cells {union} bytes",
                weather / SECONDS,
                messages as f64 / SECONDS as f64,
                all / SECONDS,
                weather / messages,
            );
            assert!(most <= 4, "{most} cells");
            per_client.push(weather);
        }
        for w in &per_client[1..] {
            assert!(
                *w as f64 <= per_client[0] as f64 * 1.1,
                "grows with the riders: {per_client:?}"
            );
        }
    }
}
