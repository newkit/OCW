//! Rooms (spec 6.2 *Rooms*): one server process runs its default room
//! `main` – the session of its options – and may run more, each a
//! [`GameServer`](crate::GameServer) of its own with its own world, route,
//! riders, bots, clock, weather and voice room. A client names the room in
//! its Hello (`Hello.room`, none: `main`); the join info lists the rooms
//! (`rooms[]`) and answers for one with `/join.json?room=ID`.
//!
//! Rooms besides `main` come from the server's options (`--room`) or from
//! a hosted server's [`RoomControl`] (its scheduled rides), at most
//! `--max-rooms` at once. A hosting service describes them as JSON
//! ([`RoomsDocument`]: `{"rooms": [RoomSpec, …]}`, every key but `id` and
//! `world` optional; `rooms.example.toml` shows them all): a route of the
//! package or an `ocw-graph-route 1` text, an organiser's scheduled event
//! ([`RoomEvent`]) with the organiser's account, the time of day. Its
//! [`RoomStatus`] says where the event is and, once it finished, the
//! results.

use std::time::Duration;

use serde::{Deserialize, Serialize};

pub use crate::MAIN_ROOM;
pub use crate::scheduled::{RoomEventState, RoomEventStatus, RoomResult, ScheduledEvent};

/// The longest room id.
pub const MAX_ID_LEN: usize = ocw_protocol::join::MAX_ROOM_ID_LEN;

/// How many rooms besides `main` a server runs at most, by default.
pub const DEFAULT_MAX_ROOMS: usize = 4;

/// What a room is to ride (a room besides `main`). As JSON (or TOML) every
/// key but `id` and `world` may be left out; keys this version does not
/// know are ignored.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoomSpec {
    /// What clients name: `[a-z0-9-]`, 1 – 40 characters, not `main`.
    pub id: String,
    /// What riders see (the id when none was given).
    #[serde(default)]
    pub title: String,
    /// The world as `--world` takes it (a package path or a cached id);
    /// empty with a `start`: the server's own world (spec 4.7.5 E6).
    #[serde(default)]
    pub world: String,
    /// A route of the package (none: a free ride).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    /// When its ride starts (Unix s), shown in the join info (none: its
    /// event's start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starts_at_unix_s: Option<i64>,
    /// Server-side test riders (none: as `main`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bots: Option<u32>,
    /// A route as `ocw-graph-route 1` text (`GraphRoute::to_text` with
    /// the package line), ridden instead of `route`: the room does not open
    /// unless its package name and graph fingerprint are the world's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route_text: Option<String>,
    /// The organiser's scheduled event (needs a route).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event: Option<RoomEvent>,
    /// The organiser's account (the access token's `sub`): its rider is
    /// the room's host and may cancel or start events.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub organiser: Option<String>,
    /// The room's local time of day at its opening (hours, 0 – 24; none:
    /// the real time); the clock runs on from there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_of_day: Option<f32>,
    /// Where its riders start (spec 4.7.5 W4, W5, E2 part 2, E6): a place,
    /// not a world's id – a free ride starts on the road nearest it, and a
    /// grid world reads only the graph blocks around it at the start
    /// (none: the seeded start on the whole zone). With a start, `world`
    /// may be left empty: the server rides its own world (`--world`) there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<RoomStart>,
}

/// A room's start place (spec 4.7.5 W4, E6: `start {lat, lon, name}`).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoomStart {
    /// Degrees north (−90 – 90) and east (−180 – 180).
    pub lat: f64,
    pub lon: f64,
    /// Its name for people ("Vaduz"); the room's title comes from it when
    /// it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl RoomStart {
    /// The start place to load the room's world from (spec 4.7.5 E2
    /// part 2).
    pub fn place(&self) -> crate::worlds::StartPlace {
        crate::worlds::StartPlace::LatLon(self.lat, self.lon)
    }

    /// Checked: a finite point on the globe, the name trimmed (at most 80
    /// characters, none when empty).
    pub fn checked(mut self) -> Result<Self, String> {
        if !(self.lat.is_finite()
            && self.lon.is_finite()
            && (-90.0..=90.0).contains(&self.lat)
            && (-180.0..=180.0).contains(&self.lon))
        {
            return Err(format!(
                "start {}, {}: not a place on the globe",
                self.lat, self.lon
            ));
        }
        self.name = self
            .name
            .take()
            .map(|n| n.trim().chars().take(80).collect::<String>())
            .filter(|n| !n.is_empty());
        Ok(self)
    }
}

/// The kind of a room's event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RoomEventKind {
    /// The bots hold `target_w`; no ranking, no finish.
    GroupRide,
    /// From the start formation to the finish (`laps` or `length_m`).
    Race,
    /// Alone against the clock (`laps` or `length_m`; no bots).
    TimeTrial,
}

/// An organiser's scheduled event in a room (spec 6.2 *Rooms*): the server
/// starts it at `start_unix_s` with these rules, the same as an event
/// start (`EventStart`) takes them; riders cannot start or change it.
/// Every key but `kind` and `start_unix_s` may be left out (absent: the
/// event start's default).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoomEvent {
    pub kind: RoomEventKind,
    /// GO (Unix s); the start pen opens `pen_s` before it.
    pub start_unix_s: i64,
    /// The start pen (s, 0 – 900; default 120; spec 6.2 *Start pen*): from
    /// then the riders there stand in the start formation in the order
    /// they came, held until GO, with the countdown and the start's
    /// announcements; 0: only the 5 s countdown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pen_s: Option<u32>,
    /// A group ride's length (s, 600 – 36000, i.e. 10 – 600 minutes;
    /// spec 6.2 Q2): then it is finished and the results list each
    /// rider's distance. Default: it runs until the room closes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<u32>,
    /// Group ride: the pace (W, 50 – 600; default 150).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_w: Option<u32>,
    /// Race / time trial: laps of a loop (1 – 100) …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub laps: Option<u32>,
    /// … or the distance to the finish (m, at least 100; default: one lap
    /// of a loop, 5 km of a route that ends).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_m: Option<u32>,
    /// Bots in a race or group ride (0 – 50; default: the room's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bots: Option<u32>,
    /// `off`, `soft` (bumps only) or `full` (default: group rides soft,
    /// races full).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collisions: Option<String>,
    /// Race mode: `open`, `profile` or `equal` (default: profile; time
    /// trials open).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physics: Option<String>,
    /// `real` (the place's real weather, from the room's opening), or the
    /// event weather of `event … --weather`: `PRESET [FIELD=VALUE…]`,
    /// `custom FIELD=VALUE…`, `random SEED`, `auto SEED` (default: the
    /// room's weather).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather: Option<String>,
    /// Damage on or off (default: the server's `--damage`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damage: Option<bool>,
    /// A badly injured rider is DNF (default no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dnf_injured: Option<bool>,
    /// Neutral service: a spare bike for a broken one (default no) …
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neutral_service: Option<bool>,
    /// … and its wait (s, 0 – 600).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub service_s: Option<u32>,
    /// The weather affects the physics (default no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weather_physics: Option<bool>,
    /// The riding aids allowed (default yes).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aids: Option<bool>,
    /// Permit wild mode throughout this event, including its pen (default no).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_wild: Option<bool>,
    /// Chaotic bots (default: the server's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chaotic_bots: Option<bool>,
    /// The time limit after the winner (s, 30 – 7200; default 120 s or a
    /// quarter of the winner's time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit_s: Option<u32>,
    /// Road traffic: `off`, `light`, `normal`, `busy`, `lunatic` (default:
    /// none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub road_traffic: Option<String>,
    /// With road traffic: `polite`, `mostly_polite`, `some_realism`
    /// (default polite).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub driver_manners: Option<String>,
}

impl RoomEvent {
    /// The event start the server sends itself at the time, and whether
    /// the room rides the real weather; `Err` names what is wrong.
    pub fn to_start(&self) -> Result<(ocw_protocol::v1::EventStart, bool), String> {
        use ocw_sim::EventSpec;
        let spec = match self.kind {
            RoomEventKind::GroupRide => {
                if self.laps.is_some() || self.length_m.is_some() {
                    return Err("a group ride has no laps or length_m".into());
                }
                if let Some(w) = self.target_w
                    && !(50..=600).contains(&w)
                {
                    return Err(format!("target_w {w}: 50 to 600 W"));
                }
                if let Some(d) = self.duration_s
                    && !(ocw_sim::event::MIN_GROUP_DURATION_S
                        ..=ocw_sim::event::MAX_GROUP_DURATION_S)
                        .contains(&d)
                {
                    return Err(format!("duration_s {d}: 600 to 36000 (10 to 600 minutes)"));
                }
                EventSpec::GroupRide {
                    target_w: self.target_w.map(f64::from),
                }
            }
            RoomEventKind::Race | RoomEventKind::TimeTrial => {
                if self.target_w.is_some() {
                    return Err("target_w is for group rides".into());
                }
                if self.duration_s.is_some() {
                    return Err("duration_s is for group rides".into());
                }
                match (self.laps, self.length_m) {
                    (Some(_), Some(_)) => return Err("give laps or length_m, not both".into()),
                    (Some(l), _) if !(1..=100).contains(&l) => {
                        return Err(format!("laps {l}: 1 to 100"));
                    }
                    (_, Some(m)) if m < 100 => {
                        return Err(format!("length_m {m}: at least 100 m"));
                    }
                    _ => {}
                }
                let (laps, length_m) = (self.laps, self.length_m.map(f64::from));
                if self.kind == RoomEventKind::Race {
                    EventSpec::Race { laps, length_m }
                } else {
                    if self.bots.is_some_and(|b| b > 0) {
                        return Err("a time trial is ridden without bots".into());
                    }
                    EventSpec::TimeTrial { laps, length_m }
                }
            }
        };
        if let Some(p) = self.pen_s
            && p > ocw_sim::event::MAX_PEN_S
        {
            return Err(format!("pen_s {p}: 0 to {}", ocw_sim::event::MAX_PEN_S));
        }
        if let Some(b) = self.bots
            && b > crate::MAX_EVENT_BOTS
        {
            return Err(format!("bots {b}: at most {}", crate::MAX_EVENT_BOTS));
        }
        fn word(v: &Option<String>) -> Option<&str> {
            v.as_deref().map(str::trim)
        }
        let collisions = match word(&self.collisions) {
            None => None,
            Some("off") => Some(ocw_sim::collide::Mode::Off),
            Some("soft") => Some(ocw_sim::collide::Mode::Soft),
            Some("full") => Some(ocw_sim::collide::Mode::Full),
            Some(w) => return Err(format!("collisions {w:?}: off, soft or full")),
        };
        let physics = match word(&self.physics) {
            None => None,
            Some(w) => Some(
                ocw_sim::PhysicsMode::parse(w)
                    .ok_or_else(|| format!("physics {w:?}: open, profile or equal"))?,
            ),
        };
        let (weather, real) = match word(&self.weather) {
            None => (None, false),
            Some("real") => (None, true),
            Some(w) => {
                let words: Vec<&str> = w.split_whitespace().collect();
                let ew = ocw_weather::machine::parse_event_weather(&words)
                    .map_err(|e| format!("weather {w:?}: {e}"))?;
                (Some(ew), false)
            }
        };
        if self.service_s.is_some() && self.neutral_service != Some(true) {
            return Err("service_s needs neutral_service".into());
        }
        if let Some(s) = self.service_s
            && s > 600
        {
            return Err(format!("service_s {s}: 0 to 600"));
        }
        if let Some(t) = self.time_limit_s
            && !(30..=7200).contains(&t)
        {
            return Err(format!("time_limit_s {t}: 30 to 7200"));
        }
        let dnf = self.dnf_injured.unwrap_or(false);
        let service = self.neutral_service.unwrap_or(false);
        let rules = ocw_sim::event::Rules {
            collisions,
            physics,
            weather_physics: self.weather_physics,
            damage: (self.damage.is_some() || dnf || service).then_some(ocw_sim::damage::Rules {
                on: self.damage,
                dnf_badly_injured: dnf,
                neutral_service: service,
                service_s: self.service_s,
            }),
            aids: self.aids,
            allow_wild: self.allow_wild.unwrap_or(false),
            chaotic_bots: self.chaotic_bots,
            time_limit_s: self.time_limit_s.map(f64::from),
            duration_s: self.duration_s.map(f64::from),
            // The room's pen is the schedule's (`ScheduledEvent::pen_s`).
            pen_s: None,
        };
        let traffic = match word(&self.road_traffic) {
            None if self.driver_manners.is_some() => {
                return Err("driver_manners needs road_traffic".into());
            }
            None => None,
            Some(w) => Some(ocw_core::traffic::RoadRules {
                level: ocw_core::traffic::RoadTraffic::parse(w).ok_or_else(|| {
                    format!("road_traffic {w:?}: off, light, normal, busy or lunatic")
                })?,
                manners: match word(&self.driver_manners) {
                    None => Default::default(),
                    Some(m) => ocw_core::traffic::DriverManners::parse(m).ok_or_else(|| {
                        format!("driver_manners {m:?}: polite, mostly_polite or some_realism")
                    })?,
                },
            }),
        };
        let start = ocw_protocol::traffic::with_event_traffic(
            ocw_protocol::with_event_rules(ocw_protocol::event_start(&spec, self.bots), &rules),
            traffic,
        );
        Ok((
            ocw_protocol::v1::EventStart {
                weather: weather.as_ref().map(ocw_protocol::event_weather_to_wire),
                ..start
            },
            real,
        ))
    }

    /// What the server starts at the time (see [`RoomEvent::to_start`]),
    /// its announcer drawn for room `room` (spec 6.2 *Start pen*).
    pub fn scheduled(&self) -> Result<ScheduledEvent, String> {
        self.scheduled_in("")
    }

    /// [`RoomEvent::scheduled`] in room `room`: the announcer's seed is
    /// the room and the start ([`ocw_sim::event::announcer_seed`]).
    pub fn scheduled_in(&self, room: &str) -> Result<ScheduledEvent, String> {
        Ok(ScheduledEvent {
            start_unix_s: self.start_unix_s,
            start: self.to_start()?.0,
            pen_s: self.pen_s.unwrap_or(ocw_sim::event::DEFAULT_PEN_S),
            announcer_seed: ocw_sim::event::announcer_seed(room, self.start_unix_s),
        })
    }

    /// The announcer seed of room `room`'s event starting at
    /// `start_unix_s` (spec 6.2 *Start pen*).
    pub fn announcer_seed_for(room: &str, start_unix_s: i64) -> u64 {
        ocw_sim::event::announcer_seed(room, start_unix_s)
    }

    /// Whether the room rides the place's real weather (`weather = "real"`).
    pub fn real_weather(&self) -> bool {
        self.weather.as_deref().map(str::trim) == Some("real")
    }
}

/// The rooms a hosting service asks for: `{"rooms": [RoomSpec, …]}`.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RoomsDocument {
    #[serde(default)]
    pub rooms: Vec<RoomSpec>,
}

impl RoomsDocument {
    /// The rooms of a JSON document, each checked ([`RoomSpec::checked`]):
    /// those that are not valid are left out, with the reasons; `Err` when
    /// the text is not such a document at all.
    pub fn parse_json(text: &str) -> Result<(Vec<RoomSpec>, Vec<String>), String> {
        let doc: Self = serde_json::from_str(text).map_err(|e| e.to_string())?;
        Ok(doc.checked())
    }

    /// The valid rooms (a repeated id is left out) and the reasons for
    /// the others.
    pub fn checked(self) -> (Vec<RoomSpec>, Vec<String>) {
        let mut out: Vec<RoomSpec> = Vec::new();
        let mut bad = Vec::new();
        for r in self.rooms {
            let id = r.id.trim().to_owned();
            match r.checked() {
                Ok(r) if out.iter().any(|o| o.id == r.id) => {
                    bad.push(format!("{id:?}: named twice"));
                }
                Ok(r) => out.push(r),
                Err(e) => bad.push(format!("{id:?}: {e}")),
            }
        }
        (out, bad)
    }
}

impl RoomSpec {
    /// `ID=WORLD` or `ID=WORLD#ROUTE` (`--room`).
    pub fn parse_option(s: &str) -> Result<Self, String> {
        let (id, rest) = s
            .split_once('=')
            .ok_or("expected ID=WORLD or ID=WORLD#ROUTE")?;
        check_id(id)?;
        // A start on the earth (spec 4.7.5 *E4d – built*): `ID=WORLD#LAT,LON`,
        // or `ID=#LAT,LON` on the server's own world; the place's name for
        // people may follow (`ID=#LAT,LON,Bad Herrenalb`, *E4e – built*).
        let named = |at: &str| {
            let mut it = at.splitn(3, ',');
            let at = format!("{},{}", it.next()?, it.next()?);
            let ll = ocw_worldstore::stream::grid::parse_lat_lon(&at)?;
            let name = it.next().map(str::trim).filter(|n| !n.is_empty());
            Some((ll, name.map(str::to_owned)))
        };
        if let Some((w, at)) = rest.rsplit_once('#')
            && let Some(((lat, lon), name)) = named(at)
        {
            let start = RoomStart { lat, lon, name };
            return Ok(Self {
                id: id.to_owned(),
                title: start.name.clone().unwrap_or_else(|| id.to_owned()),
                world: if w.is_empty() {
                    String::new()
                } else {
                    format!("{w}#{lat},{lon}")
                },
                start: Some(start),
                ..Default::default()
            });
        }
        let (world, route) = match rest.rsplit_once('#') {
            Some((w, r)) if !r.is_empty() => (w, Some(r.to_owned())),
            _ => (rest.trim_end_matches('#'), None),
        };
        if world.is_empty() {
            return Err("the room needs a world (ID=WORLD)".into());
        }
        Ok(Self {
            id: id.to_owned(),
            title: id.to_owned(),
            world: world.to_owned(),
            route,
            ..Default::default()
        })
    }

    /// The room with its text trimmed and its defaults filled in (the
    /// title: its place's – "Vaduz – free ride" – else its id), or why it
    /// cannot open: its id, neither world nor start, `route` and
    /// `route_text` both, a route text that is not one or names no
    /// package, an event without a route or with wrong rules, a time of
    /// day outside 0 – 24 h.
    pub fn checked(mut self) -> Result<Self, String> {
        self.id = self.id.trim().to_owned();
        check_id(&self.id)?;
        self.world = self.world.trim().to_owned();
        self.start = self.start.take().map(RoomStart::checked).transpose()?;
        if self.world.is_empty() && self.start.is_none() {
            return Err("no world".into());
        }
        let trimmed = |s: Option<String>| s.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
        self.route = trimmed(self.route.take());
        self.title = self.title.trim().chars().take(80).collect();
        if self.title.is_empty() {
            // A room's title comes from its route or place (spec 4.7.5
            // W5): "Feldberg – free ride".
            self.title = match (
                self.start.as_ref().and_then(|s| s.name.as_deref()),
                &self.route,
            ) {
                (Some(place), Some(route)) => format!("{place} – {route}"),
                (Some(place), None) => format!("{place} – free ride"),
                (None, _) => self.id.clone(),
            };
        }
        self.organiser = trimmed(self.organiser.take());
        self.route_text = self.route_text.take().filter(|t| !t.trim().is_empty());
        if let Some(text) = &self.route_text {
            if self.route.is_some() {
                return Err("give route or route_text, not both".into());
            }
            let (_, package) =
                ocw_world::GraphRoute::parse(text).map_err(|e| format!("route_text: {e}"))?;
            if package.is_none() {
                return Err(
                    "route_text: no `package NAME FINGERPRINT` line (the world it was made for)"
                        .into(),
                );
            }
        }
        if let Some(ev) = &self.event {
            if self.route.is_none() && self.route_text.is_none() {
                return Err("an event needs a route (route or route_text)".into());
            }
            ev.to_start().map_err(|e| format!("event: {e}"))?;
        }
        if let Some(h) = self.time_of_day
            && !(h.is_finite() && (0.0..24.0).contains(&h))
        {
            return Err(format!("time_of_day {h}: 0 to 24 hours"));
        }
        Ok(self)
    }

    /// When its ride starts as the join info shows it: `starts_at_unix_s`,
    /// else its event's start.
    pub fn starts_at(&self) -> Option<i64> {
        self.starts_at_unix_s
            .or(self.event.as_ref().map(|e| e.start_unix_s))
    }
}

/// A room's `route_text` resolved on its world's road network: refused
/// unless the text names this package and graph fingerprint, and fits.
pub fn route_from_text(
    text: &str,
    net: &ocw_world::RoadNetwork,
) -> Result<ocw_world::RoutePlan, String> {
    let (route, package) =
        ocw_world::GraphRoute::parse(text).map_err(|e| format!("route_text: {e}"))?;
    let Some((name, fingerprint)) = package else {
        return Err("route_text: no `package NAME FINGERPRINT` line".into());
    };
    // `to_text` writes spaces as `_`, `parse` reads them back.
    let norm = |s: &str| s.trim().replace('_', " ");
    if norm(&name) != norm(&net.package) || fingerprint != net.fingerprint() {
        return Err(format!(
            "route_text {:?} was made for {name} ({fingerprint:016x}), this world is {} ({:016x})",
            route.name,
            net.package,
            net.fingerprint()
        ));
    }
    route.resolve(net).map_err(|e| {
        format!(
            "route_text {:?} does not fit the road graph: {e}",
            route.name
        )
    })
}

/// Whether `id` may name a room besides `main`.
pub fn check_id(id: &str) -> Result<(), String> {
    ocw_protocol::join::check_room_id(id)
}

/// What a [`RoomControl`] tells the server.
// A few orders a second at most: the size of `Open` does not matter, and
// boxing it would change the type hosting code builds.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum RoomOrder {
    /// Open this room (its world is loaded first; refused – in the log
    /// and as a `failed` room in the status, spec 6.2 Q3 – when
    /// `--max-rooms` rooms run, the room is not valid
    /// ([`RoomSpec::checked`]), or its world or route text does not load;
    /// an id that runs already is only logged: that room runs). Asking
    /// again for a failed room clears its failure first.
    Open(RoomSpec),
    /// Close this room: its riders get `reason` and are disconnected.
    Close { id: String, reason: String },
}

/// Whether a room takes riders yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomState {
    /// Its world is being loaded.
    Loading,
    /// Riders may join.
    Open,
    /// It did not open: [`RoomStatus::error`] says why (spec 6.2 Q3). Only
    /// in the status, never in the riders' join info; listed until the
    /// room is closed or asked for again.
    Failed,
}

impl RoomState {
    /// The join info's (and the status's) word for it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Loading => "loading",
            Self::Open => "open",
            Self::Failed => "failed",
        }
    }
}

/// A room besides `main` as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct RoomStatus {
    pub spec: RoomSpec,
    pub state: RoomState,
    /// The world it rides (when open).
    pub world: Option<crate::cli::JoinWorld>,
    /// Riders (people) in it.
    pub riders: usize,
    /// Its tick's mean work over the last second.
    pub mean_tick: Duration,
    /// Its scheduled event: where it is, when it finished, the results
    /// (none: the room has no event).
    pub event: Option<RoomEventStatus>,
    /// Why it did not open ([`RoomState::Failed`], spec 6.2 Q3).
    pub error: Option<String>,
}

/// Opens and closes rooms (a hosted server's scheduled rides): asked once
/// a second with the rooms that run besides `main`.
pub trait RoomControl: Send {
    fn poll(&mut self, rooms: &[RoomStatus]) -> Vec<RoomOrder>;

    /// After each [`Self::poll`]: the notices of the rooms that are not
    /// open (planned, ended, cancelled, failed hosted rides; spec 6.2
    /// *Waiting for a ride's room*) for `/join.json?room=ID`, all of them
    /// (they replace the earlier ones: [`crate::net::JoinBoard::set_notices`]);
    /// `None`: unchanged since the last call.
    fn notices(&mut self) -> Option<Vec<crate::net::RoomNotice>> {
        None
    }
}

/// The connection ids of the `n`th room opened in this process (`main`
/// is 0): ranges that never meet (spec 6.2 *Rooms*).
pub fn connection_base(n: u64) -> u64 {
    n << 40
}

/// A room's voice room: its own LiveKit rooms beside `main`'s (spec §7:
/// `ocw-INSTANCE-ROOM`).
pub fn voice_for(main: &crate::voice::VoiceConfig, room: &str) -> crate::voice::VoiceConfig {
    let mut v = main.clone();
    v.instance = format!("{}-{room}", main.instance);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_options_and_ids() {
        let r = RoomSpec::parse_option("sunday-ride=liechtenstein@10#Vaduz Loop").unwrap();
        assert_eq!(
            (r.id.as_str(), r.world.as_str(), r.route.as_deref()),
            ("sunday-ride", "liechtenstein@10", Some("Vaduz Loop"))
        );
        assert_eq!(r.title, "sunday-ride");
        let r = RoomSpec::parse_option("b=/srv/worlds/x.ocwpkg").unwrap();
        assert_eq!((r.world.as_str(), r.route), ("/srv/worlds/x.ocwpkg", None));
        for bad in ["main=x", "=x", "Big=x", "a b=x", "a", "a=", "a=#r"] {
            assert!(RoomSpec::parse_option(bad).is_err(), "{bad}");
        }
        assert!(check_id(&"a".repeat(MAX_ID_LEN)).is_ok());
        assert!(check_id(&"a".repeat(MAX_ID_LEN + 1)).is_err());
        // A start on the earth (spec 4.7.5 *E4d – built*): the spec kept
        // whole, the start the room's; `ID=#LAT,LON` on the server's world.
        let r = RoomSpec::parse_option("vaduz=/srv/earth/latest#47.141,9.521").unwrap();
        assert_eq!(r.world, "/srv/earth/latest#47.141,9.521");
        assert_eq!(r.title, "vaduz");
        // With the place's name (E4e): the room's title, not in the spec.
        let r = RoomSpec::parse_option("herrenalb=#48.7985,8.436,Bad Herrenalb").unwrap();
        assert_eq!((r.world.as_str(), r.title.as_str()), ("", "Bad Herrenalb"));
        assert_eq!(r.start.unwrap().name.as_deref(), Some("Bad Herrenalb"));
        let r = RoomSpec::parse_option("v=/srv/earth/latest#47.141,9.521,Vaduz").unwrap();
        assert_eq!(r.world, "/srv/earth/latest#47.141,9.521");
        assert_eq!(r.route, None);
        let at = r.start.unwrap();
        assert_eq!((at.lat, at.lon), (47.141, 9.521));
        let r = RoomSpec::parse_option("andorra=#42.5078,1.5218").unwrap();
        assert_eq!(
            (r.world.as_str(), r.start.as_ref().map(|s| s.lat)),
            ("", Some(42.5078))
        );
        assert!(r.checked().is_ok());
    }

    /// A room with every key, as the hosting service writes it.
    fn full_room() -> RoomSpec {
        RoomSpec {
            id: "evening-race".into(),
            title: "Evening race".into(),
            world: "/srv/ocw/worlds/testland.ocwpkg".into(),
            route: None,
            starts_at_unix_s: Some(1_800_000_000),
            bots: Some(3),
            route_text: Some(
                "ocw-graph-route 1\nname Lake Loop\npackage Testland 00000000000000ab\nedge 9 0.00 500.00\n"
                    .into(),
            ),
            event: Some(RoomEvent {
                kind: RoomEventKind::Race,
                start_unix_s: 1_800_000_600,
                pen_s: Some(180),
                duration_s: None,
                target_w: None,
                laps: Some(2),
                length_m: None,
                bots: Some(4),
                collisions: Some("soft".into()),
                physics: Some("equal".into()),
                weather: Some("rain".into()),
                damage: Some(true),
                dnf_injured: Some(true),
                neutral_service: Some(true),
                service_s: Some(20),
                weather_physics: Some(true),
                aids: Some(false),
                allow_wild: Some(true),
                chaotic_bots: Some(false),
                time_limit_s: Some(300),
                road_traffic: Some("light".into()),
                driver_manners: Some("mostly_polite".into()),
            }),
            organiser: Some("acc-ada-rider".into()),
            time_of_day: Some(18.5),
            start: Some(RoomStart {
                lat: 47.141,
                lon: 9.521,
                name: Some("Vaduz".into()),
            }),
        }
    }

    /// Spec 4.7.5 E6: a room named by its start place – no world needed
    /// (the server's own), the title from the place, a start off the
    /// globe refused.
    #[test]
    fn a_room_by_its_start_place() {
        let r: RoomSpec = serde_json::from_str(
            r#"{"id": "vaduz-morning", "start": {"lat": 47.141, "lon": 9.521, "name": " Vaduz "}}"#,
        )
        .unwrap();
        let r = r.checked().unwrap();
        assert_eq!(r.world, "");
        assert_eq!(r.title, "Vaduz – free ride");
        assert_eq!(r.start.as_ref().unwrap().name.as_deref(), Some("Vaduz"));
        let with_route = RoomSpec {
            route: Some("Rhine Loop".into()),
            ..r.clone()
        };
        let with_route = RoomSpec {
            title: String::new(),
            ..with_route
        }
        .checked()
        .unwrap();
        assert_eq!(with_route.title, "Vaduz – Rhine Loop");
        let off = RoomSpec {
            start: Some(RoomStart {
                lat: 95.0,
                lon: 0.0,
                name: None,
            }),
            ..r.clone()
        };
        assert!(off.checked().unwrap_err().contains("not a place"));
        let none = RoomSpec { start: None, ..r };
        assert_eq!(none.checked().unwrap_err(), "no world");
    }

    /// A free-ride room's start place (spec 4.7.5 W4, E2 part 2): read
    /// from JSON with its world, the place the server loads the world's
    /// blocks around.
    #[test]
    fn a_free_ride_rooms_start_place() {
        let r: RoomSpec = serde_json::from_str(
            r#"{"id":"vaduz","world":"w","start":{"lat":47.14,"lon":9.52,"name":" Vaduz "}}"#,
        )
        .unwrap();
        let r = r.checked().unwrap();
        let st = r.start.clone().unwrap();
        assert_eq!(st.name.as_deref(), Some("Vaduz"));
        assert_eq!(st.place(), crate::worlds::StartPlace::LatLon(47.14, 9.52));
        let mut bad = r;
        bad.start.as_mut().unwrap().lat = 95.0;
        assert!(bad.checked().is_err());
    }

    /// Spec 6.2 *Rooms*: the new keys are optional – a rooms file of the
    /// first version still parses, to the same rooms – and every key
    /// survives a JSON round trip.
    #[test]
    fn rooms_files_old_and_new_parse_and_round_trip() {
        let old = r#"{"rooms": [{"id": "evening-ride", "title": "Evening ride",
            "world": "/srv/ocw/worlds/live/tenerife.ocwpkg",
            "route": "Puerto de la Cruz – Teide", "starts_at_unix_s": 1765560000, "bots": 2},
            {"id": "free", "world": "w"}]}"#;
        let (rooms, bad) = RoomsDocument::parse_json(old).unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(rooms.len(), 2);
        assert_eq!(rooms[0].route.as_deref(), Some("Puerto de la Cruz – Teide"));
        assert_eq!(rooms[0].starts_at(), Some(1765560000));
        assert_eq!(rooms[0].bots, Some(2));
        assert_eq!(
            (rooms[0].route_text.as_ref(), rooms[0].event.as_ref()),
            (None, None)
        );
        assert_eq!(
            (rooms[0].organiser.as_ref(), rooms[0].time_of_day),
            (None, None)
        );
        assert_eq!(rooms[1].title, "free", "no title: the id");
        // Unknown keys (a newer hosting service) are ignored.
        let (r, _) =
            RoomsDocument::parse_json(r#"{"rooms": [{"id": "a", "world": "w", "colour": 3}]}"#)
                .unwrap();
        assert_eq!(r.len(), 1);
        // Every key round-trips.
        let doc = RoomsDocument {
            rooms: vec![full_room()],
        };
        let text = serde_json::to_string(&doc).unwrap();
        assert_eq!(serde_json::from_str::<RoomsDocument>(&text).unwrap(), doc);
        let (checked, bad) = RoomsDocument::parse_json(&text).unwrap();
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(checked, doc.rooms);
        // The absent keys stay out of what is written.
        let plain = serde_json::to_value(RoomSpec::parse_option("a=w").unwrap()).unwrap();
        assert_eq!(plain.as_object().unwrap().len(), 3, "{plain}");
        // The event's kinds as words.
        assert_eq!(
            serde_json::to_value(RoomEventKind::TimeTrial).unwrap(),
            "time_trial"
        );
        assert_eq!(
            serde_json::to_value(RoomEventState::Finished).unwrap(),
            "finished"
        );
    }

    /// Spec 3.2.4 *Commented examples*: the rooms example names every key
    /// and parses to valid rooms.
    #[test]
    fn the_rooms_example_names_every_key() {
        let text = include_str!("../rooms.example.toml");
        let doc: RoomsDocument = toml::from_str(text).unwrap();
        let (rooms, bad) = doc.checked();
        assert!(bad.is_empty(), "{bad:?}");
        assert!(rooms.iter().any(|r| r.event.is_some()));
        let full = serde_json::to_value(full_room()).unwrap();
        let mut keys: Vec<String> = full.as_object().unwrap().keys().cloned().collect();
        keys.extend(full["event"].as_object().unwrap().keys().cloned());
        keys.push("route".into());
        keys.push("target_w".into());
        keys.push("length_m".into());
        keys.push("duration_s".into());
        for k in keys {
            let named = text.lines().any(|l| {
                let l = l.trim_start_matches(['#', ' ']);
                l.starts_with(&format!("{k} =")) || l == format!("[rooms.{k}]")
            });
            assert!(named, "rooms.example.toml has no {k} =");
        }
    }

    /// What does not open: the checks of [`RoomSpec::checked`] and of the
    /// event's rules, each with its reason.
    #[test]
    fn rooms_that_cannot_open_say_why() {
        let with = |f: &dyn Fn(&mut RoomSpec)| {
            let mut r = full_room();
            f(&mut r);
            r.checked()
        };
        assert!(with(&|_| {}).is_ok());
        type Case<'a> = (&'a dyn Fn(&mut RoomSpec), &'a str);
        let cases: Vec<Case> = vec![
            (&|r| r.route = Some("Lake Loop".into()), "not both"),
            (&|r| r.route_text = Some("not a route".into()), "route_text"),
            (
                &|r| r.route_text = Some("ocw-graph-route 1\nname x\nedge 9 0 5\n".into()),
                "package",
            ),
            (&|r| r.route_text = None, "needs a route"),
            (&|r| r.time_of_day = Some(24.0), "time_of_day"),
            (
                &|r| {
                    r.world = " ".into();
                    r.start = None;
                },
                "no world",
            ),
            (&|r| r.start.as_mut().unwrap().lon = f64::NAN, "not a place"),
            (
                &|r| r.event.as_mut().unwrap().length_m = Some(500),
                "not both",
            ),
            (&|r| r.event.as_mut().unwrap().laps = Some(0), "laps"),
            (
                &|r| r.event.as_mut().unwrap().target_w = Some(200),
                "target_w",
            ),
            (
                &|r| r.event.as_mut().unwrap().collisions = Some("hard".into()),
                "collisions",
            ),
            (
                &|r| r.event.as_mut().unwrap().physics = Some("fast".into()),
                "physics",
            ),
            (
                &|r| r.event.as_mut().unwrap().weather = Some("sunny_ish".into()),
                "weather",
            ),
            (
                &|r| r.event.as_mut().unwrap().time_limit_s = Some(10),
                "time_limit_s",
            ),
            (
                &|r| r.event.as_mut().unwrap().neutral_service = None,
                "service_s",
            ),
            (
                &|r| r.event.as_mut().unwrap().road_traffic = None,
                "driver_manners",
            ),
            (&|r| r.event.as_mut().unwrap().bots = Some(51), "bots"),
            (
                &|r| {
                    let e = r.event.as_mut().unwrap();
                    e.kind = RoomEventKind::TimeTrial;
                },
                "without bots",
            ),
        ];
        for (i, (f, why)) in cases.into_iter().enumerate() {
            let e = with(f).expect_err(&format!("case {i}"));
            assert!(e.contains(why), "case {i}: {e}");
        }
        // The event start carries the organiser's rules.
        let (start, real) = full_room().event.unwrap().to_start().unwrap();
        assert!(!real);
        assert_eq!(start.laps, Some(2));
        assert_eq!(start.bots, Some(4));
        assert_eq!(start.time_limit_s, Some(300));
        assert_eq!((start.aids, start.chaotic_bots), (Some(false), Some(false)));
        assert!(start.allow_wild);
        assert!(start.weather.is_some() && start.damage.is_some());
        assert!(start.road_traffic.is_some() && start.driver_manners.is_some());
        let mut ev = full_room().event.unwrap();
        ev.weather = Some("real".into());
        assert!(ev.to_start().unwrap().1 && ev.real_weather());
    }

    fn line_network(name: &str, length: f64) -> ocw_world::RoadNetwork {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        ocw_world::RoadNetwork::new(RoadGraph {
            vertices: vec![[0.0, 0.0], [length, 0.0]],
            edges: vec![Edge {
                id: EdgeId(9),
                from: VertexId(0),
                to: VertexId(1),
                points: vec![[0.0, 0.0], [length, 0.0]],
                class: RoadClass::Tertiary,
                name: None,
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: 1,
                profile: Vec::new(),
            }],
            boundary_vertices: Default::default(),
        })
        .with_package_name(name)
    }

    /// Spec 6.2 *Rooms*: a route text rides only the world it was made
    /// for – its package name and graph fingerprint.
    #[test]
    fn a_route_text_for_another_world_is_refused() {
        let net = line_network("Test Land", 500.0);
        let route = ocw_world::GraphRoute {
            name: "Lake Line".into(),
            steps: vec![ocw_world::RouteStep::Edge {
                id: ocw_world::graph::EdgeId(9),
                from_m: 0.0,
                to_m: 500.0,
            }],
            is_loop: false,
            off_road: Default::default(),
        };
        let text = route.to_text(Some(("Test Land", net.fingerprint())));
        let plan = route_from_text(&text, &net).unwrap();
        assert_eq!(plan.name, "Lake Line");
        assert!((plan.length_m() - 500.0).abs() < 1e-6);
        // Another build of the package (another fingerprint).
        let other = line_network("Test Land", 501.0);
        let e = route_from_text(&text, &other).unwrap_err();
        assert!(
            e.contains("made for Test Land") && e.contains("this world"),
            "{e}"
        );
        // Another package of the same graph.
        let renamed = line_network("Other Land", 500.0);
        let e = route_from_text(&text, &renamed).unwrap_err();
        assert!(e.contains("Other Land"), "{e}");
        // No package line: refused.
        let e = route_from_text(&route.to_text(None), &net).unwrap_err();
        assert!(e.contains("package"), "{e}");
    }

    #[test]
    fn rooms_never_share_connection_ids_or_voice_rooms() {
        assert!(connection_base(1) > u64::from(u32::MAX));
        assert_ne!(connection_base(1), connection_base(2));
        let main = crate::voice::VoiceConfig::new("wss://voice.example.org", "key", "secret");
        let room = voice_for(&main, "sunday-ride");
        assert_eq!(room.instance, format!("{}-sunday-ride", main.instance));
        assert_ne!(room.session_room(), main.session_room());
    }
}
