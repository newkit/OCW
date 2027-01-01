//! Events (spec §2.3): group rides, races and time trials, decided by the
//! server (spec §6.1).
//!
//! An [`Event`] is a pure state machine over server ticks:
//! `Scheduled → Countdown → Running → Finished`. The session
//! ([`crate::Session`]) holds the field at the start line during the
//! countdown and feeds the riders' distances in every tick; the event
//! decides the start, who finished when (the crossing time interpolated
//! within the tick), DNFs and the ranking ([`Event::standings`]).
//!
//! The ghost of a time trial is not part of the server's event: it is the
//! rider's own best previous effort, recorded and replayed on the client as
//! a distance-over-time trace ([`GhostTrace`]).

use ocw_core::{RiderId, SIM_DT};

/// Length of the countdown before an event started on demand (s): "5" …
/// "1", then "Gooo!" (a scheduled event's start pen is longer, spec 6.2
/// *Start pen*).
pub const COUNTDOWN_S: f64 = 5.0;
/// Ticks of the countdown.
pub const COUNTDOWN_TICKS: u64 = (COUNTDOWN_S / SIM_DT) as u64;
/// A scheduled event's start pen (spec 6.2 *Start pen*): opened by
/// default this long before GO (s) …
pub const DEFAULT_PEN_S: u32 = 120;
/// … and at most this long (s); 0 = no pen (the [`COUNTDOWN_S`] only).
pub const MAX_PEN_S: u32 = 900;
/// A scheduled group ride's length (spec 6.2 *Rooms*, Q2): 10 to 600
/// minutes (s).
pub const MIN_GROUP_DURATION_S: u32 = 600;
pub const MAX_GROUP_DURATION_S: u32 = 36_000;

/// The start's announcements (spec 6.2 *Start pen*): written on the HUD
/// and spoken – 3:00 and 2:00 to go, "One minute – get ready, everybody"
/// at 1:00, then "10", "9" … "1" and "Gooo!" at GO.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartCall {
    ThreeMinutes,
    TwoMinutes,
    OneMinute,
    /// 10 … 1.
    Count(u8),
    Go,
}

/// The minute calls stay on the HUD this long (s).
pub const MINUTE_CALL_SHOW_S: f64 = 4.0;
/// "Gooo!" stays on the HUD this long after GO (s).
pub const GO_CALL_SHOW_S: f64 = 1.5;

impl StartCall {
    /// Every call, in the order of a start.
    pub const ALL: [StartCall; 14] = [
        StartCall::ThreeMinutes,
        StartCall::TwoMinutes,
        StartCall::OneMinute,
        StartCall::Count(10),
        StartCall::Count(9),
        StartCall::Count(8),
        StartCall::Count(7),
        StartCall::Count(6),
        StartCall::Count(5),
        StartCall::Count(4),
        StartCall::Count(3),
        StartCall::Count(2),
        StartCall::Count(1),
        StartCall::Go,
    ];

    /// The call on the HUD `remaining_s` before GO (negative after it):
    /// a minute call for [`MINUTE_CALL_SHOW_S`] from its minute, each
    /// number of the last 10 s for its second, "Gooo!" for
    /// [`GO_CALL_SHOW_S`] after GO; `None` in between.
    pub fn at(remaining_s: f64) -> Option<StartCall> {
        let r = remaining_s;
        for (at, call) in [
            (180.0, StartCall::ThreeMinutes),
            (120.0, StartCall::TwoMinutes),
            (60.0, StartCall::OneMinute),
        ] {
            if r <= at && r > at - MINUTE_CALL_SHOW_S {
                return Some(call);
            }
        }
        if r > 0.0 && r <= 10.0 {
            return Some(StartCall::Count(r.ceil().clamp(1.0, 10.0) as u8));
        }
        (r <= 0.0 && r > -GO_CALL_SHOW_S).then_some(StartCall::Go)
    }

    /// The seconds before GO at which the call is made.
    pub fn remaining_s(self) -> f64 {
        match self {
            StartCall::ThreeMinutes => 180.0,
            StartCall::TwoMinutes => 120.0,
            StartCall::OneMinute => 60.0,
            StartCall::Count(n) => f64::from(n),
            StartCall::Go => 0.0,
        }
    }

    /// The HUD's text.
    pub fn text(self) -> String {
        match self {
            StartCall::ThreeMinutes => "3 minutes to the start".into(),
            StartCall::TwoMinutes => "2 minutes to the start".into(),
            StartCall::OneMinute => "One minute - get ready, everybody".into(),
            StartCall::Count(n) => n.to_string(),
            StartCall::Go => "Gooo!".into(),
        }
    }

    /// The announcer clip's name ("count-10", "go").
    pub fn clip(self) -> String {
        match self {
            StartCall::ThreeMinutes => "three-minutes".into(),
            StartCall::TwoMinutes => "two-minutes".into(),
            StartCall::OneMinute => "one-minute".into(),
            StartCall::Count(n) => format!("count-{n}"),
            StartCall::Go => "go".into(),
        }
    }
}

/// The start's announcer (spec 6.2 *Start pen*): a female or a male voice,
/// drawn 50 / 50 per event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Announcer {
    #[default]
    Female,
    Male,
}

impl Announcer {
    /// The voice for an event's seed: the same seed always the same voice,
    /// half of all seeds each (a SplitMix64 bit). A room's scheduled event
    /// is seeded by its room and start ([`announcer_seed`]), any other
    /// event by its id; the server sends it, so every rider hears the same.
    pub fn for_seed(seed: u64) -> Self {
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        if z & 1 == 0 { Self::Female } else { Self::Male }
    }

    /// "female", "male": the clips' folder.
    pub fn name(self) -> &'static str {
        match self {
            Self::Female => "female",
            Self::Male => "male",
        }
    }
}

/// The announcer seed of a room's scheduled event: its room id and GO
/// (FNV-1a), so the same event always gets the same voice.
pub fn announcer_seed(room: &str, start_unix_s: i64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in room.bytes().chain(start_unix_s.to_le_bytes()) {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}
/// After the first finisher, the others have this long (s), or
/// [`DNF_GRACE_SHARE`] of the winner's time if that is longer, before
/// they are DNF.
pub const DNF_GRACE_MIN_S: f64 = 120.0;
pub const DNF_GRACE_SHARE: f64 = 0.25;
/// Default race / time-trial length on routes that end (m).
pub const DEFAULT_LENGTH_M: f64 = 5000.0;
/// Shortest event (m).
pub const MIN_LENGTH_M: f64 = 100.0;
/// Default group-ride pace (W): 2 W/kg for the default 75 kg rider.
pub const DEFAULT_GROUP_W: f64 = 150.0;
/// Group ride: bots ride within ± this share of the target power.
pub const GROUP_BAND: f64 = 0.1;
/// Group ride: power change per metre away from the group (share of the
/// target): a bot 10 m ahead eases off by 25 %.
pub const GROUP_REGROUP_PER_M: f64 = 0.025;

/// What kind of event, with its parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EventKind {
    /// Bots hold `target_w` (within [`GROUP_BAND`]) and regroup; no
    /// ranking, no finish.
    GroupRide { target_w: f64 },
    /// Everyone from the start formation to the finish `length_m` after the
    /// start line (`laps` of a loop, if given that way); ranked by finish
    /// time.
    Race { length_m: f64, laps: Option<u32> },
    /// One rider alone (no drafting) to the finish; the ghost is the
    /// client's.
    TimeTrial { length_m: f64, laps: Option<u32> },
}

impl EventKind {
    /// Distance from the start line to the finish (none for group rides).
    pub fn length_m(&self) -> Option<f64> {
        match *self {
            Self::GroupRide { .. } => None,
            Self::Race { length_m, .. } | Self::TimeTrial { length_m, .. } => Some(length_m),
        }
    }

    pub fn laps(&self) -> Option<u32> {
        match *self {
            Self::GroupRide { .. } => None,
            Self::Race { laps, .. } | Self::TimeTrial { laps, .. } => laps,
        }
    }

    /// Short name: "group ride", "race", "time trial".
    pub fn name(&self) -> &'static str {
        match self {
            Self::GroupRide { .. } => "group ride",
            Self::Race { .. } => "race",
            Self::TimeTrial { .. } => "time trial",
        }
    }

    /// Whether drafting is on (off in a time trial).
    pub fn drafting(&self) -> bool {
        !matches!(self, Self::TimeTrial { .. })
    }
}

/// An event as requested (console `event race --laps 2`, a schedule): the
/// session turns it into an [`EventKind`] for its course
/// ([`resolve_length`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EventSpec {
    GroupRide {
        target_w: Option<f64>,
    },
    Race {
        laps: Option<u32>,
        length_m: Option<f64>,
    },
    TimeTrial {
        laps: Option<u32>,
        length_m: Option<f64>,
    },
}

/// The finish of a race or time trial on a course `course_m` long (a loop,
/// or a route that ends) with the start line at `start_line_m`: `laps`
/// (loops only), or `length_m`, or by default one lap of a loop / up to
/// [`DEFAULT_LENGTH_M`] of a route that ends. Returns (length, laps).
pub fn resolve_length(
    laps: Option<u32>,
    length_m: Option<f64>,
    course_m: f64,
    is_loop: bool,
    start_line_m: f64,
) -> Result<(f64, Option<u32>), String> {
    let room = if is_loop {
        f64::INFINITY
    } else {
        course_m - start_line_m
    };
    let (length, laps) = match (laps, length_m) {
        (Some(_), Some(_)) => return Err("give either laps or a distance, not both".into()),
        (Some(_), None) if !is_loop => {
            return Err("laps need a loop; this route ends: give a distance (--km)".into());
        }
        (Some(0), None) => return Err("at least one lap".into()),
        (Some(n), None) => (f64::from(n) * course_m, Some(n)),
        (None, Some(l)) => (l, None),
        (None, None) if is_loop => (course_m, Some(1)),
        (None, None) => (DEFAULT_LENGTH_M.min(room), None),
    };
    if length.is_nan() || length < MIN_LENGTH_M {
        return Err(format!("too short: at least {MIN_LENGTH_M:.0} m"));
    }
    if length > room + 1e-6 {
        return Err(format!(
            "the route ends {:.2} km after the start line",
            room.max(0.0) / 1000.0
        ));
    }
    Ok((length, laps))
}

/// Where an event is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Phase {
    /// Announced; the countdown starts at `countdown_tick`.
    Scheduled,
    /// The field waits at the start line; GO at `go_tick`.
    Countdown,
    Running,
    /// Everyone finished or is DNF (races and time trials only).
    Finished,
}

/// One rider in an event.
#[derive(Debug, Clone, PartialEq)]
pub struct Entrant {
    pub id: RiderId,
    pub name: String,
    /// Seconds from GO to crossing the finish line.
    pub finish_s: Option<f64>,
    /// Did not finish (left the session, over the time limit, abandoned).
    pub dnf: bool,
    /// Why (spec §14 Phase 12 K6: the results say it).
    pub dnf_reason: Option<DnfReason>,
    /// Distance ridden from the start line while the event ran (m; kept
    /// when the rider leaves: a group ride's result, spec 6.2 Q2).
    pub ridden_m: f64,
}

/// Why an entrant did not finish (spec §14 Phase 12 K6, the DNF rules).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DnfReason {
    /// Left the session.
    Left,
    /// Over the time limit after the winner.
    TimeLimit,
    /// Badly injured, with the organiser's rule "DNF when badly injured".
    Injured,
    /// The bike broken and no neutral service in the event.
    BikeBroken,
}

impl DnfReason {
    /// "over the time limit" – the results' "DNF (…)".
    pub fn label(self) -> &'static str {
        match self {
            Self::Left => "left",
            Self::TimeLimit => "over the time limit",
            Self::Injured => "badly injured",
            Self::BikeBroken => "bike broken",
        }
    }
}

/// The organiser's time limit after the winner (s): at least this, at
/// most [`MAX_TIME_LIMIT_S`].
pub const MIN_TIME_LIMIT_S: f64 = 30.0;
pub const MAX_TIME_LIMIT_S: f64 = 7200.0;

/// The organiser's rules of an event (spec §14 Phase 12 K6), as requested:
/// every field `None` = the default (by the event's kind, or the session's
/// switch). Riders cannot change them until the event is over.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rules {
    /// The collision model (group rides soft, races full, Q2).
    pub collisions: Option<crate::collide::Mode>,
    /// The race mode ([`crate::build::PhysicsMode::for_event`]).
    pub physics: Option<crate::build::PhysicsMode>,
    /// The weather affects the physics (off).
    pub weather_physics: Option<bool>,
    /// Damage on / off, DNF when badly injured, the neutral service.
    pub damage: Option<crate::damage::Rules>,
    /// The riding aids (the "last moment" warning, the proximity arrow and
    /// bell) allowed: by default yes, races too (Phase 12 Q8).
    pub aids: Option<bool>,
    /// Only an explicit organiser opt-in permits wild riding during this event.
    pub allow_wild: bool,
    /// Chaotic bots (Q3; the session's switch).
    pub chaotic_bots: Option<bool>,
    /// The time limit after the winner (s; [`DNF_GRACE_MIN_S`] or
    /// [`DNF_GRACE_SHARE`] of the winner's time).
    pub time_limit_s: Option<f64>,
    /// A group ride's length from GO (s; spec 6.2 *Rooms*, Q2): then it is
    /// finished. `None`: it runs until it is cancelled.
    pub duration_s: Option<f64>,
    /// A start pen before GO (s, up to [`MAX_PEN_S`]; spec 6.2 *Start
    /// pen*): the countdown's length for an event started on demand
    /// (`event … --pen`). `None` or under [`COUNTDOWN_S`]: the 5 s.
    pub pen_s: Option<f64>,
}

/// A rider's place in the standings.
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    pub id: RiderId,
    pub name: String,
    /// 1-based.
    pub position: u32,
    /// Distance past the start line (m; negative behind it).
    pub progress_m: f64,
    pub finish_s: Option<f64>,
    pub dnf: bool,
    /// Why not finished (`None`: finished, still riding, or not known).
    pub dnf_reason: Option<DnfReason>,
    /// Time to the rider ranked one place ahead (s): the difference of the
    /// finish times, or for riders still riding the gap in metres at their
    /// speed. `None` for the leader and DNFs.
    pub gap_ahead_s: Option<f64>,
}

/// Something that happened in a tick, for broadcasting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum EventChange {
    Phase(Phase),
    Finished { id: RiderId, time_s: f64 },
    Dnf(RiderId),
}

/// A rider's distance before and after this tick.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub id: RiderId,
    pub before_m: f64,
    pub after_m: f64,
    pub speed: f64,
}

/// One event of a session.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub id: u32,
    pub kind: EventKind,
    pub phase: Phase,
    pub countdown_tick: u64,
    pub go_tick: u64,
    pub finished_tick: Option<u64>,
    /// Distance (along the course) of the start line; the finish is
    /// `kind.length_m()` after it.
    pub start_line_m: f64,
    pub entrants: Vec<Entrant>,
    /// The organiser's collision rule for this event (spec §14 Phase 12A;
    /// `None`: by its kind – group rides soft bumps only, races the full
    /// model, Q2).
    pub collisions: Option<crate::collide::Mode>,
    /// Whose physics count (spec §14 Phase 4, 4G): the organiser's choice,
    /// by default *Profile* for races and group rides, *Open* for a time
    /// trial ([`crate::build::PhysicsMode::for_event`]).
    pub physics: crate::build::PhysicsMode,
    /// The organiser's rule: the weather affects the physics during the
    /// event (spec §14 Phase 9, Q4: off unless enabled).
    pub weather_physics: bool,
    /// The organiser's damage rules (spec §14 Phase 12E, 12G): damage on
    /// or off for the event, DNF when badly injured, neutral service.
    pub damage: crate::damage::Rules,
    /// The organiser's rule on the riding aids (spec §14 Phase 12 K6,
    /// 12D; `None`: by its kind, [`Event::aids_allowed`]).
    pub aids: Option<bool>,
    /// Only an explicit organiser opt-in permits wild riding during this event.
    pub allow_wild: bool,
    /// The organiser's chaotic bots (Q3; `None`: the session's switch).
    pub chaotic_bots: Option<bool>,
    /// The organiser's time limit after the winner (s; `None`: the
    /// default rule, [`Event::time_limit_s`]).
    pub time_limit_s: Option<f64>,
    /// A group ride's length from GO (s; spec 6.2 Q2; `None`: no end).
    pub duration_s: Option<f64>,
}

impl Event {
    /// An event whose countdown starts at `countdown_tick` (now, for an
    /// event started on demand).
    pub fn new(
        id: u32,
        kind: EventKind,
        countdown_tick: u64,
        start_line_m: f64,
        entrants: Vec<(RiderId, String)>,
    ) -> Self {
        Self::with_countdown(
            id,
            kind,
            countdown_tick,
            COUNTDOWN_TICKS,
            start_line_m,
            entrants,
        )
    }

    /// An event whose countdown lasts `countdown_ticks` (a scheduled
    /// event's start pen, spec 6.2 *Start pen*: GO at its start time).
    pub fn with_countdown(
        id: u32,
        kind: EventKind,
        countdown_tick: u64,
        countdown_ticks: u64,
        start_line_m: f64,
        entrants: Vec<(RiderId, String)>,
    ) -> Self {
        Self {
            id,
            kind,
            phase: Phase::Scheduled,
            countdown_tick,
            go_tick: countdown_tick + countdown_ticks.max(1),
            finished_tick: None,
            collisions: None,
            physics: crate::build::PhysicsMode::for_event(&kind),
            weather_physics: false,
            damage: crate::damage::Rules::default(),
            aids: None,
            allow_wild: false,
            chaotic_bots: None,
            time_limit_s: None,
            duration_s: None,
            start_line_m,
            entrants: entrants
                .into_iter()
                .map(|(id, name)| Entrant {
                    id,
                    name,
                    finish_s: None,
                    dnf: false,
                    dnf_reason: None,
                    ridden_m: 0.0,
                })
                .collect(),
        }
    }

    /// A rider joining while the field is held (spec 6.2 *Start pen*):
    /// added to the field behind everyone there (first come, first
    /// served). False once it runs, or if already in it.
    pub fn join(&mut self, id: RiderId, name: String) -> bool {
        if !self.holds() || self.entrant(id).is_some() {
            return false;
        }
        self.entrants.push(Entrant {
            id,
            name,
            finish_s: None,
            dnf: false,
            dnf_reason: None,
            ridden_m: 0.0,
        });
        true
    }

    /// Whether riders are held at the start line (before GO).
    pub fn holds(&self) -> bool {
        self.phase < Phase::Running
    }

    /// Seconds since GO at `tick` (negative before).
    pub fn race_time_s(&self, tick: u64) -> f64 {
        (tick as f64 - self.go_tick as f64) * SIM_DT
    }

    pub fn entrant(&self, id: RiderId) -> Option<&Entrant> {
        self.entrants.iter().find(|e| e.id == id)
    }

    /// An entrant abandons (spec §14 Phase 12E: badly injured with the
    /// organiser's rule, a broken bike without neutral service): DNF.
    /// False if not riding in it (unknown, finished, already DNF).
    pub fn abandon(&mut self, id: RiderId, reason: DnfReason) -> bool {
        match self.entrants.iter_mut().find(|e| e.id == id) {
            Some(e) if e.finish_s.is_none() && !e.dnf && self.phase != Phase::Finished => {
                e.dnf = true;
                e.dnf_reason = Some(reason);
                true
            }
            _ => false,
        }
    }

    /// Puts the organiser's rules in force (spec §14 Phase 12 K6); the
    /// time limit within [`MIN_TIME_LIMIT_S`] … [`MAX_TIME_LIMIT_S`].
    pub fn set_rules(&mut self, r: &Rules) {
        self.collisions = r.collisions;
        if let Some(p) = r.physics {
            self.physics = p;
        }
        self.weather_physics = r.weather_physics.unwrap_or(false);
        self.damage = r.damage.unwrap_or_default();
        self.aids = r.aids;
        self.allow_wild = r.allow_wild;
        self.chaotic_bots = r.chaotic_bots;
        self.time_limit_s = r
            .time_limit_s
            .filter(|t| t.is_finite())
            .map(|t| t.clamp(MIN_TIME_LIMIT_S, MAX_TIME_LIMIT_S));
        // Only a group ride has a duration (spec 6.2 Q2).
        self.duration_s = r
            .duration_s
            .filter(|d| d.is_finite() && matches!(self.kind, EventKind::GroupRide { .. }))
            .map(|d| {
                d.clamp(
                    f64::from(MIN_GROUP_DURATION_S),
                    f64::from(MAX_GROUP_DURATION_S),
                )
            });
    }

    /// Whether the riding aids are allowed: the organiser's rule, by
    /// default **allowed in every event, races too** (decided by the user
    /// 2026-11-15, spec §14 Phase 12 Q8: "allow the aids in all races for
    /// now"; before: off in races unless allowed); an organiser may still
    /// forbid them (`Rules::aids = Some(false)`).
    pub fn aids_allowed(&self) -> bool {
        self.aids.unwrap_or(true)
    }

    /// The time limit after a winner who took `winner_s` (s): the
    /// organiser's, else [`DNF_GRACE_MIN_S`] or [`DNF_GRACE_SHARE`] of the
    /// winner's time, whichever is longer.
    pub fn time_limit_s(&self, winner_s: f64) -> f64 {
        self.time_limit_s
            .unwrap_or_else(|| DNF_GRACE_MIN_S.max(DNF_GRACE_SHARE * winner_s))
    }

    /// Advances to `tick` (the session's tick after stepping) with the
    /// riders' distances before and after it; riders missing from
    /// `riders` left the session (DNF).
    pub fn update(&mut self, tick: u64, riders: &[Progress]) -> Vec<EventChange> {
        let mut out = Vec::new();
        if self.phase == Phase::Scheduled && tick >= self.countdown_tick {
            self.phase = Phase::Countdown;
            out.push(EventChange::Phase(Phase::Countdown));
        }
        if self.phase == Phase::Countdown && tick >= self.go_tick {
            self.phase = Phase::Running;
            out.push(EventChange::Phase(Phase::Running));
            return out;
        }
        if self.phase != Phase::Running {
            return out;
        }
        // The distance each entrant has ridden (kept when one leaves).
        for e in &mut self.entrants {
            if let Some(p) = riders.iter().find(|p| p.id == e.id) {
                e.ridden_m = (p.after_m - self.start_line_m).max(0.0);
            }
        }
        let Some(length) = self.kind.length_m() else {
            // A group ride with a duration ends at it (spec 6.2 Q2): who
            // left before is out of it ("left"), the rest finished.
            if let Some(d) = self.duration_s
                && self.race_time_s(tick) >= d
            {
                for e in &mut self.entrants {
                    if !riders.iter().any(|p| p.id == e.id) && !e.dnf {
                        e.dnf = true;
                        e.dnf_reason = Some(DnfReason::Left);
                    }
                }
                self.phase = Phase::Finished;
                self.finished_tick = Some(tick);
                out.push(EventChange::Phase(Phase::Finished));
            }
            return out;
        };
        let finish = self.start_line_m + length;
        for e in &mut self.entrants {
            if e.finish_s.is_some() || e.dnf {
                continue;
            }
            match riders.iter().find(|p| p.id == e.id) {
                None => {
                    e.dnf = true;
                    e.dnf_reason = Some(DnfReason::Left);
                    out.push(EventChange::Dnf(e.id));
                }
                Some(p) if p.after_m >= finish => {
                    // Where in the tick the line was crossed.
                    let step = p.after_m - p.before_m;
                    let frac = if step > 1e-9 {
                        ((finish - p.before_m) / step).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let t = (tick as f64 - 1.0 + frac - self.go_tick as f64) * SIM_DT;
                    let t = t.max(0.0);
                    e.finish_s = Some(t);
                    out.push(EventChange::Finished {
                        id: e.id,
                        time_s: t,
                    });
                }
                Some(_) => {}
            }
        }
        // The time limit after the first finisher.
        if let Some(winner) = self
            .entrants
            .iter()
            .filter_map(|e| e.finish_s)
            .min_by(f64::total_cmp)
        {
            let limit = winner + self.time_limit_s(winner);
            if self.race_time_s(tick) > limit {
                for e in &mut self.entrants {
                    if e.finish_s.is_none() && !e.dnf {
                        e.dnf = true;
                        e.dnf_reason = Some(DnfReason::TimeLimit);
                        out.push(EventChange::Dnf(e.id));
                    }
                }
            }
        }
        if self.entrants.iter().all(|e| e.finish_s.is_some() || e.dnf) {
            self.phase = Phase::Finished;
            self.finished_tick = Some(tick);
            out.push(EventChange::Phase(Phase::Finished));
        }
        out
    }

    /// The ranking: finishers by time, then riders still riding by how far
    /// they are, then DNFs. `riders`: (id, distance, speed) now.
    pub fn standings(&self, riders: &[(RiderId, f64, f64)]) -> Vec<Standing> {
        let at = |id: RiderId| riders.iter().find(|r| r.0 == id).map(|r| (r.1, r.2));
        let mut rows: Vec<Standing> = self
            .entrants
            .iter()
            .map(|e| {
                let progress = match (e.finish_s, self.kind.length_m(), at(e.id)) {
                    (Some(_), Some(l), _) => l,
                    // A finished group ride, or a rider who left: the
                    // distance ridden in the event (spec 6.2 Q2).
                    (_, None, _) if self.phase == Phase::Finished => e.ridden_m,
                    (_, _, None) => e.ridden_m,
                    (_, _, Some((d, _))) => d - self.start_line_m,
                };
                Standing {
                    id: e.id,
                    name: e.name.clone(),
                    position: 0,
                    progress_m: progress,
                    finish_s: e.finish_s,
                    dnf: e.dnf,
                    dnf_reason: e.dnf_reason,
                    gap_ahead_s: None,
                }
            })
            .collect();
        let class = |s: &Standing| match (s.finish_s, s.dnf) {
            (Some(_), _) => 0,
            (None, false) => 1,
            (None, true) => 2,
        };
        rows.sort_by(|a, b| {
            class(a)
                .cmp(&class(b))
                .then_with(|| match (a.finish_s, b.finish_s) {
                    (Some(x), Some(y)) => x.total_cmp(&y),
                    _ => b.progress_m.total_cmp(&a.progress_m),
                })
        });
        for i in 0..rows.len() {
            rows[i].position = i as u32 + 1;
            if i == 0 || rows[i].dnf {
                continue;
            }
            let (ahead, me) = (&rows[i - 1], &rows[i]);
            rows[i].gap_ahead_s = match (ahead.finish_s, me.finish_s) {
                (Some(a), Some(m)) => Some(m - a),
                _ => {
                    let speed = at(me.id).map_or(0.0, |r| r.1).max(1.0);
                    Some(((ahead.progress_m - me.progress_m).max(0.0)) / speed)
                }
            };
        }
        rows
    }
}

/// Group ride: a bot's power. `base_w` is the target, `personal` the bot's
/// own factor within ±[`GROUP_BAND`] (so the group is not in lockstep),
/// `ahead_m` how far the bot is ahead of the group's anchor (negative:
/// behind). Bots ahead ease off, bots behind push, so the group stays
/// together; between half and 1.6 times the target.
pub fn group_power_w(target_w: f64, personal: f64, ahead_m: f64) -> f64 {
    let p = personal.clamp(-GROUP_BAND, GROUP_BAND);
    let regroup = (-GROUP_REGROUP_PER_M * ahead_m).clamp(-0.5, 0.6);
    target_w * (1.0 + p + regroup)
}

/// Group ride: the point the bots regroup around. With client riders it
/// lies halfway between the bots' mean and the clients' (the group waits
/// for the riders, the riders do not have to chase it alone); without, at
/// the bots' mean.
pub fn group_anchor(bots: &[f64], clients: &[f64]) -> Option<f64> {
    let mean = |v: &[f64]| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    match (mean(bots), mean(clients)) {
        (Some(b), Some(c)) => Some(0.5 * (b + c)),
        (b, c) => b.or(c),
    }
}

/// A rider's effort as distance over time (from GO), for the ghost of a
/// time trial: samples `(t_s, progress_m)`, both increasing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct GhostTrace {
    samples: Vec<(f64, f64)>,
}

/// Sample interval of a ghost trace (s).
pub const GHOST_SAMPLE_S: f64 = 0.5;

impl GhostTrace {
    /// A trace from samples; out-of-order ones (time or distance going
    /// back) are dropped.
    pub fn from_samples(samples: impl IntoIterator<Item = (f64, f64)>) -> Self {
        let mut t = Self::default();
        for (time, d) in samples {
            t.push(time, d);
        }
        t
    }

    /// Adds a sample if it is newer and not behind the last one.
    pub fn push(&mut self, t_s: f64, progress_m: f64) {
        if !(t_s.is_finite() && progress_m.is_finite()) {
            return;
        }
        if let Some(&(lt, ld)) = self.samples.last()
            && (t_s <= lt || progress_m < ld)
        {
            return;
        }
        self.samples.push((t_s, progress_m));
    }

    pub fn samples(&self) -> &[(f64, f64)] {
        &self.samples
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// Time of the last sample (the finish time of a complete trace).
    pub fn duration_s(&self) -> f64 {
        self.samples.last().map_or(0.0, |s| s.0)
    }

    /// Distance of the last sample.
    pub fn length_m(&self) -> f64 {
        self.samples.last().map_or(0.0, |s| s.1)
    }

    /// Progress at `t_s` (linear between samples; 0 before the first, the
    /// end after the last: the ghost waits at the finish).
    pub fn distance_at(&self, t_s: f64) -> f64 {
        let s = &self.samples;
        let Some(&(t0, d0)) = s.first() else {
            return 0.0;
        };
        if t_s <= t0 {
            return if t_s < 0.0 {
                0.0
            } else {
                d0 * (t_s / t0.max(1e-9)).min(1.0)
            };
        }
        let i = s.partition_point(|p| p.0 <= t_s);
        if i >= s.len() {
            return self.length_m();
        }
        let (a, b) = (s[i - 1], s[i]);
        a.1 + (b.1 - a.1) * (t_s - a.0) / (b.0 - a.0)
    }

    /// When the trace reached `progress_m` (linear; `None` beyond its end).
    pub fn time_at(&self, progress_m: f64) -> Option<f64> {
        let s = &self.samples;
        let &(t0, d0) = s.first()?;
        if progress_m <= d0 {
            return Some(if d0 > 1e-9 {
                t0 * (progress_m.max(0.0) / d0)
            } else {
                t0
            });
        }
        let i = s.partition_point(|p| p.1 < progress_m);
        if i >= s.len() {
            return None;
        }
        let (a, b) = (s[i - 1], s[i]);
        let span = b.1 - a.1;
        Some(if span > 1e-9 {
            a.0 + (b.0 - a.0) * (progress_m - a.1) / span
        } else {
            b.0
        })
    }

    /// Time gap to this ghost of a rider at `progress_m` at `t_s`
    /// (positive: behind the ghost, s). Past the ghost's finish the gap
    /// is measured against its finish time.
    pub fn gap_s(&self, t_s: f64, progress_m: f64) -> Option<f64> {
        if self.samples.is_empty() {
            return None;
        }
        let at = self
            .time_at(progress_m)
            .unwrap_or_else(|| self.duration_s());
        Some(t_s - at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(n: u32) -> Vec<(RiderId, String)> {
        (1..=n).map(|i| (RiderId(i), format!("r{i}"))).collect()
    }

    fn race(length_m: f64, n: u32) -> Event {
        Event::new(
            1,
            EventKind::Race {
                length_m,
                laps: None,
            },
            10,
            50.0,
            ids(n),
        )
    }

    #[test]
    fn phases_scheduled_countdown_running() {
        let mut e = race(1000.0, 2);
        assert_eq!(e.phase, Phase::Scheduled);
        assert!(e.holds());
        assert!(e.update(9, &[]).is_empty());
        assert_eq!(
            e.update(10, &[]),
            vec![EventChange::Phase(Phase::Countdown)]
        );
        assert!(e.holds());
        assert_eq!(e.go_tick, 10 + COUNTDOWN_TICKS);
        assert!(e.update(e.go_tick - 1, &[]).is_empty());
        assert_eq!(
            e.update(e.go_tick, &[]),
            vec![EventChange::Phase(Phase::Running)]
        );
        assert!(!e.holds());
        assert_eq!(e.race_time_s(e.go_tick + 50), 1.0);
    }

    fn running(mut e: Event) -> Event {
        e.update(e.countdown_tick, &[]);
        e.update(e.go_tick, &[]);
        e
    }

    fn at(id: u32, before: f64, after: f64) -> Progress {
        Progress {
            id: RiderId(id),
            before_m: before,
            after_m: after,
            speed: (after - before) / SIM_DT,
        }
    }

    #[test]
    fn finish_time_is_interpolated_within_the_tick() {
        let mut e = running(race(1000.0, 2));
        let go = e.go_tick;
        // 100 ticks later (2 s) rider 1 crosses 1050 m a quarter into the tick.
        let ch = e.update(go + 100, &[at(1, 1049.0, 1053.0), at(2, 900.0, 904.0)]);
        let EventChange::Finished { id, time_s } = ch[0] else {
            panic!("{ch:?}")
        };
        assert_eq!(id, RiderId(1));
        assert!((time_s - (99.25 * SIM_DT)).abs() < 1e-9, "{time_s}");
        assert_eq!(e.phase, Phase::Running);
        // Rider 2 finishes: the race is over.
        let ch = e.update(go + 200, &[at(1, 1100.0, 1104.0), at(2, 1048.0, 1052.0)]);
        assert!(ch.contains(&EventChange::Phase(Phase::Finished)), "{ch:?}");
        assert_eq!(e.finished_tick, Some(go + 200));
        // Finished: nothing more happens.
        assert!(e.update(go + 300, &[]).is_empty());
    }

    #[test]
    fn riders_who_leave_or_are_too_slow_are_dnf() {
        let mut e = running(race(1000.0, 3));
        let go = e.go_tick;
        // Rider 3 left the session.
        let ch = e.update(go + 1, &[at(1, 100.0, 101.0), at(2, 100.0, 101.0)]);
        assert_eq!(ch, vec![EventChange::Dnf(RiderId(3))]);
        // Rider 1 wins after 100 s.
        let t1 = go + 5000;
        e.update(t1, &[at(1, 1049.0, 1051.0), at(2, 500.0, 501.0)]);
        assert!(e.entrant(RiderId(1)).unwrap().finish_s.is_some());
        // Within the time limit rider 2 is still riding ...
        let limit_ticks = (DNF_GRACE_MIN_S / SIM_DT) as u64;
        e.update(t1 + limit_ticks - 10, &[at(2, 600.0, 601.0)]);
        assert!(!e.entrant(RiderId(2)).unwrap().dnf);
        // ... after it, DNF, and the race is over.
        let ch = e.update(t1 + limit_ticks + 10, &[at(2, 700.0, 701.0)]);
        assert!(ch.contains(&EventChange::Dnf(RiderId(2))));
        assert_eq!(e.phase, Phase::Finished);
        // The reasons, for the results (K6).
        let reason = |id| e.entrant(RiderId(id)).unwrap().dnf_reason;
        assert_eq!(reason(3), Some(DnfReason::Left));
        assert_eq!(reason(2), Some(DnfReason::TimeLimit));
        assert_eq!(reason(1), None);
        let s = e.standings(&[]);
        assert_eq!(s[2].dnf_reason, Some(DnfReason::Left));
    }

    /// The organiser's rules (spec §14 Phase 12 K6): the time limit after
    /// the winner, the aids by the event's kind, abandoning with a reason.
    #[test]
    fn the_organisers_time_limit_aids_and_abandons() {
        let mut e = running(race(1000.0, 3));
        assert!(e.aids_allowed(), "races too, by default (Phase 12 Q8)");
        e.set_rules(&Rules {
            aids: Some(false),
            ..Default::default()
        });
        assert!(!e.aids_allowed(), "the organiser may forbid them");
        e.set_rules(&Rules {
            aids: Some(true),
            chaotic_bots: Some(true),
            time_limit_s: Some(45.0),
            ..Default::default()
        });
        assert!(e.aids_allowed() && e.chaotic_bots == Some(true));
        assert_eq!(e.time_limit_s(100.0), 45.0);
        // Out of range: clamped.
        let mut f = race(1000.0, 1);
        f.set_rules(&Rules {
            time_limit_s: Some(1.0),
            ..Default::default()
        });
        assert_eq!(f.time_limit_s, Some(MIN_TIME_LIMIT_S));
        f.set_rules(&Rules::default());
        assert_eq!(f.time_limit_s(1000.0), 250.0, "the default: 25 % here");
        // A group ride and a time trial allow the aids by default.
        let g = Event::new(2, EventKind::GroupRide { target_w: 150.0 }, 0, 0.0, ids(1));
        assert!(g.aids_allowed());
        let go = e.go_tick;
        // Rider 3 abandons (badly injured); rider 1 wins after 100 s; the
        // organiser's 45 s pass for rider 2.
        assert!(e.abandon(RiderId(3), DnfReason::Injured));
        assert!(!e.abandon(RiderId(3), DnfReason::BikeBroken), "once");
        let t1 = go + 5000;
        e.update(
            t1,
            &[at(1, 1049.0, 1051.0), at(2, 500.0, 501.0), at(3, 0.0, 0.0)],
        );
        let limit = (45.0 / SIM_DT) as u64;
        e.update(t1 + limit - 10, &[at(2, 600.0, 601.0), at(3, 0.0, 0.0)]);
        assert!(!e.entrant(RiderId(2)).unwrap().dnf);
        e.update(t1 + limit + 10, &[at(2, 700.0, 701.0), at(3, 0.0, 0.0)]);
        assert_eq!(
            e.entrant(RiderId(2)).unwrap().dnf_reason,
            Some(DnfReason::TimeLimit)
        );
        assert_eq!(
            e.entrant(RiderId(3)).unwrap().dnf_reason,
            Some(DnfReason::Injured)
        );
        assert_eq!(e.phase, Phase::Finished);
    }

    #[test]
    fn standings_rank_finishers_riders_and_dnfs() {
        let mut e = running(race(1000.0, 4));
        let go = e.go_tick;
        e.entrants[1].finish_s = Some(100.0); // r2
        e.entrants[3].finish_s = Some(104.5); // r4
        e.entrants[2].dnf = true; // r3
        let _ = go;
        let s = e.standings(&[
            (RiderId(1), 50.0 + 900.0, 10.0),
            (RiderId(2), 1100.0, 8.0),
            (RiderId(4), 1080.0, 8.0),
        ]);
        let order: Vec<u32> = s.iter().map(|r| r.id.0).collect();
        assert_eq!(order, [2, 4, 1, 3]);
        assert_eq!(
            s.iter().map(|r| r.position).collect::<Vec<_>>(),
            [1, 2, 3, 4]
        );
        assert_eq!(s[0].gap_ahead_s, None);
        assert!((s[1].gap_ahead_s.unwrap() - 4.5).abs() < 1e-9);
        // Riding: 100 m behind the finisher at 10 m/s.
        assert!((s[2].progress_m - 900.0).abs() < 1e-9);
        assert!((s[2].gap_ahead_s.unwrap() - 10.0).abs() < 1e-9);
        assert_eq!(s[1].progress_m, 1000.0);
        assert!(s[3].dnf && s[3].gap_ahead_s.is_none());
    }

    #[test]
    fn standings_while_riding_order_by_distance() {
        let e = running(race(1000.0, 3));
        let s = e.standings(&[
            (RiderId(1), 60.0, 5.0),
            (RiderId(2), 80.0, 5.0),
            (RiderId(3), 70.0, 0.0),
        ]);
        assert_eq!(s.iter().map(|r| r.id.0).collect::<Vec<_>>(), [2, 3, 1]);
        // Standing still counts as 1 m/s (no infinite gap).
        assert!((s[1].gap_ahead_s.unwrap() - 10.0).abs() < 1e-9);
        assert!((s[2].gap_ahead_s.unwrap() - 2.0).abs() < 1e-9);
    }

    #[test]
    fn group_rides_never_finish() {
        let mut e = running(Event::new(
            2,
            EventKind::GroupRide { target_w: 150.0 },
            0,
            0.0,
            ids(2),
        ));
        assert!(
            e.update(e.go_tick + 100_000, &[at(1, 1e6, 1e6 + 1.0)])
                .is_empty()
        );
        assert_eq!(e.phase, Phase::Running);
        assert!(!EventKind::GroupRide { target_w: 1.0 }.length_m().is_some());
        assert!(
            !EventKind::TimeTrial {
                length_m: 1.0,
                laps: None
            }
            .drafting()
        );
    }

    #[test]
    fn group_power_regroups_within_limits() {
        assert_eq!(group_power_w(150.0, 0.0, 0.0), 150.0);
        assert!(group_power_w(150.0, 0.0, 10.0) < 150.0);
        assert!(group_power_w(150.0, 0.0, -10.0) > 150.0);
        assert_eq!(group_power_w(150.0, 0.0, 1000.0), 75.0);
        assert_eq!(group_power_w(150.0, 0.0, -1000.0), 240.0);
        // The personal factor stays in the band.
        assert!((group_power_w(100.0, 0.5, 0.0) - 110.0).abs() < 1e-9);
        assert_eq!(group_anchor(&[10.0, 20.0], &[]), Some(15.0));
        assert_eq!(group_anchor(&[10.0, 20.0], &[35.0]), Some(25.0));
        assert_eq!(group_anchor(&[], &[35.0]), Some(35.0));
        assert_eq!(group_anchor(&[], &[]), None);
    }

    #[test]
    fn event_length_from_laps_distance_or_default() {
        // A 4 km loop.
        assert_eq!(
            resolve_length(Some(2), None, 4000.0, true, 4000.0),
            Ok((8000.0, Some(2)))
        );
        assert_eq!(
            resolve_length(None, None, 4000.0, true, 4000.0),
            Ok((4000.0, Some(1)))
        );
        assert_eq!(
            resolve_length(None, Some(10_000.0), 4000.0, true, 4000.0),
            Ok((10_000.0, None))
        );
        assert!(resolve_length(Some(0), None, 4000.0, true, 0.0).is_err());
        assert!(resolve_length(Some(1), Some(1.0), 4000.0, true, 0.0).is_err());
        // A route that ends 12 km after its start; the line at 9 m.
        assert_eq!(
            resolve_length(None, None, 12_000.0, false, 9.0),
            Ok((DEFAULT_LENGTH_M, None))
        );
        assert_eq!(
            resolve_length(None, None, 3009.0, false, 9.0),
            Ok((3000.0, None))
        );
        assert!(resolve_length(Some(1), None, 12_000.0, false, 9.0).is_err());
        let e = resolve_length(None, Some(13_000.0), 12_000.0, false, 9.0).unwrap_err();
        assert!(e.contains("11.99 km"), "{e}");
        assert!(resolve_length(None, Some(50.0), 12_000.0, false, 9.0).is_err());
        assert!(resolve_length(None, None, 50.0, false, 9.0).is_err());
    }

    #[test]
    fn ghost_trace_interpolates_both_ways() {
        let g = GhostTrace::from_samples([(0.0, 0.0), (10.0, 50.0), (20.0, 150.0), (15.0, 99.0)]);
        assert_eq!(g.samples().len(), 3, "out-of-order sample dropped");
        assert_eq!(g.distance_at(-1.0), 0.0);
        assert_eq!(g.distance_at(5.0), 25.0);
        assert_eq!(g.distance_at(15.0), 100.0);
        assert_eq!(g.distance_at(99.0), 150.0, "waits at the finish");
        assert_eq!(g.time_at(25.0), Some(5.0));
        assert_eq!(g.time_at(100.0), Some(15.0));
        assert_eq!(g.time_at(151.0), None);
        assert_eq!(g.duration_s(), 20.0);
        assert_eq!(g.length_m(), 150.0);
        // At 100 m after 17 s: 2 s behind the ghost; after 13 s: 2 s ahead.
        assert_eq!(g.gap_s(17.0, 100.0), Some(2.0));
        assert_eq!(g.gap_s(13.0, 100.0), Some(-2.0));
        // Past the ghost's end: against its finish time.
        assert_eq!(g.gap_s(25.0, 160.0), Some(5.0));
        assert_eq!(GhostTrace::default().gap_s(1.0, 1.0), None);
    }

    /// Spec 6.2 *Start pen*: the start's calls by the clock – 3:00, 2:00,
    /// "One minute – get ready, everybody" at 1:00, then 10 … 1 and
    /// "Gooo!" at GO, each made once, at its moment.
    #[test]
    fn the_start_calls_follow_the_clock() {
        let mut made: Vec<(StartCall, f64)> = Vec::new();
        let mut last = None;
        let mut tick = 0u64;
        let go = (200.0 / SIM_DT) as u64;
        while tick < go + 200 {
            let remaining = (go as f64 - tick as f64) * SIM_DT;
            let now = StartCall::at(remaining);
            if now != last
                && let Some(c) = now
            {
                made.push((c, remaining));
            }
            last = now;
            tick += 1;
        }
        let mut want: Vec<StartCall> = vec![
            StartCall::ThreeMinutes,
            StartCall::TwoMinutes,
            StartCall::OneMinute,
        ];
        want.extend((1..=10).rev().map(StartCall::Count));
        want.push(StartCall::Go);
        assert_eq!(made.iter().map(|m| m.0).collect::<Vec<_>>(), want);
        assert_eq!(want, StartCall::ALL);
        for (call, at) in &made {
            assert!((at - call.remaining_s()).abs() < 1e-9, "{call:?} at {at}");
        }
        assert_eq!(
            StartCall::OneMinute.text(),
            "One minute - get ready, everybody"
        );
        assert_eq!(StartCall::Go.text(), "Gooo!");
        assert_eq!(StartCall::at(100.0), None, "nothing between the calls");
        assert_eq!(
            StartCall::at(176.5),
            Some(StartCall::ThreeMinutes),
            "shown 4 s"
        );
        assert_eq!(StartCall::at(175.9), None);
        assert_eq!(StartCall::at(-1.6), None);
    }

    /// Spec 6.2 *Start pen*: the announcer is drawn 50 / 50 per event,
    /// the same seed always the same voice; a room's event by its room
    /// and start.
    #[test]
    fn the_announcer_is_drawn_half_and_half_and_stays() {
        let n = 10_000u64;
        let male = (0..n)
            .filter(|i| Announcer::for_seed(*i) == Announcer::Male)
            .count();
        assert!((4_800..=5_200).contains(&male), "{male} of {n} male");
        let rooms = (0..n)
            .filter(|i| {
                Announcer::for_seed(announcer_seed(&format!("ride-{i}"), 1_800_000_000))
                    == Announcer::Male
            })
            .count();
        assert!(
            (4_800..=5_200).contains(&rooms),
            "{rooms} of {n} rooms male"
        );
        for i in 0..100 {
            assert_eq!(Announcer::for_seed(i), Announcer::for_seed(i));
        }
        assert_eq!(
            announcer_seed("evening-race", 1_800_000_600),
            announcer_seed("evening-race", 1_800_000_600)
        );
        assert_ne!(
            announcer_seed("evening-race", 1_800_000_600),
            announcer_seed("evening-race", 1_800_004_200)
        );
    }

    /// Spec 6.2 Q2 (b): a group ride with a duration is finished then;
    /// the standings are the distance ridden, a rider who left keeps his.
    #[test]
    fn a_group_ride_ends_at_its_duration_with_the_distances() {
        let (a, b, c) = (RiderId(1), RiderId(2), RiderId(3));
        let mut e = Event::new(
            1,
            EventKind::GroupRide { target_w: 150.0 },
            0,
            100.0,
            vec![(a, "Ada".into()), (b, "Bea".into()), (c, "Cy".into())],
        );
        e.set_rules(&Rules {
            duration_s: Some(600.0),
            ..Default::default()
        });
        assert_eq!(e.duration_s, Some(600.0));
        let go = e.go_tick;
        let at = |t: u64, v: f64| 100.0 + v * (t - go.min(t)) as f64 * SIM_DT;
        let mut tick = 0;
        while e.phase != Phase::Finished && tick < go + 40_000 {
            tick += 1;
            let mut riders = vec![
                Progress {
                    id: a,
                    before_m: at(tick - 1, 10.0),
                    after_m: at(tick, 10.0),
                    speed: 10.0,
                },
                Progress {
                    id: b,
                    before_m: at(tick - 1, 8.0),
                    after_m: at(tick, 8.0),
                    speed: 8.0,
                },
            ];
            // Cy leaves after 5 minutes.
            if tick <= go + 15_000 {
                riders.push(Progress {
                    id: c,
                    before_m: at(tick - 1, 9.0),
                    after_m: at(tick, 9.0),
                    speed: 9.0,
                });
            }
            e.update(tick, &riders);
        }
        assert_eq!(e.phase, Phase::Finished);
        assert_eq!(e.finished_tick, Some(go + 30_000), "600 s after GO");
        let st = e.standings(&[(a, 6100.0, 10.0), (b, 4900.0, 8.0)]);
        let rows: Vec<(RiderId, f64, bool)> = st
            .iter()
            .map(|s| (s.id, (s.progress_m * 10.0).round() / 10.0, s.dnf))
            .collect();
        assert_eq!(
            rows,
            [(a, 6000.0, false), (b, 4800.0, false), (c, 2700.0, true)]
        );
        assert_eq!(st[2].dnf_reason, Some(DnfReason::Left));
        // Races ignore a duration.
        let mut r = Event::new(
            2,
            EventKind::Race {
                length_m: 1000.0,
                laps: None,
            },
            0,
            0.0,
            vec![],
        );
        r.set_rules(&Rules {
            duration_s: Some(600.0),
            ..Default::default()
        });
        assert_eq!(r.duration_s, None);
    }
}
