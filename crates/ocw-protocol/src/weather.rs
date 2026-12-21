//! The session's weather on the wire (spec §14 Phase 9, S4): the state,
//! the ground, the lightning strikes, who may change it, and the weather
//! machine's request.

use ocw_core::RiderId;
use ocw_weather::command::GroundChange;
use ocw_weather::machine::EventWeather;
use ocw_weather::real::feed::{RealInfo, Status};
use ocw_weather::real::{Choice, Provider};
use ocw_weather::region::{Adjust, CellKey, TempRef};
use ocw_weather::{
    CloudType, Ground, Mode, Precip, SessionWeather, Strike, TemperatureRule, WeatherState,
};

use crate::v1;
use crate::{ClockAccess, access_from_wire, access_to_wire, client_message};

fn cloud_to_wire(t: CloudType) -> i32 {
    (match t {
        CloudType::Cumulus => v1::CloudType::Cumulus,
        CloudType::Stratus => v1::CloudType::Stratus,
        CloudType::Cirrus => v1::CloudType::Cirrus,
        CloudType::Cumulonimbus => v1::CloudType::Cumulonimbus,
    }) as i32
}

fn cloud_from_wire(v: i32) -> CloudType {
    match v1::CloudType::try_from(v) {
        Ok(v1::CloudType::Stratus) => CloudType::Stratus,
        Ok(v1::CloudType::Cirrus) => CloudType::Cirrus,
        Ok(v1::CloudType::Cumulonimbus) => CloudType::Cumulonimbus,
        _ => CloudType::Cumulus,
    }
}

fn precip_to_wire(p: Precip) -> i32 {
    (match p {
        Precip::None => v1::Precipitation::None,
        Precip::Drizzle => v1::Precipitation::Drizzle,
        Precip::Rain => v1::Precipitation::Rain,
        Precip::Snow => v1::Precipitation::Snow,
        Precip::Sleet => v1::Precipitation::Sleet,
        Precip::Hail => v1::Precipitation::Hail,
    }) as i32
}

fn precip_from_wire(v: i32) -> Precip {
    match v1::Precipitation::try_from(v) {
        Ok(v1::Precipitation::Drizzle) => Precip::Drizzle,
        Ok(v1::Precipitation::Rain) => Precip::Rain,
        Ok(v1::Precipitation::Snow) => Precip::Snow,
        Ok(v1::Precipitation::Sleet) => Precip::Sleet,
        Ok(v1::Precipitation::Hail) => Precip::Hail,
        _ => Precip::None,
    }
}

/// A weather state on the wire.
pub fn weather_to_wire(w: &WeatherState) -> v1::Weather {
    v1::Weather {
        cloud_cover: w.cloud_cover,
        cloud_type: cloud_to_wire(w.cloud_type),
        cloud_base_m: w.cloud_base_m,
        precip: precip_to_wire(w.precip),
        precip_mm_h: w.precip_mm_h,
        fog_visibility_m: w.fog_visibility_m,
        wind_mps: w.wind_mps,
        gust_mps: w.gust_mps,
        wind_from_deg: w.wind_from_deg,
        temperature_c: w.temperature_c,
        humidity: w.humidity,
        pressure_hpa: w.pressure_hpa,
        lightning_per_min: w.lightning_per_min,
    }
}

/// A received weather state, clamped to the valid ranges.
pub fn weather_from_wire(w: &v1::Weather) -> WeatherState {
    WeatherState {
        cloud_cover: w.cloud_cover,
        cloud_type: cloud_from_wire(w.cloud_type),
        cloud_base_m: w.cloud_base_m,
        precip: precip_from_wire(w.precip),
        precip_mm_h: w.precip_mm_h,
        fog_visibility_m: w.fog_visibility_m,
        wind_mps: w.wind_mps,
        gust_mps: w.gust_mps,
        wind_from_deg: w.wind_from_deg,
        temperature_c: w.temperature_c,
        humidity: w.humidity,
        pressure_hpa: w.pressure_hpa,
        lightning_per_min: w.lightning_per_min,
    }
    .clamped()
}

fn strike_to_wire(s: &Strike) -> v1::LightningStrike {
    v1::LightningStrike {
        id: s.id,
        at_s: s.at_s,
        distance_m: s.distance_m,
        bearing_deg: s.bearing_deg,
        intensity: s.intensity,
        seed: s.seed,
    }
}

fn provider_to_wire(p: Provider) -> i32 {
    (match p {
        Provider::MeteoSwiss => v1::WeatherProvider::Meteoswiss,
        Provider::Dwd => v1::WeatherProvider::Dwd,
        Provider::MetNorway => v1::WeatherProvider::MetNorway,
        Provider::OpenMeteo => v1::WeatherProvider::OpenMeteo,
    }) as i32
}

fn provider_from_wire(v: i32) -> Option<Provider> {
    match v1::WeatherProvider::try_from(v) {
        Ok(v1::WeatherProvider::Meteoswiss) => Some(Provider::MeteoSwiss),
        Ok(v1::WeatherProvider::Dwd) => Some(Provider::Dwd),
        Ok(v1::WeatherProvider::MetNorway) => Some(Provider::MetNorway),
        Ok(v1::WeatherProvider::OpenMeteo) => Some(Provider::OpenMeteo),
        _ => None,
    }
}

/// A data source on the wire (spec §14 Phase 9, S7).
pub fn choice_to_wire(c: Choice) -> i32 {
    match c {
        Choice::Automatic => v1::WeatherProvider::Automatic as i32,
        Choice::Only(p) => provider_to_wire(p),
    }
}

/// A received data source (unknown: automatic).
pub fn choice_from_wire(v: i32) -> Choice {
    provider_from_wire(v).map_or(Choice::Automatic, Choice::Only)
}

/// The real weather's state on the wire.
pub fn real_to_wire(r: &RealInfo) -> v1::RealWeather {
    v1::RealWeather {
        choice: choice_to_wire(r.choice),
        providers: r.providers.iter().map(|p| provider_to_wire(*p)).collect(),
        attribution: r.attribution.clone(),
        note: r.note.clone().unwrap_or_default(),
        status: (match r.status {
            Status::Waiting => v1::RealWeatherStatus::Waiting,
            Status::Live => v1::RealWeatherStatus::Live,
            Status::Stale => v1::RealWeatherStatus::Stale,
            Status::Offline => v1::RealWeatherStatus::Offline,
        }) as i32,
        data_unix_ms: r.data_ms,
        historic: r.historic,
        station: r.station.clone().unwrap_or_default(),
        snow_depth_m: r.snow_depth_m,
        snow_alt_m: r.snow_alt_m,
    }
}

/// A received real-weather state (texts cut to 200 characters).
pub fn real_from_wire(r: &v1::RealWeather) -> RealInfo {
    let text = |s: &str| -> Option<String> {
        let s: String = s.chars().take(200).collect();
        (!s.trim().is_empty()).then_some(s)
    };
    RealInfo {
        choice: choice_from_wire(r.choice),
        providers: r
            .providers
            .iter()
            .filter_map(|p| provider_from_wire(*p))
            .take(4)
            .collect(),
        attribution: text(&r.attribution).unwrap_or_default(),
        note: text(&r.note),
        status: match v1::RealWeatherStatus::try_from(r.status) {
            Ok(v1::RealWeatherStatus::Live) => Status::Live,
            Ok(v1::RealWeatherStatus::Stale) => Status::Stale,
            Ok(v1::RealWeatherStatus::Offline) => Status::Offline,
            _ => Status::Waiting,
        },
        data_ms: r.data_unix_ms,
        historic: r.historic,
        station: text(&r.station),
        snow_depth_m: r
            .snow_depth_m
            .filter(|d| d.is_finite())
            .map(|d| d.clamp(0.0, 30.0)),
        snow_alt_m: if r.snow_alt_m.is_finite() {
            r.snow_alt_m.clamp(-500.0, 9000.0)
        } else {
            0.0
        },
    }
}

/// The session weather message at session time `t` (s).
pub fn session_weather(w: &SessionWeather, t: f64, access: ClockAccess) -> v1::SessionWeather {
    session_weather_with(w, t, access, None)
}

/// [`session_weather`] with the real weather's state (spec §14 Phase 9,
/// S7; `None`: off).
pub fn session_weather_with(
    w: &SessionWeather,
    t: f64,
    access: ClockAccess,
    real: Option<&RealInfo>,
) -> v1::SessionWeather {
    let g = w.ground();
    let left = w.transition_left_s(t);
    v1::SessionWeather {
        now: Some(weather_to_wire(&w.now(t))),
        transition_left_s: left as f32,
        wetness: g.wetness(),
        puddles: g.puddles(),
        snow_cover: g.snow_cover(),
        revision: w.revision(),
        immediate: w.immediate(),
        mode: match w.mode() {
            Mode::Fixed => v1::WeatherMode::Fixed,
            Mode::Simulated => v1::WeatherMode::Simulated,
            Mode::Real => v1::WeatherMode::Real,
        } as i32,
        access: access_to_wire(access),
        seed: w.seed(),
        session_s: t,
        strikes: w.strikes().iter().map(strike_to_wire).collect(),
        target: (left > 0.0).then(|| weather_to_wire(&w.target())),
        sim_seed: match w.mode() {
            Mode::Simulated => w.sim_seed(),
            Mode::Fixed | Mode::Real => 0,
        },
        real: real.map(real_to_wire),
        physics: None,
        temperature_at: None,
        cells: Vec::new(),
    }
}

/// The regional weather's zone for a room whose place is (`lat`, `lon`)
/// (spec 4.7.5 W6 (b): the cells lie on the UTM grid of the start's
/// zone): the zone number, negative on the southern hemisphere.
pub fn weather_zone(lat: f64, lon: f64) -> i8 {
    let z = ocw_world::geo::UtmZone::of(lat, lon);
    let n = z.number as i8;
    if z.south { -n } else { n }
}

fn utm_zone(zone: i8) -> Option<ocw_world::geo::UtmZone> {
    ocw_world::geo::UtmZone::new(zone.unsigned_abs(), zone < 0)
}

/// (`lat`, `lon`) on the grid of `zone` (also beyond the zone's own
/// longitudes: a long ride keeps its room's grid).
pub fn grid_pos(zone: i8, lat: f64, lon: f64) -> Option<ocw_weather::region::GridPos> {
    let (e, n) = utm_zone(zone)?.forward(lat, lon);
    (e.is_finite() && n.is_finite()).then_some(ocw_weather::region::GridPos {
        zone,
        east_m: e,
        north_m: n,
    })
}

/// A cell's middle as (lat, lon).
pub fn cell_middle(key: CellKey) -> Option<(f64, f64)> {
    let (e, n) = key.middle();
    Some(utm_zone(key.zone)?.inverse(e, n))
}

/// Regional weather cells in a message are capped at this many (spec
/// 4.7.5 W6 (b): the cells near the riders).
pub const MAX_CELLS: usize = 256;

pub fn temperature_at_to_wire(t: &TempRef) -> v1::TemperatureAt {
    v1::TemperatureAt {
        lat: t.lat,
        lon: t.lon,
        alt_m: t.alt_m,
        adjust: match t.adjust {
            Adjust::None => v1::TemperatureAdjust::None,
            Adjust::Place => v1::TemperatureAdjust::Place,
            Adjust::Altitude => v1::TemperatureAdjust::Altitude,
        } as i32,
    }
}

pub fn temperature_at_from_wire(t: &v1::TemperatureAt) -> Option<TempRef> {
    let ok = t.lat.is_finite()
        && t.lon.is_finite()
        && t.alt_m.is_finite()
        && t.lat.abs() <= 90.0
        && t.lon.abs() <= 360.0;
    ok.then(|| TempRef {
        lat: t.lat,
        lon: t.lon,
        alt_m: t.alt_m.clamp(-500.0, 9000.0),
        adjust: match v1::TemperatureAdjust::try_from(t.adjust) {
            Ok(v1::TemperatureAdjust::Place) => Adjust::Place,
            Ok(v1::TemperatureAdjust::Altitude) => Adjust::Altitude,
            _ => Adjust::None,
        },
    })
}

/// A regional weather cell (spec 4.7.5 W6 (b)): its key and its weather
/// message (its own cells left out).
pub fn weather_cell_to_wire(key: CellKey, mut w: v1::SessionWeather) -> v1::WeatherCell {
    w.cells.clear();
    v1::WeatherCell {
        zone: i32::from(key.zone),
        east: key.east,
        north: key.north,
        weather: Some(w),
    }
}

/// A received cell (`None`: no weather or an impossible zone).
pub fn weather_cell_from_wire(c: &v1::WeatherCell) -> Option<(CellKey, WeatherInfo)> {
    let zone = i8::try_from(c.zone)
        .ok()
        .filter(|z| (1..=60).contains(&z.abs()))?;
    let w = c.weather.as_ref()?;
    Some((
        CellKey {
            zone,
            east: c.east,
            north: c.north,
        },
        weather_info(&v1::SessionWeather {
            cells: Vec::new(),
            ..w.clone()
        }),
    ))
}

/// The weather's physics rule as a client sees it (spec §14 Phase 9, S6).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PhysicsRule {
    /// The weather affects the physics now (the event's rule during an
    /// event, else the session's switch).
    pub on: bool,
    /// The session's switch (the host's).
    pub session: bool,
    /// The scene height (m) the weather's pressure holds at.
    pub pressure_y_m: f64,
}

pub fn physics_rule_to_wire(r: &PhysicsRule) -> v1::WeatherPhysics {
    v1::WeatherPhysics {
        on: r.on,
        session: r.session,
        pressure_y_m: r.pressure_y_m as f32,
    }
}

pub fn physics_rule_from_wire(w: &v1::WeatherPhysics) -> PhysicsRule {
    PhysicsRule {
        on: w.on,
        session: w.session,
        pressure_y_m: if w.pressure_y_m.is_finite() {
            f64::from(w.pressure_y_m).clamp(-20_000.0, 20_000.0)
        } else {
            0.0
        },
    }
}

/// The session weather as a client sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct WeatherInfo {
    pub now: WeatherState,
    /// A transition's target and the seconds left (`None`: none).
    pub target: Option<(WeatherState, f64)>,
    pub ground: Ground,
    pub revision: u32,
    pub immediate: bool,
    pub mode: Mode,
    pub access: ClockAccess,
    pub seed: u64,
    /// Session time of the message (s).
    pub session_s: f64,
    pub strikes: Vec<Strike>,
    /// The simulation's seed (0 when fixed; spec §14 Phase 9, S5).
    pub sim_seed: u64,
    /// Real weather (S7; `None`: off).
    pub real: Option<RealInfo>,
    /// The weather's physics rule (S6; an older server: off).
    pub physics: PhysicsRule,
    /// Where `now`'s temperature holds (spec 4.7.5 W6 (b), 9E; `None`: an
    /// older server, as given).
    pub temperature_at: Option<TempRef>,
    /// The regional weather's cells near the riders (W6 (b); empty: the
    /// same weather everywhere).
    pub cells: Vec<(CellKey, WeatherInfo)>,
}

impl WeatherInfo {
    /// The weather's physics at session time `t_s` while it affects the
    /// physics (spec §14 Phase 9, S6; `None`: it does not): the state of
    /// the message, the session's gust at `t_s`, the ground – what the
    /// server's session rides with.
    pub fn physics_at(&self, t_s: f64) -> Option<ocw_weather::WeatherPhysics> {
        self.physics.on.then(|| {
            ocw_weather::WeatherPhysics::at(
                &self.now,
                self.seed,
                t_s,
                &self.ground,
                self.physics.pressure_y_m,
            )
        })
    }

    /// Whether rider `me` may change the weather (`host`: the session's
    /// host, from the clock).
    pub fn may_change(&self, me: Option<RiderId>, host: Option<RiderId>) -> bool {
        self.access.allows(me, host)
    }
}

pub fn weather_info(w: &v1::SessionWeather) -> WeatherInfo {
    let now = w
        .now
        .as_ref()
        .map_or_else(WeatherState::default, weather_from_wire);
    WeatherInfo {
        now,
        target: w.target.as_ref().map(|t| {
            (
                weather_from_wire(t),
                f64::from(w.transition_left_s.max(0.0)),
            )
        }),
        ground: Ground::with_factors(w.wetness, w.puddles, w.snow_cover),
        revision: w.revision,
        immediate: w.immediate,
        mode: match v1::WeatherMode::try_from(w.mode) {
            Ok(v1::WeatherMode::Simulated) => Mode::Simulated,
            Ok(v1::WeatherMode::Real) => Mode::Real,
            _ => Mode::Fixed,
        },
        real: w.real.as_ref().map(real_from_wire),
        physics: w
            .physics
            .as_ref()
            .map(physics_rule_from_wire)
            .unwrap_or_default(),
        temperature_at: w.temperature_at.as_ref().and_then(temperature_at_from_wire),
        cells: w
            .cells
            .iter()
            .take(MAX_CELLS)
            .filter_map(weather_cell_from_wire)
            .collect(),
        access: access_from_wire(w.access),
        seed: w.seed,
        session_s: w.session_s,
        sim_seed: w.sim_seed,
        strikes: w
            .strikes
            .iter()
            .map(|s| Strike {
                id: s.id,
                at_s: s.at_s,
                distance_m: s.distance_m.clamp(0.0, 1e6),
                bearing_deg: s.bearing_deg,
                intensity: s.intensity.clamp(0.0, 1.0),
                seed: s.seed,
            })
            .collect(),
    }
}

/// What the weather machine asks the server for.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct WeatherChange {
    /// Go to this weather.
    pub target: Option<WeatherState>,
    /// Over this many seconds (0: at once).
    pub transition_s: f64,
    /// A preset set at once also gets its ground.
    pub settle_ground: bool,
    /// The simulation from now on with this seed (0: the server picks).
    pub simulate: Option<u64>,
    pub ground: GroundChange,
    /// A test strike: distance (m) and bearing (°).
    pub strike: Option<(f32, f32)>,
    /// Real weather from now on, from this data source (S7).
    pub real: Option<Choice>,
    /// The session's weather-physics switch (S6, Q4).
    pub physics: Option<bool>,
    /// How the target's temperature is found (9E: the place's climate by
    /// default).
    pub temperature: TemperatureRule,
}

fn temperature_rule_to_wire(r: TemperatureRule) -> i32 {
    match r {
        TemperatureRule::Climate => v1::TemperatureRule::Climate as i32,
        TemperatureRule::Keep => v1::TemperatureRule::Keep as i32,
        TemperatureRule::Set => v1::TemperatureRule::Set as i32,
    }
}

fn temperature_rule_from_wire(v: i32) -> TemperatureRule {
    match v1::TemperatureRule::try_from(v) {
        Ok(v1::TemperatureRule::Keep) => TemperatureRule::Keep,
        Ok(v1::TemperatureRule::Set) => TemperatureRule::Set,
        _ => TemperatureRule::Climate,
    }
}

/// A weather request (spec §14 Phase 9, S4).
pub fn weather_request(c: &WeatherChange) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Weather(v1::WeatherRequest {
        target: c.target.as_ref().map(weather_to_wire),
        transition_s: c.transition_s as f32,
        settle_ground: c.settle_ground,
        simulate: c.simulate.is_some(),
        seed: c.simulate.unwrap_or(0),
        wetness: c.ground.wetness,
        puddles: c.ground.puddles,
        snow_cover: c.ground.snow_cover,
        strike_distance_m: c.strike.map(|s| s.0),
        strike_bearing_deg: c.strike.map(|s| s.1),
        real: c.real.is_some(),
        provider: c.real.map_or(0, choice_to_wire),
        physics: c.physics,
        temperature: temperature_rule_to_wire(c.temperature),
    }))
}

/// An event's weather on the wire (spec §14 Phase 9, S5).
pub fn event_weather_to_wire(w: &EventWeather) -> v1::EventWeather {
    match w {
        EventWeather::Fixed { name, state } => v1::EventWeather {
            name: name.clone(),
            state: Some(weather_to_wire(state)),
            simulate: false,
            seed: 0,
        },
        EventWeather::Simulated { seed } => v1::EventWeather {
            name: "simulated".into(),
            state: None,
            simulate: true,
            seed: *seed,
        },
    }
}

/// A received event weather (clamped; `None`: neither a state nor the
/// simulation). Names are cut to 48 characters.
pub fn event_weather_from_wire(w: &v1::EventWeather) -> Option<EventWeather> {
    if w.simulate {
        return Some(EventWeather::Simulated { seed: w.seed });
    }
    let state = weather_from_wire(w.state.as_ref()?);
    let name: String = w.name.chars().take(48).collect();
    Some(EventWeather::Fixed {
        name: if name.trim().is_empty() {
            "custom".into()
        } else {
            name
        },
        state,
    })
}

/// The change a [`v1::WeatherRequest`] asks for (values clamped).
pub fn weather_change(r: &v1::WeatherRequest) -> WeatherChange {
    let share = |v: Option<f32>| v.filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 1.0));
    WeatherChange {
        target: r.target.as_ref().map(weather_from_wire),
        transition_s: f64::from(r.transition_s).clamp(0.0, 24.0 * 3600.0).max(0.0),
        settle_ground: r.settle_ground,
        simulate: r.simulate.then_some(r.seed),
        ground: GroundChange {
            wetness: share(r.wetness),
            puddles: share(r.puddles),
            snow_cover: share(r.snow_cover),
        },
        strike: r.strike_distance_m.filter(|d| d.is_finite()).map(|d| {
            (
                d,
                r.strike_bearing_deg
                    .filter(|b| b.is_finite())
                    .unwrap_or(0.0),
            )
        }),
        real: r.real.then(|| choice_from_wire(r.provider)),
        physics: r.physics,
        temperature: temperature_rule_from_wire(r.temperature),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{decode_client, decode_server, encode, server_message};
    use ocw_weather::presets::preset;

    /// An event's weather through the wire and back (spec §14 Phase 9, S5).
    #[test]
    fn event_weather_round_trip() {
        let ts = EventWeather::Fixed {
            name: "thunderstorm".into(),
            state: preset("thunderstorm").unwrap(),
        };
        assert_eq!(
            event_weather_from_wire(&event_weather_to_wire(&ts)),
            Some(ts)
        );
        let sim = EventWeather::Simulated { seed: 99 };
        assert_eq!(
            event_weather_from_wire(&event_weather_to_wire(&sim)),
            Some(sim)
        );
        // Out of range values are clamped, a missing state is no weather.
        let mut wire = event_weather_to_wire(&EventWeather::Fixed {
            name: String::new(),
            state: preset("storm").unwrap(),
        });
        wire.state.as_mut().unwrap().wind_mps = 1e9;
        let Some(EventWeather::Fixed { name, state }) = event_weather_from_wire(&wire) else {
            panic!()
        };
        assert_eq!((name.as_str(), state.wind_mps), ("custom", 90.0));
        wire.state = None;
        assert_eq!(event_weather_from_wire(&wire), None);
        // In the event's state: the label for the info.
        let e = v1::EventState {
            event_id: 3,
            kind: v1::EventKind::Race as i32,
            phase: v1::EventPhase::Countdown as i32,
            weather: Some(event_weather_to_wire(&EventWeather::Simulated { seed: 4 })),
            ..Default::default()
        };
        let info = crate::event_info(&e).unwrap();
        assert_eq!(info.weather.as_deref(), Some("simulated (seed 4)"));
    }

    /// The weather through the wire and back (spec §14 Phase 9, S4).
    #[test]
    fn session_weather_round_trip() {
        use v1::server_message::Msg as S;
        let mut w = SessionWeather::new(77);
        w.set(10.0, preset("thunderstorm").unwrap(), 60.0, true);
        w.tick(10.0);
        let s = w.strike(10.0, 2400.0, 135.0);
        let msg = session_weather(&w, 40.0, ClockAccess::Host);
        let snap = v1::Snapshot {
            server_tick: 2000,
            weather: Some(msg),
            ..Default::default()
        };
        let bytes = encode(&server_message(S::Snapshot(snap)));
        let S::Snapshot(back) = decode_server(&bytes).unwrap() else {
            panic!("a snapshot")
        };
        let info = weather_info(&back.weather.unwrap());
        assert_eq!(info.now, w.now(40.0));
        let (target, left) = info.target.unwrap();
        assert_eq!(target, preset("thunderstorm").unwrap());
        assert!((left - 30.0).abs() < 1e-3);
        assert_eq!(info.strikes, vec![s]);
        assert_eq!((info.seed, info.session_s), (77, 40.0));
        assert_eq!(info.mode, Mode::Fixed);
        assert!(!info.immediate);
        assert!(info.may_change(Some(RiderId(2)), Some(RiderId(2))));
        assert!(!info.may_change(Some(RiderId(3)), Some(RiderId(2))));
        // Every preset survives the trip.
        for (name, _) in ocw_weather::presets::PRESETS {
            let p = preset(name).unwrap();
            assert_eq!(weather_from_wire(&weather_to_wire(&p)), p, "{name}");
        }
        // Spec 4.7.4 Q13 (b): an older peer's clear air (40 km) arrives as
        // 40 km; the far clear air (300 km) passes, beyond 400 km is bound.
        let old = WeatherState {
            fog_visibility_m: 40_000.0,
            ..Default::default()
        };
        assert_eq!(weather_from_wire(&weather_to_wire(&old)), old);
        let mut wire = weather_to_wire(&preset("very-clear").unwrap());
        assert_eq!(weather_from_wire(&wire).fog_visibility_m, 300_000.0);
        wire.fog_visibility_m = 2.0e6;
        assert_eq!(weather_from_wire(&wire).fog_visibility_m, 400_000.0);
        // Real weather (S7): its mode and state through the wire.
        let mut real = SessionWeather::new(1);
        real.set_real(0.0, preset("rain").unwrap(), 0.0, true);
        let ri = RealInfo {
            choice: Choice::Only(Provider::MeteoSwiss),
            providers: vec![Provider::MeteoSwiss, Provider::MetNorway],
            attribution: "Weather: MeteoSwiss, MET Norway, CC BY 4.0".into(),
            note: Some("a note".into()),
            status: Status::Stale,
            data_ms: 1_794_654_000_000,
            historic: false,
            station: Some("Vaduz (VAD)".into()),
            snow_depth_m: Some(0.35),
            snow_alt_m: 1600.0,
        };
        let back = weather_info(&session_weather_with(
            &real,
            0.0,
            ClockAccess::Anyone,
            Some(&ri),
        ));
        assert_eq!(back.mode, Mode::Real);
        assert_eq!(back.real, Some(ri.clone()));
        // The measured snow (S8) while the data is live or stale.
        assert_eq!(ri.snow(), Some((1600.0, 0.35)));
        let off = weather_info(&session_weather(&real, 0.0, ClockAccess::Anyone));
        assert_eq!(off.real, None);
        let empty = real_from_wire(&v1::RealWeather {
            providers: vec![0, 99, 3],
            ..Default::default()
        });
        assert_eq!(
            empty.providers,
            [Provider::MetNorway],
            "automatic and unknown dropped"
        );
        assert_eq!((empty.snow_depth_m, empty.snow()), (None, None));
        assert_eq!((empty.note, empty.status), (None, Status::Waiting));
        // Without a transition: no target.
        let calm = SessionWeather::new(1);
        assert!(
            session_weather(&calm, 0.0, ClockAccess::Anyone)
                .target
                .is_none()
        );
        assert!(
            weather_info(&v1::SessionWeather::default())
                .target
                .is_none()
        );
    }

    /// The weather's physics rule through the wire (spec §14 Phase 9, S6):
    /// in the session weather, the request's switch, the event's rule.
    #[test]
    fn weather_physics_round_trip() {
        use v1::server_message::Msg as S;
        let mut w = SessionWeather::new(5);
        w.set(0.0, preset("storm").unwrap(), 0.0, true);
        let mut msg = session_weather(&w, 12.0, ClockAccess::Host);
        let rule = PhysicsRule {
            on: true,
            session: true,
            pressure_y_m: -455.0,
        };
        msg.physics = Some(physics_rule_to_wire(&rule));
        let bytes = encode(&server_message(S::Snapshot(v1::Snapshot {
            weather: Some(msg),
            ..Default::default()
        })));
        let S::Snapshot(back) = decode_server(&bytes).unwrap() else {
            panic!("a snapshot")
        };
        let info = weather_info(&back.weather.unwrap());
        assert_eq!(info.physics, rule);
        // The client's physics is the server's at the same moment.
        let server = ocw_weather::WeatherPhysics::at(&w.now(12.0), 5, 12.5, &w.ground(), -455.0);
        assert_eq!(info.physics_at(12.5), Some(server));
        // Off (and an older server): none.
        let old = weather_info(&session_weather(&w, 12.0, ClockAccess::Host));
        assert_eq!(old.physics, PhysicsRule::default());
        assert_eq!(old.physics_at(12.5), None);
        assert_eq!(
            physics_rule_from_wire(&v1::WeatherPhysics {
                pressure_y_m: f32::NAN,
                ..Default::default()
            })
            .pressure_y_m,
            0.0
        );
        // The request's switch.
        for physics in [None, Some(true), Some(false)] {
            let c = WeatherChange {
                physics,
                ..Default::default()
            };
            let crate::v1::client_message::Msg::Weather(r) =
                decode_client(&encode(&weather_request(&c))).unwrap()
            else {
                panic!("a weather request")
            };
            assert_eq!(weather_change(&r).physics, physics);
        }
        // The event's rule (Q4: absent = off), in its state and info.
        assert!(!crate::event_weather_physics(&v1::EventStart::default()));
        assert!(crate::event_weather_physics(&v1::EventStart {
            weather_physics: Some(true),
            ..Default::default()
        }));
        let mut ev = ocw_sim::Event::new(
            1,
            ocw_sim::EventKind::Race {
                length_m: 1000.0,
                laps: None,
            },
            0,
            0.0,
            Vec::new(),
        );
        assert!(
            !crate::event_info(&crate::event_state(Some(&ev), &[], 0))
                .unwrap()
                .weather_physics
        );
        ev.weather_physics = true;
        assert!(
            crate::event_info(&crate::event_state(Some(&ev), &[], 0))
                .unwrap()
                .weather_physics
        );
    }

    #[test]
    fn weather_requests_round_trip_and_are_clamped() {
        use v1::client_message::Msg;
        let c = WeatherChange {
            target: Some(preset("heavy-snow").unwrap()),
            transition_s: 90.0,
            settle_ground: true,
            simulate: None,
            ground: GroundChange {
                wetness: Some(0.5),
                puddles: None,
                snow_cover: Some(1.0),
            },
            strike: Some((800.0, 270.0)),
            real: None,
            physics: Some(true),
            temperature: TemperatureRule::Set,
        };
        let Msg::Weather(r) = decode_client(&encode(&weather_request(&c))).unwrap() else {
            panic!("a weather request")
        };
        assert_eq!(weather_change(&r), c);
        // The temperature rule (9E): each round trips; an older client's
        // request (no field) follows the climate.
        for rule in [
            TemperatureRule::Climate,
            TemperatureRule::Keep,
            TemperatureRule::Set,
        ] {
            let k = WeatherChange {
                target: Some(preset("fair").unwrap()),
                temperature: rule,
                ..Default::default()
            };
            let Msg::Weather(r) = decode_client(&encode(&weather_request(&k))).unwrap() else {
                panic!()
            };
            assert_eq!(weather_change(&r).temperature, rule);
        }
        assert_eq!(
            weather_change(&v1::WeatherRequest::default()).temperature,
            TemperatureRule::Climate
        );
        // Real weather with a data source (S7).
        for choice in Choice::ALL {
            let real = WeatherChange {
                real: Some(choice),
                transition_s: 30.0,
                ..Default::default()
            };
            let Msg::Weather(r) = decode_client(&encode(&weather_request(&real))).unwrap() else {
                panic!()
            };
            assert_eq!(weather_change(&r), real);
        }
        let sim = WeatherChange {
            simulate: Some(9),
            ..Default::default()
        };
        let Msg::Weather(r) = decode_client(&encode(&weather_request(&sim))).unwrap() else {
            panic!()
        };
        assert_eq!(weather_change(&r), sim);
        // Nonsense from the wire is clamped.
        let bad = v1::WeatherRequest {
            target: Some(v1::Weather {
                cloud_cover: 9.0,
                precip_mm_h: f32::INFINITY,
                ..Default::default()
            }),
            transition_s: -5.0,
            wetness: Some(7.0),
            ..Default::default()
        };
        let c = weather_change(&bad);
        let t = c.target.unwrap();
        assert_eq!(t.cloud_cover, 1.0);
        assert_eq!(t.precip_mm_h, 0.0);
        assert_eq!(c.transition_s, 0.0);
        assert_eq!(c.ground.wetness, Some(1.0));
    }
}
