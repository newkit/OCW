//! When the app writes its reports into the page's log (spec 14 Phase 10,
//! 10G *The log's own cost*): what is streamed, held and drawn, and the
//! ride's ticks. Every 2 s they were 80,000 characters a minute – 370 of
//! the 409 KB of the log of an iPhone that died 292 s into a ride
//! (2026-12-26) – and counting every mesh and entity took 8 – 17 ms of a
//! frame on a Quest 3. So a ride writes them seldom and only when they say
//! something new; whoever measures asks for them (`?reports=1`, the
//! console's `reports on`: the browser tests). The page's own signs of
//! life (`ocw-log.js`: time, memory, frames a second) go on every 5 s.

use bevy::prelude::*;
use clap::{Arg, Command};
use ocw_render::console::{ConsoleAppExt, ConsoleCommand, Permission};

/// Asked for: the streaming line and the ticks this often (s).
pub const ASKED_S: f64 = 2.0;
/// Asked for: the lines that count meshes, draws and entities this often
/// (s): 8 – 17 ms of a frame each time on a Quest 3 (2026-12-26), a stutter
/// every 2 s with the others.
pub const COUNTS_ASKED_S: f64 = 10.0;
/// The streaming line at the soonest (s), when something changed …
pub const CHANGED_S: f64 = 10.0;
/// … and at the latest. The lines that count meshes and entities come with
/// it, never sooner.
pub const STILL_S: f64 = 60.0;
/// The ride's ticks: every [`ASKED_S`] in a session's first seconds …
pub const TICKS_START_S: f64 = 6.0;
/// … then this often.
pub const TICKS_S: f64 = 30.0;
/// The groups the counting lines name.
pub const GROUPS: usize = 8;

/// What the streaming line would say new: the tiles loaded and dropped,
/// and the memory in steps of 16 MB.
pub type State = [u64; 4];

/// [`State`] of the tiles and the bytes held.
pub fn state(loaded: u64, dropped: u64, heap: u64, gpu: u64) -> State {
    [loaded, dropped, heap >> 24, gpu >> 24]
}

/// Which report lines are due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Due {
    /// The streaming line alone.
    Line,
    /// Also the lines that count meshes, draws and entities.
    Counts,
}

/// The reports' clock.
#[derive(Resource, Debug, Clone, Default)]
pub struct Reports {
    /// Somebody asked for them: every [`ASKED_S`].
    pub asked: bool,
    line: Option<(f64, State)>,
    counts_s: Option<f64>,
    /// The session's first tick line, the last one and its count.
    ticks: Option<(f64, f64, u64)>,
}

impl Reports {
    pub fn new(asked: bool) -> Self {
        Self { asked, ..default() }
    }

    /// The streaming lines due at `now`.
    pub fn stream(&mut self, now: f64, state: State) -> Option<Due> {
        let since = |t: Option<f64>| t.map_or(f64::INFINITY, |t| now - t);
        let last = since(self.line.map(|l| l.0));
        let changed = self.line.is_none_or(|l| l.1 != state);
        let due = if self.asked {
            last >= ASKED_S
        } else {
            last >= STILL_S || (changed && last >= CHANGED_S)
        };
        if !due {
            return None;
        }
        self.line = Some((now, state));
        let pace = if self.asked { COUNTS_ASKED_S } else { STILL_S };
        if since(self.counts_s) >= pace {
            self.counts_s = Some(now);
            return Some(Due::Counts);
        }
        Some(Due::Line)
    }

    /// Whether the line of the ride's `count` (ticks, snapshots) is due. A
    /// count that went back is a new session.
    pub fn ticks(&mut self, now: f64, count: u64) -> bool {
        let (first, last) = match self.ticks {
            Some((first, last, n)) if count >= n => (first, Some(last)),
            _ => (now, None),
        };
        let pace = if self.asked || now - first < TICKS_START_S {
            ASKED_S
        } else {
            TICKS_S
        };
        let due = last.is_none_or(|l| now - l >= pace);
        self.ticks = Some((first, if due { now } else { last.unwrap_or(now) }, count));
        due
    }

    /// The groups the counting lines name (`all` when asked for).
    pub fn groups(&self, all: usize) -> usize {
        if self.asked { all } else { GROUPS }
    }
}

/// The console's `reports`.
pub struct ReportsPlugin;

impl Plugin for ReportsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Reports>();
        app.console_command(ConsoleCommand::new(
            Permission::User,
            Command::new("reports")
                .about("The app's reports in the page's log (streaming, meshes, draws, entities): on = every 2 s, the counts every 10 s; off = seldom")
                .arg(Arg::new("what").value_parser(["on", "off"])),
            |world, m| {
                let mut r = world.resource_mut::<Reports>();
                if let Some(w) = m.get_one::<String>("what") {
                    r.asked = w == "on";
                }
                Ok(if r.asked {
                    "reports in the page's log: every 2 s".into()
                } else {
                    "reports in the page's log: seldom".into()
                })
            },
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (streaming lines, counting lines) of a minute at 60 frames a second.
    fn minute(r: &mut Reports, from: f64, state: impl Fn(f64) -> State) -> (u32, u32) {
        let (mut lines, mut counts) = (0, 0);
        for f in 0..3600 {
            let now = from + f64::from(f) / 60.0;
            if let Some(d) = r.stream(now, state(now)) {
                lines += 1;
                counts += u32::from(d == Due::Counts);
            }
        }
        (lines, counts)
    }

    /// The iPhone's ride of 2026-12-26: 150 groups of lines in five
    /// minutes. Riding on without anything new writes one a minute.
    #[test]
    fn a_ride_reports_seldom() {
        let mut r = Reports::default();
        let still = |_: f64| state(42, 33, 254 << 20, 50 << 20);
        assert_eq!(minute(&mut r, 5.0, still), (1, 1));
        assert_eq!(minute(&mut r, 65.0, still), (1, 1));
        // Something new every frame: every 10 s, the counts not more often.
        let mut r = Reports::default();
        let new = |t: f64| state((t * 60.0) as u64, 0, 0, 0);
        let (lines, counts) = minute(&mut r, 5.0, new);
        assert!((5..=6).contains(&lines), "{lines}");
        assert_eq!(counts, 1);
    }

    #[test]
    fn asked_for_the_line_comes_every_two_seconds_and_the_counts_every_ten() {
        let mut r = Reports::new(true);
        let (lines, counts) = minute(&mut r, 5.0, |_| state(1, 0, 0, 0));
        assert!((29..=30).contains(&lines), "{lines}");
        assert_eq!(counts, 6);
        assert_eq!(r.groups(24), 24);
        assert_eq!(Reports::default().groups(24), GROUPS);
    }

    /// The browser tests wait for a session's first ticks: they come in its
    /// first seconds, also for the next session.
    #[test]
    fn a_sessions_first_ticks_come_soon_then_seldom() {
        let mut r = Reports::default();
        let mut at = Vec::new();
        for f in 0..100 * 60 {
            let now = 10.0 + f64::from(f) / 60.0;
            if r.ticks(now, u64::from(f as u32) + 1) {
                at.push(now.round());
            }
        }
        assert_eq!(at, [10.0, 12.0, 14.0, 44.0, 74.0, 104.0]);
        assert!(r.ticks(110.5, 1), "a new session");
        assert!(!r.ticks(111.0, 20));
        assert!(r.ticks(112.6, 80));
    }
}
