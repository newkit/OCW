//! *Where I am* (spec 3.2.9): the rider's real place, from the device's
//! location, in the game. This module holds everything but the device and
//! the drawing: which reading counts ([`Track`]), what a tap on the icon
//! leads to ([`Here`]), what the rider is asked and told.
//!
//! **The place stays on the device.** [`Fix`] and everything that holds one
//! prints no value (`Debug`), [`Here::json`] – what the page reads – has
//! none, and no text of this module names it. It is never sent, logged or
//! saved, and gone with the second tap.

use std::fmt;

use ocw_render::hud::Units;
use ocw_world::RoadNetwork;
use ocw_world::area_index::AreaIndex;
use ocw_world::grid::GridBlock;
use ocw_worldstore::world_list::{ListedArea, ListedWorld};

/// A reading at least this good is taken at once (m).
pub const GOOD_M: f64 = 100.0;
/// A worse one is held this long for a better one (s): a phone gives the
/// cell tower's or the network's place first, the satellites' a little later.
pub const BETTER_S: f64 = 6.0;
/// From this on the place is only an area, and the rider is told (m).
pub const POOR_M: f64 = 1000.0;
/// Without any reading this long the search is over (s).
pub const SEARCH_S: f64 = 30.0;
/// A ride with less than this ridden has nothing to lose (m).
pub const RIDDEN_M: f64 = 100.0;
/// This near the place the rider is there already (m).
pub const THERE_M: f64 = 60.0;
/// The ride starts this far before the place on its road (m): the marker is
/// then ahead of the rider, not over the shoulder.
pub const RUN_UP_M: f64 = 35.0;
/// How long a note stays (s).
const NOTE_S: f64 = 14.0;
/// A much worse reading than the last is left out for this long (s).
const KEEP_GOOD_S: f64 = 60.0;
/// How far a person may have moved (m/s), for the smoothing.
const DRIFT_M_S: f64 = 3.0;
/// The marker glides to a new place with this time constant (s).
const GLIDE_S: f64 = 0.6;

/// A reading of the device: degrees and the radius it is sure of (m).
#[derive(Clone, Copy, PartialEq)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub accuracy_m: f64,
}

impl fmt::Debug for Fix {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Fix(kept to this device)")
    }
}

impl Fix {
    /// A reading as the device gave it; `None` when it is none.
    pub fn read(lat: f64, lon: f64, accuracy_m: f64) -> Option<Self> {
        let ok = lat.is_finite() && lon.is_finite() && lat.abs() <= 90.0 && lon.abs() <= 180.0;
        ok.then_some(Self {
            lat,
            lon,
            // No accuracy given: nothing is claimed.
            accuracy_m: if accuracy_m.is_finite() && accuracy_m >= 0.0 {
                accuracy_m.max(1.0)
            } else {
                POOR_M
            },
        })
    }

    /// The way from here to `to` in metres (east, north).
    fn to(&self, to: &Fix) -> (f64, f64) {
        let m = 111_195.0;
        (
            (to.lon - self.lon) * m * self.lat.to_radians().cos(),
            (to.lat - self.lat) * m,
        )
    }

    /// The place `k` of the way to `to`.
    fn toward(&self, to: &Fix, k: f64) -> (f64, f64) {
        (
            self.lat + (to.lat - self.lat) * k,
            self.lon + (to.lon - self.lon) * k,
        )
    }

    pub fn distance_m(&self, to: &Fix) -> f64 {
        let (e, n) = self.to(to);
        e.hypot(n)
    }
}

/// The smoothed place: readings weigh by how sure they are, a sudden poor
/// one is left out, the marker glides.
#[derive(Clone, PartialEq)]
pub struct Track {
    /// The best guess, with the accuracy the device claims for it.
    at: Fix,
    /// Its variance (m²).
    var: f64,
    taken_s: f64,
    shown: Fix,
}

impl fmt::Debug for Track {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Track(kept to this device)")
    }
}

impl Track {
    pub fn new(fix: Fix, now_s: f64) -> Self {
        Self {
            at: fix,
            var: fix.accuracy_m.powi(2),
            taken_s: now_s,
            shown: fix,
        }
    }

    /// A new reading. `false`: too poor beside what is known, left out.
    pub fn feed(&mut self, fix: Fix, now_s: f64) -> bool {
        let dt = (now_s - self.taken_s).max(0.0);
        let known = self.at.accuracy_m;
        if fix.accuracy_m > GOOD_M.max(3.0 * known) && dt < KEEP_GOOD_S {
            return false;
        }
        self.var += (DRIFT_M_S * dt).powi(2);
        let noise = fix.accuracy_m.powi(2);
        let off = self.at.distance_m(&fix);
        // Farther than both can explain: the device moved.
        let k = if off > 3.0 * (self.var + noise).sqrt() {
            1.0
        } else {
            self.var / (self.var + noise)
        };
        let (lat, lon) = self.at.toward(&fix, k);
        self.at = Fix {
            lat,
            lon,
            // The circle never claims more than the device does.
            accuracy_m: fix.accuracy_m.max(known + (fix.accuracy_m - known) * k),
        };
        self.var = if k == 1.0 {
            noise
        } else {
            (1.0 - k) * self.var
        };
        self.taken_s = now_s;
        true
    }

    /// One frame of `dt_s`.
    pub fn step(&mut self, dt_s: f64) {
        let k = 1.0 - (-dt_s.max(0.0) / GLIDE_S).exp();
        let (lat, lon) = self.shown.toward(&self.at, k);
        let r = self.shown.accuracy_m;
        self.shown = Fix {
            lat,
            lon,
            accuracy_m: r + (self.at.accuracy_m - r) * k,
        };
    }

    /// Where the marker is drawn now.
    pub fn shown(&self) -> Fix {
        self.shown
    }

    /// The best guess.
    pub fn at(&self) -> Fix {
        self.at
    }
}

/// Why the device gives no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The rider or the system said no.
    Denied,
    /// No place found, or not in time.
    NoFix,
    /// The page did not come over https.
    Insecure,
}

/// What the source of the location says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    /// The rider tapped the icon and the device was asked.
    Started,
    /// The rider tapped it again; the device is not asked any more.
    Stopped,
    Fix(Fix),
    Failed(Refusal),
    /// The rider answered the question.
    Answer(bool),
    /// The rider closed the note.
    Read,
}

/// The icon's look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Light {
    #[default]
    Off,
    Searching,
    On,
    Refused,
}

impl Light {
    pub fn id(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Searching => "searching",
            Self::On => "on",
            Self::Refused => "refused",
        }
    }

    /// The icon's tooltip and its name for a screen reader.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Show where I am",
            Self::Searching => "Looking for your location – tap to stop",
            Self::On => "Your location is shown – tap to hide it",
            Self::Refused => "Your location is not available – tap to try again",
        }
    }
}

/// Whose settings the rider has to look into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Device {
    Iphone,
    Android,
    #[default]
    Other,
}

/// What a refusal means, in plain words.
pub fn refusal_text(why: Refusal, device: Device) -> String {
    match (why, device) {
        (Refusal::Denied, Device::Iphone) => "The location is not allowed for this page. On the iPhone: Settings → Privacy & Security → Location Services → Safari Websites → While Using the App. Then load this page again and tap the icon.".into(),
        (Refusal::Denied, Device::Android) => "The location is not allowed for this page. On Android: tap the sign left of the address → Permissions → Location → Allow. Then tap the icon again.".into(),
        (Refusal::Denied, Device::Other) => "The location is not allowed for this page. Allow it at the sign beside the address, then click the icon again.".into(),
        (Refusal::NoFix, _) => "Your device found no location. Is its location switched on? Outdoors or at a window it works better. Tap the icon to try again.".into(),
        (Refusal::Insecure, _) => "Browsers give the location only to a page with https. Open this page with https:// and try again.".into(),
    }
}

/// A place on the map a ride can go to; no value in `Debug`.
#[derive(Clone, PartialEq)]
pub struct Target {
    pub lat: f64,
    pub lon: f64,
    /// The rider's own place (not a region's): kept out of every log.
    pub own: bool,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.own {
            "Target(kept to this device)"
        } else {
            "Target(a region)"
        })
    }
}

/// A region with a map, nearest to a place outside it.
#[derive(Debug, Clone, PartialEq)]
pub struct Nearest {
    /// Its name; `None`: the map does not say.
    pub name: Option<String>,
    pub distance_m: f64,
    pub to: Target,
}

/// What the map has at the rider's place.
#[derive(Debug, Clone, PartialEq)]
pub enum Found {
    /// In the map that is loaded: how far the rider is from the start there
    /// (about) and that start from the place (m).
    Loaded { rider_m: f64, road_m: f64 },
    /// In the published map, a road this far away.
    Built { road_m: f64 },
    /// No road within [`ocw_worldstore::world_list::START_REACH_M`].
    /// `drawn`: the place is in the map that is loaded.
    NoRoad { drawn: bool },
    /// Outside every map.
    Outside(Option<Nearest>),
    /// The list of maps is not there.
    NoList,
}

/// The ride that is on now, for what going away from it costs.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RideNow {
    /// With others, in a server's room.
    pub shared: bool,
    pub race: bool,
    pub workout: bool,
    pub ridden_m: f64,
}

impl RideNow {
    /// What the rider gives up, one sentence each; empty: nothing.
    pub fn costs(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.shared {
            v.push("You leave the ride with the others and ride alone.");
        }
        if self.race {
            v.push("Your race ends.");
        }
        if self.workout {
            v.push("Your workout ends.");
        }
        if self.ridden_m >= RIDDEN_M {
            v.push("Your ride so far ends and is saved.");
        }
        v
    }
}

/// A question to the rider.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Question {
    pub title: String,
    pub text: String,
    pub yes: String,
    pub no: String,
}

/// What the app does next.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Look what the map has at this place ([`Here::found`]).
    Look(Fix),
    /// Take the rider there; `reload`: the map there is not loaded.
    Go { to: Target, reload: bool },
    /// Stop asking the device.
    Stop,
}

#[derive(Debug, Clone, PartialEq, Default)]
enum Step {
    #[default]
    Idle,
    /// The device was asked at this time; the best reading so far.
    Search {
        since_s: f64,
        best: Option<Fix>,
        /// The device said it finds nothing (a phone may still, a little
        /// later).
        none: bool,
    },
    /// The map is looked at.
    Looking(Fix),
    Asking {
        q: Question,
        to: Target,
        reload: bool,
        /// Without a yes the marker still shows (the place is in the
        /// loaded map).
        stays: bool,
    },
    /// The rider was taken there, or stays; the marker follows the device.
    Shown,
}

/// The icon and what it leads to.
#[derive(Debug, Clone, Default)]
pub struct Here {
    light: Light,
    step: Step,
    track: Option<Track>,
    note: Option<(String, f64)>,
    device: Device,
    pub units: Units,
}

impl Here {
    /// Select the permission instructions for this browser.
    pub fn for_device(device: Device) -> Self {
        Self {
            device,
            ..Self::default()
        }
    }

    pub fn light(&self) -> Light {
        self.light
    }

    pub fn question(&self) -> Option<&Question> {
        match &self.step {
            Step::Asking { q, .. } => Some(q),
            _ => None,
        }
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_ref().map(|(t, _)| t.as_str())
    }

    /// The marker, while the icon is on.
    pub fn marker(&self) -> Option<Fix> {
        (self.light == Light::On)
            .then(|| self.track.as_ref().map(Track::shown))
            .flatten()
    }

    /// Everything about the place is forgotten.
    fn forget(&mut self, light: Light) {
        self.light = light;
        self.step = Step::Idle;
        self.track = None;
    }

    fn say(&mut self, text: impl Into<String>, now_s: f64) {
        self.note = Some((text.into(), now_s + NOTE_S));
    }

    /// The source said something.
    pub fn event(&mut self, e: Event, now_s: f64) -> Option<Act> {
        match e {
            Event::Started => {
                self.forget(Light::Searching);
                self.note = None;
                self.step = Step::Search {
                    since_s: now_s,
                    best: None,
                    none: false,
                };
            }
            Event::Stopped => {
                self.forget(Light::Off);
                self.note = None;
            }
            Event::Fix(fix) => match &mut self.step {
                Step::Idle => {}
                Step::Search { best, .. } => {
                    if best.is_none_or(|b| fix.accuracy_m <= b.accuracy_m) {
                        *best = Some(fix);
                    }
                }
                _ => {
                    if let Some(t) = &mut self.track {
                        t.feed(fix, now_s);
                    }
                }
            },
            Event::Answer(yes) => return self.answer(yes),
            Event::Read => self.note = None,
            // Once a place is known a gap in the readings changes nothing;
            // a permission taken back does.
            Event::Failed(why) => match (&mut self.step, why) {
                (Step::Idle, _) => {}
                (_, Refusal::Denied | Refusal::Insecure) => {
                    return Some(self.refuse(why, now_s));
                }
                (Step::Search { none, .. }, Refusal::NoFix) => *none = true,
                _ => {}
            },
        }
        None
    }

    fn refuse(&mut self, why: Refusal, now_s: f64) -> Act {
        self.forget(Light::Refused);
        self.say(refusal_text(why, self.device), now_s);
        Act::Stop
    }

    /// One frame.
    pub fn tick(&mut self, now_s: f64, dt_s: f64) -> Option<Act> {
        if self.note.as_ref().is_some_and(|(_, until)| now_s >= *until) {
            self.note = None;
        }
        if let Some(t) = &mut self.track {
            t.step(dt_s);
        }
        let Step::Search {
            since_s,
            best,
            none,
        } = &self.step
        else {
            return None;
        };
        match *best {
            Some(b) if b.accuracy_m <= GOOD_M || now_s - since_s >= BETTER_S => {
                self.track = Some(Track::new(b, now_s));
                self.step = Step::Looking(b);
                Some(Act::Look(b))
            }
            None if now_s - since_s >= if *none { BETTER_S } else { SEARCH_S } => {
                Some(self.refuse(Refusal::NoFix, now_s))
            }
            _ => None,
        }
    }

    /// What the map has there ([`Act::Look`]), and the ride that is on.
    pub fn found(&mut self, found: Found, ride: &RideNow, now_s: f64) -> Option<Act> {
        let Step::Looking(fix) = self.step else {
            return None;
        };
        let own = Target {
            lat: fix.lat,
            lon: fix.lon,
            own: true,
        };
        // Only an area is known: said with whatever comes.
        let about = (fix.accuracy_m >= POOR_M).then(|| {
            format!(
                "Your device knows your location only to about {}: you are somewhere in the circle.",
                about_text(self.units, fix.accuracy_m)
            )
        });
        let with = |text: String| match &about {
            Some(a) => format!("{a} {text}"),
            None => text,
        };
        let near = |m: f64| {
            format!(
                "You ride on the road nearest to your location, {} away from it.",
                about_text(self.units, m)
            )
        };
        let costs = ride.costs();
        match found {
            Found::Loaded { rider_m, .. } if rider_m <= THERE_M => {
                self.light = Light::On;
                self.step = Step::Shown;
                if let Some(a) = about {
                    self.say(a, now_s);
                }
                None
            }
            Found::Loaded { road_m, .. } | Found::Built { road_m } => {
                let reload = matches!(found, Found::Built { .. }) || ride.shared || ride.race;
                let stays = matches!(found, Found::Loaded { .. });
                if costs.is_empty() {
                    self.light = Light::On;
                    self.step = Step::Shown;
                    self.say(with(near(road_m)), now_s);
                    return Some(Act::Go { to: own, reload });
                }
                self.light = if stays { Light::On } else { Light::Searching };
                self.step = Step::Asking {
                    q: Question {
                        title: "Ride where you are?".into(),
                        text: with(format!("{} {}", near(road_m), costs.join(" "))),
                        yes: "Go there".into(),
                        no: "Stay here".into(),
                    },
                    to: own,
                    reload,
                    stays,
                };
                None
            }
            Found::NoRoad { drawn } => {
                let text = with(format!(
                    "There is no road to ride within {} of your location.",
                    self.units.distance_text(
                        ocw_worldstore::world_list::START_REACH_M,
                        if self.units == Units::Metric { 0 } else { 1 }
                    )
                ));
                self.say(text, now_s);
                if drawn {
                    self.light = Light::On;
                    self.step = Step::Shown;
                    return None;
                }
                self.forget(Light::Off);
                Some(Act::Stop)
            }
            Found::Outside(nearest) => {
                let Some(n) = nearest else {
                    self.forget(Light::Off);
                    self.say("Your location is not on our map yet.", now_s);
                    return Some(Act::Stop);
                };
                let away = about_text(self.units, n.distance_m);
                let where_to = match &n.name {
                    Some(name) => {
                        format!("{name} is the nearest place with a map, about {away} away.")
                    }
                    None => format!("The nearest place with a map is about {away} away."),
                };
                let q = Question {
                    title: "Your location is not on our map yet".into(),
                    text: with([&[where_to.as_str()], costs.as_slice()].concat().join(" ")),
                    yes: match &n.name {
                        Some(name) => format!("Ride in {name}"),
                        None => "Ride there".into(),
                    },
                    no: "Stay here".into(),
                };
                // The own place is not needed any more.
                self.forget(Light::Off);
                self.step = Step::Asking {
                    q,
                    to: n.to,
                    reload: true,
                    stays: false,
                };
                Some(Act::Stop)
            }
            Found::NoList => {
                self.forget(Light::Off);
                self.say(
                    "The list of maps did not load. Check the connection and tap the icon again.",
                    now_s,
                );
                Some(Act::Stop)
            }
        }
    }

    /// The rider answered the question.
    pub fn answer(&mut self, yes: bool) -> Option<Act> {
        if !matches!(self.step, Step::Asking { .. }) {
            return None;
        }
        let Step::Asking {
            to, reload, stays, ..
        } = std::mem::take(&mut self.step)
        else {
            unreachable!("matched above");
        };
        match (yes, to.own) {
            (true, true) => {
                self.light = Light::On;
                self.step = Step::Shown;
                Some(Act::Go { to, reload })
            }
            (true, false) => {
                self.forget(Light::Off);
                Some(Act::Go { to, reload })
            }
            (false, _) if stays => {
                self.light = Light::On;
                self.step = Step::Shown;
                None
            }
            (false, _) => {
                self.forget(Light::Off);
                Some(Act::Stop)
            }
        }
    }

    /// The rider could not be taken there.
    pub fn failed(&mut self, why: &str, now_s: f64) -> Act {
        self.forget(Light::Off);
        self.say(format!("You stay where you are: {why}."), now_s);
        Act::Stop
    }

    /// For the page's icon, its note and its question – never the place.
    pub fn json(&self) -> String {
        serde_json::json!({
            "state": self.light.id(),
            "label": self.light.label(),
            "note": self.note(),
            "question": self.question(),
            "marker": self.marker().is_some(),
        })
        .to_string()
    }
}

/// Where the ride to `p` (x, z) starts: on the nearest road
/// ([`RoadNetwork::start_near`]), [`RUN_UP_M`] before it, also on the road
/// that leads there straight on; less where no road does. (edge, metres
/// from its `from` vertex, forwards).
pub fn run_up(net: &RoadNetwork, p: [f64; 2]) -> Option<(usize, f64, bool)> {
    let (mut edge, mut at, mut forward) = net.start_near(p)?;
    let mut left = RUN_UP_M;
    // (Short pieces of a town's street: a few are enough.)
    for _ in 0..8 {
        let len = net.geometry(edge).length();
        let behind = if forward { at } else { len - at };
        if behind > left {
            at += if forward { -left } else { left };
            return Some((edge, at, forward));
        }
        left -= behind;
        let on = net.leaving_direction(edge, forward, 10.0);
        let v = net.start_vertex(edge, forward);
        let straight = |e: usize| {
            let d = net.arriving_direction(e, true, 10.0);
            d[0] * on[0] + d[1] * on[1]
        };
        let before = (net.edges_at(v).iter().copied())
            .filter(|&e| {
                let r = net.edge(e);
                e != edge
                    && r.oneway.allows(true)
                    && !r.bike.is_closed()
                    && net.end_vertex(e, true) == v
                    && straight(e) > 0.8
            })
            .max_by(|&a, &b| straight(a).total_cmp(&straight(b)));
        let Some(e) = before else {
            // The start of this road, just past its vertex.
            let m = (len / 2.0).min(1.0);
            return Some((edge, if forward { m } else { len - m }, forward));
        };
        (edge, at, forward) = (e, net.geometry(e).length(), true);
    }
    Some((edge, at, forward))
}

/// "40 m", "3 km": rounded so that it claims no more than it knows.
fn about_text(units: Units, m: f64) -> String {
    if m < 995.0 {
        let step = if m < 100.0 { 5.0 } else { 50.0 };
        return units.short_text(((m / step).round() * step).max(step));
    }
    let d = units.distance(m).0;
    units.distance_text(m, usize::from(d < 9.95))
}

/// The nearest land with a map to a place outside it: its name (the
/// largest area of `index` that is mostly built, else the smallest) and where a ride starts
/// there – the start of the nearest listed route within 30 km of the edge,
/// else the middle of the nearest block of roads.
pub fn nearest_built(
    worlds: &[ListedWorld],
    index: Option<&AreaIndex>,
    lat: f64,
    lon: f64,
) -> Option<Nearest> {
    let far = |a: (f64, f64)| crate::menu::places::distance_km((lat, lon), a) * 1000.0;
    let mut best: Option<(f64, (f64, f64))> = None;
    let mut take = |at: (f64, f64), half_m: f64| {
        let d = (far(at) - half_m).max(0.0);
        if best.is_none_or(|(b, _)| d < b) {
            best = Some((d, at));
        }
    };
    for w in worlds {
        match &w.area {
            Some(ListedArea::Blocks { frame, blocks }) => {
                for &[e_km, n_km, size] in blocks {
                    let b = GridBlock {
                        zone: frame.zone,
                        e_km,
                        n_km,
                        size,
                    };
                    let (lo, hi) = b.rect_in(frame);
                    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
                    take(frame.unproject(mid), f64::from(size) * 500.0);
                }
            }
            Some(a @ ListedArea::Bounds(_)) => {
                if let Some(c) = a.centre() {
                    take(c, 0.0);
                }
            }
            None => {}
        }
    }
    let (distance_m, block) = best?;
    let start = worlds
        .iter()
        .flat_map(|w| &w.routes)
        .filter_map(|r| r.start)
        .map(|s| (far(s), s))
        .filter(|(d, _)| *d <= distance_m + 30_000.0)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map_or(block, |(_, s)| s);
    let name = index.and_then(|i| {
        let at = i.areas_at(start.0, start.1);
        // (Deepest first.)
        let mostly = at.iter().rev().find(|a| a.built_share() >= 0.5);
        mostly.or(at.first()).map(|a| a.display_name())
    });
    Some(Nearest {
        name,
        distance_m,
        to: Target {
            lat: start.0,
            lon: start.1,
            own: false,
        },
    })
}

#[cfg(test)]
mod tests;
