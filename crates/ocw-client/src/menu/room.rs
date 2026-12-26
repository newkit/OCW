//! The way between the start room and a ride (spec 3.2.8 stage 2): what the
//! loading strip, *End ride*, the hosted ride's question and the end card
//! say. Bevy-free, the same for both apps; the pages themselves are in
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
