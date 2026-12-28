//! The start room's list (spec 3.2.8 stage 3: [`RoomList`], what its rows
//! say and lead to) and the way between the room and a ride (stage 2): what
//! the loading strip, *End ride*, the hosted ride's question and the end
//! card say. Bevy-free, the same for both apps; the pages themselves are in
//! [`super::model`].

use ocw_fit::Record;
use ocw_render::hud::Units;

use super::model::RideMode;
use crate::history::hms;

/// The console line that ends the ride and goes to the start room.
pub const TO_ROOM: &str = "ride.end room --yes";
/// The console line that ends the ride and quits the app.
pub const QUIT: &str = "ride.end quit --yes";
/// The console line that gives up the ride being loaded.
pub const CANCEL_LOAD: &str = "ride.cancel";
/// The console line that rides the same again (a shared ride: its server
/// puts the rider back at the start).
pub const AGAIN: &str = "ride.restart";

/// The console line that rides without waiting for the trainer (under the
/// ride's cover).
pub const WITHOUT_TRAINER: &str = "ride.without-trainer";
/// *Ride again*: the last ride (the app keeps it), and its place alone.
pub const RIDE_AGAIN: &str = "ride.again";
pub const AGAIN_ALONE: &str = "ride.again --alone";
/// *First ride*, while there is nothing to ride again: the built-in test
/// route, which needs no network.
pub const FIRST_RIDE: &str = "ride.switch --route hills";

/// The rider's trainer as the room's list shows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum TrainerNow {
    /// None is chosen: *Connect your trainer* leads the list, and a ride
    /// asks once.
    #[default]
    Missing,
    /// The rider asked for the test rider (`--virtual`).
    TestRider,
    /// A remembered or chosen one that is not there yet.
    Connecting(String),
    Connected(String),
}

/// What the room's list shows (the app sets it every frame while the rider
/// is in the room, [`super::model::Menu::set_room_list`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RoomList {
    /// Who rides.
    pub rider: String,
    pub again: Option<Again>,
    pub trainer: TrainerNow,
    /// The app uses the public server (`net.public_server`).
    pub public: bool,
    /// What its rooms are now (`super::open_rooms`): "4 rooms, 6 riders".
    pub rooms: String,
    /// What its planned rides are now (`super::planned`): "next: Sat 10:00".
    pub planned: String,
}

/// What *Ride again* repeats.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Again {
    /// What the row says: the place or route, the workout, and alone or
    /// in which room.
    pub says: String,
    /// It was a ride with others, whose place can be ridden alone: offered
    /// when its room is closed.
    pub alone: bool,
}

/// A row of the list: its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RoomRow {
    Connect,
    Again,
    Where,
    Rooms,
    Planned,
    Workshop,
    Trainer,
    More,
}

impl RoomRow {
    /// The small second line of its row. What stages 8 and 9 bring is not
    /// promised here.
    pub fn second(self, l: &RoomList) -> String {
        let s = match self {
            Self::Connect => "none chosen yet",
            Self::Again => match &l.again {
                Some(a) => return a.says.clone(),
                None => "a short test route, alone",
            },
            Self::Where => "a place on the globe",
            Self::Rooms if l.public && !l.rooms.is_empty() => return l.rooms.clone(),
            Self::Rooms if l.public => "public server, or a link",
            Self::Rooms => "with a link",
            Self::Planned if !l.planned.is_empty() => return l.planned.clone(),
            Self::Planned => "on the public server",
            Self::Workshop => "bike, clothes, rider",
            Self::Trainer => match &l.trainer {
                TrainerNow::Missing => "none chosen yet",
                TrainerNow::TestRider => "the test rider pedals",
                TrainerNow::Connecting(n) => return format!("connecting to {n}"),
                TrainerNow::Connected(n) => return n.clone(),
            },
            Self::More => "settings, my rides, quit",
        };
        s.to_owned()
    }

    /// Its picture.
    pub fn icon(self) -> ocw_render::menu::RowIcon {
        use ocw_render::menu::RowIcon as I;
        match self {
            Self::Connect | Self::Trainer => I::Trainer,
            Self::Again => I::Again,
            Self::Where => I::Globe,
            Self::Rooms => I::Door,
            Self::Planned => I::Calendar,
            Self::Workshop => I::Bike,
            Self::More => I::More,
        }
    }
}

/// A row's second line as it fits: a longer one goes on in a second line
/// after a comma, and each is cut to `chars`.
pub fn second_lines(text: &str, chars: usize) -> String {
    let cut = |s: &str| super::pages::short_label(s, chars);
    if text.chars().count() <= chars {
        return text.to_owned();
    }
    let at = text
        .match_indices(", ")
        .map(|(i, _)| i + 1)
        .take_while(|i| text[..*i].chars().count() <= chars)
        .last()
        .or_else(|| text.find(", ").map(|i| i + 1));
    match at {
        Some(i) => format!("{}\n{}", cut(&text[..i]), cut(text[i..].trim_start())),
        None => cut(text),
    }
}

/// Whether a console line starts a ride: from the room it asks once where
/// no trainer is chosen.
pub fn starts_ride(line: &str) -> bool {
    let mut words = line.split_whitespace();
    match words.next() {
        Some("host") => words.next() == Some("start"),
        Some(w) => [
            "ride.switch",
            RIDE_AGAIN,
            super::streamed::OPEN_COMMAND,
            super::places::GO_COMMAND,
            super::where_to_ride::RIDE_COMMAND,
            super::rooms::JOIN_COMMAND,
            super::planned::JOIN_RIDE_COMMAND,
            super::gpx_preview::RIDE_COMMAND,
            super::routes::LIBRARY_COMMAND,
            super::gpx_preview::IMPORTED_COMMAND,
            "join",
            "join.go",
            "join.public",
        ]
        .contains(&w),
        None => false,
    }
}

/// The trainer as the devices say it: one that gives power and is
/// connected, else one that is being connected (a failed try is followed by
/// the next), else `base` – what the app rides with.
pub fn trainer_now(devices: &super::devices::DevicesInfo, base: TrainerNow) -> TrainerNow {
    use super::devices::Link;
    let power = || devices.entries.iter().filter(|e| e.role.delivers_power());
    if let Some(e) = power().find(|e| matches!(e.link, Link::Connected(_))) {
        return TrainerNow::Connected(e.name.clone());
    }
    match power().find(|e| e.link.running()) {
        Some(e) => TrainerNow::Connecting(e.name.clone()),
        None => base,
    }
}

/// The text of the trainer question ([`super::model::Page::NoTrainer`]).
pub fn no_trainer_text(l: &RoomList) -> Vec<String> {
    vec![match &l.trainer {
        TrainerNow::Missing => {
            "No trainer is chosen. Without one the test rider pedals for you.".into()
        }
        TrainerNow::TestRider => "The test rider pedals for you.".into(),
        TrainerNow::Connecting(n) => format!("Connecting to {n}. The ride waits for it."),
        TrainerNow::Connected(n) => format!("{n} is connected."),
    }]
}

/// A ride being loaded while the rider is in the room.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LoadStrip {
    /// What is loaded ("Vaduz – Malbun").
    pub place: String,
    /// What the load does now ("loading roads").
    pub step: String,
    /// How far that step is (0 – 1); `None`: not known, no number is shown.
    pub fraction: Option<f32>,
}

impl LoadStrip {
    /// "Vaduz – Malbun: loading roads, 62 %". Rounded down: 100 % is said
    /// only when the step is done.
    pub fn line(&self) -> String {
        let mut out = match (self.place.is_empty(), self.step.is_empty()) {
            (false, false) => format!("{}: {}", self.place, self.step),
            (false, true) => self.place.clone(),
            (true, _) => self.step.clone(),
        };
        if let Some(f) = self.fraction {
            out.push_str(&format!(", {:.0} %", (f.clamp(0.0, 1.0) * 100.0).floor()));
        }
        out
    }
}

/// The riders of a hosted ride but the host.
pub fn others(mode: RideMode) -> u32 {
    match mode {
        RideMode::Hosting { riders } => riders.saturating_sub(1),
        _ => 0,
    }
}

/// "3 riders will be disconnected."; `None`: the rider hosts nobody.
pub fn disconnected(mode: RideMode) -> Option<String> {
    match others(mode) {
        0 => None,
        1 => Some("1 rider will be disconnected.".into()),
        n => Some(format!("{n} riders will be disconnected.")),
    }
}

/// What becomes of the recording when the ride ends now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Keeping {
    #[default]
    Saved,
    /// Under both limits of the settings ("under 5 min and 1 km",
    /// `KeepRule::limits`): not kept.
    Short(String),
    /// Nothing is recorded (`--record false`, a scripted run).
    Off,
}

impl Keeping {
    /// What the pages that end the ride say.
    pub fn line(&self) -> String {
        match self {
            Self::Saved => "The ride is saved first.".into(),
            Self::Short(limits) => format!("The ride is still short ({limits}): it is not saved."),
            Self::Off => "The ride is not recorded.".into(),
        }
    }
}

/// Why a ride did not start: where the network is the reason, a sentence
/// for riders before the reason as the app has it.
pub fn failed_text(why: &str) -> Vec<String> {
    let low = why.to_ascii_lowercase();
    let network = [
        "connection refused",
        "connection reset",
        "dns error",
        "failed to lookup",
        "timed out",
        "timeout",
        "network is unreachable",
        "http status 5",
        "offline (",
        ": io: ",
    ];
    let mut out = Vec::new();
    if low.contains("http") && network.iter().any(|m| low.contains(m)) {
        out.push(
            "The server with the map does not answer. Check the network, then try again.".into(),
        );
    }
    out.push(why.to_owned());
    out
}

/// The question's text before a hosted ride with others in it ends.
pub fn end_hosted_text(mode: RideMode, keeping: &Keeping) -> Vec<String> {
    let mut out: Vec<String> = disconnected(mode).into_iter().collect();
    out.push("Your server closes with the ride.".into());
    out.push(keeping.line());
    out
}

/// The text of the question before a ride is left for another (`ride`: what
/// is said of that one; spec 3.2.8 stage 9).
pub fn join_opened_text(ride: String, mode: RideMode, keeping: &Keeping) -> Vec<String> {
    let mut out = vec![ride];
    out.extend(end_text(mode, keeping));
    out
}

/// The text of *End ride*: what it does to a shared ride, and to the
/// recording.
pub fn end_text(mode: RideMode, keeping: &Keeping) -> Vec<String> {
    let mut out = shared_text(mode);
    out.push(keeping.line());
    out
}

fn shared_text(mode: RideMode) -> Vec<String> {
    match mode {
        RideMode::Alone => Vec::new(),
        RideMode::Joined | RideMode::Reconnecting => {
            vec!["You leave the shared ride; it goes on without you.".into()]
        }
        RideMode::Hosting { .. } => vec![match disconnected(mode) {
            Some(d) => format!("You host this ride: {d}"),
            None => "You host this ride; nobody has joined it. Your server closes with it.".into(),
        }],
    }
}

/// The ride's numbers for the end card, from its records once a second:
/// distance and time, climb, power, heart rate and cadence – only what the
/// ride has.
pub fn ride_numbers(records: &[Record], units: Units) -> Vec<String> {
    if records.is_empty() {
        return vec!["Nothing was recorded.".into()];
    }
    let s = ocw_fit::Summary::of(records);
    let mut out = vec![format!(
        "{} in {}, {} up",
        units.distance_text(s.distance_m, 1),
        hms(s.elapsed_s),
        units.height_text(s.ascent_m)
    )];
    let (v, unit) = units.speed(ocw_core::mps_to_kmh(s.avg_speed_mps));
    out.push(format!("Average speed {v:.1} {unit}"));
    let pair = |name: &str, avg: Option<f64>, max: Option<f64>, unit: &str| {
        avg.map(|a| match max {
            Some(m) => format!("{name} {a:.0} {unit} on average, {m:.0} {unit} at most"),
            None => format!("{name} {a:.0} {unit} on average"),
        })
    };
    out.extend(pair("Power", s.avg_power_w, s.max_power_w, "W"));
    out.extend(pair(
        "Heart rate",
        s.avg_heart_rate_bpm,
        s.max_heart_rate_bpm,
        "bpm",
    ));
    out.extend(pair("Cadence", s.avg_cadence_rpm, None, "rpm"));
    out
}

/// What the room says about the ride that just ended there.
pub fn saved_note(distance_m: f64, elapsed_s: f64, units: Units) -> String {
    format!(
        "Ride saved: {} in {}",
        units.distance_text(distance_m, 1),
        hms(elapsed_s)
    )
}

/// Notices once per ride that its route is finished (the end card).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FinishWatch {
    /// Something of the route was left before.
    on_route: bool,
    done: bool,
}

impl FinishWatch {
    /// One frame of a ride with `to_go_m` of its route left
    /// (`ClientCore::route_to_go_m`); true once, when nothing is left.
    /// `None` (no route, off it, not there yet) says nothing.
    pub fn step(&mut self, to_go_m: Option<f64>) -> bool {
        match to_go_m {
            Some(m) if m > 0.0 => self.on_route = true,
            Some(_) if self.on_route && !self.done => {
                self.done = true;
                return true;
            }
            _ => {}
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_says_what_loads_and_only_known_numbers() {
        let mut s = LoadStrip {
            place: "Vaduz – Malbun".into(),
            step: "loading roads".into(),
            fraction: Some(0.629),
        };
        assert_eq!(s.line(), "Vaduz – Malbun: loading roads, 62 %");
        s.fraction = Some(0.999);
        assert_eq!(s.line(), "Vaduz – Malbun: loading roads, 99 %");
        s.fraction = None;
        assert_eq!(s.line(), "Vaduz – Malbun: loading roads");
        s.place.clear();
        assert_eq!(s.line(), "loading roads");
    }

    /// Only lines that bring the rider into a ride ask for the trainer.
    #[test]
    fn the_lines_that_start_a_ride_are_known() {
        for l in [
            FIRST_RIDE,
            RIDE_AGAIN,
            AGAIN_ALONE,
            "host start --port 47801",
            "join",
            "join.public",
        ] {
            assert!(starts_ride(l), "{l}");
        }
        // As the rows write them: places and the globe, the rooms, a map, a
        // GPX file, the library's and the rider's own routes.
        use crate::menu::{gpx_preview, places, rooms, routes, streamed};
        let p = places::Place::new("Vaduz", "town", 47.1410, 9.5209);
        for l in [
            places::go_line(&p),
            places::go_line_with(&p, "tuesday"),
            rooms::join_line("tuesday", 47.1, 9.5),
            streamed::open_line_at("https://worlds.example.org/root.json", None),
            gpx_preview::RIDE_COMMAND.to_owned(),
            routes::library_line("hill-loop"),
            gpx_preview::imported_line("my-loop"),
        ] {
            assert!(starts_ride(&l), "{l}");
        }
        for l in ["", "host stop", "workshop open", "devices.scan", "ride.end"] {
            assert!(!starts_ride(l), "{l}");
        }
    }

    /// Every row has a picture and a second line that fits the list.
    #[test]
    fn every_row_says_something_that_fits() {
        let mut l = RoomList {
            rider: "Ada Rider".into(),
            ..RoomList::default()
        };
        let rows = [
            RoomRow::Connect,
            RoomRow::Again,
            RoomRow::Where,
            RoomRow::Rooms,
            RoomRow::Planned,
            RoomRow::Workshop,
            RoomRow::Trainer,
            RoomRow::More,
        ];
        for trainer in [TrainerNow::Missing, TrainerNow::TestRider] {
            for public in [true, false] {
                (l.trainer, l.public) = (trainer.clone(), public);
                for r in rows {
                    let s = r.second(&l);
                    let n = s.chars().count();
                    assert!(
                        n > 0 && n <= ocw_render::menu::LIST_SECOND_CHARS,
                        "{r:?}: {s}"
                    );
                }
            }
        }
        l.trainer = TrainerNow::Connecting("Made-up Trainer".into());
        assert_eq!(RoomRow::Trainer.second(&l), "connecting to Made-up Trainer");
        l.again = Some(Again {
            says: "Vaduz, alone".into(),
            alone: false,
        });
        assert_eq!(RoomRow::Again.second(&l), "Vaduz, alone");
    }

    #[test]
    fn a_long_second_line_goes_on_in_a_second_one() {
        assert_eq!(second_lines("Vaduz, alone", 26), "Vaduz, alone");
        assert_eq!(
            second_lines("Vaduz - Malbun, sweet-spot, alone", 26),
            "Vaduz - Malbun,\nsweet-spot, alone"
        );
        let l = second_lines("A road of a very long name in the valley, alone", 26);
        let lines: Vec<&str> = l.lines().collect();
        assert_eq!(lines[1], "alone");
        assert!(lines[0].chars().count() <= 26, "{l}");
        assert!(second_lines(&"x".repeat(40), 26).chars().count() <= 26);
    }

    /// A trainer of the devices goes before what the app rides with; one
    /// that is only known (idle) does not count, nor does a strap.
    #[test]
    fn the_trainer_is_the_connected_one_then_the_connecting_one() {
        use crate::menu::devices::{DevicesInfo, Entry, Link, Role};
        let entry = |name: &str, role: Role, link: Link| Entry {
            id: name.into(),
            name: name.into(),
            role,
            rssi: None,
            link,
            remembered: true,
            heart_rate: None,
            cadence: None,
            reading: None,
            calibration: None,
            trainer: None,
        };
        let now = |entries: Vec<Entry>| {
            let d = DevicesInfo {
                entries,
                ..DevicesInfo::default()
            };
            trainer_now(&d, TrainerNow::Missing)
        };
        let strap = entry("Strap", Role::HeartRate, Link::Connected("HRM".into()));
        let idle = entry("Old Trainer", Role::Trainer, Link::Idle);
        assert_eq!(now(vec![strap, idle]), TrainerNow::Missing);
        let a = entry("Trainer A", Role::Trainer, Link::Reconnecting);
        let b = entry("Trainer B", Role::Trainer, Link::Connected("FTMS".into()));
        assert_eq!(
            now(vec![a.clone()]),
            TrainerNow::Connecting("Trainer A".into())
        );
        assert_eq!(now(vec![a, b]), TrainerNow::Connected("Trainer B".into()));
    }

    #[test]
    fn a_route_ends_once() {
        let mut w = FinishWatch::default();
        assert!(!w.step(None) && !w.step(Some(0.0)), "never on it");
        assert!(!w.step(Some(12.0)) && !w.step(None));
        assert!(w.step(Some(0.0)));
        assert!(!w.step(Some(0.0)) && !w.step(Some(5.0)) && !w.step(Some(0.0)));
    }

    #[test]
    fn a_host_is_told_how_many_riders_lose_the_ride() {
        let host = |riders| RideMode::Hosting { riders };
        assert_eq!(disconnected(RideMode::Alone), None);
        assert_eq!(disconnected(host(1)), None);
        assert_eq!(
            disconnected(host(2)).as_deref(),
            Some("1 rider will be disconnected.")
        );
        assert_eq!(
            disconnected(host(4)).as_deref(),
            Some("3 riders will be disconnected.")
        );
        let saved = &Keeping::Saved;
        assert_eq!(
            end_text(RideMode::Alone, saved),
            ["The ride is saved first."]
        );
        assert!(end_text(host(4), saved)[0].contains("3 riders"));
        assert!(end_text(host(1), saved)[0].contains("nobody has joined"));
        assert_eq!(
            end_hosted_text(host(4), saved),
            [
                "3 riders will be disconnected.",
                "Your server closes with the ride.",
                "The ride is saved first."
            ]
        );
    }

    /// No page promises to save a ride that is not kept.
    #[test]
    fn the_pages_say_whether_the_ride_is_saved() {
        let short = Keeping::Short("under 5 min and 1 km".into());
        let line = "The ride is still short (under 5 min and 1 km): it is not saved.";
        assert_eq!(end_text(RideMode::Alone, &short), [line]);
        let host = RideMode::Hosting { riders: 2 };
        assert_eq!(end_hosted_text(host, &short).last().unwrap(), line);
        assert_eq!(
            end_text(RideMode::Joined, &Keeping::Off).last().unwrap(),
            "The ride is not recorded."
        );
    }

    #[test]
    fn a_dead_network_is_said_in_plain_words() {
        let e = "Could not load the ride: http://127.0.0.1:9/grid/latest: io: Connection refused (os error 111) (and no version kept here)";
        let t = failed_text(e);
        assert!(t[0].contains("does not answer"), "{t:?}");
        assert_eq!(t[1], e);
        let e = "Could not load the ride: the map's index is damaged";
        assert_eq!(failed_text(e), [e]);
        let e = "UDP port 47801 is in use (os error 98)";
        assert_eq!(failed_text(e), [e]);
    }

    #[test]
    fn the_end_cards_numbers_are_the_rides() {
        let rec = |i: usize, power: Option<f64>| Record {
            elapsed_s: i as f64,
            distance_m: i as f64 * 10.0,
            speed_mps: 10.0,
            power_w: power,
            cadence_rpm: None,
            heart_rate_bpm: None,
            altitude_m: Some(100.0 + i as f64 * 0.1),
            position: None,
        };
        let r: Vec<Record> = (0..=600)
            .map(|i| rec(i, Some(if i == 5 { 400.0 } else { 200.0 })))
            .collect();
        let n = ride_numbers(&r, Units::Metric);
        assert_eq!(n[0], "6.0 km in 10:00, 60 m up", "{n:?}");
        assert_eq!(n[1], "Average speed 36.0 km/h");
        assert_eq!(n[2], "Power 200 W on average, 400 W at most");
        assert_eq!(n.len(), 3, "no heart rate, no cadence: {n:?}");
        assert!(ride_numbers(&r, Units::Imperial)[0].contains("mi"));
        assert_eq!(ride_numbers(&[], Units::Metric), ["Nothing was recorded."]);
        assert_eq!(
            saved_note(6000.0, 600.0, Units::Metric),
            "Ride saved: 6.0 km in 10:00"
        );
    }
}
