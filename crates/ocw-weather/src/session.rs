//! The session's weather (spec §14 Phase 9, 9A / 9E): owned by the game
//! server like the world clock (§6.1), on **session time** (the server's
//! ticks), sent in `Welcome` and the snapshots.
//!
//! - A weather is either *fixed* (set by the host: at once or as a smooth
//!   transition over a chosen time) or *simulated*: a seeded stochastic
//!   model passes fronts and showers through (a Markov chain over the
//!   presets with varied intensities, durations and transitions), so a
//!   long ride is not static. Real weather (S7) will feed the same state.
//! - The ground's memory ([`Ground`]: road wetness, puddles, snow cover) is
//!   integrated every tick.
//! - Lightning strikes are drawn once per second of session time at the
//!   weather's rate ([`crate::lightning::slot_strike`]) and kept a few
//!   seconds, so every snapshot in that time carries them.
//! - **The temperature comes from the place** (spec 14 Phase 9, 9E, the
//!   report of 2026-12-21: "clear 18 °C" over snow at 2 168 m in
//!   December): the server feeds the climatological air of the weather's
//!   place, date, hour and altitude ([`ClimateAir`], from
//!   `ocw_sky::season::ClimateAir` – the numbers the snow line comes from)
//!   once a second, and every weather whose temperature follows the climate
//!   ([`Temperature::Climate`]: the start, presets, the simulation) shows
//!   that air: the daily swing by the clouds, the simulation's own
//!   deviation, snow at most +0.5 °C and rain at least +1 °C. A
//!   temperature set on purpose (custom `temp=`, [`Temperature::Set`]) and
//!   real weather's measurement stay as given.

use crate::ground::Ground;
use crate::lightning::{self, Strike, unit};
use crate::presets::{nearest, preset};
use crate::state::{Precip, WeatherState, drift_clear_air, is_clear_air, smooth};

/// The climatological air at the weather's place and moment (fed by the
/// server, from `ocw_sky::season::ClimateAir`): the day's mean temperature
/// at the place's altitude and where the day stands in its cycle (−1 at
/// sunrise … +1 mid-afternoon).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClimateAir {
    pub mean_c: f32,
    pub swing: f32,
}

impl ClimateAir {
    /// The air's temperature under `cloud_cover` (0–1): clear days swing
    /// more ([`day_half_range_c`]).
    pub fn temperature_c(&self, cloud_cover: f32) -> f32 {
        self.mean_c + self.swing.clamp(-1.0, 1.0) * day_half_range_c(cloud_cover)
    }
}

/// Half the difference between a day's warmest and coldest hour (°C): 6
/// under a clear sky, 1.5 under a closed one.
pub fn day_half_range_c(cloud_cover: f32) -> f32 {
    1.5 + 4.5 * (1.0 - cloud_cover.clamp(0.0, 1.0))
}

/// What falls holds the air near freezing: snow falls at most at +0.5 °C,
/// rain and drizzle at least at +1 °C, sleet between −0.5 and +2.5 °C.
pub fn held_by_precip(precip: Precip, precip_mm_h: f32, t_c: f32) -> f32 {
    if precip_mm_h <= 0.0 {
        return t_c;
    }
    match precip {
        Precip::Snow => t_c.min(0.5),
        Precip::Sleet => t_c.clamp(-0.5, 2.5),
        Precip::Rain | Precip::Drizzle => t_c.max(1.0),
        _ => t_c,
    }
}

/// How a weather's temperature is found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Temperature {
    /// The place's climatological air ([`ClimateAir`]) plus this deviation
    /// (°C): the start, presets, the simulation.
    Climate { deviation_c: f32 },
    /// The state's own temperature: set on purpose (custom `temp=`), real
    /// weather's measurement.
    Set,
}

impl Default for Temperature {
    fn default() -> Self {
        Self::Climate { deviation_c: 0.0 }
    }
}

/// What a weather request asks of the temperature (`WeatherRequest.
/// temperature`, spec 6.2: an added field; older clients send `Climate`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TemperatureRule {
    /// Follow the place's climate (presets, a random weather).
    #[default]
    Climate,
    /// As the weather has it now (field changes without `temp=`, `weather
    /// fixed`).
    Keep,
    /// The target's own temperature (`temp=`).
    Set,
}

/// How the weather is chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Set by the host (or the default): stays until changed.
    Fixed,
    /// The simulation evolves it (seeded).
    Simulated,
    /// Real weather from the providers (S7): the server sets it from the
    /// data for the session's place and moment ([`SessionWeather::set_real`]).
    Real,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::Simulated => "simulated",
            Self::Real => "real",
        }
    }
}

/// Strikes are kept this long after their flash (s): every snapshot in
/// that time carries them (unreliable datagrams may be lost).
pub const STRIKE_KEEP_S: f64 = 3.0;
/// A tick longer than this (a suspended machine) is cut (s).
const MAX_STEP_S: f64 = 10.0;

/// See the module docs.
#[derive(Debug, Clone)]
pub struct SessionWeather {
    from: WeatherState,
    to: WeatherState,
    start_t: f64,
    duration_s: f64,
    mode: Mode,
    sim_seed: u64,
    sim_step: u64,
    /// The simulation's base temperature (the weather when it started).
    sim_base_c: f32,
    /// How the start's and the target's temperatures are found.
    from_temp: Temperature,
    to_temp: Temperature,
    /// The place's climatological air (the server's; `None`: the states'
    /// own temperatures).
    climate: Option<ClimateAir>,
    next_change_t: f64,
    ground: Ground,
    last_t: Option<f64>,
    seed: u64,
    revision: u32,
    immediate: bool,
    strikes: Vec<Strike>,
    next_slot: Option<i64>,
    /// The weather the simulation started from and when (session time):
    /// every regional cell's own simulation starts there too
    /// ([`crate::region::simulated_cell`], spec 4.7.5 W6 (b)).
    sim_origin: Option<(f64, Box<SessionWeather>)>,
}

impl SessionWeather {
    /// A clear, fixed weather; `seed` drives the lightning, the gusts and
    /// (unless one is given) the simulation.
    pub fn new(seed: u64) -> Self {
        Self::with(WeatherState::default(), seed)
    }

    /// Starts with `w` (fixed), the ground settled for it.
    pub fn with(w: WeatherState, seed: u64) -> Self {
        let w = w.clamped();
        // A preset's offset against the place's air (Q15 (c)).
        let start_temp = Temperature::Climate {
            deviation_c: crate::presets::climate_offset_of(&w),
        };
        Self {
            from: w,
            to: w,
            start_t: 0.0,
            duration_s: 0.0,
            mode: Mode::Fixed,
            sim_seed: seed,
            sim_step: 0,
            sim_base_c: w.temperature_c,
            from_temp: start_temp,
            to_temp: start_temp,
            climate: None,
            next_change_t: 0.0,
            ground: Ground::settled(&w),
            last_t: None,
            seed,
            revision: 0,
            immediate: true,
            strikes: Vec::new(),
            next_slot: None,
            sim_origin: None,
        }
    }

    /// The weather at session time `t` (during a transition: eased between
    /// the old and the new state).
    pub fn now(&self, t: f64) -> WeatherState {
        let p = self.progress(t);
        let mut w = self.from.lerp(&self.to, p);
        if self.climate.is_some() {
            let a = self.temperature_of(&self.from, self.from_temp);
            let b = self.temperature_of(&self.to, self.to_temp);
            w.temperature_c = if p >= 1.0 { b } else { a + (b - a) * p };
        }
        w
    }

    /// The temperature `w` shows under `rule` with the current climate.
    fn temperature_of(&self, w: &WeatherState, rule: Temperature) -> f32 {
        match (rule, self.climate) {
            (Temperature::Climate { deviation_c }, Some(c)) => held_by_precip(
                w.precip,
                w.precip_mm_h,
                c.temperature_c(w.cloud_cover) + deviation_c,
            )
            .clamp(-60.0, 60.0),
            _ => w.temperature_c,
        }
    }

    /// The place's climatological air from now on (the server, once a
    /// second: the weather's place, date, hour and altitude); weathers
    /// that follow the climate show it at once (no new revision: clients
    /// ease to it).
    pub fn set_climate(&mut self, climate: Option<ClimateAir>) {
        self.climate = climate;
    }

    pub fn climate(&self) -> Option<ClimateAir> {
        self.climate
    }

    /// How the target's temperature is found.
    pub fn temperature_rule(&self) -> Temperature {
        self.to_temp
    }

    fn progress(&self, t: f64) -> f32 {
        if self.duration_s <= 0.0 {
            return 1.0;
        }
        smooth(0.0, 1.0, ((t - self.start_t) / self.duration_s) as f32)
    }

    /// Where a transition goes (the current state when there is none),
    /// with the temperature it shows.
    pub fn target(&self) -> WeatherState {
        WeatherState {
            temperature_c: self.temperature_of(&self.to, self.to_temp),
            ..self.to
        }
    }

    /// Seconds until the transition reaches its target (0: reached).
    pub fn transition_left_s(&self, t: f64) -> f64 {
        (self.start_t + self.duration_s - t).max(0.0)
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    pub fn ground(&self) -> Ground {
        self.ground
    }

    /// The simulation's seed (spec §14 Phase 9, S5: `weather.status`).
    pub fn sim_seed(&self) -> u64 {
        self.sim_seed
    }

    /// Where and when the running simulation started (`None`: not
    /// simulated): the weather before it, unchanged.
    pub fn sim_origin(&self) -> Option<(f64, &SessionWeather)> {
        match (self.mode, &self.sim_origin) {
            (Mode::Simulated, Some((t, w))) => Some((*t, w)),
            _ => None,
        }
    }

    /// The seed of the gusts and the lightning.
    pub fn seed(&self) -> u64 {
        self.seed
    }

    /// Counts the changes asked for (clients snap to a change made at
    /// once, [`SessionWeather::immediate`]).
    pub fn revision(&self) -> u32 {
        self.revision
    }

    /// Whether the last change was made at once (no transition).
    pub fn immediate(&self) -> bool {
        self.immediate
    }

    /// The strikes of the last [`STRIKE_KEEP_S`] seconds (and any whose
    /// flash is still to come within the current second).
    pub fn strikes(&self) -> &[Strike] {
        &self.strikes
    }

    /// Sets the weather to `target` (fixed from now on), at once
    /// (`transition_s` ≤ 0) or eased over `transition_s` seconds from the
    /// current state. `settle_ground`: a weather set at once also gets its
    /// ground ([`Ground::settled`]: a rain preset has wet roads at once).
    /// The temperature follows the place's climate ([`TemperatureRule::
    /// Climate`]; [`SessionWeather::set_with`] for the others).
    pub fn set(&mut self, t: f64, target: WeatherState, transition_s: f64, settle_ground: bool) {
        self.set_with(
            t,
            target,
            transition_s,
            settle_ground,
            TemperatureRule::Climate,
        );
    }

    /// [`SessionWeather::set`] with the request's temperature rule.
    pub fn set_with(
        &mut self,
        t: f64,
        target: WeatherState,
        transition_s: f64,
        settle_ground: bool,
        rule: TemperatureRule,
    ) {
        let temp = match rule {
            // The preset's offset against the place's air (Q15 (c)).
            TemperatureRule::Climate => Temperature::Climate {
                deviation_c: crate::presets::climate_offset_of(&target),
            },
            TemperatureRule::Keep => self.to_temp,
            TemperatureRule::Set => Temperature::Set,
        };
        self.change(t, target.clamped(), transition_s, temp);
        self.mode = Mode::Fixed;
        if self.immediate && settle_ground {
            self.ground = Ground::settled(&self.to);
        }
    }

    /// The real weather's next state (spec §14 Phase 9, S7): like
    /// [`SessionWeather::set`], but the mode is [`Mode::Real`]; a target
    /// equal to the current one changes nothing (no new revision).
    pub fn set_real(
        &mut self,
        t: f64,
        target: WeatherState,
        transition_s: f64,
        settle_ground: bool,
    ) {
        let target = target.clamped();
        if self.mode == Mode::Real && self.to == target && !settle_ground {
            return;
        }
        // The measurement is the temperature (already at the place's height).
        self.change(t, target, transition_s, Temperature::Set);
        self.mode = Mode::Real;
        if self.immediate && settle_ground {
            self.ground = Ground::settled(&self.to);
        }
    }

    fn change(&mut self, t: f64, target: WeatherState, transition_s: f64, temp: Temperature) {
        // A reached climate target goes on following it; a weather caught
        // in a transition starts from the temperature it shows.
        self.from_temp = if self.progress(t) >= 1.0 {
            self.to_temp
        } else {
            Temperature::Set
        };
        self.from = self.now(t);
        self.to = target;
        self.to_temp = temp;
        self.start_t = t;
        self.duration_s = transition_s.max(0.0);
        self.immediate = self.duration_s == 0.0;
        self.revision = self.revision.wrapping_add(1);
    }

    /// Overrides the ground (the console's `weather wet=…`, tests).
    pub fn set_ground(&mut self, ground: Ground) {
        self.ground = ground;
        self.immediate = true;
        self.revision = self.revision.wrapping_add(1);
    }

    /// The simulation evolves the weather from now on, seeded by `seed`.
    pub fn simulate(&mut self, t: f64, seed: u64) {
        let mut origin = self.clone();
        origin.sim_origin = None;
        self.sim_origin = Some((t, Box::new(origin)));
        self.mode = Mode::Simulated;
        self.sim_seed = seed;
        self.sim_step = 0;
        self.sim_base_c = self.now(t).temperature_c;
        self.next_change_t = t;
        self.revision = self.revision.wrapping_add(1);
    }

    /// A strike now at `distance_m` and `bearing_deg` (the console's test
    /// strike; real ones come from the rate).
    pub fn strike(&mut self, t: f64, distance_m: f32, bearing_deg: f32) -> Strike {
        let id = lightning::test_id(t, |id| self.strikes.iter().any(|s| s.id == id));
        let s = Strike {
            id,
            at_s: t,
            distance_m: distance_m.clamp(lightning::MIN_DISTANCE_M * 0.4, lightning::AUDIBLE_M),
            bearing_deg: bearing_deg.rem_euclid(360.0),
            intensity: 1.0,
            seed: (unit(self.seed, u64::from(id), 99) * f64::from(u32::MAX)) as u32,
        };
        self.strikes.push(s);
        s
    }

    /// The same strike as in another cell of the regional weather (a test
    /// strike falls near every rider); once.
    pub fn add_strike(&mut self, s: Strike) {
        if self.strikes.iter().all(|o| o.id != s.id) {
            self.strikes.push(s);
        }
    }

    /// Advances to session time `t`: the ground, the lightning, the
    /// simulation.
    pub fn tick(&mut self, t: f64) {
        let dt = self
            .last_t
            .map_or(0.0, |last| (t - last).clamp(0.0, MAX_STEP_S));
        self.last_t = Some(t);
        let now = self.now(t);
        self.ground.step(&now, dt as f32);
        // One draw per whole second of session time.
        let slot = t.floor() as i64;
        let first = self.next_slot.unwrap_or(slot);
        for s in first..=slot {
            let rate = self.now(s as f64).lightning_per_min;
            if let Some((frac, d, bearing, intensity, seed)) =
                lightning::slot_strike(self.seed, s, rate)
            {
                self.strikes.push(Strike {
                    id: lightning::slot_id(s),
                    at_s: s as f64 + frac,
                    distance_m: d,
                    bearing_deg: bearing,
                    intensity,
                    seed,
                });
            }
        }
        self.next_slot = Some(slot + 1);
        self.strikes.retain(|s| s.at_s >= t - STRIKE_KEEP_S);
        if self.mode == Mode::Simulated && t >= self.next_change_t {
            self.simulation_step(t);
        }
    }

    /// The simulation's next weather: a step of the chain from the preset
    /// nearest to the current target, varied, for 8–25 minutes, reached
    /// over 2–6 minutes.
    fn simulation_step(&mut self, t: f64) {
        let k = self.sim_step;
        self.sim_step += 1;
        let sim_seed = self.sim_seed;
        let r = |n: u64| unit(sim_seed, k, n) as f32;
        let from = nearest(&self.to);
        let next = pick(next_of(from), r(1));
        let mut w = preset(next).unwrap_or_default();
        // Around the session's temperature, not the presets' own: with the
        // place's climate its air, the preset's offset (Q15 (c)) and a
        // deviation of up to ±2 °C.
        let spread_c = (r(2) - 0.5) * 4.0;
        let deviation_c = spread_c + crate::presets::climate_offset_c(next);
        match self.climate {
            Some(c) => w.temperature_c = c.temperature_c(w.cloud_cover) + deviation_c,
            None => {
                let shift = self.sim_base_c - preset("clear").unwrap_or_default().temperature_c;
                w.temperature_c += shift + spread_c;
            }
        }
        if w.precipitating() && matches!(w.precip, Precip::Rain | Precip::Drizzle) {
            if w.temperature_c < 1.5 {
                w.precip = Precip::Snow;
                w.precip_mm_h = (w.precip_mm_h * 0.4).max(0.5);
                w.lightning_per_min = 0.0;
            } else if w.temperature_c < 3.0 {
                w.precip = Precip::Sleet;
            }
        }
        w.cloud_cover = (w.cloud_cover + (r(3) - 0.5) * 0.2).clamp(0.0, 1.0);
        w.wind_mps *= 0.7 + 0.6 * r(4);
        w.gust_mps = (w.gust_mps * (0.7 + 0.6 * r(4))).max(w.wind_mps);
        w.wind_from_deg = (w.wind_from_deg + (r(5) - 0.5) * 60.0).rem_euclid(360.0);
        w.precip_mm_h *= 0.6 + 0.9 * r(6);
        // The air's moisture varies, and with it how far a clear day sees
        // (spec 4.7.4 Q13 (b)): the clear air drifts between 40 and 250 km;
        // haze, mist, fog and what falls keep the preset's.
        let dh = (r(9) - 0.5) * 0.3;
        w.humidity = (w.humidity + dh).clamp(0.05, 1.0);
        if !w.precipitating() && is_clear_air(w.fog_visibility_m) {
            w.fog_visibility_m = drift_clear_air(w.fog_visibility_m, dh);
        }
        let transition = 120.0 + 240.0 * f64::from(r(7));
        let temp = match self.climate {
            Some(_) => Temperature::Climate { deviation_c },
            None => Temperature::Set,
        };
        self.change(t, w.clamped(), transition, temp);
        self.next_change_t = t + 480.0 + 1020.0 * f64::from(r(8));
    }

    /// "rain 4.0 mm/h, … (fixed)", "… → thunderstorm in 40 s (simulated)".
    pub fn describe(&self, t: f64) -> String {
        let mut s = self.now(t).summary();
        let left = self.transition_left_s(t);
        if left > 0.0 {
            s += &format!(" -> {} in {left:.0} s", self.to.condition().label());
        }
        s + &format!(" ({})", self.mode.name())
    }
}

/// The chain: what may follow a preset, with weights.
fn next_of(p: &str) -> &'static [(&'static str, f32)] {
    match p {
        // A drifted clear air near the *very clear* preset's.
        "very-clear" => &[
            ("clear", 0.35),
            ("fair", 0.4),
            ("windy", 0.1),
            ("very-clear", 0.15),
        ],
        "clear" => &[
            ("fair", 0.5),
            ("cloudy", 0.2),
            ("windy", 0.1),
            ("mist", 0.1),
            ("clear", 0.1),
        ],
        "fair" => &[
            ("clear", 0.25),
            ("cloudy", 0.45),
            ("windy", 0.1),
            ("fair", 0.2),
        ],
        "cloudy" => &[
            ("fair", 0.25),
            ("overcast", 0.3),
            ("light-rain", 0.25),
            ("thunderstorm", 0.08),
            ("cloudy", 0.12),
        ],
        "overcast" => &[
            ("cloudy", 0.25),
            ("drizzle", 0.2),
            ("light-rain", 0.25),
            ("rain", 0.2),
            ("overcast", 0.1),
        ],
        "mist" => &[
            ("fair", 0.4),
            ("cloudy", 0.3),
            ("fog", 0.1),
            ("overcast", 0.2),
        ],
        "fog" => &[("mist", 0.6), ("overcast", 0.4)],
        "drizzle" => &[("overcast", 0.4), ("light-rain", 0.3), ("mist", 0.3)],
        "light-rain" => &[
            ("rain", 0.3),
            ("overcast", 0.35),
            ("cloudy", 0.25),
            ("drizzle", 0.1),
        ],
        "rain" => &[
            ("heavy-rain", 0.2),
            ("light-rain", 0.35),
            ("overcast", 0.3),
            ("thunderstorm", 0.1),
            ("storm", 0.05),
        ],
        "heavy-rain" => &[("rain", 0.5), ("thunderstorm", 0.2), ("overcast", 0.3)],
        "thunderstorm" => &[
            ("heavy-rain", 0.3),
            ("rain", 0.3),
            ("cloudy", 0.3),
            ("hail", 0.1),
        ],
        "hail" => &[("thunderstorm", 0.5), ("rain", 0.5)],
        "storm" => &[("rain", 0.5), ("windy", 0.5)],
        "windy" => &[
            ("fair", 0.4),
            ("cloudy", 0.3),
            ("storm", 0.1),
            ("windy", 0.2),
        ],
        // Snow and sleet: back through the grey.
        _ => &[("overcast", 0.5), ("cloudy", 0.3), ("light-rain", 0.2)],
    }
}

fn pick(options: &'static [(&'static str, f32)], u: f32) -> &'static str {
    let total: f32 = options.iter().map(|o| o.1).sum();
    let mut x = u * total;
    for (name, w) in options {
        if x < *w {
            return name;
        }
        x -= w;
    }
    options.last().map_or("clear", |o| o.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(w: &mut SessionWeather, from: f64, to: f64) {
        let mut t = from;
        while t <= to {
            w.tick(t);
            t += 0.02;
        }
    }

    /// The Port d'Envalira at 08:35 on 21 December (the report of
    /// 2026-12-21): the climatology's mean at 2 168 m and the morning's
    /// place in the daily cycle (`ocw_sky::season::ClimateAir`).
    const ENVALIRA_MORNING: ClimateAir = ClimateAir {
        mean_c: -2.9,
        swing: -0.83,
    };

    /// The start and every preset follow the place's climate: no "clear
    /// 18 °C" over the snow at 2 168 m in December; clouds damp the daily
    /// swing; snow falls below +0.5 °C, rain at +1 °C or more.
    #[test]
    fn the_temperature_follows_the_places_climate() {
        let mut w = SessionWeather::new(1);
        assert_eq!(w.now(0.0).temperature_c, 18.0, "without a climate");
        w.set_climate(Some(ENVALIRA_MORNING));
        let clear = w.now(0.0);
        assert!(clear.temperature_c < -5.0, "{}", clear.hud());
        assert_eq!(clear.hud(), "clear -8 °C");
        assert_eq!(w.revision(), 0, "the climate is no change of the weather");
        w.set(1.0, preset("overcast").unwrap(), 0.0, true);
        let overcast = w.now(1.0).temperature_c;
        assert!(
            overcast > clear.temperature_c && overcast < -3.0,
            "{overcast}"
        );
        w.set(2.0, preset("rain").unwrap(), 0.0, true);
        assert_eq!(w.now(2.0).temperature_c, 1.0, "rain holds the air at +1 °C");
        // A warm July noon: snow still falls at +0.5 °C at most.
        w.set_climate(Some(ClimateAir {
            mean_c: 19.8,
            swing: 0.5,
        }));
        w.set(3.0, preset("snow").unwrap(), 0.0, true);
        assert_eq!(w.now(3.0).temperature_c, 0.5);
        w.set(4.0, preset("clear").unwrap(), 0.0, true);
        let noon = w.now(4.0).temperature_c;
        assert!((20.0..=25.0).contains(&noon), "{noon}");
        // The target the snapshots carry shows the same.
        assert_eq!(w.target().temperature_c, noon);
    }

    /// Each preset is the place's air plus its own offset (Q15 (c)), with
    /// what falls holding the air near freezing on top: at the Envalira on
    /// a December morning snow is colder than the grey sky and rain stays
    /// at +1 °C; at Vaduz on a July noon rain is cooler than the clear sky
    /// and a thunderstorm warm.
    #[test]
    fn presets_are_the_places_air_with_their_offsets() {
        let at = |climate: ClimateAir, name: &str| {
            let mut w = SessionWeather::new(1);
            w.set_climate(Some(climate));
            w.set(1.0, preset(name).unwrap(), 0.0, true);
            w.now(1.0).temperature_c
        };
        let air = |climate: ClimateAir, name: &str| {
            let p = preset(name).unwrap();
            climate.temperature_c(p.cloud_cover) + crate::presets::climate_offset_c(name)
        };
        let e = ENVALIRA_MORNING;
        for name in ["clear", "overcast", "fog", "mist", "windy"] {
            assert!((at(e, name) - air(e, name)).abs() < 1e-5, "{name}");
        }
        assert_eq!(at(e, "rain"), 1.0, "rain holds +1 °C");
        assert!(at(e, "snow") < at(e, "overcast") - 1.5);
        assert!(at(e, "heavy-snow") < at(e, "snow"));
        assert!(at(e, "heavy-snow") < -7.0, "{}", at(e, "heavy-snow"));
        let july = ClimateAir {
            mean_c: 19.8,
            swing: 0.5,
        };
        let (clear, rain, storm) = (
            at(july, "clear"),
            at(july, "rain"),
            at(july, "thunderstorm"),
        );
        assert!((20.0..=25.0).contains(&clear), "{clear}");
        assert!(rain < clear - 3.0, "{rain} vs {clear}");
        assert!((rain - air(july, "rain")).abs() < 1e-5);
        assert!(storm > rain + 3.0 && storm > 21.0, "{storm}");
        assert_eq!(at(july, "snow"), 0.5, "snow at +0.5 °C at most");
        assert!(at(july, "windy") > clear);
    }

    /// Going up the climb: a colder climate (the server's next second) is
    /// shown at once, without a new revision; a transition eases from the
    /// temperature shown to the target's climate.
    #[test]
    fn the_climate_moves_with_the_place_and_transitions_ease() {
        let mut w = SessionWeather::new(1);
        w.set_climate(Some(ClimateAir {
            mean_c: 2.0,
            swing: 0.0,
        }));
        let low = w.now(0.0).temperature_c;
        w.set_climate(Some(ClimateAir {
            mean_c: -3.0,
            swing: 0.0,
        }));
        assert!((low - w.now(0.0).temperature_c - 5.0).abs() < 1e-4);
        w.set(10.0, preset("rain").unwrap(), 100.0, false);
        assert_eq!(w.now(10.0).temperature_c, -3.0, "starts where it was");
        let mid = w.now(60.0).temperature_c;
        assert!(mid > -3.0 && mid < 1.0, "{mid}");
        assert_eq!(w.now(110.0).temperature_c, 1.0);
    }

    /// A temperature set on purpose (`temp=`) stays; a field change
    /// without it keeps the rule; a preset follows the climate again; real
    /// weather's measurement is the temperature.
    #[test]
    fn a_set_temperature_stays_and_a_preset_follows_the_climate_again() {
        let mut w = SessionWeather::new(1);
        w.set_climate(Some(ENVALIRA_MORNING));
        let custom = WeatherState {
            temperature_c: 14.0,
            ..preset("clear").unwrap()
        };
        w.set_with(1.0, custom, 0.0, false, TemperatureRule::Set);
        assert_eq!(w.now(1.0).temperature_c, 14.0);
        assert_eq!(w.temperature_rule(), Temperature::Set);
        let windy = WeatherState {
            wind_mps: 9.0,
            ..w.now(1.0)
        };
        w.set_with(2.0, windy, 0.0, false, TemperatureRule::Keep);
        assert_eq!(w.now(2.0).temperature_c, 14.0);
        w.set(3.0, preset("clear").unwrap(), 0.0, false);
        assert!(w.now(3.0).temperature_c < -5.0);
        w.set_with(
            4.0,
            preset("fair").unwrap(),
            0.0,
            false,
            TemperatureRule::Keep,
        );
        assert!(w.now(4.0).temperature_c < -4.0, "kept: the climate");
        let measured = WeatherState {
            temperature_c: -9.5,
            ..preset("clear").unwrap()
        };
        w.set_real(5.0, measured, 0.0, true);
        assert_eq!(w.now(5.0).temperature_c, -9.5);
    }

    /// The simulation follows the climate with its own small deviation:
    /// at the Envalira in December it stays cold, and what falls is snow.
    #[test]
    fn the_simulation_follows_the_climate() {
        let mut w = SessionWeather::new(7);
        w.set_climate(Some(ENVALIRA_MORNING));
        w.simulate(0.0, 42);
        let mut t = 0.0;
        while t < 6.0 * 3600.0 {
            w.tick(t);
            let n = w.now(t);
            assert!(n.temperature_c < 1.0, "{t}: {}", n.summary());
            if n.precip_mm_h > 0.2 {
                assert!(
                    matches!(n.precip, Precip::Snow | Precip::Sleet | Precip::Hail),
                    "{t}: {}",
                    n.summary()
                );
            }
            t += 5.0;
        }
    }

    #[test]
    fn a_transition_eases_from_the_current_state_to_the_target() {
        let mut w = SessionWeather::new(1);
        let clear = preset("clear").unwrap();
        assert_eq!(w.now(0.0), clear);
        let storm = preset("thunderstorm").unwrap();
        w.set(10.0, storm, 60.0, true);
        assert!(!w.immediate());
        assert_eq!(w.now(10.0), clear, "starts where it was");
        assert_eq!(w.now(70.0), storm);
        assert_eq!(w.transition_left_s(40.0), 30.0);
        let mid = w.now(40.0);
        assert!(mid.cloud_cover > clear.cloud_cover && mid.cloud_cover < storm.cloud_cover);
        // Eased: slow at the ends.
        let early = w.now(13.0).cloud_cover - clear.cloud_cover;
        let middle = w.now(43.0).cloud_cover - w.now(40.0).cloud_cover;
        assert!(early < middle);
        // A new change half way starts from where it is.
        w.set(40.0, clear, 0.0, true);
        assert_eq!(w.now(40.0), clear);
        assert!(w.immediate());
        assert!(w.describe(40.0).ends_with("(fixed)"));
    }

    #[test]
    fn the_ground_follows_the_weather_and_presets_set_at_once_settle_it() {
        let mut w = SessionWeather::new(1);
        w.set(0.0, preset("heavy-rain").unwrap(), 0.0, true);
        assert!(w.ground().puddles() > 0.9, "settled");
        // A field change at once keeps the ground.
        let g = w.ground();
        let warmer = WeatherState {
            temperature_c: 20.0,
            ..w.target()
        };
        w.set(0.0, warmer, 0.0, false);
        assert_eq!(w.ground(), g);
        // A transition to fair: the road dries over time, ticked.
        w.set(0.0, preset("fair").unwrap(), 30.0, true);
        run(&mut w, 0.0, 600.0);
        assert!(w.ground().puddle_mm < g.puddle_mm);
        w.set_ground(Ground::with_factors(0.0, 0.0, 1.0));
        assert_eq!(w.ground().snow_cover(), 1.0);
    }

    /// Lightning: at the rate, deterministic for the seed, kept a few
    /// seconds; none in clear weather.
    #[test]
    fn lightning_strikes_at_the_rate_and_is_kept_briefly() {
        let mut calm = SessionWeather::new(5);
        run(&mut calm, 0.0, 120.0);
        assert!(calm.strikes().is_empty());
        let storm = WeatherState {
            lightning_per_min: 30.0,
            ..preset("thunderstorm").unwrap()
        };
        let mut a = SessionWeather::with(storm, 5);
        let mut b = SessionWeather::with(storm, 5);
        let mut seen = std::collections::BTreeMap::new();
        let mut t = 0.0;
        while t < 600.0 {
            a.tick(t);
            b.tick(t);
            assert_eq!(a.strikes(), b.strikes(), "the same seed, the same strikes");
            for s in a.strikes() {
                assert!(s.at_s >= t - STRIKE_KEEP_S && s.at_s < t + 1.0);
                seen.insert(s.id, *s);
            }
            t += 0.02;
        }
        // 600 s at 30 / min: 1 − e^−0.5 ≈ 39 % of the seconds.
        let n = seen.len() as f64;
        assert!((n / 600.0 - 0.393).abs() < 0.07, "{n}");
        // A test strike.
        let s = a.strike(600.0, 1200.0, 45.0);
        assert!(a.strikes().contains(&s));
        assert!((s.thunder_delay_s() - 3.5).abs() < 0.01);
    }

    /// The simulation evolves the weather plausibly and repeatably.
    #[test]
    fn the_simulation_passes_weathers_through_repeatably() {
        let run_sim = |seed: u64| {
            let mut w = SessionWeather::new(3);
            w.simulate(0.0, seed);
            let mut seen = Vec::new();
            let mut t = 0.0;
            while t < 6.0 * 3600.0 {
                w.tick(t);
                let c = w.now(t).condition();
                if seen.last() != Some(&c) {
                    seen.push(c);
                }
                t += 5.0;
            }
            (seen, w.now(t))
        };
        let (a, end) = run_sim(11);
        let (b, _) = run_sim(11);
        assert_eq!(a, b, "seeded");
        assert!(a.len() >= 6, "six hours bring changes: {a:?}");
        assert_ne!(run_sim(12).0, a);
        assert_eq!(end, end.clamped());
        // Cold sessions get snow instead of rain.
        let mut cold = SessionWeather::with(
            WeatherState {
                temperature_c: -6.0,
                ..preset("overcast").unwrap()
            },
            1,
        );
        cold.simulate(0.0, 4);
        let mut t = 0.0;
        while t < 24.0 * 3600.0 {
            cold.tick(t);
            let w = cold.now(t);
            assert!(
                !(w.precipitating() && w.precip == Precip::Rain),
                "rain at {}",
                w.temperature_c
            );
            t += 30.0;
        }
        assert_eq!(cold.mode(), Mode::Simulated);
        let mut w = cold.clone();
        w.set(t, preset("clear").unwrap(), 0.0, true);
        assert_eq!(w.mode(), Mode::Fixed, "a set stops the simulation");
    }

    /// Spec 4.7.4 Q13 (b): over a seeded year the simulation's clear air
    /// drifts between 40 and 250 km with the humidity – drier days see
    /// farther – and uses the range; haze, mist and what falls stay short.
    #[test]
    fn the_clear_air_drifts_between_40_and_250_km_over_a_year() {
        use crate::state::CLEAR_AIR_DRIFT_M;
        for seed in [1, 2026] {
            let mut w = SessionWeather::new(7);
            w.simulate(0.0, seed);
            let (mut lo, mut hi) = (f32::MAX, 0.0f32);
            let (mut clear, mut dry, mut moist) = (0, Vec::new(), Vec::new());
            // A year of steps (8 – 25 minutes each): about 31,000.
            let mut t = 0.0;
            while t < 365.0 * 86_400.0 {
                w.simulation_step(t);
                t = w.next_change_t;
                let s = w.target();
                assert_eq!(s, s.clamped());
                if s.precipitating() || !is_clear_air(s.fog_visibility_m) {
                    assert!(s.fog_visibility_m <= 20_000.0 || s.precipitating(), "{s:?}");
                    continue;
                }
                clear += 1;
                let v = s.fog_visibility_m;
                assert!(
                    (CLEAR_AIR_DRIFT_M.0..=CLEAR_AIR_DRIFT_M.1).contains(&v),
                    "{v}"
                );
                lo = lo.min(v);
                hi = hi.max(v);
                if s.humidity < 0.45 {
                    dry.push(v);
                } else if s.humidity > 0.65 {
                    moist.push(v);
                }
            }
            assert!(clear > 5_000, "{clear} clear-air steps");
            assert!(lo < 45_000.0 && hi > 245_000.0, "{lo} – {hi}");
            let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
            assert!(
                mean(&dry) > 1.5 * mean(&moist),
                "dry {} moist {}",
                mean(&dry),
                mean(&moist)
            );
        }
    }

    /// Real weather (S7): its own mode, eased like a set, the same target
    /// again is no change; a set or the simulation ends it.
    #[test]
    fn real_weather_has_its_own_mode() {
        let mut w = SessionWeather::new(1);
        let rain = preset("rain").unwrap();
        w.set_real(0.0, rain, 0.0, true);
        assert_eq!(w.mode(), Mode::Real);
        assert!(w.ground().wetness() > 0.5, "settled at once");
        let r = w.revision();
        w.set_real(10.0, rain, 20.0, false);
        assert_eq!(w.revision(), r, "nothing new");
        let drier = WeatherState {
            precip_mm_h: 1.0,
            ..rain
        };
        w.set_real(10.0, drier, 20.0, false);
        assert_eq!(w.revision(), r + 1);
        assert_eq!(w.transition_left_s(20.0), 10.0);
        assert!(w.describe(20.0).ends_with("(real)"));
        w.tick(20.0);
        assert_eq!(w.mode(), Mode::Real, "the tick does not simulate");
        w.set(30.0, preset("clear").unwrap(), 0.0, true);
        assert_eq!(w.mode(), Mode::Fixed);
    }

    #[test]
    fn revisions_count_the_changes() {
        let mut w = SessionWeather::new(1);
        let r = w.revision();
        w.set(0.0, preset("rain").unwrap(), 0.0, true);
        w.set_ground(Ground::default());
        w.simulate(0.0, 2);
        assert_eq!(w.revision(), r + 3);
        assert_eq!(pick(&[("a", 1.0), ("b", 1.0)], 0.75), "b");
        assert_eq!(pick(&[("a", 1.0), ("b", 1.0)], 0.25), "a");
    }
}
