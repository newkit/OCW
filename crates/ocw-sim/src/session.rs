//! Authoritative session logic: all riders of one ride, stepped at a fixed tick (spec §6.1).
//!
//! Used by the remote game server and by the in-process local server alike.
//! A session rides a fixed route, or is a free ride on the road graph where
//! every rider has a path of their own that grows at each junction
//! (spec §2.2.1, §5.2).

use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_core::hearts::NoHearts;
use ocw_core::{ProfileId, RiderId, RiderLook, RiderProfile, SIM_DT};
use ocw_world::network::ring::{RingExit, RingRule};
use ocw_world::network::splitmix;
use ocw_world::{RidePath, RoadNetwork, Route, RoutePlan, Segment, Track};

use crate::avoid;
use crate::build::{self as bike_build, Build, PhysicsMode};
use crate::drafting;
use crate::event::{self, Event, EventChange, EventKind, EventSpec, Progress, Standing};
use crate::freeride::{self, TurnChoice, UTURN_INTERVAL_S};

/// A late junction choice re-locks the junction only while the rider is
/// more than this far before it (m; spec 6.2.1 P2): the rounded corner
/// starts at most `ocw_world::path::MAX_FILLET_TRIM_M` (10 m) before it.
/// (12 m until the late lock of spec 2.2.1, v-next.)
pub const RELOCK_MARGIN_M: f64 = 10.5;
/// How far after its own lock point (as the server reckons it at the
/// rider's speed) the client's choice may have been made (m).
pub const RELOCK_TOLERANCE_M: f64 = 2.0;

/// What became of a junction choice the server got (spec 6.2.1 P2,
/// [`Session::late_turn`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LateTurn {
    /// Kept: the junction is not locked yet (taken at its lock point).
    Pending,
    /// The junction was taken back and locked again with the choice.
    Relocked,
    /// The path already takes the chosen exit there.
    Unchanged,
    /// The server keeps the exit it took: the rider rides it.
    Refused(TurnRefusal),
}

/// Why the server did not take a rider's junction choice (spec 6.2.1
/// P2, *A refused choice is logged*).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RefuseReason {
    /// Locked, and the rider within [`RELOCK_MARGIN_M`] of the junction
    /// (the rounded corner may have begun).
    TooClose,
    /// Locked, and the rider farther before the junction than a lock at
    /// its speed now allows (it slowed down since the lock).
    BeforeLockWindow,
    /// The client chose after the new exit's own lock point.
    ChosenAfterLockPoint,
    /// The choice says no place where it was made (an older client).
    NoChosenAt,
    /// The choice came after the rider rode through the junction.
    JunctionPassed,
    /// The junction key names no junction of the server's road network.
    UnknownJunction,
}

impl RefuseReason {
    /// All of them, in the counters' order.
    pub const ALL: [RefuseReason; 6] = [
        Self::TooClose,
        Self::BeforeLockWindow,
        Self::ChosenAfterLockPoint,
        Self::NoChosenAt,
        Self::JunctionPassed,
        Self::UnknownJunction,
    ];

    /// The name in the log lines and the counters.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TooClose => "too_close",
            Self::BeforeLockWindow => "before_lock_window",
            Self::ChosenAfterLockPoint => "chosen_after_lock_point",
            Self::NoChosenAt => "no_chosen_at",
            Self::JunctionPassed => "junction_passed",
            Self::UnknownJunction => "unknown_junction",
        }
    }
}

/// A refused junction choice with what the server's log line says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TurnRefusal {
    pub reason: RefuseReason,
    pub junction: ocw_world::graph::VertexId,
    /// The exit chosen and the exit taken (edge index, forward).
    pub chosen: (usize, bool),
    pub taken: (usize, bool),
    /// The junction's path distance, the rider's when the choice came,
    /// and its speed (m, m, m/s).
    pub junction_m: f64,
    pub rider_m: f64,
    pub speed: f64,
    /// The server's lock point for the chosen exit (path distance, m).
    pub lock_m: Option<f64>,
    /// Where the client made the choice (path distance, m).
    pub chosen_at_m: Option<f64>,
}
use crate::physics::{self, Environment, RiderState, Steering};
use crate::ride::{self, Controls};

#[cfg(test)]
mod closure_tests;
mod collisions;
mod damage;
mod god_mode;
#[cfg(test)]
mod line_tests;
#[cfg(test)]
mod off_road_tests;
#[cfg(test)]
mod pen_tests;
#[cfg(test)]
mod route_ends_tests;
#[cfg(test)]
mod start_tests;
#[cfg(test)]
mod woods_tests;
pub use collisions::{CollisionStats, Crash, JOIN_GHOST_S, Stage};
pub use damage::DamageStage;
pub use god_mode::{GodLeave, GodRider};

/// Latest sensor input of a rider.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RiderInput {
    pub power_w: f64,
    pub cadence_rpm: Option<f64>,
    pub heart_rate_bpm: Option<f64>,
    /// Brake key held (stop the rider).
    pub brake: bool,
}

/// A bot's path on a route with off-road parts: a free ride on the roads
/// from the route's start ([`Session::bot_on_roads`]).
fn bot_road_path(
    net: &Arc<RoadNetwork>,
    plan: &RoutePlan,
    first_index: u64,
    distance: f64,
) -> RidePath {
    let (edge, from_m, forward) = plan.start();
    let mut p = RidePath::start(net.clone(), edge, from_m, forward, 0.0, first_index);
    p.extend(distance, &mut |j| j.default);
    p
}

/// How a rider's power is produced.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Control {
    /// Power comes from a connected client.
    Client,
    /// Server-side test rider with a gently varying power around
    /// `base_power_w` (`steady`: exactly that power, for comparisons).
    Bot { base_power_w: f64, steady: bool },
    /// The echo test's rider (spec 7 *Echo bot*): one per rider who turned
    /// the echo test on ([`Rider::echo_of`]), riding beside its owner
    /// ([`Session::place_echo`]), out of the physics, drafting, collisions,
    /// events and standings.
    Echo,
}

/// How far behind its owner an Echo rider rides (m, front wheel to front
/// wheel; spec 7 *Echo bot*): beside, a little back, so it never blocks.
pub const ECHO_BEHIND_M: f64 = 1.0;
/// How far an Echo rider rides from its owner across the road (m): on the
/// overtaking side (towards the road's centre), else on the other.
pub const ECHO_SIDE_M: f64 = 1.5;
/// Where the road is too narrow to ride [`ECHO_MIN_SIDE_M`] beside, the
/// Echo rider rides this far behind instead (m), still in voice range.
pub const ECHO_BEHIND_NARROW_M: f64 = 3.0;
/// The least sideways gap for riding beside (m).
pub const ECHO_MIN_SIDE_M: f64 = 1.0;

/// Where an owner's Echo rider rides (spec 7 *Echo bot*): (metres behind
/// the owner, lateral offset) for an owner at `owner_lateral` on a road
/// `width_m` wide – [`ECHO_SIDE_M`] to the overtaking side, the other
/// side if that is off the road, and on a road too narrow for either
/// [`ECHO_BEHIND_NARROW_M`] behind on the roomier side.
pub fn echo_place(owner_lateral: f64, width_m: f64, overtake_left: bool) -> (f64, f64) {
    let limit = physics::lateral_limit(width_m);
    let toward = if overtake_left { -1.0 } else { 1.0 };
    let first = owner_lateral + toward * ECHO_SIDE_M;
    let other = owner_lateral - toward * ECHO_SIDE_M;
    for side in [first, other] {
        if side.abs() <= limit {
            return (ECHO_BEHIND_M, side);
        }
    }
    let a = first.clamp(-limit, limit);
    let b = other.clamp(-limit, limit);
    let side = if (a - owner_lateral).abs() >= (b - owner_lateral).abs() {
        a
    } else {
        b
    };
    if (side - owner_lateral).abs() >= ECHO_MIN_SIDE_M {
        (ECHO_BEHIND_M, side)
    } else {
        (ECHO_BEHIND_NARROW_M, side)
    }
}

#[derive(Debug, Clone)]
struct Rider {
    name: String,
    /// The rider's weight and the frame's curated profile (spec §2.5).
    profile: RiderProfile,
    /// The bike's build (spec §14 Phase 4, 4G; `None`: the stock bike),
    /// and what the rider rides with now under the race mode in force
    /// ([`crate::build::effective`], refreshed every tick).
    build: Option<Arc<Build>>,
    effective: RiderProfile,
    /// A bike change in an event: it applies once the event is over
    /// ("from the next start").
    pending_bike: Option<(RiderProfile, Option<Arc<Build>>)>,
    /// The build changed since the last [`Session::take_build_changes`].
    build_changed: bool,
    /// A bot's fixed lane (dev tools: two bikes compared side by side, out
    /// of each other's draft), kept through an event's start formation.
    lane: Option<f64>,
    /// Cosmetic only (spec §2.5): passed through to the snapshots.
    look: RiderLook,
    state: RiderState,
    input: RiderInput,
    last_input_seq: u32,
    control: Control,
    /// An Echo rider's owner (spec 7 *Echo bot*): the rider it rides
    /// beside and echoes; `None` for everyone else.
    echo_of: Option<RiderId>,
    /// How the rider steers (autodrive in their lane until a client says
    /// otherwise; bots always) and whether they are in wild mode.
    /// Autodrive's value is the offset from the riding line (spec 5.2.1
    /// *Riding line*; [`crate::ride::line`]).
    steering: Steering,
    /// The riding line where the rider was at the last tick (m from the
    /// centreline): for holding a rider where they are
    /// ([`Rider::hold_line`]) where the track is not at hand.
    line_m: f64,
    wild: bool,
    /// Scraped along the road edge in the last tick.
    scraping: bool,
    /// How long the brake has been on (s; 0 while off): it starts gently
    /// and gets harder the longer it is held (spec 3.2 *Soft lock at 0 W*,
    /// `physics::brake_deceleration`), as in the client's prediction.
    brake_s: f64,
    last_steer_seq: u32,
    /// Free ride: the rider's own path, the exit chosen for the next
    /// junction, and when the last manual U-turn was.
    path: Option<RidePath>,
    /// Which exit of a roundabout the rider takes with no key pressed
    /// (spec 2.2.1 *Off the roundabout*); every new path gets it.
    ring: RingRule,
    /// The exits chosen for the junctions ahead, one per junction
    /// ([`freeride::set_pending`]).
    turns: Vec<TurnChoice>,
    last_turn_seq: u32,
    last_u_turn_s: Option<f64>,
    /// First path step changed since the last [`Session::take_path_changes`],
    /// and whether the path was replaced as a whole.
    path_changed: Option<u64>,
    path_reset: bool,
    /// Place in the start formation ([`formation_slot`]).
    slot: usize,
    /// God mode (spec §14 Phase 13): out of the physics, the road
    /// position frozen, flying as a unicorn.
    god: Option<GodRider>,
    /// Off the road on the terrain (spec §14 Phase 13A; route rides in
    /// wild mode too, 5.2.1):
    /// the straight track through the rider along the heading
    /// ([`crate::offroad`]); the path is kept but not ridden until the
    /// rider joins a road again.
    off_road: Option<ocw_world::ground::OffRoadTrack>,
    /// Saved once on entering wild. Only read when leaving wild, even
    /// across changes of road or a spell on terrain.
    route_left: Option<ocw_world::RouteState>,
    /// Collisions (spec §14 Phase 12): the crash under way, the last soft
    /// bump, autodrive's passing line, a chaotic bot's (or a staged)
    /// mistake until this tick and its drift, and when the rider joined.
    crash: Option<Crash>,
    bump: Option<crate::collide::Bump>,
    avoid: crate::avoid::AvoidState,
    mistake_until: u64,
    mistake_drift: f64,
    /// A leaning rider's skid on a slippery road (S6 grip → 12B).
    skid: crate::collide::Skid,
    /// The wet leaves' sway in the lateral offset now (spec 4.6.2 Q6,
    /// `crate::leaves::apply_wobble`).
    leaf_wobble: f64,
    joined_tick: u64,
    /// Takes part in collisions (bots at once; clients after joining, 12A).
    solid: bool,
    /// Hearts (spec §14 Phase 4, 4E): the work and climbing that count,
    /// and whether the client says its power is virtual.
    meter: ocw_core::hearts::HeartsMeter,
    /// Metres ridden that count like the meter (real power, not down): a
    /// signed server's ride credit (spec 14 Phase 4, 4O Q19).
    odometer_m: f64,
    virtual_power: bool,
    /// Damage (spec §14 Phase 12E, K4): the meters, the parts, a stop by
    /// the road; changed since the last [`Session::take_damage_changes`].
    damage: crate::damage::Damage,
    damage_changed: bool,
    /// Restarts of the ride ([`Session::restart_rider`]).
    restarts: u32,
    /// Waits at the start until its client shows the ride, at the latest
    /// until this tick; held since the second one ([`Session::hold_start`]).
    start_hold: Option<(u64, u64)>,
}

impl Rider {
    /// Waits for its client at `tick` ([`Session::hold_start`]).
    fn held(&self, tick: u64) -> bool {
        self.start_hold.is_some_and(|(until, _)| tick <= until)
    }

    /// Autodrive holds the rider where they are now (after a crash, a
    /// bump, a stop): the offset from the riding line that is their
    /// lateral offset. Leaning riders keep leaning.
    fn hold_line(&mut self) {
        if let Steering::Auto(_) = self.steering {
            self.steering = Steering::Auto(self.state.lateral_offset - self.line_m);
        }
    }
}

/// State of one rider as broadcast to clients.
#[derive(Debug, Clone, PartialEq)]
pub struct RiderSnapshot {
    pub id: RiderId,
    pub name: String,
    /// The rider's physics profile (it also picks the bike model).
    pub bike: ProfileId,
    /// The rider's cosmetic look.
    pub look: RiderLook,
    pub state: RiderState,
    pub power_w: f64,
    /// Sequence number of the last input from this rider's client the server applied.
    pub last_input_seq: u32,
    /// In god mode: the unicorn's pose (spec §14 Phase 13E).
    pub god: Option<crate::god::GodPose>,
    /// Off the road (spec §14 Phase 13A): where the rider is and the
    /// direction of travel; the state's distance is the track's there
    /// (lateral offset and heading 0).
    pub off_road: Option<crate::offroad::OffRoadPose>,
    /// Only the current physical reference in wild mode, never the rider's route.
    pub wild: Option<crate::wild::Position>,
    /// A crash under way (spec §14 Phase 12C).
    pub crash: Option<crate::collide::CrashView>,
    /// The last soft bump (for the wobble and the sound).
    pub bump: Option<crate::collide::Bump>,
    /// The bike's build ([`Build::hash`]; 0 = the profile's stock bike).
    pub build_hash: u32,
}

/// When a bike change takes effect ([`Session::set_bike`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BikeApplied {
    Now,
    /// In an event: once it is over (from the next start).
    AtNextStart,
}

/// Where free-ride riders start: `offset_m` along graph edge `edge` (from
/// its `from` vertex), riding it forwards or backwards.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FreeRideStart {
    pub edge: usize,
    pub offset_m: f64,
    pub forward: bool,
}

/// A change of a rider's free-ride path, for the clients (spec §6.5: the
/// server broadcasts the chosen edges). `reset`: a new path (start,
/// teleport) beginning with step `first_index` at path distance `start_m`;
/// otherwise the steps from `first_index` on replace the known ones.
#[derive(Debug, Clone, PartialEq)]
pub struct PathChange {
    pub rider: RiderId,
    pub reset: bool,
    pub first_index: u64,
    pub start_m: f64,
    pub segments: Vec<Segment>,
}

/// A point on the road graph: (edge, ridden forwards, metres from its start).
type EdgePoint = (usize, bool, f64);

/// A rider at the start of a tick, for drafting and avoidance.
#[derive(Debug, Clone, Copy)]
struct Pos {
    id: RiderId,
    distance: f64,
    lateral: f64,
    at: Option<EdgePoint>,
    speed: f64,
    /// The line it steers to.
    target: f64,
    /// Down after a crash: an obstacle, no draft.
    fallen: bool,
}

/// Slowest speed a bot climbs at (m/s, 10 km/h): like real riders, easy
/// bots push harder uphill instead of crawling.
pub const BOT_MIN_CLIMB_SPEED: f64 = 2.8;

/// Power a bot needs to hold [`BOT_MIN_CLIMB_SPEED`] on `grade` (0 when
/// flat or downhill).
pub fn bot_climb_power_w(profile: &RiderProfile, grade: f64) -> f64 {
    if grade <= 0.0 {
        return 0.0;
    }
    let env = Environment::with_grade(grade);
    let v = BOT_MIN_CLIMB_SPEED;
    physics::resistance(profile, &env, v).total() * v / profile.drivetrain_efficiency
}

/// Gap between two rows of the start formation along the road (m).
pub const FORMATION_ROW_GAP_M: f64 = 3.0;
/// Sideways gap between riders of one formation row (m).
pub const FORMATION_SPACING_M: f64 = 1.2;
/// Most riders in one formation row.
pub const FORMATION_ROW_MAX: usize = 3;
/// A start place is taken while another bike is closer than this along
/// the road (m; a bike is about 1.8 m long) …
pub const START_CLEAR_ALONG_M: f64 = 2.2;
/// … and closer than this across it (m; formation neighbours are
/// [`FORMATION_SPACING_M`] apart).
pub const START_CLEAR_ACROSS_M: f64 = 0.9;
/// Most formation rows tried behind (and as many ahead of) the start for
/// a rider joining while the ride runs.
pub const START_ROWS_MAX: usize = 40;

/// Lateral offsets of one start-formation row on a road `width_m` wide:
/// up to [`FORMATION_ROW_MAX`] riders [`FORMATION_SPACING_M`] apart, centre
/// first, always 0.3 m inside the lateral limit (so nobody starts
/// scraping the road edge); narrow roads get fewer riders per row. The
/// offsets are from the riding line (spec 5.2.1 *Riding line*);
/// [`formation_fit`] shifts a row on the road.
pub fn formation_row(width_m: f64) -> Vec<f64> {
    let limit = (physics::lateral_limit(width_m) - 0.3).max(0.0);
    // A two-lane road's rows stay on the driving side's half (spec 5.2.1
    // *Riding line*): three abreast only where they fit right of the
    // centre (7 m: 0.2 – 2.6 m), else pairs.
    let room = if width_m >= ocw_world::riding_line::TWO_LANE_MIN_WIDTH_M {
        limit
    } else {
        2.0 * limit
    };
    let n = ((room / FORMATION_SPACING_M + 1e-9).floor() as usize + 1).min(FORMATION_ROW_MAX);
    let s = FORMATION_SPACING_M;
    match n {
        1 => vec![0.0],
        2 => vec![-s / 2.0, s / 2.0],
        _ => vec![0.0, -s, s],
    }
}

/// Place `slot` of the start formation on a road `width_m` wide: metres
/// behind the start point and lateral offset. Rows of
/// [`formation_row`] riders, [`FORMATION_ROW_GAP_M`] apart; slot 0 is the
/// front row's centre (kept for the first client rider).
pub fn formation_slot(slot: usize, width_m: f64) -> (f64, f64) {
    let row = formation_row(width_m);
    let back = (slot / row.len()) as f64 * FORMATION_ROW_GAP_M;
    (back, row[slot % row.len()])
}

/// How a rider starts from its formation place `rel` from the riding line
/// (`lateral` across the road): riders and bots ride the riding line
/// itself and leave their places for it the way a pass ends – once the
/// line is free from behind to the look-ahead and nobody rides alongside
/// near it (avoidance, 14 Phase 12, 12D; with collisions off at once:
/// there is nobody to avoid). The client predicts the same
/// (`ClientCore`: its line 0 and the place as its passing line). A bot
/// in a fixed lane (`fixed`) and the Echo rider keep their places.
fn start_steering(
    control: Control,
    fixed: bool,
    rel: f64,
    lateral: f64,
) -> (Steering, avoid::AvoidState) {
    match control {
        Control::Bot { .. } | Control::Client if !fixed => (
            Steering::Auto(0.0),
            avoid::AvoidState {
                pass_m: Some(lateral),
            },
        ),
        _ => (Steering::Auto(rel), Default::default()),
    }
}

/// A formation row's offset `rel` from the riding line `line` on a road
/// `width_m` wide, as autodrive's offset from the line: the whole row is
/// shifted towards the centre as far as its outermost rider would be
/// closer than 0.3 m to the lateral limit, so a row stays on the driving
/// side where it fits (a pair on a 7 m road in the right lane, a row of
/// three from just right of the centre to the right lane's edge) and
/// nobody starts in the edge zone.
pub fn formation_fit(rel: f64, width_m: f64, line: f64) -> f64 {
    let bound = (physics::lateral_limit(width_m) - 0.3).max(0.0);
    let row = formation_row(width_m);
    let hi = row.iter().fold(f64::MIN, |a, b| a.max(*b)) + line;
    let lo = row.iter().fold(f64::MAX, |a, b| a.min(*b)) + line;
    let shift = if hi > bound {
        (bound - hi).max(-bound - lo)
    } else if lo < -bound {
        (-bound - lo).min(bound - hi)
    } else {
        0.0
    };
    rel + shift
}

/// One ride: a route (or the road graph) plus the riders on it.
#[derive(Debug, Clone)]
pub struct Session {
    /// The route; in free ride the start of the first path (for its name).
    route: Route,
    /// Free ride: the road network and where riders start.
    free: Option<(Arc<RoadNetwork>, FreeRideStart)>,
    /// A route on the road graph everyone follows (spec §2.7); riders may
    /// leave it and rejoin.
    plan: Option<Arc<RoutePlan>>,
    riders: BTreeMap<RiderId, Rider>,
    tick: u64,
    next_id: u32,
    /// [`Session::set_bots_wait_for_start`].
    bots_wait_for_start: bool,
    /// Where riders start on the route, in metres.
    start_m: f64,
    /// How far the start formation's front is moved forward so its last
    /// row still starts on the road (routes that end, short start edges).
    front_shift_m: f64,
    /// The current event (spec §2.3), started on demand or scheduled.
    event: Option<Event>,
    next_event_id: u32,
    /// Event changes since the last [`Session::take_event_changes`].
    event_changes: Vec<EventChange>,
    /// The area god mode may fly over (the road graph's or the route's
    /// box, grown), for the server's plausibility check.
    god_area: Option<crate::god::Bounds>,
    /// Collision switches and counters (spec §14 Phase 12).
    rules: collisions::Rules,
    /// The world's static obstacles and their index near riders in wild
    /// mode (spec §14 Phase 12 K3).
    world: crate::collide::WorldCache,
    /// The session weather's physics for the coming ticks (spec §14 Phase
    /// 9, S6; set by the game server from its weather every tick) and the
    /// session's *weather affects physics* switch (Q4).
    weather: Option<crate::weather::WeatherPhysics>,
    /// Each rider's own weather where it differs from the session's
    /// (spec 4.7.5 W6 (b): the regional weather at the rider's place, its
    /// temperature by place and altitude); set by the game server.
    rider_weather: BTreeMap<RiderId, crate::weather::WeatherPhysics>,
    weather_physics: bool,
    /// Where leaves lie on the roads (the network's map) and the season
    /// (set by the game server from its clock): wet leaves in the ride
    /// (spec 4.6.2 Q6).
    leaf_map: Option<Arc<ocw_world::leaves::LeafMap>>,
    leaf_day: Option<Arc<ocw_sky::season::SeasonDay>>,
    /// The lists [`Session::step`] fills, kept from tick to tick.
    scratch: Scratch,
}

/// The lists of one [`Session::step`], empty between ticks: only their
/// memory is kept.
#[derive(Debug, Clone, Default)]
struct Scratch {
    /// Everyone at the start of the tick.
    positions: Vec<Pos>,
    /// Who rides which road edge that way, sorted: (edge, forward), index
    /// in `positions`.
    on_edge: Vec<((usize, bool), usize)>,
    /// The others where the rider at hand rides ([`map_others`]).
    mapped: Vec<(usize, f64)>,
    /// Those near it, for autodrive's avoidance.
    others: Vec<avoid::Other>,
}

/// Riders further along or behind than this (m) matter to nobody: neither
/// to drafting ([`drafting::MAX_GAP_M`]) nor to autodrive's avoidance.
const OTHERS_REACH_M: f64 = 80.0;

/// The other riders where rider `id` at `d` rides, as (index in
/// `positions`, distance along its path), in the order of `positions`: in
/// free ride those within [`OTHERS_REACH_M`] on an edge step of its `path`
/// (what [`RidePath::distance_of`] gives for each, found through
/// `on_edge`), on a route everyone.
fn map_others(
    positions: &[Pos],
    on_edge: &[((usize, bool), usize)],
    id: RiderId,
    d: f64,
    path: Option<&RidePath>,
    mapped: &mut Vec<(usize, f64)>,
) {
    mapped.clear();
    let Some(path) = path else {
        mapped.extend(
            positions
                .iter()
                .enumerate()
                .filter(|(_, p)| p.id != id)
                .map(|(i, p)| (i, p.distance)),
        );
        return;
    };
    // A path may ride an edge twice (a loop, two U-turns): then the first
    // step that passes a rider counts, however far away, and the far ones
    // go only after that.
    let far = |m: f64| (m - d).abs() >= OTHERS_REACH_M;
    let mut keys = path.edge_steps_near(d).map(|s| (s.edge, s.forward));
    let repeats = keys.any({
        let mut seen = [(usize::MAX, false); 16];
        let mut n = 0;
        move |k| {
            let again = n == seen.len() || seen[..n].contains(&k);
            if !again {
                seen[n] = k;
                n += 1;
            }
            again
        }
    });
    for step in path.edge_steps_near(d) {
        let key = (step.edge, step.forward);
        let from = on_edge.partition_point(|(k, _)| *k < key);
        for &(_, i) in on_edge[from..].iter().take_while(|(k, _)| *k == key) {
            let p = &positions[i];
            if p.id != id
                && let Some((_, _, offset)) = p.at
                && let Some(m) = step.distance_at(offset)
                && (repeats || !far(m))
            {
                mapped.push((i, m));
            }
        }
    }
    // Stable, so the first step's stays.
    mapped.sort_by_key(|(i, _)| *i);
    if repeats {
        mapped.dedup_by_key(|(i, _)| *i);
        mapped.retain(|&(_, m)| !far(m));
    }
}

impl Session {
    pub fn new(route: Route) -> Self {
        Self {
            free: None,
            plan: None,
            riders: BTreeMap::new(),
            tick: 0,
            bots_wait_for_start: false,
            next_id: 1,
            start_m: 0.0,
            front_shift_m: 0.0,
            event: None,
            next_event_id: 1,
            event_changes: Vec::new(),
            god_area: god_mode::route_area(&route),
            rules: collisions::Rules::default(),
            world: crate::collide::WorldCache::default(),
            weather: None,
            rider_weather: BTreeMap::new(),
            weather_physics: false,
            leaf_map: None,
            leaf_day: None,
            scratch: Scratch::default(),
            route,
        }
    }

    /// A free ride on `net`: everyone starts at `start` and chooses their
    /// own way at junctions.
    pub fn free_ride(net: Arc<RoadNetwork>, start: FreeRideStart) -> Self {
        let first = RidePath::start(
            net.clone(),
            start.edge,
            start.offset_m,
            start.forward,
            0.0,
            0,
        );
        Self {
            route: first.route().clone(),
            god_area: god_mode::network_area(&net),
            world: crate::collide::WorldCache::for_network(&net),
            leaf_map: net.leaves().cloned(),
            free: Some((net, start)),
            ..Self::new(first.route().clone())
        }
    }

    /// A ride along `plan` on `net` (spec §2.7): everyone starts at the
    /// route's start and follows it through the junctions (bots always);
    /// riders choosing another exit leave it and may rejoin
    /// ([`Session::rejoin_route`]).
    pub fn route_ride(net: Arc<RoadNetwork>, plan: Arc<RoutePlan>) -> Self {
        let (edge, offset_m, forward) = plan.start();
        let start = FreeRideStart {
            edge,
            offset_m,
            forward,
        };
        let first = RidePath::on_route(net.clone(), plan.clone(), 0.0, 0);
        let route = Route::from_points(
            plan.name.clone(),
            plan.name.clone(),
            first.route().points().to_vec(),
            false,
            net.edge(edge).width_m,
        )
        .unwrap_or_else(|_| first.route().clone());
        Self {
            plan: Some(plan),
            ..Self::free_ride(net, start).with_route(route)
        }
    }

    fn with_route(mut self, route: Route) -> Self {
        self.route = route;
        self
    }

    /// The route everyone follows, if this is a route ride.
    pub fn plan(&self) -> Option<&Arc<RoutePlan>> {
        self.plan.as_ref()
    }

    /// The same session with riders starting `start_m` metres along the route.
    pub fn with_start(mut self, start_m: f64) -> Self {
        self.start_m = start_m.max(0.0);
        self
    }

    pub fn route(&self) -> &Route {
        &self.route
    }

    pub fn is_free_ride(&self) -> bool {
        self.free.is_some()
    }

    /// The road network of a free ride.
    pub fn network(&self) -> Option<&Arc<RoadNetwork>> {
        self.free.as_ref().map(|f| &f.0)
    }

    /// Where riders start (package metres x, z): a free ride's start
    /// place, a route's first point (the join info's `world_start`: a
    /// browser loads the grid's blocks around it first, spec 4.7.4 *The
    /// browser's lean grid ride*).
    pub fn start_place(&self) -> Option<[f64; 2]> {
        if let (Some(plan), Some((net, _))) = (&self.plan, &self.free) {
            let p = plan.start_point(net);
            return Some([p[0], p[2]]);
        }
        let (net, s) = self.free.as_ref()?;
        let p = net.geometry(s.edge).point_at(s.offset_m);
        Some([p[0], p[2]])
    }

    /// The free ride's network replaced by `net`, a part of the same grid
    /// zone's graph that grew by appending or dropped blocks behind its
    /// riders (spec 4.7.4 *The browser's lean grid ride*, 4.7.5 E2: the
    /// slots of dropped roads stay as tombstones): every index stays, the
    /// riders' paths ride on. `false` (nothing changed) without a free
    /// ride, for a network of another graph or a smaller one, or when a
    /// road a rider's path or the start is on is not there any more.
    pub fn grow_network(&mut self, net: Arc<RoadNetwork>) -> bool {
        let Some((old, _)) = &self.free else {
            return false;
        };
        if net.fingerprint() != old.fingerprint()
            || net.graph().edges.len() < old.graph().edges.len()
            || net.graph().vertices.len() < old.graph().vertices.len()
            || !net.keeps_edges(old, self.edges_in_use())
        {
            return false;
        }
        for r in self.riders.values_mut() {
            if let Some(p) = r.path.as_mut() {
                *p = p.rebased(net.clone());
            }
        }
        if let Some(f) = self.free.as_mut() {
            f.0 = net;
        }
        true
    }

    /// The roads in use: every rider's path, the free ride's start and the
    /// route's roads (spec 4.7.5 E2: the blocks holding them are never
    /// dropped).
    pub fn edges_in_use(&self) -> std::collections::BTreeSet<usize> {
        let mut out: std::collections::BTreeSet<usize> = self
            .riders
            .values()
            .filter_map(|r| r.path.as_ref())
            .flat_map(|p| p.edges())
            .collect();
        if let Some((_, start)) = &self.free {
            out.insert(start.edge);
        }
        // A route room keeps its route's roads (W5 (c): its corridor).
        if let Some(plan) = &self.plan {
            out.extend(plan.steps.iter().filter_map(|s| match s {
                ocw_world::path::Segment::Edge { edge, .. } => Some(*edge),
                _ => None,
            }));
        }
        out
    }

    /// A rider's free-ride path.
    pub fn path(&self, id: RiderId) -> Option<&RidePath> {
        self.riders.get(&id)?.path.as_ref()
    }

    /// What rider `id` rides along: off the road the terrain's track
    /// (spec §14 Phase 13A), else their path, or the route.
    pub fn track(&self, id: RiderId) -> &dyn Track {
        if let Some(t) = self.riders.get(&id).and_then(|r| r.off_road.as_ref()) {
            return t;
        }
        match self.path(id) {
            Some(p) => p,
            None => &self.route,
        }
    }

    /// [`Self::track`] with the rider at hand.
    fn track_of<'a>(&'a self, r: &'a Rider) -> &'a dyn Track {
        match (&r.off_road, &r.path) {
            (Some(t), _) => t,
            (None, Some(p)) => p,
            (None, None) => &self.route,
        }
    }

    /// Where rider `id` is off the road, if they are (spec §14 Phase 13A).
    pub fn off_road(&self, id: RiderId) -> Option<crate::offroad::OffRoadPose> {
        self.riders
            .get(&id)?
            .off_road
            .as_ref()
            .map(crate::offroad::OffRoadPose::of)
    }

    /// Whether riders may leave the roads here (spec §14 Phase 13A, Q8
    /// (a)): a free ride (no route plan, no event) on a world with ground.
    pub fn off_road_allowed(&self) -> bool {
        self.plan.is_none()
            && self.event.is_none()
            && self
                .free
                .as_ref()
                .is_some_and(|(n, _)| n.ground().is_some())
    }

    /// Event hosts must opt in explicitly, including for the start pen,
    /// group rides and time trials. This is a room rule, also for late joins.
    pub fn wild_allowed(&self) -> bool {
        self.event
            .as_ref()
            .is_none_or(|e| e.phase == event::Phase::Finished || e.allow_wild)
    }

    pub fn wild(&self, id: RiderId) -> bool {
        self.riders.get(&id).is_some_and(|r| r.wild)
    }

    /// Wild riders can leave the road band on a world with ground.
    /// Ordinary free rides also permit landing here (see [Self::off_road_allowed]).
    pub fn wild_terrain_allowed(&self) -> bool {
        self.wild_allowed()
            && self
                .free
                .as_ref()
                .is_some_and(|(n, _)| n.ground().is_some())
    }

    /// Number of physics ticks since the session started.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Session time in seconds.
    pub fn time_s(&self) -> f64 {
        self.tick as f64 * SIM_DT
    }

    pub fn rider_count(&self) -> usize {
        self.riders.len()
    }

    /// Adds a rider controlled by a client.
    pub fn add_rider(&mut self, name: impl Into<String>, profile: RiderProfile) -> RiderId {
        self.add_rider_choosing(name, profile, RingExit::default(), 0)
    }

    /// [`Self::add_rider`] with the rider's setting for roundabouts (spec
    /// 2.2.1 *Off the roundabout*) and the session's seed for the random
    /// ones ([`RingRule::of_rider`]): in force from the start, which may
    /// lie right before a roundabout.
    pub fn add_rider_choosing(
        &mut self,
        name: impl Into<String>,
        profile: RiderProfile,
        exit: RingExit,
        session_seed: u64,
    ) -> RiderId {
        let ring = RingRule::of_rider(exit, session_seed, self.next_id);
        self.insert(name.into(), profile, Control::Client, ring)
    }

    /// The rider's setting for roundabouts from now on: for those entered
    /// by step `from` of their path or a later one (`None`: all the way,
    /// a rejoin). `false` for an unknown rider and for bots.
    pub fn set_roundabout_exit(
        &mut self,
        id: RiderId,
        exit: RingExit,
        session_seed: u64,
        from: Option<u64>,
    ) -> bool {
        let Some(r) = self.riders.get_mut(&id) else {
            return false;
        };
        if r.control != Control::Client || r.wild {
            return false;
        }
        r.ring = RingRule::of_rider(exit, session_seed, id.0);
        if let Some(path) = &mut r.path {
            path.set_ring_rule(r.ring, from.unwrap_or(0));
        }
        true
    }

    /// The rider's setting for roundabouts.
    pub fn roundabout_exit(&self, id: RiderId) -> Option<RingExit> {
        self.riders.get(&id).map(|r| r.ring.exit)
    }

    /// Adds a server-side test rider ("bot") riding around `base_power_w`.
    pub fn add_bot(&mut self, name: impl Into<String>, base_power_w: f64) -> RiderId {
        self.add_bot_with(
            name,
            base_power_w,
            RiderProfile::default(),
            RiderLook::default(),
        )
    }

    /// Adds a bot riding a given physics profile, with a look.
    pub fn add_bot_with(
        &mut self,
        name: impl Into<String>,
        base_power_w: f64,
        profile: RiderProfile,
        look: RiderLook,
    ) -> RiderId {
        let id = self.insert(
            name.into(),
            profile,
            Control::Bot {
                base_power_w,
                steady: false,
            },
            RingRule::default(),
        );
        self.set_look(id, look);
        id
    }

    /// Sets a rider's cosmetic look (spec §2.5); false for unknown riders.
    /// A new character (spec §14 Phase 4, 4C) or kit design (Phase 8 T6)
    /// goes out once in a `RiderBuild` (the snapshots carry only the
    /// colours and the pattern).
    pub fn set_look(&mut self, id: RiderId, look: RiderLook) -> bool {
        match self.riders.get_mut(&id) {
            Some(r) => {
                r.build_changed |=
                    r.look.character != look.character || r.look.design != look.design;
                r.look = look;
                true
            }
            None => false,
        }
    }

    /// A rider's look (`None`: unknown rider).
    pub fn look(&self, id: RiderId) -> Option<RiderLook> {
        self.riders.get(&id).map(|r| r.look)
    }

    /// Marks a rider's power as virtual (keyboard, `sim.power`, the virtual
    /// trainer; spec §14 Phase 4, 4E): it earns no hearts.
    pub fn set_virtual_power(&mut self, id: RiderId, on: bool) {
        if let Some(r) = self.riders.get_mut(&id) {
            r.virtual_power = on;
        }
    }

    /// What a rider's ride counted so far (spec 14 Phase 4, 4O Q19): the
    /// work and climbing that earn hearts and the metres ridden with them.
    pub fn ride_totals(&self, id: RiderId) -> Option<(ocw_core::hearts::HeartsMeter, f64)> {
        self.riders.get(&id).map(|r| (r.meter, r.odometer_m))
    }

    /// The hearts a rider earned in this session (spec §14 Phase 4, 4E);
    /// 0 for unknown riders.
    pub fn hearts(&self, id: RiderId) -> u32 {
        self.riders.get(&id).map_or(0, |r| r.meter.hearts())
    }

    /// Replaces a rider's physics profile at once, with the stock bike
    /// (no parts); false for unknown riders. The workshop's bike goes
    /// through [`Session::set_bike`].
    pub fn set_profile(&mut self, id: RiderId, profile: RiderProfile) -> bool {
        let Some(r) = self.riders.get_mut(&id) else {
            return false;
        };
        r.build_changed |= r.build.is_some() || r.profile.bike != profile.bike;
        r.profile = profile;
        r.build = None;
        r.pending_bike = None;
        self.refresh_physics();
        true
    }

    /// The workshop's bike (spec §14 Phase 4, 4A, Q1, 4G): the frame's
    /// profile with the rider's weight and the bike's `build` (from the
    /// server's part table, [`crate::build::build`]). Applied at once
    /// outside events; an entrant of an event that is not over keeps the
    /// bike it started with and gets this one when the event ends (from
    /// the next start). `None` for unknown riders.
    pub fn set_bike(
        &mut self,
        id: RiderId,
        profile: RiderProfile,
        build: Option<Build>,
    ) -> Option<BikeApplied> {
        let in_event = self.in_event(id);
        let r = self.riders.get_mut(&id)?;
        let build = build.filter(|b| !b.is_stock()).map(Arc::new);
        if in_event {
            r.pending_bike = Some((profile, build));
            return Some(BikeApplied::AtNextStart);
        }
        r.profile = profile;
        r.build = build;
        r.pending_bike = None;
        r.build_changed = true;
        self.refresh_physics();
        Some(BikeApplied::Now)
    }

    /// A rider's bike build (`None`: the stock bike, or an unknown rider).
    pub fn rider_build(&self, id: RiderId) -> Option<&Build> {
        self.riders.get(&id)?.build.as_deref()
    }

    /// The riders whose build changed since the last call (for the
    /// reliable `RiderBuild` messages, sent on change only).
    pub fn take_build_changes(&mut self) -> Vec<RiderId> {
        self.riders
            .iter_mut()
            .filter_map(|(id, r)| std::mem::take(&mut r.build_changed).then_some(*id))
            .collect()
    }

    /// Whether `id` rides in an event that is not over.
    fn in_event(&self, id: RiderId) -> bool {
        self.event
            .as_ref()
            .is_some_and(|e| e.phase != event::Phase::Finished && e.entrant(id).is_some())
    }

    /// The race mode a rider rides under now: the event's for its
    /// entrants until it is over, else *Open* (free ride, single player).
    pub fn physics_mode(&self, id: RiderId) -> PhysicsMode {
        match &self.event {
            Some(e) if self.in_event(id) => e.physics,
            _ => PhysicsMode::Open,
        }
    }

    /// The organiser's race mode for the current event (`None`: by its
    /// kind, [`PhysicsMode::for_event`]).
    pub fn set_event_physics(&mut self, mode: Option<PhysicsMode>) {
        if let Some(ev) = &mut self.event {
            ev.physics = mode.unwrap_or_else(|| PhysicsMode::for_event(&ev.kind));
        }
        self.refresh_physics();
    }

    /// Every rider's physics under the mode in force; bike changes held
    /// back by an event apply once it is over.
    fn refresh_physics(&mut self) {
        let event = self
            .event
            .as_ref()
            .filter(|e| e.phase != event::Phase::Finished);
        for (id, r) in self.riders.iter_mut() {
            let entrant = event.filter(|e| e.entrant(*id).is_some());
            if entrant.is_none()
                && let Some((profile, build)) = r.pending_bike.take()
            {
                r.profile = profile;
                r.build = build;
                r.build_changed = true;
            }
            let mode = entrant.map_or(PhysicsMode::Open, |e| e.physics);
            r.effective = bike_build::effective(mode, &r.profile, r.build.as_deref());
        }
    }

    /// The name a rider rides under (the name tag the others see).
    pub fn rider_name(&self, id: RiderId) -> Option<&str> {
        self.riders.get(&id).map(|r| r.name.as_str())
    }

    /// Renames a rider (dev tools; the name tag and the standings).
    pub fn rename(&mut self, id: RiderId, name: impl Into<String>) -> bool {
        match self.riders.get_mut(&id) {
            Some(r) => {
                r.name = name.into();
                // A rider who joined the held field under another name
                // (the server checks names after joining).
                if let Some(e) = self
                    .event
                    .as_mut()
                    .and_then(|ev| ev.entrants.iter_mut().find(|e| e.id == id))
                {
                    e.name = r.name.clone();
                }
                true
            }
            None => false,
        }
    }

    /// Puts a bot in a fixed lane (`lateral` m from the riding line,
    /// spec 5.2.1 *Riding line*; within the road) at once and keeps it
    /// there, also in an event's start formation. False for non-bots.
    pub fn set_bot_lane(&mut self, id: RiderId, lateral: f64) -> bool {
        let Some(r) = self.riders.get(&id) else {
            return false;
        };
        if !matches!(r.control, Control::Bot { .. }) {
            return false;
        }
        let d = r.state.distance;
        let track = self.track(id);
        let line = ride::line(track, d);
        let limit = physics::road_limit(track, d);
        let r = self.riders.get_mut(&id).expect("checked");
        let lateral_offset = limit.clamp(line + lateral);
        let lane = lateral_offset - line;
        r.lane = Some(lane);
        r.line_m = line;
        r.state.lateral_offset = lateral_offset;
        r.state.heading = 0.0;
        r.steering = Steering::Auto(lane);
        true
    }

    /// A bot's base (average) power in watts; `None` for non-bots.
    pub fn bot_base_power(&self, id: RiderId) -> Option<f64> {
        match self.riders.get(&id)?.control {
            Control::Bot { base_power_w, .. } => Some(base_power_w),
            _ => None,
        }
    }

    /// Sets a bot's base power; `steady`: exactly that power, without the
    /// gentle variation (comparisons of two bikes). False for non-bots.
    pub fn set_bot_power(&mut self, id: RiderId, watts: f64, steady: bool) -> bool {
        match self.riders.get_mut(&id) {
            Some(r) if matches!(r.control, Control::Bot { .. }) => {
                r.control = Control::Bot {
                    base_power_w: watts.max(0.0),
                    steady,
                };
                true
            }
            _ => false,
        }
    }

    fn insert(
        &mut self,
        name: String,
        profile: RiderProfile,
        control: Control,
        ring: RingRule,
    ) -> RiderId {
        let id = RiderId(self.next_id);
        self.next_id += 1;
        // Start formation (spec §6.1): the first free slot; the front row's
        // centre is kept for a client rider, who joins after the bots.
        let first = match control {
            Control::Client => 0,
            Control::Bot { .. } | Control::Echo => 1,
        };
        let width = self.start_width();
        // Before the ride starts the field lines up slot by slot (an
        // Echo rider rides beside its owner and takes no slot, spec 7
        // *Echo bot*); once it runs, a rider joining later takes the first
        // formation place at the start nobody stands on now (spec 6.1
        // *One start place*).
        let (slot, back, rel) = if self.tick == 0 || control == Control::Echo {
            let slot = (first..)
                .find(|s| {
                    !self
                        .riders
                        .values()
                        .any(|r| r.slot == *s && r.control != Control::Echo)
                })
                .expect("a free slot");
            let (back, rel) = formation_slot(slot, width);
            (slot, back, rel)
        } else {
            self.free_start_place(first, None)
        };
        // Before the ride starts, move the whole formation forward if its
        // last row would start before the road begins.
        if self.tick == 0 && control != Control::Echo {
            let needed = (back - self.room_behind()).min(self.room_ahead());
            if needed > self.front_shift_m {
                self.front_shift_m = needed;
                let spots: Vec<(RiderId, usize)> = self
                    .riders
                    .iter()
                    .filter(|(_, r)| r.control != Control::Echo)
                    .map(|(id, r)| (*id, r.slot))
                    .collect();
                for (other, s) in spots {
                    let (path, distance) =
                        self.start_spot(formation_slot(s, width).0, self.riders[&other].ring);
                    let path = if matches!(self.riders[&other].control, Control::Bot { .. }) {
                        self.bot_on_roads(path, distance)
                    } else {
                        path
                    };
                    let r = self.riders.get_mut(&other).expect("listed rider");
                    r.state.distance = distance;
                    if path.is_some() {
                        r.path = path;
                        r.path_reset = true;
                        r.path_changed = None;
                    }
                }
            }
        }
        let (path, distance, line, rel) = self.start_pose(back, rel, width, ring);
        let path = if matches!(control, Control::Bot { .. }) {
            self.bot_on_roads(path, distance)
        } else {
            path
        };
        let lateral_offset = line + rel;
        let (steer, avoid) = start_steering(control, false, rel, lateral_offset);
        self.riders.insert(
            id,
            Rider {
                name,
                profile,
                build: None,
                effective: profile,
                pending_bike: None,
                build_changed: false,
                lane: None,
                look: RiderLook::default(),
                state: RiderState {
                    distance,
                    lateral_offset,
                    ..Default::default()
                },
                input: RiderInput::default(),
                last_input_seq: 0,
                control,
                echo_of: None,
                steering: steer,
                line_m: line,
                wild: false,
                scraping: false,
                brake_s: 0.0,
                last_steer_seq: 0,
                path_reset: path.is_some(),
                path,
                ring,
                turns: Vec::new(),
                last_turn_seq: 0,
                last_u_turn_s: None,
                path_changed: None,
                slot,
                god: None,
                off_road: None,
                route_left: None,
                crash: None,
                bump: None,
                avoid,
                skid: Default::default(),
                leaf_wobble: 0.0,
                mistake_until: 0,
                mistake_drift: 0.0,
                joined_tick: self.tick,
                solid: control != Control::Client,
                meter: Default::default(),
                odometer_m: 0.0,
                virtual_power: false,
                damage: crate::damage::Damage::fresh(),
                damage_changed: false,
                restarts: 0,
                start_hold: None,
            },
        );
        self.join_held_field(id);
        id
    }

    /// A rider who joined while an event holds its field (the start pen,
    /// spec 6.2 *Start pen*) is in it: in the next place of the start
    /// formation, behind everyone already there. The Echo rider is in no
    /// event.
    fn join_held_field(&mut self, id: RiderId) {
        let Some(r) = self.riders.get(&id) else {
            return;
        };
        if r.control == Control::Echo {
            return;
        }
        let name = r.name.clone();
        let Some(ev) = self.event.as_mut() else {
            return;
        };
        let slot = ev.entrants.len();
        let start_line = ev.start_line_m;
        if !ev.join(id, name) {
            return;
        }
        let (back, lateral) = formation_slot(slot, self.start_width());
        self.place(id, slot, (start_line - back).max(0.0), lateral);
        self.refresh_physics();
    }

    /// The start pose `back` metres behind the formation's front at the
    /// formation offset `rel` (from the riding line, before
    /// [`formation_fit`]): the path, distance, riding line and fitted
    /// offset.
    fn start_pose(
        &self,
        back: f64,
        rel: f64,
        width: f64,
        ring: RingRule,
    ) -> (Option<RidePath>, f64, f64, f64) {
        let (path, distance) = self.start_spot(back, ring);
        let line = match &path {
            Some(p) => ride::line(p, distance),
            None => ride::line(&self.route, distance),
        };
        (path, distance, line, formation_fit(rel, width, line))
    }

    /// Whether nobody stands or rides on the formation place `(back,
    /// rel)` now (riders other than `except`; unicorns in the air and Echo
    /// riders – they ride beside their owners, spec 7 *Echo bot* – do
    /// not count): no other bike closer than [`START_CLEAR_ALONG_M`] along
    /// and [`START_CLEAR_ACROSS_M`] across.
    fn spot_is_free(&self, (back, rel): (f64, f64), except: Option<RiderId>) -> bool {
        let counts = |r: &Rider| r.control != Control::Echo;
        if !self.riders.values().any(counts) {
            return true;
        }
        let width = self.start_width();
        let (path, distance, line, rel) = self.start_pose(back, rel, width, RingRule::default());
        let here = match &path {
            Some(p) => p.sample(distance),
            None => self.route.sample(distance),
        };
        let at = here.offset_position(line + rel);
        let (fwd, right) = (here.direction, here.right());
        !self.riders.iter().any(|(id, r)| {
            if Some(*id) == except || r.god.is_some() || !counts(r) {
                return false;
            }
            let p = self
                .track(*id)
                .sample(r.state.distance)
                .offset_position(r.state.lateral_offset);
            let d = [p[0] - at[0], p[2] - at[2]];
            let along = d[0] * fwd[0] + d[1] * fwd[1];
            let across = d[0] * right[0] + d[1] * right[1];
            along.abs() < START_CLEAR_ALONG_M && across.abs() < START_CLEAR_ACROSS_M
        })
    }

    /// The first free place of the start formation for a rider joining
    /// (or restarting) while the ride runs: (slot, metres behind the
    /// formation's front – negative: ahead of it –, formation offset).
    /// The rows go back from the start as far as the road allows, then
    /// forward of it ([`Session::room_behind`], [`Session::room_ahead`]),
    /// so nobody is put on top of a rider standing there; slot `first`
    /// first (0: the front row's centre). With every place taken, the
    /// last one tried.
    fn free_start_place(&self, first: usize, except: Option<RiderId>) -> (usize, f64, f64) {
        let width = self.start_width();
        let row = formation_row(width).len();
        let behind_rows = (((self.room_behind() + self.front_shift_m) / FORMATION_ROW_GAP_M + 1e-9)
            .floor() as usize
            + 1)
        .min(START_ROWS_MAX);
        let ahead_rows = (self.room_ahead() / FORMATION_ROW_GAP_M + 1e-9)
            .floor()
            .min(START_ROWS_MAX as f64) as usize;
        let mut last = None;
        for slot in first..row * (behind_rows + ahead_rows) {
            let (back, rel) = formation_slot(slot, width);
            let k = slot / row;
            let back = if k < behind_rows {
                back
            } else {
                self.front_shift_m - (k - behind_rows + 1) as f64 * FORMATION_ROW_GAP_M
            };
            if self.spot_is_free((back, rel), except) {
                return (slot, back, rel);
            }
            last = Some((slot, back, rel));
        }
        last.unwrap_or_else(|| {
            let (back, rel) = formation_slot(first, width);
            (first, back, rel)
        })
    }

    /// Restarts a client rider's ride (spec 6.1 *Restart on a server*):
    /// back to the session's start place, standing, in the first free
    /// place of the start formation there, on a new path (the clients see
    /// a teleport: [`Session::restarts`] counts up), a ghost for the first
    /// seconds as a joining rider. Not during an event the rider rides
    /// in, nor as a unicorn. The hearts and the damage stay (they belong
    /// to the rider, not to the ride).
    pub fn restart_rider(&mut self, id: RiderId) -> Result<(), String> {
        let r = self.riders.get(&id).ok_or("no such rider")?;
        if r.control != Control::Client {
            return Err("only riders restart".into());
        }
        if r.god.is_some() {
            return Err("land the unicorn first, then restart".into());
        }
        if self.in_event(id) {
            return Err("not during an event you ride in: restart when it is over".into());
        }
        let width = self.start_width();
        let ring = r.ring;
        let (slot, back, rel) = self.free_start_place(0, Some(id));
        let (path, distance, line, rel) = self.start_pose(back, rel, width, ring);
        let lateral_offset = line + rel;
        let (steering, avoid) = start_steering(Control::Client, false, rel, lateral_offset);
        let tick = self.tick;
        let r = self.riders.get_mut(&id).expect("checked");
        r.state = RiderState {
            distance,
            lateral_offset,
            ..Default::default()
        };
        r.line_m = line;
        r.steering = steering;
        r.avoid = avoid;
        r.slot = slot;
        if path.is_some() {
            r.path = path;
            r.path_reset = true;
        }
        r.path_changed = None;
        r.turns.clear();
        r.last_u_turn_s = None;
        r.off_road = None;
        r.crash = None;
        r.bump = None;
        r.wild = false;
        r.scraping = false;
        r.route_left = None;
        r.skid = Default::default();
        r.leaf_wobble = 0.0;
        r.mistake_until = 0;
        r.mistake_drift = 0.0;
        r.joined_tick = tick;
        r.solid = false;
        r.restarts = r.restarts.wrapping_add(1);
        Ok(())
    }

    /// How often a rider restarted their ride (spec 6.1 *Restart on a
    /// server*; 0 for unknown riders): in the snapshots, so the clients
    /// show the jump to the start as a teleport.
    pub fn restarts(&self, id: RiderId) -> u32 {
        self.riders.get(&id).map_or(0, |r| r.restarts)
    }

    /// Road width at the start point.
    fn start_width(&self) -> f64 {
        match &self.free {
            // A route that starts off the road: its track (2.7 Q1 (b)).
            Some((net, _)) if self.plan.is_some() => {
                self.plan.as_ref().expect("checked").start_width_m(net)
            }
            Some((net, s)) => net.edge(s.edge).width_m,
            None => self.route.road_width_m(),
        }
    }

    /// Road behind the start point the formation can use (m): on a route
    /// back to its beginning (loops too, so distances stay positive), in
    /// free ride back to the start edge's end; none in a route ride on the
    /// road graph (the route begins there).
    fn room_behind(&self) -> f64 {
        match &self.free {
            Some(_) if self.plan.is_some() => 0.0,
            Some((net, s)) => {
                let len = net.geometry(s.edge).length();
                if s.forward {
                    s.offset_m.max(0.0)
                } else {
                    (len - s.offset_m).max(0.0)
                }
            }
            None => self.start_m,
        }
    }

    /// Road ahead of the start point the formation may be moved onto (m).
    fn room_ahead(&self) -> f64 {
        match &self.free {
            Some(_) if self.plan.is_some() => self.plan.as_ref().map_or(0.0, |p| p.length_m()),
            Some((net, s)) => {
                let len = net.geometry(s.edge).length();
                if s.forward {
                    (len - 1.0 - s.offset_m).max(0.0)
                } else {
                    (s.offset_m - 1.0).max(0.0)
                }
            }
            None if self.route.is_loop() => f64::INFINITY,
            None => (self.route.length() - self.start_m).max(0.0),
        }
    }

    /// Where a rider `back` metres behind the formation's front starts:
    /// their free-ride path (starting there, on the start edge; in a route
    /// ride at the route's start) and their distance. Never before the road
    /// begins.
    fn start_spot(&self, back: f64, ring: RingRule) -> (Option<RidePath>, f64) {
        let behind = (back - self.front_shift_m).min(self.room_behind());
        match &self.free {
            Some((net, _)) if self.plan.is_some() => {
                let plan = self.plan.as_ref().expect("checked");
                let d = (-behind).max(0.0);
                let mut p =
                    RidePath::on_route(net.clone(), plan.clone(), 0.0, 0).with_ring_rule(ring);
                p.extend(d, &mut |j| j.default);
                (Some(p), d)
            }
            Some((net, s)) => {
                let offset = if s.forward {
                    s.offset_m - behind
                } else {
                    s.offset_m + behind
                };
                let mut p = RidePath::start(net.clone(), s.edge, offset, s.forward, 0.0, 0)
                    .with_ring_rule(ring);
                p.extend(0.0, &mut |j| j.default);
                (Some(p), 0.0)
            }
            None => (None, (self.start_m - behind).max(0.0)),
        }
    }

    /// Takes a rider off the road – and its Echo rider with it (spec 7
    /// *Echo bot*).
    pub fn remove_rider(&mut self, id: RiderId) -> bool {
        self.remove_echo(id);
        self.riders.remove(&id).is_some()
    }

    /// The Echo rider of `owner` (spec 7 *Echo bot*), if it has one.
    pub fn echo_of(&self, owner: RiderId) -> Option<RiderId> {
        self.riders
            .iter()
            .find(|(_, r)| r.control == Control::Echo && r.echo_of == Some(owner))
            .map(|(id, _)| *id)
    }

    /// Whose Echo rider `id` is (`None`: not an Echo rider).
    pub fn echo_owner(&self, id: RiderId) -> Option<RiderId> {
        self.riders
            .get(&id)
            .filter(|r| r.control == Control::Echo)
            .and_then(|r| r.echo_of)
    }

    /// Every Echo rider with its owner: (echo, owner).
    pub fn echoes(&self) -> Vec<(RiderId, RiderId)> {
        self.riders
            .iter()
            .filter(|(_, r)| r.control == Control::Echo)
            .filter_map(|(id, r)| Some((*id, r.echo_of?)))
            .collect()
    }

    /// Puts `owner`'s Echo rider on the road (one per owner; spec 7 *Echo
    /// bot*): it rides beside its owner ([`echo_place`]) from now on, with
    /// the fixed Echo look ([`RiderLook::echo`]). Asked again it stays.
    /// Returns its id; `None` for an unknown owner or an Echo rider.
    pub fn place_echo(&mut self, name: &str, owner: RiderId) -> Option<RiderId> {
        let o = self.riders.get(&owner)?;
        if o.control == Control::Echo {
            return None;
        }
        if let Some(id) = self.echo_of(owner) {
            return Some(id);
        }
        let id = self.insert(
            name.into(),
            RiderProfile::default(),
            Control::Echo,
            RingRule::default(),
        );
        let r = self.riders.get_mut(&id).expect("just inserted");
        r.echo_of = Some(owner);
        // Set directly: the look is no build change anyone is told of.
        r.look = RiderLook::echo();
        r.solid = false;
        r.path = None;
        r.path_reset = false;
        self.follow_echoes();
        Some(id)
    }

    /// Takes `owner`'s Echo rider off the road; whether there was one.
    pub fn remove_echo(&mut self, owner: RiderId) -> bool {
        match self.echo_of(owner) {
            Some(id) => self.riders.remove(&id).is_some(),
            None => false,
        }
    }

    /// Every Echo rider rides beside its owner (spec 7 *Echo bot*): the
    /// owner's state [`echo_place`] behind and beside, its speed, heading
    /// and pedalling, on a copy of its free-ride path (copied again when
    /// the owner's changes). So it follows a teleport or a restart at once
    /// and stops when the owner stops. An owner off the road or flying
    /// leaves it waiting where it is.
    fn follow_echoes(&mut self) {
        let overtake_left = self.overtake_left();
        for (echo, owner) in self.echoes() {
            let Some(o) = self.riders.get(&owner) else {
                continue;
            };
            if o.off_road.is_some() || o.god.is_some() {
                if let Some(e) = self.riders.get_mut(&echo) {
                    e.state.speed = 0.0;
                }
                continue;
            }
            let state = o.state;
            let restarts = o.restarts;
            let wild = o.wild;
            let power = o.input.power_w;
            let cadence = o.input.cadence_rpm;
            let span = match &o.path {
                Some(p) => p.road_span_at(state.distance),
                None => self.route.road_span_at(state.distance),
            };
            // Across the drawn road, from its middle.
            let mid = span.mid();
            let (behind, lateral) =
                echo_place(state.lateral_offset - mid, span.width(), overtake_left);
            let lateral = lateral + mid;
            let reset = o.path.is_some() && o.path_reset;
            let changed = o.path_changed;
            let path = o.path.clone();
            let distance = (state.distance - behind).max(0.0);
            let line = match &path {
                Some(p) => ride::line(p, distance),
                None => ride::line(&self.route, distance),
            };
            let Some(e) = self.riders.get_mut(&echo) else {
                continue;
            };
            match path {
                Some(p) => {
                    if reset || e.path.is_none() {
                        e.path_reset = true;
                        e.path_changed = None;
                        e.path = Some(p);
                    } else if let Some(i) = changed {
                        e.path_changed = Some(e.path_changed.map_or(i, |c| c.min(i)));
                        e.path = Some(p);
                    }
                }
                None => e.path = None,
            }
            e.state = RiderState {
                distance,
                lateral_offset: lateral,
                ..state
            };
            e.line_m = line;
            // A restart of the owner is one of its Echo rider too: the
            // clients draw both at the start at once (spec 6.1).
            // A private Echo follows the same physical frame as its owner.
            e.wild = wild;
            e.restarts = restarts;
            e.steering = Steering::Auto(lateral - line);
            e.input = RiderInput {
                power_w: power,
                cadence_rpm: cadence,
                ..RiderInput::default()
            };
        }
    }

    /// Applies a client input. Inputs with a sequence number not newer than the
    /// last applied one are ignored (reordered or replayed packets, spec §6.4).
    pub fn apply_input(&mut self, id: RiderId, seq: u32, input: RiderInput) -> bool {
        match self.riders.get_mut(&id) {
            Some(r) if r.control == Control::Client && seq > r.last_input_seq => {
                r.last_input_seq = seq;
                // Down to the reverse's floor (spec 3.2 *Negative watts
                // reverse*): a negative power backs the rider.
                let power_w = if input.power_w.is_finite() {
                    input.power_w.max(crate::physics::MIN_POWER_W)
                } else {
                    0.0
                };
                r.input = RiderInput { power_w, ..input };
                true
            }
            _ => false,
        }
    }

    /// Steering intent of a client rider: the offset from the riding line
    /// to move to (spec 5.2.1 *Riding line*; 0 = the line), clamped so the
    /// target stays on the road (spec §6.1: clients send intents, the
    /// server moves the rider). Stale sequence numbers and bots are
    /// ignored.
    pub fn set_lateral_target(&mut self, id: RiderId, seq: u32, target_m: f64) -> bool {
        let Some(r) = self.riders.get(&id) else {
            return false;
        };
        let d = r.state.distance;
        let (limit, line) = match &r.path {
            Some(p) => (physics::road_limit(p, d), ride::line(p, d)),
            None => (
                physics::road_limit(&self.route, d),
                ride::line(&self.route, d),
            ),
        };
        let r = self.riders.get_mut(&id).expect("checked");
        if r.control == Control::Client && seq > r.last_steer_seq {
            r.last_steer_seq = seq;
            r.steering = Steering::Auto(ride::clamp_offset(target_m, line, limit));
            true
        } else {
            false
        }
    }

    /// Lean steering intent of a client rider (the arrow keys): rides a
    /// curve with this lean (rad, positive = right) until it is 0 again.
    /// Same sequence numbers as [`Session::set_lateral_target`].
    pub fn set_lean(&mut self, id: RiderId, seq: u32, lean_rad: f64) -> bool {
        match self.riders.get_mut(&id) {
            Some(r) if r.control == Control::Client && seq > r.last_steer_seq => {
                r.last_steer_seq = seq;
                r.steering = Steering::Lean(lean_rad);
                true
            }
            _ => false,
        }
    }

    /// Switch just this rider between route guidance and free steering.
    /// A repeated steering sample must never rebuild the road or advance
    /// the saved position in the route.
    pub fn set_wild(&mut self, id: RiderId, wild: bool) -> bool {
        if wild && !self.wild_allowed() {
            return false;
        }
        let Some(r) = self
            .riders
            .get_mut(&id)
            .filter(|r| r.control == Control::Client)
        else {
            return false;
        };
        let wild = wild || r.off_road.is_some();
        if r.wild == wild {
            return true;
        }
        r.wild = wild;
        r.turns.clear();
        if let Some(path) = &mut r.path {
            let (d, speed) = (r.state.distance, r.state.speed);
            if wild {
                r.route_left = path.route_state_before(d);
                path.change_guidance(d, speed, None, None, RingRule::default());
            } else {
                path.change_guidance(d, speed, self.plan.clone(), r.route_left.take(), r.ring);
            }
            // Upon leaving wild, start path replication anew. No edit may
            // refer to steps that the other clients have never received.
            r.path_reset = true;
            r.path_changed = None;
        }
        true
    }

    /// Exit choice of a client rider for `junction` (spec §6.5); `None` =
    /// no choice (the default). Applied at that junction's lock point; a
    /// choice for one junction leaves the others' alone; stale sequence
    /// numbers are ignored.
    pub fn set_turn(
        &mut self,
        id: RiderId,
        seq: u32,
        junction: ocw_world::graph::VertexId,
        choice: Option<TurnChoice>,
    ) -> bool {
        match self.riders.get_mut(&id) {
            Some(r)
                if r.control == Control::Client
                    && !r.wild
                    && r.path.is_some()
                    && seq > r.last_turn_seq =>
            {
                r.last_turn_seq = seq;
                freeride::set_pending(&mut r.turns, junction, choice);
                true
            }
            _ => false,
        }
    }

    /// A junction choice that reached the server after it locked that
    /// junction (spec 6.2.1 P2), or a change after the lock (spec 2.2.1,
    /// *Changeable until the last moment*: an exit locked early for its
    /// slow-down, changed to one whose own lock point is still ahead):
    /// while the rider is still more than [`RELOCK_MARGIN_M`] before the
    /// junction (the rounded corner starts at most 10 m before it) and the
    /// client made the choice before the new exit's lock point
    /// (`chosen_at_m`, with [`RELOCK_TOLERANCE_M`]), the junction is taken
    /// back and locks again with it – at once when the rider is past the
    /// new exit's lock point, else at that point (the choice is kept
    /// pending) – the path from there is replaced (a `PathUpdate` from
    /// that step), nothing moves, the rider is still on the shared road.
    /// Returns whether the path changed.
    pub fn relock_turn(
        &mut self,
        id: RiderId,
        junction: ocw_world::graph::VertexId,
        choice: Option<TurnChoice>,
        chosen_at_m: f64,
    ) -> bool {
        matches!(
            self.late_turn(id, junction, choice, Some(chosen_at_m)),
            LateTurn::Relocked
        )
    }

    /// [`Self::relock_turn`] saying what became of the choice (spec
    /// 6.2.1 P2, *A refused choice is logged*): still pending (its
    /// junction not locked yet, or beyond the server's path), re-locked,
    /// already the exit taken, or refused – with why and the numbers the
    /// server's log line gives. `chosen_at_m` `None`: the client did not
    /// say where it chose (an older client), so a locked junction is
    /// never re-locked.
    pub fn late_turn(
        &mut self,
        id: RiderId,
        junction: ocw_world::graph::VertexId,
        choice: Option<TurnChoice>,
        chosen_at_m: Option<f64>,
    ) -> LateTurn {
        let Some(r) = self.riders.get_mut(&id) else {
            return LateTurn::Pending;
        };
        if r.control != Control::Client || r.wild {
            return LateTurn::Pending;
        }
        let (d, v) = (r.state.distance, r.state.speed);
        let Some(path) = &mut r.path else {
            return LateTurn::Pending;
        };
        if path.end_vertex() == Some(junction) {
            return LateTurn::Pending;
        }
        let refusal = |reason: RefuseReason,
                       j: &ocw_world::network::Junction,
                       at: f64,
                       taken: usize,
                       lock_m: Option<f64>| {
            let chosen = freeride::exit_index(j, choice.as_ref());
            if chosen == taken {
                return LateTurn::Unchanged;
            }
            LateTurn::Refused(TurnRefusal {
                reason,
                junction,
                chosen: (j.exits[chosen].edge, j.exits[chosen].forward),
                taken: (j.exits[taken].edge, j.exits[taken].forward),
                junction_m: at,
                rider_m: d,
                speed: v,
                lock_m,
                chosen_at_m,
            })
        };
        let mut trial = path.clone();
        let Some((first, at)) = trial.unlock_junction(junction, d) else {
            // Not locked ahead: passed already (the choice came after the
            // rider rode through the junction), or not on the server's
            // path yet (it is kept and taken at its lock point).
            return match path
                .junctions_locked()
                .into_iter()
                .rev()
                .find(|(j, at, ..)| j.vertex == junction && *at <= d + 0.5)
            {
                // A "no choice" for a junction passed is not judged: the
                // route's default is not known here.
                Some((j, at, taken, _)) if choice.is_some() => {
                    refusal(RefuseReason::JunctionPassed, &j, at, taken, None)
                }
                Some(_) => LateTurn::Unchanged,
                None => LateTurn::Pending,
            };
        };
        // Locked at its lock point: the rider is past the earliest one
        // (with a margin for a slower rider now), not yet within the
        // margin of the junction, and the client chose before the new
        // exit's lock point.
        let Some((j, _)) = trial.next_junction().filter(|(j, _)| j.vertex == junction) else {
            return LateTurn::Pending;
        };
        let new = freeride::exit_index(&j, choice.as_ref());
        // The exit locked there: the same junction met the same way, the
        // nearest one (its step ends before the rounded corner).
        let arrival = trial.arrival();
        let taken = path
            .junctions_locked()
            .into_iter()
            .filter(|(lj, _, _, a)| lj.vertex == junction && Some(*a) == arrival)
            .min_by(|x, y| (x.1 - at).abs().total_cmp(&(y.1 - at).abs()))
            .and_then(|(lj, _, i, _)| {
                let e = &lj.exits[i];
                j.exits
                    .iter()
                    .position(|x| x.edge == e.edge && x.forward == e.forward)
            });
        if taken == Some(new) {
            return LateTurn::Unchanged;
        }
        let lock_new = ocw_world::path::exit_lock_distance(v, j.exits[new].angle_deg);
        let reason = if at - d <= RELOCK_MARGIN_M {
            Some(RefuseReason::TooClose)
        } else if at - d > ocw_world::path::lock_distance(v) + RELOCK_TOLERANCE_M {
            Some(RefuseReason::BeforeLockWindow)
        } else {
            match chosen_at_m {
                None => Some(RefuseReason::NoChosenAt),
                Some(c) if c > at - lock_new + RELOCK_TOLERANCE_M => {
                    Some(RefuseReason::ChosenAfterLockPoint)
                }
                Some(_) => None,
            }
        };
        if let Some(reason) = reason {
            // (A path that leaves the junction off the graph – a
            // turnaround, a route's off-road part – has no exit to name.)
            return match taken {
                Some(taken) => refusal(reason, &j, at, taken, Some(at - lock_new)),
                None => LateTurn::Pending,
            };
        }
        let mut pending = vec![];
        freeride::set_pending(&mut pending, junction, choice);
        freeride::advance_pending(&mut trial, d, v, &mut pending);
        if trial.segments_from(first) == path.segments_from(first) {
            return LateTurn::Unchanged;
        }
        // Used up here – or kept for the new exit's lock point.
        r.turns.retain(|c| c.junction != junction);
        r.turns.extend(pending);
        *path = trial;
        r.path_changed = Some(r.path_changed.map_or(first, |c| c.min(first)));
        LateTurn::Relocked
    }

    /// Manual U-turn of a free-ride rider (spec §2.2.2), at most every
    /// [`UTURN_INTERVAL_S`]. `from` is where the client turned (distance,
    /// speed); used when it is close to the server's state, so both build
    /// the same loop.
    pub fn u_turn(&mut self, id: RiderId, from: Option<(f64, f64)>) -> bool {
        let now = self.time_s();
        let Some(r) = self.riders.get_mut(&id) else {
            return false;
        };
        if r.wild || r.last_u_turn_s.is_some_and(|t| now - t < UTURN_INTERVAL_S) {
            return false;
        }
        let (d, v) = match from {
            Some((d, v)) if (d - r.state.distance).abs() < 10.0 => (d, v),
            _ => (r.state.distance, r.state.speed),
        };
        let Some(path) = &mut r.path else {
            return false;
        };
        match path.u_turn(d, v) {
            Some(i) => {
                r.path_changed = Some(r.path_changed.map_or(i, |c| c.min(i)));
                r.last_u_turn_s = Some(now);
                true
            }
            None => false,
        }
    }

    /// A wild rider asked to stop free steering on the terrain. Place
    /// them on the closest road first. Only leaving wild resumes guidance.
    pub fn rejoin_road(&mut self, id: RiderId) -> Result<(), String> {
        let r = self.riders.get(&id).ok_or("no such rider")?;
        let terrain = r.off_road.as_ref().ok_or("already on the road")?;
        let at = terrain
            .sample(r.state.distance)
            .offset_position(r.state.lateral_offset);
        if !self.teleport_to(id, at[0], at[2]) {
            return Err("no road to rejoin".into());
        }
        let r = self.riders.get_mut(&id).expect("checked");
        r.state.speed = 0.0;
        r.state.turn_curvature = 0.0;
        self.set_wild(id, false);
        Ok(())
    }

    /// Back to the route after leaving it (spec §2.2.1): the shortest way
    /// to the route is added to the rider's path. `from` is where the
    /// client asked (distance, speed), used when close to the server's
    /// state so both find the same way.
    pub fn rejoin_route(&mut self, id: RiderId, from: Option<(f64, f64)>) -> Result<(), String> {
        if self.wild(id) {
            return Err("leave wild mode before rejoining a route".into());
        }
        let r = self.riders.get_mut(&id).ok_or("no such rider")?;
        let (d, v) = match from {
            Some((d, v)) if (d - r.state.distance).abs() < 10.0 => (d, v),
            _ => (r.state.distance, r.state.speed),
        };
        let path = r.path.as_mut().ok_or("not riding a route")?;
        let i = path.rejoin_route(d, v)?;
        r.path_changed = Some(r.path_changed.map_or(i, |c| c.min(i)));
        r.turns.clear();
        Ok(())
    }

    /// Moves a rider to `distance` metres (dev command, local server
    /// only); the distance moved to, `None` for an unknown rider. In free
    /// ride only forwards along the path (junctions take their default
    /// exits on the way). On a route that ends, a distance past its end is
    /// clamped to the end ([`Track::finish`], where riders stop); a loop
    /// takes any distance (it is that many laps on).
    pub fn teleport(&mut self, id: RiderId, distance: f64) -> Option<f64> {
        let finish = self.route.finish();
        let r = self.riders.get_mut(&id)?;
        r.off_road = None;
        if !r.wild {
            r.route_left = None;
        }
        match &mut r.path {
            Some(path) => {
                if let Some(i) = path.extend(distance, &mut |j| j.default) {
                    r.path_changed = Some(r.path_changed.map_or(i, |c| c.min(i)));
                }
                r.state.distance = distance.max(path.begin_m());
            }
            None => {
                let d = distance.max(0.0);
                r.state.distance = finish.map_or(d, |end| d.min(end));
                if finish.is_some_and(|end| r.state.distance >= end) {
                    r.state.speed = 0.0;
                }
            }
        }
        Some(r.state.distance)
    }

    /// Moves a free-ride rider to the road nearest the point (x, z): a new
    /// path from there, in the direction `forward` along that edge (dev
    /// command).
    pub fn teleport_to(&mut self, id: RiderId, x: f64, z: f64) -> bool {
        let Some((net, _)) = &self.free else {
            return false;
        };
        let Some((edge, offset)) = net.nearest([x, z]) else {
            return false;
        };
        let net = net.clone();
        let Some(r) = self.riders.get_mut(&id) else {
            return false;
        };
        let forward = net.edge(edge).oneway.allows(true);
        let next = r.path.as_ref().map_or(0, RidePath::next_index);
        let d = r.state.distance;
        let mut path = RidePath::start(net, edge, offset, forward, d, next);
        if !r.wild {
            path = path
                .with_plan_after(self.plan.clone(), r.route_left.take())
                .with_ring_rule(r.ring);
        }
        path.extend(d, &mut |j| j.default);
        r.path = Some(path);
        r.path_reset = true;
        r.path_changed = None;
        r.off_road = None;
        r.state.lateral_offset = 0.0;
        r.state.heading = 0.0;
        true
    }

    /// Starts a client rider at the road nearest `p` (x, z) instead of the
    /// ride's start (spec 4.7.5 *A start picked in a room*): standing on
    /// the riding line, heading the way the road allows, a ghost for the
    /// first seconds as every joining rider. Only in a free ride, not in an
    /// event, not as a unicorn, and only with a road within `reach_m`.
    pub fn start_rider_at(&mut self, id: RiderId, p: [f64; 2], reach_m: f64) -> Result<(), String> {
        let r = self.riders.get(&id).ok_or("no such rider")?;
        if r.control != Control::Client {
            return Err("only riders choose their start".into());
        }
        if r.god.is_some() {
            return Err("land the unicorn first".into());
        }
        if self.in_event(id) {
            return Err("everyone in an event starts at its start".into());
        }
        let Some((net, _)) = self.free.as_ref().filter(|_| self.plan.is_none()) else {
            return Err("everyone on a route starts at its start".into());
        };
        if !(p[0].is_finite() && p[1].is_finite()) {
            return Err("not a place".into());
        }
        let far = || format!("no road within {:.0} km", reach_m / 1000.0);
        let (edge, offset, forward) = net.start_near(p).ok_or_else(far)?;
        let q = net.geometry(edge).point_at(offset);
        if (q[0] - p[0]).hypot(q[2] - p[1]) > reach_m {
            return Err(far());
        }
        let net = net.clone();
        let tick = self.tick;
        let r = self.riders.get_mut(&id).expect("checked");
        let next = r.path.as_ref().map_or(0, RidePath::next_index);
        let d = r.state.distance;
        let mut path = RidePath::start(net, edge, offset, forward, d, next).with_ring_rule(r.ring);
        path.extend(d, &mut |j| j.default);
        let line = ride::line(&path, d);
        let (steering, avoid) = start_steering(Control::Client, false, 0.0, line);
        r.state = RiderState {
            distance: d,
            lateral_offset: line,
            ..Default::default()
        };
        r.line_m = line;
        r.steering = steering;
        r.avoid = avoid;
        r.path = Some(path);
        r.path_reset = true;
        r.path_changed = None;
        r.route_left = None;
        r.turns.clear();
        r.last_u_turn_s = None;
        r.off_road = None;
        r.crash = None;
        r.bump = None;
        r.joined_tick = tick;
        r.solid = false;
        Ok(())
    }

    /// Puts rider `id` on the road graph from the terrain (spec §14 Phase
    /// 13A, [`crate::offroad::road_join`]): a new path from the join along
    /// the travel, the rider where they were beside the centre line.
    fn join_road(&mut self, id: RiderId, join: crate::offroad::Join) {
        let Some((net, _)) = &self.free else {
            return;
        };
        let net = net.clone();
        let Some(r) = self.riders.get_mut(&id) else {
            return;
        };
        let next = r.path.as_ref().map_or(0, RidePath::next_index);
        let d = r.state.distance;
        let mut path = RidePath::start(net, join.edge, join.offset_m, join.forward, d, next);
        if !r.wild {
            path = path
                .with_plan_after(self.plan.clone(), r.route_left.take())
                .with_ring_rule(r.ring);
        }
        path.extend(d, &mut |j| j.default);
        r.path = Some(path);
        r.path_reset = true;
        r.path_changed = None;
        r.turns.clear();
        r.off_road = None;
        r.state.lateral_offset = join.lateral_m;
        r.state.heading = join.heading;
    }

    /// Path changes for the shared broadcast. Wild riders report positions.
    pub fn take_path_changes(&mut self) -> Vec<PathChange> {
        self.take_path_changes_for(false)
    }

    /// Only legacy observers need a wild rider's physical road frame.
    /// Drain the dirty flags either way, without copying unused segments.
    pub fn take_path_changes_for(&mut self, legacy: bool) -> Vec<PathChange> {
        let mut out = Vec::new();
        for (id, r) in &mut self.riders {
            let Some(path) = &r.path else { continue };
            let changed = r.path_changed.take();
            let reset = std::mem::take(&mut r.path_reset)
                || changed.is_some_and(|i| i <= path.first_index());
            if r.wild && (!legacy || r.off_road.is_some()) {
                continue;
            }
            let first = if reset {
                path.first_index()
            } else if let Some(i) = changed {
                i
            } else {
                continue;
            };
            out.push(PathChange {
                rider: *id,
                reset,
                first_index: first,
                start_m: path.step_start_m(first).unwrap_or(0.0),
                segments: path.segments_from(first),
            });
        }
        out
    }

    /// Paths for a client that just joined.
    pub fn all_paths(&self) -> Vec<PathChange> {
        self.all_paths_for(false)
    }

    /// Same compatibility rule as [Self::take_path_changes_for].
    pub fn all_paths_for(&self, legacy: bool) -> Vec<PathChange> {
        self.riders
            .iter()
            // Even on the terrain, old clients require a road frame
            // before they will draw the rider at its off-road pose.
            .filter(|(_, r)| !r.wild || legacy)
            .filter_map(|(id, r)| {
                let p = r.path.as_ref()?;
                Some(PathChange {
                    rider: *id,
                    reset: true,
                    first_index: p.first_index(),
                    start_m: p.begin_m(),
                    segments: p.segments_from(p.first_index()),
                })
            })
            .collect()
    }

    /// The session weather's physics for the coming ticks (spec §14 Phase
    /// 9, S6): the game server sets it every tick from its weather (the
    /// state, the gust of the moment, the ground). It acts only while
    /// [`Session::weather_physics_on`].
    pub fn set_weather(&mut self, weather: Option<crate::weather::WeatherPhysics>) {
        self.weather = weather;
    }

    /// Each rider's own weather physics (spec 4.7.5 W6 (b): the regional
    /// weather at its place); riders without one ride the session's
    /// ([`Session::set_weather`]). Acts only while
    /// [`Session::weather_physics_on`].
    pub fn set_rider_weather(
        &mut self,
        weather: BTreeMap<RiderId, crate::weather::WeatherPhysics>,
    ) {
        self.rider_weather = weather;
    }

    /// The weather physics rider `id` rides in now (`None`: the weather
    /// does not affect the physics).
    pub fn rider_active_weather(&self, id: RiderId) -> Option<&crate::weather::WeatherPhysics> {
        self.rider_weather
            .get(&id)
            .or(self.weather.as_ref())
            .filter(|_| self.weather_physics_on())
    }

    /// The session's *weather affects physics* switch (spec §14 Phase 9,
    /// Q4: on in solo and free ride; off by default). Off, the physics are
    /// exactly those without weather.
    pub fn set_weather_physics(&mut self, on: bool) {
        self.weather_physics = on;
    }

    pub fn weather_physics_setting(&self) -> bool {
        self.weather_physics
    }

    /// Where leaves lie on the roads (spec 4.6.2 Q6; a free or route ride
    /// takes its network's).
    pub fn set_leaf_map(&mut self, map: Option<Arc<ocw_world::leaves::LeafMap>>) {
        self.leaf_map = map;
    }

    /// Whether the session knows where leaves lie (spec 4.6.2 Q6).
    pub fn has_leaf_map(&self) -> bool {
        self.leaf_map.is_some()
    }

    /// The season the leaves lie in (spec 4.6.2 Q6): the game server sets
    /// it from its clock (`crate::leaves::LeafSeason`).
    pub fn set_leaf_season(&mut self, day: Option<Arc<ocw_sky::season::SeasonDay>>) {
        self.leaf_day = day;
    }

    /// The map and the season of the wet leaves, when both are known.
    pub fn leaf_ground(&self) -> Option<crate::leaves::LeafGround> {
        Some(crate::leaves::LeafGround {
            map: self.leaf_map.clone()?,
            day: self.leaf_day.clone()?,
        })
    }

    /// Whether a group ride is running (no slides on wet leaves there,
    /// spec 4.6.2 Q6).
    pub fn group_ride_running(&self) -> bool {
        self.event.as_ref().is_some_and(|e| {
            e.phase != event::Phase::Finished && matches!(e.kind, EventKind::GroupRide { .. })
        })
    }

    /// The organiser's weather-physics rule for the current event (Q4: off
    /// unless enabled); `false` without an event.
    pub fn set_event_weather_physics(&mut self, on: bool) -> bool {
        match &mut self.event {
            Some(e) => {
                e.weather_physics = on;
                true
            }
            None => false,
        }
    }

    /// Whether the weather affects the physics now: the event's rule while
    /// an event is on (until it is finished), else the session's switch.
    pub fn weather_physics_on(&self) -> bool {
        match self
            .event
            .as_ref()
            .filter(|e| e.phase != event::Phase::Finished)
        {
            Some(e) => e.weather_physics,
            None => self.weather_physics,
        }
    }

    /// The weather's physics in force now (`None`: the weather does not
    /// affect the physics).
    pub fn active_weather(&self) -> Option<&crate::weather::WeatherPhysics> {
        self.weather.as_ref().filter(|_| self.weather_physics_on())
    }

    /// Advances the session by one physics tick.
    pub fn step(&mut self) {
        self.tick += 1;
        self.refresh_physics();
        let t = self.time_s();
        let held = self.event.as_ref().is_some_and(Event::holds);
        let drafting = self.event.as_ref().is_none_or(|e| e.kind.drafting());
        let group = match self.event.as_ref().map(|e| (e.kind, e.phase)) {
            Some((EventKind::GroupRide { target_w }, event::Phase::Running)) => {
                let (bots, clients): (Vec<_>, Vec<_>) = self
                    .riders
                    .values()
                    .filter(|r| r.control != Control::Echo)
                    .partition(|r| matches!(r.control, Control::Bot { .. }));
                let d = |v: Vec<&Rider>| v.iter().map(|r| r.state.distance).collect::<Vec<_>>();
                event::group_anchor(&d(bots), &d(clients)).map(|a| (target_w, a))
            }
            _ => None,
        };
        // Where everyone was, for the event's progress.
        let before: Vec<(RiderId, f64)> = match &self.event {
            None => Vec::new(),
            Some(_) => self
                .riders
                .iter()
                .filter(|(_, r)| r.control != Control::Echo)
                .map(|(id, r)| (*id, r.state.distance))
                .collect(),
        };
        // Collisions (spec §14 Phase 12): the model in force, autodrive
        // avoidance for every autodrive rider and bot, chaotic bots.
        let mode = self.collision_mode();
        let avoid_on = mode.on() && !held;
        let chaotic = avoid_on && self.chaotic_bots_on();
        let overtake_left = self.overtake_left();
        let tick = self.tick;
        let loop_m = (self.free.is_none() && self.route.is_loop()).then(|| self.route.length());
        let session_weather = self.active_weather().copied();
        // Drafting and avoidance use everyone's position at the start of
        // the tick (in free ride also where on the road graph they are).
        // Riders in god mode fly: they draft nobody and nobody drafts them.
        let mut scratch = std::mem::take(&mut self.scratch);
        let Scratch {
            positions,
            on_edge,
            mapped,
            others,
        } = &mut scratch;
        let everyone = self
            .riders
            .iter()
            .filter(|(_, r)| r.god.is_none() && r.control != Control::Echo)
            .map(|(id, r)| {
                // Off the road nobody shares a road with the rider.
                let at = match r.off_road {
                    Some(_) => None,
                    None => r.path.as_ref().and_then(|p| p.locate(r.state.distance)),
                };
                // The line it steers to, across the road.
                let lane = match r.steering {
                    Steering::Auto(t) => r.line_m + t,
                    Steering::Lean(_) => r.state.lateral_offset,
                };
                Pos {
                    id: *id,
                    distance: r.state.distance,
                    lateral: r.state.lateral_offset,
                    at,
                    speed: r.state.speed,
                    target: r.avoid.pass_m.unwrap_or(lane),
                    fallen: r.crash.is_some(),
                }
            });
        positions.clear();
        positions.extend(everyone);
        on_edge.clear();
        on_edge.extend(
            positions
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.at.map(|(edge, forward, _)| ((edge, forward), i))),
        );
        on_edge.sort_unstable();
        let mut edge_hits: Vec<(RiderId, f64, f64)> = Vec::new();
        // Skids on a slippery road (S6 grip → 12B): the wobble when a
        // slide begins and the falls, applied after the loop.
        let mut skids: Vec<(RiderId, crate::collide::Response)> = Vec::new();
        // Damage (spec §14 Phase 12E): its effects on the virtual rider,
        // the stops, the recovery; the entrants of an event that is not over.
        let damage_on = self.damage_on();
        let damage_rules = self.event_damage_rules();
        let entrants: Vec<RiderId> = self
            .event
            .as_ref()
            .filter(|e| e.phase != event::Phase::Finished)
            .map(|e| {
                e.entrants
                    .iter()
                    .filter(|x| x.finish_s.is_none() && !x.dnf)
                    .map(|x| x.id)
                    .collect()
            })
            .unwrap_or_default();
        let mut abandons: Vec<(RiderId, event::DnfReason)> = Vec::new();
        // Wet leaves on the road (spec 4.6.2 Q6): a little speed and a
        // wobble for everyone; with damage on, never in group rides, a
        // slide in a corner for client riders.
        let leaves = self.leaf_ground();
        let leaf_slides =
            damage_on && mode == crate::collide::Mode::Full && !self.group_ride_running();
        // Riding off the road (spec §14 Phase 13A): free rides on a world
        // with ground; who reached a road joins it after the loop.
        let off_ground = self
            .wild_terrain_allowed()
            .then(|| self.free.as_ref().and_then(|(n, _)| n.ground().cloned()))
            .flatten();
        let net = self.free.as_ref().map(|(n, _)| n.clone());
        let mut joins: Vec<(RiderId, crate::offroad::Join)> = Vec::new();
        let bots_wait = self.bots_wait_for_start && self.riders.values().any(|r| r.held(tick));
        for (id, rider) in &mut self.riders {
            let d = rider.state.distance;
            // The rider's own weather (W6 (b)), else the session's.
            let weather = session_weather
                .is_some()
                .then(|| self.rider_weather.get(id).copied().or(session_weather))
                .flatten();
            if rider.control == Control::Echo {
                // The Echo rider follows its owner after the loop.
                continue;
            }
            if rider.god.is_some() {
                // God mode: out of the physics, the road position frozen.
                rider.state.speed = 0.0;
                continue;
            }
            if held {
                // Countdown: the field waits at the start line.
                rider.state.speed = 0.0;
                continue;
            }
            if rider.held(tick) || (bots_wait && matches!(rider.control, Control::Bot { .. })) {
                // The client still loads the ride: at the start place,
                // passed through by the others.
                rider.state.speed = 0.0;
                rider.joined_tick = tick;
                continue;
            }
            rider.start_hold = None;
            if let Some(t) = rider.off_road.take() {
                // Off the road (spec §14 Phase 13A): pushes since the last
                // tick folded into the track, then one tick on the terrain.
                let t = crate::offroad::normalize(&mut rider.state, &t);
                rider.off_road = Some(t.clone());
                if rider.crash.is_some() {
                    collisions::crash_tick(rider, tick, physics::WILD_LIMIT_M.into());
                    continue;
                }
                let fx = if damage_on {
                    rider.damage.effects()
                } else {
                    crate::damage::Effects::NONE
                };
                let steering = match rider.steering {
                    Steering::Lean(l) => Steering::Lean(l * fx.lean_factor),
                    s => s,
                };
                let braking = rider.input.brake || fx.held;
                let controls = Controls {
                    steering,
                    wild: true,
                    braking,
                    brake_s: rider.brake_s,
                };
                rider.brake_s = crate::prediction::next_brake_s(braking, rider.brake_s);
                let (next, rise) = crate::offroad::tick(
                    &mut rider.state,
                    &t,
                    &fx.profile(&rider.effective),
                    fx.power(rider.input.power_w),
                    controls,
                    &mut rider.scraping,
                    1.0,
                    weather.as_ref(),
                    SIM_DT,
                );
                if let Some(c) = fx.speed_cap
                    && rider.state.speed > c
                {
                    rider.state.speed = c;
                }
                // Hearts by the work, as on the road (Q9 (a)); the climb is
                // the terrain's rise.
                let blocked = match rider.control {
                    Control::Client if rider.virtual_power => Some(NoHearts::VirtualPower),
                    Control::Client if fx.held => Some(NoHearts::Down),
                    Control::Client => None,
                    Control::Bot { .. } | Control::Echo => Some(NoHearts::Bot),
                };
                rider.meter.add(rider.input.power_w, SIM_DT, rise, blocked);
                if blocked.is_none() && rider.state.speed.is_finite() {
                    rider.odometer_m += rider.state.speed.max(0.0) * SIM_DT;
                }
                // Onto a road: back to riding along the road graph.
                if let Some(net) = &net {
                    let p = next.sample(rider.state.distance);
                    if let Some(j) = crate::offroad::road_join(
                        net,
                        [p.position[0], p.position[2]],
                        p.position[1],
                        next.direction(),
                    ) {
                        joins.push((*id, j));
                    }
                }
                rider.off_road = Some(next);
                if damage_on
                    && let Some(reason) =
                        damage::damage_tick(rider, entrants.contains(id), damage_rules)
                {
                    abandons.push((*id, reason));
                }
                continue;
            }
            // Free ride: extend the path, lock the next junction's exit.
            if let Some(path) = &mut rider.path {
                let changed = match rider.control {
                    Control::Bot { .. } => {
                        let seed = (u64::from(id.0) << 40) ^ (d / 50.0) as u64;
                        path.extend_at_speed(d, rider.state.speed, &mut |j| {
                            freeride::bot_exit(j, splitmix(seed ^ u64::from(j.vertex.0)))
                        })
                    }
                    Control::Client | Control::Echo => {
                        freeride::advance_pending(path, d, rider.state.speed, &mut rider.turns)
                    }
                };
                if let Some(i) = changed {
                    rider.path_changed = Some(rider.path_changed.map_or(i, |c| c.min(i)));
                }
                path.trim_behind(d);
            }
            if rider.crash.is_some() {
                // Down after a crash (spec §14 Phase 12C): power has no
                // effect; sliding to a stop, lying, remounting.
                // Down where they fell: off the road in wild mode.
                let limit = match &rider.path {
                    _ if rider.wild => physics::WILD_LIMIT_M.into(),
                    Some(p) => physics::road_limit(p, d),
                    None => physics::road_limit(&self.route, d),
                };
                collisions::crash_tick(rider, tick, limit);
                continue;
            }
            // The others where this rider rides: distance along its path.
            map_others(positions, on_edge, *id, d, rider.path.as_ref(), mapped);
            let ahead = mapped
                .iter()
                .map(|&(i, m)| (&positions[i], m))
                .filter(|(p, _)| !p.fallen)
                .map(|(p, m)| (m, p.lateral));
            let track: &dyn Track = match &rider.path {
                Some(p) => p,
                None => &self.route,
            };
            // The riding line here (spec 5.2.1 *Riding line*): autodrive's
            // offset is from it; `ride::tick_in` adds it the same way.
            rider.line_m = ride::line(track, d);
            // The track, the weather and the air where the rider is, once
            // for the whole tick.
            let mut here = ride::Here::at(weather.as_ref(), track, &rider.state);
            // Weather physics (spec §14 Phase 9, S6): in a crosswind the
            // shelter behind the others drifts downwind.
            let drift = here
                .air
                .map(|a| crate::weather::wake_drift(a.wind, rider.state.speed));
            let drag = match (drafting, drift) {
                (false, _) => 1.0,
                (true, None) => drafting::drag_factor((d, rider.state.lateral_offset), ahead),
                (true, Some(drift)) => {
                    drafting::drag_factor_in_wind((d, rider.state.lateral_offset), ahead, drift)
                }
            };
            let grade = here.point.grade;
            if let Control::Bot {
                base_power_w,
                steady,
            } = rider.control
            {
                // Deterministic variation so bots don't ride in perfect lockstep.
                let phase = id.0 as f64 * 1.7;
                let cruising = match group {
                    // Group ride: the target pace, regrouping (spec §2.3).
                    Some((target_w, anchor)) => {
                        let personal = event::GROUP_BAND * (t * 0.05 + phase).sin();
                        event::group_power_w(target_w, personal, d - anchor)
                    }
                    None if steady => base_power_w,
                    None => base_power_w * (1.0 + 0.1 * (t * 0.2 + phase).sin()),
                };
                rider.input.power_w = cruising.max(bot_climb_power_w(&rider.effective, grade));
            }
            // Autodrive avoidance (spec §14 Phase 12D): every autodrive
            // rider and bot; manual riders get no help.
            let mut steering = rider.steering;
            let mut cap = None;
            if avoid_on
                && !rider.wild
                && let Steering::Auto(lane) = rider.steering
            {
                // Joining ghosts are avoided too: they become solid soon.
                others.clear();
                others.extend(mapped.iter().filter_map(|&(i, mine)| {
                    let p = &positions[i];
                    let mut ahead_m = mine - d;
                    if let Some(l) = loop_m {
                        ahead_m -= l * (ahead_m / l).round();
                    }
                    if ahead_m.abs() >= OTHERS_REACH_M {
                        return None;
                    }
                    let other = if p.fallen {
                        avoid::Other::fallen(ahead_m, p.lateral)
                    } else {
                        avoid::Other::rider(ahead_m, p.lateral, p.target, p.speed)
                    };
                    avoid::matters(&other, rider.state.speed, here.grip()).then_some(other)
                }));
                if chaotic
                    && matches!(rider.control, Control::Bot { .. })
                    && collisions::mistake_starts(*id, tick)
                {
                    // A late reaction, drifting towards the rider ahead.
                    rider.mistake_until = tick + (collisions::MISTAKE_S / SIM_DT) as u64;
                    let me = rider.state.lateral_offset;
                    rider.mistake_drift = others
                        .iter()
                        .filter(|o| o.ahead_m > 0.0 && o.ahead_m < 10.0)
                        .min_by(|a, b| a.ahead_m.total_cmp(&b.ahead_m))
                        .map_or(0.0, |o| {
                            (o.lateral_m - me).signum() * collisions::MISTAKE_DRIFT_M
                        });
                }
                if rider.mistake_until > tick {
                    rider.avoid = Default::default();
                    steering = Steering::Auto(lane + rider.mistake_drift);
                } else {
                    // Avoidance works across the road: the own line is
                    // the riding line plus autodrive's offset from it.
                    let line = rider.line_m;
                    let me = avoid::Me {
                        lateral_m: rider.state.lateral_offset,
                        speed: rider.state.speed,
                        lane_m: line + lane,
                        limit: physics::road_limit(track, d),
                        road_width_m: track.road_span_at(d).width(),
                        grip: here.grip(),
                        gap: avoid::GapAhead::on(track, d),
                    };
                    let plan = avoid::plan(&me, others, overtake_left, &mut rider.avoid);
                    steering = Steering::Auto(plan.target_m - line);
                    cap = plan.speed_cap;
                }
            }
            let fx = if damage_on {
                rider.damage.effects()
            } else {
                crate::damage::Effects::NONE
            };
            // A bent handlebar: manual steering a little less precise.
            if let Steering::Lean(l) = steering {
                steering = Steering::Lean(l * fx.lean_factor);
            }
            let braking = rider.input.brake || fx.held;
            let controls = Controls {
                steering,
                wild: rider.wild,
                braking,
                brake_s: rider.brake_s,
            };
            rider.brake_s = crate::prediction::next_brake_s(braking, rider.brake_s);
            let (speed_before, heading_before) = (rider.state.speed, rider.state.heading);
            let slick =
                crate::leaves::slick(leaves.as_ref(), weather.as_ref(), track, &rider.state);
            // (Never slick in a tunnel, where the weather here is another.)
            if let Some(air) = &mut here.air {
                air.weather = crate::leaves::on_leaves(&air.weather, slick);
            }
            ride::tick_here(
                &mut rider.state,
                &fx.profile(&rider.effective),
                fx.power(rider.input.power_w),
                controls,
                &mut rider.scraping,
                track,
                drag,
                &here,
                SIM_DT,
            );
            let limit = if rider.wild {
                physics::WILD_LIMIT_M.into()
            } else {
                physics::road_limit(track, rider.state.distance)
            };
            crate::leaves::apply_wobble(&mut rider.state, slick, &mut rider.leaf_wobble, limit);
            if leaf_slides
                && rider.control == Control::Client
                && crate::leaves::slides(
                    *id,
                    tick,
                    crate::leaves::slide_hazard(
                        slick,
                        rider.state.speed,
                        rider.state.turn_curvature,
                    ),
                    SIM_DT,
                )
            {
                skids.push((
                    *id,
                    crate::collide::Response {
                        crash: Some(crate::leaves::slide_hit(
                            rider.state.speed,
                            rider.effective.rider_mass_kg + rider.effective.bike_mass_kg,
                            rider.state.turn_curvature,
                        )),
                        ..Default::default()
                    },
                ));
            }
            // A lean further than the wet road holds skids (S6 → 12B; only
            // with collisions on and less grip than dry: else nothing).
            let skid = crate::collide::skid(
                &mut rider.skid,
                crate::collide::skid_lean(steering, track, rider.state.distance),
                crate::weather::grip(weather.as_ref(), track, &rider.state),
                rider.state.speed,
                rider.effective.rider_mass_kg + rider.effective.bike_mass_kg,
                mode,
                SIM_DT,
            );
            rider.state.speed -= skid.speed_loss;
            if skid.wobble.is_some() || skid.crash.is_some() {
                skids.push((
                    *id,
                    crate::collide::Response {
                        bump: skid.wobble.filter(|_| skid.crash.is_none()),
                        crash: skid.crash,
                        ..Default::default()
                    },
                ));
            }
            if let Some(c) = fx.speed_cap
                && rider.state.speed > c
            {
                rider.state.speed = c;
            }
            // Hearts (spec §14 Phase 4, 4E): the accepted power's work and
            // the climbing, for clients riding real power (god mode and
            // crashes left the loop above).
            let blocked = match rider.control {
                Control::Client if rider.virtual_power => Some(NoHearts::VirtualPower),
                // Stopped by the road (a repair, a medical stop): like down.
                Control::Client if fx.held => Some(NoHearts::Down),
                Control::Client => None,
                Control::Bot { .. } | Control::Echo => Some(NoHearts::Bot),
            };
            // At most 2 m a tick (100 m/s): a teleport is no climb.
            let rise = (rider.state.distance - d).clamp(0.0, 2.0) * grade;
            rider.meter.add(rider.input.power_w, SIM_DT, rise, blocked);
            if blocked.is_none() && rider.state.speed.is_finite() {
                rider.odometer_m += rider.state.speed.max(0.0) * SIM_DT;
            }
            // The virtual brake: the speed above the one in front is shed
            // (at most `avoid::VIRTUAL_BRAKE_MPS2`).
            if let Some(c) = cap {
                rider.state.speed = avoid::brake_to(rider.state.speed, c, SIM_DT);
            }
            // Stopped by the road edge while riding into it at a steep
            // angle (wild mode just switched off): a hit on a wall (12B).
            if mode.on()
                && !rider.wild
                && rider.scraping
                && heading_before.abs() > crate::collide::EDGE_HIT_RAD
                && rider.crash.is_none()
                && rider.god.is_none()
            {
                edge_hits.push((*id, speed_before, heading_before));
            }
            // Out of wild mode's band (spec §14 Phase 13A; route rides too,
            // 5.2.1 *Wild mode leaves the road on a route ride*):
            // on into the terrain, in 2D.
            if let Some(g) = &off_ground
                && rider.control == Control::Client
                && rider.wild
                && rider.crash.is_none()
                && crate::offroad::leaves_band(
                    rider.state.lateral_offset,
                    rider.state.heading,
                    track.curvature(rider.state.distance),
                    track.road_width_at(rider.state.distance),
                )
            {
                let t = crate::offroad::from_band(g.clone(), track, &rider.state);
                rider.state.lateral_offset = 0.0;
                rider.state.heading = 0.0;
                rider.off_road = Some(t);
            } else if rider.wild
                && rider.crash.is_none()
                && let Some(path) = &rider.path
                && let Some((next, st)) = crate::wild::turn_round(path, &rider.state, steering)
            {
                // Wild mode rides in any direction (spec 5.2.1): square
                // across the road and leaning on, the path turns round –
                // against the route too; the rider where they were.
                rider.path = Some(next);
                rider.state = st;
                rider.path_reset = true;
                rider.path_changed = None;
                rider.turns.clear();
            }
            if damage_on
                && let Some(reason) =
                    damage::damage_tick(rider, entrants.contains(id), damage_rules)
            {
                abandons.push((*id, reason));
            }
        }
        self.scratch = scratch;
        for (id, j) in joins {
            self.join_road(id, j);
        }
        if let Some(ev) = &mut self.event {
            for (id, reason) in abandons {
                if ev.abandon(id, reason) {
                    self.event_changes.push(event::EventChange::Dnf(id));
                }
            }
        }
        for (id, speed, heading) in edge_hits {
            let collides = self.riders.get(&id).is_some_and(|r| self.collides(r));
            if collides {
                self.edge_hit(id, speed, heading, mode);
            }
        }
        for (id, resp) in skids {
            let up = self
                .riders
                .get(&id)
                .is_some_and(|r| r.crash.is_none() && self.collides(r));
            if up {
                self.apply_response(id, &resp);
            }
        }
        // Contacts after the physics step, before the broadcast (12B).
        if !held {
            self.resolve_collisions(mode);
        }
        // Off the road the broadcast state is the track's own (lateral
        // offset and heading 0 at its anchor), pushes folded in.
        for r in self.riders.values_mut() {
            if let Some(t) = r.off_road.take() {
                r.off_road = Some(crate::offroad::normalize(&mut r.state, &t));
            }
        }
        // The Echo riders beside their owners, where the step left them.
        self.follow_echoes();
        if let Some(ev) = &mut self.event {
            let progress: Vec<Progress> = before
                .iter()
                .filter_map(|&(id, before_m)| {
                    let r = self.riders.get(&id)?;
                    Some(Progress {
                        id,
                        before_m,
                        after_m: r.state.distance,
                        speed: r.state.speed,
                    })
                })
                .collect();
            let changes = ev.update(self.tick, &progress);
            self.event_changes.extend(changes);
        }
    }

    /// Every rider's speed (m/s) and whether the server drives it (a bot
    /// or the Echo rider) – no names, no positions: what the public
    /// statistics count (spec 11.5 *Status page*). A rider in god mode
    /// (flying the unicorn) is there with speed 0: the flight is no ride.
    pub fn motions(&self) -> impl Iterator<Item = (RiderId, f64, bool)> + '_ {
        self.riders.iter().map(|(id, r)| {
            let speed = if r.god.is_some() { 0.0 } else { r.state.speed };
            (*id, speed, r.control != Control::Client)
        })
    }

    /// Where every rider is (x, z, local metres): flying, off the road or
    /// on their track – the places whose world tiles a lean server keeps
    /// (spec 4.7.4 *The server's lean world load*).
    /// Where rider `id` is (x, z; a flying unicorn's pose), as in
    /// [`Self::places`].
    pub fn place_of(&self, id: RiderId) -> Option<[f64; 2]> {
        let r = self.riders.get(&id)?;
        if let Some(g) = &r.god {
            return Some([g.pose.pos[0], g.pose.pos[2]]);
        }
        let p = self.track_of(r).sample(r.state.distance).position;
        Some([p[0], p[2]])
    }

    pub fn places(&self) -> Vec<[f64; 2]> {
        self.riders
            .values()
            .map(|r| {
                if let Some(g) = &r.god {
                    return [g.pose.pos[0], g.pose.pos[2]];
                }
                let p = self.track_of(r).sample(r.state.distance).position;
                [p[0], p[2]]
            })
            .collect()
    }

    /// Rider `id` waits where it is until [`Self::release_start`], at most
    /// `limit_s` (`None`: no limit): its client still loads the ride
    /// behind its loading picture (spec 3.2.8 stage 10). The countdown and
    /// the time of an event run on; the others ride through the waiting
    /// rider.
    pub fn hold_start(&mut self, id: RiderId, limit_s: Option<f64>) {
        let until = limit_s.map_or(u64::MAX, |s| self.tick + (s / SIM_DT) as u64);
        if let Some(r) = self.riders.get_mut(&id) {
            r.start_hold = Some((until, self.tick));
        }
    }

    /// The client of `id`, who is held, still loads: `limit_s` from now on,
    /// at most `most_s` since [`Self::hold_start`].
    pub fn renew_start(&mut self, id: RiderId, limit_s: f64, most_s: f64) {
        let ticks = |s: f64| (s / SIM_DT) as u64;
        let now = self.tick;
        if let Some(r) = self.riders.get_mut(&id)
            && r.held(now)
            && let Some((until, since)) = &mut r.start_hold
        {
            let new = (now + ticks(limit_s)).min(*since + ticks(most_s));
            *until = new.max(*until);
        }
    }

    /// The ride of `id` begins: its client shows it.
    pub fn release_start(&mut self, id: RiderId) {
        if let Some(r) = self.riders.get_mut(&id) {
            r.start_hold = None;
        }
    }

    /// Whether `id` waits for its client.
    pub fn start_held(&self, id: RiderId) -> bool {
        self.riders.get(&id).is_some_and(|r| r.held(self.tick))
    }

    /// The bots wait with a held rider (a ride alone: they start
    /// together).
    pub fn set_bots_wait_for_start(&mut self, on: bool) {
        self.bots_wait_for_start = on;
    }

    /// Current state of all riders.
    pub fn snapshot(&self) -> Vec<RiderSnapshot> {
        self.riders
            .iter()
            .map(|(id, r)| RiderSnapshot {
                id: *id,
                name: r.name.clone(),
                bike: r.profile.bike,
                look: r.look,
                state: r.state,
                power_w: r.input.power_w,
                last_input_seq: r.last_input_seq,
                god: r.god.map(|g| g.pose),
                off_road: r.off_road.as_ref().map(crate::offroad::OffRoadPose::of),
                wild: r.wild.then(|| crate::wild::Position {
                    road: r
                        .path
                        .as_ref()
                        .filter(|_| r.off_road.is_none())
                        .and_then(|path| {
                            let (edge, forward, offset) = path.locate(r.state.distance)?;
                            Some((path.network().edge(edge).id, forward, offset))
                        }),
                }),
                crash: r.crash.and_then(|c| c.view(self.tick)),
                bump: r.bump,
                build_hash: r.build.as_ref().map_or(0, |b| b.hash()),
            })
            .collect()
    }

    pub fn rider_state(&self, id: RiderId) -> Option<RiderState> {
        self.riders.get(&id).map(|r| r.state)
    }

    /// The server-side test riders.
    pub fn bots(&self) -> Vec<RiderId> {
        self.riders
            .iter()
            .filter(|(_, r)| matches!(r.control, Control::Bot { .. }))
            .map(|(id, _)| *id)
            .collect()
    }

    /// The current event, if any (also a finished one, until the next).
    pub fn event(&self) -> Option<&Event> {
        self.event.as_ref()
    }

    /// Event changes since the last call (for broadcasting).
    pub fn take_event_changes(&mut self) -> Vec<EventChange> {
        std::mem::take(&mut self.event_changes)
    }

    /// The course's length and whether it is a loop: the route, or the
    /// route on the road graph; `None` in free ride (no fixed course).
    pub fn course_length(&self) -> Option<(f64, bool)> {
        match (&self.free, &self.plan) {
            (None, _) => Some((self.route.length(), self.route.is_loop())),
            (Some(_), Some(plan)) => Some((plan.length_m(), plan.is_loop)),
            (Some(_), None) => None,
        }
    }

    /// Starts an event now (spec §2.3; replaces a running one): every rider
    /// in the session is in it, lined up in the start formation behind the
    /// start line - at the start / finish of a loop (one lap in), at the
    /// formation's length on a route that ends - and held there through
    /// the countdown. Needs a fixed course (a route; not free ride).
    pub fn start_event(&mut self, spec: EventSpec) -> Result<&Event, String> {
        self.start_event_with_countdown(spec, event::COUNTDOWN_TICKS)
    }

    /// [`Session::start_event`] with a countdown of `countdown_ticks` (a
    /// scheduled event's start pen, spec 6.2 *Start pen*): the riders
    /// there line up in joining order (the first come in front, first
    /// served) and are held until GO; whoever joins before GO is added
    /// behind them ([`Event::join`]).
    pub fn start_event_with_countdown(
        &mut self,
        spec: EventSpec,
        countdown_ticks: u64,
    ) -> Result<&Event, String> {
        let (course_m, is_loop) = self
            .course_length()
            .ok_or("events need a route (free ride has no fixed course)")?;
        if self.riders.is_empty() {
            return Err("no riders".into());
        }
        // Formation slots: client riders first (the front row's centre),
        // then the bots, each in joining order.
        // The Echo rider is in no event (spec §7 *Echo bot*).
        let mut order: Vec<RiderId> = self
            .riders
            .iter()
            .filter(|(_, r)| r.control != Control::Echo)
            .map(|(id, _)| *id)
            .collect();
        if order.is_empty() {
            return Err("no riders".into());
        }
        order.sort_by_key(|id| (matches!(self.riders[id].control, Control::Bot { .. }), *id));
        let width = self.start_width();
        let last_back = formation_slot(order.len() - 1, width).0;
        let start_line = if is_loop {
            course_m
        } else {
            last_back.min(course_m)
        };
        if is_loop && course_m < last_back + 1.0 {
            return Err("the loop is too short for the start formation".into());
        }
        let kind = match spec {
            EventSpec::GroupRide { target_w } => EventKind::GroupRide {
                target_w: target_w
                    .unwrap_or(event::DEFAULT_GROUP_W)
                    .clamp(50.0, 600.0),
            },
            EventSpec::Race { laps, length_m } => {
                let (length_m, laps) =
                    event::resolve_length(laps, length_m, course_m, is_loop, start_line)?;
                EventKind::Race { length_m, laps }
            }
            EventSpec::TimeTrial { laps, length_m } => {
                let (length_m, laps) =
                    event::resolve_length(laps, length_m, course_m, is_loop, start_line)?;
                EventKind::TimeTrial { length_m, laps }
            }
        };
        for (slot, id) in order.iter().enumerate() {
            let (back, lateral) = formation_slot(slot, width);
            self.place(*id, slot, (start_line - back).max(0.0), lateral);
        }
        let entrants = order
            .iter()
            .map(|id| (*id, self.riders[id].name.clone()))
            .collect();
        let id = self.next_event_id;
        self.next_event_id += 1;
        let mut ev =
            Event::with_countdown(id, kind, self.tick, countdown_ticks, start_line, entrants);
        let changes = ev.update(self.tick, &[]);
        self.event_changes.extend(changes);
        self.event = Some(ev);
        self.refresh_physics();
        Ok(self.event.as_ref().expect("just started"))
    }

    /// Ends the current event (riders ride on where they are).
    pub fn cancel_event(&mut self) -> Option<Event> {
        let ev = self.event.take();
        self.refresh_physics();
        ev
    }

    /// Bots stay on the road network (spec 2.2.1 *Off-road parts of a
    /// route*): on a route with off-road parts a bot's start path rides
    /// free from the route's start (default exits) instead of following
    /// the route over its off-road parts. Any other path stays.
    fn bot_on_roads(&self, path: Option<RidePath>, distance: f64) -> Option<RidePath> {
        match (&self.free, &self.plan, &path) {
            (Some((net, _)), Some(plan), Some(p)) if !plan.tracks.is_empty() => {
                Some(bot_road_path(net, plan, p.first_index(), distance))
            }
            _ => path,
        }
    }

    /// Moves a rider to `distance` in formation place `slot`, standing.
    fn place(&mut self, id: RiderId, slot: usize, distance: f64, lateral: f64) {
        let net_plan = match (&self.free, &self.plan) {
            (Some((net, _)), Some(plan)) => Some((net.clone(), plan.clone())),
            _ => None,
        };
        let Some(r) = self.riders.get_mut(&id) else {
            return;
        };
        let rel = r.lane.unwrap_or(lateral);
        if let Some((net, plan)) = net_plan {
            let next = r.path.as_ref().map_or(0, RidePath::next_index);
            let mut p = if matches!(r.control, Control::Bot { .. }) && !plan.tracks.is_empty() {
                bot_road_path(&net, &plan, next, distance)
            } else {
                RidePath::on_route(net, plan, 0.0, next).with_ring_rule(r.ring)
            };
            p.extend(distance, &mut |j| j.default);
            p.trim_behind(distance);
            r.path = Some(p);
            r.path_reset = true;
            r.path_changed = None;
            r.turns.clear();
        }
        // The formation's offsets are from the riding line (spec 5.2.1).
        let (line, span) = match &r.path {
            Some(p) => (ride::line(p, distance), p.road_span_at(distance)),
            None => (
                ride::line(&self.route, distance),
                self.route.road_span_at(distance),
            ),
        };
        let rel = if r.lane.is_some() {
            rel
        } else {
            formation_fit(rel, span.width(), line - span.mid())
        };
        r.state = RiderState {
            distance,
            lateral_offset: line + rel,
            ..Default::default()
        };
        r.line_m = line;
        // A fixed lane is the bot's own line.
        let (steering, avoid) = start_steering(r.control, r.lane.is_some(), rel, line + rel);
        r.wild = false;
        r.scraping = false;
        r.route_left = None;
        r.slot = slot;
        // An event's start formation ends god mode, any crash and the
        // ride off the road.
        r.god = None;
        r.off_road = None;
        r.crash = None;
        r.bump = None;
        r.steering = steering;
        r.avoid = avoid;
        r.mistake_until = 0;
    }

    /// The event's ranking now (empty without an event).
    pub fn event_standings(&self) -> Vec<Standing> {
        let Some(ev) = &self.event else {
            return Vec::new();
        };
        let riders: Vec<(RiderId, f64, f64)> = self
            .riders
            .iter()
            .filter(|(_, r)| r.control != Control::Echo)
            .map(|(id, r)| (*id, r.state.distance, r.state.speed))
            .collect();
        ev.standings(&riders)
    }

    /// The physics a rider rides with now (the frame's profile, the
    /// build and the race mode in force, spec §14 Phase 4, 4G).
    pub fn rider_profile(&self, id: RiderId) -> Option<RiderProfile> {
        self.riders.get(&id).map(|r| r.effective)
    }

    /// The rider's weight and frame profile, without parts or race mode.
    pub fn base_profile(&self, id: RiderId) -> Option<RiderProfile> {
        self.riders.get(&id).map(|r| r.profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A straight 1 km route that ends (not a loop).
    fn ending_route() -> Route {
        let pts = (0..=100).map(|i| [f64::from(i) * 10.0, 0.0, 0.0]).collect();
        Route::from_points("end", "End", pts, false, 6.0).unwrap()
    }

    /// Regression: `teleport 15` on the 14 km Vaduz-Malbun route put the
    /// rider at 15 km; the HUD counted on to 18 km while the avatar, the
    /// gradient and the profile stayed at the end and the speed kept
    /// rising. Now a teleport past the end goes to the end, and riders stop
    /// there (server and prediction alike); loops take any distance.
    #[test]
    fn teleport_and_riding_stop_at_the_end_of_a_route() {
        let mut s = Session::new(ending_route());
        let id = s.add_rider("a", RiderProfile::default());
        pedal(&mut s, id, 300.0);
        assert_eq!(s.teleport(id, 1500.0), Some(1000.0));
        assert_eq!(s.teleport(id, -20.0), Some(0.0));
        assert_eq!(s.teleport(RiderId(99), 10.0), None);
        // Riding into the end: stopped there, however long one pedals.
        assert_eq!(s.teleport(id, 980.0), Some(980.0));
        for _ in 0..(ocw_core::SIM_TICK_HZ as usize * 20) {
            s.step();
        }
        let st = s.rider_state(id).unwrap();
        assert_eq!(st.distance, 1000.0);
        assert_eq!(st.speed, 0.0);
        // The client's prediction stops there too.
        let mut p = crate::prediction::Predictor::new(RiderProfile::default(), st);
        let route = ending_route();
        for _ in 0..100 {
            p.step(&route, 300.0);
        }
        assert_eq!(p.state().distance, 1000.0);
        assert_eq!(p.state().speed, 0.0);
        // A loop: any distance (laps on).
        let mut s = Session::new(Route::test_loop());
        let id = s.add_rider("a", RiderProfile::default());
        let len = Route::test_loop().length();
        assert_eq!(s.teleport(id, len + 100.0), Some(len + 100.0));
    }

    /// Spec 3.2.8 stage 10: a rider whose app still loads the ride stands
    /// at the start, whatever they pedal, until the app says it is shown –
    /// at the latest at the limit; the others ride on.
    #[test]
    fn a_rider_who_still_loads_waits_at_the_start() {
        let steps = |s: &mut Session, sec: f64| {
            for _ in 0..(f64::from(ocw_core::SIM_TICK_HZ) * sec) as usize {
                s.step();
            }
        };
        let mut s = Session::new(ending_route());
        let a = s.add_rider("Ada", RiderProfile::default());
        let b = s.add_rider("Bea", RiderProfile::default());
        let bot = s.add_bot("bot", 200.0);
        pedal(&mut s, a, 250.0);
        pedal(&mut s, b, 250.0);
        s.hold_start(a, Some(30.0));
        let at = s.rider_state(a).unwrap().distance;
        steps(&mut s, 10.0);
        let st = s.rider_state(a).unwrap();
        assert!(s.start_held(a));
        assert_eq!((st.distance, st.speed), (at, 0.0));
        assert!(s.rider_state(b).unwrap().distance > at + 20.0);
        assert!(s.rider_state(bot).unwrap().distance > at + 20.0);
        s.release_start(a);
        steps(&mut s, 5.0);
        assert!(!s.start_held(a));
        assert!(s.rider_state(a).unwrap().distance > at + 5.0);
        // An app that never says it: off at the limit.
        let c = s.add_rider("Cid", RiderProfile::default());
        pedal(&mut s, c, 250.0);
        s.hold_start(c, Some(30.0));
        steps(&mut s, 29.0);
        assert_eq!(s.rider_state(c).unwrap().speed, 0.0);
        steps(&mut s, 5.0);
        assert!(!s.start_held(c));
        assert!(s.rider_state(c).unwrap().speed > 1.0);
        // A ride alone: the bots wait too, and there is no limit.
        let mut s = Session::new(ending_route());
        s.set_bots_wait_for_start(true);
        let a = s.add_rider("Ada", RiderProfile::default());
        let bot = s.add_bot("bot", 200.0);
        let at = s.rider_state(bot).unwrap().distance;
        s.hold_start(a, None);
        steps(&mut s, 200.0);
        assert_eq!(s.rider_state(bot).unwrap().distance, at);
        s.release_start(a);
        steps(&mut s, 5.0);
        assert!(s.rider_state(bot).unwrap().distance > at + 3.0);
    }

    /// Hearts (spec §14 Phase 4, 4E): 1 per 10 kJ of the accepted work
    /// and 1 per 20 m climbed, for clients on real power only.
    #[test]
    fn hearts_count_real_work_and_climbing_only() {
        let mut s = Session::new(Route::test_hills());
        let real = s.add_rider("real", RiderProfile::default());
        let fake = s.add_rider("virtual", RiderProfile::default());
        let bot = s.add_bot("bot", 250.0);
        let god = s.add_rider("god", RiderProfile::default());
        s.set_virtual_power(fake, true);
        let input = RiderInput {
            power_w: 250.0,
            ..Default::default()
        };
        for (i, id) in [real, fake, god].into_iter().enumerate() {
            assert!(s.apply_input(id, 1 + i as u32, input));
        }
        s.enter_god(god).unwrap();
        // 200 s at 250 W = 50 kJ = 5 ♥, plus the climbing of the hills.
        for _ in 0..(ocw_core::SIM_TICK_HZ as usize * 200) {
            s.step();
        }
        let work = s.hearts(real);
        assert!(work >= 5, "{work}");
        assert!(work < 5 + 10, "the climbing is a few hearts: {work}");
        assert_eq!(s.hearts(fake), 0, "virtual power earns nothing");
        assert_eq!(s.hearts(bot), 0, "bots earn nothing");
        assert_eq!(s.hearts(god), 0, "god mode earns nothing");
        assert_eq!(s.hearts(RiderId(999)), 0);
        // Back to real power: it counts from now on.
        s.set_virtual_power(fake, false);
        for _ in 0..(ocw_core::SIM_TICK_HZ as usize * 50) {
            s.step();
        }
        assert!(s.hearts(fake) >= 1);
    }

    #[test]
    fn a_new_profile_applies_at_once() {
        let mut s = Session::new(Route::test_loop());
        let id = s.add_rider("a", RiderProfile::default());
        let mtb = RiderProfile::curated(ProfileId::Mountain, 70.0);
        assert!(s.set_profile(id, mtb));
        assert_eq!(s.rider_profile(id), Some(mtb));
        assert_eq!(s.snapshot()[0].bike, ProfileId::Mountain);
        assert!(!s.set_profile(RiderId(42), mtb));
    }

    #[test]
    fn stale_inputs_are_ignored() {
        let mut s = Session::new(Route::test_loop());
        let id = s.add_rider("a", RiderProfile::default());
        let input = |p| RiderInput {
            power_w: p,
            ..Default::default()
        };
        assert!(s.apply_input(id, 2, input(200.0)));
        assert!(!s.apply_input(id, 1, input(900.0)));
        assert!(!s.apply_input(id, 2, input(900.0)));
        assert_eq!(s.snapshot()[0].power_w, 200.0);
    }

    #[test]
    fn slow_bots_do_not_get_stuck_on_climbs() {
        // Regression: an 85 W bot crawled up 12 % at ~3 km/h.
        let climb = Route::from_points(
            "c",
            "C",
            vec![[0.0, 0.0, 0.0], [2000.0, 240.0, 0.0]],
            false,
            7.0,
        )
        .unwrap();
        let mut s = Session::new(climb);
        let bot = s.add_bot("slow", 85.0);
        for _ in 0..(60.0 / SIM_DT) as usize {
            s.step();
        }
        let st = s.rider_state(bot).unwrap();
        assert!(st.speed > BOT_MIN_CLIMB_SPEED - 0.1, "{st:?}");
        assert!(st.distance > 120.0, "{st:?}");
        // On the flat it rides at its own (easy) power.
        assert_eq!(bot_climb_power_w(&RiderProfile::default(), 0.0), 0.0);
    }

    #[test]
    fn bots_ride_and_clients_cannot_drive_bots() {
        let mut s = Session::new(Route::test_loop());
        let bot = s.add_bot("bot", 200.0);
        assert!(!s.apply_input(bot, 1, RiderInput::default()));
        for _ in 0..1500 {
            s.step();
        }
        // 30 s at ~200 W from standstill.
        assert!(s.rider_state(bot).unwrap().distance > 150.0);
        assert_eq!(s.tick(), 1500);
    }

    #[test]
    fn riders_get_separate_lanes() {
        let mut s = Session::new(Route::test_loop()).with_start(100.0);
        let spots: Vec<(f64, f64)> = (0..3)
            .map(|i| {
                let id = s.add_bot(format!("b{i}"), 100.0);
                let st = s.rider_state(id).unwrap();
                (st.distance, st.lateral_offset)
            })
            .collect();
        // Bots leave the front row's centre to the client rider. The row
        // stands on the riding line (7 m: the right lane's middle, 1.75 m),
        // shifted 0.35 m in so its right rider keeps out of the edge zone.
        let want = [(100.0, 0.2), (100.0, 2.6), (97.0, 1.4)];
        for (a, b) in spots.iter().zip(want) {
            assert!(
                (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9,
                "{spots:?}"
            );
        }
        let me = s.add_rider("me", RiderProfile::default());
        let st = s.rider_state(me).unwrap();
        assert_eq!(st.distance, 100.0);
        assert!((st.lateral_offset - 1.4).abs() < 1e-9, "{st:?}");
    }

    /// (distance, lateral offset) of every rider.
    fn spots(s: &Session) -> Vec<(f64, f64)> {
        s.snapshot()
            .iter()
            .map(|r| (r.state.distance, r.state.lateral_offset))
            .collect()
    }

    fn assert_formation(spots: &[(f64, f64)], width: f64) {
        let limit = physics::lateral_limit(width);
        for (i, a) in spots.iter().enumerate() {
            assert!(a.1.abs() < limit, "{a:?} off the road");
            assert!(a.0 >= 0.0, "{a:?}");
            for b in &spots[i + 1..] {
                // Distinct spots, at least a rider's width apart sideways or
                // a row apart along the road.
                assert!(
                    (a.0 - b.0).abs() >= FORMATION_ROW_GAP_M - 1e-9 || (a.1 - b.1).abs() >= 1.0,
                    "{a:?} {b:?}"
                );
            }
        }
    }

    #[test]
    fn start_formation_scales_in_rows_behind_the_start() {
        let mut s = Session::new(Route::test_loop()).with_start(500.0);
        for i in 0..20 {
            s.add_bot(format!("b{i}"), 150.0);
        }
        s.add_rider("me", RiderProfile::default());
        let spots = spots(&s);
        assert_formation(&spots, Route::test_loop().road_width_m());
        // Three a row on the 7 m test road, rows 3 m apart behind the start.
        assert!(spots.iter().all(|&(d, _)| d <= 500.0));
        assert_eq!(spots.iter().filter(|&&(d, _)| d == 500.0).count(), 3);
        let last = spots.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        assert_eq!(last, 500.0 - 6.0 * FORMATION_ROW_GAP_M);
        // Deterministic.
        let mut again = Session::new(Route::test_loop()).with_start(500.0);
        for i in 0..20 {
            again.add_bot(format!("b{i}"), 150.0);
        }
        again.add_rider("me", RiderProfile::default());
        assert_eq!(super::tests::spots(&again), spots);
    }

    #[test]
    fn start_formation_shifts_forward_at_the_route_start() {
        // Starting at 0: the rows go forward from the beginning instead.
        let mut s = Session::new(Route::test_loop());
        let bots: Vec<RiderId> = (0..10).map(|i| s.add_bot(format!("b{i}"), 150.0)).collect();
        let me = s.add_rider("me", RiderProfile::default());
        let spots = spots(&s);
        assert_formation(&spots, Route::test_loop().road_width_m());
        // 11 riders, slots 0..=10: four rows, the last one at 0.
        let first = s.rider_state(bots[0]).unwrap().distance;
        assert_eq!(first, 3.0 * FORMATION_ROW_GAP_M);
        assert_eq!(s.rider_state(me).unwrap().distance, first);
        assert_eq!(spots.iter().map(|p| p.0).fold(f64::INFINITY, f64::min), 0.0);
    }

    #[test]
    fn narrow_roads_get_fewer_riders_per_row() {
        assert_eq!(formation_row(7.0).len(), 3);
        // Two-lane roads: pairs where three would reach over the centre.
        assert_eq!(formation_row(6.5).len(), 2);
        assert_eq!(formation_row(6.0).len(), 2);
        assert_eq!(formation_row(5.0).len(), 3);
        assert_eq!(formation_row(3.0).len(), 2);
        assert_eq!(formation_row(2.0), vec![0.0]);
        for w in [1.0, 2.0, 2.5, 3.0, 3.5, 4.0, 5.0, 7.0, 12.0] {
            let limit = physics::lateral_limit(w);
            for l in formation_row(w) {
                assert!(l.abs() <= (limit - 0.3).max(0.0) + 1e-9, "{w} {l}");
            }
            let (back, _) = formation_slot(7, w);
            assert_eq!(
                back,
                (7 / formation_row(w).len()) as f64 * FORMATION_ROW_GAP_M
            );
        }
    }

    #[test]
    fn rider_behind_catches_up_by_drafting() {
        let mut s = Session::new(Route::test_loop());
        let leader = s.add_rider("Leader", RiderProfile::default());
        let follower = s.add_rider("Follower", RiderProfile::default());
        s.teleport(leader, 1005.0);
        s.teleport(follower, 1000.0);
        for (seq, id) in [(1, leader), (1, follower)] {
            s.apply_input(
                id,
                seq,
                RiderInput {
                    power_w: 250.0,
                    cadence_rpm: None,
                    heart_rate_bpm: None,
                    brake: false,
                },
            );
        }
        for _ in 0..(60 * 50) {
            s.step();
        }
        let gap =
            s.rider_state(leader).unwrap().distance - s.rider_state(follower).unwrap().distance;
        // Same power: without drafting the gap would stay at 5 m.
        assert!(gap < 4.5, "gap {gap}");
    }

    #[test]
    fn client_riders_steer_across_the_road() {
        let mut s = Session::new(Route::test_loop());
        let me = s.add_rider("Me", RiderProfile::default());
        let bot = s.add_bot("Bot", 200.0);
        let start = s.rider_state(me).unwrap().lateral_offset;
        // 2 m across the road: 0.25 m right of the riding line (1.75 m).
        assert!(s.set_lateral_target(me, 1, 0.25));
        for _ in 0..25 {
            s.step(); // 0.5 s
        }
        // Standing still, a bike cannot move sideways.
        assert_eq!(s.rider_state(me).unwrap().lateral_offset, start);
        let ride = RiderInput {
            power_w: 250.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            brake: false,
        };
        s.apply_input(me, 1, ride);
        for _ in 0..(15 * 50) {
            s.step();
        }
        // Autodrive leans over to the new line and holds it in the curves.
        let at = s.rider_state(me).unwrap().lateral_offset;
        assert!((at - 2.0).abs() < 0.15, "{at}");
        // Back to the riding line: 0.
        assert!(s.set_lateral_target(me, 2, -0.6));
        for _ in 0..(15 * 50) {
            s.step();
        }
        let at = s.rider_state(me).unwrap().lateral_offset;
        assert!((at - 1.15).abs() < 0.15, "{at}");
        // Clamped to the road (7 m wide → ±2.9 m).
        assert!(s.set_lateral_target(me, 3, 10.0));
        for _ in 0..(15 * 50) {
            s.step();
        }
        let at = s.rider_state(me).unwrap().lateral_offset;
        assert!(at <= 2.9 + 1e-9 && at > 2.7, "{at}");
        // Stale intents and bots are ignored.
        assert!(!s.set_lateral_target(me, 3, -2.0));
        assert!(!s.set_lateral_target(bot, 4, 0.0));
    }

    #[test]
    fn brake_input_stops_a_client_rider() {
        let mut s = Session::new(Route::test_loop());
        let me = s.add_rider("Me", RiderProfile::default());
        let ride = |brake| RiderInput {
            power_w: 250.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            brake,
        };
        s.apply_input(me, 1, ride(false));
        for _ in 0..(20 * 50) {
            s.step();
        }
        assert!(s.rider_state(me).unwrap().speed > 5.0);
        s.apply_input(
            me,
            2,
            RiderInput {
                power_w: 0.0,
                ..ride(true)
            },
        );
        for _ in 0..(5 * 50) {
            s.step();
        }
        assert_eq!(s.rider_state(me).unwrap().speed, 0.0);
    }

    /// A 4 × 4 grid of crossroads 300 m apart (vertex = 4·row + col at
    /// x = 300·col, z = 300·row).
    pub(crate) fn grid_network() -> Arc<RoadNetwork> {
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let n = 4u32;
        let mut vertices = Vec::new();
        for row in 0..n {
            for col in 0..n {
                vertices.push([f64::from(col) * 300.0, f64::from(row) * 300.0]);
            }
        }
        let mut pairs = Vec::new();
        for row in 0..n {
            for col in 0..n {
                let i = row * n + col;
                if col + 1 < n {
                    pairs.push((i, i + 1));
                }
                if row + 1 < n {
                    pairs.push((i, i + n));
                }
            }
        }
        let edges = pairs
            .iter()
            .enumerate()
            .map(|(k, &(a, b))| Edge {
                id: EdgeId(500 + k as u64),
                from: VertexId(a),
                to: VertexId(b),
                points: vec![vertices[a as usize], vertices[b as usize]],
                class: RoadClass::Tertiary,
                name: None,
                width_m: 6.0,
                bridge: false,
                tunnel: false,
                dead_end_m: None,
                boundary: false,
                oneway: Oneway::No,
                bike: Default::default(),
                osm_way: k as i64,
                profile: Vec::new(),
            })
            .collect();
        Arc::new(RoadNetwork::new(RoadGraph {
            vertices,
            edges,
            boundary_vertices: Default::default(),
        }))
    }

    /// Free ride starting on the top row's second edge (vertex 1 → 2),
    /// 50 m in, riding east.
    pub(crate) fn free_session() -> Session {
        let net = grid_network();
        let edge = (0..net.graph().edges.len())
            .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
            .unwrap();
        Session::free_ride(
            net,
            FreeRideStart {
                edge,
                offset_m: 50.0,
                forward: true,
            },
        )
    }

    fn pedal(s: &mut Session, id: RiderId, watts: f64) {
        s.apply_input(
            id,
            1,
            RiderInput {
                power_w: watts,
                ..Default::default()
            },
        );
    }

    #[test]
    fn free_ride_bots_spread_over_the_graph() {
        let mut s = free_session();
        assert!(s.is_free_ride());
        let bots: Vec<RiderId> = (0..4).map(|i| s.add_bot(format!("b{i}"), 200.0)).collect();
        let starts = s.take_path_changes();
        assert_eq!(starts.len(), 4);
        assert!(starts.iter().all(|c| c.reset && c.first_index == 0));
        let (mut changes, mut spread) = (0, 0.0f64);
        for t in 0..(240 * 50) {
            s.step();
            changes += s.take_path_changes().len();
            if t % 250 == 0 {
                // How far apart the bots are (they part at junctions).
                let at: Vec<[f64; 3]> = bots
                    .iter()
                    .map(|&b| {
                        s.track(b)
                            .sample(s.rider_state(b).unwrap().distance)
                            .position
                    })
                    .collect();
                for a in &at {
                    for b in &at {
                        spread = spread.max((a[0] - b[0]).hypot(a[2] - b[2]));
                    }
                }
            }
        }
        // Four minutes: over a kilometre each, through several junctions,
        // and their ways part.
        let ends: Vec<[f64; 3]> = bots
            .iter()
            .map(|&b| {
                let d = s.rider_state(b).unwrap().distance;
                assert!(d > 1200.0, "{d}");
                s.track(b).sample(d).position
            })
            .collect();
        assert!(changes >= 12, "{changes}");
        assert!(spread > 150.0, "{spread}");
        // Positions stay on the grid roads (x or z a multiple of 300 m).
        for p in &ends {
            let on = |v: f64| (v / 300.0 - (v / 300.0).round()).abs() * 300.0 < 4.0;
            assert!(on(p[0]) || on(p[2]), "{p:?}");
        }
    }

    #[test]
    fn free_ride_formation_starts_behind_on_the_start_edge() {
        let mut s = free_session();
        let bots: Vec<RiderId> = (0..10).map(|i| s.add_bot(format!("b{i}"), 200.0)).collect();
        let me = s.add_rider("me", RiderProfile::default());
        let width = s
            .network()
            .unwrap()
            .edge(s.free.as_ref().unwrap().1.edge)
            .width_m;
        // Everyone at distance 0 of their own path; the paths start on
        // the start edge at the formation's places.
        let mut at: Vec<(f64, f64)> = Vec::new();
        for &id in bots.iter().chain([&me]) {
            let st = s.rider_state(id).unwrap();
            assert_eq!(st.distance, 0.0);
            let (e, fwd, o) = s.path(id).unwrap().locate(0.0).unwrap();
            assert_eq!(e, s.free.as_ref().unwrap().1.edge);
            assert!(fwd);
            at.push((o, st.lateral_offset));
        }
        assert_formation(&at, width);
        // Front row at the start point (50 m), the client in its centre:
        // on the riding line (6 m: 1.5 m) less the row's 0.6 m shift in.
        assert_eq!(at[10].0, 50.0);
        assert!((at[10].1 - 0.9).abs() < 1e-9, "{:?}", at[10]);
        // Pairs on the 6 m road (5.2.1): six rows.
        assert!(at.iter().all(|&(o, _)| (35.0..=50.0).contains(&o)));
        // They ride off without trouble.
        for _ in 0..(30 * 50) {
            s.step();
        }
        for &b in &bots {
            assert!(s.rider_state(b).unwrap().distance > 100.0);
        }
    }

    #[test]
    fn free_ride_formation_moves_forward_near_the_edge_start() {
        let net = grid_network();
        let edge = (0..net.graph().edges.len())
            .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
            .unwrap();
        let mut s = Session::free_ride(
            net,
            FreeRideStart {
                edge,
                offset_m: 2.0,
                forward: true,
            },
        );
        for i in 0..9 {
            s.add_bot(format!("b{i}"), 200.0);
        }
        let at: Vec<(f64, f64)> = s
            .snapshot()
            .iter()
            .map(|r| {
                let (_, _, o) = s.path(r.id).unwrap().locate(0.0).unwrap();
                (o, r.state.lateral_offset)
            })
            .collect();
        assert_formation(&at, s.network().unwrap().edge(edge).width_m);
        // Slots 1..=9: four rows, the last one at the edge's start.
        let min = at.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        assert!(min.abs() < 1e-9, "{at:?}");
        // The path changes broadcast the final places.
        let changes = s.take_path_changes();
        assert_eq!(changes.len(), 9);
        assert!(changes.iter().all(|c| c.reset && c.start_m == 0.0));
    }

    #[test]
    fn route_ride_bots_stay_on_the_route_riders_may_leave_and_rejoin() {
        let net = grid_network();
        let e = |a: u32, b: u32| {
            (0..net.graph().edges.len())
                .find_map(|i| {
                    let x = net.edge(i);
                    if (x.from.0, x.to.0) == (a, b) {
                        Some(Segment::whole(&net, i, true))
                    } else if (x.from.0, x.to.0) == (b, a) {
                        Some(Segment::whole(&net, i, false))
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        // East along the top row to vertex 2, south to 10, east to 11.
        let plan = RoutePlan::new(
            &net,
            "test route",
            vec![e(0, 1), e(1, 2), e(2, 6), e(6, 10), e(10, 11)],
            false,
        )
        .unwrap();
        let mut s = Session::route_ride(net.clone(), Arc::new(plan));
        assert_eq!(s.route().name(), "test route");
        assert!(s.plan().is_some() && s.is_free_ride());
        let me = s.add_rider("me", RiderProfile::default());
        let bot = s.add_bot("bot", 220.0);
        pedal(&mut s, me, 250.0);
        // At vertex 1 (straight on is the route) the client turns right.
        let (j, _) = s.path(me).unwrap().next_junction().unwrap();
        assert_eq!(j.route, Some(j.default));
        let right = j
            .exits
            .iter()
            .find(|x| x.class == ocw_world::TurnClass::Right)
            .unwrap();
        let choice = TurnChoice {
            junction: j.vertex,
            edge: right.edge,
            forward: right.forward,
        };
        assert!(s.set_turn(me, 1, j.vertex, Some(choice)));
        for _ in 0..(60 * 50) {
            s.step();
        }
        let off = s.path(me).unwrap().route_state().unwrap();
        assert!(
            matches!(off, ocw_world::RouteState::Off { left_at: 1, .. }),
            "{off:?}"
        );
        // The bot is still on it.
        let bot_d = s.rider_state(bot).unwrap().distance;
        assert!(s.path(bot).unwrap().on_route_at(bot_d));
        // Back to the route.
        s.rejoin_route(me, None).unwrap();
        assert!(matches!(
            s.path(me).unwrap().route_state(),
            Some(ocw_world::RouteState::On { .. })
        ));
        assert!(!s.take_path_changes().is_empty());
        assert!(s.rejoin_route(me, None).is_err(), "already on it");
        for _ in 0..(150 * 50) {
            s.step();
        }
        let d = s.rider_state(me).unwrap().distance;
        assert!(
            s.path(me).unwrap().on_route_at(d)
                || s.path(me).unwrap().route_progress(d).unwrap().finished
        );
        // Plain free rides cannot rejoin anything.
        let mut f = free_session();
        let r = f.add_rider("r", RiderProfile::default());
        assert!(f.rejoin_route(r, None).is_err());
    }

    #[test]
    fn route_ride_formation_starts_on_the_route_from_its_start() {
        let net = grid_network();
        let e = |a: u32, b: u32| {
            let i = (0..net.graph().edges.len())
                .find(|&i| (net.edge(i).from.0, net.edge(i).to.0) == (a, b))
                .unwrap();
            Segment::whole(&net, i, true)
        };
        let plan = RoutePlan::new(&net, "row", vec![e(0, 1), e(1, 2), e(2, 3)], false).unwrap();
        let mut s = Session::route_ride(net.clone(), Arc::new(plan));
        let bots: Vec<RiderId> = (0..9).map(|i| s.add_bot(format!("b{i}"), 200.0)).collect();
        let me = s.add_rider("me", RiderProfile::default());
        let spots = spots(&s);
        assert_formation(&spots, 6.0);
        // The route begins at the start point: the rows go forward from
        // it, the client in the front row's centre, everyone on the route.
        assert_eq!(spots.iter().map(|p| p.0).fold(f64::INFINITY, f64::min), 0.0);
        // (Ten riders in pairs on the 6 m road: five rows.)
        let front = 4.0 * FORMATION_ROW_GAP_M;
        let st = s.rider_state(me).unwrap();
        assert_eq!(st.distance, front);
        assert!((st.lateral_offset - 0.9).abs() < 1e-9, "{st:?}");
        for &id in bots.iter().chain([&me]) {
            let d = s.rider_state(id).unwrap().distance;
            assert!(s.path(id).unwrap().on_route_at(d));
        }
    }

    #[test]
    fn free_ride_client_turns_where_it_chose() {
        let mut s = free_session();
        let me = s.add_rider("me", RiderProfile::default());
        pedal(&mut s, me, 250.0);
        // The next junction is vertex 2; choose right (south).
        let (j, _) = s.path(me).unwrap().next_junction().unwrap();
        let right = j
            .exits
            .iter()
            .find(|e| e.class == ocw_world::TurnClass::Right)
            .unwrap();
        let choice = TurnChoice {
            junction: j.vertex,
            edge: right.edge,
            forward: right.forward,
        };
        assert!(s.set_turn(me, 1, j.vertex, Some(choice)));
        assert!(!s.set_turn(me, 1, j.vertex, None), "stale");
        for _ in 0..(60 * 50) {
            s.step();
        }
        let d = s.rider_state(me).unwrap().distance;
        assert!(d > 400.0, "{d}");
        let p = s.track(me).sample(d);
        // South of the top row, on the x = 600 m road.
        assert!(
            (p.position[0] - 600.0).abs() < 4.0 && p.position[2] > 100.0,
            "{p:?}"
        );
        assert!(p.direction[1] > 0.99);
    }

    /// Bug of 2026-11-30 ("the junction choices did not have an
    /// effect"): a client predicts ahead of the server, so its intents for
    /// the next junction (a take-back, or a pre-selection) come before the
    /// server reached the current junction's lock point. They must not
    /// change the current junction's choice: right at vertex 2, then left
    /// at vertex 6 (east), both taken.
    #[test]
    fn junction_choices_for_the_next_junction_keep_the_current_one() {
        let mut s = free_session();
        let me = s.add_rider("me", RiderProfile::default());
        pedal(&mut s, me, 250.0);
        let pick = |j: &ocw_world::Junction, class| {
            let e = j.exits.iter().find(|e| e.class == class).unwrap();
            TurnChoice {
                junction: j.vertex,
                edge: e.edge,
                forward: e.forward,
            }
        };
        let (a, _) = s.path(me).unwrap().next_junction().unwrap();
        assert_eq!(a.vertex.0, 2);
        assert!(s.set_turn(me, 1, a.vertex, Some(pick(&a, ocw_world::TurnClass::Right))));
        // What an older client sent once its prediction locked vertex 2:
        // "no choice" for vertex 6, the junction after it.
        assert!(s.set_turn(me, 2, ocw_world::graph::VertexId(6), None));
        // And the pre-selection for vertex 6: left (east, heading south).
        let net = s.network().unwrap().clone();
        let left = TurnChoice {
            junction: ocw_world::graph::VertexId(6),
            edge: (0..net.graph().edges.len())
                .find(|&e| net.edge(e).from.0 == 6 && net.edge(e).to.0 == 7)
                .unwrap(),
            forward: true,
        };
        assert!(s.set_turn(me, 3, left.junction, Some(left)));
        for _ in 0..(200 * 50) {
            s.step();
            if s.rider_state(me).unwrap().distance > 650.0 {
                break;
            }
        }
        let d = s.rider_state(me).unwrap().distance;
        assert!(d > 650.0, "{d}");
        let p = s.track(me).sample(d);
        // Right at 2 (south on x = 600 m), left at 6 (east on z = 300 m).
        assert!(
            (p.position[2] - 300.0).abs() < 4.0 && p.position[0] > 650.0,
            "{p:?}"
        );
        assert!(p.direction[0] > 0.99, "{p:?}");
    }

    /// Realism plan O11: the riders found through the edges they are on
    /// are the ones the scan over everyone found, at the same distances.
    #[test]
    fn others_on_the_path_are_found_through_their_edges() {
        let net = Arc::new(RoadNetwork::new(ocw_world::bench_kit::grid(5, 80.0)));
        let start = FreeRideStart {
            edge: 12,
            offset_m: 5.0,
            forward: true,
        };
        let mut s = Session::free_ride(net, start);
        for i in 0..60 {
            s.add_bot(format!("bot {i}"), 120.0 + f64::from(i % 9) * 30.0);
        }
        let mut found = 0;
        for k in 0..60 * 50 {
            s.step();
            if k % 97 != 0 {
                continue;
            }
            for id in s.bots().into_iter().skip(k % 5).step_by(11) {
                let r = s.riders.get_mut(&id).unwrap();
                r.path.as_mut().unwrap().u_turn(r.state.distance, 8.0);
            }
            let positions: Vec<Pos> = s
                .riders
                .iter()
                .map(|(id, r)| Pos {
                    id: *id,
                    distance: r.state.distance,
                    lateral: 0.0,
                    at: r.path.as_ref().unwrap().locate(r.state.distance),
                    speed: 0.0,
                    target: 0.0,
                    fallen: false,
                })
                .collect();
            let mut on_edge: Vec<_> = positions
                .iter()
                .enumerate()
                .filter_map(|(i, p)| p.at.map(|(e, f, _)| ((e, f), i)))
                .collect();
            on_edge.sort_unstable();
            let mut mapped = Vec::new();
            for (id, r) in &s.riders {
                let (d, path) = (r.state.distance, r.path.as_ref().unwrap());
                map_others(&positions, &on_edge, *id, d, Some(path), &mut mapped);
                let scan: Vec<(usize, f64)> = positions
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.id != *id)
                    .filter_map(|(i, p)| {
                        let (e, f, o) = p.at?;
                        Some((i, path.distance_of(e, f, o, d)?))
                    })
                    .filter(|(_, m)| (m - d).abs() < OTHERS_REACH_M)
                    .collect();
                assert_eq!(mapped, scan);
                found += scan.len();
            }
        }
        assert!(found > 5000, "{found}");
    }

    #[test]
    fn free_ride_u_turns_are_rate_limited() {
        let mut s = free_session();
        let me = s.add_rider("me", RiderProfile::default());
        pedal(&mut s, me, 250.0);
        for _ in 0..(10 * 50) {
            s.step();
        }
        s.take_path_changes();
        assert!(s.u_turn(me, None));
        assert!(!s.u_turn(me, None), "rate limited");
        assert_eq!(s.take_path_changes().len(), 1);
        for _ in 0..(30 * 50) {
            s.step();
        }
        let st = s.rider_state(me).unwrap();
        let after = s.track(me).sample(st.distance);
        // Riding west now, and riding on after the slow loop.
        assert!(after.direction[0] < -0.99, "{after:?}");
        assert!(st.speed > 4.0);
        // Route sessions have no U-turns.
        let mut r = Session::new(Route::test_loop());
        let id = r.add_rider("r", RiderProfile::default());
        assert!(!r.u_turn(id, None));
    }

    #[test]
    fn free_ride_drafting_works_on_shared_roads() {
        let mut s = free_session();
        let a = s.add_rider("a", RiderProfile::default());
        let b = s.add_rider("b", RiderProfile::default());
        pedal(&mut s, a, 250.0);
        pedal(&mut s, b, 250.0);
        // a starts 5 m ahead of b, both in the middle of the road.
        s.teleport(a, 5.0);
        s.set_lateral_target(a, 1, 0.0);
        s.set_lateral_target(b, 1, 0.0);
        for _ in 0..(30 * 50) {
            s.step();
        }
        let gap = s.rider_state(a).unwrap().distance - s.rider_state(b).unwrap().distance;
        assert!(gap < 4.5, "gap {gap}");
    }

    fn steps(s: &mut Session, seconds: f64) {
        for _ in 0..(seconds / SIM_DT).round() as usize {
            s.step();
        }
    }

    /// The echo test's rider (spec 7 *Echo bot*): one per owner, beside
    /// its owner, no start slot, no bot, in no event or standings, gone
    /// with its owner.
    #[test]
    fn an_echo_rider_rides_beside_its_owner() {
        let mut s = Session::new(Route::test_loop()).with_start(100.0);
        let bot = s.add_bot("bot", 200.0);
        let me = s.add_rider("me", RiderProfile::default());
        let other = s.add_rider("other", RiderProfile::default());
        assert_eq!(s.echo_of(me), None);
        let echo = s.place_echo("Echo", me).expect("placed");
        assert_eq!(s.echo_of(me), Some(echo));
        assert_eq!(s.echo_of(other), None, "only its owner has one");
        assert_eq!(s.echo_owner(echo), Some(me));
        assert_eq!(s.echoes(), vec![(echo, me)]);
        assert_eq!(s.place_echo("Echo", me), Some(echo), "one per owner");
        assert_eq!(s.place_echo("Echo", echo), None, "no echo of an echo");
        assert_eq!(s.look(echo), Some(RiderLook::echo()));
        assert!(s.take_build_changes().iter().all(|id| *id != echo));
        pedal(&mut s, me, 250.0);
        // Over a ride: always beside, at the owner's speed.
        let mut worst: f64 = 0.0;
        for _ in 0..(60 * 50) {
            s.step();
            let o = s.rider_state(me).unwrap();
            let e = s.rider_state(echo).unwrap();
            let along = o.distance - e.distance;
            let across = e.lateral_offset - o.lateral_offset;
            assert!((0.5..=3.5).contains(&along), "{along} m behind");
            assert!(across.abs() >= 0.9 || along >= 2.5, "{across} m beside");
            assert!((e.speed - o.speed).abs() < 1e-9);
            worst = worst.max(along.hypot(across));
        }
        assert!(worst < 4.0, "within voice range: {worst} m");
        assert!(s.rider_state(me).unwrap().speed > 5.0);
        assert_eq!(s.bots(), vec![bot], "not a bot");
        // A teleport: it is beside at once.
        s.teleport(me, 900.0).unwrap();
        s.step();
        let o = s.rider_state(me).unwrap();
        let e = s.rider_state(echo).unwrap();
        assert!(
            (o.distance - e.distance - ECHO_BEHIND_M).abs() < 1e-6,
            "{o:?} {e:?}"
        );
        // The owner stops: so does it.
        s.apply_input(
            me,
            2,
            RiderInput {
                power_w: 0.0,
                brake: true,
                ..Default::default()
            },
        );
        steps(&mut s, 8.0);
        assert_eq!(s.rider_state(me).unwrap().speed, 0.0);
        assert_eq!(s.rider_state(echo).unwrap().speed, 0.0);
        let ev = s
            .start_event(EventSpec::Race {
                laps: None,
                length_m: Some(400.0),
            })
            .unwrap();
        assert!(ev.entrants.iter().all(|e| e.id != echo), "not an entrant");
        assert_eq!(ev.entrants.len(), 3);
        assert!(s.event_standings().iter().all(|r| r.id != echo));
        assert!(s.remove_echo(me));
        assert!(!s.remove_echo(me));
        assert_eq!(s.echo_of(me), None);
        // The owner leaves: its Echo rider goes with it.
        let echo = s.place_echo("Echo", me).unwrap();
        assert!(s.remove_rider(me));
        assert!(s.rider_state(echo).is_none());
        assert!(s.echoes().is_empty());
    }

    /// Where it rides: the overtaking side, the other side on the road's
    /// edge, further back where the road is too narrow.
    #[test]
    fn the_echo_place_keeps_to_the_road() {
        // Right-hand traffic, a rider on the line of a 7 m road.
        assert_eq!(
            echo_place(1.75, 7.0, true),
            (ECHO_BEHIND_M, 1.75 - ECHO_SIDE_M)
        );
        // Left-hand traffic mirrors it.
        assert_eq!(
            echo_place(-1.75, 7.0, false),
            (ECHO_BEHIND_M, -1.75 + ECHO_SIDE_M)
        );
        // On the left edge: the other side.
        let limit = physics::lateral_limit(4.0);
        let (b, l) = echo_place(-limit + 0.2, 4.0, true);
        assert_eq!(b, ECHO_BEHIND_M);
        assert!((l - (-limit + 0.2 + ECHO_SIDE_M)).abs() < 1e-9);
        // A 2 m path: no room beside, so behind.
        let (b, l) = echo_place(0.0, 2.0, true);
        assert_eq!(b, ECHO_BEHIND_NARROW_M);
        assert!(l.abs() <= physics::lateral_limit(2.0));
    }

    #[test]
    fn the_echo_rider_takes_no_start_slot() {
        let mut s = Session::new(Route::test_loop()).with_start(100.0);
        let me = s.add_rider("me", RiderProfile::default());
        let mine = s.rider_state(me).unwrap();
        s.place_echo("Echo", me).unwrap();
        let b = s.add_bot("b", 100.0);
        let alone = {
            let mut t = Session::new(Route::test_loop()).with_start(100.0);
            t.add_rider("me", RiderProfile::default());
            let b = t.add_bot("b", 100.0);
            t.rider_state(b).unwrap()
        };
        // The bot gets the slot it gets without the Echo rider.
        let st = s.rider_state(b).unwrap();
        assert_eq!(st.distance, alone.distance);
        assert_eq!(st.lateral_offset, alone.lateral_offset);
        assert_eq!(s.rider_state(me).unwrap(), mine);
    }

    #[test]
    fn the_echo_rider_follows_a_free_ride_path() {
        let mut s = free_session();
        let me = s.add_rider("me", RiderProfile::default());
        pedal(&mut s, me, 250.0);
        steps(&mut s, 10.0);
        s.take_path_changes();
        let echo = s.place_echo("Echo", me).unwrap();
        // The clients learn its path.
        assert!(
            s.take_path_changes()
                .iter()
                .any(|c| c.rider == echo && c.reset)
        );
        for _ in 0..(90 * 50) {
            s.step();
            let d = s.rider_state(echo).unwrap().distance;
            let p = s.path(echo).expect("its own copy of the path");
            let mine = s.path(me).unwrap();
            let a = p.sample(d).position;
            let b = mine.sample(d).position;
            assert!(
                (a[0] - b[0]).hypot(a[2] - b[2]) < 1e-6,
                "on the owner's road"
            );
            let o = s.rider_state(me).unwrap();
            assert!(o.distance - d <= ECHO_BEHIND_NARROW_M + 1e-6);
            let _ = s.take_path_changes();
        }
    }

    #[test]
    fn race_lines_up_holds_through_the_countdown_and_ranks_the_finish() {
        use crate::event::{COUNTDOWN_S, EventChange, Phase};
        let mut s = Session::new(Route::test_loop()).with_start(300.0);
        let slow = s.add_bot("slow", 100.0);
        let fast = s.add_bot("fast", 300.0);
        let me = s.add_rider("me", RiderProfile::default());
        pedal(&mut s, me, 200.0);
        steps(&mut s, 10.0);
        let lap = s.route().length();
        let ev = s
            .start_event(EventSpec::Race {
                laps: None,
                length_m: Some(400.0),
            })
            .unwrap();
        // A loop: the start line is the start / finish, one lap in.
        assert_eq!(ev.start_line_m, lap);
        assert_eq!(ev.phase, Phase::Countdown);
        assert_eq!(ev.entrants.len(), 3);
        assert_eq!(
            s.take_event_changes(),
            vec![EventChange::Phase(Phase::Countdown)]
        );
        // The client in the front row's centre, the bots beside it.
        let st = s.rider_state(me).unwrap();
        assert_eq!((st.distance, st.speed), (lap, 0.0));
        // On the riding line's row (1.75 m, shifted 0.35 m in).
        assert!((st.lateral_offset - 1.4).abs() < 1e-9, "{st:?}");
        assert_eq!(s.rider_state(slow).unwrap().distance, lap);
        assert!((s.rider_state(fast).unwrap().lateral_offset - 2.6).abs() < 1e-9);
        // Held during the countdown although everyone pedals.
        steps(&mut s, COUNTDOWN_S - 0.5);
        assert_eq!(s.rider_state(me).unwrap().distance, lap);
        assert_eq!(s.event().unwrap().phase, Phase::Countdown);
        steps(&mut s, 1.0);
        assert_eq!(s.event().unwrap().phase, Phase::Running);
        assert!(s.rider_state(me).unwrap().distance > lap);
        assert!(
            s.take_event_changes()
                .contains(&EventChange::Phase(Phase::Running))
        );
        // Live standings: the strong bot leads.
        steps(&mut s, 20.0);
        let st = s.event_standings();
        assert_eq!(st[0].id, fast, "{st:?}");
        assert_eq!(st.last().unwrap().id, slow);
        // Everyone finishes; times in order, the race is over.
        steps(&mut s, 120.0);
        let ev = s.event().unwrap();
        assert_eq!(ev.phase, Phase::Finished, "{ev:?}");
        assert!(s.wild_allowed(), "the restriction ends with the event");
        let st = s.event_standings();
        assert_eq!(
            st.iter().map(|r| r.id).collect::<Vec<_>>(),
            [fast, me, slow]
        );
        let times: Vec<f64> = st.iter().map(|r| r.finish_s.unwrap()).collect();
        assert!(times.windows(2).all(|w| w[0] < w[1]), "{times:?}");
        // 400 m at 300 W from standing: roughly 35 to 60 s.
        assert!((30.0..70.0).contains(&times[0]), "{times:?}");
        let finishes = s
            .take_event_changes()
            .iter()
            .filter(|c| matches!(c, EventChange::Finished { .. }))
            .count();
        assert_eq!(finishes, 3);
        // After the finish everyone rides on.
        let d = s.rider_state(me).unwrap().distance;
        steps(&mut s, 1.0);
        assert!(s.rider_state(me).unwrap().distance > d);
        assert!(s.cancel_event().is_some());
        assert!(s.event().is_none());
    }

    #[test]
    fn open_routes_start_behind_the_formation_and_check_the_length() {
        let road = Route::from_points(
            "road",
            "Road",
            vec![[0.0, 0.0, 0.0], [2000.0, 0.0, 0.0]],
            false,
            7.0,
        )
        .unwrap();
        let mut s = Session::new(road).with_start(800.0);
        for i in 0..5 {
            s.add_bot(format!("b{i}"), 200.0);
        }
        s.add_rider("me", RiderProfile::default());
        let err = s
            .start_event(EventSpec::Race {
                laps: Some(2),
                length_m: None,
            })
            .unwrap_err();
        assert!(err.contains("loop"), "{err}");
        assert!(
            s.start_event(EventSpec::Race {
                laps: None,
                length_m: Some(2500.0),
            })
            .is_err()
        );
        let ev = s
            .start_event(EventSpec::Race {
                laps: None,
                length_m: None,
            })
            .unwrap();
        // Six riders: two rows, the last at 0 m, the line 3 m ahead.
        assert_eq!(ev.start_line_m, FORMATION_ROW_GAP_M);
        assert_eq!(
            ev.kind.length_m(),
            Some(crate::event::DEFAULT_LENGTH_M.min(2000.0 - FORMATION_ROW_GAP_M))
        );
        let min = spots(&s).iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        assert_eq!(min, 0.0);
        // Free ride has no course.
        let mut f = free_session();
        f.add_rider("r", RiderProfile::default());
        assert!(
            f.start_event(EventSpec::TimeTrial {
                laps: None,
                length_m: None
            })
            .is_err()
        );
    }

    #[test]
    fn time_trials_have_no_drafting() {
        // Two equal riders, one 2 m straight behind the other: in a race
        // the one behind drafts and closes up; in a time trial the gap
        // stays.
        let run = |spec: EventSpec| {
            let mut s = Session::new(Route::test_loop());
            let a = s.add_rider("a", RiderProfile::default());
            let b = s.add_rider("b", RiderProfile::default());
            pedal(&mut s, a, 200.0);
            pedal(&mut s, b, 200.0);
            s.start_event(spec).unwrap();
            let d = s.rider_state(a).unwrap().distance;
            s.teleport(b, d - 2.0);
            s.set_lateral_target(b, 1, 0.0);
            steps(&mut s, crate::event::COUNTDOWN_S + 60.0);
            s.rider_state(a).unwrap().distance - s.rider_state(b).unwrap().distance
        };
        let race = run(EventSpec::Race {
            laps: None,
            length_m: Some(3000.0),
        });
        let tt = run(EventSpec::TimeTrial {
            laps: None,
            length_m: Some(3000.0),
        });
        assert!((tt - 2.0).abs() < 0.3, "tt gap {tt}");
        assert!(race < tt - 0.5, "race gap {race}, tt gap {tt}");
    }

    #[test]
    fn group_ride_bots_hold_the_pace_and_regroup() {
        let mut s = Session::new(Route::test_loop());
        // A strong and an easy bot would split up on their own.
        let strong = s.add_bot("strong", 280.0);
        let easy = s.add_bot("easy", 85.0);
        s.start_event(EventSpec::GroupRide {
            target_w: Some(160.0),
        })
        .unwrap();
        steps(&mut s, crate::event::COUNTDOWN_S + 300.0);
        let gap = s.rider_state(strong).unwrap().distance - s.rider_state(easy).unwrap().distance;
        assert!(gap.abs() < 30.0, "gap {gap}");
        // Their power stays around the target.
        for r in s.snapshot() {
            assert!((60.0..300.0).contains(&r.power_w), "{r:?}");
        }
        assert!(s.event_standings().iter().all(|r| r.finish_s.is_none()));
        assert_eq!(s.event().unwrap().phase, crate::event::Phase::Running);
    }

    #[test]
    fn route_ride_events_put_everyone_back_on_the_route() {
        let net = grid_network();
        let e = |a: u32, b: u32| {
            let i = (0..net.graph().edges.len())
                .find(|&i| (net.edge(i).from.0, net.edge(i).to.0) == (a, b))
                .unwrap();
            Segment::whole(&net, i, true)
        };
        let plan = RoutePlan::new(&net, "row", vec![e(0, 1), e(1, 2), e(2, 3)], false).unwrap();
        let mut s = Session::route_ride(net.clone(), Arc::new(plan));
        let bot = s.add_bot("b", 200.0);
        let me = s.add_rider("me", RiderProfile::default());
        steps(&mut s, 30.0);
        s.take_path_changes();
        let ev = s
            .start_event(EventSpec::TimeTrial {
                laps: None,
                length_m: Some(600.0),
            })
            .unwrap();
        assert_eq!(ev.start_line_m, 0.0);
        for id in [me, bot] {
            let st = s.rider_state(id).unwrap();
            assert!(st.distance.abs() < 1e-9, "{st:?}");
            assert!(s.path(id).unwrap().on_route_at(st.distance));
        }
        // The clients get the new paths.
        let changes = s.take_path_changes();
        assert_eq!(changes.len(), 2);
        assert!(changes.iter().all(|c| c.reset));
    }

    /// The best build the shipped catalogue allows on the road bike.
    fn upgraded_road() -> Build {
        let parts: Vec<String> = [
            "wheels.road-carbon.top",
            "tyres.road.race",
            "groupset.road-electronic.top",
            "cockpit.road.integrated",
            "saddle.road.top",
            "seatpost.carbon",
            "pedals.road.top",
        ]
        .map(String::from)
        .to_vec();
        crate::build::build(crate::PartTable::shipped(), ProfileId::Road, &parts)
    }

    /// Two steady bots side by side (no draft) on the same road profile,
    /// one on the stock bike, one upgraded; a race over 1 km in `mode`.
    /// Returns their speeds after 60 s and the finish gap (s).
    fn sprint(mode: Option<PhysicsMode>, rider_profiles: [ProfileId; 2]) -> ([f64; 2], f64) {
        // A flat 5 km circle.
        let pts = (0..2000)
            .map(|i| {
                let t = f64::from(i) / 2000.0 * std::f64::consts::TAU;
                [800.0 * t.cos(), 0.0, 800.0 * t.sin()]
            })
            .collect();
        let flat = Route::from_points("flat", "Flat", pts, true, 7.0).unwrap();
        let mut s = Session::new(flat).with_start(300.0);
        let stock = s.add_bot("Stock", 300.0);
        let upgraded = s.add_bot("Upgraded", 300.0);
        // Out of each other's draft: 4.8 m apart.
        for ((id, p), lane) in [stock, upgraded]
            .into_iter()
            .zip(rider_profiles)
            .zip([-2.4, 2.4])
        {
            s.set_profile(id, RiderProfile::curated(p, 75.0));
            assert!(s.set_bot_power(id, 300.0, true));
            assert!(s.set_bot_lane(id, lane));
        }
        let b = crate::build::build(
            crate::PartTable::shipped(),
            rider_profiles[1],
            &upgraded_road().parts,
        );
        s.set_bike(
            upgraded,
            RiderProfile::curated(rider_profiles[1], 75.0),
            Some(b),
        );
        s.start_event(EventSpec::Race {
            laps: None,
            length_m: Some(3000.0),
        })
        .unwrap();
        s.set_event_physics(mode);
        steps(&mut s, 90.0);
        let v = [stock, upgraded].map(|id| s.rider_state(id).unwrap().speed);
        steps(&mut s, 400.0);
        let finish = |id| {
            s.event()
                .unwrap()
                .entrant(id)
                .and_then(|e| e.finish_s)
                .expect("finished")
        };
        (v, finish(stock) - finish(upgraded))
    }

    /// Open: the parts count within the caps (the upgraded bot is faster,
    /// by at most the flat cap); Profile: parts are cosmetic (identical
    /// speeds); Equal: even different frames ride the same.
    #[test]
    fn race_modes_decide_whether_parts_count() {
        let b = upgraded_road();
        assert!(b.flat_gain > 0.005, "{b:?}");
        let road = [ProfileId::Road, ProfileId::Road];
        let (v, gap) = sprint(Some(PhysicsMode::Open), road);
        let gain = v[1] / v[0] - 1.0;
        assert!(
            gain > 0.005 && gain <= crate::build::FLAT_CAP + 1e-3,
            "{v:?}"
        );
        assert!(
            (gain - b.flat_gain).abs() < 2e-3,
            "{gain} vs {}",
            b.flat_gain
        );
        assert!(gap > 0.5, "the upgraded bot wins by {gap} s");
        // The default for races is Profile: identical speeds and times.
        for mode in [None, Some(PhysicsMode::Profile)] {
            let (v, gap) = sprint(mode, road);
            assert_eq!(v[0], v[1], "{mode:?}");
            assert_eq!(gap, 0.0, "{mode:?}");
        }
        // Profile keeps the frame's profile: a road bike still beats an MTB.
        let (v, _) = sprint(
            Some(PhysicsMode::Profile),
            [ProfileId::Road, ProfileId::Mountain],
        );
        assert!(v[0] > v[1], "{v:?}");
        // Equal: everyone the same, whatever the frame or the parts.
        let (v, gap) = sprint(
            Some(PhysicsMode::Equal),
            [ProfileId::Road, ProfileId::Mountain],
        );
        assert_eq!(v[0], v[1]);
        assert_eq!(gap, 0.0);
    }

    /// A new character or kit design (spec §14 Phase 8 T6) is reported
    /// once (a `RiderBuild` to the others); new colours alone are not
    /// (the snapshots carry them).
    #[test]
    fn character_and_design_changes_are_reported_once() {
        let mut s = Session::new(Route::test_loop());
        let me = s.add_rider("me", RiderProfile::default());
        let _ = s.take_build_changes();
        let mut look = RiderLook {
            jersey: ocw_core::Rgb(0x1E88E5),
            ..Default::default()
        };
        assert!(s.set_look(me, look));
        assert!(s.take_build_changes().is_empty(), "colours: snapshots");
        look.design.number = 9;
        s.set_look(me, look);
        assert_eq!(s.take_build_changes(), vec![me]);
        s.set_look(me, look);
        assert!(s.take_build_changes().is_empty(), "once");
        look.character.hair = 5;
        s.set_look(me, look);
        assert_eq!(s.take_build_changes(), vec![me]);
    }

    /// 4S F5 / spec 2.5: the seeded looks of the world's riders never
    /// change the physics – the same bot with a female or a male look
    /// (body, height, face, hair, the women's cut) rides exactly the same.
    #[test]
    fn female_and_male_looks_ride_exactly_the_same() {
        use ocw_core::looks;
        let ride = |look: RiderLook| {
            let mut s = Session::new(Route::test_loop());
            let id = s.add_bot_with("b", 230.0, RiderProfile::default(), look);
            for _ in 0..3_000 {
                s.step();
            }
            let r = s.snapshot().into_iter().find(|r| r.id == id).unwrap();
            (
                r.state.distance.to_bits(),
                r.state.speed.to_bits(),
                r.power_w.to_bits(),
            )
        };
        let base = ride(RiderLook::default());
        for seed in 0..6u64 {
            for female in [true, false] {
                let look = looks::wear(RiderLook::default(), looks::person(seed, female));
                assert_eq!(ride(look), base, "seed {seed}, female {female}");
            }
        }
    }

    /// The workshop's bike applies at once outside events; an entrant
    /// keeps the bike it started with until the event is over (from the
    /// next start), and the change is reported once for the others.
    #[test]
    fn bike_changes_apply_at_once_or_after_the_event() {
        let mut s = Session::new(Route::test_loop()).with_start(300.0);
        let me = s.add_rider("me", RiderProfile::default());
        let other = s.add_bot("b", 200.0);
        let _ = s.take_build_changes();
        let b = upgraded_road();
        assert_eq!(
            s.set_bike(me, RiderProfile::default(), Some(b.clone())),
            Some(BikeApplied::Now)
        );
        assert_eq!(s.rider_build(me), Some(&b));
        assert_eq!(s.rider_profile(me), Some(b.rider_profile(75.0)));
        assert_eq!(s.physics_mode(me), PhysicsMode::Open);
        assert_eq!(s.take_build_changes(), vec![me]);
        assert!(s.take_build_changes().is_empty(), "once");
        let hash = s.snapshot().iter().find(|r| r.id == me).unwrap().build_hash;
        assert_eq!(hash, b.hash());
        assert_ne!(hash, 0);
        assert_eq!(
            s.snapshot()
                .iter()
                .find(|r| r.id == other)
                .unwrap()
                .build_hash,
            0
        );
        // In a race (Profile by default) the parts are cosmetic.
        s.start_event(EventSpec::Race {
            laps: None,
            length_m: Some(400.0),
        })
        .unwrap();
        assert_eq!(s.physics_mode(me), PhysicsMode::Profile);
        assert_eq!(s.rider_profile(me), Some(RiderProfile::default()));
        // A change in the race waits for its end.
        let mtb = RiderProfile::curated(ProfileId::Mountain, 75.0);
        assert_eq!(s.set_bike(me, mtb, None), Some(BikeApplied::AtNextStart));
        assert_eq!(s.base_profile(me).unwrap().bike, ProfileId::Road);
        assert!(s.take_build_changes().is_empty());
        // Open race: the build counts while it runs.
        s.set_event_physics(Some(PhysicsMode::Open));
        assert_eq!(s.rider_profile(me), Some(b.rider_profile(75.0)));
        // The race ends (cancelled here): the waiting bike applies.
        s.cancel_event();
        assert_eq!(s.rider_profile(me), Some(mtb));
        assert_eq!(s.rider_build(me), None);
        assert_eq!(s.take_build_changes(), vec![me]);
        // Riders not in the event change at once even while it runs
        // (joined after GO: one joining during the countdown is in it,
        // spec 6.2 *Start pen*).
        s.start_event(EventSpec::Race {
            laps: None,
            length_m: Some(400.0),
        })
        .unwrap();
        steps(&mut s, event::COUNTDOWN_S + 0.5);
        let late = s.add_rider("late", RiderProfile::default());
        assert_eq!(s.set_bike(late, mtb, None), Some(BikeApplied::Now));
        assert_eq!(s.physics_mode(late), PhysicsMode::Open);
        assert_eq!(s.set_bike(RiderId(99), mtb, None), None);
    }
}
