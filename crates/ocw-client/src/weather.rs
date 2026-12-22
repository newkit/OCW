//! The session's weather on the client (spec §14 Phase 9, S4): the
//! server's weather from the welcome and the snapshots, approached
//! smoothly ([`ocw_weather::WeatherFollower`]), the lightning strikes in
//! client time (each once), the gusts on the server's session time, and
//! the [`WeatherView`] for the renderer and the sound. Shared by the
//! desktop and the browser app.

use std::collections::VecDeque;

use ocw_protocol::{WeatherInfo, v1};
use ocw_render::weather::{StrikeView, WeatherView};
use ocw_weather::region::{CellKey, Sample, adjusted_temperature, blend, weights};
use ocw_weather::{Ground, Strike, WeatherFollower, WeatherPhysics, WeatherState};

use crate::client::ClientCore;

/// Strikes are kept this long after their flash (s of client time): the
/// thunder of a strike 15 km away arrives 44 s later.
pub const STRIKE_MEMORY_S: f64 = 60.0;

/// Where the own rider is, for the regional weather (spec 4.7.5 W6 (b))
/// and the temperature by place and altitude (9E): on the globe, its
/// height and the world clock's moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RiderPlace {
    pub lat: f64,
    pub lon: f64,
    pub alt_m: f32,
    pub unix_ms: i64,
}

fn air_at(lat: f64, lon: f64, alt_m: f32, unix_ms: i64) -> ocw_weather::ClimateAir {
    let a = ocw_sky::season::ClimateAir::at(lat, lon, f64::from(alt_m), unix_ms);
    ocw_weather::ClimateAir {
        mean_c: a.mean_c as f32,
        swing: a.swing as f32,
    }
}

/// The weather at the own rider's place from the server's message (spec
/// 4.7.5 W6 (b)): the regional cells around it blended over 5 km at each
/// border, the temperature moved to its place and altitude – what the
/// server rides it in. Without cells the room's weather, its temperature
/// moved the same way; without a place the message as it is.
pub fn own_weather(info: &WeatherInfo, place: Option<RiderPlace>) -> WeatherInfo {
    let Some(p) = place else {
        return info.clone();
    };
    let here = air_at(p.lat, p.lon, p.alt_m, p.unix_ms);
    let adjust = |w: &WeatherInfo, state: &mut WeatherState| {
        let reference = w
            .temperature_at
            .and_then(|r| r.reference_for(p.lat, p.lon))
            .map(|(lat, lon, alt)| air_at(lat, lon, alt, p.unix_ms));
        state.temperature_c = adjusted_temperature(state, reference, here);
    };
    let room = || {
        let mut own = info.clone();
        adjust(info, &mut own.now);
        if let Some((t, _)) = own.target.as_mut() {
            adjust(info, t);
        }
        own.cells.clear();
        own
    };
    let Some(zone) = info.cells.first().map(|(k, _)| k.zone) else {
        return room();
    };
    let Some(pos) = ocw_protocol::grid_pos(zone, p.lat, p.lon) else {
        return room();
    };
    let cell = |k: &CellKey| info.cells.iter().find(|(c, _)| c == k).map(|(_, w)| w);
    let w = weights(pos);
    let parts: Vec<(Sample, f32)> = w
        .iter()
        .map(|(k, wt)| {
            let c = cell(k).unwrap_or(info);
            let mut state = c.now;
            adjust(c, &mut state);
            (
                Sample {
                    state,
                    ground: c.ground,
                    pressure_y_m: c.physics.pressure_y_m,
                },
                *wt,
            )
        })
        .collect();
    let Some(s) = blend(&parts) else {
        return room();
    };
    let main = w.first().and_then(|(k, _)| cell(k)).unwrap_or(info);
    let mut target = main.target;
    if w.len() > 1 {
        target = None;
    } else if let Some((t, _)) = target.as_mut() {
        adjust(main, t);
    }
    WeatherInfo {
        now: s.state,
        target,
        ground: s.ground,
        revision: main.revision,
        immediate: main.immediate,
        mode: main.mode,
        access: info.access,
        seed: info.seed,
        session_s: info.session_s,
        strikes: main.strikes.clone(),
        // The room's seed (each cell's own comes from it).
        sim_seed: info.sim_seed,
        real: main.real.clone().or_else(|| info.real.clone()),
        physics: ocw_protocol::PhysicsRule {
            pressure_y_m: s.pressure_y_m,
            ..info.physics
        },
        temperature_at: None,
        cells: Vec::new(),
    }
}

/// See the module docs.
#[derive(Debug, Clone, Default)]
pub struct WeatherClient {
    follower: WeatherFollower,
    /// The weather at the own rider's place ([`own_weather`]).
    info: Option<WeatherInfo>,
    /// The server's message as it came (the room's weather and the
    /// regional cells).
    room: Option<WeatherInfo>,
    /// The cell the own rider saw most of at the last message.
    main_cell: Option<CellKey>,
    /// Client time minus session time (s), smoothed.
    offset: Option<f64>,
    strikes: Vec<StrikeView>,
    seen: VecDeque<u32>,
    /// The session time the prediction's next tick is at (s; spec §14
    /// Phase 9, S6): from each message, then on by the ticks.
    predict_s: Option<f64>,
}

impl WeatherClient {
    /// A weather message received at client time `now_s`, `age_s` old,
    /// for a rider at `place` (spec 4.7.5 W6 (b); `None`: unknown).
    pub fn on_message(
        &mut self,
        w: &v1::SessionWeather,
        now_s: f64,
        age_s: f64,
        place: Option<RiderPlace>,
    ) {
        let room = ocw_protocol::weather_info(w);
        let mut info = own_weather(&room, place);
        // Into another cell: its own revision is no change to snap to
        // (the blend is continuous).
        let main = place.and_then(|p| {
            let zone = room.cells.first()?.0.zone;
            let pos = ocw_protocol::grid_pos(zone, p.lat, p.lon)?;
            weights(pos).first().map(|(k, _)| *k)
        });
        if main != self.main_cell {
            info.immediate = false;
            // The strikes of the cell it leaves up to now are its own
            // still: one that fell since the last message would be missed
            // (the same strike in both cells has the same id).
            let left = self
                .main_cell
                .and_then(|k| room.cells.iter().find(|(c, _)| *c == k));
            if let Some((_, c)) = left {
                for s in &c.strikes {
                    if s.at_s <= info.session_s && info.strikes.iter().all(|o| o.id != s.id) {
                        info.strikes.push(*s);
                    }
                }
            }
            self.main_cell = main;
        }
        self.room = Some(room);
        self.follower
            .on_server(info.now, info.ground, info.revision, info.immediate, now_s);
        let measured = now_s - age_s - info.session_s;
        let offset = match self.offset {
            Some(o) if (measured - o).abs() < 1.0 => o + 0.1 * (measured - o),
            _ => measured,
        };
        self.offset = Some(offset);
        for s in &info.strikes {
            if self.seen.contains(&s.id) {
                continue;
            }
            self.seen.push_back(s.id);
            if self.seen.len() > 512 {
                self.seen.pop_front();
            }
            self.strikes.push(StrikeView {
                strike: *s,
                flash_at_s: s.at_s + offset,
            });
        }
        self.strikes
            .retain(|s| s.flash_at_s > now_s - STRIKE_MEMORY_S);
        self.predict_s = Some(info.session_s + age_s.max(0.0));
        self.info = Some(info);
    }

    /// The weather's physics for the prediction's next tick (spec §14
    /// Phase 9, S6; `None`: the weather does not affect the physics): the
    /// server's state, gust and ground at the session time of that tick,
    /// which moves on by one tick.
    pub fn physics_tick(&mut self) -> Option<WeatherPhysics> {
        let info = self.info.as_ref()?;
        let t = self.predict_s.unwrap_or(info.session_s);
        self.predict_s = Some(t + ocw_core::SIM_DT);
        info.physics_at(t)
    }

    /// The weather's physics at client time `now_s`, whether it affects the
    /// physics or not (the HUD's wind; `None` before the first message).
    pub fn physics_now(&self, now_s: f64) -> Option<WeatherPhysics> {
        let info = self.info.as_ref()?;
        let t = self.session_time(now_s).unwrap_or(info.session_s);
        Some(WeatherPhysics::at(
            &info.now,
            info.seed,
            t,
            &info.ground,
            info.physics.pressure_y_m,
        ))
    }

    /// Whether the weather affects the physics now (the server's rule).
    pub fn physics_on(&self) -> bool {
        self.info.as_ref().is_some_and(|i| i.physics.on)
    }

    /// The server's last weather message at the own rider's place.
    pub fn info(&self) -> Option<&WeatherInfo> {
        self.info.as_ref()
    }

    /// The server's last weather message as it came: the room's weather
    /// and the regional cells (spec 4.7.5 W6 (b)).
    pub fn room(&self) -> Option<&WeatherInfo> {
        self.room.as_ref()
    }

    /// Whether the weather differs by region now (each rider the weather
    /// of its own place).
    pub fn regional(&self) -> bool {
        self.room.as_ref().is_some_and(|r| !r.cells.is_empty())
    }

    /// The weather and the ground at client time `now_s`.
    pub fn now(&mut self, now_s: f64) -> Option<(WeatherState, Ground)> {
        self.follower.now(now_s)
    }

    /// The server's session time at client time `now_s`.
    pub fn session_time(&self, now_s: f64) -> Option<f64> {
        self.offset.map(|o| now_s - o)
    }

    /// Strikes of the last minute, with their flash in client time.
    pub fn strikes(&self) -> &[StrikeView] {
        &self.strikes
    }

    /// The renderer's view at client time `now_s`.
    pub fn view(&mut self, now_s: f64) -> Option<WeatherView> {
        let (state, ground) = self.now(now_s)?;
        let seed = self.info.as_ref().map_or(0, |i| i.seed);
        let session_s = self.session_time(now_s).unwrap_or(now_s);
        let gust = ocw_weather::wind::gust(seed, session_s);
        let attribution = self
            .info
            .as_ref()
            .and_then(|i| i.real.as_ref())
            .map(|r| r.attribution.clone())
            .filter(|a| !a.is_empty());
        // Real weather's measured snow: the season's snow line (S8).
        let snow = self
            .info
            .as_ref()
            .and_then(|i| i.real.as_ref())
            .and_then(|r| r.snow())
            .map(|(alt, depth)| ocw_sky::season::SnowObservation {
                alt_m: f64::from(alt),
                depth_m: f64::from(depth),
            });
        Some(WeatherView {
            snow,
            wind_mps: state.wind_mps + (state.gust_mps - state.wind_mps).max(0.0) * gust,
            gust,
            summary: state.hud(),
            attribution,
            strikes: self.strikes.clone(),
            session_s,
            state,
            ground,
            rider_wind: None,
            physics: self.physics_on(),
        })
    }
}

/// The weather for the renderer (`RideView::weather`) at client time
/// `now_s`; `None` until the server's weather is known. With the wind
/// relative to the own rider (spec §14 Phase 9, S6: the HUD's arrow).
pub fn weather_view(client: &mut ClientCore, now_s: f64) -> Option<WeatherView> {
    let rider_wind = client.rider_wind(now_s);
    let mut v = client.weather_mut().view(now_s)?;
    v.rider_wind = rider_wind;
    Some(v)
}

/// The request a `weather …` command sends (`None`: nothing to ask the
/// server: showing, listing). Field changes apply to `base` – the target
/// of a running transition, else the weather now.
pub fn request_for(
    cmd: &ocw_weather::command::WeatherCommand,
    base: WeatherState,
) -> Option<ocw_protocol::WeatherChange> {
    use ocw_protocol::WeatherChange;
    use ocw_weather::command::WeatherCommand as W;
    Some(match cmd {
        W::Show | W::List | W::Day { .. } | W::Physics(None) => return None,
        W::Physics(Some(on)) => WeatherChange {
            physics: Some(*on),
            ..Default::default()
        },
        W::Real {
            choice,
            transition_s,
        } => WeatherChange {
            real: Some(choice.unwrap_or_default()),
            transition_s: *transition_s,
            ..Default::default()
        },
        W::Preset {
            name,
            state,
            transition_s,
        } => WeatherChange {
            target: Some(*state),
            transition_s: *transition_s,
            settle_ground: true,
            // A preset follows the place's climate; "rain temp=5" sets it.
            temperature: if ocw_weather::presets::preset(name)
                .is_some_and(|p| p.temperature_c != state.temperature_c)
            {
                ocw_weather::TemperatureRule::Set
            } else {
                ocw_weather::TemperatureRule::Climate
            },
            ..Default::default()
        },
        W::Set {
            fields,
            ground,
            transition_s,
        } => WeatherChange {
            target: (!fields.is_empty()).then(|| ocw_weather::command::apply(fields, base)),
            transition_s: *transition_s,
            ground: *ground,
            // `temp=` sets the temperature; other fields keep how it is
            // found (the place's climate, or a temperature set before).
            temperature: if fields
                .iter()
                .any(|f| matches!(f, ocw_weather::command::Field::Temp(_)))
            {
                ocw_weather::TemperatureRule::Set
            } else {
                ocw_weather::TemperatureRule::Keep
            },
            ..Default::default()
        },
        W::Simulate { seed } => WeatherChange {
            simulate: Some(seed.unwrap_or(0)),
            ..Default::default()
        },
        W::Random { seed, transition_s } => WeatherChange {
            target: Some(ocw_weather::machine::random(seed.unwrap_or(1)).1),
            transition_s: *transition_s,
            settle_ground: true,
            ..Default::default()
        },
        // The weather it is heading to, from now on fixed (at once here;
        // [`command_request`] lets a running transition finish).
        W::Fixed => WeatherChange {
            target: Some(base),
            temperature: ocw_weather::TemperatureRule::Keep,
            ..Default::default()
        },
        W::Strike {
            distance_m,
            bearing_deg,
        } => WeatherChange {
            strike: Some((*distance_m, bearing_deg.unwrap_or(25.0))),
            ..Default::default()
        },
    })
}

/// The request of a `weather …` command on this client at client time
/// `now_s` (`None`: nothing to send); field changes apply to
/// [`change_base`], `weather fixed` lets a running transition finish, a
/// random weather without a seed gets one from the time.
pub fn command_request(
    client: &mut ClientCore,
    cmd: &ocw_weather::command::WeatherCommand,
    now_s: f64,
) -> Option<ocw_protocol::WeatherChange> {
    use ocw_weather::command::WeatherCommand as W;
    let base = change_base(client, now_s);
    let left = client
        .weather()
        .info()
        .and_then(|i| i.target.map(|t| t.1))
        .unwrap_or(0.0);
    let cmd = match cmd {
        W::Random {
            seed: None,
            transition_s,
        } => W::Random {
            seed: Some(random_seed(now_s)),
            transition_s: *transition_s,
        },
        // Real weather without a source: the session's (else automatic).
        W::Real {
            choice: None,
            transition_s,
        } => W::Real {
            choice: client
                .weather()
                .info()
                .and_then(|i| i.real.as_ref())
                .map(|r| r.choice),
            transition_s: *transition_s,
        },
        c => c.clone(),
    };
    let mut change = request_for(&cmd, base)?;
    if cmd == W::Fixed {
        change.transition_s = left;
    }
    Some(change)
}

/// A seed from the client's clock (a random weather without a seed): the
/// same number of milliseconds, the same weather.
pub fn random_seed(now_s: f64) -> u64 {
    ((now_s * 1000.0) as u64 % 100_000).max(1)
}

/// Runs `weather ARGS` on this client (desktop and browser app): the text
/// to print, and the request to send (if any). The server decides; the
/// client checks the permission too, only for a quick message.
pub fn run(
    client: &mut ClientCore,
    args: &[&str],
    now_s: f64,
) -> Result<(String, Option<Vec<u8>>), String> {
    use ocw_weather::command::{self, WeatherCommand as W};
    let cmd = command::parse(args)?;
    match &cmd {
        W::List => return Ok((command::list(), None)),
        W::Show => return describe(client, now_s).map(|s| (s, None)),
        W::Physics(None) => return Ok((physics_line(client, now_s), None)),
        // The app runs the day's lines (the time machine, then real).
        W::Day { title, lines } => {
            return Err(format!(
                "weather day {title}: run {} (the app's console does it)",
                lines.join(" and ")
            ));
        }
        _ => {}
    }
    if client.weather().info().is_none() {
        return Err("no weather yet (the server sends it when you join)".into());
    }
    if !client.may_change_weather() {
        return Err(format!(
            "{} sets the weather of this ride",
            client.weather_control()
        ));
    }
    let Some(change) = command_request(client, &cmd, now_s) else {
        return Ok((String::new(), None));
    };
    // Say which weather a random seed gave (the server answers the rest).
    let said = match (&cmd, change.target) {
        (W::Random { seed, .. }, Some(t)) => {
            let seed = seed.unwrap_or_else(|| random_seed(now_s));
            format!(
                "random weather (seed {seed}): {}",
                ocw_weather::machine::random(seed).0
            ) + &if t.precipitating() {
                format!(", {}", t.hud())
            } else {
                String::new()
            }
        }
        _ => String::new(),
    };
    Ok((said, Some(ClientCore::weather_message(&change))))
}

/// `weather.list`: the presets with their descriptions, the custom fields
/// and the transitions (spec §14 Phase 9, S5).
pub fn list_long() -> String {
    use ocw_weather::machine::{Field, TRANSITIONS_S, transition_label};
    let mut s = String::from("Presets (weather PRESET [in T]):\n");
    s += &ocw_weather::command::list();
    s += "\nCustom fields (weather FIELD=VALUE... [in T]): ";
    s += &Field::ALL
        .iter()
        .map(|f| f.label().to_lowercase())
        .collect::<Vec<_>>()
        .join(", ");
    s += " (clouds type rain|drizzle|snow|sleet|hail precip=none fog wind gust dir temp)";
    s += "\nTransitions of the menu: ";
    s += &TRANSITIONS_S
        .iter()
        .map(|t| transition_label(*t))
        .collect::<Vec<_>>()
        .join(", ");
    s += "; random weather: weather random SEED; simulation: weather auto SEED";
    s
}

/// `weather.status`: everything about the session's weather – now and
/// where it is going, the mode and seed, visibility, lightning, the
/// ground, who sets it (and an event's lock).
pub fn status(client: &mut ClientCore, now_s: f64) -> Result<String, String> {
    use ocw_weather::machine::{distance_label, transition_label};
    let control = client.weather_control();
    let event = client.event_info().and_then(|e| e.weather.clone());
    let physics = physics_line(client, now_s);
    let wc = client.weather_mut();
    let Some((w, g)) = wc.now(now_s) else {
        return Err("no weather yet (the server sends it when you join)".into());
    };
    let info = wc.info().cloned();
    let mut lines = vec![format!("now: {}", w.summary())];
    if let Some((t, left)) = info.as_ref().and_then(|i| i.target) {
        lines.push(format!(
            "-> {} in {} ({})",
            t.condition().label(),
            transition_label(left.round()),
            t.summary()
        ));
    }
    let mode = info.as_ref().map_or(ocw_weather::Mode::Fixed, |i| i.mode);
    let real = info.as_ref().and_then(|i| i.real.clone());
    lines.push(
        match (mode, info.as_ref().map_or(0, |i| i.sim_seed), &real) {
            (_, _, Some(r)) => format!("mode: real ({}), {}", r.choice.name(), r.status.name()),
            (ocw_weather::Mode::Simulated, seed, None) => format!("mode: simulated (seed {seed})"),
            _ => "mode: fixed".into(),
        },
    );
    if let Some(r) = &real {
        lines.push(real_line(r));
    }
    lines.push(format!(
        "clouds {:.0} % {} (base {:.0} m), visibility {}, humidity {:.0} %, {:.0} hPa, lightning {:.1} / min",
        w.cloud_cover * 100.0,
        w.cloud_type.name(),
        w.cloud_base_m,
        distance_label(w.visibility_m()),
        w.humidity * 100.0,
        w.pressure_hpa,
        w.lightning_per_min
    ));
    lines.push(format!(
        "ground: road wet {:.0} %, puddles {:.0} %, snow cover {:.0} %",
        g.wetness() * 100.0,
        g.puddles() * 100.0,
        g.snow_cover() * 100.0
    ));
    lines.push(physics);
    lines.push(match event {
        Some(e) => format!("set by {control}: {e} for the event"),
        None => format!("set by {control}"),
    });
    Ok(lines.join("\n"))
}

/// The weather's physics in one line (spec §14 Phase 9, S6): on or off
/// and why, and what it does at the rider now.
pub fn physics_line(client: &ClientCore, now_s: f64) -> String {
    let Some(info) = client.weather().info() else {
        return "weather physics: no weather yet".into();
    };
    let rule = info.physics;
    let event = client
        .event_info()
        .is_some_and(|e| e.phase != ocw_sim::EventPhase::Finished);
    let mut s = format!(
        "weather physics {}{}",
        if rule.on { "on" } else { "off" },
        match (event, rule.on == rule.session) {
            (true, _) => " (the event's organizer decides)",
            (false, false) => " (changing)",
            _ => "",
        }
    );
    if let Some(w) = client.weather().physics_now(now_s) {
        let state = client.state();
        let here = ocw_sim::weather::at_rider(&w, client.track(), &state);
        s += &format!(
            "; at the rider: {}, air {:.3} kg/m³, road grip {:.0} %, rolling +{:.0} %",
            here.wind.label(),
            here.density,
            here.weather.grip * 100.0,
            (here.weather.rolling_factor - 1.0) * 100.0
        );
        // Wet leaves on the road (spec 4.6.2 Q6).
        let slick = client.leaf_slick(now_s);
        if slick > 0.0 {
            s += &format!(
                ", wet leaves {:.0} % (rolling +{:.0} % more)",
                slick * 100.0,
                ocw_sim::leaves::extra_rolling(slick) * 100.0
            );
        }
    }
    s
}

/// The base a field change applies to: a transition's target, else now.
pub fn change_base(client: &mut ClientCore, now_s: f64) -> WeatherState {
    let target = client.weather().info().and_then(|i| i.target.map(|t| t.0));
    target
        .or_else(|| client.weather_mut().now(now_s).map(|w| w.0))
        .unwrap_or_default()
}

/// `weather` without arguments: the weather now, the ground, the mode and
/// who sets it.
pub fn describe(client: &mut ClientCore, now_s: f64) -> Result<String, String> {
    let control = client.weather_control();
    let wc = client.weather_mut();
    let Some((w, g)) = wc.now(now_s) else {
        return Err("no weather yet (the server sends it when you join)".into());
    };
    let info = wc.info();
    let mode = info.map_or("fixed", |i| {
        if i.real.is_some() {
            "real"
        } else {
            i.mode.name()
        }
    });
    let transition = info
        .and_then(|i| i.target)
        .map(|(t, left)| format!(" -> {} in {left:.0} s", t.condition().label()))
        .unwrap_or_default();
    let real = info
        .and_then(|i| i.real.as_ref())
        .map(|r| format!("\n{}", real_line(r)))
        .unwrap_or_default();
    Ok(format!(
        "{}{transition} ({mode}); road wet {:.0} %, puddles {:.0} %, snow cover {:.0} %; set by {control}{real}",
        w.summary(),
        g.wetness() * 100.0,
        g.puddles() * 100.0,
        g.snow_cover() * 100.0,
    ))
}

/// Real weather in one line (spec §14 Phase 9, S7): "real weather:
/// MeteoSwiss, MET Norway (Vaduz (VAD), 14 Nov 11:40 UTC) - Weather: …,
/// CC BY 4.0 - note".
pub fn real_line(r: &ocw_weather::real::feed::RealInfo) -> String {
    let mut s = format!("real weather: {}", r.source_label());
    let mut about = Vec::new();
    if let Some(st) = &r.station {
        about.push(st.clone());
    }
    if r.data_ms != 0 {
        about.push(ocw_weather::real::time::utc_label(r.data_ms));
    }
    if r.historic {
        about.push("history (ERA5)".into());
    }
    if !about.is_empty() {
        s += &format!(" ({})", about.join(", "));
    }
    if !r.attribution.is_empty() {
        s += &format!(" - {}", r.attribution);
    }
    if let Some(n) = &r.note {
        s += &format!(" - {n}");
    }
    s
}

/// A strike in client time (tests).
pub fn strike_view(strike: Strike, flash_at_s: f64) -> StrikeView {
    StrikeView { strike, flash_at_s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_core::RiderProfile;
    use ocw_server::local::SteppedServer;
    use ocw_weather::presets::preset;
    use ocw_world::Route;

    /// The report of 2026-12-21 at the layer the rider saw it: a free ride
    /// on the Port d'Envalira (42.5424 N, 1.7301 E, 2 168 m) on 21 December
    /// at 08:35 local time (07:35 UTC) showed "clear 18 °C" in the HUD over
    /// the season's snow. Through the in-memory server and the client's
    /// view the HUD's weather line now shows the place's frost; the same
    /// morning in Andorra's valley (1 250 m) is warmer, by the lapse rate.
    #[test]
    fn the_hud_shows_the_places_temperature_at_the_envalira_in_december() {
        fn hud_at(alt_m: f64) -> (String, f32) {
            let points: Vec<[f64; 3]> = (0..30)
                .map(|i| [f64::from(i) * 40.0, alt_m + f64::from(i) * 0.5, 0.0])
                .collect();
            let route = Route::from_points("envalira", "Port d'Envalira", points, false, 7.0)
                .unwrap()
                .with_geo_origin((42.5424, 1.7301));
            let mut config = ocw_server::local::local_config(0, 0.0);
            config.real_epoch_ms = Some(
                ocw_sky::time::days_from_civil(2026, 12, 21) * ocw_sky::time::MS_PER_DAY
                    + (7 * 60 + 35) * ocw_sky::time::MS_PER_MINUTE,
            );
            config.weather_seed = Some(3);
            let mut client = ClientCore::new(route.clone(), "Bea Climber", RiderProfile::default());
            let mut server = SteppedServer::with_config(route, config);
            server.send(&client.hello());
            let mut t = 0.0;
            pump(&mut client, &mut server, 3.0, &mut t);
            let v = weather_view(&mut client, t).expect("the server's weather");
            (ocw_render::hud::weather_hud("", &v), v.state.temperature_c)
        }
        let (line, pass) = hud_at(2168.0);
        assert!(pass < 0.0, "{line}");
        assert!(line.contains("clear -"), "{line}");
        assert!(!line.contains("18 °C"), "{line}");
        let (valley, low) = hud_at(1250.0);
        let k_per_km = (low - pass) / 0.918;
        assert!(
            (4.5..7.0).contains(&k_per_km),
            "{valley} / {line}: {k_per_km} K/km"
        );
    }

    /// Weather physics end to end (spec §14 Phase 9, S6): the server's
    /// rule reaches the client, whose prediction rides the same wind (the
    /// error stays small in a storm), the HUD gets the wind at the rider,
    /// the trainer the headwind; switched off, the trainer's wind goes.
    #[test]
    fn the_prediction_rides_the_servers_weather() {
        fn ride(
            client: &mut ClientCore,
            server: &mut SteppedServer,
            secs: f64,
            t: &mut f64,
            worst: &mut f64,
        ) {
            for _ in 0..(secs * 50.0) as usize {
                server.tick();
                *t += 0.02;
                for bytes in server.drain() {
                    client.on_server_message(&bytes, *t);
                }
                if let Some(bytes) = client.on_device_event(ocw_devices::DeviceEvent::Power {
                    watts: 260.0,
                    cadence_rpm: Some(90.0),
                    timestamp: std::time::Duration::from_secs_f64(*t),
                }) {
                    server.send(&bytes);
                }
                client.predict_step();
                if *t > 5.0 {
                    *worst = worst.max(client.prediction_error().abs());
                }
            }
        }
        let mut client = ClientCore::new(Route::test_loop(), "Wind", RiderProfile::default());
        let mut server = SteppedServer::new(Route::test_loop(), 0, 0.0);
        server.send(&client.hello());
        let (mut t, mut worst) = (0.0, 0.0f64);
        ride(&mut client, &mut server, 0.2, &mut t, &mut worst);
        assert!(client.weather().physics_on(), "solo: on (Q4)");
        server.send(&ClientCore::weather_message(&ocw_protocol::WeatherChange {
            target: Some(preset("storm").unwrap()),
            settle_ground: true,
            ..Default::default()
        }));
        ride(&mut client, &mut server, 40.0, &mut t, &mut worst);
        assert!(worst < 0.5, "prediction error {worst} m in the storm");
        let wind = client.rider_wind(t).expect("the wind at the rider");
        assert!(wind.speed() > 5.0, "{wind:?}");
        let v = weather_view(&mut client, t).unwrap();
        assert!(v.physics && v.wind_hud().is_some());
        let tw = client.trainer_wind(t).expect("the trainer's wind");
        assert!((tw.head_mps - wind.head_mps).abs() < 1e-9);
        assert!(tw.air_density > 1.0 && tw.air_density < 1.3);
        // Off: no wind for the trainer, the HUD still shows it.
        server.send(&ClientCore::weather_message(&ocw_protocol::WeatherChange {
            physics: Some(false),
            ..Default::default()
        }));
        ride(&mut client, &mut server, 0.5, &mut t, &mut worst);
        assert!(!client.weather().physics_on());
        assert!(client.trainer_wind(t).is_none());
        assert!(client.rider_wind(t).is_some());
        assert!(!weather_view(&mut client, t).unwrap().physics);
    }

    /// The weather end to end (spec §14 Phase 9, S4): the server's
    /// weather reaches the client; the client's `weather` request changes
    /// it for everyone; a strike arrives once, in client time.
    #[test]
    fn the_servers_weather_reaches_the_client_and_requests_change_it() {
        let mut client = ClientCore::new(Route::test_loop(), "Rain", RiderProfile::default());
        assert!(weather_view(&mut client, 0.0).is_none());
        let mut server = SteppedServer::new(Route::test_loop(), 0, 0.0);
        server.send(&client.hello());
        let mut t = 0.0;
        let pump = |client: &mut ClientCore, server: &mut SteppedServer, secs: f64, t: &mut f64| {
            let steps = (secs * 50.0) as usize;
            for _ in 0..steps.max(1) {
                server.tick();
                *t += 0.02;
                for bytes in server.drain() {
                    client.on_server_message(&bytes, *t);
                }
            }
        };
        pump(&mut client, &mut server, 0.2, &mut t);
        let v = weather_view(&mut client, t).expect("known after the welcome");
        assert_eq!(
            v.state,
            preset("clear")
                .unwrap()
                .with_temperature(v.state.temperature_c)
        );
        assert!(client.may_change_weather(), "solo: the rider is the host");
        let change = ocw_protocol::WeatherChange {
            target: Some(preset("heavy-rain").unwrap()),
            settle_ground: true,
            ..Default::default()
        };
        server.send(&ClientCore::weather_message(&change));
        pump(&mut client, &mut server, 0.3, &mut t);
        let v = weather_view(&mut client, t).unwrap();
        assert_eq!(
            v.state,
            preset("heavy-rain")
                .unwrap()
                .with_temperature(v.state.temperature_c),
            "set at once: no easing"
        );
        assert!(v.ground.puddles() > 0.9);
        assert!(v.wind_mps >= v.state.wind_mps && v.wind_mps <= v.state.gust_mps);
        // A strike: once, in client time, about now.
        let strike = ocw_protocol::WeatherChange {
            strike: Some((686.0, 0.0)),
            ..Default::default()
        };
        server.send(&ClientCore::weather_message(&strike));
        pump(&mut client, &mut server, 1.0, &mut t);
        let mine: Vec<&StrikeView> = client
            .weather_mut()
            .strikes()
            .iter()
            .filter(|s| s.strike.distance_m == 686.0)
            .collect();
        assert_eq!(mine.len(), 1, "once, though in many snapshots");
        let s = mine[0];
        assert!(
            (s.flash_at_s - (t - 1.0)).abs() < 0.15,
            "{} vs {t}",
            s.flash_at_s
        );
        assert!((s.strike.thunder_delay_s() - 2.0).abs() < 1e-3);
    }

    /// Spec 4.7.4 Q13 (b) at the layer the rider sees it: World → Weather →
    /// *Very clear* in the menu is a `weather` line; the line goes to the
    /// server, the server's weather comes back into the frame's view, and
    /// with a 250 km render distance the fog then ends at the render
    /// distance (300 km clear air) – on joining (the default, 150 km) and
    /// after *Cloudy* (50 km) the weather's clear air ends it.
    #[test]
    fn a_weather_from_the_menu_sets_how_far_the_fog_lets_one_see() {
        use crate::menu::pages::{Activate, Page};
        use ocw_render::far_terrain::{fog_reach, package_fog_to, weather_falloff};
        let mut client = ClientCore::new(Route::test_loop(), "Ada Rider", RiderProfile::default());
        let mut server = SteppedServer::new(Route::test_loop(), 0, 0.0);
        server.send(&client.hello());
        let mut t = 0.0;
        pump(&mut client, &mut server, 0.2, &mut t);
        let reach_km = |client: &mut ClientCore, t: f64| {
            let mut view = ocw_render::RideView::new(Route::test_loop());
            view.weather = weather_view(client, t);
            let vis = ocw_render::weather::fog_visibility(&view, None);
            fog_reach(&weather_falloff(
                package_fog_to(None, 250_000.0),
                vis,
                false,
            )) / 1000.0
        };
        let joined = reach_km(&mut client, t);
        assert!((140.0..160.0).contains(&joined), "{joined}");
        for (label, lo, hi) in [("Very clear", 249.0, 251.0), ("Cloudy", 45.0, 55.0)] {
            let menu = crate::menu::weather::WeatherState {
                now: weather_view(&mut client, t).map(|w| w.state),
                may_change: client.may_change_weather(),
                control: "you".into(),
                ..Default::default()
            };
            let rows = crate::menu::weather::rows(Page::WeatherPresets, &menu);
            let row = rows.iter().find(|r| r.label == label).expect(label);
            let Some(Activate::Command(line)) = &row.confirm else {
                panic!("{label}: {:?}", row.confirm)
            };
            let args: Vec<&str> = line.split_whitespace().skip(1).collect();
            let (_, bytes) = run(&mut client, &args, t).unwrap();
            server.send(&bytes.expect("a request"));
            // The menu's transition (1 min) and a little more.
            pump(&mut client, &mut server, 70.0, &mut t);
            let km = reach_km(&mut client, t);
            assert!((lo..=hi).contains(&km), "{label}: {km} km");
        }
    }

    fn pump(client: &mut ClientCore, server: &mut SteppedServer, secs: f64, t: &mut f64) {
        let steps = (secs * 50.0) as usize;
        for _ in 0..steps.max(1) {
            server.tick();
            *t += 0.02;
            for bytes in server.drain() {
                client.on_server_message(&bytes, *t);
            }
        }
    }

    /// The weather machine's console lines end to end (spec §14 Phase 9,
    /// S5): a random weather from a seed over a transition, `weather
    /// fixed` after the simulation, `weather.status`, and an event's
    /// weather that nobody can change while it runs.
    #[test]
    fn the_weather_machine_from_the_console_end_to_end() {
        let mut client = ClientCore::new(Route::test_loop(), "Rain", RiderProfile::default());
        let mut server = SteppedServer::new(Route::test_loop(), 0, 0.0);
        server.send(&client.hello());
        let mut t = 0.0;
        assert!(run(&mut client, &["fog"], t).is_err(), "no weather yet");
        pump(&mut client, &mut server, 0.2, &mut t);
        // A random weather: the seed's, over a minute.
        let (said, bytes) = run(&mut client, &["random", "42", "in", "1m"], t).unwrap();
        let (name, w) = ocw_weather::machine::random(42);
        assert!(said.contains("seed 42") && said.contains(name), "{said}");
        server.send(&bytes.unwrap());
        pump(&mut client, &mut server, 0.5, &mut t);
        let info = client.weather().info().unwrap().clone();
        let (target, left) = info.target.expect("a transition");
        // At the place's temperature (9K).
        assert_eq!(target, w.with_temperature(target.temperature_c));
        assert!(left > 55.0 && left < 60.0, "{left}");
        // The status names it all.
        let s = status(&mut client, t).unwrap();
        assert!(s.contains("mode: fixed") && s.contains("set by you"), "{s}");
        assert!(s.contains(&format!("-> {}", w.condition().label())), "{s}");
        // The simulation, then fixed: the weather it heads to stays.
        let (_, b) = run(&mut client, &["auto", "9"], t).unwrap();
        server.send(&b.unwrap());
        pump(&mut client, &mut server, 0.5, &mut t);
        let s = status(&mut client, t).unwrap();
        assert!(s.contains("simulated (seed 9)"), "{s}");
        let (_, b) = run(&mut client, &["fixed"], t).unwrap();
        server.send(&b.unwrap());
        pump(&mut client, &mut server, 0.5, &mut t);
        assert_eq!(
            client.weather().info().unwrap().mode,
            ocw_weather::Mode::Fixed
        );
        // Listing and showing need no server.
        assert!(run(&mut client, &["list"], t).unwrap().1.is_none());
        assert!(list_long().contains("Heavy") || list_long().contains("heavy-rain"));
        assert!(list_long().contains("15 min"));
        // An event with the organiser's weather: locked until it is over.
        let ts = ocw_weather::machine::parse_event_weather(&["thunderstorm"]).unwrap();
        server.send(&ClientCore::event_start_message_weather(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(1000.0),
            },
            Some(0),
            None,
            Some(&ts),
        ));
        pump(&mut client, &mut server, 0.5, &mut t);
        assert!(!client.may_change_weather());
        assert_eq!(client.weather_control(), "the event's organizer");
        let err = run(&mut client, &["clear"], t).unwrap_err();
        assert!(err.contains("the event's organizer"), "{err}");
        let s = status(&mut client, t).unwrap();
        assert!(s.contains("thunderstorm for the event"), "{s}");
        let now = client.weather().info().unwrap().now;
        assert_eq!(
            now,
            preset("thunderstorm")
                .unwrap()
                .with_temperature(now.temperature_c)
        );
        // Cancelled: the rider's again.
        server.send(&ClientCore::event_cancel_message());
        pump(&mut client, &mut server, 0.5, &mut t);
        assert!(client.may_change_weather());
        assert!(run(&mut client, &["clear"], t).unwrap().1.is_some());
    }

    /// Two clients on one in-memory server with real weather from the
    /// recorded answers (dry around Baden-Baden, rain 20 km east and
    /// beyond), driven tick by tick (spec 4.7.5 W6 (b)).
    struct Two {
        server: ocw_server::GameServer,
        conns: [ocw_server::ConnectionId; 2],
        clients: [ClientCore; 2],
        t: f64,
    }

    impl Two {
        fn new() -> Self {
            Self::with(Box::new(ocw_server::regional_weather_fixtures::fetcher()))
        }

        fn with(fetcher: Box<dyn ocw_server::realweather::WeatherFetcher>) -> Self {
            use ocw_server::regional_weather_fixtures as fx;
            let route = fx::east_route();
            let mut server = ocw_server::GameServer::new(
                route.clone(),
                ocw_server::ServerConfig {
                    real_epoch_ms: Some(fx::RECORDED_MS),
                    weather_seed: Some(5),
                    weather_physics: true,
                    weather_access: ocw_server::ClockAccess::Host,
                    ..Default::default()
                },
            )
            .with_weather_fetcher(fetcher);
            let clients = [
                ClientCore::new(route.clone(), "Ada Rider", RiderProfile::default()),
                ClientCore::new(route, "Bea Climber", RiderProfile::default()),
            ];
            let conns = [server.connect(), server.connect()];
            let mut s = Self {
                server,
                conns,
                clients,
                t: 0.0,
            };
            for i in 0..2 {
                let hello = s.clients[i].hello();
                s.send(i, &hello);
            }
            s
        }

        fn send(&mut self, i: usize, bytes: &[u8]) {
            for reply in self.server.handle(self.conns[i], bytes) {
                self.clients[i].on_server_message(&reply, self.t);
            }
        }

        fn run(&mut self, seconds: f64) {
            for _ in 0..(seconds * 50.0) as usize {
                for msg in self.server.tick() {
                    for c in &mut self.clients {
                        c.on_server_message(&msg, self.t);
                    }
                }
                for (conn, msg) in self.server.take_directed() {
                    if let Some(i) = self.conns.iter().position(|c| *c == conn) {
                        self.clients[i].on_server_message(&msg, self.t);
                    }
                }
                for c in &mut self.clients {
                    c.predict_step();
                }
                self.t += ocw_core::SIM_DT;
            }
        }

        /// Ada at 1 km, Bea 40 km further east; the host turns real
        /// weather on.
        fn apart() -> Self {
            let mut s = Self::new();
            s.run(0.2);
            for (i, d) in [(0, 1_000.0), (1, 41_000.0)] {
                let id = s.clients[i].rider_id().unwrap();
                s.server.session_mut_for_tests().teleport(id, d);
            }
            let on = ClientCore::weather_message(&ocw_protocol::WeatherChange {
                real: Some(ocw_weather::real::Choice::Only(
                    ocw_weather::real::Provider::OpenMeteo,
                )),
                ..Default::default()
            });
            s.send(0, &on);
            s.run(6.0);
            s
        }
    }

    /// Through the app glue (spec 4.7.5 W6 (b), the decision of
    /// 2026-12-21: "every rider should get the weather from its
    /// location"): two riders 40 km apart on one in-memory server see
    /// different weather in their HUDs – dry at Ada's place, rain at
    /// Bea's – with wet roads only where it rains, and the menu says real
    /// weather is at each rider's place.
    #[test]
    fn two_riders_in_different_cells_see_their_own_weather_in_the_hud() {
        let mut s = Two::apart();
        let t = s.t;
        let ada = weather_view(&mut s.clients[0], t).expect("Ada's weather");
        let bea = weather_view(&mut s.clients[1], t).expect("Bea's weather");
        let (la, lb) = (
            ocw_render::hud::weather_hud("", &ada),
            ocw_render::hud::weather_hud("", &bea),
        );
        assert_ne!(la, lb);
        assert!(!la.contains("rain"), "{la}");
        assert!(lb.contains("rain"), "{lb}");
        assert_eq!(ada.state.precip_mm_h, 0.0);
        assert!(bea.state.precip_mm_h > 2.0, "{:?}", bea.state);
        assert!(bea.ground.wetness() > 0.5 && ada.ground.wetness() < 0.1);
        // Both apps blend the cells themselves (Hello.weather_cells).
        assert!(s.clients[1].weather().regional());
    }

    /// The client's prediction rides each rider's own cell as the server
    /// does: wind, wet road, temperature and air of the prediction agree
    /// with the server's for both riders, 40 km apart.
    #[test]
    fn the_prediction_matches_the_server_in_each_cell() {
        let mut s = Two::apart();
        for i in 0..2 {
            let id = s.clients[i].rider_id().unwrap();
            let server = *s
                .server
                .session()
                .rider_active_weather(id)
                .expect("the server's");
            let mine = s.clients[i]
                .weather_mut()
                .physics_tick()
                .expect("the prediction's");
            assert!(
                (mine.wetness - server.wetness).abs() < 0.05,
                "{i}: {mine:?} / {server:?}"
            );
            assert!((mine.grip - server.grip).abs() < 0.02, "{i}");
            assert!(
                (mine.rolling_factor - server.rolling_factor).abs() < 0.02,
                "{i}"
            );
            assert!(
                (mine.temperature_c - server.temperature_c).abs() < 0.5,
                "{i}"
            );
            assert!((mine.pressure_hpa - server.pressure_hpa).abs() < 1.0, "{i}");
            let dw = (mine.wind[0] - server.wind[0]).hypot(mine.wind[1] - server.wind[1]);
            assert!(dw < 1.0, "{i}: wind {:?} / {:?}", mine.wind, server.wind);
        }
        let ids: Vec<_> = s.clients.iter().map(|c| c.rider_id().unwrap()).collect();
        let a = s.server.session().rider_active_weather(ids[0]).unwrap();
        let b = s.server.session().rider_active_weather(ids[1]).unwrap();
        assert!(b.wetness > a.wetness + 0.5, "{a:?} / {b:?}");
    }

    /// Through the app glue (follow-up to spec 4.7.5 W6 (b)): thunderstorms
    /// of different strength in two cells, the rider changing cells every
    /// few seconds. Every strike of the cell the rider is in is seen
    /// exactly once – none missed because the other cell had used its id,
    /// none repeated under another –, also a test strike.
    #[test]
    fn no_strike_is_missed_or_repeated_across_cells() {
        use ocw_server::regional_weather_fixtures as fx;
        use std::collections::BTreeMap;
        let mut s = Two::with(Box::new(fx::storm_fetcher()));
        s.run(0.2);
        s.send(
            0,
            &ClientCore::weather_message(&ocw_protocol::WeatherChange {
                real: Some(ocw_weather::real::Choice::Only(
                    ocw_weather::real::Provider::OpenMeteo,
                )),
                ..Default::default()
            }),
        );
        let id = s.clients[1].rider_id().unwrap();
        let border = fx::border_m();
        s.server
            .session_mut_for_tests()
            .teleport(id, border - 300.0);
        s.run(5.0);
        let main = |s: &Two| s.server.regional_weather().main_cell(id);
        let mut fell: BTreeMap<u64, u32> = BTreeMap::new();
        let mut seen: BTreeMap<u64, u32> = BTreeMap::new();
        let mut known: BTreeMap<u32, u64> = BTreeMap::new();
        let mut cells = std::collections::BTreeSet::new();
        for leg in 0..160 {
            let side = if leg % 2 == 0 { 300.0 } else { -300.0 };
            s.server.session_mut_for_tests().teleport(id, border + side);
            // The server's own view of the rider follows within a second.
            s.run(1.0);
            let cell = main(&s).expect("a cell");
            cells.insert(cell);
            for _ in 0..130 {
                let t0 = s.server.session_time_s();
                s.run(0.02);
                let t = s.server.session_time_s();
                for x in s.server.regional_weather().cells[&cell].weather.strikes() {
                    if x.at_s > t0 && x.at_s <= t {
                        fell.insert(x.at_s.to_bits(), x.id);
                    }
                }
                for v in s.clients[1].weather().strikes() {
                    let at = v.strike.at_s.to_bits();
                    // One id, one strike.
                    assert_eq!(*known.entry(v.strike.id).or_insert(at), at);
                }
            }
            let mut now: BTreeMap<u64, u32> = BTreeMap::new();
            for v in s.clients[1].weather().strikes() {
                *now.entry(v.strike.at_s.to_bits()).or_default() += 1;
            }
            seen.extend(now);
        }
        assert_eq!(cells.len(), 2, "both cells");
        s.run(1.5);
        for v in s.clients[1].weather().strikes() {
            seen.entry(v.strike.at_s.to_bits()).or_insert(1);
        }
        assert!(fell.len() > 10, "{} strikes", fell.len());
        for at in fell.keys() {
            assert!(seen.contains_key(at), "missed: {}", f64::from_bits(*at));
        }
        assert!(seen.values().all(|n| *n == 1), "repeated: {seen:?}");
        // The host's test strike falls near both riders, once each.
        s.send(
            0,
            &ClientCore::weather_message(&ocw_protocol::WeatherChange {
                strike: Some((777.0, 90.0)),
                ..Default::default()
            }),
        );
        s.run(2.0);
        for c in &s.clients {
            let n = c
                .weather()
                .strikes()
                .iter()
                .filter(|v| v.strike.distance_m == 777.0)
                .count();
            assert_eq!(n, 1);
        }
    }
}
