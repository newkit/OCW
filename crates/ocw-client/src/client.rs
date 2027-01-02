//! Engine-independent client logic: device samples → server, server messages →
//! prediction (own rider) and interpolation (others) → render view.
//!
//! The Bevy systems in `connection.rs` only move bytes in and out of this type,
//! so the whole client loop is unit-testable without a window or GPU.
//!
//! In free ride (spec §2.2.1) the client also predicts its own path through
//! the road graph: it locks the chosen exit at the lock point like the
//! server does, sends the choice as a `TurnIntent`, and takes the server's
//! `PathUpdate`s as corrections; other riders' paths come only from the
//! server.

use ocw_render::hud::Units;
use std::collections::BTreeMap;
use std::sync::Arc;

use ocw_core::{INTERPOLATION_DELAY_S, ProfileId, RiderId, RiderLook, RiderProfile};
use ocw_devices::DeviceEvent;
use ocw_protocol::v1::{self, client_message::Msg as C, server_message::Msg as S};
use ocw_protocol::{PROTOCOL_VERSION, client_message, decode_server, dequantize, encode};
use ocw_render::{ExitView, JunctionView, RiderView};
use ocw_sim::freeride::{self, TurnChoice, UTURN_INTERVAL_S};
use ocw_sim::{Predictor, RiderState, SnapshotBuffer};
use ocw_world::network::ring::{RingExit, RingRule};
use ocw_world::{Junction, RidePath, RoadNetwork, Route, RoutePlan, RouteState, Track, TurnReason};

use crate::event::{EventClient, GhostKey, GhostOutcome};

mod start_wait;
mod steer_device;
mod steer_log;
mod sync;
mod wild;
pub use start_wait::{STILL_LOADING_EVERY_S, still_loading};
pub use sync::SyncStats;

/// Minimum time between steering messages while the target changes.
pub const STEER_SEND_INTERVAL_S: f64 = 0.05;
/// How many snapshots that still show the own rider off the road a
/// rejoin asked by autodrive ([`ClientCore::set_autodrive`] in wild mode
/// off the road) waits for the server before wild mode comes back (3 s at
/// 10 Hz: the server found no road).
pub const REJOIN_WAIT_SNAPSHOTS: u32 = 30;
/// The prediction locks a junction this much before the server's lock
/// point (m, plus [`LOCK_LEAD_S`] of riding), so a choice made at the
/// last moment still reaches the server before its own lock (spec 2.2.1,
/// *Changeable until the last moment*: the turn intent leaves at once and
/// the prediction runs a one-way delay ahead of the server, so it arrives
/// about when the server's rider is where it was chosen; the lead covers
/// jitter, the server's re-lock grace the rest).
pub const LOCK_LEAD_M: f64 = 2.0;
pub const LOCK_LEAD_S: f64 = 0.25;
/// How long a refused exit change shows in the notice line (s).
pub const JUNCTION_NOTE_S: f64 = 2.5;
/// How long the line why the rider did not start at their picked place
/// shows (s).
const PLACE_NOTE_S: f64 = 10.0;

/// How much earlier than the server the prediction locks at `speed`.
pub fn lock_lead_m(speed: f64) -> f64 {
    LOCK_LEAD_M + LOCK_LEAD_S * speed.max(0.0)
}
/// The ghost rides this far right of the centre line (m), beside the
/// rider (who starts a time trial in the middle of the road).
pub const GHOST_LATERAL_M: f64 = 1.0;
/// Parked cars are drawn up to this far from the rider (m; spec 18B).
pub const PARKED_VIEW_M: f64 = 400.0;
/// Spots of parked cars looked at in one frame at most (the nearest first).
const PARKED_NEW_SPOTS: usize = 8;
/// "Road closed" signs are drawn up to this far from the rider (m; spec
/// 18D, 18L): the closure notice starts at 1.5 km.
pub const CLOSURE_SIGN_VIEW_M: f64 = 1500.0;
/// The own Echo rider is drawn beside the predicted own rider while the
/// server has it at most this far behind (m; spec 7 *Echo bot*: 1 m, 3 m
/// on narrow roads); further (a teleport just now) it is drawn as sent.
pub const ECHO_GAP_MAX_M: f64 = 6.0;
/// Other riders this near the own rider are drawn in the extrapolated
/// present, not in the past (spec 6.2.1 Q3 (b); m) …
pub const PRESENT_NEAR_M: f64 = 15.0;
/// … and from this far on in the past, with a smooth hand-over between.
pub const PRESENT_FAR_M: f64 = 25.0;
/// Dead-end warnings start this far before the end (spec §2.2.2).
pub const DEAD_END_WARNING_M: f64 = 1000.0;
/// The rider's notice at the edge of the built world (spec 4.7.5 W3 (a)).
pub const BUILT_EDGE_NOTICE: &str = "End of the built world – not built yet";
/// The arrow for a vehicle closing in from behind shows at most this long
/// after its cue (s; the cue comes 4 s before it reaches the rider).
pub const VEHICLE_BEHIND_S: f64 = 4.0;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct NetStats {
    pub messages_in: u64,
    pub malformed: u64,
    pub snapshots: u64,
    pub samples_out: u64,
    pub last_snapshot_tick: u64,
    /// Snapshots older than the newest one seen (datagrams can be
    /// reordered on a network link): not taken for the own rider and the
    /// session state; for the others either put in their place (still
    /// ahead of the playback: [`Self::reordered_snapshots`], spec 6.2.1
    /// R1) or dropped.
    pub stale_snapshots: u64,
    /// Older snapshots put in their place in the others' buffer.
    pub reordered_snapshots: u64,
    /// Snapshots whose others' data changed what was drawn (6.2.1 R4):
    /// blended in, or – above the snap threshold – drawn at once.
    pub blended: u64,
    pub snapped: u64,
    /// Free ride: path updates received, and own-path corrections among them.
    pub path_updates: u64,
    /// Snapshots by the ticks they were read late ([`crate::arrival`]):
    /// 0, 1, 2, 3 or more.
    pub late_ticks: [u64; 4],
    /// Snapshots by the ticks the prediction extrapolated them (age and
    /// lateness): 0, 1, 2, 3, 4 or more.
    pub extrapolated_ticks: [u64; 5],
}

/// The note of [`ClientCore::world_version_note`]: `ours` against the
/// server's `theirs`.
pub fn world_version_note(ours: &v1::WorldGridId, theirs: &v1::WorldGridId) -> Option<String> {
    if ours.root_sha256 == theirs.root_sha256 && ours.version == theirs.version {
        return None;
    }
    let short = |g: &v1::WorldGridId| {
        let hex: String = g
            .root_sha256
            .iter()
            .take(4)
            .map(|b| format!("{b:02x}"))
            .collect();
        if hex.is_empty() {
            format!("{} (unsigned)", g.version)
        } else {
            format!("{} (root {hex}…)", g.version)
        }
    };
    Some(format!(
        "world version: this session rides {}, you ride {} – the roads are the same, rebuilt places may look different; open the world again to ride the session's version",
        short(theirs),
        short(ours)
    ))
}

/// Something the user should be told about (shown in the console).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    Joined {
        rider_id: RiderId,
        route_id: String,
    },
    Rejected(String),
    CommandResult(String),
    /// The server did not switch the world this client asked for
    /// ([`ClientCore::asked_world`]): why. The apps say it on the screen
    /// (the menu it was asked from has closed).
    WorldRefused(String),
    /// The answer to a voice token request (spec §7).
    Voice(v1::VoiceGrant),
    /// The session rides another world now (spec §3.2.1, the host's
    /// World → Change world): load it and join again.
    WorldChange(Box<v1::WorldChange>),
    /// God mode (spec §14 Phase 13): the server's answer, and what changed.
    God {
        event: Option<crate::god_state::GodEvent>,
        message: String,
    },
    /// The own ride was restarted at the session's start place (spec 6.1
    /// *Restart on a server*): the apps start a new recording and ride
    /// time.
    Restarted,
}

/// Free-ride state of the client.
#[derive(Debug, Clone)]
struct FreeRide {
    net: Arc<RoadNetwork>,
    /// Route ride: the route the own path follows (spec §2.7).
    plan: Option<Arc<RoutePlan>>,
    /// The own path, predicted (shared with the render view).
    own: Option<Arc<RidePath>>,
    /// The other riders' paths, from the server.
    others: BTreeMap<RiderId, Arc<RidePath>>,
    /// Exit chosen for the next junction (`None`: the default).
    choice: Option<TurnChoice>,
    turn_seq: u32,
    /// Last choice sent: for which junction, and what.
    turn_sent: Option<(ocw_world::graph::VertexId, Option<TurnChoice>)>,
    last_u_turn_s: Option<f64>,
    /// The junction locked last, until passed: (junction, its path
    /// distance, the exit taken).
    locked: Option<(Junction, f64, usize)>,
    /// A refused exit change (too late) and when (the client's clock):
    /// the notice's line for [`JUNCTION_NOTE_S`] (spec 2.2.1).
    junction_note: Option<(String, f64)>,
    /// The package route the server rides when this client has no plan
    /// for it (joined from a ride of its own, [`ClientCore::follow_server_course`]).
    served: Option<String>,
    /// The server's route some of whose roads are not here yet
    /// ([`ClientCore::waits_for_roads`]).
    waits_for: Option<ocw_world::GraphRoute>,
    /// Another rider's new path (a restart, a jump), waiting for the next
    /// snapshot: the places before it are on the old one (spec 6.1
    /// *Restart on a server*).
    jumps: BTreeMap<RiderId, Arc<RidePath>>,
    /// Riders whose snapshot says they jumped before their new path came:
    /// not drawn until it comes.
    awaiting: std::collections::BTreeSet<RiderId>,
    /// A legacy server still announces reversals as a whole road frame.
    wild_positions: bool,
    /// Drawn from a physical position instead of a replicated itinerary.
    wild_others: std::collections::BTreeSet<RiderId>,
    /// A restart or formation path can arrive ahead of its snapshot.
    /// Wait for that confirmation before installing it.
    pending_reset: Option<v1::PathUpdate>,
    /// Progress saved once at entry, to resume when wild ends.
    route_left: Option<ocw_world::RouteState>,
}

pub struct ClientCore {
    /// The units of the texts for the rider ([`ClientCore::set_units`]).
    units: Units,
    route: Route,
    free: Option<FreeRide>,
    /// The own weight and the frame's curated profile (spec §2.5).
    profile: RiderProfile,
    /// The own bike's parts and their build (spec §14 Phase 4, 4G; the
    /// same pure code and catalogue as the server's), the server's word on
    /// it (`RiderBuild`), and what the prediction rides with now (the race
    /// mode in force).
    parts: Vec<String>,
    own_build: Option<ocw_sim::Build>,
    own_effect: Option<ocw_protocol::BuildInfo>,
    effective: RiderProfile,
    /// The other riders' builds (`RiderBuild`, once per change) and the
    /// hash each snapshot names (a build is drawn only while they agree).
    builds: BTreeMap<RiderId, ocw_protocol::BuildInfo>,
    build_hashes: BTreeMap<RiderId, u32>,
    /// The own cosmetic look (sent in the hello, spec §2.5).
    look: RiderLook,
    name: String,
    /// The name the server shows and its note when it replaced the
    /// hello's (spec §14 Phase 4, 4N N1; from the Welcome).
    shown_name: Option<String>,
    name_note: Option<String>,
    /// `Welcome.physics_model` of the session's server (0 from an older one).
    server_physics_model: u32,
    /// The grid world's version this client rides (its pinned root, spec
    /// 4.7.4 S-3c) and the one the session's server named in its Welcome.
    world_grid: Option<v1::WorldGridId>,
    server_grid: Option<v1::WorldGridId>,
    rider_id: Option<RiderId>,
    predictor: Predictor,
    /// Predicted state before the last physics step: rendering interpolates
    /// between it and the current one, so motion is smooth at any frame rate.
    prev_state: RiderState,
    /// The own rider's bumps over road damage (spec Phase 8 Q12), from
    /// the prediction.
    road_bumps: crate::road_bumps::RoadBumps,
    /// Steering target (lateral offset); set from the first own snapshot.
    lateral_target: Option<f64>,
    /// Lean steering (rad, positive = right), the arrow keys; replaces the
    /// target while set.
    lean: Option<f64>,
    /// Wild mode: not bound to the road.
    wild: bool,
    /// Autodrive on when the ride starts (setting `controls.autodrive`).
    autodrive_at_start: bool,
    steer_seq: u32,
    /// Last steering intent sent ((lean mode, mrad or cm, wild)) and when.
    steer_sent: Option<((bool, i32, bool, bool), f64)>,
    /// The others' states by server tick (spec 6.2.1 R1, R3).
    others: SnapshotBuffer,
    /// The tick the others are drawn at (6.2.1 R1, R2).
    playback: ocw_sim::playback::PlaybackClock,
    /// Each other rider's visual offset: drawn minus true (6.2.1 R4).
    others_offset: BTreeMap<RiderId, ocw_sim::smoothing::VisualOffset>,
    /// The others' present weights (6.2.1 Q3): (since, from, to).
    present_w: BTreeMap<RiderId, (f64, f64, f64)>,
    /// How old the snapshot of `others_now` is (s; 6.2.1 R3).
    others_now_age_s: f64,
    /// The client's time as last seen (a snapshot's read time, moved on by
    /// every prediction step since): for what is asked without a time.
    clock_s: f64,
    /// Latest known state of the other riders, advanced every physics tick
    /// (for predicting the local rider's drafting).
    others_now: Vec<(RiderId, RiderState)>,
    /// Others flying in god mode in the last snapshot (out of the
    /// collisions, spec §14 Phase 13).
    flying_others: Vec<RiderId>,
    /// The own rider's contacts with the others are predicted (spec §14
    /// Phase 12, 6.1; on – off only for measurements).
    predict_rider_contacts: bool,
    names: BTreeMap<RiderId, (String, f64)>,
    /// Every rider's bike and look from the snapshots (no look: an old
    /// server; the renderer picks colours).
    looks: BTreeMap<RiderId, (ProfileId, Option<RiderLook>)>,
    /// The own status signs, sent with every sample (spec §2.6).
    status: v1::RiderStatus,
    /// The others' status signs from the snapshots (spec §2.6).
    statuses: BTreeMap<RiderId, v1::RiderStatus>,
    power_w: f64,
    cadence_rpm: Option<f64>,
    heart_rate_bpm: Option<f64>,
    /// A cadence sensor gives the cadence (spec 14 Phase 17, 17E): the
    /// power events' cadence is not used while it does; `None` inside: the
    /// sensor has none now (lost: no frozen value).
    sensor_cadence: Option<Option<f64>>,
    /// The wheel's revolutions per second from a speed sensor (info).
    wheel_rps: Option<f64>,
    /// The rider's wheel circumference (mm) for the speed sensor; `None`:
    /// the bike family's ([`ocw_core::bike::BikeType::wheel_circumference_mm`]).
    wheel_mm: Option<u32>,
    /// What the sensors in use said about themselves (the FIT
    /// `device_info`, spec 14 Phase 17 A6), one per sensor.
    sensors: Vec<ocw_devices::SensorInfo>,
    /// Extra power from the keyboard, on top of the device power (a
    /// trainer's, a power meter's or the virtual trainer's; spec 3.2
    /// *Power source and the power keys*: always added, 0 – 1000 W).
    key_power_w: f64,
    /// Counts the times the client set the keyboard power by itself (a
    /// trainer started sending: back to 0 W), so `input::KeyThrottle`
    /// follows.
    key_power_epoch: u32,
    /// A trainer or power meter sent in this ride: its reconnect after a
    /// lost link keeps the keyboard part (only the first one starts it at
    /// 0 W).
    trainer_seen: bool,
    /// The power device is virtual (the virtual trainer): no hearts
    /// (spec §14 Phase 4, 4E).
    virtual_device: bool,
    /// Hearts the server credited the own rider in this session.
    hearts: u32,
    braking: bool,
    /// The power keys' hint at the soft lock at 0 W (spec 3.2 *Soft lock
    /// at 0 W*): set by `input::KeyThrottle`, shown in the status line.
    key_hint: Option<&'static str>,
    wild_denied_at: Option<f64>,
    /// The power source and the brake's release by pedalling
    /// ([`crate::power_source`]).
    power_gate: crate::power_source::PowerGate,
    /// The own ride is paused (spec 14 Phase 10, 10D.2: the desktop shares
    /// its trainer with a browser, whose ride counts): no power reaches the
    /// server, the brake holds the rider, no hearts.
    paused: bool,
    last_sample_us: u64,
    seq: u32,
    stats: NetStats,
    /// How old a snapshot is on arrival (half the round trip; 0 for the
    /// in-process server): the prediction extrapolates it by this much.
    snapshot_age_s: f64,
    /// How late each snapshot is read (in ticks, against the freshest):
    /// the prediction and the others' interpolation take it into account.
    arrival: crate::arrival::ArrivalClock,
    /// Tests only: the arrival clock off – a snapshot read late counts as
    /// fresh, v5.40's 25 fps bug (the regression check of spec 11.4.2 S3).
    #[cfg(test)]
    v540_bug: bool,
    /// The steering mode saved while the menu holds autodrive.
    menu_hold: Option<HeldSteering>,
    /// Autodrive asked off the road in wild mode (spec 5.2.1 *Autodrive
    /// leaves wild mode*): the steering intents ask the server to put the
    /// rider on the nearest road; the snapshots left to wait for it.
    rejoin_road: Option<u32>,
    /// Autodrive asked beside the road in wild mode: the intents stay wild
    /// (the server's band holds the rider, no sideways jump) while
    /// autodrive steers back onto the road; wild mode ends there.
    wild_return: bool,
    /// A steering plate (spec 3.4.3): its state and calibration, the
    /// junction gesture and what it did to the steering mode
    /// (`client/steer_device.rs`).
    steer_device: steer_device::SteerDevice,
    /// The steering debug log's tap: its events while it is on, and the
    /// last state the server confirmed (`client/steer_log.rs`).
    steer_log: crate::steering_log::Tap,
    confirmed: Option<(RiderState, u64)>,
    /// The current event (spec §2.3) and the time trial's ghost.
    event: EventClient,
    /// The last snapshot's server tick and client time it arrived.
    last_snapshot_at: Option<(u64, f64)>,
    /// The server offers voice chat (`Welcome.voice`).
    voice_offered: bool,
    /// Human riders in the session (from the last snapshot).
    human_riders: u32,
    /// The server gives riders an own Echo rider on request
    /// (`Welcome.echo_bot` and `own_echo`; spec 7 *Echo bot*), the own one
    /// on the road, and how far behind the own rider it rode in the last
    /// snapshot (m) – it is drawn that far behind the predicted rider.
    echo_bot: bool,
    echo_gap_m: Option<f64>,
    /// An older server's shared Echo rider (standing still for everyone):
    /// not drawn – that server has no echo test for this client.
    echo_hidden: Option<RiderId>,
    /// The server accepts dev commands (`Welcome.dev_commands`).
    dev_commands: bool,
    /// The server restarts rides (`Welcome.ride_restart`, spec 6.1).
    ride_restart: bool,
    /// The server starts a rider at a place they name
    /// (`Welcome.starts_at_place`), the place the hello names, and why the
    /// server did not put the rider there, with when it said so.
    starts_at_place: bool,
    start_at: Option<(f64, f64)>,
    /// Which exit of a roundabout the rider takes with no key pressed
    /// (`ride.roundabout_exit`, spec 2.2.1 *Off the roundabout*), whether
    /// the server lets each rider choose (`Welcome.roundabout_exits`; else
    /// straight on), whether it was ever changed, and the messages
    /// about it to send.
    ring_exit: RingExit,
    ring_offered: bool,
    ring_changed: bool,
    ring_out: std::collections::VecDeque<Vec<u8>>,
    place_note: Option<(String, f64)>,
    /// The `WorldRequest`s sent that the server has neither refused nor
    /// answered with a switch (a second one while it loads is refused by
    /// itself, and the load can still fail).
    worlds_asked: u32,
    /// Each rider's restarts in the last snapshot (`RiderUpdate.restarts`):
    /// a change is a jump to the start, drawn as a teleport.
    restarts: BTreeMap<RiderId, u32>,
    /// The own rider restarted (shown once by the next snapshot notice).
    restarted: bool,
    /// The own ride's climbing (spec 3.2 *Climbing next to the
    /// distance*): the elevation gain since the ride's start along the
    /// road ridden, with the FIT summary's hysteresis; and the distance of
    /// its last step.
    climbing: ocw_fit::Ascent,
    climbing_at: Option<f64>,
    /// The server credits the hearts of this ride itself
    /// (`Welcome.hearts_credited`, spec 14 Phase 4, 4O Q19).
    hearts_credited: bool,
    echo_rider: Option<RiderId>,
    /// The session's world clock (spec §14 Phase 9): the server's, advanced
    /// smoothly between snapshots, and its last message.
    clock: ocw_sky::ClockPredictor,
    clock_info: Option<ocw_protocol::ClockInfo>,
    /// The session's weather (spec §14 Phase 9, S4): the server's, eased
    /// between snapshots, and the lightning strikes.
    weather: crate::weather::WeatherClient,
    /// Who may switch the world (from the welcome).
    world_access: Option<ocw_protocol::ClockAccess>,
    /// Who may enter god mode (spec §14 Phase 13A; `None`: not yet told).
    god_access: Option<ocw_protocol::ClockAccess>,
    /// Unicorn mode: the own flight and the other riders' unicorns.
    god: crate::god_state::GodCore,
    god_others: crate::god_state::OtherGods,
    /// A god-mode change found in a snapshot (the server ended it).
    god_notice: Option<crate::god_state::GodEvent>,
    /// Collisions (spec §14 Phase 12): the rules, crashes and bumps from
    /// the server, the own autodrive's avoidance (as the server's), the
    /// own rider down in the last snapshot, the proximity cue setting.
    collisions: crate::collisions::CollisionClient,
    /// The session's road traffic and air seed (spec 14 Phase 18, T1).
    traffic: crate::traffic::TrafficClient,
    /// The road vehicles near the rider (spec 14 Phase 18, 18E T5).
    vehicles: crate::vehicles::ClientVehicles,
    /// The parked cars of the free ride's world while the road traffic is
    /// on (spec 18B: from the package, no network; the server has the
    /// same).
    parked: Option<Arc<ocw_sim::traffic::parked::ParkedCars>>,
    /// Live aircraft (spec 14 Phase 18, 18E T10).
    live_air: crate::live_air::LiveAirClient,
    /// Live road events (spec 18E T13).
    live_road: crate::live_road::LiveRoadClient,
    avoid: ocw_sim::avoid::AvoidState,
    was_down: bool,
    proximity_cue: bool,
    /// The "last moment" warning (`ride.hit_warning`, spec §14 Phase 12D).
    hit_warning: bool,
    /// Damage (spec §14 Phase 12E / 12F): every rider's from the server,
    /// the own widget; the condition the hello carries from earlier rides
    /// (Phase 12 Q6; never for anonymous riders).
    damage: crate::damage::DamageClient,
    carried: Option<v1::DamageState>,
    /// The signed-in rider's access token for the hello (spec §9.1).
    access_token: Option<String>,
    /// The last Welcome's rejoin token (spec 6.2 *Rejoin*): the next hello
    /// carries it, so a rejoin after a lost connection takes the rider
    /// over while the server still has it.
    rejoin_token: Option<String>,
    /// The room of the server the hello joins (spec 6.2 *Rooms*; none:
    /// `main`).
    room: Option<String>,
    /// The last Welcome took the rider over (`Welcome.resumed`).
    resumed: bool,
    /// The ride waits until the rider sees it (spec 3.2.8 stage 10).
    start: start_wait::StartWait,
    /// The other riders' photographer shots (spec §2.11, v4.38).
    photos: crate::photographer::RemoteShots,
    /// Voice blocks (spec §7.1.7 Q9): the server this client rides on
    /// (the scope of name keys, `ocw_voice::riders::server_scope`), the
    /// riders' signed-in accounts from the snapshots, and the riders the
    /// server keeps apart from this one (`VoiceApart`).
    server_scope: String,
    accounts: BTreeMap<RiderId, String>,
    voice_apart: std::collections::BTreeSet<RiderId>,
    /// The server's word that the own rider is beyond the room's bound
    /// (spec 4.7.5 E2 part 2): the line both apps show, until it says the
    /// rider is back in.
    room_bound: Option<String>,
    /// The riders who cannot hear this one (`NotHearingYou`, spec §7.1.7
    /// Q17: worked out by the server per viewer): the headphones it sees.
    not_hearing_you: std::collections::BTreeSet<RiderId>,
    /// Whose voice this rider may receive and who may receive its own
    /// (`VoiceHearing`, spec §7.1.7 Q6); `None` until the server said.
    voice_hearing: Option<ocw_voice::audience::Hearing>,
    /// Where leaves lie on the roads and their season (spec 4.6.2 Q6:
    /// wet leaves cost a little speed and wobble the bike, predicted as
    /// the server rides them).
    leaf_map: Option<Arc<ocw_world::leaves::LeafMap>>,
    leaf_season: ocw_sim::leaves::LeafSeason,
    /// The other riders off the road (spec §14 Phase 13A): their places
    /// from the snapshots (interpolated like their states) and the last
    /// known with the distance it was at.
    off_others: ocw_sim::offroad::PoseBuffer,
    off_now: BTreeMap<RiderId, (ocw_sim::offroad::OffRoadPose, f64)>,
    /// The landing check's index of the world's solids (the ring is
    /// looked up 4 times a second, spec §14 Phase 13A).
    landing_world: std::sync::Mutex<ocw_sim::collide::WorldCache>,
    landing_ticks: std::sync::atomic::AtomicU64,
    /// Spec 6.2.1 N6 – N11 (compact snapshots, redundant samples, the
    /// input ack and replay, the own visual offset, late junction choices).
    sync: sync::NetSync,
    /// A world of several UTM zones (spec 4.7.5 W1, E3): each point turned
    /// into latitude / longitude by the zone it lies in
    /// ([`ClientCore::geo_frames`]); `None`: the projection alone.
    zone_frames: Option<ocw_world::ride_frame::ZoneFrames>,
}

/// Steering mode before the menu opened (spec §3.2.1), restored on closing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldSteering {
    autodrive: bool,
    wild: bool,
}

impl ClientCore {
    pub fn new(route: Route, name: impl Into<String>, profile: RiderProfile) -> Self {
        Self {
            free: None,
            profile,
            parts: Vec::new(),
            own_build: None,
            own_effect: None,
            effective: profile,
            builds: BTreeMap::new(),
            build_hashes: BTreeMap::new(),
            look: RiderLook::default(),
            name: name.into(),
            shown_name: None,
            name_note: None,
            server_physics_model: 0,
            world_grid: None,
            server_grid: None,
            rider_id: None,
            predictor: Predictor::new(profile, RiderState::default()),
            prev_state: RiderState::default(),
            road_bumps: Default::default(),
            lateral_target: None,
            lean: None,
            wild: false,
            autodrive_at_start: true,
            steer_seq: 0,
            steer_sent: None,
            others: SnapshotBuffer::default(),
            playback: Default::default(),
            others_offset: BTreeMap::new(),
            clock_s: 0.0,
            others_now_age_s: 0.0,
            present_w: BTreeMap::new(),
            others_now: Vec::new(),
            flying_others: Vec::new(),
            predict_rider_contacts: true,
            names: BTreeMap::new(),
            looks: BTreeMap::new(),
            status: v1::RiderStatus::default(),
            statuses: BTreeMap::new(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            sensor_cadence: None,
            wheel_rps: None,
            wheel_mm: None,
            sensors: Vec::new(),
            key_power_w: 0.0,
            key_power_epoch: 0,
            trainer_seen: false,
            virtual_device: false,
            hearts: 0,
            braking: false,
            key_hint: None,
            wild_denied_at: None,
            power_gate: Default::default(),
            paused: false,
            last_sample_us: 0,
            seq: 0,
            stats: NetStats::default(),
            snapshot_age_s: 0.0,
            arrival: Default::default(),
            #[cfg(test)]
            v540_bug: false,
            menu_hold: None,
            rejoin_road: None,
            wild_return: false,
            steer_device: Default::default(),
            steer_log: Default::default(),
            confirmed: None,
            event: EventClient::new(route.id()),
            last_snapshot_at: None,
            voice_offered: false,
            human_riders: 0,
            echo_bot: false,
            echo_gap_m: None,
            echo_hidden: None,
            dev_commands: false,
            ride_restart: false,
            starts_at_place: false,
            start_at: None,
            ring_exit: RingExit::default(),
            ring_offered: false,
            ring_changed: false,
            ring_out: Default::default(),
            place_note: None,
            worlds_asked: 0,
            restarts: BTreeMap::new(),
            restarted: false,
            climbing: ocw_fit::Ascent::new(),
            climbing_at: None,
            hearts_credited: false,
            echo_rider: None,
            clock: ocw_sky::ClockPredictor::default(),
            clock_info: None,
            weather: Default::default(),
            world_access: None,
            god_access: None,
            god: Default::default(),
            god_others: Default::default(),
            god_notice: None,
            collisions: Default::default(),
            traffic: Default::default(),
            vehicles: Default::default(),
            parked: None,
            live_air: Default::default(),
            live_road: Default::default(),
            avoid: Default::default(),
            was_down: false,
            proximity_cue: false,
            hit_warning: true,
            damage: Default::default(),
            carried: None,
            access_token: None,
            rejoin_token: None,
            room: None,
            resumed: false,
            start: start_wait::StartWait::default(),
            photos: Default::default(),
            server_scope: ocw_voice::riders::LOCAL_SCOPE.into(),
            accounts: BTreeMap::new(),
            voice_apart: Default::default(),
            room_bound: None,
            not_hearing_you: Default::default(),
            voice_hearing: None,
            leaf_map: None,
            leaf_season: Default::default(),
            off_others: Default::default(),
            off_now: BTreeMap::new(),
            landing_world: Default::default(),
            landing_ticks: Default::default(),
            sync: Default::default(),
            zone_frames: None,
            units: Units::default(),
            route,
        }
    }

    /// A client for a free ride on `net` (the server sends the paths).
    pub fn free_ride(
        net: Arc<RoadNetwork>,
        name: impl Into<String>,
        profile: RiderProfile,
    ) -> Self {
        let v = net.graph().vertices.first().copied().unwrap_or([0.0, 0.0]);
        let placeholder = Route::from_points(
            "free-ride",
            "Free ride",
            vec![[v[0], 0.0, v[1]], [v[0] + 1.0, 0.0, v[1]]],
            false,
            5.0,
        )
        .expect("two distinct points");
        let mut core = Self::new(placeholder, name, profile);
        // The own rider's contacts with the world are predicted (spec §14
        // Phase 12D, K3).
        core.predictor.set_world(net.obstacles().cloned());
        // Off the road the drawn trees too (spec 14 Phase 13 Q10 (a)).
        core.predictor.set_woods(net.woods().cloned());
        // The barriers on the road for a rider leaving the line (wild).
        core.predictor.set_closures(Some(net.closure_gate_handle()));
        core.leaf_map = net.leaves().cloned();
        Self {
            free: Some(FreeRide {
                net,
                plan: None,
                own: None,
                others: BTreeMap::new(),
                choice: None,
                turn_seq: 0,
                turn_sent: None,
                last_u_turn_s: None,
                locked: None,
                junction_note: None,
                served: None,
                waits_for: None,
                jumps: BTreeMap::new(),
                awaiting: Default::default(),
                wild_positions: false,
                wild_others: Default::default(),
                pending_reset: None,
                route_left: None,
            }),
            ..core
        }
    }

    /// A route ride on the road graph (spec §2.7): the own path follows
    /// `plan` (the server's session rides the same route).
    pub fn with_route_plan(mut self, plan: Arc<RoutePlan>) -> Self {
        if let Some(fr) = &mut self.free {
            let v = self.route.points()[0];
            let route = Route::from_points(
                plan.name.clone(),
                plan.name.clone(),
                vec![v, [v[0] + 1.0, v[1], v[2]]],
                false,
                5.0,
            )
            .expect("two distinct points");
            // The placeholder keeps the package's geographic origin: the
            // GPS line, the FIT track and the sun need it (it was lost
            // here from fae1547 to spec 3.40: no GPS line in route rides).
            self.route = route.with_geo_of(&self.route);
            self.event = EventClient::new(plan.name.clone());
            fr.plan = Some(plan);
        }
        self
    }

    /// The same client with a cosmetic look (spec §2.5), sent in the hello.
    /// The condition the rider brings from earlier rides (spec §14 Phase
    /// 12 Q6), sent in the hello; `None`: fresh.
    pub fn with_damage(mut self, carried: Option<v1::DamageState>) -> Self {
        self.carried = carried;
        self
    }

    pub fn with_look(mut self, look: RiderLook) -> Self {
        self.look = look;
        self
    }

    /// The same client with the bike's parts (catalogue ids, spec §14
    /// Phase 4, 4G), sent in the hello; the prediction rides the build.
    pub fn with_parts(mut self, parts: &[String]) -> Self {
        self.set_own_build(self.profile.bike, parts);
        self.refresh_physics();
        self
    }

    fn set_own_build(&mut self, bike: ProfileId, parts: &[String]) {
        self.parts = parts.to_vec();
        let b = ocw_sim::build::build(ocw_sim::PartTable::shipped(), bike, parts);
        self.own_build = (!b.is_stock()).then_some(b);
    }

    /// The race mode the own rider rides under now (spec §14 Phase 4,
    /// 4G): the event's while entered in one that is not over, else open.
    pub fn physics_mode(&self) -> ocw_sim::PhysicsMode {
        match self.event.info() {
            Some(info) if self.in_event(info) => info.physics,
            _ => ocw_sim::PhysicsMode::Open,
        }
    }

    fn in_event(&self, info: &ocw_protocol::EventInfo) -> bool {
        info.phase != ocw_sim::EventPhase::Finished
            && info.standings.iter().any(|s| Some(s.id) == self.rider_id)
    }

    /// The prediction rides what the server rides: the build under the
    /// race mode in force.
    fn refresh_physics(&mut self) {
        let p =
            ocw_sim::build::effective(self.physics_mode(), &self.profile, self.own_build.as_ref());
        if p != self.effective {
            self.effective = p;
            self.predictor.set_profile(p);
        }
    }

    /// The own bike's build as the prediction knows it (`None`: stock).
    pub fn own_build(&self) -> Option<&ocw_sim::Build> {
        self.own_build.as_ref()
    }

    /// The server's word on the own bike's build (its effect after the
    /// caps), once a `RiderBuild` arrived.
    pub fn own_effect(&self) -> Option<&ocw_protocol::BuildInfo> {
        self.own_effect.as_ref()
    }

    /// The physics the own rider rides with now (profile, build, mode).
    pub fn effective_profile(&self) -> RiderProfile {
        self.effective
    }

    /// Another rider's character, from their last `RiderBuild` (`None`:
    /// not told yet, or an older server).
    pub fn rider_character(&self, id: RiderId) -> Option<ocw_core::Character> {
        self.builds
            .get(&id)
            .and_then(|b| b.look)
            .map(|l| l.character)
    }

    /// Another rider's kit design, from their last `RiderBuild` (spec §14
    /// Phase 8 T6; `None`: not told yet, or an older server).
    pub fn rider_design(&self, id: RiderId) -> Option<ocw_core::KitDesign> {
        self.builds.get(&id).and_then(|b| b.look).map(|l| l.design)
    }

    /// A rider's look from the snapshots (colours, pattern) with the
    /// character and the kit design of their last `RiderBuild` (spec §14
    /// Phase 4, 4C; Phase 8 T6: once per change).
    fn with_character(&self, id: RiderId, look: Option<RiderLook>) -> Option<RiderLook> {
        let full = self.builds.get(&id).and_then(|b| b.look);
        match (look, full) {
            (Some(mut l), Some(f)) => {
                l.character = f.character;
                l.design = f.design;
                Some(l)
            }
            (l, _) => l,
        }
    }

    /// The fitted parts of a rider's bike as last told by the server
    /// (empty: the stock bike, or the build not known yet).
    pub fn rider_parts(&self, id: RiderId) -> &[String] {
        if Some(id) == self.rider_id {
            return self.own_build.as_ref().map_or(&[], |b| &b.parts);
        }
        let hash = self.build_hashes.get(&id).copied().unwrap_or(0);
        match self.builds.get(&id) {
            Some(b) if hash != 0 && b.hash == hash => &b.parts,
            _ => &[],
        }
    }

    /// The same client starting with autodrive off (lean steering) when
    /// `on` is false (setting `controls.autodrive`, spec §3.2.1).
    pub fn with_autodrive_at_start(mut self, on: bool) -> Self {
        self.autodrive_at_start = on;
        self
    }

    /// Name of what is ridden (the route's, or "Free ride").
    pub fn course_name(&self) -> &str {
        if self.guidance_suspended() {
            "Wild mode"
        } else {
            self.route.name()
        }
    }

    /// (lat, lon) of the local metres, if known (route files, packages).
    pub fn geo_origin(&self) -> Option<(f64, f64)> {
        self.route.geo_origin()
    }

    /// The projection of the local metres, if known: the GPS line, the
    /// FIT track and everything else that turns positions into latitude /
    /// longitude (spec 2.8, 4.7.3 KP).
    pub fn geo_projection(&self) -> Option<ocw_world::geo::Projection> {
        self.route.geo_projection()
    }

    /// The zones of a world across a UTM zone seam (spec 4.7.5 W1, E3):
    /// the GPS line, the FIT track and the sun's place turn each point into
    /// latitude / longitude by the zone it lies in – 100 km into the next
    /// zone the start zone's projection alone is about 55 m off. Kept only
    /// when the world has more than one zone.
    pub fn with_zone_frames(mut self, frames: ocw_world::ride_frame::ZoneFrames) -> Self {
        self.zone_frames = frames.crosses_zones().then_some(frames);
        self
    }

    /// How the local metres lie on the globe: the zones of a world across
    /// a seam ([`Self::with_zone_frames`]), else the projection alone;
    /// `None` without one (built-in test routes).
    pub fn geo_frames(&self) -> Option<ocw_world::ride_frame::ZoneFrames> {
        self.zone_frames.clone().or_else(|| {
            self.geo_projection()
                .map(ocw_world::ride_frame::ZoneFrames::single)
        })
    }

    /// The same client with the geographic origin of its local metres
    /// (the local rule), for the GPS track of rides.
    pub fn with_geo_origin(mut self, origin: (f64, f64)) -> Self {
        self.route = self.route.clone().with_geo_origin(origin);
        self
    }

    /// The same client with the projection of its local metres (free
    /// ride: the world package's, spec 4.7.3 KP).
    pub fn with_projection(mut self, projection: ocw_world::geo::Projection) -> Self {
        self.route = self.route.clone().with_projection(projection);
        self
    }

    pub fn is_free_ride(&self) -> bool {
        self.free.is_some()
    }

    /// The first message to send after connecting.
    pub fn hello(&self) -> Vec<u8> {
        let guided = !self.guidance_suspended();
        encode(&client_message(C::Hello(v1::Hello {
            protocol_version: PROTOCOL_VERSION,
            display_name: self.name.clone(),
            // The server uses its curated profile with our weight (§2.5).
            profile: None,
            world: self.free.as_ref().map(|f| ocw_protocol::world_id(&f.net)),
            rider_weight_kg: Some(self.profile.rider_mass_kg as f32),
            // Only the profile's id: the server has its own table (§2.5).
            bike_profile: Some(self.profile.bike.id().into()),
            look: Some(sent_look(self.look, &self.parts).into()),
            // Part ids only: the server has its own catalogue (4G).
            parts: self.parts.clone(),
            damage: self.carried.clone(),
            access_token: self.access_token.clone(),
            bot: None,
            rejoin_token: self.rejoin_token.clone(),
            // Compact and split snapshots with RiderInfo (spec 6.2.1 T1).
            compact_snapshots: true,
            room: self.room.clone(),
            route_tracks: true,
            takes_route_edges: true,
            // It blends the regional weather's cells (spec 4.7.5 W6 (b)).
            weather_cells: true,
            // The native transport says so itself (`NetClient`).
            probes_silent_path: false,
            traffic_edge_ids: true,
            wild_positions: true,
            start_at: self
                .start_at
                .filter(|_| guided)
                .map(|(lat_deg, lon_deg)| v1::PlaceOnEarth { lat_deg, lon_deg }),
            rides_earth: true,
            // A rejoin while wild needs neither a start nor exit choices.
            // Send the current preference with the first guided path.
            roundabout_exit: if guided {
                ocw_protocol::roundabout_to_wire(self.ring_exit)
            } else {
                v1::RoundaboutExit::Straight as i32
            },
            holds_start: self.start.waits(),
        })))
    }

    /// The room of the server to join (spec 6.2 *Rooms*: `room=` of a
    /// join link or page; none or `main`: the server's own room).
    pub fn set_room(&mut self, room: Option<String>) {
        self.room = room.filter(|r| !r.is_empty() && r != "main");
    }

    /// Where the hello asks to start in a free ride (degrees; a place
    /// picked in Where to ride, spec 4.7.5 *A start picked in a room*);
    /// none: at the ride's start.
    pub fn set_start_at(&mut self, place: Option<(f64, f64)>) {
        self.start_at = place;
    }

    /// The rider's setting `ride.roundabout_exit` (spec 2.2.1 *Off the
    /// roundabout*): which exit they take with no key pressed. Before the
    /// hello it goes with it; during a ride it holds from the next
    /// roundabout on, for the server too ([`Self::roundabout_message`]).
    pub fn set_roundabout_exit(&mut self, exit: RingExit) {
        if self.ring_exit == exit {
            return;
        }
        self.ring_exit = exit;
        // Said again with the next new path: a hello on its way may still
        // have the old one.
        self.ring_changed = true;
        if self.guidance_suspended() || !self.ring_offered || self.rider_id.is_none() {
            return;
        }
        let rule = self.ring_rule();
        let Some(own) = self.free.as_mut().and_then(|f| f.own.as_mut()) else {
            // Sent with the path that is on its way.
            return;
        };
        // The junction the path ends at is not decided yet.
        let from = own.next_index() - 1;
        Arc::make_mut(own).set_ring_rule(rule, from);
        self.tell_roundabout_exit(from);
    }

    /// The rider's setting for roundabouts.
    pub fn roundabout_exit(&self) -> RingExit {
        self.ring_exit
    }

    /// The next message about the setting for roundabouts to send, if any
    /// (asked every frame).
    pub fn roundabout_message(&mut self) -> Option<Vec<u8>> {
        if self.guidance_suspended() {
            return None;
        }
        self.ring_out.pop_front()
    }

    fn tell_roundabout_exit(&mut self, from_step: u64) {
        self.ring_out
            .push_back(encode(&ocw_protocol::roundabout_choice(
                self.ring_exit,
                from_step,
            )));
    }

    /// The rule the server takes this rider off a roundabout by: straight
    /// on from an older server, whatever the setting says.
    fn ring_rule(&self) -> RingRule {
        match (self.ring_offered, self.rider_id) {
            (true, Some(id)) => RingRule::of_rider(self.ring_exit, self.traffic.air_seed(), id.0),
            _ => RingRule::default(),
        }
    }

    /// The room the hello names (none: `main`).
    pub fn room(&self) -> Option<&str> {
        self.room.as_deref()
    }

    /// Whether the last Welcome took the rider over from a lost connection
    /// (spec 6.2 *Rejoin*: same rider, place and totals on the server).
    pub fn resumed(&self) -> bool {
        self.resumed
    }

    /// The token the next hello rejoins with (spec 6.2 *Rejoin*).
    pub fn rejoin_token(&self) -> Option<&str> {
        self.rejoin_token.as_deref()
    }

    /// Forgets the rejoin token (a new ride on another server).
    pub fn clear_rejoin_token(&mut self) {
        self.rejoin_token = None;
    }

    /// The link to a remote server was lost (spec 6.2 *Rejoin*): the own
    /// rider rides on by its prediction (the same physics, no server), the
    /// others go from the road (they would stand frozen where the last
    /// snapshot left them) until the server sends them again.
    pub fn on_link_lost(&mut self) {
        self.forget_others();
        self.others_now.clear();
        self.flying_others.clear();
        self.vehicles.clear();
        // A restarted server numbers its riders again: no old build or
        // look on a new rider (the server sends them all after the Welcome).
        self.builds.clear();
        self.build_hashes.clear();
    }

    /// The access token for the hello (spec §9.1; `None`: anonymous).
    pub fn set_access_token(&mut self, token: Option<String>) {
        self.access_token = token;
    }

    /// Handles a device event; returns the encoded sample to send, if any.
    /// Heart rate is stored and sent with the next power sample.
    pub fn on_device_event(&mut self, event: DeviceEvent) -> Option<Vec<u8>> {
        let (watts, cadence_rpm, timestamp) = match event {
            DeviceEvent::Power {
                watts,
                cadence_rpm,
                timestamp,
            } => (watts, cadence_rpm, timestamp),
            DeviceEvent::HeartRate { bpm, .. } => {
                // 0: the strap says it has no heart rate (an ANT+ strap
                // without new beats for 5 s, spec 3.4.1 *Staleness*).
                self.heart_rate_bpm = (bpm > 0.0).then_some(bpm);
                return None;
            }
            DeviceEvent::Cadence { rpm, .. } => {
                // Sent with the next power sample, as the heart rate.
                self.sensor_cadence = Some(Some(rpm.max(0.0)));
                self.cadence_rpm = Some(rpm.max(0.0));
                return None;
            }
            DeviceEvent::WheelSpeed { revs_per_s, .. } => {
                self.wheel_rps = Some(revs_per_s.max(0.0));
                return None;
            }
            DeviceEvent::Info(info) => {
                match self.sensors.iter_mut().find(|s| s.same(&info)) {
                    Some(s) => *s = info,
                    None => self.sensors.push(info),
                }
                return None;
            }
            DeviceEvent::Steering { .. } | DeviceEvent::Steerer(_) => {
                self.steer_device.steerer.on_event(&event);
                return None;
            }
            DeviceEvent::Connected { .. } => {
                // A steering plate's (re)connect: centre again.
                self.steer_device.steerer.on_event(&event);
                return None;
            }
            DeviceEvent::Disconnected
            | DeviceEvent::Failed { .. }
            | DeviceEvent::Calibration(_) => return None,
        };
        // A trainer or power meter sends (spec 3.2 *Power source and the
        // power keys*): the virtual trainer's power no longer counts (the
        // apps stop it; a late sample of it is not mixed in).
        if self.virtual_device && self.power_gate.measured() {
            self.virtual_device = false;
            return None;
        }
        let was_measured = self.power_gate.measured();
        self.power_w = watts;
        if self
            .power_gate
            .on_power(watts, timestamp, self.virtual_device, self.braking)
        {
            self.braking = false;
            self.predictor.set_braking(self.paused);
        }
        // A trainer starts sending: the keyboard part starts at 0 W (the
        // legs alone until ↑), then it is added to the trainer's power. A
        // trainer sending again after a lost link (a flaky Bluetooth link
        // drops and reconnects every few seconds) keeps it: before, each
        // reconnect took back what ↑ had added, so ↑ looked dead while ↓
        // still went down (the test ride of 2026-12-13, v9.77).
        if self.power_gate.measured() && !was_measured {
            if !self.trainer_seen && self.key_power_w != 0.0 {
                self.key_power_w = 0.0;
                self.key_power_epoch = self.key_power_epoch.wrapping_add(1);
            }
            self.trainer_seen = true;
        }
        self.cadence_rpm = match self.sensor_cadence {
            Some(sensor) => sensor,
            None => cadence_rpm,
        };
        self.last_sample_us = timestamp.as_micros() as u64;
        Some(self.sample())
    }

    /// Encodes the current inputs as the next sensor sample.
    fn sample(&mut self) -> Vec<u8> {
        self.seq += 1;
        self.stats.samples_out += 1;
        let mut sample = v1::SensorSample {
            seq: self.seq,
            client_time_us: self.last_sample_us,
            power_w: Some(self.power_w() as f32),
            cadence_rpm: self.cadence_rpm().map(|c| c as f32),
            heart_rate_bpm: self.heart_rate_bpm().map(|h| h as f32),
            brake: Some(self.braking || self.paused),
            // Paused: flagged virtual too, so nothing earns hearts.
            virtual_power: Some(self.virtual_power() || self.paused),
            status: Some(self.status.clone()),
            ..Default::default()
        };
        // The client tick, the earlier inputs and the steering and
        // junction copies (spec 6.2.1 O1 / O2 / O5 / P1).
        self.sample_extras(&mut sample);
        encode(&client_message(C::Sample(sample)))
    }

    /// The own status signs (spec §2.6 *Rider status signs*): the menu, the
    /// microphone, VR, whom the rider does not hear. Returns a sample to
    /// send at once when they changed (the others see the change within a
    /// snapshot, not only with the next trainer sample).
    pub fn set_status(&mut self, status: v1::RiderStatus) -> Option<Vec<u8>> {
        if status == self.status {
            return None;
        }
        self.status = status;
        self.rider_id?;
        Some(self.sample())
    }

    /// The own status signs as sent.
    pub fn status(&self) -> &v1::RiderStatus {
        &self.status
    }

    /// Brake key pressed or released; returns a sample to send at once when
    /// the state changed (the next trainer sample may be 250 ms away).
    pub fn set_brake(&mut self, braking: bool) -> Option<Vec<u8>> {
        if braking == self.braking {
            return None;
        }
        self.braking = braking;
        self.power_gate.brake_changed();
        self.predictor.set_braking(braking || self.paused);
        Some(self.sample())
    }

    pub fn braking(&self) -> bool {
        self.braking
    }

    /// The power keys' hint at the soft lock at 0 W (spec 3.2 *Soft lock
    /// at 0 W*): "release and press again to brake" / "… to reverse", or
    /// none; shown in the status line ([`Self::power_status`]).
    pub fn set_key_hint(&mut self, hint: Option<&'static str>) {
        self.key_hint = hint;
    }

    pub fn key_hint(&self) -> Option<&'static str> {
        self.wild_denial().or(self.key_hint)
    }

    /// Why the power moves the rider not now, though it counts later: the
    /// countdown holds him at the start, or he is down after a crash (the
    /// line under the ride when ↑ is pressed then).
    pub fn power_held_note(&self) -> Option<&'static str> {
        if self.event.holds(self.rider_id) {
            Some("held at the start: the watts count from the start signal")
        } else if self.own_down() {
            Some("you are down: the watts count when you are up again")
        } else if self.damage.held(self.rider_id) {
            Some("stopped for the repair: the watts count after it")
        } else {
            None
        }
    }

    /// Why ↑ hardly moves the rider: on a climb of 8 % or more the watts
    /// (`key_w` of the keys and the device's) are worth less than walking
    /// pace (3.6 km/h), e.g. 200 W on a meadow of 24 %.
    pub fn steep_note(&self, key_w: f64) -> Option<&'static str> {
        const STEEP: f64 = 0.08;
        const WALKING_MPS: f64 = 1.0;
        let st = self.predictor.state();
        let grade = self.track().sample(st.distance).grade;
        let watts = self.power_w + key_w;
        if self.god.active() || grade < STEEP || st.speed >= WALKING_MPS || watts <= 0.0 {
            return None;
        }
        let env = ocw_sim::physics::Environment::with_grade(grade)
            .with_surface(ocw_sim::ride::surface(self.track(), &st));
        let f = ocw_sim::physics::resistance(&self.effective_profile(), &env, WALKING_MPS);
        (watts < f.total() * WALKING_MPS).then_some(crate::input::HINT_STEEP)
    }

    /// ↓ is held this frame (`input::KeyThrottle`): with a trainer the
    /// brake holds while it is, whatever the power; let go, pedalling
    /// rides on (spec 3.2 *Power source and the power keys*).
    pub fn hold_brake(&mut self, held: bool) {
        self.power_gate.hold_brake(held);
    }

    /// Whether a trainer or power meter's measured power counts now (the
    /// keys then only brake and ride on).
    pub fn measured_power(&self) -> bool {
        self.power_gate.measured()
    }

    /// Where the rider's power comes from now.
    pub fn power_source(&self) -> crate::power_source::PowerSource {
        self.power_gate.source(self.virtual_device)
    }

    /// The trainer or power meter stopped sending (disconnected or
    /// failed, and no other power device sends): its last power no longer
    /// counts – the power is 0 and the keys set it again until a device
    /// sends. Returns the sample to send at once.
    pub fn power_source_lost(&mut self) -> Option<Vec<u8>> {
        if !self.power_gate.measured() {
            return None;
        }
        self.power_gate.lost();
        self.power_w = 0.0;
        self.rider_id?;
        Some(self.sample())
    }

    /// The HUD's power source and brake note (" | power: trainer | BRAKE
    /// (pedal or up: ride on)"); `compact`: a phone's short HUD.
    pub fn power_status(&self, compact: bool) -> String {
        let source = self.power_source();
        let mut s = format!(" | {}", source.label());
        // The keys' part on top of a trainer (spec 3.2, 2026-12-12).
        if self.key_power_on_trainer_w() != 0.0 {
            s.push_str(" + keys");
        }
        if self.braking {
            s.push_str(" | ");
            s.push_str(source.brake_note(compact));
        }
        if let Some(hint) = self.key_hint {
            s.push_str(" | ");
            s.push_str(hint);
        }
        s
    }

    /// Pauses or resumes the own ride (spec 14 Phase 10, 10D.2: while the
    /// desktop shares its trainer with a browser, the browser's ride is
    /// the one that counts). Paused, the samples carry no power, cadence
    /// or heart rate and the brake (the rider stops and stays: no
    /// distance), flagged virtual (no hearts); the recording leaves the
    /// pause out ([`crate::recording`]). Returns the sample to send at
    /// once when it changed.
    pub fn set_paused(&mut self, paused: bool) -> Option<Vec<u8>> {
        if paused == self.paused {
            return None;
        }
        self.paused = paused;
        self.predictor.set_braking(self.braking || paused);
        self.rider_id?;
        Some(self.sample())
    }

    /// Whether the own ride is paused ([`ClientCore::set_paused`]).
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// Handles one encoded server message received at client time `now_s`.
    pub fn on_server_message(&mut self, bytes: &[u8], now_s: f64) -> Option<Notice> {
        self.on_server_message_inner(bytes, now_s, None)
    }

    /// The same for a message read at `now_s` that arrived earlier, at
    /// `arrived_s` on the same clock: the browser's network worker stamps
    /// each message when it comes off the network, not when the frame
    /// reads it (spec 14 Phase 10, 10G *B3 worker*). `step_s`: the game
    /// time of the last prediction step (`Time<Fixed>`). A snapshot then
    /// counts as having come at `arrived_s` (the others' interpolation, the
    /// clock, the weather), and the own prediction extrapolates it by the
    /// steps taken since it came ([`crate::arrival`]), however long it
    /// waited for the frame.
    pub fn on_server_message_at(
        &mut self,
        bytes: &[u8],
        now_s: f64,
        arrived_s: f64,
        step_s: f64,
    ) -> Option<Notice> {
        let arrived =
            (arrived_s.is_finite() && step_s.is_finite()).then(|| (arrived_s.min(now_s), step_s));
        self.on_server_message_inner(bytes, now_s, arrived)
    }

    fn on_server_message_inner(
        &mut self,
        bytes: &[u8],
        now_s: f64,
        arrived_s: Option<(f64, f64)>,
    ) -> Option<Notice> {
        self.stats.messages_in += 1;
        let Ok(msg) = decode_server(bytes) else {
            self.stats.malformed += 1;
            return None;
        };
        match msg {
            S::Welcome(w) => {
                // A new session: within its room's bound until told.
                self.room_bound = None;
                // Junctions are vertex indices: riding on another graph
                // than the server's would go wrong at every junction.
                if let (Some(fr), Some(theirs)) = (&self.free, &w.world)
                    && theirs.graph_hash != fr.net.fingerprint()
                {
                    return Some(Notice::Rejected(format!(
                        "world package mismatch: the server rides {} ({:016x}), this client has {} ({:016x})",
                        theirs.name,
                        theirs.graph_hash,
                        fr.net.package,
                        fr.net.fingerprint()
                    )));
                }
                // Riders are distances along the course: both sides must
                // ride the same one (graph rides are checked above).
                let resumed_wild = w.resumed
                    && self.rejoin_token.is_some()
                    && w.wild.unwrap_or_else(|| self.guidance_suspended());
                let omitted_course = resumed_wild && w.wild == Some(true) && w.route_id.is_empty();
                if w.free_ride != self.free.is_some()
                    || (!w.free_ride && !omitted_course && w.route_id != self.route.id())
                {
                    let theirs = if w.free_ride {
                        "on a world package's road graph".to_owned()
                    } else {
                        format!("route {:?}", w.route_id)
                    };
                    let ours = if self.free.is_some() {
                        "on a world package's road graph".to_owned()
                    } else {
                        format!("route {:?}", self.route.id())
                    };
                    return Some(Notice::Rejected(format!(
                        "course mismatch: the server rides {theirs}, this client {ours}; start both with the same --route / --world"
                    )));
                }
                let id = RiderId(w.rider_id);
                self.rider_id = Some(id);
                // A rejoin (spec 6.2 *Rejoin*): the next one uses this token;
                // a new session's ticks start again (a restarted server), so
                // its snapshots are not older than the last one seen.
                self.rejoin_token = Some(w.rejoin_token.clone()).filter(|t| !t.is_empty());
                self.resumed = w.resumed;
                self.start.on_welcome(w.holds_start);
                self.stats.last_snapshot_tick = 0;
                // Compact snapshots and the input ack (spec 6.2.1 T1, O2).
                self.sync_welcome(&w);
                // The others' buffer is timed by the server's ticks: a new
                // session's start again (6.2.1 R1); its snapshot rate sets
                // the shortest delay (R2; 10 Hz from an older server).
                self.forget_others();
                self.playback
                    .set_rate_hz(f64::from(w.broadcast_rate_hz.max(1)).min(50.0));
                // The server's rider has no steering intent or exit choice
                // yet (a rejoin, a new session): send them again.
                self.steer_sent = None;
                if let Some(fr) = &mut self.free {
                    fr.turn_sent = None;
                    fr.wild_positions = w.wild.is_some();
                }
                self.shown_name = Some(w.display_name.clone()).filter(|n| !n.is_empty());
                self.name_note = w.name_note.clone();
                self.server_physics_model = w.physics_model;
                self.server_grid = w.world_grid.clone();
                self.voice_offered = w.voice;
                // A new session: its server says again whom to keep apart.
                self.voice_apart.clear();
                self.not_hearing_you.clear();
                self.voice_hearing = None;
                self.accounts.clear();
                // Only a server with own Echo riders has the echo test.
                self.echo_bot = w.echo_bot && w.own_echo;
                self.dev_commands = w.dev_commands;
                self.ride_restart = w.ride_restart;
                self.starts_at_place = w.starts_at_place;
                // The hello told it the setting (a change since then goes
                // with the first path).
                self.ring_offered = w.roundabout_exits;
                self.ring_out.clear();
                // A rejoin (spec 6.2) keeps the rider and its restarts on the
                // server: the count seen before the drop stays, so its first
                // snapshot is no restart. Otherwise the own ride has not
                // restarted yet: a restart asked for before the first
                // snapshot still counts as one.
                let own_restarts = if w.resumed {
                    self.restarts.get(&RiderId(w.rider_id)).copied()
                } else {
                    Some(0)
                };
                self.restarts.clear();
                if let Some(n) = own_restarts {
                    self.restarts.insert(RiderId(w.rider_id), n);
                }
                self.restarted = false;
                // A new ride on this server (a rejoin keeps its climbing).
                if !w.resumed {
                    self.reset_climbing();
                    self.reset_wild();
                } else if resumed_wild && !self.guidance_suspended() {
                    self.set_wild(true);
                } else if !resumed_wild && self.guidance_suspended() {
                    // The server may have formed up a new event while offline.
                    self.reset_wild();
                }
                self.hearts_credited = w.hearts_credited;
                self.world_access = Some(ocw_protocol::access_from_wire(w.world_access));
                self.god_access = Some(ocw_protocol::access_from_wire(w.god_access));
                if !resumed_wild {
                    self.follow_server_course(&w);
                }
                self.collisions.on_welcome(&w);
                self.traffic.on_welcome(&w);
                // A new session: its server sends the vehicles again.
                self.vehicles.clear();
                self.live_air.on_welcome();
                self.live_road.on_welcome();
                self.sync_closure_gates();
                self.damage.on_welcome(&w);
                // A ghost to the others again for the first seconds, as
                // the server keeps a joining rider (spec §14 Phase 12A).
                self.predictor.rejoin();
                if let Some(c) = &w.clock {
                    self.on_clock(c, now_s);
                }
                if let Some(weather) = &w.weather {
                    let place = self.weather_place(now_s);
                    self.weather
                        .on_message(weather, now_s, self.snapshot_age_s, place);
                }
                if !self.autodrive_at_start {
                    self.set_autodrive(false);
                }
                Some(Notice::Joined {
                    rider_id: id,
                    route_id: w.route_id,
                })
            }
            S::Reject(r) => Some(Notice::Rejected(r.reason)),
            S::DevResult(r) if !r.ok && ocw_protocol::is_place_note(&r.message) => {
                self.place_note = Some((r.message.clone(), self.clock_s));
                Some(Notice::CommandResult(r.message))
            }
            S::DevResult(r) if !r.ok && self.worlds_asked > 0 => {
                self.worlds_asked -= 1;
                Some(Notice::WorldRefused(r.message))
            }
            S::DevResult(r) => Some(Notice::CommandResult(if r.ok {
                r.message
            } else {
                format!("error: {}", r.message)
            })),
            S::Snapshot(s) => {
                // Merged from its parts and filled in from the riders'
                // RiderInfo when compact (spec 6.2.1 T1 / T2).
                for (s, keep) in self.whole_snapshots(s) {
                    self.on_snapshot(&s, now_s, arrived_s, &keep);
                }
                std::mem::take(&mut self.restarted).then_some(Notice::Restarted)
            }
            S::RiderInfo(i) => {
                self.on_rider_info(i);
                None
            }
            S::Path(p) => {
                self.on_path(&p);
                None
            }
            S::Voice(g) => Some(Notice::Voice(g)),
            S::VoiceApart(a) => {
                self.voice_apart = a.riders.into_iter().map(RiderId).collect();
                None
            }
            S::RoomBound(b) => {
                self.room_bound = b.outside.then(|| {
                    if b.text.is_empty() {
                        ocw_world::grid::feed::TOO_FAR_TEXT.to_owned()
                    } else {
                        b.text
                    }
                });
                None
            }
            S::Traffic(u) => {
                let tick = self.server_tick_now(now_s);
                // A free ride's road graph, else the route's own road.
                let net = match &self.free {
                    Some(f) => f.net.clone(),
                    None if self.vehicles.shown() => self.vehicles.route_network(&self.route),
                    None => return None,
                };
                self.vehicles.on_update(&u, Some(&net), tick, now_s);
                None
            }
            S::LiveAir(u) => {
                self.live_air.on_update(&u);
                None
            }
            S::LiveRoad(u) => {
                self.live_road.on_update(&u);
                self.sync_closure_gates();
                None
            }
            S::NotHearingYou(n) => {
                self.not_hearing_you = n.riders.into_iter().map(RiderId).collect();
                None
            }
            S::VoiceHearing(h) => {
                self.voice_hearing = Some(ocw_voice::audience::Hearing::from_wire(&h));
                None
            }
            S::God(r) => Some(Notice::God {
                event: self.god.on_result(&r, now_s),
                message: if r.ok {
                    r.message
                } else {
                    format!("unicorn mode: {}", r.message)
                },
            }),
            S::WorldChange(c) => {
                // The session this client joined has ended: its rider ids
                // mean other riders now, so nothing is reconciled until
                // the app has loaded the new world and joined again.
                self.rider_id = None;
                self.worlds_asked = 0;
                self.vehicles.clear();
                self.live_air.clear();
                self.live_road.on_welcome();
                self.sync_closure_gates();
                Some(Notice::WorldChange(Box::new(c)))
            }
            S::Event(e) => {
                let info = ocw_protocol::event_info(&e);
                let formation = self.event.on_state(info, self.rider_id, now_s);
                if formation || (!self.wild_allowed() && self.guidance_suspended()) {
                    self.reset_for_formation();
                    // Moved to the start formation: steer from the new
                    // place on (autodrive, the lane the server gave).
                    self.lateral_target = None;
                    self.lean = None;
                    self.steer_sent = None;
                } else if self.guidance_suspended() {
                    // Wild can already be on when the start signal arrives.
                    self.event.suspend_course();
                }
                self.refresh_physics();
                None
            }
            S::Photo(p) => {
                if let Some(shot) = ocw_protocol::photo_from_wire(&p)
                    && Some(RiderId(shot.rider)) != self.rider_id
                {
                    let t = self.photo_time_s(now_s).unwrap_or(0.0);
                    self.photos.on_message(shot, t);
                }
                None
            }
            S::RiderBuild(b) => {
                let info = ocw_protocol::build_info(&b);
                if Some(info.rider) == self.rider_id {
                    // The server applied the own bike (at once, or after
                    // an event): the prediction follows it.
                    let kg = self.profile.rider_mass_kg;
                    self.profile = RiderProfile::curated(info.profile, kg);
                    let parts = info.parts.clone();
                    self.set_own_build(info.profile, &parts);
                    self.own_effect = Some(info);
                    self.refresh_physics();
                } else {
                    self.builds.insert(info.rider, info);
                }
                None
            }
        }
    }

    fn on_clock(&mut self, c: &v1::WorldClock, now_s: f64) {
        let info = ocw_protocol::clock_info(c);
        self.clock
            .on_server(info.world_ms, info.rate, now_s, self.snapshot_age_s);
        self.clock_info = Some(info);
    }

    /// The world instant (Unix ms) at client time `now_s` (spec §14 Phase
    /// 9): the server's clock, predicted; `None` before the first message
    /// (or from a server without a clock).
    pub fn world_ms(&mut self, now_s: f64) -> Option<i64> {
        self.clock.now(now_s)
    }

    /// The season of the leaves on the road at client time `now_s` (spec
    /// 4.6.2 Q6), as the server takes it: the world clock's day at the
    /// ride's place. Without a leaf map or a clock: none.
    fn refresh_leaves(&mut self, now_s: f64) {
        let Some(map) = self.leaf_map.clone() else {
            return;
        };
        let Some(ms) = self.world_ms(now_s) else {
            return;
        };
        let place = self.geo_origin().unwrap_or(ocw_sky::zone::DEFAULT_PLACE);
        let day = self.leaf_season.day_at(ms, place);
        self.predictor
            .set_leaves(Some(ocw_sim::leaves::LeafGround { map, day }));
    }

    /// The wet leaves' wobble on the lean of a rider in `state` on `track`
    /// at client time `now_s` (spec 4.6.2 Q6; rad).
    fn leaf_lean(&self, now_s: f64, track: &dyn Track, state: &RiderState) -> f64 {
        let Some(ground) = self.predictor.leaves() else {
            return 0.0;
        };
        let Some(w) = self.weather.physics_now(now_s) else {
            return 0.0;
        };
        if !self.weather.physics_on() {
            return 0.0;
        }
        let s = ocw_sim::leaves::slick(Some(ground), Some(&w), track, state);
        ocw_sim::leaves::wobble_lean(s, state.speed, state.distance)
    }

    /// The slickness of the wet leaves under the own rider now (0 – 1,
    /// spec 4.6.2 Q6; for tests and the console).
    pub fn leaf_slick(&self, now_s: f64) -> f64 {
        let (Some(ground), Some(w)) = (self.predictor.leaves(), self.weather.physics_now(now_s))
        else {
            return 0.0;
        };
        if !self.weather.physics_on() {
            return 0.0;
        }
        ocw_sim::leaves::slick(
            Some(ground),
            Some(&w),
            self.track(),
            &self.predictor.state(),
        )
    }

    /// The server's clock as last received (mode, speed, who may change it).
    pub fn clock_info(&self) -> Option<&ocw_protocol::ClockInfo> {
        self.clock_info.as_ref()
    }

    /// Whether this rider may change the world clock (the server checks it
    /// again): anyone on a local server, the host in a shared ride.
    pub fn may_change_clock(&self) -> bool {
        self.clock_info.is_some_and(|c| c.may_change(self.rider_id))
    }

    /// Whether this rider may switch the world (spec §3.2.1; the server
    /// checks it again): anyone on a local server, the host of a shared ride.
    pub fn may_switch_world(&self) -> bool {
        let host = self.clock_info.and_then(|c| c.host);
        self.world_access
            .is_none_or(|a| a.allows(self.rider_id, host))
    }

    /// The app sent the server a `WorldRequest`: the next refusal is its
    /// answer ([`Notice::WorldRefused`]). A `DevCommandResult` does not say
    /// what it answers, so another command refused in the seconds the server
    /// loads the world is taken for it, too.
    pub fn asked_world(&mut self) {
        self.worlds_asked += 1;
    }

    /// Who switches the world, for messages: "you", "the host", "the organizer".
    pub fn world_control(&self) -> &'static str {
        match self.world_access {
            _ if self.may_switch_world() => "you",
            Some(ocw_protocol::ClockAccess::Nobody) => "the organizer",
            _ => "the host",
        }
    }

    /// Where the own rider is for the weather (spec 4.7.5 W6 (b), 9E): its
    /// place on the globe and height – test routes without a place at
    /// Vaduz, as the server puts them – and the world clock's moment.
    pub fn weather_place(&mut self, now_s: f64) -> Option<crate::weather::RiderPlace> {
        let unix_ms = self.world_ms(now_s)?;
        let state = self.predictor.state();
        let (lat, lon, alt) =
            match crate::gps::position(self.track(), self.geo_frames().as_ref(), &state) {
                Some(p) => p,
                None => {
                    let p = self
                        .track()
                        .sample(state.distance)
                        .offset_position(state.lateral_offset);
                    let (lat0, lon0) = ocw_sky::zone::DEFAULT_PLACE;
                    let (lat, lon) =
                        ocw_world::geo::Projection::local(lat0, lon0).unproject([p[0], p[2]]);
                    (lat, lon, 455.0 + p[1])
                }
            };
        (lat.is_finite() && lon.is_finite()).then_some(crate::weather::RiderPlace {
            lat,
            lon,
            alt_m: alt as f32,
            unix_ms,
        })
    }

    /// The session's weather on this client (spec §14 Phase 9, S4).
    pub fn weather(&self) -> &crate::weather::WeatherClient {
        &self.weather
    }

    pub fn weather_mut(&mut self) -> &mut crate::weather::WeatherClient {
        &mut self.weather
    }

    /// Whether this rider may change the weather (the server checks it
    /// again; Q2): anyone on a local server, the host of a shared ride.
    pub fn may_change_weather(&self) -> bool {
        let host = self.clock_info.and_then(|c| c.host);
        self.weather
            .info()
            .is_some_and(|w| w.may_change(self.rider_id, host))
    }

    /// Who sets the weather, for messages: "you", "the host", "the
    /// organizer", "the event's organizer" (spec §14 Phase 9, S5: an
    /// event's weather is locked until it is over).
    pub fn weather_control(&self) -> &'static str {
        let event = self
            .event_info()
            .is_some_and(|e| e.weather.is_some() && e.phase != ocw_sim::EventPhase::Finished);
        match self.weather.info().map(|w| w.access) {
            _ if self.may_change_weather() => "you",
            Some(ocw_protocol::ClockAccess::Nobody) if event => "the event's organizer",
            Some(ocw_protocol::ClockAccess::Nobody) => "the organizer",
            _ => "the host",
        }
    }

    /// The encoded weather request.
    pub fn weather_message(change: &ocw_protocol::WeatherChange) -> Vec<u8> {
        encode(&ocw_protocol::weather_request(change))
    }

    /// The encoded time-machine request.
    pub fn clock_message(change: ocw_sky::ClockChange) -> Vec<u8> {
        encode(&ocw_protocol::clock_request(change))
    }

    /// A rider's path from the server: a new one, an extension, or a
    /// correction of the own prediction (spec §6.5).
    fn on_path(&mut self, u: &v1::PathUpdate) {
        let own_id = self.rider_id;
        let wild = self.wild || self.wild_return;
        let ring_rule = if wild {
            RingRule::default()
        } else {
            self.ring_rule()
        };
        let Some(fr) = &mut self.free else { return };
        // Ignore in-flight guidance. A reliable restart can race ahead
        // of the event or snapshot that confirms the change of mode.
        // On an older server a reset also locates a wild rider after a
        // reversal. Accept only its physical frame, with no plan.
        if wild && Some(RiderId(u.rider_id)) == own_id && (fr.wild_positions || !u.reset) {
            if u.reset {
                fr.pending_reset = Some(u.clone());
            }
            return;
        }
        let Ok(segments) = ocw_protocol::path_segments(u, &fr.net) else {
            self.stats.malformed += 1;
            return;
        };
        self.stats.path_updates += 1;
        let rider = RiderId(u.rider_id);
        if Some(rider) == own_id {
            self.steer_log.event(
                "path",
                format!(
                    "own path from the server: first step {}, start {:.1} m{}",
                    u.first_index,
                    u.start_m,
                    if u.reset { ", reset" } else { "" }
                ),
            );
        }
        // Another rider's new path while its old one is drawn: the
        // snapshots so far are on the old one, so it is drawn there until
        // the next snapshot swaps it in – unless that snapshot came first
        // (then the rider waits for this path, `awaiting`).
        let jump = u.reset
            && Some(rider) != own_id
            && fr.others.contains_key(&rider)
            && !fr.awaiting.remove(&rider);
        let current = if Some(rider) == own_id {
            fr.own.take()
        } else if jump {
            None
        } else {
            fr.others.remove(&rider)
        };
        let net = fr.net.clone();
        // The own path follows the route (others' paths only come from the
        // server and need no route).
        let plan = if !wild && Some(rider) == own_id {
            fr.plan.clone()
        } else {
            None
        };
        // Only a return from wild resumes the saved progress. A new
        // start formation, restart or ordinary reset has its own course.
        let distance = self.predictor.state().distance;
        let seed = if plan.is_some() && u.reset {
            fr.route_left.take()
        } else {
            None
        };
        // Every path may ride the route's off-road parts (spec 2.2.1).
        let tracks = fr.plan.as_ref().map(|p| p.tracks.clone());
        let fresh = || {
            RidePath::from_segments_with(
                net.clone(),
                tracks.clone(),
                &segments,
                u.start_m,
                u.first_index,
            )
            .ok()
            .map(|p| {
                let p = match (&plan, seed) {
                    (Some(plan), Some(before)) => p.with_plan_at(plan.clone(), before, distance),
                    _ => p.with_plan(plan.clone()),
                };
                // Others' exits only come from the server.
                Arc::new(if Some(rider) == own_id {
                    p.with_ring_rule(ring_rule)
                } else {
                    p
                })
            })
        };
        // The own path before (spec 6.2.1 P3: a swap is blended) and the
        // junction it ended at (the server may lock it first).
        let own_before = if Some(rider) == own_id && !u.reset {
            current.clone()
        } else {
            None
        };
        let pending = own_before.as_ref().and_then(|p| p.next_junction());
        // A new own path (a reset): in wild mode the server may have
        // turned it round (spec 5.2.1 *Wild mode rides in any direction*).
        let own_reset = if Some(rider) == own_id && u.reset {
            current.clone()
        } else {
            None
        };
        let mut turned: Option<(Arc<RidePath>, Arc<RidePath>)> = None;
        let mut swapped: Option<(Arc<RidePath>, Arc<RidePath>)> = None;
        let updated = match current {
            Some(mut p) if !u.reset && u.first_index > p.first_index() => {
                match Arc::make_mut(&mut p).replace_from(u.first_index, &segments) {
                    Ok(()) => Some(p),
                    Err(_) => fresh(),
                }
            }
            _ => fresh(),
        };
        if let Some(p) = updated {
            if Some(rider) == own_id {
                // The server locked the junction the own path ended at
                // before the prediction did (its rider ahead of the
                // prediction on a quick link): shown locked with the exit
                // the server took, as when the prediction locks it.
                if let Some((j, at)) = pending
                    && fr
                        .locked
                        .as_ref()
                        .is_none_or(|(l, _, _)| l.vertex != j.vertex)
                    // The path goes on beyond the junction it ended at.
                    && p.end_m() > at + 1.0
                    && let Some((edge, forward, _)) = p.locate(at + 5.0)
                    && let Some(i) = j
                        .exits
                        .iter()
                        .position(|e| e.edge == edge && e.forward == forward)
                {
                    if fr.choice.is_some_and(|c| c.junction == j.vertex) {
                        fr.choice = None;
                        fr.turn_sent = None;
                    }
                    self.steer_log.event(
                        "junction",
                        format!(
                            "locked (server's path): junction {} at {at:.1} m, exit {i} of {}",
                            j.vertex.0,
                            j.exits.len()
                        ),
                    );
                    fr.locked = Some((j, at, i));
                }
                swapped = own_before.map(|old| (old, p.clone()));
                turned = own_reset.map(|old| (old, p.clone()));
                fr.own = Some(p);
            } else if jump {
                fr.jumps.insert(rider, p);
            } else {
                fr.others.insert(rider, p);
            }
        }
        // A new path counts its steps anew: from which one the setting for
        // roundabouts holds is said again.
        if u.reset
            && !wild
            && Some(rider) == own_id
            && self.ring_offered
            && (self.ring_changed || self.ring_exit != RingExit::default())
        {
            self.tell_roundabout_exit(u.first_index);
        }
        if let Some((old, new)) = swapped {
            let now = self.clock_s;
            self.own_path_swapped(&old, &new, now);
        }
        if let Some((old, new)) = turned {
            // A new path (wild mode's turn round, a road joined from the
            // terrain, a restart, a teleport): never a "choice not taken".
            self.sync.stats.path_resets += 1;
            self.own_path_turned(&old, &new);
        }
        // A new path that came after the snapshot of the jump: the places
        // on the old one are not interpolated on the new one.
        if u.reset && Some(rider) != own_id && !jump {
            self.others.forget_history(rider);
            self.others_offset.remove(&rider);
        }
    }

    /// When a wild rider reverses, express the prediction in the new
    /// road frame immediately, preserving the visible position and heading.
    /// For a teleport, wait for the next authoritative rider state.
    fn own_path_turned(&mut self, old: &RidePath, new: &RidePath) {
        if !self.wild || self.predictor.off_road().is_some() {
            return;
        }
        let st = self.predictor.state();
        let Some(next) = ocw_sim::wild::reframe_near(old, new, &st, 20.0) else {
            return;
        };
        // The server can already be a step beyond the point where it
        // reversed. Reproject the *drawn* position into the opposite
        // frame as well. Otherwise one step of lag appears as a two-step
        // jump, even when both sides agree on the road and odometer.
        let shown = self.own_drawn(st, self.clock_s);
        let at = old
            .sample(shown.distance)
            .offset_position(shown.lateral_offset);
        let b = new.sample(next.distance);
        let along =
            (at[0] - b.position[0]) * b.direction[0] + (at[2] - b.position[2]) * b.direction[1];
        let right = b.right();
        let lateral = (at[0] - b.position[0]) * right[0] + (at[2] - b.position[2]) * right[1]
            - next.lateral_offset;
        let heading = ocw_sim::wild::reframe(old, new, &shown).heading - next.heading;
        self.predictor.set_state(next);
        self.prev_state = ocw_sim::wild::reframe(old, new, &self.prev_state);
        self.sync.own_offset.clear();
        self.sync.own_offset.correct_own(
            self.clock_s,
            [along, lateral, heading],
            [0.0; 3],
            st.speed,
        );
        // The server drops the junction choices with the old path.
        if let Some(fr) = &mut self.free {
            fr.choice = None;
            fr.turn_sent = None;
            fr.locked = None;
        }
    }

    /// Sets how old snapshots are on arrival (half the network round trip).
    pub fn set_snapshot_age(&mut self, age_s: f64) {
        self.snapshot_age_s = age_s.clamp(0.0, 1.0);
    }

    /// The others' buffer, playback and offsets start again (a lost link,
    /// a new session).
    fn forget_others(&mut self) {
        self.others = SnapshotBuffer::default();
        self.off_others = Default::default();
        self.off_now.clear();
        if let Some(fr) = &mut self.free {
            fr.wild_others.clear();
        }
        self.playback.reset();
        self.others_offset.clear();
        self.present_w.clear();
    }

    /// How rider `id` may be guessed when its data stops (6.2.1 R3): not
    /// while crashed, held, flying or waiting for its new path; never
    /// beyond the end of its known path or of a route that ends.
    fn guess(&self, id: RiderId) -> ocw_sim::interpolation::Guess {
        use ocw_sim::interpolation::Guess;
        if self.collisions.crashed(id)
            || self.damage.held(Some(id))
            || self.flying_others.contains(&id)
            || self.event.holds(Some(id))
        {
            return Guess::Hold;
        }
        let max_distance = match &self.free {
            Some(fr) => {
                if fr.awaiting.contains(&id) {
                    return Guess::Hold;
                }
                fr.others.get(&id).map(|p| p.end_m())
            }
            None => (!self.route.is_loop()).then(|| self.route.length()),
        };
        Guess::Extrapolate { max_distance }
    }

    /// The others at playback time `tick`, without their visual offsets.
    fn others_at(&self, tick: f64) -> BTreeMap<RiderId, ocw_sim::interpolation::Sampled> {
        self.others.sample(tick, |id| self.guess(id))
    }

    /// How much of the playback delay rider `id` at `state` is moved
    /// forward (6.2.1 Q3 (b)): 1 within [`PRESENT_NEAR_M`] of the own
    /// rider (drawn in the extrapolated present, as drafting and contacts
    /// are computed), 0 beyond [`PRESENT_FAR_M`], smooth between.
    fn present_weight(&self, id: RiderId, state: &RiderState) -> f64 {
        if self.rider_id.is_none() || Some(id) == self.echo_rider {
            return 0.0;
        }
        let path: &dyn Track = match &self.free {
            Some(fr) => match fr.others.get(&id) {
                Some(p) => &**p,
                None => return 0.0,
            },
            None => &self.route,
        };
        let a = path.sample(state.distance).position;
        let b = self
            .track()
            .sample(self.predictor.state().distance)
            .position;
        let gap = (a[0] - b[0]).hypot(a[2] - b[2]);
        let u = ((PRESENT_FAR_M - gap) / (PRESENT_FAR_M - PRESENT_NEAR_M)).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    }

    /// Rider `id`'s [`Self::present_weight`] at `now_s`: set at every
    /// snapshot and ramped there over a snapshot interval, so it never
    /// steps with the own rider's 50 Hz prediction steps.
    fn weight_at(&self, id: RiderId, now_s: f64) -> f64 {
        self.present_w.get(&id).map_or(0.0, |(t0, from, to)| {
            let u = ((now_s - t0) / self.playback.interval_s()).clamp(0.0, 1.0);
            from + (to - from) * u
        })
    }

    /// The weights' next ramp, at a snapshot at `now_s` (a new rider starts
    /// at its weight).
    fn update_weights(&mut self, now_s: f64) {
        let p = self.playback.playback_tick(now_s);
        let next: BTreeMap<RiderId, (f64, f64, f64)> = self
            .others_at(p)
            .into_iter()
            .map(|(id, s)| {
                let to = self.present_weight(id, &s.state);
                let from = if self.present_w.contains_key(&id) {
                    self.weight_at(id, now_s)
                } else {
                    to
                };
                (id, (now_s, from, to))
            })
            .collect();
        self.present_w = next;
    }

    /// The others as drawn at client time `now_s`, without their visual
    /// offsets: at the playback tick, the near ones moved towards the
    /// present (6.2.1 Q3).
    fn others_drawn(&self, now_s: f64) -> BTreeMap<RiderId, ocw_sim::interpolation::Sampled> {
        self.others_drawn_list(now_s).into_iter().collect()
    }

    /// [`Self::others_drawn`] as a list, ordered by rider.
    fn others_drawn_list(&self, now_s: f64) -> Vec<(RiderId, ocw_sim::interpolation::Sampled)> {
        let p = self.playback.playback_tick(now_s);
        let ahead = self.playback.delay_s(now_s).max(0.0) / ocw_core::SIM_DT;
        let mut out = self.others.sample_list(p, |id| self.guess(id));
        for (id, s) in &mut out {
            let w = self.weight_at(*id, now_s);
            if w > 0.0
                && let Some(now) = self
                    .others
                    .sample_one(*id, p + w * ahead, &|id| self.guess(id))
            {
                *s = now;
            }
        }
        out
    }

    /// Puts the others of snapshot `tick` into the buffer at client time
    /// `now_s`: what that changes in the drawn places becomes their visual
    /// offset (6.2.1 R4), or – above the snap threshold – is drawn at once
    /// (R5). Returns what the buffer did.
    fn insert_others(
        &mut self,
        tick: u64,
        others: Vec<(RiderId, RiderState)>,
        now_s: f64,
    ) -> ocw_sim::interpolation::Inserted {
        use ocw_sim::interpolation::Inserted;
        // The drawn places now and a moment later (their velocity), before
        // and after: both the place and the speed stay continuous.
        const H: f64 = 0.01;
        let p = self.playback.playback_tick(now_s);
        let started = self.playback.started();
        let before = if started {
            (self.others_drawn(now_s), self.others_drawn(now_s + H))
        } else {
            Default::default()
        };
        let done = self.others.insert(tick, others, p);
        if !started || matches!(done, Inserted::Duplicate | Inserted::TooLate) {
            return done;
        }
        let after = (self.others_drawn(now_s), self.others_drawn(now_s + H));
        for (id, new) in &after.0 {
            let (Some(old), Some(old_h), Some(new_h)) =
                (before.0.get(id), before.1.get(id), after.1.get(id))
            else {
                continue;
            };
            let d = |a: &ocw_sim::interpolation::Sampled, b: &ocw_sim::interpolation::Sampled| {
                (
                    a.state.distance - b.state.distance,
                    a.state.lateral_offset - b.state.lateral_offset,
                    a.state.heading - b.state.heading,
                )
            };
            let (along, lateral, heading) = d(old, new);
            let (along_h, lateral_h, heading_h) = d(old_h, new_h);
            if along.abs() < 1e-4
                && lateral.abs() < 1e-4
                && heading.abs() < 1e-5
                && (along_h - along).abs() < 1e-5
            {
                continue;
            }
            let c = self.others_offset.entry(*id).or_default().correct(
                now_s,
                [along, lateral, heading],
                [
                    (along_h - along) / H,
                    (lateral_h - lateral) / H,
                    (heading_h - heading) / H,
                ],
                new.state.speed,
            );
            match c {
                ocw_sim::smoothing::Correction::Blended => self.stats.blended += 1,
                ocw_sim::smoothing::Correction::Snapped => self.stats.snapped += 1,
            }
        }
        self.others_offset
            .retain(|id, o| after.0.contains_key(id) && o.active(now_s));
        done
    }

    /// A snapshot older than the newest one (a reordered datagram): only
    /// its others go into the buffer, in their place, if still ahead of
    /// the playback (6.2.1 R1); everything else has newer data already.
    fn on_older_snapshot(&mut self, s: &v1::Snapshot, now_s: f64) {
        let others: Vec<(RiderId, RiderState)> = s
            .riders
            .iter()
            .map(dequantize)
            .filter(|(id, _)| Some(*id) != self.rider_id)
            .collect();
        if self.insert_others(s.server_tick, others, now_s)
            == ocw_sim::interpolation::Inserted::InOrder
        {
            self.stats.reordered_snapshots += 1;
        }
    }

    /// `keep`: riders not in this snapshot that are still in the session
    /// (a compact server tells when a rider leaves; a split snapshot may
    /// leave far riders out of a tick, spec 6.2.1 T2).
    fn on_snapshot(
        &mut self,
        s: &v1::Snapshot,
        now_s: f64,
        arrived_s: Option<(f64, f64)>,
        keep: &std::collections::BTreeSet<RiderId>,
    ) {
        // Datagrams may arrive out of order: an older snapshot would move
        // everyone back in time – only the others take it, in its place.
        if self.stats.snapshots > 0 && s.server_tick <= self.stats.last_snapshot_tick {
            self.stats.stale_snapshots += 1;
            // Late, not lost (6.2.1 N12).
            self.sync.meter.on_snapshot(s.server_tick, now_s);
            self.on_older_snapshot(s, now_s);
            return;
        }
        let read_s = now_s;
        self.clock_s = read_s;
        self.stats.snapshots += 1;
        self.stats.last_snapshot_tick = s.server_tick;
        // Read a frame late (see `arrival`): the prediction extrapolates
        // the snapshot by that much more, and it counts as having come at
        // the time it would have on time.
        let late = match arrived_s {
            // Stamped: late by the steps taken since it came.
            Some((at, step_s)) if at > now_s - 1.0 => self.arrival.late_ticks_stamped(
                s.server_tick,
                now_s,
                (step_s - at) / ocw_core::SIM_DT,
            ),
            _ => self.arrival.late_ticks(s.server_tick, now_s),
        };
        #[cfg(test)]
        let late = if self.v540_bug { 0 } else { late };
        self.stats.late_ticks[(late as usize).min(3)] += 1;
        let late_s = f64::from(late) * ocw_core::SIM_DT;
        // Stamped on arrival (the browser's network worker): placed at its
        // real arrival, not at the tick-rounded estimate of a late read.
        let now_s = match arrived_s {
            Some((at, _)) if at > now_s - 1.0 => at,
            _ => now_s - late_s,
        };
        let age_s = self.snapshot_age_s + late_s;
        self.stats.extrapolated_ticks
            [((age_s.max(0.0) / ocw_core::SIM_DT).round() as usize).min(4)] += 1;
        self.last_snapshot_at = Some((s.server_tick, now_s));
        // Loss, jitter and age for the overlay (6.2.1 N12).
        self.sync.meter.on_snapshot(s.server_tick, now_s);
        self.refresh_leaves(now_s);
        self.human_riders = s.human_riders;
        let echo = ocw_protocol::echo_rider(s);
        (self.echo_rider, self.echo_hidden) = if self.echo_bot {
            (echo, None)
        } else {
            (None, echo)
        };
        self.echo_gap_m = self.echo_rider.and_then(|e| {
            let at = |id: u32| {
                s.riders
                    .iter()
                    .find(|u| u.rider_id == id)
                    .map(|u| f64::from(u.distance_cm) / 100.0)
            };
            let gap = at(self.rider_id?.0)? - at(e.0)?;
            // Beside the own rider (spec 7 *Echo bot*), else as sent.
            (0.0..=ECHO_GAP_MAX_M).contains(&gap).then_some(gap)
        });
        if let Some(c) = &s.clock {
            self.on_clock(c, now_s);
        }
        if let Some(weather) = &s.weather {
            let place = self.weather_place(now_s);
            self.weather
                .on_message(weather, now_s, self.snapshot_age_s, place);
        }
        self.collisions.on_snapshot(s, now_s, self.rider_id);
        self.traffic.on_snapshot(s);
        self.sync_parked();
        self.damage.on_snapshot(s, now_s, self.rider_id);
        // The damage's effects: the prediction rides as the server does.
        self.predictor
            .set_damage(self.damage.effects(self.rider_id));
        let mut others = Vec::new();
        let mut gods = Vec::new();
        let mut reconcile_with = None;
        let mut own_seen = false;
        let ground = self.free.as_ref().and_then(|f| f.net.ground().cloned());
        let mut off_poses = Vec::new();
        let mut teleported = Vec::new();
        self.restarts
            .retain(|id, _| s.riders.iter().any(|u| u.rider_id == id.0) || keep.contains(id));
        for u in &s.riders {
            let (id, state) = dequantize(u);
            if let Some(pos) = u.wild {
                self.wild_position(id, state, pos);
            } else if let Some(fr) = &mut self.free {
                fr.wild_others.remove(&id);
            }
            let god = ocw_protocol::rider_god(u);
            // Off the road (spec §14 Phase 13A), on a world with ground.
            let off = ocw_protocol::rider_off_road(u)
                .filter(|_| ground.is_some() && (Some(id) != self.rider_id || self.wild_allowed()));
            if Some(id) == self.rider_id {
                if let Some(e) = self.god.on_own_snapshot(god.is_some(), now_s) {
                    self.god_notice = Some(e);
                }
            } else if let Some(g) = god {
                gods.push((id, g));
            }
            let named = self.names.entry(id).or_default();
            named.0.clone_from(&u.display_name);
            named.1 = ocw_protocol::update_power_w(u);
            // Accounts come once a second (spec §7.1.7 Q9): kept between.
            if !u.account_id.is_empty() {
                self.accounts.insert(id, u.account_id.clone());
            }
            self.looks.insert(id, ocw_protocol::rider_look(u));
            match &u.status {
                Some(st) => {
                    self.statuses.insert(id, st.clone());
                }
                None => {
                    self.statuses.remove(&id);
                }
            }
            self.build_hashes.insert(id, u.build_hash);
            // A restart (spec 6.1 *Restart on a server*): the rider jumped
            // to the start – a teleport, never a slide between the places.
            let jumped = self
                .restarts
                .insert(id, u.restarts)
                .is_some_and(|before| before != u.restarts);
            if jumped && Some(id) != self.rider_id {
                teleported.push(id);
            }
            if Some(id) == self.rider_id {
                own_seen = true;
                // The inputs the server applied and missed (6.2.1 N12).
                self.note_own_inputs(u.last_input_seq, u.inputs_missed);
                if jumped {
                    // Standing at the start: steer from the new place on
                    // (autodrive's line, as after joining), a ghost to the
                    // others for the first seconds as the server keeps it.
                    self.restarted = true;
                    self.reset_climbing();
                    self.reset_for_formation();
                    self.lateral_target = None;
                    self.lean = None;
                    self.steer_sent = None;
                    self.avoid = Default::default();
                    self.predictor.rejoin();
                    if let Some(fr) = &mut self.free {
                        fr.locked = None;
                        fr.choice = None;
                        fr.turn_sent = None;
                    }
                }
                self.hearts = self.hearts.max(u.hearts);
                self.event.on_own_snapshot(s.server_tick, state.distance);
                if self.lateral_target.is_none()
                    && let Some(offset) = self.hold_offset(&state)
                {
                    // Autodrive rides the riding line (spec 5.2.1): from
                    // the place the server assigned, as the end of a pass
                    // (avoidance goes back to the line once it is free;
                    // the server's rule, `Session::start_steering`).
                    self.lateral_target = Some(0.0);
                    self.avoid.pass_m = Some(state.lateral_offset);
                    self.predictor.set_lateral_target(offset);
                }
                // Down after a crash (spec §14 Phase 12C): the server's state
                // (a crash is only shown when the server says so).
                // Stopped by the road (a repair, a medical stop, spec §14
                // Phase 12E) counts the same.
                let down = self.collisions.crash(id, now_s).is_some() || self.damage.held(Some(id));
                if self.was_down
                    && !down
                    && let Some(offset) = self.hold_offset(&state)
                {
                    // Riding again: autodrive's line where the rider got up.
                    self.lateral_target = Some(offset);
                    if self.lean.is_none() {
                        self.predictor.set_lateral_target(offset);
                    }
                    self.avoid = Default::default();
                }
                self.was_down = down;
                if off.is_none() {
                    self.rejoin_road = None;
                } else if let Some(left) = &mut self.rejoin_road {
                    // Autodrive asked for the road: wait for the server.
                    *left = left.saturating_sub(1);
                    if *left == 0 {
                        self.rejoin_road = None;
                    }
                }
                if off.is_some() && !self.wild && self.rejoin_road.is_none() {
                    // Landed on the ground or out of the band: wild mode,
                    // as the server switched it on.
                    self.set_wild(true);
                }
                if self.held_at_start() || god.is_some() || self.god.active() || down || jumped {
                    // Held at an event's start line, flying in god mode
                    // (the road position frozen, then placed by the
                    // server), or down: exactly the server's.
                    self.predictor.set_state(state);
                    self.predictor.set_off_road(
                        off.zip(ground.clone())
                            .map(|(p, g)| p.track(g, state.distance)),
                    );
                    self.prev_state = state;
                } else {
                    // After the loop: with the others of this snapshot.
                    reconcile_with = Some((state, off, u.input_client_tick));
                }
            } else {
                if let Some(p) = off {
                    off_poses.push((id, p, state.distance));
                }
                others.push((id, state));
            }
        }
        if let Some(fr) = &mut self.free {
            // New paths (restarts, jumps) from this snapshot on: drawn at
            // the new place at once, never sliding there on the new path.
            let swapped: Vec<RiderId> = std::mem::take(&mut fr.jumps)
                .into_iter()
                .map(|(id, p)| {
                    fr.others.insert(id, p);
                    id
                })
                .collect();
            // A restart whose new path has not come yet: drawn standing
            // where it was until it comes (spec 6.2.1 P4).
            for id in &teleported {
                if !swapped.contains(id) {
                    fr.awaiting.insert(*id);
                }
            }
            for id in swapped {
                if !teleported.contains(&id) {
                    teleported.push(id);
                }
            }
            fr.awaiting
                .retain(|id| others.iter().any(|(o, _)| o == id) || keep.contains(id));
            // Forget riders who left; drop what lies far behind the others.
            fr.wild_others
                .retain(|id| others.iter().any(|(o, _)| o == id) || keep.contains(id));
            fr.others
                .retain(|id, _| others.iter().any(|(o, _)| o == id) || keep.contains(id));
            for (id, st) in &others {
                if let Some(p) = fr.others.get_mut(id)
                    && p.needs_trim(st.distance - 50.0)
                {
                    Arc::make_mut(p).trim_behind(st.distance - 50.0);
                }
            }
        }
        self.accounts
            .retain(|id, _| s.riders.iter().any(|u| u.rider_id == id.0) || keep.contains(id));
        // Restarted riders waiting for their new path stand where they
        // were drawn (spec 6.2.1 P4).
        let waiting: Vec<RiderId> = self
            .free
            .as_ref()
            .map(|f| f.awaiting.iter().copied().collect())
            .unwrap_or_default();
        self.sync.held.retain(|id, _| waiting.contains(id));
        if waiting.iter().any(|id| !self.sync.held.contains_key(id)) && self.playback.started() {
            let drawn = self.others_drawn(read_s);
            for id in &waiting {
                if !self.sync.held.contains_key(id)
                    && let Some(d) = drawn.get(id)
                {
                    let mut st = d.state;
                    if let Some(o) = self.others_offset.get(id) {
                        st.distance += o.at(read_s).0;
                    }
                    st.speed = 0.0;
                    self.sync.held.insert(*id, st);
                }
            }
        }
        let flying: Vec<RiderId> = gods.iter().map(|(id, _)| *id).collect();
        // The others off the road: their places now (moved on by the
        // snapshot's age along their travel) and for the interpolation.
        self.off_now = off_poses.iter().map(|(id, p, d)| (*id, (*p, *d))).collect();
        // Timed by the server's tick, as the others' states.
        self.off_others.push(
            s.server_tick as f64 * ocw_core::SIM_DT,
            off_poses.iter().map(|(id, p, _)| (*id, *p)),
        );
        if let Some((state, off, input_tick)) = reconcile_with {
            self.confirmed = Some((state, s.server_tick));
            // The own rider's contacts with the others are predicted from
            // where this snapshot shows them (spec §14 Phase 12, 6.1).
            let (frame, bodies) = self.other_bodies(&others, &flying);
            self.predictor.set_others(frame, bodies);
            let power = self.power_w();
            match off.zip(ground) {
                // Off the road (spec §14 Phase 13A).
                Some((pose, g)) => {
                    self.predictor.reconcile_off_road(
                        state,
                        pose.track(g, state.distance),
                        age_s,
                        power,
                    );
                }
                None if self.predictor.off_road().is_some() => {
                    // The server put the rider on a road (riding onto it,
                    // J, autodrive): its state on the new path.
                    self.predictor.set_off_road(None);
                    self.predictor.set_wild(self.wild);
                    self.predictor.set_state(state);
                    self.prev_state = state;
                }
                None => {
                    // Replayed from the acknowledged step (spec 6.2.1
                    // O3), or by the age (an older server); taken at once
                    // and drawn with a decaying offset (O4).
                    let _ = power;
                    self.reconcile_own(state, input_tick, s.server_tick, age_s, read_s);
                }
            }
        }
        if own_seen {
            // A snap (teleport, large error) must not be interpolated.
            if self.predictor.last_error().abs() > ocw_sim::prediction::SNAP_THRESHOLD_M {
                self.prev_state = self.predictor.state();
            }
        }
        // The others' last known places now: the snapshot's, moved on by
        // its age (half the round trip and how late it was read).
        let age = age_s;
        self.others_now_age_s = age;
        self.others_now = others
            .iter()
            .map(|(id, st)| {
                let mut st = *st;
                if !self.collisions.crashed(*id) {
                    st.distance += st.speed * age;
                }
                (*id, st)
            })
            .collect();
        self.flying_others = flying;
        // The playback clock learns from the arrival (6.2.1 R1, R2); a
        // buffer that ran dry holds the delay from shrinking.
        if self.playback.started()
            && self
                .others
                .newest_tick()
                .is_some_and(|n| (n as f64) < self.playback.playback_tick(read_s))
        {
            self.playback.dry(read_s);
        }
        let arrival_s = match arrived_s {
            Some((at, _)) if at > read_s - 1.0 => at,
            _ => read_s,
        };
        self.playback.on_snapshot(s.server_tick, arrival_s, read_s);
        self.others.set_keep(keep.clone());
        self.insert_others(s.server_tick, others, read_s);
        self.update_weights(read_s);
        // Restarted riders are drawn at the start at once (no slide from
        // where they were, spec 6.1 *Restart on a server*; 6.2.1 R5).
        for id in teleported {
            self.others.forget_history(id);
            self.others_offset.remove(&id);
        }
        self.god_others.on_snapshot(&gods, now_s);
    }

    /// What the local rider rides along: the own free-ride path (once
    /// known), or the route.
    /// Whether the own rider rides the terrain off the road now (spec 14
    /// Phase 13A).
    pub fn off_road_now(&self) -> bool {
        self.predictor.off_road().is_some()
    }

    pub fn track(&self) -> &dyn Track {
        // Off the road: the terrain's track (spec §14 Phase 13A).
        if let Some(t) = self.predictor.off_road() {
            return t;
        }
        match self.free.as_ref().and_then(|f| f.own.as_deref()) {
            Some(p) => p,
            None => &self.route,
        }
    }

    /// The lateral limit at the rider (road edge, or wild mode's).
    fn lateral_limit(&self) -> ocw_sim::physics::Lateral {
        if self.wild {
            ocw_sim::physics::WILD_LIMIT_M.into()
        } else {
            let d = self.predictor.state().distance;
            ocw_sim::physics::road_limit(self.track(), d)
        }
    }

    /// The riding line at the own rider (m from the centreline, positive
    /// = right; spec 5.2.1 *Riding line*): what autodrive's target is an
    /// offset from.
    pub fn riding_line(&self) -> f64 {
        ocw_sim::ride::line(self.track(), self.predictor.state().distance)
    }

    /// Autodrive's offset from the riding line that holds `state` where it
    /// is; `None` in a free ride while the own path is not known yet (the
    /// line would be the wrong road's).
    fn hold_offset(&self, state: &RiderState) -> Option<f64> {
        let unknown = self.predictor.off_road().is_none()
            && self.free.as_ref().is_some_and(|f| f.own.is_none());
        (!unknown).then(|| ocw_sim::ride::hold_offset(self.track(), state))
    }

    /// Sets the steering target: the offset in metres from the riding line
    /// (spec 5.2.1 *Riding line*; 0 = the line, positive = right), kept
    /// within the road.
    pub fn steer_to(&mut self, target_m: f64) {
        if self.rider_id.is_none() {
            return;
        }
        let limit = self.lateral_limit();
        let line = self.riding_line();
        let t = limit.clamp(line + target_m) - line;
        self.lateral_target = Some(t);
        self.lean = None;
        self.predictor.set_lateral_target(t);
    }

    /// Lean steering (the arrow keys): the rider leans by `lean_rad`
    /// (positive = right) and rides a curve until the lean is 0 again.
    pub fn set_lean(&mut self, lean_rad: f64) {
        if self.rider_id.is_none() {
            return;
        }
        let max = ocw_sim::physics::MAX_STEER_LEAN;
        let l = lean_rad.clamp(-max, max);
        self.lean = Some(l);
        self.predictor.set_lean(l);
    }

    /// The current lean steering, if the rider steers by leaning.
    pub fn lean(&self) -> Option<f64> {
        self.lean
    }

    /// Autodrive: the rider keeps to its line (the riding line, spec 5.2.1,
    /// unless moved) by itself; otherwise the rider steers by leaning.
    pub fn autodrive(&self) -> bool {
        self.lean.is_none()
    }

    /// Switches autodrive on (to the riding line: the middle of the lane
    /// on the driving side, spec 5.2.1) or off (upright, steering by
    /// leaning from now on). On in wild mode it leaves wild mode and
    /// rejoins the road (spec 5.2.1 *Autodrive leaves wild mode*, v9.77):
    /// beside the road autodrive steers back onto it; off the road on the
    /// terrain the server puts the rider on the nearest road, as J does
    /// (the next steering intent asks for it).
    pub fn set_autodrive(&mut self, on: bool) {
        if on {
            if self.wild {
                self.leave_wild_for_autodrive();
            }
            self.steer_to(0.0);
        } else {
            self.set_lean(0.0);
        }
    }

    /// Wild mode off for autodrive (see [`Self::set_autodrive`]).
    fn leave_wild_for_autodrive(&mut self) {
        if self.predictor.off_road().is_some() {
            // The prediction rides the terrain until the server's snapshot
            // shows the rider on the road.
            self.wild = false;
            self.rejoin_road = Some(REJOIN_WAIT_SNAPSHOTS);
            self.clear_guidance_inputs();
        } else if self.beside_road() {
            // Steered back onto the road within the band, then wild off.
            self.wild = false;
            self.wild_return = true;
        } else {
            self.set_wild(false);
        }
    }

    /// Whether the own rider is beside the road (beyond its edge, in wild
    /// mode's band).
    fn beside_road(&self) -> bool {
        let st = self.predictor.state();
        !ocw_sim::physics::road_limit(self.track(), st.distance).holds(st.lateral_offset, 0.05)
    }

    /// Ends autodrive's way back onto the road once the rider is on it.
    fn check_wild_return(&mut self) {
        if self.wild_return && !self.beside_road() {
            self.wild_return = false;
            self.predictor.set_wild(self.wild);
            self.switch_guidance(false);
        }
    }

    /// Whether autodrive waits for the server to put the rider on the road.
    pub fn rejoining_road(&self) -> bool {
        self.rejoin_road.is_some()
    }

    /// The autodrive line as its offset from the riding line (m, positive
    /// = right; 0 = the riding line, spec 5.2.1), once it was set.
    pub fn line_target(&self) -> Option<f64> {
        self.lateral_target
    }

    /// Moves the autodrive line sideways by `delta_m` (positive = right).
    pub fn steer_by(&mut self, delta_m: f64) {
        let t = self.lateral_target.unwrap_or(0.0);
        self.steer_to(t + delta_m);
    }

    pub fn wild(&self) -> bool {
        self.wild
    }

    /// Steering mode and surface for the HUD, e.g. "manual | WILD | grass".
    pub fn steering_status(&self) -> String {
        let mut s = String::from(if self.autodrive() {
            "autodrive"
        } else {
            "manual"
        });
        if self.wild {
            s.push_str(" | WILD");
        }
        if self.menu_hold.is_some() {
            s.push_str(" (menu)");
        }
        let surface = ocw_sim::ride::surface(self.track(), &self.predictor.state());
        if surface != ocw_world::Surface::Asphalt {
            s.push_str(" | ");
            s.push_str(surface.name());
        }
        s
    }

    /// Wild mode: not bound to the road, ride anywhere (spec §2.2).
    /// Switching it on also switches autodrive off (upright, lean
    /// steering), so the rider can leave the road; switching it off keeps
    /// the steering mode (spec §5.2.1).
    pub fn set_wild(&mut self, wild: bool) {
        // On terrain wild mode stays on until the rider returns to a road.
        let wild = wild || self.predictor.off_road().is_some();
        if wild && !self.wild_allowed() {
            self.wild_denied_at = Some(self.clock_s);
            return;
        }
        self.wild_denied_at = None;
        if wild != self.guidance_suspended() {
            self.switch_guidance(wild);
        }
        self.wild = wild;
        self.wild_return = false;
        self.rejoin_road = None;
        self.predictor.set_wild(wild);
        if wild {
            self.set_autodrive(false);
        } else {
            // Back within the road for the autodrive line.
            let limit = self.lateral_limit();
            let line = self.riding_line();
            if let Some(t) = self.lateral_target {
                self.lateral_target = Some(limit.clamp(line + t) - line);
            }
        }
    }

    /// The menu opened (spec §3.2.1): the ride goes on, so the rider stays
    /// on its line by itself: autodrive on (wild mode stays on; from manual
    /// steering at the rider's current line, so it does not swerve) and the
    /// next junction back to its default exit. [`Self::release_steering`]
    /// restores the previous mode. Holding twice keeps the first mode.
    pub fn hold_steering(&mut self) {
        if self.menu_hold.is_some() {
            return;
        }
        self.menu_hold = Some(HeldSteering {
            autodrive: self.autodrive(),
            wild: self.wild,
        });
        // Hold the steering without leaving wild: the menu must never
        // resume route guidance or send a route to the server.
        if !self.autodrive() {
            let state = self.predictor.state();
            let here = ocw_sim::ride::hold_offset(self.track(), &state);
            self.steer_to(here);
        }
        self.clear_exit();
    }

    /// The menu closed: back to the steering mode before
    /// [`Self::hold_steering`]: manual steering upright (no lean carried
    /// over), wild mode again; autodrive keeps the line it rode.
    pub fn release_steering(&mut self) {
        let Some(h) = self.menu_hold.take() else {
            return;
        };
        if h.wild && self.wild_allowed() && !self.wild {
            self.set_wild(true);
        }
        if !h.autodrive {
            self.set_lean(0.0);
        }
    }

    /// Whether the menu holds the steering in autodrive.
    pub fn steering_held(&self) -> bool {
        self.menu_hold.is_some()
    }

    pub fn lateral_target(&self) -> Option<f64> {
        self.lateral_target
    }

    /// The steering intent to send now, if the target changed (at most
    /// every `STEER_SEND_INTERVAL_S` while it keeps changing).
    pub fn steer_message(&mut self, now_s: f64) -> Option<Vec<u8>> {
        self.check_wild_return();
        let rejoin = self.rejoin_road.is_some();
        let wild = self.wild || self.wild_return;
        let key = match self.lean {
            Some(l) => (true, (l * 1000.0).round() as i32, wild, rejoin),
            None => (
                false,
                (self.lateral_target? * 100.0).round() as i32,
                wild,
                rejoin,
            ),
        };
        if let Some((sent, at)) = self.steer_sent
            && (sent == key || now_s - at < STEER_SEND_INTERVAL_S)
        {
            return None;
        }
        self.steer_seq += 1;
        self.steer_sent = Some((key, now_s));
        let (lean_steering, value, wild, rejoin_road) = key;
        let intent = v1::SteerIntent {
            seq: self.steer_seq,
            lateral_target_cm: if lean_steering { 0 } else { value },
            lean_steering,
            lean_mrad: if lean_steering { value } else { 0 },
            wild,
            rejoin_road,
        };
        // Repeated in every sample too (spec 6.2.1 O5).
        self.note_steer(intent);
        Some(encode(&client_message(C::Steer(intent))))
    }

    /// The junction the own path ends at (the next decision) and its path
    /// distance.
    fn next_junction(&self) -> Option<(Junction, f64)> {
        if self.guidance_suspended() || self.predictor.off_road().is_some() {
            return None;
        }
        self.free.as_ref()?.own.as_ref()?.next_junction()
    }

    /// The junction whose exit the keys and taps change: the one locked
    /// last while the rider has not reached it (an exit locked early for
    /// its slow-down may still change to one whose own lock point is
    /// ahead, spec 2.2.1), else the next one. With its path distance,
    /// whether the prediction locked it, and the exit chosen now.
    fn open_junction(&self) -> Option<(Junction, f64, bool, usize)> {
        if self.guidance_suspended() || self.predictor.off_road().is_some() {
            return None;
        }
        let fr = self.free.as_ref()?;
        let d = self.predictor.state().distance;
        if let Some((j, at, chosen)) = &fr.locked
            && d < *at
        {
            return Some((j.clone(), *at, true, *chosen));
        }
        let (j, at) = self.next_junction()?;
        let i = freeride::exit_index(&j, fr.choice.as_ref());
        Some((j, at, false, i))
    }

    /// Whether exit `i` of the junction at path distance `at` may still be
    /// chosen: its lock point ([`ocw_world::path::exit_lock_distance`],
    /// less the prediction's lead) is still ahead of the rider.
    fn exit_open(&self, j: &Junction, at: f64, i: usize) -> bool {
        let st = self.predictor.state();
        st.distance + lock_lead_m(st.speed)
            < at - ocw_world::path::exit_lock_distance(st.speed, j.exits[i].angle_deg)
    }

    /// Whether the junction's choice is fixed: no exit other than the one
    /// chosen may still be chosen (the overlay's green arrow).
    fn junction_fixed(&self, j: &Junction, at: f64, chosen: usize) -> bool {
        (0..j.exits.len()).all(|i| i == chosen || !self.exit_open(j, at, i))
    }

    /// Whether a junction is ahead within the overlay's look-ahead and its
    /// choice is still open (the keys then change the exit, spec §2.2.1).
    pub fn junction_active(&self) -> bool {
        let st = self.predictor.state();
        self.open_junction().is_some_and(|(j, at, _, chosen)| {
            at - st.distance <= ocw_render::junction::lookahead_m(st.speed)
                && !self.junction_fixed(&j, at, chosen)
        })
    }

    /// A refused change: noted for the notice line, and said.
    fn refuse_exit(&mut self, why: String) -> Option<String> {
        let now = self.clock_s;
        self.steer_log.event("junction", format!("refused: {why}"));
        if let Some(fr) = self.free.as_mut() {
            fr.junction_note = Some((why.clone(), now));
        }
        Some(why)
    }

    /// Why exit `i` may no longer be chosen.
    fn too_late(&self, j: &Junction, locked: bool, chosen: usize, i: usize) -> String {
        let fr = self.free.as_ref();
        let name = |k: usize| fr.map_or_else(String::new, |f| exit_name(&f.net, j.exits[k].edge));
        if locked && self.junction_fixed_at(j, chosen) {
            format!(
                "Too late to change: {} ({}) is locked",
                j.exits[chosen].class.name(),
                name(chosen)
            )
        } else {
            format!(
                "Too late for {} ({}) at this speed",
                j.exits[i].class.name(),
                name(i)
            )
        }
    }

    /// [`Self::junction_fixed`] for the open junction `j`.
    fn junction_fixed_at(&self, j: &Junction, chosen: usize) -> bool {
        self.open_junction()
            .filter(|(o, ..)| o.vertex == j.vertex)
            .is_some_and(|(_, at, ..)| self.junction_fixed(j, at, chosen))
    }

    /// Turns the exit selection of the open junction `steps` exits
    /// clockwise (the right key / button; negative: counterclockwise, the
    /// left one) around the junction as the picker draws it, wrapping
    /// around and leaving out the way back unless it is the only other
    /// way (`ocw_render::junction::rotate_exit`, spec 2.2.1, 2026-12-20),
    /// and the exits whose lock point is behind the rider (too late at
    /// this speed). Until the rider reaches the junction an exit locked
    /// early may still change (spec 2.2.1, *Changeable until the last
    /// moment*). Back at the default it is "no choice". Returns the chosen
    /// exit's description, or why nothing changed (also on the notice
    /// line).
    pub fn turn(&mut self, steps: i32) -> Option<String> {
        let (j, at, locked, current) = self.open_junction()?;
        let angles: Vec<f64> = j.exits.iter().map(|e| e.angle_deg).collect();
        let slots = ocw_render::junction::fan_slots(&angles);
        let n = j.exits.len();
        let mut i = current;
        for _ in 0..steps.unsigned_abs() {
            let from = i;
            for _ in 0..n {
                i = ocw_render::junction::rotate_exit(&slots, i, steps.signum());
                if i == from || self.exit_open(&j, at, i) {
                    break;
                }
            }
            if !self.exit_open(&j, at, i) {
                i = from;
            }
        }
        if i == current && n > 1 {
            // Nothing else open: say why.
            let other = ocw_render::junction::rotate_exit(&slots, current, steps.signum());
            if other != current && !self.exit_open(&j, at, other) {
                let why = self.too_late(&j, locked, current, other);
                return self.refuse_exit(why);
            }
        }
        self.change_exit(&j, at, locked, current, i)
    }

    /// Selects exit `i` (leftmost = 0) of the open junction.
    pub fn choose_exit(&mut self, i: usize) -> Option<String> {
        let (j, at, locked, current) = self.open_junction()?;
        (i < j.exits.len()).then_some(())?;
        self.pick_exit(&j, at, locked, current, i)
    }

    /// Back to the default exit ("no choice").
    pub fn clear_exit(&mut self) -> Option<String> {
        let (j, at, locked, current) = self.open_junction()?;
        let i = j.default;
        self.pick_exit(&j, at, locked, current, i)
    }

    /// Selects the leftmost / straightest / rightmost-like exit by name:
    /// "left", "straight" or "right" (the nearest of that class).
    pub fn choose_direction(&mut self, dir: &str) -> Option<String> {
        let (j, at, locked, current) = self.open_junction()?;
        let i = match dir {
            "left" => j
                .exits
                .iter()
                .rposition(|e| e.angle_deg < -ocw_world::network::STRAIGHT_DEG)?,
            "right" => j
                .exits
                .iter()
                .position(|e| e.angle_deg > ocw_world::network::STRAIGHT_DEG)?,
            "straight" => (0..j.exits.len()).min_by(|&a, &b| {
                j.exits[a]
                    .angle_deg
                    .abs()
                    .total_cmp(&j.exits[b].angle_deg.abs())
            })?,
            _ => return None,
        };
        self.pick_exit(&j, at, locked, current, i)
    }

    /// Exit `i` if it may still be chosen, else why not.
    fn pick_exit(
        &mut self,
        j: &Junction,
        at: f64,
        locked: bool,
        current: usize,
        i: usize,
    ) -> Option<String> {
        if i != current && !self.exit_open(j, at, i) {
            let why = self.too_late(j, locked, current, i);
            return self.refuse_exit(why);
        }
        self.change_exit(j, at, locked, current, i)
    }

    /// Makes exit `i` the choice. A junction the prediction locked already
    /// is taken back first (its path ends at the junction again; the rider
    /// is before the rounded corner, so nothing drawn moves) and the change
    /// is sent – also back to the default – so the server locks it again
    /// with it (`Session::relock_turn`).
    fn change_exit(
        &mut self,
        j: &Junction,
        at: f64,
        locked: bool,
        current: usize,
        i: usize,
    ) -> Option<String> {
        if locked && i != current {
            let d = self.predictor.state().distance;
            let fr = self.free.as_mut()?;
            let own = fr.own.as_mut()?;
            Arc::make_mut(own).unlock_junction(j.vertex, d)?;
            let old = &j.exits[current];
            // The server has the old exit: a "no choice" must be sent too.
            fr.turn_sent = Some((
                j.vertex,
                Some(TurnChoice {
                    junction: j.vertex,
                    edge: old.edge,
                    forward: old.forward,
                }),
            ));
            fr.locked = None;
            self.steer_log.event(
                "junction",
                format!(
                    "taken back (late change): junction {} at {at:.1} m, exit {current} -> {i}",
                    j.vertex.0
                ),
            );
        }
        if let Some(fr) = self.free.as_mut() {
            fr.junction_note = None;
        }
        self.select_exit(j, i)
    }

    /// The refused change's line while it shows ([`JUNCTION_NOTE_S`]).
    fn junction_note(&self) -> Option<String> {
        let (why, t) = self.free.as_ref()?.junction_note.as_ref()?;
        (self.clock_s - t < JUNCTION_NOTE_S).then(|| why.clone())
    }

    fn select_exit(&mut self, j: &Junction, i: usize) -> Option<String> {
        let fr = self.free.as_mut()?;
        let e = &j.exits[i];
        fr.choice = (i != j.default).then_some(TurnChoice {
            junction: j.vertex,
            edge: e.edge,
            forward: e.forward,
        });
        let note = match j.route {
            Some(r) if r == i => ", the route",
            Some(_) => ", leaves the route (ride.rejoin returns to it)",
            None if i == j.default => ", the default",
            None => "",
        };
        let said = format!(
            "next junction: {} ({}){note}",
            e.class.name(),
            exit_name(&fr.net, e.edge),
        );
        self.steer_log.event(
            "junction",
            format!(
                "choice: junction {} exit {i} of {} ({:+.0} deg): {said}",
                j.vertex.0,
                j.exits.len(),
                e.angle_deg
            ),
        );
        Some(said)
    }

    /// The exit choice to send, when it changed (spec §6.5: reliable,
    /// whenever the choice changes).
    pub fn turn_message(&mut self) -> Option<Vec<u8>> {
        let (j, at) = self.next_junction()?;
        let here = self.predictor.state().distance;
        let fr = self.free.as_mut()?;
        let choice = fr.choice.filter(|c| c.junction == j.vertex);
        let key = (j.vertex, choice);
        if fr.turn_sent == Some(key) {
            return None;
        }
        // "No choice" only needs sending to take back a choice for this
        // junction. Never for the next one after the prediction locked a
        // choice: an older server keeps one choice for any junction, and
        // that message, sent before the server reached its own lock
        // point, wiped the choice it was about to take (bug of
        // 2026-11-30: the choices had no effect).
        let server_has_choice = matches!(fr.turn_sent, Some((v, Some(_))) if v == j.vertex);
        fr.turn_sent = Some(key);
        if choice.is_none() && !server_has_choice {
            return None;
        }
        fr.turn_seq += 1;
        let intent = v1::TurnIntent {
            // Where it was chosen: a late one may still re-lock the
            // junction on the server (spec 6.2.1 P2).
            chosen_at_cm: (here * 100.0).round().clamp(1.0, f64::from(u32::MAX)) as u32,
            ..ocw_protocol::turn_intent(fr.turn_seq, j.vertex, choice.as_ref(), &fr.net)
        };
        self.steer_log.event(
            "junction",
            format!(
                "turn intent sent: seq {}, junction {}, {}, at {here:.1} m (junction at {at:.1} m)",
                fr.turn_seq,
                j.vertex.0,
                if choice.is_some() {
                    "a choice"
                } else {
                    "no choice (the default)"
                }
            ),
        );
        // Repeated in every sample until the junction is passed (P1).
        self.note_turn(intent, at);
        // Kept to judge a later path change (P3: a choice not taken).
        self.note_sent_turn(j.vertex, choice);
        Some(encode(&client_message(C::Turn(intent))))
    }

    /// Manual U-turn (spec §2.2.2): predicted at once; returns the message
    /// for the server. At most every [`UTURN_INTERVAL_S`].
    pub fn u_turn(&mut self, now_s: f64) -> Option<Vec<u8>> {
        if self.guidance_suspended() {
            return None;
        }
        let st = self.predictor.state();
        let fr = self.free.as_mut()?;
        if fr
            .last_u_turn_s
            .is_some_and(|t| now_s - t < UTURN_INTERVAL_S)
        {
            return None;
        }
        // Quantized like the message, so the server builds the same loop.
        let (d_cm, v_mm) = (
            (st.distance * 100.0).round().max(0.0) as u32,
            (st.speed * 1000.0).round().max(0.0) as u32,
        );
        let own = fr.own.as_mut()?;
        Arc::make_mut(own).u_turn(f64::from(d_cm) / 100.0, f64::from(v_mm) / 1000.0)?;
        fr.last_u_turn_s = Some(now_s);
        fr.choice = None;
        self.steer_log.event(
            "path",
            format!("U-turn at {:.1} m", f64::from(d_cm) / 100.0),
        );
        Some(encode(&client_message(C::UTurn(v1::UTurn {
            distance_cm: d_cm,
            speed_mm_s: v_mm,
        }))))
    }

    /// The junction overlay (spec §2.2.1): the next junction within the
    /// look-ahead, or the one just locked until it is passed. None while
    /// the rider flies in Unicorn mode (decision of 2026-11-23: the fan and
    /// its key hint are off in flight and back once the rider rides again)
    /// – here in the view the app writes, not removed by a later system,
    /// so no system order can show it for a frame (the flicker).
    pub fn junction_view(&self) -> Option<JunctionView> {
        if self.guidance_suspended() || self.god.active() || self.predictor.off_road().is_some() {
            return None;
        }
        let fr = self.free.as_ref()?;
        let st = self.predictor.state();
        let d = st.distance;
        if let Some((j, at, chosen)) = &fr.locked
            && d < at + 8.0
        {
            // Shown fixed once no other exit may be chosen (spec 2.2.1:
            // an exit locked early for its slow-down may still change).
            let fixed = d >= *at || self.junction_fixed(j, *at, *chosen);
            return Some(junction_view(&fr.net, j, *chosen, at - d, fixed));
        }
        let (j, at) = fr.own.as_ref()?.next_junction()?;
        if at - d > ocw_render::junction::lookahead_m(st.speed) {
            return None;
        }
        let i = freeride::exit_index(&j, fr.choice.as_ref());
        Some(junction_view(&fr.net, &j, i, at - d, false))
    }

    /// Route ride: back to the route after leaving it (console
    /// `ride.rejoin`, key J). Predicted at once; returns the message for the
    /// server, or why it is not possible.
    pub fn rejoin_route(&mut self) -> Result<Vec<u8>, String> {
        if self.wild && self.predictor.off_road().is_some() {
            // J on terrain is a request to stop wild riding at the closest
            // road. There is no route or junction to send.
            self.leave_wild_for_autodrive();
            return self
                .steer_message(self.clock_s)
                .ok_or_else(|| "not riding yet".into());
        }
        if self.guidance_suspended() {
            return Err("Leave wild mode before rejoining a route".into());
        }
        let st = self.predictor.state();
        let fr = self.free.as_mut().ok_or("not riding a route")?;
        let own = fr.own.as_mut().ok_or("not riding yet")?;
        // Quantized like the message, so the server finds the same way.
        let (d_cm, v_mm) = (
            (st.distance * 100.0).round().max(0.0) as u32,
            (st.speed * 1000.0).round().max(0.0) as u32,
        );
        Arc::make_mut(own).rejoin_route(f64::from(d_cm) / 100.0, f64::from(v_mm) / 1000.0)?;
        fr.choice = None;
        Ok(encode(&client_message(C::RouteRejoin(v1::RouteRejoin {
            distance_cm: d_cm,
            speed_mm_s: v_mm,
        }))))
    }

    /// A graph ride joins the server's course (spec 11.5, the browser's
    /// `?together=1`): both ride the package's road graph, but the server
    /// decides whether that is a free ride or one of its routes. A route
    /// of this client's own that the server does not ride is dropped, so
    /// the HUD says "Free ride" (or the server's route) as the desktop does
    /// after a join, not "Vaduz - Malbun (off the route)".
    fn follow_server_course(&mut self, w: &v1::Welcome) {
        let Some(fr) = &mut self.free else { return };
        if !w.free_ride {
            return;
        }
        fr.waits_for = None;
        // A route the host sent as an edge list (spec 2.7 Q2 (a): a
        // library route): ridden on this client's graph too, the same
        // edges as the server's; one that does not fit falls back to the
        // name below (the HUD names it, no route of its own).
        if let Some(edges) = &w.route_edges {
            let route = ocw_protocol::route_edges_from_wire(edges).ok();
            let plan = route.as_ref().and_then(|r| r.resolve(&fr.net).ok());
            if plan.is_none() {
                fr.waits_for = route;
            }
            if let Some(plan) = plan {
                let same = fr.plan.as_ref().is_some_and(|p| {
                    p.name == plan.name && (p.length_m() - plan.length_m()).abs() < 1.0
                });
                fr.served = None;
                if same {
                    return;
                }
                self.ride_served_plan(plan, true);
                return;
            }
        }
        let ours = fr.plan.as_ref().map(|p| p.name.clone());
        let theirs = Some(w.graph_route.clone()).filter(|n| !n.is_empty());
        // The server sent its route (spec 2.2.1: with its off-road parts):
        // ride that one, as the server rides it.
        let sent = Some(&w.graph_route_text)
            .filter(|t| !t.is_empty())
            .and_then(|t| ocw_world::GraphRoute::parse(t).ok())
            .map(|(r, _)| r);
        let plan = sent.as_ref().and_then(|r| r.resolve(&fr.net).ok());
        if plan.is_none() && fr.waits_for.is_none() {
            fr.waits_for = sent;
        }
        if let Some(plan) = plan {
            fr.waits_for = None;
            if fr.plan.as_deref() == Some(&plan) {
                fr.served = None;
                return;
            }
            self.ride_served_plan(plan, false);
            return;
        }
        if ours == theirs {
            fr.served = None;
            return;
        }
        if fr.plan.take().is_some() {
            fr.choice = None;
            if let Some(own) = fr.own.take() {
                fr.own = Some(Arc::new((*own).clone().with_plan(None)));
            }
        }
        let (id, name) = match &theirs {
            Some(r) => (r.clone(), r.clone()),
            None => ("free-ride".to_owned(), "Free ride".to_owned()),
        };
        let v = self.route.points()[0];
        let route = Route::from_points(
            id.clone(),
            name,
            vec![v, [v[0] + 1.0, v[1], v[2]]],
            false,
            5.0,
        )
        .expect("two distinct points");
        self.route = route.with_geo_of(&self.route);
        self.event = EventClient::new(id);
        fr.served = theirs;
    }

    /// Rides `plan`, the server's route, from now on. The HUD and the
    /// events name it (a hosted ride's uploaded GPX: this client had a
    /// free ride, "Free ride" until now); `anew`: also when the name stays.
    fn ride_served_plan(&mut self, plan: RoutePlan, anew: bool) {
        let guided = !self.guidance_suspended();
        let Some(fr) = &mut self.free else { return };
        let plan = Arc::new(plan);
        if guided && let Some(own) = fr.own.take() {
            fr.own = Some(Arc::new((*own).clone().with_plan(Some(plan.clone()))));
        }
        fr.plan = Some(plan.clone());
        fr.choice = None;
        fr.served = None;
        fr.waits_for = None;
        if anew || self.route.name() != plan.name {
            let v = self.route.points()[0];
            let route = Route::from_points(
                plan.name.clone(),
                plan.name.clone(),
                vec![v, [v[0] + 1.0, v[1], v[2]]],
                false,
                5.0,
            )
            .expect("two distinct points");
            self.route = route.with_geo_of(&self.route);
            self.event = EventClient::new(plan.name.clone());
        }
    }

    /// The server sent a route some of whose roads are not here (a lean
    /// grid ride holds a part of the zone): it is ridden as soon as
    /// [`Self::grow_network`] brings them.
    pub fn waits_for_roads(&self) -> bool {
        self.free.as_ref().is_some_and(|f| f.waits_for.is_some())
    }

    /// The roads of the route ridden (a lean grid ride keeps their graph
    /// blocks for the next lap).
    pub fn route_edges(&self) -> std::collections::BTreeSet<usize> {
        if self.guidance_suspended() {
            return Default::default();
        }
        self.stored_route_edges()
    }

    /// Retain the backing road data while a course is suspended, so it
    /// cannot be evicted by the streaming cache before wild ends.
    pub fn stored_route_edges(&self) -> std::collections::BTreeSet<usize> {
        // The stored course must remain available when guidance resumes.
        self.free
            .as_ref()
            .and_then(|f| f.plan.as_ref())
            .map_or_else(Default::default, |p| {
                p.steps
                    .iter()
                    .filter_map(|s| match s {
                        ocw_world::path::Segment::Edge { edge, .. } => Some(*edge),
                        _ => None,
                    })
                    .collect()
            })
    }

    /// The route this client rides on the road graph (its own, or the
    /// one the server sent, spec 2.7 Q2 (a)); `None`: a free ride.
    pub fn route_plan(&self) -> Option<&Arc<RoutePlan>> {
        if self.guidance_suspended() {
            return None;
        }
        self.free.as_ref()?.plan.as_ref()
    }

    /// Route ride: whether the rider is on the route right now.
    pub fn on_route(&self) -> Option<bool> {
        if self.guidance_suspended() {
            return None;
        }
        let own = self.free.as_ref()?.own.as_ref()?;
        own.plan()?;
        if self.predictor.off_road().is_some() {
            return Some(false);
        }
        Some(own.on_route_at(self.predictor.state().distance))
    }

    /// Route ride: the route's name and progress for the HUD, e.g.
    /// "Rheintal 3.2 / 12.4 km", "Rheintal lap 2 0.4 / 3.1 km", or
    /// "Rheintal (off the route)".
    pub fn route_status(&self) -> Option<String> {
        if self.guidance_suspended() {
            return None;
        }
        let fr = self.free.as_ref()?;
        let Some(plan) = fr.plan.as_ref() else {
            // The server's route, which this client has no plan for.
            return fr.served.clone();
        };
        let Some(own) = fr.own.as_ref() else {
            return Some(plan.name.clone());
        };
        // On the terrain (wild mode, spec 5.2.1): off the route.
        if self.predictor.off_road().is_some() {
            return Some(match fr.route_left {
                Some(RouteState::Finished) => format!("{} (finished)", plan.name),
                _ => format!("{} (off the route)", plan.name),
            });
        }
        let p = own.route_progress(self.predictor.state().distance)?;
        let done = self.units.distance(p.done_m).0;
        let length = self.units.distance_text(p.length_m, 1);
        Some(if p.finished {
            format!("{} (finished)", plan.name)
        } else if !p.on_route {
            format!("{} (off the route)", plan.name)
        } else if plan.is_loop {
            format!("{} lap {} {done:.1} / {length}", plan.name, p.lap + 1)
        } else {
            format!("{} {done:.1} / {length}", plan.name)
        })
    }

    /// What is left of the route (m) for the HUD's status line (spec 3.2
    /// *The status line*): a route on the road graph to its finish (on a
    /// loop to the end of the lap; 0 once finished, `None` off the route);
    /// a plain route ride the same along the route; `None` in a free ride
    /// without a route and before the own rider is there.
    pub fn route_to_go_m(&self) -> Option<f64> {
        if self.guidance_suspended() {
            return None;
        }
        self.rider_id()?;
        if let Some(fr) = self.free.as_ref() {
            fr.plan.as_ref()?;
            let own = fr.own.as_ref()?;
            if self.predictor.off_road().is_some() {
                return matches!(fr.route_left, Some(RouteState::Finished)).then_some(0.0);
            }
            let p = own.route_progress(self.predictor.state().distance)?;
            if p.finished {
                return Some(0.0);
            }
            return p.on_route.then(|| (p.length_m - p.done_m).max(0.0));
        }
        let len = self.route.length();
        if len <= 0.0 {
            return None;
        }
        let d = self.predictor.state().distance;
        Some(if self.route.is_loop() {
            len - d.rem_euclid(len)
        } else {
            (len - d).max(0.0)
        })
    }

    /// The round of a loop route the rider is on (0 = the first), for the
    /// navi's lap fields (spec 3.2 H3); `None` without a loop.
    pub fn route_lap(&self) -> Option<u32> {
        if self.guidance_suspended() {
            return None;
        }
        self.rider_id()?;
        let d = self.predictor.state().distance;
        if let Some(fr) = self.free.as_ref() {
            if !fr.plan.as_ref()?.is_loop || self.predictor.off_road().is_some() {
                return None;
            }
            return Some(fr.own.as_ref()?.route_progress(d)?.lap);
        }
        let len = self.route.length();
        (self.route.is_loop() && len > 0.0).then(|| (d / len).floor().max(0.0) as u32)
    }

    /// The units of the texts the rider reads (setting `display.units`):
    /// notices, the route's progress, the event, the feed, the damage.
    pub fn set_units(&mut self, units: Units) {
        self.units = units;
        self.event.units = units;
        self.collisions.units = units;
        self.damage.units = units;
    }

    pub fn units(&self) -> Units {
        self.units
    }

    /// The own rider's weight (kg).
    pub fn rider_mass_kg(&self) -> f64 {
        self.profile.rider_mass_kg
    }

    /// A message for the rider: "Dead end in 800 m", "End of region",
    /// "U-turn" (spec §2.2.2); on a route ride also that the rider left it.
    /// The server's "too far from this room's riders" line while the own
    /// rider is beyond the room's bound (spec 4.7.5 E2 part 2).
    pub fn room_bound_notice(&self) -> Option<&str> {
        self.room_bound.as_deref()
    }

    pub fn notice(&self) -> Option<String> {
        if self.guidance_suspended() {
            return self.room_bound.clone();
        }
        if let Some(n) = self.missed_turn_notice(self.clock_s) {
            return Some(n);
        }
        // An exit change refused at a junction: too late (spec 2.2.1).
        if let Some(n) = self.junction_note() {
            return Some(n);
        }
        // Not started at the place the rider picked: why.
        if let Some((n, at)) = &self.place_note
            && self.clock_s - at < PLACE_NOTE_S
        {
            return Some(n.clone());
        }
        // Beyond the room's bound (spec 4.7.5 E2 part 2): the roads end
        // ahead (a U-turn) – the server says why.
        if let Some(n) = &self.room_bound {
            return Some(n.clone());
        }
        let own = self.free.as_ref()?.own.as_ref()?;
        let d = self.predictor.state().distance;
        if own.in_turnaround(d) {
            // At the edge of the built world the reason stays on screen
            // through the loop (spec 4.7.5 W3 (a)).
            if own.turnaround_at(d) == Some(TurnReason::BuiltEdge) {
                return Some(BUILT_EDGE_NOTICE.into());
            }
            return Some("U-turn".into());
        }
        if own.plan().is_some() && !own.on_route_at(d) {
            let progress = own.route_progress(d);
            let back = matches!(own.route_state(), Some(RouteState::On { .. }));
            if !progress.is_some_and(|p| p.finished) {
                return Some(if back {
                    "Off the route - heading back to it".into()
                } else {
                    "Off the route - press J (ride.rejoin) to return".into()
                });
            }
        }
        let round = |m: f64| (m / 10.0).round() * 10.0;
        match own.turnaround_ahead(d) {
            Some((at, TurnReason::Boundary)) if at - d < DEAD_END_WARNING_M => Some(format!(
                "End of region in {} - install the neighbouring package to ride on",
                self.units.short_text(round(at - d))
            )),
            Some((at, TurnReason::Manual)) => Some(format!(
                "U-turn in {}",
                self.units.short_text(round(at - d))
            )),
            // The edge of what is built (spec 4.7.5 W3 (a), E5).
            Some((at, TurnReason::BuiltEdge)) if at - d < DEAD_END_WARNING_M => Some(format!(
                "{BUILT_EDGE_NOTICE} – U-turn in {}",
                self.units.short_text(round(at - d))
            )),
            // Offline, at the edge of the tiles on the device (spec 4.7.4).
            Some((at, TurnReason::Uncached)) if at - d < DEAD_END_WARNING_M => Some(format!(
                "End of the cached area in {} – you are offline",
                self.units.short_text(round(at - d))
            )),
            _ => own
                .dead_end_ahead(d)
                .filter(|m| *m < DEAD_END_WARNING_M)
                .map(|m| format!("Dead end in {}", self.units.short_text(round(m.max(0.0)))))
                // A live closure on the way ahead (spec 18E T13): only the
                // cars are kept off.
                .or_else(|| {
                    self.live_road
                        .closure_ahead(own, own.network().fingerprint(), d, self.units)
                }),
        }
    }

    /// Every rider's free-ride path (for rendering).
    pub fn paths(&self) -> BTreeMap<RiderId, Arc<RidePath>> {
        let mut out = BTreeMap::new();
        self.paths_into(&mut out);
        out
    }

    /// [`Self::paths`] into the last frame's `out`: only the paths that
    /// changed are put, riders without one go.
    pub fn paths_into(&self, out: &mut BTreeMap<RiderId, Arc<RidePath>>) {
        let Some(fr) = &self.free else {
            out.clear();
            return;
        };
        let own = self.rider_id.zip(fr.own.as_ref());
        let path_of = |id: &RiderId| match own {
            Some((me, p)) if me == *id => Some(p),
            _ => fr.others.get(id),
        };
        // Those there before: kept, moved on or gone.
        out.retain(|id, old| {
            let now = path_of(id);
            if let Some(p) = now
                && !Arc::ptr_eq(p, old)
            {
                *old = p.clone();
            }
            now.is_some()
        });
        // The new ones (every id of `out` has a path: equal counts, equal
        // riders).
        let own_new = own.is_some_and(|(me, _)| !fr.others.contains_key(&me));
        if out.len() < fr.others.len() + usize::from(own_new) {
            let others = fr.others.keys().copied();
            for id in others.chain(own.map(|(me, _)| me)) {
                if let Some(p) = path_of(&id) {
                    out.entry(id).or_insert_with(|| p.clone());
                }
            }
        }
    }

    /// One fixed physics tick of the local prediction.
    pub fn predict_step(&mut self) {
        // Counted always: snapshots are compared with these steps (and the
        // samples carry the count, spec 6.2.1 O2).
        self.arrival.step();
        self.sync.steps += 1;
        self.clock_s += ocw_core::SIM_DT;
        if self.rider_id.is_none() {
            return;
        }
        if self.held_at_start() || self.god.active() || self.was_down {
            // (Stopped by the road after damage, spec §14 Phase 12E, is
            // `was_down` too: the server's state.)
            // The countdown: the server holds the field at the start line;
            // god mode: the rider is out of the physics (spec §14 Phase
            // 13E); down after a crash: the server's state (Phase 12C).
            self.prev_state = self.predictor.state();
            return;
        }
        let me = self.predictor.state();
        let off_road = self.predictor.off_road().is_some();
        let guidance = !self.guidance_suspended();
        // Free ride: extend the own path like the server (lock point);
        // not while off the road (spec §14 Phase 13A).
        if let Some(fr) = &mut self.free
            && let Some(own) = &mut fr.own
            && !off_road
        {
            let d = me.distance;
            let lead = lock_lead_m(me.speed);
            let choice = fr.choice;
            if own.needs_extend(d, me.speed, lead, &mut |j| {
                freeride::exit_index(j, choice.as_ref())
            }) {
                let pending = own.next_junction();
                let (_, locked) = freeride::advance_locking(
                    Arc::make_mut(own),
                    d,
                    me.speed,
                    lead,
                    fr.choice.as_ref(),
                );
                let used = fr
                    .choice
                    .as_ref()
                    .is_some_and(|c| locked.contains(&c.junction));
                if guidance
                    && let Some((j, at)) = pending
                    && locked.contains(&j.vertex)
                {
                    let chosen = freeride::exit_index(&j, fr.choice.as_ref());
                    self.steer_log.event(
                        "junction",
                        format!(
                            "locked (prediction): junction {} at {at:.1} m, exit {chosen} of {} ({})",
                            j.vertex.0,
                            j.exits.len(),
                            j.exits[chosen].class.name()
                        ),
                    );
                    fr.locked = Some((j, at, chosen));
                }
                if used {
                    // Used up here and on the server at its own lock
                    // point: nothing to take back. (After a short dead
                    // end's U-turn the next junction is this one again;
                    // a "no choice" for it would reach the server before
                    // its lock and undo the choice.)
                    fr.choice = None;
                    fr.turn_sent = None;
                }
            }
            if own.needs_trim(d) {
                Arc::make_mut(own).trim_behind(d);
            }
        }
        let others: Vec<(f64, f64)> = match self
            .free
            .as_ref()
            .and_then(|f| f.own.as_ref().map(|o| (f, o)))
        {
            Some((fr, own)) => freeride::others_on_path(
                own,
                me.distance,
                self.others_now.iter().filter_map(|(id, s)| {
                    fr.others
                        .get(id)
                        .map(|p| (p.as_ref(), s.distance, s.lateral_offset))
                }),
            ),
            None => self
                .others_now
                .iter()
                .map(|(_, o)| (o.distance, o.lateral_offset))
                .collect(),
        };
        self.avoid_step(&me);
        // The weather's physics as the server rides it (spec §14 Phase 9,
        // S6): the wind, the air, the road; in a crosswind the shelter
        // behind the others drifts downwind.
        let weather = self.weather.physics_tick();
        self.predictor.set_weather(weather);
        let drift = weather.map(|w| {
            let track: &dyn Track = match self.free.as_ref().and_then(|f| f.own.as_deref()) {
                Some(p) => p,
                None => &self.route,
            };
            let here = ocw_sim::weather::at_rider(&w, track, &me);
            ocw_sim::weather::wake_drift(here.wind, me.speed)
        });
        let drag = match drift {
            // Off the road nobody shares a road with the rider.
            _ if off_road => 1.0,
            None => ocw_sim::drafting::drag_factor((me.distance, me.lateral_offset), others),
            Some(drift) => ocw_sim::drafting::drag_factor_in_wind(
                (me.distance, me.lateral_offset),
                others,
                drift,
            ),
        };
        self.predictor.set_drag_factor(drag);
        self.prev_state = self.predictor.state();
        let power = self.power_w();
        self.predictor.set_collision_mode(self.collisions.mode());
        let (frame, bodies) = self.other_bodies(&self.others_now, &self.flying_others);
        self.predictor.set_others(frame, bodies);
        // This step's inputs, for the replay from an acknowledged step
        // (spec 6.2.1 O3).
        self.record_input((power, self.predictor.controls()));
        let track: &dyn Track = match self.free.as_ref().and_then(|f| f.own.as_deref()) {
            Some(p) => p,
            None => &self.route,
        };
        self.predictor.step(track, power);
        // Road damage under the wheel (spec Phase 8 Q12): the kick, the
        // shake and the sound of a bump.
        self.road_bumps
            .observe(track, &self.prev_state, &self.predictor.state());
        // The climbing next to the distance (spec 3.2).
        self.observe_climbing();
        // The predicted contacts moved the others too (until the next
        // snapshot says where they are).
        for (id, r) in self.predictor.other_responses() {
            if let Some((_, o)) = self.others_now.iter_mut().find(|(o, _)| o == id) {
                o.distance += r.ds;
                o.lateral_offset += r.dd;
                if let Some(v) = r.speed {
                    o.speed = v;
                }
                if let Some(h) = r.heading {
                    o.heading = h;
                }
            }
        }
        // Moved on as the others' guess (6.2.1 R3): at their speed for
        // [`GUESS_S`] after their snapshot, then rolling out to a stand.
        let ease = |age: f64| {
            let u = ((age - ocw_sim::interpolation::GUESS_S) / ocw_sim::interpolation::ROLL_OUT_S)
                .clamp(0.0, 1.0);
            1.0 - 3.0 * u * u + 2.0 * u * u * u
        };
        let (before, after) = (
            ease(self.others_now_age_s),
            ease(self.others_now_age_s + ocw_core::SIM_DT),
        );
        self.others_now_age_s += ocw_core::SIM_DT;
        for (_, o) in &mut self.others_now {
            if after < before {
                o.speed = if before > 0.0 {
                    o.speed * after / before
                } else {
                    0.0
                };
            }
            o.distance += o.speed * ocw_core::SIM_DT;
        }
    }

    /// One step of the own ride's climbing (spec 3.2 *Climbing next to the
    /// distance*): the altitude of the rider's place on the road (as the
    /// ride recording takes it) after the distance ridden; a jump of the
    /// distance (a teleport, leaving the road, a large correction) is no
    /// climbing.
    fn observe_climbing(&mut self) {
        /// The most a step may move the rider (m): 50 m/s and a margin.
        const MAX_STEP_M: f64 = 50.0 * ocw_core::SIM_DT + 5.0;
        let s = self.predictor.state();
        let alt = self
            .track()
            .sample(s.distance)
            .offset_position(s.lateral_offset)[1];
        match self.climbing_at.map(|d| s.distance - d) {
            Some(ds) if (-MAX_STEP_M..=MAX_STEP_M).contains(&ds) => {
                self.climbing.step(alt, ds.max(0.0));
            }
            _ => self.climbing.rebase(alt),
        }
        self.climbing_at = Some(s.distance);
    }

    /// Starts the climbing over (a new ride, a restart).
    fn reset_climbing(&mut self) {
        self.climbing.reset();
        self.climbing_at = None;
    }

    /// The own ride's elevation gain so far (m; spec 3.2 *Climbing next to
    /// the distance*): shown next to the distance ridden.
    pub fn climbing_m(&self) -> f64 {
        self.climbing.gain_m()
    }

    /// The other riders as the prediction's collision bodies (spec §14
    /// Phase 12, 6.1): from their last known road states, in a route's
    /// path frame or – in free ride, on their own paths – the world's
    /// plane. Riders flying in god mode and the Echo rider are not solid
    /// (as on the server), fallen riders are obstacles. Their masses are
    /// not sent: the default profile's (the server's response corrects
    /// the difference).
    fn other_bodies(
        &self,
        states: &[(RiderId, RiderState)],
        flying: &[RiderId],
    ) -> (ocw_sim::collide::Frame, Vec<ocw_sim::collide::Body>) {
        use ocw_sim::collide::{Body, Frame};
        let frame = if self.free.is_some() {
            Frame::World
        } else {
            Frame::Path {
                loop_m: self.route.is_loop().then(|| self.route.length()),
            }
        };
        let own_path = self.free.as_ref().is_none_or(|f| f.own.is_some());
        if !self.predict_rider_contacts || !own_path {
            return (frame, Vec::new());
        }
        let profile = RiderProfile::default();
        let mass = profile.rider_mass_kg + profile.bike_mass_kg;
        let bodies = states
            .iter()
            .filter(|(id, _)| !flying.contains(id) && Some(*id) != self.echo_rider)
            .filter_map(|(id, st)| {
                let (pos, road) = match &self.free {
                    // Off the road: where its place says (spec §14 Phase 13A).
                    Some(_) if self.off_now.contains_key(id) => {
                        let (p, d) = self.off_now[id];
                        let f = ocw_sim::god::forward(p.yaw);
                        let s = st.distance - d;
                        ([p.x + f[0] * s, p.z + f[1] * s], f)
                    }
                    Some(fr) => {
                        let p = fr.others.get(id)?.sample(st.distance);
                        let at = p.offset_position(st.lateral_offset);
                        ([at[0], at[2]], p.direction)
                    }
                    None => ([st.distance, st.lateral_offset], [1.0, 0.0]),
                };
                Some(Body {
                    id: *id,
                    pos,
                    road,
                    heading: st.heading,
                    speed: st.speed,
                    lean: ocw_sim::collide::lean_of(st.speed, st.turn_curvature),
                    mass,
                    fallen: self.collisions.crashed(*id),
                    manual: false,
                    grip: 1.0,
                })
            })
            .collect();
        (frame, bodies)
    }

    /// Whether the own rider's contacts with the others are predicted
    /// (on; off only to measure what the prediction gains, spec §14
    /// Phase 12).
    pub fn set_predict_rider_contacts(&mut self, on: bool) {
        self.predict_rider_contacts = on;
    }

    /// The wind relative to the own rider at client time `now_s` (spec §14
    /// Phase 9, S6: the HUD's arrow; whether it affects the physics or
    /// not; calm in a tunnel). `None` before the welcome.
    pub fn rider_wind(&self, now_s: f64) -> Option<ocw_sim::weather::RelativeWind> {
        self.rider_id?;
        let w = self.weather.physics_now(now_s)?;
        Some(ocw_sim::weather::at_rider(&w, self.track(), &self.predictor.state()).wind)
    }

    /// The weather's load for the trainer in SIM mode (spec §14 Phase 9,
    /// S6, Q5): the headwind along the own rider's travel and the air's
    /// density, while the weather affects the physics.
    pub fn trainer_wind(&self, now_s: f64) -> Option<ocw_sim::trainer::TrainerWind> {
        self.rider_id?;
        if !self.weather.physics_on() {
            return None;
        }
        let w = self.weather.physics_now(now_s)?;
        let here = ocw_sim::weather::at_rider(&w, self.track(), &self.predictor.state());
        Some(ocw_sim::trainer::TrainerWind {
            head_mps: here.wind.head_mps,
            air_density: here.density,
        })
    }

    /// Riders to render at client time `now_s`: the local rider first
    /// (predicted), then the others (interpolated, slightly in the past).
    /// `alpha` (0–1) is how far the frame lies between the last two physics
    /// steps (Bevy's `Time<Fixed>::overstep_fraction`).
    pub fn view(&self, now_s: f64, alpha: f64) -> Vec<RiderView> {
        let mut out = Vec::new();
        self.view_into(now_s, alpha, &mut out);
        out
    }

    /// [`Self::view`] into the last frame's riders `out`: their names' and
    /// parts' memory is used again, so a frame allocates nothing for a
    /// rider who was there before (realism plan O7).
    pub fn view_into(&self, now_s: f64, alpha: f64, out: &mut Vec<RiderView>) {
        self.view_with_terrain(now_s, alpha, out, &self.off_road_tracks(now_s));
    }

    /// The rendered frame already has the interpolated terrain tracks.
    /// A rider on one needs no road path, even for an observer joining now.
    pub(crate) fn view_with_terrain(
        &self,
        now_s: f64,
        alpha: f64,
        out: &mut Vec<RiderView>,
        terrain: &BTreeMap<RiderId, Arc<ocw_world::ground::OffRoadTrack>>,
    ) {
        let mut riders = Refill::new(out);
        let Some(own) = self.rider_id else {
            return;
        };
        let tick_now = self.server_tick_now(now_s);
        // With the own visual offset (spec 6.2.1 O4).
        let own_state = self.own_drawn(
            lerp_state(self.prev_state, self.predictor.state(), alpha),
            now_s,
        );
        let own_path = self.free.as_ref().and_then(|f| f.own.as_deref());
        let own_name = self.names.get(&own).map_or("", |n| &n.0);
        riders.push(own_name, self.rider_parts(own), |name, parts| RiderView {
            id: own,
            name,
            state: own_state,
            power_w: self.power_w(),
            cadence_rpm: self.cadence_rpm(),
            heart_rate_bpm: self.heart_rate_bpm(),
            is_local: true,
            // The own bike and look are known locally.
            bike: self.profile.bike,
            look: Some(self.look),
            parts,
            crash: self.collisions.crash(own, now_s),
            wobble: self.collisions.wobble(own, tick_now)
                + self.leaf_lean(now_s, self.track(), &own_state),
            damage: self.damage.visible(own),
            cue: self.anim_cue(own, true, &own_state, own_path, tick_now),
            // The own rider never sees headphones on itself.
            signs: crate::voice::signs_seen(Some(own), &self.status, own, &self.status, false),
        });
        let others_tick = self.playback.playback_tick(now_s);
        for (id, sampled) in self.others_drawn_list(now_s) {
            let mut state = sampled.state;
            // The visual offset of a correction (6.2.1 R4).
            if let Some(o) = self.others_offset.get(&id) {
                let (along, lateral, heading) = o.at(now_s);
                state.distance += along;
                state.lateral_offset += lateral;
                state.heading += heading;
            }
            if Some(id) == self.echo_hidden {
                continue;
            }
            // The own Echo rider rides beside the own rider (spec 7 *Echo
            // bot*): placed from the predicted rider, not drawn in the past.
            let echo = Some(id) == self.echo_rider;
            if echo && let Some(gap) = self.echo_gap_m {
                state.distance = own_state.distance - gap;
                state.speed = own_state.speed;
            }
            // Only riders on roads need their road frame. A restarted
            // rider waits for the new path at the last place (6.2.1 P4).
            if let Some(fr) = &self.free
                && !terrain.contains_key(&id)
            {
                if !fr.others.contains_key(&id) {
                    continue;
                }
                if fr.awaiting.contains(&id) {
                    match self.sync.held.get(&id) {
                        Some(h) => state = *h,
                        None => continue,
                    }
                }
            }
            let (name, power_w) = self.names.get(&id).map_or(("", 0.0), |n| (&n.0, n.1));
            let (bike, look) = self.looks.get(&id).copied().unwrap_or_default();
            let look = if echo {
                Some(ocw_core::RiderLook::echo())
            } else {
                self.with_character(id, look)
            };
            let path = self
                .free
                .as_ref()
                .and_then(|f| f.others.get(&id))
                .map(|p| &**p);
            let cue = self.anim_cue(id, false, &state, path, others_tick);
            riders.push(name, self.rider_parts(id), |name, parts| RiderView {
                id,
                name,
                state,
                power_w,
                cadence_rpm: None,
                heart_rate_bpm: None,
                is_local: false,
                bike,
                look,
                parts,
                crash: self.collisions.crash(id, now_s),
                damage: self.damage.visible(id),
                // Others are drawn slightly in the past.
                wobble: self.collisions.wobble(id, others_tick)
                    + match path {
                        Some(p) => self.leaf_lean(now_s, p, &state),
                        None if self.free.is_none() => self.leaf_lean(now_s, &self.route, &state),
                        None => 0.0,
                    },
                cue,
                signs: self.statuses.get(&id).map_or_else(Default::default, |st| {
                    let told = self.not_hearing_you.contains(&id);
                    crate::voice::signs_seen(Some(own), &self.status, id, st, told)
                }),
            });
        }
    }

    /// What a rider's animation needs beyond its state (spec §2.6): free
    /// ride's U-turn loop on its path, the finish of an event and its
    /// winner, the metres to the line; at server tick `tick`.
    fn anim_cue(
        &self,
        id: RiderId,
        own: bool,
        state: &RiderState,
        path: Option<&RidePath>,
        tick: f64,
    ) -> ocw_render::AnimCue {
        let mut cue = self.event.anim_cue(id, own, state.distance, tick);
        cue.uturn = path
            .and_then(|p| p.uturn_phase(state.distance))
            .map(|(progress, side)| ocw_render::UTurnCue { progress, side });
        cue
    }

    /// Autodrive avoidance of the own rider (spec §14 Phase 12D, the same
    /// code as the server's): its line and virtual brake from the others'
    /// last known positions; manual riders get no help.
    fn avoid_step(&mut self, me: &RiderState) {
        // Autodrive's offset from the riding line (spec 5.2.1); avoidance
        // works across the road, from the line plus it.
        let line = ocw_sim::ride::line(self.track(), me.distance);
        let base = self.lateral_target.unwrap_or(me.lateral_offset - line);
        if !self.collisions.mode().on() || self.lean.is_some() || self.wild {
            self.predictor.set_speed_cap(None);
            if self.lean.is_none() && self.avoid.pass_m.take().is_some() {
                self.predictor.set_lateral_target(base);
            }
            return;
        }
        let loop_m = (self.free.is_none() && self.route.is_loop()).then(|| self.route.length());
        let own_path = self
            .free
            .as_ref()
            .and_then(|f| f.own.as_ref().map(|o| (f, o)));
        let mut others = Vec::new();
        for (id, o) in &self.others_now {
            let mine = match own_path {
                Some((fr, own)) => {
                    let Some(p) = fr.others.get(id) else { continue };
                    let Some((e, f, off)) = p.locate(o.distance) else {
                        continue;
                    };
                    let Some(m) = own.distance_of(e, f, off, me.distance) else {
                        continue;
                    };
                    m
                }
                None => o.distance,
            };
            let mut ahead = mine - me.distance;
            if let Some(l) = loop_m {
                ahead -= l * (ahead / l).round();
            }
            if ahead.abs() > 80.0 {
                continue;
            }
            others.push(if self.collisions.crashed(*id) {
                ocw_sim::avoid::Other::fallen(ahead, o.lateral_offset)
            } else {
                ocw_sim::avoid::Other::rider(ahead, o.lateral_offset, o.lateral_offset, o.speed)
            });
        }
        let left = self.free.as_ref().is_some_and(|f| f.net.keep_left);
        let plan = ocw_sim::avoid::plan(
            &ocw_sim::avoid::Me {
                lateral_m: me.lateral_offset,
                speed: me.speed,
                lane_m: line + base,
                limit: ocw_sim::physics::road_limit(self.track(), me.distance),
                road_width_m: self.track().road_span_at(me.distance).width(),
                grip: ocw_sim::weather::grip(self.predictor.weather(), self.track(), me),
                gap: ocw_sim::avoid::GapAhead::on(self.track(), me.distance),
            },
            &others,
            ocw_sim::avoid::overtake_left(left),
            &mut self.avoid,
        );
        self.predictor.set_lateral_target(plan.target_m - line);
        self.predictor.set_speed_cap(plan.speed_cap);
    }

    /// The collision model in force (spec §14 Phase 12A, from the server).
    pub fn collision_mode(&self) -> ocw_sim::collide::Mode {
        self.collisions.mode()
    }

    /// Chaotic bots on (Phase 12 Q3, from the server).
    pub fn chaotic_bots(&self) -> bool {
        self.collisions.chaotic_bots()
    }

    /// Whether this rider may change the collision rules (the server
    /// checks again).
    pub fn may_change_rules(&self) -> bool {
        self.collisions
            .access()
            .is_none_or(|a| a.allows(self.rider_id, self.clock_info.and_then(|c| c.host)))
    }

    /// The road vehicles near the rider (spec 14 Phase 18, 18E T5).
    pub fn vehicles(&self) -> &crate::vehicles::ClientVehicles {
        &self.vehicles
    }

    /// Whether this client keeps road vehicles (the browser: no, Q9 (b)).
    pub fn set_road_vehicles_shown(&mut self, on: bool) {
        self.vehicles.set_shown(on);
    }

    /// The road vehicles for the renderer at client time `now_s`
    /// (extrapolated on the server's clock, corrections blended).
    pub fn vehicles_view(&self, now_s: f64) -> Vec<ocw_render::traffic::VehicleView> {
        if self.last_snapshot_at.is_none() {
            return Vec::new();
        }
        self.vehicles.view(self.server_tick_now(now_s), now_s)
    }

    /// The parked cars follow the road traffic (spec 18B): on while the
    /// session's road traffic is on in a free ride on a world with
    /// traffic data, and this client shows road vehicles; the prediction
    /// collides with them as the server does.
    fn sync_parked(&mut self) {
        let net = self
            .free
            .as_ref()
            .map(|f| f.net.clone())
            .filter(|_| self.vehicles.shown() && self.traffic.road().level.is_on());
        match net {
            Some(net) => {
                if self
                    .parked
                    .as_ref()
                    .is_none_or(|p| !Arc::ptr_eq(p.network(), &net))
                {
                    // Road blocks came or went (spec 4.7.5): the cars
                    // stand where they stood.
                    let grown = self
                        .parked
                        .as_ref()
                        .filter(|p| p.network().fingerprint() == net.fingerprint())
                        .map(|p| {
                            let changed = net.changed_edges(p.network());
                            p.regrown(net.clone(), &changed)
                        });
                    self.parked = grown
                        .unwrap_or_else(|| ocw_sim::traffic::parked::ParkedCars::new(net))
                        .map(Arc::new);
                    self.predictor.set_parked_cars(self.parked.clone());
                }
            }
            None => {
                if self.parked.take().is_some() {
                    self.predictor.set_parked_cars(None);
                }
            }
        }
    }

    /// The parked cars within [`PARKED_VIEW_M`] of `centre` (x, z) for the
    /// renderer (spec 18B).
    pub fn parked_view(&self, centre: [f64; 2]) -> Vec<ocw_render::traffic::VehicleView> {
        let Some(p) = &self.parked else {
            return Vec::new();
        };
        p.near_drawn(centre, PARKED_VIEW_M, PARKED_NEW_SPOTS)
            .into_iter()
            .map(|c| ocw_render::traffic::VehicleView {
                id: c.id,
                class: c.class,
                look: c.look,
                pos: c.pos,
                heading: c.heading,
                lateral: c.lateral,
                lane: 0,
                speed: 0.0,
                braking: false,
                indicator: ocw_render::traffic::Indicator::Off,
                line: 0,
                doors: false,
                parked: true,
                stand: Some(c.stand),
                road: None,
            })
            .collect()
    }

    /// The free ride's road network (`None` on a route).
    pub fn free_network(&self) -> Option<&Arc<RoadNetwork>> {
        self.free.as_ref().map(|f| &f.net)
    }

    /// The roads the free ride's paths are on (own, others', jumps', the
    /// locked exit): a lean ride never drops their blocks (spec 4.7.5 E2).
    pub fn edges_in_use(&self) -> std::collections::BTreeSet<usize> {
        let Some(fr) = &self.free else {
            return Default::default();
        };
        let mut out: std::collections::BTreeSet<usize> = fr
            .own
            .iter()
            .chain(fr.others.values())
            .chain(fr.jumps.values())
            .flat_map(|p| p.edges())
            .collect();
        if let Some((j, _, exit)) = &fr.locked
            && let Some(x) = j.exits.get(*exit)
        {
            out.insert(x.edge);
        }
        if let Some(c) = &fr.choice {
            out.insert(c.edge);
        }
        out
    }

    /// The free ride's road network replaced by `net`, a part of the same
    /// grid zone's graph that grew by appending or dropped blocks behind
    /// the rider (the next graph blocks of a lean grid ride, spec 4.7.4
    /// *The browser's lean grid ride*; 4.7.5 E2: a dropped road's slot
    /// stays as a tombstone): every edge and vertex index stays, so the
    /// paths ride on unchanged. `false` (nothing changed) without a free
    /// ride, for a network of another graph or a smaller one, or when a
    /// road a path is on is not there any more.
    pub fn grow_network(&mut self, net: Arc<RoadNetwork>) -> bool {
        let in_use = self.edges_in_use();
        let Some(fr) = &mut self.free else {
            return false;
        };
        let (old, new) = (fr.net.graph(), net.graph());
        if net.fingerprint() != fr.net.fingerprint()
            || new.edges.len() < old.edges.len()
            || new.vertices.len() < old.vertices.len()
            || !net.keeps_edges(&fr.net, in_use)
        {
            return false;
        }
        let re = |p: &Arc<RidePath>| Arc::new(p.rebased(net.clone()));
        fr.own = fr.own.as_ref().map(re);
        for p in fr.others.values_mut() {
            *p = re(p);
        }
        for p in fr.jumps.values_mut() {
            *p = re(p);
        }
        fr.net = net.clone();
        let plan = fr.waits_for.as_ref().and_then(|r| r.resolve(&net).ok());
        self.vehicles.grow(&net);
        if let Some(plan) = plan {
            self.ride_served_plan(plan, false);
        }
        true
    }

    /// The parked cars in force (tests: the server's are the same).
    pub fn parked_cars(&self) -> Option<&Arc<ocw_sim::traffic::parked::ParkedCars>> {
        self.parked.as_ref()
    }

    /// What the vehicles did to the rider lately (spec 18E T7): honks only
    /// where the session's drivers honk (mostly polite, some realism,
    /// lunatics; Q8).
    pub fn vehicle_cues(&self, now_s: f64) -> Vec<ocw_render::traffic::VehicleCue> {
        let honks = self.traffic.road().honks();
        self.vehicles
            .cues(now_s)
            .into_iter()
            .filter(|c| honks || c.kind != ocw_render::traffic::VehicleCueKind::Honk)
            .collect()
    }

    /// The live aircraft as the server sent them (spec 18E T10).
    pub fn live_air(&self) -> &crate::live_air::LiveAirClient {
        &self.live_air
    }

    /// The `LiveAirWish` to send for the rider's *Aircraft: live*, when it
    /// changed or the session is new (spec 18E T10).
    pub fn live_air_wish(&mut self, wanted: bool) -> Option<Vec<u8>> {
        self.rider_id?;
        self.live_air.wish_message(wanted)
    }

    /// The live road events as the server sent them (spec 18E T13).
    pub fn live_road(&self) -> &crate::live_road::LiveRoadClient {
        &self.live_road
    }

    /// The `LiveRoadWish` to send for the rider's *Live traffic data*,
    /// when it changed or the session is new (spec 18E T13).
    pub fn live_road_wish(&mut self, wanted: bool) -> Option<Vec<u8>> {
        self.rider_id?;
        self.live_road.wish_message(wanted)
    }

    /// The live closures the server sent for this client's road graph.
    fn live_closures(&self) -> Vec<ocw_sim::traffic::live::EdgeEvent> {
        let Some(fr) = &self.free else {
            return Vec::new();
        };
        self.live_road
            .events_on(&fr.net)
            .into_iter()
            .map(|(e, _)| e)
            .filter(|e| e.kind == ocw_sim::traffic::live::LiveKind::Closed)
            .collect()
    }

    /// Puts the gaps of the "Road closed" barriers of the closures in force
    /// on the own road graph (spec 18D / 18L): the prediction's riding
    /// line goes through them as the server's does.
    fn sync_closure_gates(&mut self) {
        let events = self.live_closures();
        if let Some(fr) = &self.free {
            fr.net
                .set_closure_gates(ocw_sim::traffic::live::closure_gates(&fr.net, &events));
        }
    }

    /// The "Road closed" barriers at the ends of the live closures within
    /// [`CLOSURE_SIGN_VIEW_M`] of `centre` (x, z), for the renderer (spec
    /// 18D, 18L): on the carriageway where traffic would enter a closed
    /// direction, with the gap in the middle the riders' line goes
    /// through; none on a route without a road graph or without closures.
    pub fn closure_signs_view(
        &self,
        centre: [f64; 2],
    ) -> Vec<ocw_render::traffic::signs::ClosureSignView> {
        let Some(fr) = &self.free else {
            return Vec::new();
        };
        let events = self.live_closures();
        if events.is_empty() {
            return Vec::new();
        }
        let r2 = CLOSURE_SIGN_VIEW_M * CLOSURE_SIGN_VIEW_M;
        ocw_sim::traffic::live::closure_signs(&fr.net, &events)
            .into_iter()
            .filter(|s| (s.centre[0] - centre[0]).powi(2) + (s.centre[2] - centre[1]).powi(2) <= r2)
            .map(|s| ocw_render::traffic::signs::ClosureSignView {
                pos: s.centre,
                facing: s.facing,
                boards: s.boards.map(|b| b.map(|(a, b)| (a as f32, b as f32))),
                post: s.post as f32,
            })
            .collect()
    }

    /// The session's traffic as the server sent it (spec 14 Phase 18).
    pub fn traffic(&self) -> &crate::traffic::TrafficClient {
        &self.traffic
    }

    /// The session's host as the clock last said (`None`: not told).
    pub fn host_rider(&self) -> Option<RiderId> {
        self.clock_info.and_then(|c| c.host)
    }

    /// Whether this rider may change the road traffic (the server checks
    /// again).
    pub fn may_change_traffic(&self) -> bool {
        self.traffic.may_change(self.rider_id, self.host_rider())
    }

    /// The road-traffic request (`traffic road …`, `traffic manners …`).
    pub fn traffic_message(
        road: Option<ocw_core::traffic::RoadTraffic>,
        manners: Option<ocw_core::traffic::DriverManners>,
    ) -> Vec<u8> {
        encode(&ocw_protocol::traffic::traffic_request(road, manners))
    }

    /// The rules request (`ride.collisions`, `ride.chaotic_bots`).
    pub fn rules_message(collisions: Option<bool>, chaotic_bots: Option<bool>) -> Vec<u8> {
        encode(&ocw_protocol::rules_request(collisions, chaotic_bots, None))
    }

    /// `ride.damage` for the server (spec §14 Phase 12A, 12E).
    pub fn damage_rules_message(on: bool) -> Vec<u8> {
        encode(&ocw_protocol::rules_request(None, None, Some(on)))
    }

    /// Mend a puncture now (spec §14 Phase 12E; key R while riding with a
    /// flat, console `ride.repair`).
    pub fn repair_message() -> Vec<u8> {
        encode(&ocw_protocol::damage_request(true))
    }

    /// `dev.damage TARGET [PERCENT]` (local servers only).
    pub fn stage_damage_message(target: &str, condition: f64) -> Vec<u8> {
        encode(&ocw_protocol::stage_damage(target, condition))
    }

    /// The damage state of the client (every rider's, the switch).
    pub fn damage_state(&self) -> &crate::damage::DamageClient {
        &self.damage
    }

    /// Damage in force (the server says).
    pub fn damage_on(&self) -> bool {
        self.damage.on()
    }

    /// The own rider's damage as the server sent it last.
    pub fn own_damage(&self) -> Option<&ocw_sim::damage::Damage> {
        self.damage.damage(self.rider_id?)
    }

    /// Stopped by the road (a repair, a medical stop, a spare bike): SIM
    /// flat, like down after a crash.
    pub fn damage_held(&self) -> bool {
        self.damage.held(self.rider_id)
    }

    /// The HUD's damage widget at client time `now_s` (spec §14 Phase 12F).
    pub fn damage_widget(&self, now_s: f64) -> Option<ocw_render::damage_hud::DamageWidgetView> {
        self.damage.widget(self.rider_id, now_s)
    }

    /// The HUD's damage line ("Medical stop: 42 s", "Puncture: …").
    pub fn damage_notice(&self) -> Option<String> {
        self.damage.notice(self.rider_id)
    }

    /// A staged contact (`dev.bump` / `dev.crash`, local servers only).
    pub fn stage_message(crash: bool) -> Vec<u8> {
        encode(&ocw_protocol::stage_contact(crash))
    }

    /// `dev.tree` for the local server (spec §14 Phase 12 K3).
    pub fn stage_tree_message() -> Vec<u8> {
        encode(&ocw_protocol::stage_tree())
    }

    /// `dev.house` for the local server: ride at a house wall.
    pub fn stage_house_message() -> Vec<u8> {
        encode(&ocw_protocol::stage_house())
    }

    /// `dev.lamp` for the local server: ride at a street lamp's pole.
    pub fn stage_lamp_message() -> Vec<u8> {
        encode(&ocw_protocol::stage_lamp())
    }

    /// The own rider's crash at client time `now_s`, if down.
    pub fn own_crash(&self, now_s: f64) -> Option<ocw_sim::collide::CrashView> {
        self.collisions.crash(self.rider_id?, now_s)
    }

    /// The HUD's crash line ("Crash! ... back on the bike in 3.2 s").
    pub fn crash_notice(&self, now_s: f64) -> Option<String> {
        self.collisions.notice(self.rider_id, now_s)
    }

    /// The crash feed of the last seconds ("R. Rider crashed at km 12.4").
    pub fn crash_feed(&self, now_s: f64) -> Vec<String> {
        self.collisions.feed(now_s)
    }

    /// The collision state (bumps and crashes of every rider, for sounds).
    pub fn collision_state(&self) -> &crate::collisions::CollisionClient {
        &self.collisions
    }

    /// The proximity cue setting (`ride.proximity_cue`, off by default).
    pub fn set_proximity_cue(&mut self, on: bool) {
        self.proximity_cue = on;
    }

    pub fn proximity_cue_on(&self) -> bool {
        self.proximity_cue
    }

    /// The proximity cue now (12D): the side of a rider close beside (-1
    /// left, +1 right) or 0 in front; `None` when nobody is close, the cue
    /// is off or there are no collisions.
    pub fn proximity(&self) -> Option<i32> {
        if !self.proximity_cue || !self.collisions.mode().on() || !self.aids_allowed() {
            return None;
        }
        crate::collisions::proximity(
            self.others_near()
                .into_iter()
                .filter(|o| !o.fallen)
                .map(|o| (o.ahead_m, o.right_m)),
        )
    }

    /// The proximity arrow (12D, with the proximity cue): the direction to
    /// a rider close beside, in front or behind (rad: 0 ahead, positive to
    /// the right).
    pub fn proximity_arrow(&self) -> Option<f32> {
        if !self.proximity_cue
            || !self.collisions.mode().on()
            || self.own_down()
            || !self.aids_allowed()
        {
            return None;
        }
        crate::aids::proximity_direction(&self.others_near()).map(|a| a as f32)
    }

    /// The proximity cue's arrow for a vehicle closing in from behind
    /// (spec 18B, 18E T7; with the proximity cue on, collisions on or
    /// off): pointing back while it is under [`VEHICLE_BEHIND_S`] away.
    pub fn vehicle_behind_arrow(&self, now_s: f64) -> Option<f32> {
        if !self.proximity_cue || self.own_down() || !self.aids_allowed() {
            return None;
        }
        self.vehicles
            .cues(now_s)
            .iter()
            .rev()
            .find_map(|c| match c.kind {
                ocw_render::traffic::VehicleCueKind::Approaching { seconds }
                    if now_s - c.at_s <= seconds.min(VEHICLE_BEHIND_S) =>
                {
                    Some(std::f32::consts::PI)
                }
                _ => None,
            })
    }

    /// The "last moment" warning setting (`ride.hit_warning`, on by
    /// default; spec §14 Phase 12D).
    pub fn set_hit_warning(&mut self, on: bool) {
        self.hit_warning = on;
    }

    pub fn hit_warning_on(&self) -> bool {
        self.hit_warning
    }

    /// The "last moment" warning now (12D): a predicted hit within a
    /// second, or the tyres sliding on a wet road; `None` with the
    /// setting off, collisions off, while down or flying.
    pub fn hit_warning(&self) -> Option<ocw_render::HitWarningView> {
        if !self.hit_warning
            || !self.collisions.mode().on()
            || self.own_down()
            || self.god.active()
            || !self.aids_allowed()
        {
            return None;
        }
        let me = self.predictor.state();
        crate::aids::hit_warning(
            crate::aids::Me {
                speed: me.speed,
                heading: me.heading,
            },
            &self.others_near(),
            self.predictor.slip(),
        )
    }

    /// Whether the riding aids may be shown (spec §14 Phase 12 K6): not
    /// while the own rider rides in an event whose organiser does not allow
    /// them (a race by default) – until the own finish or DNF.
    pub fn aids_allowed(&self) -> bool {
        let Some(info) = self.event.info() else {
            return true;
        };
        if info.aids || info.phase == ocw_sim::EventPhase::Finished {
            return true;
        }
        !self.rider_id.is_some_and(|id| {
            info.standings
                .iter()
                .any(|s| s.id == id && s.finish_s.is_none() && !s.dnf)
        })
    }

    /// Whether the own rider was down in the last snapshot.
    fn own_down(&self) -> bool {
        self.rider_id.is_some_and(|id| self.collisions.crashed(id))
    }

    /// The other riders near the own rider in its path frame (metres ahead
    /// along its path, metres to the right; within 80 m): on a route by
    /// the distance (a loop wraps), in free ride where the own path passes
    /// them. Riders flying in unicorn mode are left out.
    pub fn others_near(&self) -> Vec<crate::aids::Near> {
        let me = self.predictor.state();
        let loop_m = (self.free.is_none() && self.route.is_loop()).then(|| self.route.length());
        let own_path = self
            .free
            .as_ref()
            .and_then(|f| f.own.as_ref().map(|o| (f, o)));
        let mut out = Vec::new();
        for (id, o) in &self.others_now {
            if self.god_others.0.contains_key(id) {
                continue;
            }
            let mine = match own_path {
                Some((fr, own)) => {
                    let Some(p) = fr.others.get(id) else { continue };
                    let Some((e, f, off)) = p.locate(o.distance) else {
                        continue;
                    };
                    let Some(m) = own.distance_of(e, f, off, me.distance) else {
                        continue;
                    };
                    m
                }
                None if self.free.is_some() => continue,
                None => o.distance,
            };
            let mut ahead = mine - me.distance;
            if let Some(l) = loop_m {
                ahead -= l * (ahead / l).round();
            }
            if ahead.abs() > 80.0 {
                continue;
            }
            out.push(crate::aids::Near {
                ahead_m: ahead,
                right_m: o.lateral_offset - me.lateral_offset,
                speed: o.speed,
                heading: o.heading,
                fallen: self.collisions.crashed(*id),
            });
        }
        out
    }

    /// The chase camera's reaction (spec §14 Phase 12C) at client time
    /// `now_s`: the shake after the own rider's crash or a hard bump
    /// (`shake` off: motion comfort) and the wider orbit while down.
    pub fn camera_fx(&self, now_s: f64, shake: bool) -> ocw_render::CameraFx {
        let Some(id) = self.rider_id else {
            return ocw_render::CameraFx::default();
        };
        let crash = self.collisions.crash(id, now_s);
        let tick = self.server_tick_now(now_s);
        let bump = self.collisions.bump(id);
        let mut fx = crate::camera_fx::camera_fx(
            crash.as_ref(),
            bump.as_ref()
                .map(|b| (b, (tick - b.tick as f64) * ocw_core::SIM_DT)),
            shake,
        );
        // A bump over road damage (spec Phase 8 Q12): a small shake.
        if let Some(seen) = self.road_bumps.last()
            && shake
            && crash.is_none()
        {
            crate::camera_fx::add_shake(&mut fx, seen.age_s(now_s), seen.shake_strength());
        }
        fx
    }

    /// The own rider's bumps over road damage (spec Phase 8 Q12).
    pub fn road_bumps(&self) -> &crate::road_bumps::RoadBumps {
        &self.road_bumps
    }

    /// The game time now (s): the server's tick time (tick / 50), estimated
    /// from the last snapshot – the time base every client shares (the
    /// ride photographer's shots, spec §2.11); `None` before the first
    /// snapshot (the welcome comes first: a 0 there would start the
    /// photographer's ride at the session's start).
    pub fn server_time_s(&self, now_s: f64) -> Option<f64> {
        self.last_snapshot_at?;
        Some(self.server_tick_now(now_s) * ocw_core::SIM_DT)
    }

    /// The game time the other riders are drawn at (s): slightly in the
    /// past, as their interpolated places; their photographers are drawn
    /// at it too.
    pub fn photo_time_s(&self, now_s: f64) -> Option<f64> {
        self.server_time_s(now_s)?;
        Some(self.playback.playback_s(now_s))
    }

    /// The server tick the other riders are drawn at, at client time
    /// `now_s` (spec 6.2.1: the measures compare it with the truth).
    pub fn others_playback_tick(&self, now_s: f64) -> f64 {
        self.playback.playback_tick(now_s)
    }

    /// How far in the past the other riders are drawn (s; 6.2.1 R2).
    pub fn others_delay_s(&self, now_s: f64) -> f64 {
        self.playback.delay_s(now_s)
    }

    /// The server tick rider `id` is drawn at (the playback tick, moved
    /// towards the present when near, 6.2.1 Q3).
    pub fn other_drawn_tick(&self, id: RiderId, now_s: f64) -> Option<f64> {
        let p = self.playback.playback_tick(now_s);
        // Only a rider that is drawn.
        self.others.sample_one(id, p, &|id| self.guess(id))?;
        let ahead = self.playback.delay_s(now_s).max(0.0) / ocw_core::SIM_DT;
        Some(p + self.weight_at(id, now_s) * ahead)
    }

    /// The delay the playback steers towards (s; 6.2.1 R2).
    pub fn others_target_delay_s(&self) -> f64 {
        self.playback.target_s()
    }

    /// The other riders without data for 2 s (6.2.1 R3): drawn standing,
    /// *no data* in the rider list.
    pub fn others_without_data(&self, now_s: f64) -> Vec<RiderId> {
        self.others_at(self.playback.playback_tick(now_s))
            .into_iter()
            .filter(|(_, s)| s.no_data())
            .map(|(id, _)| id)
            .collect()
    }

    /// The longest any other rider is guessed beyond its data now (s;
    /// 6.2.1 R3; 0 when all are interpolated).
    pub fn others_guessed_s(&self, now_s: f64) -> f64 {
        self.others_drawn(now_s)
            .values()
            .map(|s| s.guessed_s)
            .fold(0.0, f64::max)
    }

    /// The same at the client's time as last seen (the rider list, which
    /// has no time of its own).
    pub fn others_without_data_now(&self) -> Vec<RiderId> {
        self.others_without_data(self.clock_s)
    }

    /// The other riders' photographer shots (spec §2.11).
    pub fn remote_shots(&self) -> &crate::photographer::RemoteShots {
        &self.photos
    }

    /// Forgets the other riders' shots that are long over.
    pub fn prune_shots(&mut self, now_s: f64) {
        if let Some(t) = self.photo_time_s(now_s) {
            self.photos.prune(t);
        }
    }

    /// The message announcing or updating the own photographer's shot.
    pub fn photo_message(shot: &ocw_world::photo_share::SharedShot) -> Vec<u8> {
        ocw_protocol::encode(&ocw_protocol::photo_message(shot))
    }

    /// The server tick now, estimated from the last snapshot.
    fn server_tick_now(&self, now_s: f64) -> f64 {
        self.last_snapshot_at
            .map_or(0.0, |(t, at)| crate::event::estimate_tick(t, at, now_s))
    }

    /// The event's HUD view at client time `now_s` (spec §2.3).
    pub fn event_view(&self, now_s: f64) -> Option<ocw_render::EventView> {
        let others: Vec<f64> = self.others_now.iter().map(|(_, s)| s.distance).collect();
        let mut v = self.event.view_for_ride(
            now_s,
            self.server_tick_now(now_s),
            self.rider_id,
            self.predictor.state().distance,
            &others,
            !self.guidance_suspended(),
        )?;
        if let Some(reason) = self.wild_denial() {
            v.lines.push(reason.to_owned());
        }
        // The event's feed (spec §14 Phase 12C): "R. Rider crashed at km 12.4".
        v.lines.extend(self.collisions.feed(now_s));
        // Damage dots and crashes in the results (spec §14 Phase 12F).
        if let Some(res) = &mut v.results {
            let conditions = self.event.info().map(|i| &i.conditions);
            for row in &mut res.rows {
                let id = RiderId(row.rider);
                row.damage = self.damage.dot(id);
                row.crashes = conditions
                    .and_then(|c| c.iter().find(|(r, ..)| *r == id).map(|(_, n, ..)| *n))
                    .or_else(|| self.damage.damage(id).map(|d| d.crashes))
                    .unwrap_or(0);
            }
        }
        Some(v)
    }

    /// The own rider's part of the event, for the FIT laps
    /// ([`EventClient::lap_segment`]).
    pub fn event_lap_segment(&self) -> Option<(u32, u32)> {
        if self.guidance_suspended() {
            return None;
        }
        self.event.lap_segment(self.rider_id)
    }

    /// The current event as the server last sent it.
    pub fn event_info(&self) -> Option<&ocw_protocol::EventInfo> {
        self.event.info()
    }

    /// Whether the own rider is an entrant of a running event (spec §14
    /// Phase 4, 4N Q15: the name is frozen then).
    pub fn in_running_event(&self) -> bool {
        self.event_info().is_some_and(|i| {
            i.phase == ocw_sim::EventPhase::Running
                && i.standings.iter().any(|s| Some(s.id) == self.rider_id)
        })
    }

    /// The time trial's ghost at client time `now_s`, beside the rider's
    /// line (it is not on the server, so nobody drafts it).
    pub fn ghost_state(&self, now_s: f64) -> Option<RiderState> {
        if self.guidance_suspended() {
            return None;
        }
        let tick = self.server_tick_now(now_s);
        let d = self.event.ghost_distance(tick, self.rider_id)?;
        let half = 0.25 / ocw_core::SIM_DT;
        let speed = match (
            self.event.ghost_distance(tick - half, self.rider_id),
            self.event.ghost_distance(tick + half, self.rider_id),
        ) {
            (Some(a), Some(b)) => (b - a) / 0.5,
            _ => 0.0,
        };
        Some(RiderState {
            distance: d,
            speed,
            lateral_offset: GHOST_LATERAL_M,
            ..Default::default()
        })
    }

    /// The time trial's ghost to load, if not loaded yet.
    pub fn wants_ghost(&self) -> Option<GhostKey> {
        if self.guidance_suspended() {
            return None;
        }
        self.event.wants_ghost()
    }

    pub fn set_ghost(&mut self, key: GhostKey, ghost: Option<ocw_sim::GhostTrace>) {
        self.event.set_ghost(key, ghost);
    }

    /// A finished time trial's effort, to keep if it is the best.
    pub fn take_finished_trace(&mut self) -> Option<(GhostKey, ocw_sim::GhostTrace)> {
        self.event.take_finished_trace()
    }

    pub fn set_ghost_outcome(&mut self, outcome: GhostOutcome) {
        self.event.set_outcome(outcome);
    }

    /// Whether the results panel is up.
    pub fn results_showing(&self, now_s: f64) -> bool {
        self.event.results_showing(now_s)
    }

    /// Closes the results panel (Esc / A); false if none was up.
    pub fn dismiss_results(&mut self, now_s: f64) -> bool {
        self.event.dismiss_results(now_s)
    }

    /// Whether the results panel takes the input at `now_s` (up, or closed
    /// in this very frame: the key that closed it does nothing else).
    pub fn results_input(&self, now_s: f64) -> bool {
        self.event.results_input(now_s)
    }

    /// The request to start an event (the local server decides, spec §2.3).
    pub fn event_start_message(spec: &ocw_sim::EventSpec, bots: Option<u32>) -> Vec<u8> {
        encode(&client_message(C::Event(v1::EventRequest {
            req: Some(v1::event_request::Req::Start(ocw_protocol::event_start(
                spec, bots,
            ))),
        })))
    }

    /// The request to start an event with the organiser's race mode
    /// (`None`: by its kind – Profile for races and group rides, Open for
    /// time trials; spec §14 Phase 4, 4G).
    pub fn event_start_message_with(
        spec: &ocw_sim::EventSpec,
        bots: Option<u32>,
        physics: Option<ocw_sim::PhysicsMode>,
    ) -> Vec<u8> {
        Self::event_start_message_weather(spec, bots, physics, None)
    }

    /// An event start with the organiser's weather (spec §14 Phase 9, S5:
    /// `event … --weather PRESET|custom …|auto SEED`).
    pub fn event_start_message_weather(
        spec: &ocw_sim::EventSpec,
        bots: Option<u32>,
        physics: Option<ocw_sim::PhysicsMode>,
        weather: Option<&ocw_weather::machine::EventWeather>,
    ) -> Vec<u8> {
        Self::event_start_message_rules(spec, bots, physics, weather, None, None)
    }

    /// An event start with the organiser's weather, damage rules (spec
    /// §14 Phase 12E, 12G: `event … --damage on|off --dnf-injured
    /// --neutral-service`) and weather-physics rule (spec §14 Phase 9,
    /// S6, Q4: `event … --weather-physics on`; `None`: off, the default).
    pub fn event_start_message_rules(
        spec: &ocw_sim::EventSpec,
        bots: Option<u32>,
        physics: Option<ocw_sim::PhysicsMode>,
        weather: Option<&ocw_weather::machine::EventWeather>,
        damage: Option<ocw_sim::damage::Rules>,
        weather_physics: Option<bool>,
    ) -> Vec<u8> {
        let rules = ocw_sim::event::Rules {
            physics,
            weather_physics,
            damage,
            ..Default::default()
        };
        Self::event_start_message_organiser(spec, bots, weather, &rules)
    }

    /// An event start with all the organiser's rules (spec §14 Phase 12
    /// K6: `event … --collisions --damage --aids --chaotic-bots
    /// --time-limit --neutral-service --service-s`, the Organiser rules
    /// page) and the organiser's weather.
    pub fn event_start_message_organiser(
        spec: &ocw_sim::EventSpec,
        bots: Option<u32>,
        weather: Option<&ocw_weather::machine::EventWeather>,
        rules: &ocw_sim::event::Rules,
    ) -> Vec<u8> {
        Self::event_start_message_with_traffic(spec, bots, weather, rules, None)
    }

    /// [`ClientCore::event_start_message_organiser`] with the organiser's
    /// road traffic (spec 14 Phase 18, Q2; `None`: no road traffic).
    pub fn event_start_message_with_traffic(
        spec: &ocw_sim::EventSpec,
        bots: Option<u32>,
        weather: Option<&ocw_weather::machine::EventWeather>,
        rules: &ocw_sim::event::Rules,
        traffic: Option<ocw_core::traffic::RoadRules>,
    ) -> Vec<u8> {
        let start = ocw_protocol::traffic::with_event_traffic(
            ocw_protocol::with_event_rules(ocw_protocol::event_start(spec, bots), rules),
            traffic,
        );
        encode(&client_message(C::Event(v1::EventRequest {
            req: Some(v1::event_request::Req::Start(v1::EventStart {
                weather: weather.map(ocw_protocol::event_weather_to_wire),
                ..start
            })),
        })))
    }

    /// `dev.bot_bike` (spec §14 Phase 4, W3; local servers): a bot's
    /// bike and parts, steady power, lane and name.
    pub fn bot_bike_message(bike: v1::BotBike) -> Vec<u8> {
        encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::BotBike(bike)),
        })))
    }

    /// `dev.bot_status` (spec §2.6; local servers): the status signs of
    /// bot `rider_id` (0: every bot).
    pub fn bot_status_message(rider_id: u32, status: v1::RiderStatus) -> Vec<u8> {
        encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::BotStatus(v1::BotStatus {
                rider_id,
                status: Some(status),
            })),
        })))
    }

    /// The request to cancel the current event.
    pub fn event_cancel_message() -> Vec<u8> {
        encode(&client_message(C::Event(v1::EventRequest {
            req: Some(v1::event_request::Req::Cancel(true)),
        })))
    }

    pub fn route(&self) -> &Route {
        &self.route
    }
    /// The server issues voice tokens (spec §7); false before the welcome.
    pub fn voice_offered(&self) -> bool {
        self.voice_offered
    }

    /// Riders of connected clients in the session, the own one included
    /// (0 before the first snapshot or from an old server).
    pub fn human_riders(&self) -> u32 {
        self.human_riders
    }

    /// A voice token request for the server.
    pub fn voice_request_message(req: v1::VoiceTokenRequest) -> Vec<u8> {
        encode(&client_message(C::Voice(req)))
    }

    /// The own voice blocks for the server (spec §7.1.7 Q9): every
    /// blocked account and the names blocked on this server.
    pub fn voice_blocks_message(account_ids: Vec<String>, names: Vec<String>) -> Vec<u8> {
        encode(&client_message(C::VoiceBlocks(v1::VoiceBlocks {
            account_ids,
            names,
        })))
    }

    /// The own voice audience for the server (spec §7.1.7 Q8, §7.1.3):
    /// *Who hears me*, *Voice room* and the selected riders.
    pub fn voice_audience_message(a: v1::VoiceAudience) -> Vec<u8> {
        encode(&client_message(C::VoiceAudience(a)))
    }

    /// The server this client rides on, for the voice choices remembered
    /// by name (`ocw_voice::riders::server_scope` of the address joined;
    /// `local` for the app's own servers).
    pub fn set_server_scope(&mut self, spec: &str) {
        self.server_scope = ocw_voice::riders::server_scope(spec);
    }

    pub fn server_scope(&self) -> &str {
        &self.server_scope
    }

    /// The other riders' names and signed-in accounts (from the
    /// snapshots): the keys of the voice choices.
    pub fn rider_identities(&self) -> (BTreeMap<RiderId, String>, BTreeMap<RiderId, String>) {
        let names = self
            .names
            .iter()
            .map(|(id, (n, _))| (*id, n.clone()))
            .collect();
        (names, self.accounts.clone())
    }

    /// The riders the server keeps apart from this one in voice (a block
    /// in either direction, spec §7.1.7 Q9).
    pub fn voice_apart(&self) -> &std::collections::BTreeSet<RiderId> {
        &self.voice_apart
    }

    /// The other riders' status signs as received (tests: no list of whom
    /// a rider does not hear arrives, spec §7.1.7 Q17).
    #[cfg(test)]
    pub(crate) fn statuses_for_test(
        &self,
    ) -> impl Iterator<Item = (&RiderId, &v1::RiderStatus)> + '_ {
        self.statuses.iter()
    }

    /// The riders the server says cannot hear this one (spec §7.1.7 Q17):
    /// the headphones this rider sees.
    pub fn not_hearing_you(&self) -> &std::collections::BTreeSet<RiderId> {
        &self.not_hearing_you
    }

    /// The server's last `VoiceHearing` of this session (spec §7.1.7 Q6).
    pub fn voice_hearing(&self) -> Option<&ocw_voice::audience::Hearing> {
        self.voice_hearing.as_ref()
    }

    /// The echo test's request (spec §7 *Echo bot*).
    pub fn echo_request_message(on: bool, here: bool) -> Vec<u8> {
        encode(&ocw_protocol::echo_request(on, here))
    }

    /// The server gives riders an own Echo rider (spec 7 *Echo bot*):
    /// `Welcome.echo_bot` and `own_echo` (older servers: no).
    pub fn echo_bot_allowed(&self) -> bool {
        self.echo_bot
    }

    /// The server accepts dev commands (`Welcome.dev_commands`: its local
    /// server, or `ocw-server --dev-commands` for tests): the apps then
    /// allow their dev console commands for it.
    pub fn dev_commands_allowed(&self) -> bool {
        self.dev_commands
    }

    /// The server restarts rides (`Welcome.ride_restart`, spec 6.1
    /// *Restart on a server*); false before the Welcome and on older
    /// servers.
    pub fn restart_supported(&self) -> bool {
        self.rider_id.is_some() && self.ride_restart
    }

    /// The encoded Restart (key R on a server): back to the session's
    /// start place; the server answers with a result line and the own
    /// rider's `restarts` counts up ([`Notice::Restarted`]). An older
    /// server cannot: the reason, for the rider.
    pub fn restart_message(&self) -> Result<Vec<u8>, String> {
        if self.rider_id.is_none() {
            return Err("not joined yet".into());
        }
        if !self.ride_restart {
            return Err(
                "this server is older and cannot restart a ride: leave the ride (Ride -> Leave shared ride) and join again to start at the start"
                    .into(),
            );
        }
        Ok(encode(&ocw_protocol::ride_restart()))
    }

    /// Whether the server moves the rider to a place they name
    /// ([`Self::restart_at_message`]).
    pub fn starts_at_place(&self) -> bool {
        self.restart_supported() && self.starts_at_place
    }

    /// The encoded Restart at a place (degrees; another place picked for
    /// the room ridden now, spec 3.2.1 *Riding with others at a place*):
    /// answered as [`Self::restart_message`].
    pub fn restart_at_message(&self, lat: f64, lon: f64) -> Result<Vec<u8>, String> {
        self.restart_message()?;
        if !self.starts_at_place {
            return Err("this ride's riders all start at its start".into());
        }
        Ok(encode(&ocw_protocol::ride_restart_at(lat, lon)))
    }

    /// The own Echo rider (from the last snapshot; only its owner gets it).
    pub fn echo_rider(&self) -> Option<RiderId> {
        self.echo_rider
    }

    pub fn rider_id(&self) -> Option<RiderId> {
        self.rider_id
    }

    /// The name others see (spec §14 Phase 4, 4N N1): the server's from
    /// the Welcome, else the hello's.
    pub fn shown_name(&self) -> &str {
        self.shown_name.as_deref().unwrap_or(&self.name)
    }

    /// Why the server replaced the hello's name (`Rider NNNN`), if it did.
    pub fn name_note(&self) -> Option<&str> {
        self.name_note.as_deref()
    }
    /// The grid world's version this client loaded (spec 4.7.4 S-3c), set
    /// by the app from the world it opened.
    pub fn set_world_grid(&mut self, grid: Option<v1::WorldGridId>) {
        self.world_grid = grid;
    }
    /// The grid world's version this client rides ([`Self::set_world_grid`]).
    pub fn world_grid(&self) -> Option<&v1::WorldGridId> {
        self.world_grid.as_ref()
    }
    /// The grid world's version the session's server rides (its Welcome).
    pub fn server_grid(&self) -> Option<&v1::WorldGridId> {
        self.server_grid.as_ref()
    }
    /// A note when this client rides another version of the session's grid
    /// world than its server (spec 4.7.4 S-3c *One world version per
    /// ride*): the roads are the same (else the Welcome is refused), the
    /// ground, buildings and trees of a rebuilt tile may differ. None when
    /// both ride the same root or either is not a grid world.
    pub fn world_version_note(&self) -> Option<String> {
        world_version_note(self.world_grid.as_ref()?, self.server_grid.as_ref()?)
    }
    /// A note when the session's server rides another physics model than
    /// this app (spec 5.1 *Physics reference and model version*).
    pub fn physics_note(&self) -> Option<String> {
        self.rider_id?;
        ocw_sim::physics::model_differs_note(self.server_physics_model)
    }
    pub fn state(&self) -> RiderState {
        self.predictor.state()
    }
    /// What the server's last snapshot says of the own rider: the power it
    /// rides him with (W) and his speed (m/s); `None` before the first.
    pub fn confirmed_ride(&self) -> Option<(f64, f64)> {
        let (_, power) = self.names.get(&self.rider_id?)?;
        Some((*power, self.confirmed?.0.speed))
    }

    /// The rider's power: the device's plus the keyboard's (↑ / ↓; spec
    /// 3.2 *Power source and the power keys*: always the sum, also with a
    /// trainer – 100 W on the KICKR and +100 W of keys ride at 200 W).
    pub fn power_w(&self) -> f64 {
        if self.paused {
            return 0.0;
        }
        // Below 0 W the rider reverses, down to −100 W (spec 3.2
        // *Negative watts reverse*).
        (self.power_w + self.key_power_w).max(ocw_sim::physics::MIN_POWER_W)
    }

    /// The power device's own power (W): the trainer's or power meter's
    /// measured power, the virtual trainer's set power – without the keys.
    pub fn device_power_w(&self) -> f64 {
        self.power_w
    }

    /// The lowest keyboard part (W, ≤ 0) now: the one that makes the total
    /// `physics::MIN_POWER_W` (−100 W, the full reverse) on top of the
    /// device's power (spec 3.2 *Negative watts reverse*: a trainer's power
    /// is never negative, the keys' part makes the total so).
    pub fn key_power_floor_w(&self) -> f64 {
        (ocw_sim::physics::MIN_POWER_W - self.power_w.max(0.0)).min(0.0)
    }

    /// Whether the rider reverses: the power asked for is below 0 W.
    pub fn reversing(&self) -> bool {
        self.power_w() < 0.0
    }

    /// The rider's own power: a trainer's or power meter's measured power
    /// without the keyboard part, else (the virtual trainer, the keys) the
    /// whole power. What the workouts count (an ERG trainer holds its
    /// target on the legs' power; the keys only add speed).
    pub fn own_power_w(&self) -> f64 {
        if self.paused {
            return 0.0;
        }
        if self.power_gate.measured() {
            return self.power_w;
        }
        self.power_w()
    }

    /// The keyboard part shown beside a trainer's power in the HUD
    /// ("220 W (+100 keys)"); 0 without a trainer (the keys are then the
    /// power, with or after the virtual trainer's).
    pub fn key_power_on_trainer_w(&self) -> f64 {
        // Negative on a trainer while the keys reverse ("-100 W (-250
        // keys)").
        if self.power_gate.measured() && !self.paused {
            self.key_power_w
        } else {
            0.0
        }
    }

    /// Counts the times the client set the keyboard power by itself (a
    /// trainer started sending: back to 0 W); `input::KeyThrottle` follows.
    pub fn key_power_epoch(&self) -> u32 {
        self.key_power_epoch
    }

    /// ↓ with no keyboard power left while the virtual trainer gives the
    /// power (e.g. the show mode's 500 W): its power goes down by `by`
    /// watts, to 0 W and no lower, so ↓ always reaches 0 W without a
    /// trainer. Returns the virtual trainer's new power (the app sets it)
    /// and the sample to send, or `None` (no virtual power to lower).
    pub fn lower_virtual_power(&mut self, by: f64) -> Option<(f64, Vec<u8>)> {
        if !self.virtual_device || self.power_gate.measured() || self.power_w <= 0.0 || by <= 0.0 {
            return None;
        }
        self.power_w = (self.power_w - by).max(0.0);
        Some((self.power_w, self.sample()))
    }

    /// Extra power from the keyboard (↑ / ↓), added to the device's.
    /// The power device is virtual (the virtual trainer, `sim.power`):
    /// samples say so and earn no hearts (spec §14 Phase 4, 4E).
    pub fn set_virtual_device(&mut self, on: bool) {
        self.virtual_device = on;
    }

    /// Whether the power device is the virtual trainer (no trainer or
    /// power meter connected; the touch zones for faster / slower are
    /// on, spec 3.2.3).
    pub fn virtual_device(&self) -> bool {
        self.virtual_device
    }

    /// The server credits this ride's hearts to the account itself (a
    /// certified server, spec 14 Phase 4, 4O Q19 (a)): no summary upload.
    pub fn hearts_credited(&self) -> bool {
        self.hearts_credited
    }

    /// Whether the power sent is virtual: the virtual trainer, or keyboard
    /// power on top of a real device.
    pub fn virtual_power(&self) -> bool {
        self.virtual_device || self.key_power_w != 0.0
    }

    /// Hearts the server credited the own rider in this session so far
    /// (spec §14 Phase 4, 4E): a running total from the snapshots.
    pub fn server_hearts(&self) -> u32 {
        self.hearts
    }

    /// The own physics profile (weight and bike).
    pub fn profile(&self) -> RiderProfile {
        self.profile
    }

    /// Whether a bike change now waits for the end of an event (the own
    /// rider is entered in one that is not over: from the next start).
    pub fn bike_change_waits(&self) -> bool {
        self.event.info().is_some_and(|i| self.in_event(i))
    }

    /// The workshop's bike when the rider leaves it (spec §14 Phase 4,
    /// 4A, Q1, 4G): the message to send. Outside events the prediction
    /// switches to the new profile and build at once, as the server does;
    /// in an event that is not over ([`ClientCore::bike_change_waits`])
    /// the server applies it when the event ends and says so with a
    /// `RiderBuild`, which the prediction then follows. The look is
    /// cosmetic and applies at once.
    pub fn change_bike(
        &mut self,
        bike_id: &str,
        bike: ProfileId,
        look: RiderLook,
        parts: &[String],
    ) -> Vec<u8> {
        if !self.bike_change_waits() {
            self.profile = RiderProfile::curated(bike, self.profile.rider_mass_kg);
            self.set_own_build(bike, parts);
            self.refresh_physics();
        }
        self.look = look;
        encode(&ocw_protocol::bike_change(
            bike_id,
            bike,
            sent_look(look, parts),
            parts,
        ))
    }

    /// [`Self::change_bike`] with the bike's condition from the garage
    /// (spec §14 Phase 12 Q6, Phase 4 W6: a repair or a swap reaches the
    /// ride).
    pub fn change_bike_with_damage(
        &mut self,
        bike_id: &str,
        bike: ProfileId,
        look: RiderLook,
        parts: &[String],
        damage: Option<v1::DamageState>,
    ) -> Vec<u8> {
        let _ = self.change_bike(bike_id, bike, look, parts);
        let mut m = ocw_protocol::bike_change(bike_id, bike, sent_look(look, parts), parts);
        if let Some(v1::client_message::Msg::BikeChange(b)) = &mut m.msg {
            b.damage = damage;
        }
        encode(&m)
    }

    pub fn key_power_w(&self) -> f64 {
        self.key_power_w
    }

    /// Sets the keyboard part from outside the keys (the console's
    /// `sim.power` below 0 W, spec 3.2 *Negative watts reverse*): like
    /// [`Self::set_key_power`], and `input::KeyThrottle` follows it (a new
    /// [`Self::key_power_epoch`]) instead of setting its own back.
    pub fn override_key_power(&mut self, watts: f64) -> Option<Vec<u8>> {
        self.key_power_epoch = self.key_power_epoch.wrapping_add(1);
        self.set_key_power(watts)
    }

    /// The keyboard power and the brake (the touch zones' tests).
    pub fn clone_power(&self) -> (f64, bool) {
        (self.key_power_w, self.braking)
    }

    /// Sets the keyboard power ([`Self::key_power_floor_w`] –
    /// [`crate::input::MAX_KEY_POWER_W`], added to the device's); returns a
    /// sample to send when it changed (the next device sample may be
    /// 250 ms away).
    pub fn set_key_power(&mut self, watts: f64) -> Option<Vec<u8>> {
        let watts = watts.clamp(self.key_power_floor_w(), crate::input::MAX_KEY_POWER_W);
        if (watts - self.key_power_w).abs() < 1e-9 {
            return None;
        }
        self.key_power_w = watts;
        Some(self.sample())
    }
    pub fn cadence_rpm(&self) -> Option<f64> {
        self.cadence_rpm.filter(|_| !self.paused)
    }

    /// Whether a cadence sensor gives the cadence (not the power events).
    pub fn cadence_from_sensor(&self) -> bool {
        self.sensor_cadence.is_some()
    }

    /// The cadence sensor in use is gone (`true`: the ride has no cadence
    /// until it is back – no frozen value, no other source: spec 14 Phase
    /// 17 Q6 (c)), or the cadence comes from the power events again
    /// (`false`: the rider chose a trainer or power meter).
    pub fn cadence_sensor_lost(&mut self, keep_waiting: bool) {
        if keep_waiting {
            self.sensor_cadence = Some(None);
            self.cadence_rpm = None;
        } else {
            self.sensor_cadence = None;
        }
    }

    /// The wheel circumference (mm) for the speed sensor: the rider's
    /// setting, else the bike family's.
    pub fn wheel_mm(&self) -> u32 {
        self.wheel_mm
            .unwrap_or_else(|| self.profile.bike.bike().wheel_circumference_mm())
    }

    /// Sets the rider's wheel circumference (mm; `None` or 0: the bike's).
    pub fn set_wheel_mm(&mut self, mm: Option<u32>) {
        self.wheel_mm = mm.filter(|m| *m > 0);
    }

    /// The speed sensor's speed (m/s; information only: the ride's speed
    /// is the physics').
    pub fn sensor_speed_mps(&self) -> Option<f64> {
        self.wheel_rps
            .map(|r| ocw_devices::wheel_speed_mps(r, f64::from(self.wheel_mm()) / 1000.0))
    }

    /// What the sensors in use said about themselves (the FIT file's
    /// `device_info`).
    pub fn sensors(&self) -> &[ocw_devices::SensorInfo] {
        &self.sensors
    }
    pub fn heart_rate_bpm(&self) -> Option<f64> {
        self.heart_rate_bpm.filter(|_| !self.paused)
    }
    pub fn prediction_error(&self) -> f64 {
        self.predictor.last_error()
    }
    pub fn stats(&self) -> &NetStats {
        &self.stats
    }

    /// God mode (spec §14 Phase 13): the own flight.
    pub fn god(&self) -> &crate::god_state::GodCore {
        &self.god
    }

    pub fn god_mut(&mut self) -> &mut crate::god_state::GodCore {
        &mut self.god
    }

    /// A god-mode change the snapshots brought (taken once).
    pub fn take_god_notice(&mut self) -> Option<crate::god_state::GodEvent> {
        self.god_notice.take()
    }

    /// Whether this rider may enter god mode (the server checks it
    /// again): anyone on a local server, the host of a shared ride by
    /// default, nobody in an organizer's session.
    pub fn may_use_god(&self) -> bool {
        let host = self.clock_info.and_then(|c| c.host);
        self.god_access
            .is_none_or(|a| a.allows(self.rider_id, host))
    }

    /// Where leaving god mode over (x, z) lands (spec §14 Phase 13A): the
    /// nearest road of the graph in free ride or wild, the nearest point of the
    /// route on a route (the road surface, local metres).
    pub fn landing_spot(&self, x: f64, z: f64) -> Option<[f64; 3]> {
        let lift = f64::from(ocw_render::ROAD_SURFACE_LIFT_M);
        let p = match &self.free {
            Some(fr) => match self.route_plan() {
                Some(plan) => ocw_sim::god::nearest_on_plan(&fr.net, plan, [x, z])?.1,
                None => {
                    let (edge, offset) = fr.net.nearest([x, z])?;
                    fr.net.geometry(edge).point_at(offset)
                }
            },
            None => ocw_sim::god::nearest_on_polyline(self.route.points(), [x, z])?.1,
        };
        Some([p[0], p[1] + lift, p[2]])
    }

    /// Where the unicorn over (x, z) facing `yaw` would land (spec §14
    /// Phase 13A, Q8 (a)): in free ride or wild mode on a world
    /// with ground anywhere on land – the road when it is near, the ground,
    /// or refused (water, a building, an obstacle, outside the world) –,
    /// else on the route as [`Self::landing_spot`]. The same rule as the
    /// server's (`ocw_sim::offroad::landing`).
    pub fn landing(&self, x: f64, z: f64, yaw: f64) -> Option<ocw_sim::offroad::Landing> {
        if let Some(fr) = &self.free
            && fr.net.ground().is_some()
            && ((self.guidance_suspended() && self.wild_allowed())
                || (fr.plan.is_none() && self.event.info().is_none()))
        {
            let mut w = self.landing_world.lock().ok()?;
            if w.is_empty() && (fr.net.obstacles().is_some() || fr.net.woods().is_some()) {
                *w = ocw_sim::collide::WorldCache::for_network(&fr.net);
            }
            let tick = 1 + self
                .landing_ticks
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            if tick.is_multiple_of(240) {
                w.sweep(tick);
            }
            let l = ocw_sim::offroad::landing(&fr.net, x, z, yaw, Some(&mut w), tick);
            return Some(match l {
                // The ring on the drawn road surface, as before.
                ocw_sim::offroad::Landing::Road { edge, offset_m, at } => {
                    ocw_sim::offroad::Landing::Road {
                        edge,
                        offset_m,
                        at: [
                            at[0],
                            at[1] - ocw_world::package::ROAD_LIFT_M
                                + f64::from(ocw_render::ROAD_SURFACE_LIFT_M),
                            at[2],
                        ],
                    }
                }
                l => l,
            });
        }
        let at = self.landing_spot(x, z)?;
        Some(ocw_sim::offroad::Landing::Road {
            edge: 0,
            offset_m: 0.0,
            at,
        })
    }

    /// The terrain's tracks of the riders off the road at `now_s` (spec
    /// §14 Phase 13A): the own predicted one, the others' interpolated like
    /// their states (slightly in the past); the renderer places them on it.
    pub fn off_road_tracks(
        &self,
        now_s: f64,
    ) -> BTreeMap<RiderId, Arc<ocw_world::ground::OffRoadTrack>> {
        let mut out = BTreeMap::new();
        if let (Some(own), Some(t)) = (self.rider_id, self.predictor.off_road()) {
            out.insert(own, Arc::new(t.clone()));
        }
        let Some(ground) = self.free.as_ref().and_then(|f| f.net.ground()) else {
            return out;
        };
        let poses = self.off_others.sample(self.playback.playback_s(now_s));
        if poses.is_empty() {
            return out;
        }
        let states = self.others_at(self.playback.playback_tick(now_s));
        for (id, p) in poses {
            if let Some(st) = states.get(&id) {
                out.insert(id, Arc::new(p.track(ground.clone(), st.state.distance)));
            }
        }
        out
    }

    /// The unicorns to draw at `now_s` (spec §14 Phase 13C): the own
    /// (flying or gliding) and the other riders' in god mode.
    pub fn unicorns(&self, now_s: f64) -> Vec<ocw_render::UnicornView> {
        let colour = |id: RiderId, local: bool| {
            if local {
                self.look.jersey
            } else {
                self.looks.get(&id).and_then(|l| l.1).map_or(
                    ocw_core::bike::PALETTE[id.0 as usize % ocw_core::bike::PALETTE.len()],
                    |l| l.jersey,
                )
            }
        };
        let name = |id: RiderId| self.names.get(&id).map(|n| n.0.clone()).unwrap_or_default();
        let view =
            |id: RiderId, u: crate::god_state::LocalUnicorn, local: bool| ocw_render::UnicornView {
                id,
                name: name(id),
                is_local: local,
                pos: u.pose.pos,
                yaw: u.pose.yaw,
                pitch: u.pose.pitch,
                speed_mps: u.pose.speed,
                climb_mps: u.climb_mps,
                turn_rate: u.turn_rate,
                accel: u.accel,
                age_s: u.age_s,
                landing: u.leaving,
                colour: colour(id, local),
            };
        let mut out = Vec::new();
        if let (Some(me), Some(u)) = (self.rider_id, self.god.unicorn(now_s)) {
            out.push(view(me, u, true));
        }
        for (id, u) in self.god_others.sample(now_s, INTERPOLATION_DELAY_S) {
            out.push(view(id, u, false));
        }
        out
    }
}

/// A list of riders filled again from its start: what is left of the last
/// frame beyond the riders pushed goes when it is dropped, the others'
/// name and parts keep their memory.
struct Refill<'a> {
    out: &'a mut Vec<RiderView>,
    n: usize,
}

impl<'a> Refill<'a> {
    fn new(out: &'a mut Vec<RiderView>) -> Self {
        Self { out, n: 0 }
    }

    /// The next rider: `make` gets `name` and `parts` as owned values.
    fn push(
        &mut self,
        name: &str,
        parts: &[String],
        make: impl FnOnce(String, Vec<String>) -> RiderView,
    ) {
        let (mut n, mut p) = self.out.get_mut(self.n).map_or_else(Default::default, |r| {
            (std::mem::take(&mut r.name), std::mem::take(&mut r.parts))
        });
        name.clone_into(&mut n);
        parts.clone_into(&mut p);
        let v = make(n, p);
        match self.out.get_mut(self.n) {
            Some(r) => *r = v,
            None => self.out.push(v),
        }
        self.n += 1;
    }
}

impl Drop for Refill<'_> {
    fn drop(&mut self) {
        self.out.truncate(self.n);
    }
}

/// The look as it goes to the server for a rider wearing `parts`: with a
/// pair of cycling glasses the free glasses closest to it, for apps that
/// do not know the pair and for a pair the server refuses (4C *Cycling
/// glasses*; `ocw_core::glasses::sent`).
fn sent_look(look: RiderLook, parts: &[String]) -> RiderLook {
    RiderLook {
        character: ocw_core::glasses::sent(look.character, parts),
        ..look
    }
}

/// Street name or ref of an edge, or its road class.
fn exit_name(net: &RoadNetwork, edge: usize) -> String {
    let e = net.edge(edge);
    e.name
        .clone()
        .unwrap_or_else(|| format!("{:?}", e.class).to_lowercase())
}

fn junction_view(
    net: &RoadNetwork,
    j: &Junction,
    selected: usize,
    distance_m: f64,
    locked: bool,
) -> JunctionView {
    JunctionView {
        distance_m,
        exits: j
            .exits
            .iter()
            .map(|e| ExitView {
                angle_deg: e.angle_deg,
                name: exit_name(net, e.edge),
                dead_end: e.dead_end,
                unpaved: e.unpaved,
                steep: e.steep,
                not_built: e.not_built,
            })
            .collect(),
        selected,
        default: j.default,
        locked,
        route: j.route,
    }
}

/// Linear interpolation of a rider state (`t` clamped to 0–1).
fn lerp_state(a: RiderState, b: RiderState, t: f64) -> RiderState {
    let t = t.clamp(0.0, 1.0);
    RiderState {
        distance: a.distance + (b.distance - a.distance) * t,
        speed: a.speed + (b.speed - a.speed) * t,
        lateral_offset: a.lateral_offset + (b.lateral_offset - a.lateral_offset) * t,
        heading: a.heading + (b.heading - a.heading) * t,
        turn_curvature: a.turn_curvature + (b.turn_curvature - a.turn_curvature) * t,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ocw_server::{GameServer, ServerConfig};

    use super::*;

    mod freeride_scenarios;
    #[cfg(not(target_arch = "wasm32"))]
    mod lean_traffic_tests;
    mod net_tests;
    mod off_road_tests;
    mod parity_tests;
    mod protocol_tests;
    #[cfg(not(target_arch = "wasm32"))]
    mod room_bound_tests;
    mod roundabout_tests;
    mod smooth_tests;
    mod start_wait_tests;
    mod traffic_tests;
    mod whole_rides;
    mod wild_tests;

    fn route() -> Route {
        Route::test_loop()
    }

    /// The app's local server config (`local_config`: weather physics on)
    /// on a fixed clock and weather seed: left to the wall clock, every
    /// run drew other gusts (the seed comes from the clock) and so another
    /// ride – a test on it passed or failed by the time it ran.
    /// The bots of these tests ride at the fixed powers the field had before
    /// `bots.power_*` (85 - 280 W): their timing was tuned on them.
    fn pin_old_bot_powers(server: &mut GameServer) {
        const OLD_W: [f64; 12] = [
            210.0, 110.0, 160.0, 85.0, 250.0, 135.0, 185.0, 95.0, 280.0, 120.0, 230.0, 145.0,
        ];
        let bots = server.session().bots();
        for (i, id) in bots.into_iter().enumerate() {
            server
                .session_mut_for_tests()
                .set_bot_power(id, OLD_W[i % OLD_W.len()], false);
        }
    }

    fn local_config_fixed(bots: u32, seed: u64) -> ServerConfig {
        ServerConfig {
            real_epoch_ms: Some(1_795_000_000_000),
            weather_seed: Some(seed),
            ..ocw_server::local::local_config(bots, 0.0)
        }
    }

    fn power(watts: f64, t: f64) -> DeviceEvent {
        DeviceEvent::Power {
            watts,
            cadence_rpm: Some(90.0),
            timestamp: Duration::from_secs_f64(t),
        }
    }

    /// A client connected to an in-memory `GameServer`, driven tick by tick.
    struct Harness {
        server: GameServer,
        conn: ocw_server::ConnectionId,
        client: ClientCore,
        notices: Vec<Notice>,
        time_s: f64,
    }

    /// The host's world switch in a shared ride (spec §3.2.1): only the
    /// host may (a quick check here, the server's is the rule); when the
    /// server switched, the client leaves the old session and is told.
    #[test]
    fn a_world_change_ends_the_joined_session() {
        let config = || ServerConfig {
            world_access: ocw_protocol::ClockAccess::Host,
            ..Default::default()
        };
        let mut host = Harness::with(
            GameServer::new(route(), config()),
            ClientCore::new(route(), "Host", RiderProfile::default()),
        );
        host.ride(100.0, 0.2);
        assert!(host.client.may_switch_world(), "the only rider is the host");
        assert_eq!(host.client.world_control(), "you");
        // A second client on the same server is a guest.
        let conn = host.server.connect();
        let mut guest = ClientCore::new(route(), "Guest", RiderProfile::default());
        for reply in host.server.handle(conn, &guest.hello()) {
            guest.on_server_message(&reply, 0.0);
        }
        for b in (0..5).flat_map(|_| host.server.tick()) {
            guest.on_server_message(&b, 0.1);
        }
        assert!(guest.rider_id().is_some());
        assert!(!guest.may_switch_world());
        assert_eq!(guest.world_control(), "the host");
        let (conns, bytes) = host.server.switch_world(
            route(),
            v1::WorldChange {
                package_id: "europe/blackforest".into(),
                version: 1,
                ..Default::default()
            },
        );
        assert_eq!(conns.len(), 2);
        let n = guest.on_server_message(&bytes, 0.2);
        assert!(
            matches!(&n, Some(Notice::WorldChange(c)) if c.package_id == "europe/blackforest"),
            "{n:?}"
        );
        assert_eq!(guest.rider_id(), None, "left the ended session");
        // Without a welcome yet (a local server before joining): no limit.
        let fresh = ClientCore::new(route(), "New", RiderProfile::default());
        assert!(fresh.may_switch_world());
    }

    /// Spec 2.7 Q2 (a): on a shared ride the host's app matches the chosen
    /// library route onto the package and sends the server its edge list;
    /// the server checks it against its own graph and switches; a second
    /// rider who joins rides exactly the same edges (from the Welcome),
    /// an older app is refused with the reason, and an edge list that
    /// does not fit the server's package is refused.
    #[test]
    fn a_library_route_the_host_sends_is_ridden_by_every_rider() {
        let net = Arc::new(RoadNetwork::new(grid()).with_package_name("Grid"));
        let edge = (0..net.graph().edges.len())
            .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
            .unwrap();
        let config = || ServerConfig {
            world_access: ocw_protocol::ClockAccess::Host,
            bots: 0,
            start_m: 0.0,
            voice: None,
            ..Default::default()
        };
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m: 50.0,
                    forward: true,
                },
            },
            config(),
        );
        let mut host = Harness::with(
            server,
            ClientCore::free_ride(net.clone(), "Ada Rider", RiderProfile::default()),
        );
        host.ride(150.0, 0.5);
        assert!(host.client.may_switch_world());
        // The host's app: the library route's GPS track (every 10 m from
        // vertex 1 east, down and east again) matched onto its package.
        let corners = [[300.0, 0.0], [600.0, 0.0], [600.0, 600.0], [900.0, 600.0]];
        let mut track = Vec::new();
        for w in corners.windows(2) {
            let (a, b): ([f64; 2], [f64; 2]) = (w[0], w[1]);
            let n = ((b[0] - a[0]).hypot(b[1] - a[1]) / 10.0) as usize;
            for k in 0..n {
                let t = k as f64 / n as f64;
                track.push([a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t + 1.5]);
            }
        }
        track.push([900.0, 601.5]);
        let matched = ocw_world::matching::match_track(
            &net,
            &track,
            "Bea's climb",
            &ocw_world::matching::MatchParams::default(),
        )
        .expect("the track is on the roads");
        let sent = ocw_world::GraphRoute::from_plan(&matched.plan, &net);
        let wire = ocw_protocol::route_edges_to_wire(&sent, Some(("grid/bea-climb", 1)));
        host.send(&encode(&ocw_protocol::world_request_edges(
            "fiction/grid",
            wire.clone(),
        )));
        // The server (its embedding): checks the edges against its graph,
        // fetches nothing, switches.
        let req = host.server.take_world_switch().expect("asked");
        assert_eq!(req.route.as_deref(), Some("Bea's climb"));
        let edges = req.route_edges.clone().expect("the edge list");
        let route = ocw_protocol::route_edges_from_wire(&edges).unwrap();
        let plan = ocw_server::worlds::edges_plan(&route, &net, "Grid").unwrap();
        let (conns, bytes) = host.server.switch_world(
            ocw_server::Course::RouteRide {
                net: net.clone(),
                plan: Arc::new(plan),
            },
            v1::WorldChange {
                package_id: "fiction/grid".into(),
                version: 1,
                name: "Grid".into(),
                route: edges.name.clone(),
                route_edges: Some(edges.clone()),
                ..Default::default()
            },
        );
        assert_eq!(conns, vec![host.conn]);
        let Ok(S::WorldChange(change)) = ocw_protocol::decode_server(&bytes) else {
            panic!("a world change");
        };
        assert_eq!(change.route_edges.as_ref(), Some(&wire));
        // A second rider joins the shared ride: the same edges, from the
        // Welcome, on its own copy of the package.
        let own = Arc::new(RoadNetwork::new(grid()).with_package_name("Grid"));
        let conn = host.server.connect();
        let mut bea = ClientCore::free_ride(own.clone(), "Bea Climber", RiderProfile::default());
        let mut welcome = None;
        for reply in host.server.handle(conn, &bea.hello()) {
            if let Ok(S::Welcome(w)) = ocw_protocol::decode_server(&reply) {
                welcome = Some(w);
            }
            bea.on_server_message(&reply, 0.0);
        }
        let w = welcome.expect("welcomed");
        assert_eq!(w.graph_route, "Bea's climb");
        assert_eq!(w.route_edges.as_ref(), Some(&wire));
        assert_eq!(bea.course_name(), "Bea's climb");
        let theirs = ocw_world::GraphRoute::from_plan(bea.route_plan().expect("a route"), &own);
        assert_eq!(theirs, route, "the same edge list as the server's");
        let ids = |r: &ocw_world::GraphRoute| -> Vec<Option<u64>> {
            r.steps
                .iter()
                .map(|s| match s {
                    ocw_world::RouteStep::Edge { id, .. } => Some(id.0),
                    ocw_world::RouteStep::Turnaround | ocw_world::RouteStep::Track(_) => None,
                })
                .collect()
        };
        assert_eq!(ids(&theirs), ids(&sent), "the host's edges");
        for b in (0..10).flat_map(|_| host.server.tick()) {
            bea.on_server_message(&b, 0.2);
        }
        assert!(bea.rider_id().is_some());
        // An app that does not take sent routes: refused with the reason.
        let Ok(C::Hello(mut old)) = ocw_protocol::decode_client(&bea.hello()) else {
            panic!("a hello");
        };
        old.takes_route_edges = false;
        old.display_name = "Cleo Sprinter".into();
        let conn = host.server.connect();
        let reply = host
            .server
            .handle(conn, &encode(&client_message(C::Hello(old))));
        let Ok(S::Reject(r)) = ocw_protocol::decode_server(&reply[0]) else {
            panic!("refused");
        };
        assert!(
            r.reason.contains("too old") && r.reason.contains("Bea's climb"),
            "{}",
            r.reason
        );
        // An edge list that does not fit the server's package: refused.
        let mut bent = route.clone();
        bent.steps[0] = ocw_world::RouteStep::Edge {
            id: ocw_world::graph::EdgeId(77),
            from_m: 0.0,
            to_m: 100.0,
        };
        let e = ocw_server::worlds::edges_plan(&bent, &net, "Grid").unwrap_err();
        assert!(
            e.contains("does not fit this server's package of Grid"),
            "{e}"
        );
    }

    impl Harness {
        fn new(bots: u32, allow_dev: bool) -> Self {
            let server = GameServer::new(
                route(),
                ServerConfig {
                    allow_dev_commands: allow_dev,
                    bots,
                    start_m: 0.0,
                    allow_local_events: true,
                    voice: None,
                    ..Default::default()
                },
            );
            let client = ClientCore::new(route(), "Tester", RiderProfile::default());
            Self::with(server, client)
        }

        /// Free ride on the grid (see [`grid`]), starting 50 m east of
        /// vertex 1 on the top row, riding east.
        fn free(bots: u32) -> Self {
            let net = Arc::new(RoadNetwork::new(grid()));
            let edge = (0..net.graph().edges.len())
                .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
                .unwrap();
            let server = GameServer::new(
                ocw_server::Course::FreeRide {
                    net: net.clone(),
                    start: ocw_sim::FreeRideStart {
                        edge,
                        offset_m: 50.0,
                        forward: true,
                    },
                },
                ServerConfig {
                    allow_dev_commands: true,
                    bots,
                    start_m: 0.0,
                    allow_local_events: true,
                    voice: None,
                    ..Default::default()
                },
            );
            Self::with(
                server,
                ClientCore::free_ride(net, "Free", RiderProfile::default()),
            )
        }

        fn with(mut server: GameServer, client: ClientCore) -> Self {
            pin_old_bot_powers(&mut server);
            let conn = server.connect();
            let mut h = Self {
                server,
                conn,
                client,
                notices: Vec::new(),
                time_s: 0.0,
            };
            let hello = h.client.hello();
            h.send(&hello);
            h
        }

        fn send(&mut self, bytes: &[u8]) {
            for reply in self.server.handle(self.conn, bytes) {
                self.receive(&reply);
            }
        }

        fn receive(&mut self, bytes: &[u8]) {
            if let Some(n) = self.client.on_server_message(bytes, self.time_s) {
                self.notices.push(n);
            }
        }

        /// Runs `seconds` of simulated time at the real rates: 50 Hz server and
        /// prediction, 4 Hz trainer samples.
        fn ride(&mut self, watts: f64, seconds: f64) {
            let ticks = (seconds * f64::from(ocw_core::SIM_TICK_HZ)).round() as u32;
            for _ in 0..ticks {
                if (self.time_s * 4.0).fract() < 1e-9
                    && let Some(sample) = self.client.on_device_event(power(watts, self.time_s))
                {
                    self.send(&sample);
                }
                for msg in self.server.tick() {
                    self.receive(&msg);
                }
                // The own snapshots and paths while Echo riders are on the
                // road (spec 7 *Echo bot*).
                for (c, msg) in self.server.take_directed() {
                    let own = matches!(
                        ocw_protocol::decode_server(&msg),
                        Ok(S::Snapshot(_) | S::Path(_) | S::RiderInfo(_) | S::RoomBound(_))
                    );
                    if c == self.conn && own {
                        self.receive(&msg);
                    }
                }
                self.client.predict_step();
                self.time_s += ocw_core::SIM_DT;
                // Avoid drift so the 4 Hz check stays exact.
                self.time_s = (self.time_s * 1000.0).round() / 1000.0;
            }
        }
    }

    /// Spec 6.2 *Start pen* through the client: a room's scheduled race
    /// with a two-minute pen – the HUD shows the start time and the time
    /// left, the calls "2 minutes to the start", "One minute – get ready,
    /// everybody", "5" and "Gooo!" at their moments, the own rider stays at
    /// the start line with 300 W from the trainer until GO, and a second
    /// rider of the same room gets the same announcer voice.
    #[test]
    fn the_start_pen_shows_its_countdown_and_holds_the_rider() {
        const T0_MS: i64 = 1_800_000_000_000;
        let go_s = T0_MS / 1000 + 125;
        let mut server = GameServer::new(
            route(),
            ServerConfig {
                real_epoch_ms: Some(T0_MS),
                ..Default::default()
            },
        );
        server.set_scheduled_event(Some(ocw_server::scheduled::ScheduledEvent {
            start_unix_s: go_s,
            start: ocw_protocol::event_start(
                &ocw_sim::EventSpec::Race {
                    laps: None,
                    length_m: Some(400.0),
                },
                Some(0),
            ),
            pen_s: 120,
            announcer_seed: ocw_sim::event::announcer_seed("evening-race", go_s),
        }));
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        );
        // A second rider in the same room, fed the same broadcasts.
        let conn = h.server.connect();
        let mut bea = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
        for reply in h.server.handle(conn, &bea.hello()) {
            bea.on_server_message(&reply, 0.0);
        }
        let mut views = Vec::new();
        let mut start_distance = None;
        let mut gone = None;
        while h.time_s < 128.0 {
            let now_ms = T0_MS + (h.time_s * 1000.0).round() as i64;
            h.server.poll_scheduled_event(now_ms);
            let before = h.time_s;
            if (h.time_s * 4.0).fract() < 1e-9
                && let Some(sample) = h.client.on_device_event(power(300.0, h.time_s))
            {
                h.send(&sample);
            }
            for msg in h.server.tick() {
                h.receive(&msg);
                bea.on_server_message(&msg, before);
            }
            h.client.predict_step();
            h.time_s = ((h.time_s + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
            let remaining = go_s as f64 - (T0_MS as f64 / 1000.0 + h.time_s);
            if let Some(v) = h.client.event_view(h.time_s) {
                // Placed in the pen when it opened (the teleport reaches
                // the client with the next snapshots), then held.
                if start_distance.is_none() && remaining <= 115.0 {
                    start_distance = Some(h.client.state().distance);
                }
                if remaining > 0.1 && remaining <= 115.0 {
                    let d = h.client.state().distance - start_distance.unwrap();
                    assert!(d.abs() < 1e-6, "moved {d} m {remaining:.2} s before GO");
                } else if remaining < -2.5 && gone.is_none() {
                    gone = Some(h.client.state().distance - start_distance.unwrap());
                }
                for at in [119.5, 59.5, 4.5, -0.5] {
                    if (remaining - at).abs() < 0.011 {
                        views.push((at, v.clone()));
                    }
                }
            }
        }
        let view = |at: f64| &views.iter().find(|(a, _)| *a == at).expect("a view").1;
        let two = view(119.5);
        assert_eq!(two.countdown.as_deref(), Some("2 minutes to the start"));
        assert_eq!(two.call, Some(ocw_sim::event::StartCall::TwoMinutes));
        let offset = ocw_render::media::local_offset_s(go_s);
        assert_eq!(
            two.lines[0],
            crate::event::start_line(go_s * 1000, offset, 119.5),
            "{:?}",
            two.lines
        );
        assert!(two.lines[0].ends_with("| in 2:00"), "{:?}", two.lines);
        assert!(
            two.lines.iter().any(|l| l == "2 riders on the start line"),
            "{:?}",
            two.lines
        );
        assert_eq!(
            view(59.5).countdown.as_deref(),
            Some("One minute - get ready, everybody")
        );
        let five = view(4.5);
        assert_eq!(five.countdown.as_deref(), Some("5"));
        assert!(five.lines[0].ends_with("| in 0:05"), "{:?}", five.lines);
        assert_eq!(view(-0.5).countdown.as_deref(), Some("Gooo!"));
        assert!(gone.unwrap() > 0.0, "riding after GO");
        // The same voice for both riders of the room: the server's draw.
        let voice = ocw_sim::event::Announcer::for_seed(ocw_sim::event::announcer_seed(
            "evening-race",
            go_s,
        ));
        assert_eq!(five.announcer, voice);
        assert_eq!(bea.event_view(h.time_s).map(|v| v.announcer), Some(voice));
    }

    /// Spec 6.2 *Start pen*: each of the last ten seconds is spoken, then
    /// "Gooo!", in the room's voice, from the server's countdown through
    /// the client's event view and the shared audio feed (what both apps
    /// run every frame) into the mixer: what it renders from each second
    /// on is that second's number in that voice.
    #[test]
    fn the_last_ten_seconds_are_spoken_in_the_rooms_voice() {
        use ocw_audio::cues::Cue;
        use ocw_audio::mixer::{Mixer, MixerMsg};
        use ocw_sim::event::{Announcer, StartCall, announcer_seed};
        const T0_MS: i64 = 1_800_000_000_000;
        const RATE: u32 = 48_000;
        let go_s = T0_MS / 1000 + 14;
        for voice in [Announcer::Female, Announcer::Male] {
            // A room whose draw is this voice.
            let room = (0..)
                .map(|i| format!("race-{i}"))
                .find(|r| Announcer::for_seed(announcer_seed(r, go_s)) == voice)
                .expect("both voices are drawn");
            let mut server = GameServer::new(
                route(),
                ServerConfig {
                    real_epoch_ms: Some(T0_MS),
                    ..Default::default()
                },
            );
            server.set_scheduled_event(Some(ocw_server::scheduled::ScheduledEvent {
                start_unix_s: go_s,
                start: ocw_protocol::event_start(
                    &ocw_sim::EventSpec::Race {
                        laps: None,
                        length_m: Some(400.0),
                    },
                    Some(0),
                ),
                pen_s: 13,
                announcer_seed: announcer_seed(&room, go_s),
            }));
            let mut h = Harness::with(
                server,
                ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
            );
            let mut feed = crate::audio::AudioFeed::default();
            let mut mixer = Mixer::new(RATE, ocw_audio::mix::Mix::default().gains());
            let step = (f64::from(RATE) * ocw_core::SIM_DT).round() as usize;
            let mut buf = vec![0.0f32; step * 2];
            let mut mono: Vec<f32> = Vec::new();
            // (voice, call, seconds before GO, where in `mono` it starts)
            let mut spoken = Vec::new();
            let mut view = ocw_render::RideView::new(route());
            while h.time_s < 16.0 {
                let now_ms = T0_MS + (h.time_s * 1000.0).round() as i64;
                h.server.poll_scheduled_event(now_ms);
                if (h.time_s * 4.0).fract() < 1e-9
                    && let Some(sample) = h.client.on_device_event(power(250.0, h.time_s))
                {
                    h.send(&sample);
                }
                for msg in h.server.tick() {
                    h.receive(&msg);
                }
                h.client.predict_step();
                h.time_s = ((h.time_s + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
                let remaining = go_s as f64 - (T0_MS as f64 / 1000.0 + h.time_s);
                view.event = h.client.event_view(h.time_s);
                for m in feed.frame(&crate::audio::FeedFrame {
                    view: Some(&view),
                    ..Default::default()
                }) {
                    if let MixerMsg::Cue(Cue::Announce(v, c), _) = &m {
                        spoken.push((*v, *c, remaining, mono.len()));
                    }
                    mixer.apply(m);
                }
                mixer.render(&mut buf, 2);
                mono.extend(buf.chunks(2).map(|f| 0.5 * (f[0] + f[1])));
            }
            let calls: Vec<StartCall> = spoken.iter().map(|s| s.1).collect();
            let want: Vec<StartCall> = (1..=10)
                .rev()
                .map(StartCall::Count)
                .chain([StartCall::Go])
                .collect();
            assert_eq!(
                calls, want,
                "{voice:?}: each number once, in order, then GO"
            );
            for &(v, call, remaining, at) in &spoken {
                assert_eq!(v, voice, "{call:?}");
                // Timed to the count on the screen (the same view's call).
                assert!(
                    (remaining - call.remaining_s()).abs() < 0.25,
                    "{voice:?} {call:?} spoken {remaining:.2} s before GO"
                );
                let heard = ocw_audio::announcer::heard(&mono[at..], RATE, voice, call);
                assert!(heard > 0.9, "{voice:?} {call:?}: heard {heard:.2}");
            }
        }
    }

    /// The world clock end to end (spec §14 Phase 9): the server's clock
    /// reaches the client with the welcome and the snapshots, the client
    /// predicts it between them, and a time-machine request changes it for
    /// the client within a snapshot.
    #[test]
    fn world_clock_reaches_the_client_and_the_time_machine_changes_it() {
        let server = GameServer::new(
            route(),
            ServerConfig {
                real_epoch_ms: Some(1_781_000_000_000),
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Tester", RiderProfile::default()),
        );
        assert_eq!(h.client.world_ms(0.0), Some(1_781_000_000_000));
        assert!(h.client.may_change_clock(), "the only rider is the host");
        h.ride(0.0, 2.0);
        let now = h.client.world_ms(h.time_s).unwrap();
        assert!((now - (1_781_000_000_000 + 2000)).abs() <= 20, "{now}");
        // x600 from a fixed instant.
        let fixed = 1_781_000_000_000 + 86_400_000;
        h.send(&ClientCore::clock_message(ocw_sky::ClockChange::Fixed(
            fixed,
        )));
        h.send(&ClientCore::clock_message(ocw_sky::ClockChange::Speed(
            600.0,
        )));
        assert!(
            matches!(h.notices.last(), Some(Notice::CommandResult(m)) if m == "world clock: fixed, x600"),
            "{:?}",
            h.notices.last()
        );
        h.ride(0.0, 1.0);
        let info = *h.client.clock_info().unwrap();
        assert_eq!((info.speed, info.mode), (600.0, ocw_sky::ClockMode::Fixed));
        let now = h.client.world_ms(h.time_s).unwrap();
        // One second at x600 = 10 minutes (within a snapshot interval).
        assert!((now - (fixed + 600_000)).abs() <= 600 * 110, "{now}");
    }

    /// Traffic (spec 14 Phase 18, T1): the welcome brings the session's
    /// road traffic and the air seed; on the local server the single
    /// player changes it, and the next snapshots say so.
    #[test]
    fn the_sessions_traffic_reaches_the_client_and_the_rider_changes_it() {
        use ocw_core::traffic::{DriverManners, RoadTraffic};
        let server = GameServer::new(
            route(),
            ServerConfig {
                air_seed: Some(1234),
                ..ocw_server::local::local_config(0, 0.0)
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        );
        assert_eq!(h.client.traffic().road().level, RoadTraffic::Off, "Q1");
        assert_eq!(h.client.traffic().air_seed(), 1234);
        assert!(h.client.may_change_traffic(), "the single player");
        h.send(&ClientCore::traffic_message(
            Some(RoadTraffic::Busy),
            Some(DriverManners::MostlyPolite),
        ));
        assert!(
            matches!(h.notices.last(), Some(Notice::CommandResult(m)) if m.starts_with("road traffic: busy")),
            "{:?}",
            h.notices.last()
        );
        h.ride(0.0, 0.5);
        assert_eq!(h.client.traffic().road().level, RoadTraffic::Busy);
        assert_eq!(
            h.client.traffic().road().manners,
            DriverManners::MostlyPolite
        );
    }

    /// Voice (spec §7): the welcome says whether the server offers voice,
    /// snapshots count the human riders, and a token request is answered
    /// with a grant for the client's rider.
    #[test]
    fn voice_offer_human_count_and_grant() {
        let mut h = Harness::new(2, false);
        assert!(!h.client.voice_offered(), "this server has no voice");
        h.ride(100.0, 0.3);
        assert_eq!(h.client.human_riders(), 1, "bots are not counted");
        h.send(&ClientCore::voice_request_message(v1::VoiceTokenRequest {
            channel: v1::VoiceChannel::Session as i32,
            group: String::new(),
        }));
        assert!(
            matches!(h.notices.last(), Some(Notice::Voice(g)) if g.token.is_empty() && !g.error.is_empty())
        );

        let server = GameServer::new(
            route(),
            ServerConfig {
                voice: Some(ocw_server::voice::VoiceConfig::new(
                    "ws://127.0.0.1:7880",
                    "k",
                    "s",
                )),
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Tester", RiderProfile::default()),
        );
        assert!(h.client.voice_offered());
        h.send(&ClientCore::voice_request_message(
            v1::VoiceTokenRequest::default(),
        ));
        let Some(Notice::Voice(g)) = h.notices.last() else {
            panic!("no grant: {:?}", h.notices)
        };
        assert_eq!(
            g.identity,
            ocw_protocol::voice_identity(h.client.rider_id().unwrap())
        );
        assert!(!g.token.is_empty() && g.error.is_empty());
    }

    /// The echo test (spec 7 *Echo bot*): the client asks, its own Echo
    /// rider appears in the view beside the own rider, with its name and
    /// look, and is known as the echo; turned off, it goes.
    #[test]
    fn echo_rider_appears_beside_on_request() {
        let server = GameServer::new(
            route(),
            ServerConfig {
                bots: 1,
                allow_echo_bot: true,
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Tester", RiderProfile::default()),
        );
        assert!(h.client.echo_bot_allowed());
        h.ride(100.0, 0.3);
        assert_eq!(h.client.echo_rider(), None);
        h.send(&ClientCore::echo_request_message(true, false));
        assert!(
            matches!(h.notices.last(), Some(Notice::CommandResult(m)) if m.contains("Echo")),
            "{:?}",
            h.notices.last()
        );
        h.ride(250.0, 20.0);
        let echo = h.client.echo_rider().expect("the Echo rider");
        let view = h.client.view(h.time_s, 1.0);
        let me = view.iter().find(|r| r.is_local).unwrap();
        let e = view.iter().find(|r| r.id == echo).expect("in the view");
        assert_eq!(e.name, "Echo (voice test)");
        assert_eq!(e.look, Some(RiderLook::echo()));
        let along = me.state.distance - e.state.distance;
        let across = (me.state.lateral_offset - e.state.lateral_offset).abs();
        assert!(
            (0.5..=3.5).contains(&along),
            "drawn beside: {along} m behind"
        );
        assert!(across > 0.5 || along > 2.5, "{across} m apart");
        assert!(me.state.speed > 5.0 && (e.state.speed - me.state.speed).abs() < 1e-9);
        assert_eq!(h.client.human_riders(), 1, "not counted as a human rider");
        h.send(&ClientCore::echo_request_message(false, false));
        h.ride(100.0, 0.3);
        assert_eq!(h.client.echo_rider(), None);
        assert!(h.client.view(h.time_s, 1.0).iter().all(|r| r.id != echo));
    }

    /// An older server (no `Welcome.own_echo`): no echo test, and its one
    /// shared Echo rider standing at the start is not drawn.
    #[test]
    fn an_old_servers_shared_echo_rider_is_not_drawn() {
        let mut h = Harness::with(
            GameServer::new(route(), ServerConfig::default()),
            ClientCore::new(route(), "Tester", RiderProfile::default()),
        );
        assert!(!h.client.echo_bot_allowed(), "no echo test");
        h.ride(100.0, 0.3);
        let me = h.client.rider_id().unwrap();
        let snapshot = |tick: u64| {
            encode(&ocw_protocol::server_message(S::Snapshot(v1::Snapshot {
                server_tick: tick,
                riders: vec![
                    v1::RiderUpdate {
                        rider_id: me.0,
                        distance_cm: 1000,
                        ..Default::default()
                    },
                    v1::RiderUpdate {
                        rider_id: 99,
                        display_name: "Echo".into(),
                        distance_cm: 3000,
                        echo: true,
                        ..Default::default()
                    },
                ],
                human_riders: 1,
                ..Default::default()
            })))
        };
        for i in 0..3u64 {
            h.receive(&snapshot(1000 + 5 * i));
            h.time_s += 0.1;
        }
        assert_eq!(h.client.echo_rider(), None);
        assert!(h.client.view(h.time_s, 1.0).iter().all(|r| r.id.0 != 99));
    }

    /// Spec 4.7.4 S-3c: a client riding another version of the session's
    /// grid world than its server is told when it joins (the note the apps
    /// print with the Joined notice); the same version, or a package: no
    /// note.
    #[test]
    fn a_client_on_another_world_version_is_told_when_it_joins() {
        let g = |v: &str, b: u8| v1::WorldGridId {
            version: v.into(),
            root_sha256: vec![b; 32],
            zone: "32N".into(),
            blocks: Vec::new(),
            earth: false,
            start: None,
        };
        let join = |server_grid: Option<v1::WorldGridId>, ours: Option<v1::WorldGridId>| {
            let mut server = GameServer::new(
                route(),
                ServerConfig {
                    voice: None,
                    ..Default::default()
                },
            );
            server.set_world_grid(server_grid);
            let mut client = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
            client.set_world_grid(ours);
            let h = Harness::with(server, client);
            assert!(matches!(h.notices[0], Notice::Joined { .. }));
            h.client.world_version_note()
        };
        let note = join(Some(g("2026.12.06", 0xb2)), Some(g("2026.12.05", 0xa1))).unwrap();
        assert!(note.contains("2026.12.06 (root b2b2b2b2"), "{note}");
        assert!(note.contains("you ride 2026.12.05"), "{note}");
        assert_eq!(
            join(Some(g("2026.12.06", 0xb2)), Some(g("2026.12.06", 0xb2))),
            None
        );
        assert_eq!(
            join(None, Some(g("2026.12.06", 0xb2))),
            None,
            "older server"
        );
        assert_eq!(join(Some(g("2026.12.06", 0xb2)), None), None, "a package");
    }

    #[test]
    fn joins_and_shows_nothing_before_welcome() {
        let client = ClientCore::new(route(), "A", RiderProfile::default());
        assert!(client.view(0.0, 1.0).is_empty());
        let mut h = Harness::new(0, false);
        assert!(matches!(h.notices[0], Notice::Joined { .. }));
        assert!(h.client.rider_id().is_some());
        h.ride(200.0, 0.0);
        assert_eq!(h.client.view(0.0, 1.0).len(), 1);
    }

    /// The rider profile's weight goes to the server in the hello (spec
    /// §3.2.1) and both sides simulate with it, so the prediction agrees.
    #[test]
    fn the_rider_weight_reaches_the_server_and_the_prediction_agrees() {
        let server = GameServer::new(
            route(),
            ServerConfig {
                allow_dev_commands: false,
                bots: 0,
                start_m: 0.0,
                allow_local_events: false,
                voice: None,
                ..Default::default()
            },
        );
        let client = ClientCore::new(route(), "Light", RiderProfile::for_rider_weight(58.0));
        let mut h = Harness::with(server, client);
        let id = h.client.rider_id().expect("joined");
        let p = h.server.session().rider_profile(id).unwrap();
        assert_eq!(p, RiderProfile::for_rider_weight(58.0));
        h.ride(250.0, 20.0);
        let server = h.server.session().rider_state(id).unwrap();
        let client = h.client.state();
        assert!(
            (client.speed - server.speed).abs() < 0.3,
            "client {} m/s, server {} m/s",
            client.speed,
            server.speed
        );
    }

    /// The bike profile reaches the server by its id; server and prediction
    /// ride the same curated profile, so they agree (spec §2.5), for every
    /// profile, on asphalt and on gravel.
    #[test]
    fn every_bike_profile_reaches_the_server_and_the_prediction_agrees() {
        for gravel in [false, true] {
            for bike in ProfileId::ALL {
                let course = if gravel {
                    route().with_surfaces(vec![(0.0, 1.0e5, ocw_world::Surface::Gravel)])
                } else {
                    route()
                };
                let server = GameServer::new(course.clone(), ServerConfig::default());
                let profile = RiderProfile::curated(bike, 68.0);
                let client = ClientCore::new(course, "Bike", profile);
                let mut h = Harness::with(server, client);
                let id = h.client.rider_id().expect("joined");
                assert_eq!(h.server.session().rider_profile(id).unwrap(), profile);
                h.ride(250.0, 20.0);
                let server = h.server.session().rider_state(id).unwrap();
                let client = h.client.state();
                assert!(
                    (client.speed - server.speed).abs() < 0.3,
                    "{bike:?} gravel {gravel}: client {} m/s, server {} m/s",
                    client.speed,
                    server.speed
                );
            }
        }
    }

    /// The workshop's bike change (spec §14 Phase 4, 4A, Q1): the server
    /// and the prediction switch together; none in a running event.
    #[test]
    fn a_bike_change_switches_server_and_prediction() {
        let mut h = Harness::new(0, true);
        let id = h.client.rider_id().unwrap();
        let look = RiderLook {
            frame: ocw_core::Rgb(0x1E88E5),
            ..Default::default()
        };
        assert!(!h.client.bike_change_waits());
        let msg = h
            .client
            .change_bike("mtb", ProfileId::Mountain, look, &["tyres.mtb.xc".into()]);
        h.send(&msg);
        let p = h.server.session().rider_profile(id).unwrap();
        assert_eq!(p.bike, ProfileId::Mountain);
        // The XC tyres count (spec 4G): server and prediction alike.
        assert!(p.crr < RiderProfile::curated(ProfileId::Mountain, 75.0).crr);
        assert_eq!(h.client.effective_profile(), p);
        assert_eq!(h.client.profile().bike, ProfileId::Mountain);
        h.ride(250.0, 10.0);
        let server = h.server.session().rider_state(id).unwrap();
        assert!((h.client.state().speed - server.speed).abs() < 0.3);
        let view = h.client.view(h.time_s, 1.0);
        assert_eq!(view[0].bike, ProfileId::Mountain);
        assert_eq!(view[0].look, Some(look));
    }

    /// Hearts (spec §14 Phase 4, 4E): the server's running total reaches
    /// the client; virtual power is flagged and earns none.
    #[test]
    fn hearts_come_from_the_server_and_not_from_virtual_power() {
        let mut h = Harness::new(0, true);
        assert!(!h.client.virtual_power());
        h.ride(400.0, 40.0);
        let real = h.client.server_hearts();
        assert!(real >= 1, "{real}");
        // The trainer is gone, the virtual trainer rides instead.
        h.client.power_source_lost();
        h.client.set_virtual_device(true);
        assert!(h.client.virtual_power());
        h.ride(400.0, 40.0);
        assert_eq!(
            h.client.server_hearts(),
            real,
            "virtual power earns nothing"
        );
        h.client.set_virtual_device(false);
        h.client.set_key_power(100.0);
        assert!(h.client.virtual_power(), "keyboard power is virtual");
    }

    /// The own look goes out in the hello; the others' looks come back in
    /// the snapshots and reach the render view with their bikes.
    #[test]
    fn looks_reach_the_view() {
        let server = GameServer::new(
            route(),
            ServerConfig {
                bots: 3,
                ..Default::default()
            },
        );
        let look = RiderLook {
            frame: ocw_core::Rgb(0x00FF00),
            ..Default::default()
        };
        let client = ClientCore::new(
            route(),
            "Styled",
            RiderProfile::curated(ProfileId::TimeTrial, 75.0),
        )
        .with_look(look);
        let mut h = Harness::with(server, client);
        h.ride(150.0, 2.0);
        let view = h.client.view(h.time_s, 1.0);
        assert_eq!(view[0].look, Some(look));
        assert_eq!(view[0].bike, ProfileId::TimeTrial);
        let others: Vec<_> = view[1..].iter().map(|r| (r.bike, r.look)).collect();
        assert_eq!(others.len(), 3);
        for (i, (bike, look)) in others.iter().enumerate() {
            let (b, l) = ocw_server::bot_bike(i as u32);
            assert_eq!((*bike, *look), (b, Some(l)));
        }
    }

    /// 4S F5 at the app layer: the bots of a local ride arrive in the
    /// render view with their characters, exactly half of them female
    /// (odd and even fields), each the shared helper's seeded look, and
    /// with the bike profile of their number whatever the look (2.5).
    #[test]
    fn a_local_rides_bots_are_half_female_in_the_view() {
        use ocw_core::looks::{self, Group};
        for n in [4u32, 7, 10] {
            let server = GameServer::new(
                route(),
                ServerConfig {
                    bots: n,
                    ..Default::default()
                },
            );
            let client = ClientCore::new(route(), "Ada Rider", RiderProfile::default());
            let mut h = Harness::with(server, client);
            h.ride(150.0, 2.0);
            let view = h.client.view(h.time_s, 1.0);
            let others: Vec<_> = view[1..].iter().collect();
            assert_eq!(others.len(), n as usize);
            let mut women = 0;
            for (i, r) in others.iter().enumerate() {
                let look = r.look.expect("a bot's look");
                let female = looks::reads_female(&look.character);
                assert_eq!(female, looks::female(Group::Bots, i as u32), "bot {i}");
                assert_eq!(look.character, looks::member(Group::Bots, i as u32));
                if female {
                    women += 1;
                    assert!(look.design.cut.women_on(look.character.base));
                }
                assert_eq!(r.bike, ocw_server::bot_bike(i as u32).0);
            }
            assert!(
                women == n / 2 || women == n.div_ceil(2),
                "{n} bots: {women} women"
            );
        }
    }

    /// Setting `controls.autodrive off`: the ride starts with lean steering.
    #[test]
    fn autodrive_can_be_off_at_the_start() {
        let server = GameServer::new(route(), ServerConfig::default());
        let client = ClientCore::new(route(), "Manual", RiderProfile::default())
            .with_autodrive_at_start(false);
        let mut h = Harness::with(server, client);
        assert!(!h.client.autodrive());
        h.ride(200.0, 1.0);
        assert!(!h.client.autodrive());
        assert!(Harness::new(0, false).client.autodrive());
    }

    #[test]
    fn device_samples_have_increasing_sequence_numbers() {
        let mut c = ClientCore::new(route(), "A", RiderProfile::default());
        for i in 1..=3u32 {
            let bytes = c.on_device_event(power(150.0, f64::from(i))).unwrap();
            match ocw_protocol::decode_client(&bytes).unwrap() {
                C::Sample(s) => {
                    assert_eq!(s.seq, i);
                    assert_eq!(s.power_w, Some(150.0));
                }
                other => panic!("unexpected {other:?}"),
            }
        }
        assert_eq!(c.stats().samples_out, 3);
        assert!(
            c.on_device_event(DeviceEvent::HeartRate {
                bpm: 120.0,
                timestamp: Duration::ZERO,
            })
            .is_none()
        );
        // Heart rate is sent along with the next power sample.
        let bytes = c.on_device_event(power(150.0, 4.0)).unwrap();
        match ocw_protocol::decode_client(&bytes).unwrap() {
            C::Sample(s) => assert_eq!(s.heart_rate_bpm, Some(120.0)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(c.on_device_event(DeviceEvent::Disconnected).is_none());
        // 0 bpm: the strap has none now (an ANT+ strap gone stale).
        c.on_device_event(DeviceEvent::HeartRate {
            bpm: 0.0,
            timestamp: Duration::ZERO,
        });
        assert_eq!(c.heart_rate_bpm(), None);
    }

    /// A cadence sensor's cadence replaces the power events' one; lost, the
    /// ride has none (no frozen value); the wheel speed and the sensors'
    /// info are kept (spec 14 Phase 17, 17E / A6).
    #[test]
    fn cadence_sensors_speed_and_sensor_info() {
        let mut c = ClientCore::new(route(), "A", RiderProfile::default());
        let cadence_of = |bytes: Vec<u8>| match ocw_protocol::decode_client(&bytes).unwrap() {
            C::Sample(s) => s.cadence_rpm,
            other => panic!("unexpected {other:?}"),
        };
        let power = |w: f64, rpm: Option<f64>| DeviceEvent::Power {
            watts: w,
            cadence_rpm: rpm,
            timestamp: Duration::ZERO,
        };
        assert_eq!(
            cadence_of(c.on_device_event(power(200.0, Some(70.0))).unwrap()),
            Some(70.0)
        );
        assert!(!c.cadence_from_sensor());
        assert!(
            c.on_device_event(DeviceEvent::Cadence {
                rpm: 92.0,
                timestamp: Duration::ZERO
            })
            .is_none()
        );
        assert!(c.cadence_from_sensor());
        assert_eq!(
            cadence_of(c.on_device_event(power(200.0, Some(70.0))).unwrap()),
            Some(92.0),
            "the sensor's, not the trainer's"
        );
        c.cadence_sensor_lost(true);
        assert_eq!(
            cadence_of(c.on_device_event(power(200.0, Some(70.0))).unwrap()),
            None
        );
        c.cadence_sensor_lost(false);
        assert_eq!(
            cadence_of(c.on_device_event(power(200.0, Some(70.0))).unwrap()),
            Some(70.0)
        );
        // The wheel speed with the bike's wheel (road: 2105 mm), then the
        // rider's.
        assert_eq!(c.wheel_mm(), 2105);
        c.on_device_event(DeviceEvent::WheelSpeed {
            revs_per_s: 4.0,
            timestamp: Duration::ZERO,
        });
        assert!((c.sensor_speed_mps().unwrap() - 8.42).abs() < 1e-9);
        c.set_wheel_mm(Some(2000));
        assert!((c.sensor_speed_mps().unwrap() - 8.0).abs() < 1e-9);
        c.set_wheel_mm(Some(0));
        assert_eq!(c.wheel_mm(), 2105);
        // Sensor info: one per sensor, the newest kept.
        let src = ocw_devices::SensorSource::AntPlus {
            device_type: 11,
            device_number: 4004,
            trans_type: 5,
        };
        let mut i = ocw_devices::SensorInfo::new(src);
        c.on_device_event(DeviceEvent::Info(i));
        i.battery_volts = Some(3.1);
        c.on_device_event(DeviceEvent::Info(i));
        assert_eq!(c.sensors(), [i]);
    }

    /// Desktop client ↔ server through the real protocol (spec §14, Phase 1).
    #[test]
    fn prediction_tracks_server_over_a_long_ride() {
        let mut h = Harness::new(3, false);
        h.ride(250.0, 60.0);
        let own = h.client.rider_id().unwrap();
        let server = h.server.session().rider_state(own).unwrap();
        let predicted = h.client.state();
        assert!(
            predicted.distance > 300.0,
            "rode {:.0} m",
            predicted.distance
        );
        // Same physics on both sides: only quantization and the sub-snapshot
        // tick offset remain.
        assert!(
            (server.distance - predicted.distance).abs() < 0.5,
            "server {:.2} m, predicted {:.2} m",
            server.distance,
            predicted.distance
        );
        assert!(h.client.prediction_error().abs() < 0.5);
        assert!(h.client.stats().snapshots >= 590);
        assert_eq!(h.client.stats().malformed, 0);
    }

    #[test]
    fn view_contains_local_rider_first_and_interpolated_bots() {
        let mut h = Harness::new(3, false);
        h.ride(200.0, 5.0);
        let view = h.client.view(h.time_s, 1.0);
        assert_eq!(view.len(), 4);
        assert!(view[0].is_local && view[0].name == "Tester");
        assert_eq!(view.iter().filter(|r| r.is_local).count(), 1);
        for bot in &view[1..] {
            assert!(!bot.name.is_empty());
            assert!(bot.state.distance > 0.0);
            assert!(bot.power_w > 0.0);
        }
    }

    /// The riders and paths filled into the last frame's lists are those
    /// of a fresh view, frame after frame – with riders who left and came,
    /// and after someone changed the list in between (the drawn frame moves
    /// the paths, the character page the own rider's parts; O7).
    #[test]
    fn a_view_filled_in_place_is_a_fresh_one() {
        let mut h = Harness::free(4);
        let mut riders = Vec::new();
        let mut paths = BTreeMap::new();
        let mut sizes = std::collections::BTreeSet::new();
        for frame in 0..400 {
            h.ride(220.0, 0.1);
            match frame {
                // A rider the client no longer hears of, and one back.
                100 => h.client.free.as_mut().unwrap().others.pop_first(),
                200 => {
                    let me = h.client.rider_id.take();
                    h.client.view_into(h.time_s, 0.5, &mut riders);
                    assert!(riders.is_empty(), "nobody before the welcome");
                    h.client.rider_id = me;
                    None
                }
                _ => None,
            };
            h.client.view_into(h.time_s, 0.5, &mut riders);
            let fresh = h.client.view(h.time_s, 0.5);
            assert_eq!(format!("{riders:?}"), format!("{fresh:?}"), "{frame}");
            h.client.paths_into(&mut paths);
            let now = h.client.paths();
            assert!(paths.keys().eq(now.keys()), "{frame}");
            assert!(
                paths
                    .values()
                    .zip(now.values())
                    .all(|(a, b)| Arc::ptr_eq(a, b)),
                "{frame}"
            );
            sizes.insert((riders.len(), paths.len()));
            if frame % 7 == 0 {
                riders[0].parts.push("helmet.off".into());
                riders[0].name.push('!');
                let copy = Arc::new((**paths.values().next().unwrap()).clone());
                *paths.values_mut().next().unwrap() = copy;
            }
        }
        assert!(sizes.len() > 1, "riders left or came: {sizes:?}");
        // No free ride (or no welcome) any more: no paths.
        h.client.free = None;
        h.client.paths_into(&mut paths);
        assert!(paths.is_empty());
    }

    /// Restart on a server (spec 6.1 *Restart on a server*): the server
    /// puts the rider back at its start place, the client's prediction is
    /// there at once (and agrees with the server after), the app is told
    /// (a new recording), and another client sees a teleport: the rider is
    /// drawn where it was or at the start, never anywhere between.
    #[test]
    fn a_restart_on_a_server_goes_to_the_start_and_the_others_see_a_teleport() {
        let mut h = Harness::free(0);
        let net = h.client.free.as_ref().unwrap().net.clone();
        let wconn = h.server.connect();
        let mut w = ClientCore::free_ride(net, "Watcher", RiderProfile::default());
        for r in h.server.handle(wconn, &w.hello()) {
            w.on_server_message(&r, 0.0);
        }
        assert!(h.client.restart_supported());
        let own = h.client.rider_id().unwrap();
        let start = h.client.track().sample(h.client.state().distance).position;
        // Where the watcher draws the restarting rider (x, z).
        let drawn = |w: &ClientCore, t: f64| -> Option<[f64; 2]> {
            let v = w.view(t, 0.0);
            let r = v.iter().find(|r| r.id == own)?;
            let p = w.free.as_ref()?.others.get(&own)?;
            let at = p
                .sample(r.state.distance)
                .offset_position(r.state.lateral_offset);
            Some([at[0], at[2]])
        };
        let mut far = None;
        let mut restarted_at = None;
        let mut seen = Vec::new();
        for i in 0..(70 * ocw_core::SIM_TICK_HZ) {
            let t = h.time_s;
            if (t * 4.0).fract() < 1e-9
                && let Some(sample) = h.client.on_device_event(power(300.0, t))
            {
                h.send(&sample);
            }
            if i == 40 * ocw_core::SIM_TICK_HZ {
                far = drawn(&w, t);
                let msg = h.client.restart_message().unwrap();
                let replies = h.server.handle(h.conn, &msg);
                assert_eq!(replies.len(), 1);
                h.receive(&replies[0]);
                restarted_at = Some(t);
            }
            for msg in h.server.tick() {
                h.receive(&msg);
                w.on_server_message(&msg, t);
            }
            h.client.predict_step();
            w.predict_step();
            if let Some(r0) = restarted_at
                && t < r0 + 2.0
            {
                seen.extend(drawn(&w, t));
            }
            h.time_s = ((t + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
        }
        assert!(
            h.notices
                .iter()
                .any(|n| matches!(n, Notice::CommandResult(t) if t.contains("restarted"))),
            "{:?}",
            h.notices
        );
        assert_eq!(
            h.notices
                .iter()
                .filter(|n| matches!(n, Notice::Restarted))
                .count(),
            1
        );
        let far = far.expect("drawn before the restart");
        let start = [start[0], start[2]];
        let d = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).hypot(a[1] - b[1]);
        assert!(d(far, start) > 200.0, "rode away first: {far:?}");
        // Never between the two places (a slide would pass through them).
        for p in &seen {
            assert!(
                d(*p, far) < 30.0 || d(*p, start) < 30.0,
                "drawn between the places: {p:?} (was {far:?}, start {start:?})"
            );
        }
        // At the start soon after, and riding on from there.
        assert!(seen.iter().any(|p| d(*p, start) < 10.0));
        // The prediction agrees with the server after the restart.
        let server = h.server.session().rider_state(own).unwrap();
        assert!(
            (server.distance - h.client.state().distance).abs() < 0.5,
            "server {server:?}, client {:?}",
            h.client.state()
        );
        assert!(
            server.distance > 50.0 && server.distance < 1000.0,
            "{server:?}"
        );
        assert_eq!(h.server.session().restarts(own), 1);
    }

    /// Spec 3.2 *Climbing next to the distance*: the HUD's climbing is the
    /// gain of the road ridden (the route's profile from the start to the
    /// rider, with the same hysteresis), the FIT file's total ascent of
    /// the same ride agrees with it, and a restart starts it over.
    #[test]
    fn the_climbing_follows_the_road_ridden_agrees_with_the_fit_and_restarts() {
        let server = GameServer::new(
            Route::test_hills(),
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        let client = ClientCore::new(Route::test_hills(), "Tester", RiderProfile::default());
        let mut h = Harness::with(server, client);
        let mut rec = crate::recording::RideRecorder::new("Test Hills");
        assert_eq!(h.client.climbing_m(), 0.0);
        for _ in 0..240 {
            h.ride(320.0, 1.0);
            crate::recording::observe_client(&mut rec, &h.client, h.time_s, 1_762_862_400);
        }
        let ridden = h.client.state().distance;
        assert!(ridden > 1000.0, "{ridden}");
        // The road's own gain over the stretch ridden, metre by metre.
        let route = Route::test_hills();
        let mut want = ocw_fit::Ascent::new();
        for i in 0..=(ridden as usize) {
            want.push(route.sample(i as f64).position[1]);
        }
        let got = h.client.climbing_m();
        assert!(want.gain_m() > 10.0, "a hilly stretch: {}", want.gain_m());
        assert!(
            (got - want.gain_m()).abs() < 1.5,
            "HUD {got} m, road {} m",
            want.gain_m()
        );
        // The FIT summary of the recording: the same climbing.
        let fit = ocw_fit::Summary::of(rec.records()).ascent_m;
        assert!((fit - got).abs() < 1.5, "FIT {fit} m, HUD {got} m");
        // The view carries it to the HUD.
        let mut view = ocw_render::RideView::new(Route::test_hills());
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            0.0,
            0.0,
            Default::default(),
            false,
        );
        assert_eq!(view.climbing_m, Some(got));
        // A restart: back to the start, the climbing starts over.
        let msg = h.client.restart_message().unwrap();
        h.send(&msg);
        h.ride(320.0, 1.0);
        assert!(h.notices.iter().any(|n| matches!(n, Notice::Restarted)));
        assert!(h.client.state().distance < 100.0);
        assert!(h.client.climbing_m() < 1.0, "{}", h.client.climbing_m());
    }

    /// Regression (the desktop test under load): a restart asked for right
    /// after the Welcome, before the first snapshot, is still noticed (the
    /// first snapshot already counts it).
    #[test]
    fn a_restart_before_the_first_snapshot_is_noticed() {
        let mut h = Harness::new(0, false);
        assert!(h.client.restart_supported());
        assert_eq!(h.client.stats().snapshots, 0);
        let msg = h.client.restart_message().unwrap();
        h.send(&msg);
        h.ride(0.0, 1.0);
        assert!(
            h.notices.iter().any(|n| matches!(n, Notice::Restarted)),
            "{:?}",
            h.notices
        );
    }

    /// A rejoin after a restart (spec 6.2 *Rejoin*, 6.1 *Restart on a
    /// server*): the server keeps the rider with its restart count, so the
    /// resumed ride is not taken for another restart (no new recording, no
    /// jump); a restart after the rejoin still is one.
    #[test]
    fn a_rejoin_after_a_restart_is_no_new_restart() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 1.0);
        let msg = h.client.restart_message().unwrap();
        h.send(&msg);
        h.ride(250.0, 2.0);
        let restarted = |h: &Harness| {
            h.notices
                .iter()
                .filter(|n| matches!(n, Notice::Restarted))
                .count()
        };
        assert_eq!(restarted(&h), 1);
        let own = h.client.rider_id().unwrap();
        assert!(h.client.rejoin_token().is_some());
        // The connection is lost; the client joins again with its token.
        h.conn = h.server.connect();
        let hello = h.client.hello();
        h.send(&hello);
        assert!(h.client.resumed(), "{:?}", h.notices);
        assert_eq!(h.client.rider_id(), Some(own));
        h.ride(250.0, 2.0);
        assert_eq!(
            restarted(&h),
            1,
            "the rejoin is no restart: {:?}",
            h.notices
        );
        assert_eq!(h.server.session().restarts(own), 1);
        let msg = h.client.restart_message().unwrap();
        h.send(&msg);
        h.ride(250.0, 2.0);
        assert_eq!(restarted(&h), 2);
        assert!(
            h.client.rejoin_token().is_some(),
            "the token survives a restart"
        );
    }

    /// An older server (no `ride_restart` in the Welcome) cannot restart a
    /// ride: nothing is sent, the rider is told what to do instead.
    #[test]
    fn an_older_server_cannot_restart_and_the_rider_is_told() {
        let mut c = ClientCore::new(route(), "Tester", RiderProfile::default());
        assert!(c.restart_message().is_err(), "not joined");
        let welcome = encode(&ocw_protocol::server_message(S::Welcome(v1::Welcome {
            protocol_version: ocw_protocol::PROTOCOL_VERSION,
            rider_id: 1,
            route_id: route().id().into(),
            ride_restart: false,
            ..Default::default()
        })));
        c.on_server_message(&welcome, 0.0);
        assert!(c.rider_id().is_some());
        assert!(!c.restart_supported());
        let e = c.restart_message().unwrap_err();
        assert!(e.contains("older") && e.contains("join again"), "{e}");
    }

    /// Spec 5.1: the rider is told when the server rides another physics
    /// model; a server without the field (model 0 = model 1) is not.
    #[test]
    fn a_server_with_another_physics_model_is_noted() {
        for (sent, differs) in [
            (0, ocw_sim::physics::MODEL_VERSION != 1),
            (ocw_sim::physics::MODEL_VERSION, false),
            (ocw_sim::physics::MODEL_VERSION + 1, true),
        ] {
            let mut c = ClientCore::new(route(), "Tester", RiderProfile::default());
            assert_eq!(c.physics_note(), None, "not joined");
            let welcome = encode(&ocw_protocol::server_message(S::Welcome(v1::Welcome {
                protocol_version: ocw_protocol::PROTOCOL_VERSION,
                rider_id: 1,
                route_id: route().id().into(),
                physics_model: sent,
                ..Default::default()
            })));
            c.on_server_message(&welcome, 0.0);
            let note = c.physics_note();
            assert_eq!(note.is_some(), differs, "{sent}: {note:?}");
            assert!(note.is_none_or(|n| n.starts_with("physics differs")));
        }
    }

    #[test]
    fn teleport_snaps_prediction_on_next_snapshot() {
        let mut h = Harness::new(0, true);
        h.ride(200.0, 1.0);
        let cmd = encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(2000.0)),
        })));
        h.send(&cmd);
        assert!(
            matches!(h.notices.last(), Some(Notice::CommandResult(m)) if !m.starts_with("error"))
        );
        h.ride(200.0, 0.2);
        assert!((h.client.state().distance - 2000.0).abs() < 5.0);
    }

    /// A second world asked for while the first one loads is refused by
    /// itself; the first one's failure is still told as a refused world,
    /// and a later refusal of another command is not.
    #[test]
    fn each_refused_world_request_is_told_as_one() {
        let mut c = ClientCore::new(route(), "Tester", RiderProfile::default());
        c.asked_world();
        c.asked_world();
        let mut told =
            |ok, m: &str| c.on_server_message(&ocw_server::result_message(ok, m.to_string()), 0.0);
        assert!(matches!(
            told(true, "the server loads Streamtown ..."),
            Some(Notice::CommandResult(_))
        ));
        for why in ["another world is being loaded", "damaged file"] {
            let n = told(false, why);
            assert!(
                matches!(&n, Some(Notice::WorldRefused(m)) if m == why),
                "{why}"
            );
        }
        let n = told(false, "unknown weather");
        assert!(matches!(&n, Some(Notice::CommandResult(m)) if m.starts_with("error")));
    }

    #[test]
    fn dev_commands_are_refused_by_a_public_server() {
        let mut h = Harness::new(0, false);
        let cmd = encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(2000.0)),
        })));
        h.send(&cmd);
        assert!(
            matches!(h.notices.last(), Some(Notice::CommandResult(m)) if m.starts_with("error"))
        );
        assert!(!h.client.dev_commands_allowed(), "the welcome says so");
        let local = Harness::new(0, true);
        assert!(local.client.dev_commands_allowed());
    }

    #[test]
    fn prediction_is_continuous_across_the_loop_seam() {
        let mut h = Harness::new(0, true);
        let len = h.client.route().length();
        let cmd = encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(len - 20.0)),
        })));
        h.send(&cmd);
        h.ride(300.0, 0.2);
        let mut last = h.client.state().distance;
        for _ in 0..30 {
            h.ride(300.0, 0.5);
            let d = h.client.state().distance;
            // Never jumps backwards or by more than a few metres per step.
            assert!(d >= last && d - last < 10.0, "{last:.2} -> {d:.2}");
            last = d;
        }
        assert!(last > len, "crossed the seam: {last:.1} of {len:.1} m");
        // Rendering wraps the cumulative distance onto the loop.
        let p = h.client.route().sample(last).position;
        let q = h.client.route().sample(last - len).position;
        assert!((p[0] - q[0]).abs() < 1e-6 && (p[2] - q[2]).abs() < 1e-6);
    }

    #[test]
    fn rejection_and_malformed_messages_are_reported() {
        let mut c = ClientCore::new(route(), "A", RiderProfile::default());
        assert_eq!(c.on_server_message(&[0xff, 0x01], 0.0), None);
        assert_eq!(c.stats().malformed, 1);
        let reject = encode(&ocw_protocol::server_message(S::Reject(v1::Reject {
            reason: "full".into(),
            auth: false,
            name_taken: false,
            full: false,
        })));
        assert_eq!(
            c.on_server_message(&reject, 0.0),
            Some(Notice::Rejected("full".into()))
        );
        assert!(c.rider_id().is_none());
    }

    /// The real wiring: client core ↔ `LocalServer` thread ↔ virtual trainer thread.
    #[test]
    fn rides_against_threaded_local_server_and_virtual_trainer() {
        use ocw_devices::{DeviceBackend, VirtualTrainer};
        use std::time::Instant;

        let server = ocw_server::local::LocalServer::spawn(route(), 2, 0.0).unwrap();
        let trainer = VirtualTrainer::new(300.0).start().unwrap();
        let mut client = ClientCore::new(route(), "Live", RiderProfile::default());
        server.to_server.send(client.hello()).unwrap();
        let start = Instant::now();
        let mut next_tick = 0.0;
        while start.elapsed() < Duration::from_millis(1500) {
            let now = start.elapsed().as_secs_f64();
            for e in trainer.events.try_iter() {
                if let Some(sample) = client.on_device_event(e) {
                    server.to_server.send(sample).unwrap();
                }
            }
            for msg in server.from_server.try_iter() {
                client.on_server_message(&msg, now);
            }
            while next_tick <= now {
                client.predict_step();
                next_tick += ocw_core::SIM_DT;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = trainer.commands.send(ocw_devices::DeviceCommand::Shutdown);
        assert!(client.rider_id().is_some());
        assert!(client.power_w() > 250.0);
        assert!(client.stats().snapshots >= 10);
        assert!(client.state().distance > 0.5);
        assert_eq!(client.view(start.elapsed().as_secs_f64(), 1.0).len(), 3);
    }

    /// Drafting a bot: the client predicts the server's drafting, so the
    /// prediction stays close (spec §5.2).
    #[test]
    fn prediction_includes_drafting() {
        let mut h = Harness::new(1, true);
        let bot = h
            .server
            .session()
            .snapshot()
            .into_iter()
            .find(|r| Some(r.id) != h.client.rider_id())
            .unwrap();
        // Put the client rider 3 m behind the bot.
        let cmd = encode(&client_message(C::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::TeleportDistanceM(
                bot.state.distance - 3.0,
            )),
        })));
        h.send(&cmd);
        h.ride(220.0, 30.0);
        assert!(
            h.client.prediction_error().abs() < 0.3,
            "error {}",
            h.client.prediction_error()
        );
    }

    /// Renders at 144 Hz with 50 Hz physics steps: the rider must move by
    /// (nearly) the same amount every frame, not in 0-or-1-step jumps
    /// (regression test for the bouncing rider and scenery).
    #[test]
    fn rendered_motion_is_smooth_between_physics_steps() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 8.0); // get up to speed
        let dt = 1.0 / 144.0;
        let mut acc = 0.0;
        let mut last = None;
        let mut moves = Vec::new();
        for frame in 0..288 {
            acc += dt;
            while acc >= ocw_core::SIM_DT {
                h.client.predict_step();
                acc -= ocw_core::SIM_DT;
            }
            let alpha = acc / ocw_core::SIM_DT;
            let d = h.client.view(h.time_s + f64::from(frame) * dt, alpha)[0]
                .state
                .distance;
            if let Some(prev) = last {
                moves.push(d - prev);
            }
            last = Some(d);
        }
        let mean = moves.iter().sum::<f64>() / moves.len() as f64;
        let (min, max) = moves.iter().fold((f64::INFINITY, 0.0f64), |(lo, hi), m| {
            (lo.min(*m), hi.max(*m))
        });
        assert!(mean > 0.03, "rider should move: {mean}");
        assert!(
            min > mean * 0.8 && max < mean * 1.2,
            "uneven motion per frame: min {min:.4}, mean {mean:.4}, max {max:.4} m"
        );
    }

    /// Steering: the client reacts at once, sends the intent (rate
    /// limited), and the server ends up at the same lateral offset.
    #[test]
    fn steering_is_predicted_and_applied_by_the_server() {
        let mut h = Harness::new(0, false);
        h.ride(200.0, 1.0);
        // The target is the offset from the riding line (spec 5.2.1: the
        // middle of the right lane, 1.75 m on the 7 m test road).
        let line = h.client.riding_line();
        assert!((line - 1.75).abs() < 1e-9, "{line}");
        // Autodrive rides the riding line from the start (its offset 0).
        let off = h.client.lateral_target().expect("set");
        assert_eq!(off, 0.0);
        // The first intent is sent once; unchanged targets are not resent.
        let first = h.client.steer_message(h.time_s).expect("initial intent");
        h.send(&first);
        assert!(h.client.steer_message(h.time_s + 1.0).is_none());
        h.client.steer_to(off - 1.5);
        let msg = h.client.steer_message(h.time_s + 0.1).expect("changed");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Steer(s) => assert_eq!(s.lateral_target_cm, ((off - 1.5) * 100.0).round() as i32),
            other => panic!("unexpected {other:?}"),
        }
        // Rate limited: a further change right away waits.
        h.client.steer_to(off - 1.6);
        assert!(h.client.steer_message(h.time_s + 0.11).is_none());
        let msg = h
            .client
            .steer_message(h.time_s + 0.16)
            .expect("after the interval");
        h.send(&msg);
        h.ride(200.0, 8.0);
        let own = h.client.rider_id().unwrap();
        let server = h.server.session().rider_state(own).unwrap().lateral_offset;
        // Autodrive steers there smoothly (it leans over, it does not slide).
        assert!((server - (line - 1.6)).abs() < 0.1, "server {server}");
        assert!((h.client.state().lateral_offset - server).abs() < 0.05);
        // Never off the road.
        h.client.steer_to(100.0);
        let t = h.client.lateral_target().unwrap();
        assert!(
            (t + line - ocw_sim::physics::lateral_limit(7.0)).abs() < 1e-9,
            "{t}"
        );
    }

    /// Lean steering: the rider turns into a curve and keeps it until
    /// straightened, the same on the client and the server.
    #[test]
    fn lean_steering_rides_a_curve_until_straightened() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 4.0);
        let start = h.client.state().lateral_offset;
        let own = h.client.rider_id().unwrap();
        h.client.set_lean(-0.15);
        let msg = h.client.steer_message(h.time_s).expect("lean intent");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Steer(s) => assert!(s.lean_steering && s.lean_mrad == -150, "{s:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        h.ride(250.0, 0.6);
        // Turning left: heading and offset to the left, on both sides.
        let server = h.server.session().rider_state(own).unwrap();
        let client = h.client.state();
        assert!(
            server.heading < -0.05 && server.turn_curvature < 0.0,
            "{server:?}"
        );
        assert!(server.lateral_offset < start - 0.2, "{server:?}");
        assert!(
            (client.heading - server.heading).abs() < 0.05,
            "{client:?} vs {server:?}"
        );
        assert!((client.lateral_offset - server.lateral_offset).abs() < 0.3);
        // Upright on the curving loop: nobody steers the bends, so the
        // rider ends up at an edge; client and server agree.
        h.client.set_lean(0.0);
        let msg = h.client.steer_message(h.time_s + 1.0).expect("straighten");
        h.send(&msg);
        h.ride(250.0, 20.0);
        let server = h.server.session().rider_state(own).unwrap();
        let limit = ocw_sim::physics::lateral_limit(7.0);
        assert!(
            (server.lateral_offset.abs() - limit).abs() < 1e-6,
            "{server:?}"
        );
        assert!((h.client.state().lateral_offset - server.lateral_offset).abs() < 0.3);
        // Autodrive brings it back to the riding line (spec 5.2.1: the
        // middle of the right lane, 1.75 m on the 7 m loop).
        h.client.set_autodrive(true);
        assert_eq!(h.client.lean(), None);
        let msg = h.client.steer_message(h.time_s + 2.0).expect("autodrive");
        h.send(&msg);
        h.ride(250.0, 10.0);
        let server = h.server.session().rider_state(own).unwrap();
        assert!((server.lateral_offset - 1.75).abs() < 0.3, "{server:?}");
    }

    /// Regression: leaning hard into the road edge, then holding the other
    /// arrow key stopped the lean at upright, and the rider scraped along
    /// the edge until it nearly stopped. Now the lean goes on to the other
    /// side and the rider leaves the edge, on the client and the server.
    #[test]
    fn steered_into_the_edge_the_rider_steers_back_out() {
        let mut h = Harness::new(0, false);
        // From the middle of the road, as before the riding line (5.2.1).
        h.ride(250.0, 0.5);
        h.client.steer_to(-h.client.riding_line());
        let msg = h.client.steer_message(h.time_s).expect("to the middle");
        h.send(&msg);
        h.ride(250.0, 7.5);
        let own = h.client.rider_id().unwrap();
        let limit = ocw_sim::physics::lateral_limit(7.0);
        let mut lean = -ocw_sim::physics::MAX_STEER_LEAN;
        h.client.set_lean(lean);
        let msg = h.client.steer_message(h.time_s).expect("lean intent");
        h.send(&msg);
        h.ride(250.0, 3.0);
        let server = h.server.session().rider_state(own).unwrap();
        assert!((server.lateral_offset + limit).abs() < 1e-6, "{server:?}");
        let pushed = server.speed;
        // Hold → (frame = tick), as the input system does.
        let mut pause = 0.0;
        for _ in 0..(4 * ocw_core::SIM_TICK_HZ) {
            lean = crate::input::lean_ramp(lean, 1.0, &mut pause, ocw_core::SIM_DT);
            h.client.set_lean(lean);
            if let Some(msg) = h.client.steer_message(h.time_s) {
                h.send(&msg);
            }
            h.ride(250.0, ocw_core::SIM_DT);
        }
        assert!(lean > 0.2, "{lean}");
        let server = h.server.session().rider_state(own).unwrap();
        let client = h.client.state();
        assert!(server.lateral_offset > -limit + 1.0, "{server:?}");
        // Still rolling (scraping on held it near 2 m/s).
        assert!(server.speed > 0.8 * pushed, "{pushed} {server:?}");
        assert!(
            (client.lateral_offset - server.lateral_offset).abs() < 0.3,
            "{client:?} vs {server:?}"
        );
        assert!((client.speed - server.speed).abs() < 0.2);
    }

    /// Wild mode on switches autodrive off (one intent carries both), so
    /// the rider leans off the road; wild off keeps the steering mode.
    #[test]
    fn wild_mode_switches_autodrive_off_and_leaves_the_road() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 4.0);
        let own = h.client.rider_id().unwrap();
        let first = h.client.steer_message(h.time_s).expect("initial intent");
        h.send(&first);
        assert!(h.client.autodrive());
        h.client.set_wild(true);
        assert!(!h.client.autodrive());
        assert_eq!(h.client.lean(), Some(0.0));
        assert!(h.client.steering_status().starts_with("manual | WILD"));
        let msg = h.client.steer_message(h.time_s + 1.0).expect("wild intent");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Steer(s) => assert!(s.wild && s.lean_steering && s.lean_mrad == 0, "{s:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        assert!(h.client.steer_message(h.time_s + 2.0).is_none());
        h.client.set_lean(-0.15);
        let msg = h.client.steer_message(h.time_s + 2.0).expect("lean intent");
        h.send(&msg);
        h.ride(250.0, 3.0);
        let limit = ocw_sim::physics::lateral_limit(7.0);
        let server = h.server.session().rider_state(own).unwrap();
        assert!(server.lateral_offset < -limit - 1.0, "{server:?}");
        assert!((h.client.state().lateral_offset - server.lateral_offset).abs() < 0.3);
        // Autodrive switched on in wild mode leaves wild mode and steers
        // back onto the road (v9.77, the test ride's bug: "once in wild
        // mode, i can't turn autodrive back on"): no sideways jump, the
        // intents stay wild until the rider is on the road.
        h.client.set_autodrive(true);
        assert!(h.client.autodrive() && !h.client.wild());
        assert!(!h.client.steering_status().contains("WILD"));
        let msg = h.client.steer_message(h.time_s + 3.0).expect("autodrive");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Steer(s) => assert!(s.wild && !s.lean_steering, "{s:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        let mut was = server.lateral_offset;
        let mut sent_tame = false;
        for i in 0..80 {
            h.ride(250.0, 0.1);
            if let Some(m) = h.client.steer_message(h.time_s + 4.0 + f64::from(i)) {
                if let C::Steer(s) = ocw_protocol::decode_client(&m).unwrap() {
                    sent_tame |= !s.wild;
                }
                h.send(&m);
            }
            let now = h.server.session().rider_state(own).unwrap().lateral_offset;
            assert!((now - was).abs() < 0.5, "a jump {was} -> {now}");
            was = now;
        }
        assert!(sent_tame, "wild mode ended on the road");
        let server = h.server.session().rider_state(own).unwrap();
        assert!(server.lateral_offset.abs() <= limit + 0.05, "{server:?}");
        assert!((h.client.state().lateral_offset - server.lateral_offset).abs() < 0.3);
        // Manual steering stays manual when wild mode goes off.
        h.client.set_wild(true);
        h.client.set_lean(0.1);
        h.client.set_wild(false);
        assert_eq!(h.client.lean(), Some(0.1));
    }

    /// The menu holds autodrive (spec §3.2.1): manual steering with a lean
    /// would leave the road while the rider looks at the menu.
    #[test]
    fn menu_holds_autodrive_and_restores_manual_steering() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 2.0);
        let own = h.client.rider_id().unwrap();
        h.client.set_lean(0.2);
        let msg = h.client.steer_message(h.time_s).expect("lean intent");
        h.send(&msg);
        h.ride(250.0, 0.5);
        h.client.hold_steering();
        assert!(h.client.autodrive() && h.client.steering_held());
        assert!(h.client.steering_status().starts_with("autodrive (menu)"));
        let msg = h
            .client
            .steer_message(h.time_s + 1.0)
            .expect("autodrive intent");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Steer(s) => assert!(!s.lean_steering && !s.wild, "{s:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        // Held twice (menu reopened from a sub page): the first mode stays.
        h.client.hold_steering();
        // The ride goes on: power samples still reach the server, the rider
        // rides on and stays on the road.
        let d0 = h.server.session().rider_state(own).unwrap().distance;
        assert!(
            h.client
                .on_device_event(power(250.0, h.time_s + 0.1))
                .is_some()
        );
        h.ride(250.0, 10.0);
        let st = h.server.session().rider_state(own).unwrap();
        assert!(st.distance - d0 > 50.0, "{st:?}");
        let limit = ocw_sim::physics::lateral_limit(7.0);
        assert!(st.lateral_offset.abs() <= limit + 0.05, "{st:?}");
        assert!((h.client.state().lateral_offset - st.lateral_offset).abs() < 0.1);
        // Closed: manual again, upright.
        h.client.release_steering();
        assert!(!h.client.steering_held());
        assert_eq!(h.client.lean(), Some(0.0));
        assert!(h.client.steering_status().starts_with("manual"));
        // Released twice: nothing more happens.
        h.client.set_lean(0.1);
        h.client.release_steering();
        assert_eq!(h.client.lean(), Some(0.1));
    }

    #[test]
    fn menu_keeps_the_autodrive_line_and_restores_wild_mode() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 2.0);
        // Autodrive on its own line: unchanged by the menu.
        h.client.steer_to(1.0);
        h.client.hold_steering();
        assert_eq!(h.client.lateral_target(), Some(1.0));
        h.client.release_steering();
        assert!(h.client.autodrive());
        assert_eq!(h.client.lateral_target(), Some(1.0));
        // The menu holds the line but never resumes guidance.
        h.client.set_wild(true);
        h.client.hold_steering();
        assert!(h.client.wild() && h.client.autodrive());
        let limit = ocw_sim::physics::lateral_limit(7.0);
        assert!(h.client.lateral_target().unwrap().abs() <= limit);
        h.client.release_steering();
        assert!(h.client.wild() && !h.client.autodrive());
        // Autodrive in wild mode leaves wild mode (v9.77): the menu keeps it.
        h.client.set_autodrive(true);
        assert!(!h.client.wild() && h.client.autodrive());
        h.client.hold_steering();
        h.client.release_steering();
        assert!(!h.client.wild() && h.client.autodrive());
    }

    /// While the menu is open the next junction takes its default exit.
    #[test]
    fn menu_resets_the_junction_choice_to_the_default_exit() {
        let mut h = Harness::free(0);
        h.ride(250.0, 1.0);
        h.client.turn(1).expect("a junction ahead");
        let msg = h.client.turn_message().expect("turn intent");
        h.send(&msg);
        h.client.hold_steering();
        // Taking back the choice is sent to the server.
        let msg = h.client.turn_message().expect("choice taken back");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Turn(t) => assert!(t.exit_edge_id.is_none(), "{t:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        let mut seen = false;
        for _ in 0..500 {
            h.ride(250.0, 0.1);
            if let Some(j) = h.client.junction_view() {
                assert_eq!(j.selected, j.default, "{j:?}");
                seen = true;
            }
        }
        assert!(seen);
        // Straight on through x = 600 m: still on the top row (z = 0).
        let (c, s) = h.positions();
        assert!(c.position[0] > 620.0 && c.position[2].abs() < 6.0, "{c:?}");
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
    }

    /// Down arrow: the brake reaches the server at once and stops the
    /// rider; the prediction brakes too.
    #[test]
    fn braking_stops_the_rider_on_server_and_client() {
        let mut h = Harness::new(0, false);
        h.ride(250.0, 15.0);
        assert!(h.client.state().speed > 5.0);
        let msg = h.client.set_brake(true).expect("brake sent at once");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Sample(s) => assert_eq!(s.brake, Some(true)),
            other => panic!("unexpected {other:?}"),
        }
        assert!(h.client.set_brake(true).is_none(), "unchanged");
        h.send(&msg);
        h.ride(0.0, 5.0);
        let own = h.client.rider_id().unwrap();
        assert_eq!(h.server.session().rider_state(own).unwrap().speed, 0.0);
        assert!(h.client.state().speed < 0.05, "{}", h.client.state().speed);
        // Released: riding again.
        let msg = h.client.set_brake(false).unwrap();
        h.send(&msg);
        h.ride(250.0, 3.0);
        assert!(h.client.state().speed > 1.0);
    }

    /// The soft lock at 0 W (spec 3.2 *Soft lock at 0 W*, decided
    /// 2026-12-21) against the in-memory server, tick by tick: ↓ held from
    /// 150 W ends at 0 W and the rider coasts – never the brake, never the
    /// reverse; pressed again it brakes (gently at first, harder while
    /// held) to a stop on the server and in the prediction; held on it
    /// stays standing, never backing; pressed again at the standstill the
    /// power goes below 0 W and the rider backs at walking pace (≤ 5 km/h,
    /// the prediction agrees, the snapshot's power is negative); ↑ rides
    /// forward at once.
    #[test]
    fn the_soft_lock_stops_brakes_and_then_reverses() {
        use crate::input::{HINT_BRAKE, HINT_REVERSE, KeyPhase, KeyThrottle, ThrottleKeys};
        use ocw_sim::physics::{MIN_POWER_W, REVERSE_MAX_MPS};
        let mut h = Harness::new(0, false);
        let own = h.client.rider_id().unwrap();
        let mut t = KeyThrottle::default();
        let none = ThrottleKeys::default();
        let up = ThrottleKeys {
            up_pressed: true,
            up_held: true,
            ..none
        };
        let down = ThrottleKeys {
            down_pressed: true,
            down_held: true,
            ..none
        };
        let held = ThrottleKeys {
            down_held: true,
            ..none
        };
        // One frame (one tick) with these keys.
        let tick = |h: &mut Harness, t: &mut KeyThrottle, k: ThrottleKeys| {
            let (msgs, _) = t.update(&mut h.client, k, ocw_core::SIM_DT, h.time_s);
            for m in msgs {
                h.send(&m);
            }
            h.ride(0.0, ocw_core::SIM_DT);
        };
        let server = |h: &Harness| h.server.session().rider_state(own).unwrap();
        // 150 W of keys: six steps (each a press and one frame of the
        // ramp).
        for _ in 0..6 {
            tick(&mut h, &mut t, up);
            tick(&mut h, &mut t, none);
        }
        let start_w = h.client.power_w();
        assert!((150.0..=180.0).contains(&start_w), "{start_w}");
        for _ in 0..750 {
            tick(&mut h, &mut t, none);
        }
        assert!(server(&h).speed > 4.0, "{:?}", server(&h));
        // ↓ held for 3 s: down to 0 W and it stays there – coasting.
        tick(&mut h, &mut t, down);
        for _ in 0..150 {
            tick(&mut h, &mut t, held);
            assert!(h.client.power_w() >= 0.0, "never below 0 W");
            assert!(!h.client.braking(), "never the brake");
            assert!(server(&h).speed > 0.0);
        }
        assert_eq!(h.client.power_w(), 0.0);
        assert_eq!(t.phase, KeyPhase::Locked);
        assert!(h.client.power_status(false).contains(HINT_BRAKE));
        let coasting = server(&h).speed;
        assert!(coasting > 2.0, "still rolling: {coasting}");
        // Released, pressed again: the brake – gentle at first, harder
        // while held.
        tick(&mut h, &mut t, none);
        let v0 = server(&h).speed;
        tick(&mut h, &mut t, down);
        for _ in 0..12 {
            tick(&mut h, &mut t, held);
        }
        let v1 = server(&h).speed;
        for _ in 0..25 {
            tick(&mut h, &mut t, held);
        }
        let v2 = server(&h).speed;
        for _ in 0..13 {
            tick(&mut h, &mut t, held);
        }
        let v3 = server(&h).speed;
        assert!(h.client.braking());
        let (early, later) = ((v0 - v1) / 0.26, (v2 - v3) / 0.26);
        assert!(early > 1.2 && early < 3.0, "a gentle start: {early} m/s²");
        assert!(later > early + 0.5, "harder while held: {early} → {later}");
        // Held on: to a stop, and it stays standing – never backing.
        for _ in 0..300 {
            tick(&mut h, &mut t, held);
            assert!(server(&h).speed >= 0.0, "no reverse while held");
            assert!(h.client.state().speed >= 0.0);
        }
        assert_eq!(server(&h).speed, 0.0);
        assert_eq!(t.phase, KeyPhase::Standing);
        assert!(h.client.power_status(false).contains(HINT_REVERSE));
        assert_eq!(h.client.power_w(), 0.0);
        // Released, pressed again at the standstill: the reverse.
        tick(&mut h, &mut t, none);
        assert!(!h.client.braking());
        tick(&mut h, &mut t, down);
        for _ in 0..50 {
            tick(&mut h, &mut t, held);
        }
        assert_eq!(h.client.power_w(), MIN_POWER_W);
        assert!(h.client.reversing());
        for _ in 0..500 {
            tick(&mut h, &mut t, none);
            assert!(
                server(&h).speed >= -REVERSE_MAX_MPS - 1e-9,
                "walking pace at most"
            );
        }
        let at = server(&h);
        assert!((at.speed + REVERSE_MAX_MPS).abs() < 1e-6, "{at:?}");
        let client = h.client.state();
        assert!(
            (client.speed - at.speed).abs() < 0.05,
            "{client:?} vs {at:?}"
        );
        assert!(
            (client.distance - at.distance).abs() < 0.3,
            "{client:?} vs {at:?}"
        );
        let snap = h.server.session().snapshot();
        assert!(snap.iter().any(|r| r.id == own && r.power_w == MIN_POWER_W));
        // ↑: straight to riding forward.
        tick(&mut h, &mut t, up);
        assert!(h.client.power_w() > 0.0, "{}", h.client.power_w());
        tick(&mut h, &mut t, none);
        for _ in 0..5 {
            tick(&mut h, &mut t, up);
            tick(&mut h, &mut t, none);
        }
        for _ in 0..400 {
            tick(&mut h, &mut t, none);
        }
        assert!(server(&h).speed > 1.0, "{:?}", server(&h));
        assert!(h.client.state().speed > 1.0);
    }

    /// The Sharing screen (spec 14 Phase 10, 10D.2): while the desktop
    /// shares its trainer with a browser its own ride pauses – the rider
    /// stops within a few metres and stays, its distance stands still, no
    /// hearts are earned however hard the trainer is pedalled – and
    /// resumes cleanly afterwards.
    #[test]
    fn a_paused_ride_stands_still_earns_nothing_and_resumes() {
        let mut h = Harness::new(0, false);
        h.ride(400.0, 40.0);
        let own = h.client.rider_id().unwrap();
        let hearts = h.client.server_hearts();
        assert!(hearts >= 1, "{hearts}");
        let at = h.client.state().distance;
        let msg = h.client.set_paused(true).expect("sent at once");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Sample(s) => {
                assert_eq!(s.power_w, Some(0.0));
                assert_eq!(s.cadence_rpm, None);
                assert_eq!(s.brake, Some(true));
                assert_eq!(s.virtual_power, Some(true));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(h.client.set_paused(true).is_none(), "unchanged");
        assert!(h.client.paused());
        h.send(&msg);
        // The trainer is still pedalled hard (the browser's ride).
        h.ride(400.0, 6.0);
        let stopped = h.client.state().distance;
        assert!(
            stopped - at < 25.0,
            "stopped within a few metres: {}",
            stopped - at
        );
        assert_eq!(h.server.session().rider_state(own).unwrap().speed, 0.0);
        assert_eq!(h.client.power_w(), 0.0);
        assert_eq!(h.client.cadence_rpm(), None);
        h.ride(400.0, 60.0);
        let server = h.server.session().rider_state(own).unwrap();
        assert!(
            (server.distance - stopped).abs() < 0.01,
            "no distance while paused"
        );
        assert!((h.client.state().distance - stopped).abs() < 0.05);
        assert_eq!(h.client.server_hearts(), hearts, "no hearts while paused");
        // Resumed: riding again, earning again.
        let msg = h.client.set_paused(false).expect("sent at once");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Sample(s) => {
                assert_eq!(s.brake, Some(false));
                assert_eq!(s.virtual_power, Some(false));
            }
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        h.ride(400.0, 40.0);
        assert!(h.client.state().distance > stopped + 100.0);
        assert!(h.client.state().speed > 5.0);
        assert!(h.client.server_hearts() > hearts);
        assert_eq!(h.client.power_w(), 400.0);
    }

    /// The power a sample sends to the server (what its physics rides).
    fn sample_power(msg: &[u8]) -> Option<f32> {
        match ocw_protocol::decode_client(msg).unwrap() {
            C::Sample(s) => s.power_w,
            _ => None,
        }
    }

    /// Runs one frame of the power keys and sends their messages.
    fn press(
        h: &mut Harness,
        keys: &mut crate::input::KeyThrottle,
        k: crate::input::ThrottleKeys,
        now: f64,
    ) -> Option<f64> {
        let (msgs, virtual_w) = keys.update(&mut h.client, k, 0.0, now);
        for m in msgs {
            h.send(&m);
        }
        virtual_w
    }

    fn up() -> crate::input::ThrottleKeys {
        crate::input::ThrottleKeys {
            up_pressed: true,
            ..Default::default()
        }
    }

    fn down() -> crate::input::ThrottleKeys {
        crate::input::ThrottleKeys {
            down_pressed: true,
            ..Default::default()
        }
    }

    /// The user's rule of 2026-12-12 (spec 3.2 *Power source and the power
    /// keys*): the keys' power is added to the trainer's – 100 W on the
    /// KICKR and +100 W of keys ride at 200 W on the server; a trainer
    /// that starts sending starts the keyboard part at 0 W.
    #[test]
    fn the_keys_add_to_the_trainers_power() {
        use crate::input::POWER_STEP_W;
        let mut h = Harness::new(0, false);
        let mut keys = crate::input::KeyThrottle::default();
        // No power device yet: the keys alone.
        press(&mut h, &mut keys, up(), 1.0);
        assert_eq!(h.client.power_w(), POWER_STEP_W);
        // The KICKR starts sending: the keyboard part starts at 0 W.
        h.ride(100.0, 1.0);
        assert_eq!(h.client.key_power_w(), 0.0);
        assert_eq!(h.client.power_w(), 100.0);
        assert!(!h.client.virtual_power(), "the legs alone earn hearts");
        // ↑ four times: +100 W on top of the legs' 100 W.
        for i in 0..4 {
            press(&mut h, &mut keys, up(), 2.0 + f64::from(i));
        }
        assert_eq!(h.client.key_power_w(), 4.0 * POWER_STEP_W);
        let sample = h.client.on_device_event(power(100.0, 7.0)).unwrap();
        assert_eq!(
            sample_power(&sample),
            Some(200.0),
            "the physics rides 200 W"
        );
        assert_eq!(h.client.power_w(), 200.0);
        // The trainer's own power for the workouts (ERG holds on the legs).
        assert_eq!(h.client.own_power_w(), 100.0);
        assert_eq!(h.client.key_power_on_trainer_w(), 100.0);
        // Pedalling harder: still added.
        h.ride(150.0, 1.0);
        assert_eq!(h.client.power_w(), 250.0);
        // ↓ steps the keys' part back to 0 W, never a brake.
        for i in 0..4 {
            press(&mut h, &mut keys, down(), 10.0 + f64::from(i));
            assert!(!h.client.braking());
        }
        assert_eq!(h.client.key_power_w(), 0.0);
        h.ride(150.0, 1.0);
        assert_eq!(h.client.power_w(), 150.0);
        assert_eq!(h.client.key_power_on_trainer_w(), 0.0);
        // Held on: the keys' part stays at 0 W (the soft lock, spec 3.2
        // *Soft lock at 0 W*) – the trainer's own power is never changed.
        let held = crate::input::ThrottleKeys {
            down_held: true,
            ..Default::default()
        };
        for i in 0..14 {
            press(&mut h, &mut keys, held, 20.0 + f64::from(i));
            assert!(!h.client.braking());
        }
        assert_eq!(h.client.key_power_w(), 0.0);
        h.ride(150.0, 1.0);
        assert_eq!(h.client.power_w(), 150.0);
    }

    /// A first ↓ at 0 W of keys never brakes (spec 3.2 *Soft lock at 0
    /// W*): with the trainer pedalled and no keys the press is only the
    /// lock – the rider rolls on and the HUD says how to brake.
    #[test]
    fn a_first_down_at_zero_watts_never_brakes() {
        let mut h = Harness::new(0, false);
        let mut keys = crate::input::KeyThrottle::default();
        h.ride(250.0, 10.0);
        let own = h.client.rider_id().unwrap();
        let held = crate::input::ThrottleKeys {
            down_pressed: true,
            down_held: true,
            ..Default::default()
        };
        press(&mut h, &mut keys, held, 10.0);
        h.ride(250.0, 2.0);
        assert!(!h.client.braking());
        assert!(!h.client.power_status(false).contains("BRAKE"));
        assert!(
            h.client
                .power_status(false)
                .contains(crate::input::HINT_BRAKE)
        );
        assert!(h.server.session().rider_state(own).unwrap().speed > 5.0);
    }

    /// The trainer switched off mid-ride: its last power no longer counts
    /// and the keys set the power; switched on again, the keyboard part is
    /// kept (v9.77: a link that drops and comes back must not take back
    /// the ↑ presses) and added to the trainer's. The HUD says which
    /// source rides.
    #[test]
    fn switching_the_trainer_off_and_on_mid_ride() {
        use crate::power_source::PowerSource;
        let mut h = Harness::new(0, false);
        let mut keys = crate::input::KeyThrottle::default();
        h.ride(200.0, 5.0);
        assert!(h.client.power_status(false).contains("power: trainer"));
        let msg = h.client.power_source_lost().expect("sent at once");
        assert_eq!(sample_power(&msg), Some(0.0));
        assert!(h.client.power_source_lost().is_none(), "once");
        assert_eq!(h.client.power_source(), PowerSource::Keys);
        assert!(h.client.power_status(false).contains("power: keys"));
        press(&mut h, &mut keys, up(), 6.0);
        assert_eq!(h.client.power_w(), crate::input::POWER_STEP_W);
        // The trainer is back: the keys' part is kept.
        let step = crate::input::POWER_STEP_W;
        h.ride(120.0, 1.0);
        assert_eq!(h.client.power_source(), PowerSource::Trainer);
        assert_eq!(h.client.power_w(), 120.0 + step);
        press(
            &mut h,
            &mut keys,
            crate::input::ThrottleKeys::default(),
            8.0,
        );
        assert_eq!(keys.watts, step, "the throttle follows the client");
        press(&mut h, &mut keys, up(), 9.0);
        assert_eq!(h.client.power_w(), 120.0 + 2.0 * step);
        // A late sample of the virtual trainer is not mixed in.
        h.client.set_virtual_device(true);
        assert!(h.client.on_device_event(power(500.0, 10.0)).is_none());
        assert_eq!(h.client.power_w(), 120.0 + 2.0 * step);
    }

    /// Without a trainer ↑ adds to the virtual trainer's power (the show
    /// mode's 500 W) and ↓ takes the keys' part off, then the virtual
    /// trainer's, down to 0 W (the soft lock); the keys' part stops at
    /// 1000 W.
    #[test]
    fn down_reaches_0_w_through_the_virtual_trainers_power() {
        use crate::input::{MAX_KEY_POWER_W, POWER_STEP_W};
        let mut h = Harness::new(0, false);
        let mut keys = crate::input::KeyThrottle::default();
        h.client.set_virtual_device(true);
        h.ride(500.0, 2.0);
        assert_eq!(press(&mut h, &mut keys, up(), 2.0), None);
        assert_eq!(h.client.power_w(), 500.0 + POWER_STEP_W);
        // ↓: the keys' 25 W first, then the virtual trainer's power.
        assert_eq!(press(&mut h, &mut keys, down(), 3.0), None);
        assert_eq!(h.client.power_w(), 500.0);
        assert_eq!(
            press(&mut h, &mut keys, down(), 4.0),
            Some(500.0 - POWER_STEP_W),
            "the app sets the virtual trainer"
        );
        assert_eq!(h.client.power_w(), 500.0 - POWER_STEP_W);
        assert!(!h.client.braking());
        let mut virtual_w = 500.0 - POWER_STEP_W;
        for i in 0..30 {
            if let Some(w) = press(&mut h, &mut keys, down(), 5.0 + f64::from(i)) {
                virtual_w = w;
            }
        }
        assert_eq!(virtual_w, 0.0);
        // The presses past 0 W while rolling only brake for as long as
        // each lasts (spec 3.2 *Soft lock at 0 W*): never below 0 W.
        press(&mut h, &mut keys, Default::default(), 36.0);
        h.ride(0.0, 1.0);
        assert_eq!(h.client.power_w(), 0.0);
        assert!(!h.client.reversing());
        assert!(!h.client.braking());
        for i in 0..50 {
            press(&mut h, &mut keys, up(), 40.0 + f64::from(i));
        }
        assert_eq!(h.client.power_w(), MAX_KEY_POWER_W, "the cap");
    }

    /// A 4 × 4 grid of crossroads 300 m apart (vertex 4·row + col at
    /// x = 300·col, z = 300·row; +z is south).
    fn grid() -> ocw_world::graph::RoadGraph {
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
        RoadGraph {
            edges: pairs
                .iter()
                .enumerate()
                .map(|(k, &(a, b))| Edge {
                    id: EdgeId(9000 + k as u64),
                    from: VertexId(a),
                    to: VertexId(b),
                    points: vec![vertices[a as usize], vertices[b as usize]],
                    class: RoadClass::Tertiary,
                    name: Some(format!("Road {k}")),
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
                .collect(),
            vertices,
            boundary_vertices: Default::default(),
        }
    }

    impl Harness {
        /// Where the local rider is on the client and on the server.
        fn positions(&self) -> (ocw_world::RoutePoint, ocw_world::RoutePoint) {
            let own = self.client.rider_id().unwrap();
            let server = self.server.session().rider_state(own).unwrap();
            (
                self.client.track().sample(self.client.state().distance),
                self.server.session().track(own).sample(server.distance),
            )
        }
    }

    fn close(a: [f64; 3], b: [f64; 3], tol: f64) -> bool {
        (a[0] - b[0]).hypot(a[2] - b[2]) < tol
    }

    /// The path the renderer gets is the same one from frame to frame until
    /// it changes (spec 11.4.2 *Upload pacing*): before each junction it
    /// was copied in every step, so the HUD's look-ahead and the map's
    /// route layer were made again in every frame – the hitches in towns.
    #[test]
    fn the_drawn_path_is_replaced_only_when_it_changes() {
        let mut h = Harness::free(0);
        let own = h.client.rider_id().unwrap();
        let key = |p: &RidePath| (p.first_index(), p.next_index(), p.end_m().to_bits());
        // The view holds the last frame's paths.
        let mut shown: Option<Arc<RidePath>> = None;
        let (mut changes, mut idle) = (0, 0);
        for _ in 0..90 * 10 {
            h.ride(250.0, 0.1);
            let now = h.client.paths().remove(&own).expect("the own path");
            if let Some(before) = &shown
                && !Arc::ptr_eq(before, &now)
            {
                changes += 1;
                idle += i32::from(key(before) == key(&now));
            }
            shown = Some(now);
        }
        assert!(h.client.state().distance > 600.0, "past a junction");
        assert!(changes > 0, "the path went on");
        // The server's confirmation of a lock comes as a path of its own:
        // one more for each change, not one in every frame.
        let real = changes - idle;
        assert!(idle <= real, "{idle} copies without a change, {real} with");
    }

    /// Free ride through two junctions (spec §14, Phase 3): a chosen exit
    /// (right) and then the default (straight on). The client predicts its
    /// path, the server takes the same exits, and both agree.
    #[test]
    fn free_ride_through_junctions_with_a_chosen_and_a_default_exit() {
        let mut h = Harness::free(2);
        h.ride(250.0, 1.0);
        assert!(h.client.is_free_ride());
        let own = h.client.rider_id().unwrap();
        assert!(h.client.paths().contains_key(&own));
        // The junction at x = 600 m is 250 m ahead: no overlay yet, but a
        // pre-selection is allowed.
        assert!(h.client.junction_view().is_none());
        assert!(!h.client.junction_active());
        let said = h.client.turn(1).expect("a junction ahead");
        assert!(said.contains("right"), "{said}");
        let msg = h.client.turn_message().expect("turn intent");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Turn(t) => assert!(t.exit_edge_id.is_some() && t.junction_id == 2, "{t:?}"),
            other => panic!("unexpected {other:?}"),
        }
        h.send(&msg);
        assert!(h.client.turn_message().is_none(), "unchanged");
        let (mut active, mut locked) = (false, false);
        for _ in 0..400 {
            h.ride(250.0, 0.1);
            if let Some(j) = h.client.junction_view() {
                assert!(j.exits[j.selected].angle_deg > 60.0, "{j:?}");
                assert_ne!(j.selected, j.default);
                if j.locked {
                    locked = true;
                    assert!(
                        j.distance_m < ocw_world::path::lock_distance(12.0) + lock_lead_m(12.0)
                    );
                } else {
                    active = true;
                    assert!(j.distance_m <= 150.0 && j.distance_m >= ocw_world::path::LOCK_M - 1.0);
                }
            }
        }
        assert!(active && locked);
        // Turned right: heading south on the x = 600 m road.
        let (c, s) = h.positions();
        assert!(
            (c.position[0] - 600.0).abs() < 4.0 && c.position[2] > 30.0,
            "{c:?}"
        );
        assert!(c.direction[1] > 0.99);
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        // The next junction (x 600, z 300): nothing chosen, straight on.
        h.ride(250.0, 45.0);
        let (c, s) = h.positions();
        assert!(
            (c.position[0] - 600.0).abs() < 4.0 && c.position[2] > 320.0,
            "{c:?}"
        );
        assert!(c.direction[1] > 0.99, "{c:?}");
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        assert!(h.client.prediction_error().abs() < 0.5);
        // Same path on both sides.
        let d = h.client.state().distance;
        let server_path = h.server.session().path(own).unwrap();
        for k in [-150.0, -60.0, 0.0, 20.0] {
            let a = h.client.track().sample(d + k).position;
            let b = server_path.sample(d + k).position;
            assert!(close(a, b, 1e-6), "{k}: {a:?} vs {b:?}");
        }
        // The bots ride their own ways and are drawn.
        assert_eq!(h.client.view(h.time_s, 1.0).len(), 3);
        assert_eq!(h.client.paths().len(), 3);
        assert_eq!(h.client.stats().malformed, 0);
    }

    /// The choice did not reach the server in time: the server's default
    /// applies and corrects the client's predicted path (spec §6.5).
    #[test]
    fn free_ride_late_choice_is_corrected_by_the_server() {
        let mut h = Harness::free(0);
        h.ride(250.0, 1.0);
        h.client.turn(1).unwrap(); // right, but never sent
        h.ride(250.0, 45.0);
        let (c, s) = h.positions();
        // Straight on (east) along the top row, like the server.
        assert!(c.position[0] > 650.0 && c.position[2].abs() < 4.0, "{c:?}");
        assert!(c.direction[0] > 0.99);
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
    }

    /// The wire between an app's client and its server, in ticks each way
    /// (0 / 0: the local server). Messages wait that long.
    #[derive(Default)]
    struct Wire {
        up: usize,
        down: usize,
        tick: usize,
        to_server: std::collections::VecDeque<(usize, Vec<u8>)>,
        to_client: std::collections::VecDeque<(usize, Vec<u8>)>,
    }

    impl Harness {
        /// One tick as the apps run it: the trainer's 4 Hz samples, then
        /// every frame the steering and the exit choice (`send_steer` in
        /// both apps: `steer_message`, `turn_message`), over `wire`; the
        /// server's tick; the prediction.
        fn app_tick(&mut self, wire: &mut Wire, watts: f64) {
            let mut out = Vec::new();
            if (self.time_s * 4.0).fract() < 1e-9
                && let Some(sample) = self.client.on_device_event(power(watts, self.time_s))
            {
                out.push(sample);
            }
            out.extend(self.client.steer_message(self.time_s));
            out.extend(self.client.turn_message());
            for m in out {
                wire.to_server.push_back((wire.tick, m));
            }
            while wire
                .to_server
                .front()
                .is_some_and(|(t, _)| t + wire.up <= wire.tick)
            {
                let (_, m) = wire.to_server.pop_front().unwrap();
                for reply in self.server.handle(self.conn, &m) {
                    wire.to_client.push_back((wire.tick, reply));
                }
            }
            for msg in self.server.tick() {
                wire.to_client.push_back((wire.tick, msg));
            }
            for (c, msg) in self.server.take_directed() {
                if c == self.conn {
                    wire.to_client.push_back((wire.tick, msg));
                }
            }
            while wire
                .to_client
                .front()
                .is_some_and(|(t, _)| t + wire.down <= wire.tick)
            {
                let (_, m) = wire.to_client.pop_front().unwrap();
                self.receive(&m);
            }
            self.client.predict_step();
            self.time_s = ((self.time_s + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
            wire.tick += 1;
        }

        /// Rides like the app until `done` (at most `max_s`): whether it
        /// came, and the largest step of the own rider's drawn place in a
        /// tick (a snap of the path shows as a jump of metres).
        fn app_ride_until(
            &mut self,
            wire: &mut Wire,
            max_s: f64,
            done: &mut dyn FnMut(&Self) -> bool,
        ) -> (bool, f64) {
            let at = |h: &Self| h.client.track().sample(h.client.state().distance).position;
            let mut jump = 0.0f64;
            let mut last = at(self);
            for _ in 0..(max_s / ocw_core::SIM_DT).round() as usize {
                self.app_tick(wire, 250.0);
                let p = at(self);
                jump = jump.max((p[0] - last[0]).hypot(p[2] - last[2]));
                last = p;
                if done(self) {
                    return (true, jump);
                }
            }
            (false, jump)
        }
    }

    /// When the next exit is chosen: while that junction's fan is shown,
    /// or right after the junction before it (a pre-selection, spec 2.2.1;
    /// keys after the lock point, while the locked junction is still
    /// ahead, are refused with a notice since the late lock, v-next).
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum ChooseAt {
        Fan,
        AfterLock,
    }

    /// Bug of 2026-11-30 ("the junction choices did not have an effect"):
    /// two junctions of the grid, right at vertex 2 (600, 0), then left at
    /// vertex 6 (600, 300), chosen with the exit keys' call
    /// (`ClientCore::turn`: Delete / Q and Page Down / E, the D-pad), the
    /// messages sent every frame as the apps do (`send_steer`). The
    /// overlay shows each choice locked, the server takes both exits, the
    /// predicted path agrees and never snaps.
    fn junction_choices_take_effect(wire: &mut Wire, at: ChooseAt) {
        junction_choices_take_effect_on(Harness::free(0), wire, at);
    }

    /// [`junction_choices_take_effect`] on the harness `h`.
    fn junction_choices_take_effect_on(mut h: Harness, wire: &mut Wire, at: ChooseAt) {
        h.client
            .set_snapshot_age((wire.up + wire.down) as f64 / 2.0 * ocw_core::SIM_DT);
        let own = h.client.rider_id().unwrap();
        let case = format!("up {} down {} ticks, {at:?}", wire.up, wire.down);
        let mut jump = 0.0f64;
        let mut ride = |h: &mut Harness, max_s: f64, done: &mut dyn FnMut(&Harness) -> bool| {
            let (ok, j) = h.app_ride_until(wire, max_s, done);
            jump = jump.max(j);
            ok
        };
        let locked = |h: &Harness| h.client.junction_view().is_some_and(|j| j.locked);
        // Junction A (vertex 2): its fan, then Page Down / E: right.
        assert!(
            ride(&mut h, 60.0, &mut |h| h.client.junction_active()),
            "{case}"
        );
        let said = h.client.turn(1).expect("junction A");
        assert!(said.contains("right"), "{case}: {said}");
        // A locks with the right exit.
        assert!(ride(&mut h, 30.0, &mut |h| locked(h)), "{case}");
        let j = h.client.junction_view().unwrap();
        assert!(
            j.exits[j.selected].angle_deg > 60.0,
            "{case}: A locked right: {j:?}"
        );
        if at == ChooseAt::AfterLock {
            // Delete / Q while A is fixed and still ahead: refused, with
            // the reason on the notice line; A keeps its exit.
            let said = h.client.turn(-1).expect("junction A, locked");
            assert!(said.starts_with("Too late"), "{case}: {said}");
            assert_eq!(h.client.notice().as_deref(), Some(said.as_str()), "{case}");
            let j = h.client.junction_view().unwrap();
            assert!(
                j.locked && j.exits[j.selected].angle_deg > 60.0,
                "{case}: {j:?}"
            );
        }
        // Past A: heading south on x = 600 m, on both sides.
        assert!(ride(&mut h, 30.0, &mut |h| !locked(h)), "{case}");
        if at == ChooseAt::AfterLock {
            // Right after A, Delete / Q: left at the next junction.
            let said = h.client.turn(-1).expect("junction B");
            assert!(said.contains("left"), "{case}: {said}");
        }
        ride(&mut h, 2.0, &mut |_| false);
        let (c, s) = h.positions();
        assert!(
            (c.position[0] - 600.0).abs() < 4.0 && c.direction[1] > 0.99,
            "{case}: right at A on the client: {c:?}"
        );
        assert!(
            (s.position[0] - 600.0).abs() < 4.0 && s.direction[1] > 0.99,
            "{case}: right at A on the server: {s:?}"
        );
        if at == ChooseAt::Fan {
            // Junction B (vertex 6): its fan, then Delete / Q: left.
            assert!(
                ride(&mut h, 60.0, &mut |h| h.client.junction_active()),
                "{case}"
            );
            let said = h.client.turn(-1).expect("junction B");
            assert!(said.contains("left"), "{case}: {said}");
        }
        assert!(ride(&mut h, 60.0, &mut |h| locked(h)), "{case}");
        let j = h.client.junction_view().unwrap();
        assert!(
            j.exits[j.selected].angle_deg < -60.0,
            "{case}: B locked left: {j:?}"
        );
        // Past B: left = east on z = 300 m, on both sides.
        assert!(ride(&mut h, 30.0, &mut |h| !locked(h)), "{case}");
        ride(&mut h, 3.0, &mut |_| false);
        let (c, s) = h.positions();
        assert!(
            (c.position[2] - 300.0).abs() < 4.0 && c.direction[0] > 0.99,
            "{case}: left at B on the client: {c:?}"
        );
        assert!(
            (s.position[2] - 300.0).abs() < 4.0 && s.direction[0] > 0.99,
            "{case}: left at B on the server: {s:?}"
        );
        assert!(close(c.position, s.position, 1.5), "{case}: {c:?} vs {s:?}");
        // The same path on both sides, and no snap of the drawn rider.
        let d = h.client.state().distance;
        let server_path = h.server.session().path(own).unwrap();
        for k in [-400.0, -250.0, -60.0, 0.0] {
            let a = h.client.track().sample(d + k).position;
            let b = server_path.sample(d + k).position;
            assert!(close(a, b, 1e-6), "{case}: {k}: {a:?} vs {b:?}");
        }
        assert!(
            jump < 1.0,
            "{case}: the drawn rider jumped {jump} m in a tick"
        );
        assert_eq!(h.client.stats().malformed, 0, "{case}");
    }

    /// Spec 2.2.1, *Changeable until the last moment* (v-next): over the
    /// apps' message loop and a delayed link, a right turn chosen at the
    /// fan locks early in the prediction (its slow-down) but is changed to
    /// straight on a few metres before straight's own lock point – well
    /// inside the old 20 m + braking lock – and the change takes effect:
    /// the overlay stays open (not green) until straight locks, the server
    /// takes the junction back and rides straight on too, the paths agree
    /// and the drawn rider never jumps.
    fn late_change_takes_effect(wire: &mut Wire) {
        let mut h = Harness::free(0);
        h.client
            .set_snapshot_age((wire.up + wire.down) as f64 / 2.0 * ocw_core::SIM_DT);
        let own = h.client.rider_id().unwrap();
        let case = format!("up {} down {} ticks", wire.up, wire.down);
        let mut jump = 0.0f64;
        let mut ride = |h: &mut Harness, max_s: f64, done: &mut dyn FnMut(&Harness) -> bool| {
            let (ok, j) = h.app_ride_until(wire, max_s, done);
            jump = jump.max(j);
            ok
        };
        let fixed = |h: &Harness| h.client.junction_view().is_some_and(|j| j.locked);
        let early = |h: &Harness| h.client.free.as_ref().unwrap().locked.is_some();
        assert!(
            ride(&mut h, 60.0, &mut |h| h.client.junction_active()),
            "{case}"
        );
        let said = h.client.turn(1).expect("junction A");
        assert!(said.contains("right"), "{case}: {said}");
        // The prediction locks the right turn early (room to slow down) …
        assert!(ride(&mut h, 30.0, &mut |h| early(h)), "{case}");
        let j = h.client.junction_view().unwrap();
        assert!(!j.locked, "{case}: still open for straight on: {j:?}");
        // … and straight on can still be chosen until its own lock point.
        let speed = |h: &Harness| h.client.state().speed;
        assert!(
            ride(&mut h, 30.0, &mut |h| {
                h.client.junction_view().is_some_and(|j| {
                    j.distance_m < ocw_world::path::LOCK_M + lock_lead_m(speed(h)) + 1.0
                })
            }),
            "{case}"
        );
        let left = h.client.junction_view().unwrap().distance_m;
        let old_lock = 20.0 + ((speed(&h).powi(2) - 4.2f64.powi(2)) / 4.0).max(0.0);
        assert!(
            left < 18.0 && left < old_lock - 5.0,
            "{case}: {left} m before"
        );
        let said = h.client.turn(-1).expect("junction A, late");
        assert!(said.contains("straight"), "{case}: {said}");
        assert!(!said.starts_with("Too late"), "{case}: {said}");
        // Straight on locks, fixed.
        assert!(ride(&mut h, 10.0, &mut |h| fixed(h)), "{case}");
        let j = h.client.junction_view().unwrap();
        assert!(j.exits[j.selected].angle_deg.abs() < 30.0, "{case}: {j:?}");
        // Past A: still east on z = 0, on both sides.
        assert!(ride(&mut h, 30.0, &mut |h| !fixed(h)), "{case}");
        ride(&mut h, 3.0, &mut |_| false);
        let (c, s) = h.positions();
        for (side, p) in [("client", &c), ("server", &s)] {
            assert!(
                p.position[2].abs() < 4.0 && p.position[0] > 610.0 && p.direction[0] > 0.99,
                "{case}: straight on at A on the {side}: {p:?}"
            );
        }
        // The prediction runs about a one-way delay ahead of the server.
        let ahead = h.client.state().speed * wire.up.max(wire.down) as f64 * ocw_core::SIM_DT;
        assert!(
            close(c.position, s.position, 1.5 + ahead),
            "{case}: {c:?} vs {s:?}"
        );
        let d = h.client.state().distance;
        let server_path = h.server.session().path(own).unwrap();
        for k in [-200.0, -60.0, 0.0] {
            let a = h.client.track().sample(d + k).position;
            let b = server_path.sample(d + k).position;
            assert!(close(a, b, 1e-6), "{case}: {k}: {a:?} vs {b:?}");
        }
        assert!(
            jump < 1.0,
            "{case}: the drawn rider jumped {jump} m in a tick"
        );
    }

    #[test]
    fn a_late_exit_change_takes_effect_over_delayed_links() {
        for (up, down) in [(0, 0), (3, 3), (1, 5), (5, 1), (10, 10)] {
            late_change_takes_effect(&mut Wire {
                up,
                down,
                ..Default::default()
            });
        }
    }

    /// Spec 2.2.1 (v-next): a change that comes too late is refused, says
    /// why on the notice line, and changes nothing on either side: at
    /// speed a right turn needs its braking room (refused 20 m before the
    /// junction, while straight on is still open), and once straight on
    /// locked nothing can change. The rider rides straight on, client and
    /// server alike.
    #[test]
    fn a_too_late_exit_change_is_refused_with_a_notice() {
        for (up, down) in [(0, 0), (5, 5)] {
            let mut wire = Wire {
                up,
                down,
                ..Default::default()
            };
            let mut h = Harness::free(0);
            h.client
                .set_snapshot_age((up + down) as f64 / 2.0 * ocw_core::SIM_DT);
            let case = format!("up {up} down {down}");
            let dist = |h: &Harness| h.client.junction_view().map(|j| j.distance_m);
            let (ok, _) =
                h.app_ride_until(&mut wire, 60.0, &mut |h| dist(h).is_some_and(|m| m < 20.0));
            assert!(ok, "{case}");
            assert!(
                h.client.state().speed > 7.0,
                "{case}: {}",
                h.client.state().speed
            );
            let said = h.client.turn(1).expect("junction A");
            assert!(said.starts_with("Too late for right"), "{case}: {said}");
            assert_eq!(h.client.notice().as_deref(), Some(said.as_str()), "{case}");
            assert!(h.client.turn_message().is_none(), "{case}: nothing sent");
            let j = h.client.junction_view().unwrap();
            assert!(!j.locked && j.selected == j.default, "{case}: {j:?}");
            // A tap on the right arm is refused the same way.
            assert!(
                h.client.choose_exit(1).unwrap().starts_with("Too late"),
                "{case}"
            );
            // Straight on locks: then nothing changes any more.
            let (ok, _) = h.app_ride_until(&mut wire, 10.0, &mut |h| {
                h.client.junction_view().is_some_and(|j| j.locked)
            });
            assert!(ok, "{case}");
            let said = h.client.turn(1).expect("junction A, fixed");
            assert!(
                said.starts_with("Too late to change: straight"),
                "{case}: {said}"
            );
            // The notice goes after a while.
            let (_, _) = h.app_ride_until(&mut wire, JUNCTION_NOTE_S + 0.5, &mut |_| false);
            assert_ne!(h.client.notice().as_deref(), Some(said.as_str()), "{case}");
            let (c, s) = h.positions();
            for (side, p) in [("client", &c), ("server", &s)] {
                assert!(
                    p.position[2].abs() < 4.0 && p.direction[0] > 0.99,
                    "{case}: straight on at A on the {side}: {p:?}"
                );
            }
        }
    }

    /// The grid of [`grid`] in 8 km road blocks by vertex key (spec 4.7.5
    /// E1, `OCWBLK03`): its frame puts a block line at x = 450 m (between
    /// the start and junction A at (600, 0)) and one at z = 500 m (between
    /// junction B at (600, 300) and the next row), so the start, A and B
    /// lie in different blocks and the roads to them are cut at the lines.
    /// The server joins the blocks in their order (as a zone's assemble),
    /// the client in the reverse order (as a lean ride that got them in
    /// another order): the same roads, other vertex numbers.
    fn keyed_nets() -> (Arc<RoadNetwork>, Arc<RoadNetwork>) {
        use ocw_world::grid::keyed::cut_graph_keyed;
        use ocw_world::grid::part::GraphPart;
        let frame = ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
            easting0: 456_000.0 - 450.0,
            northing0: 5_344_000.0 + 500.0,
        };
        let (blocks, _) = cut_graph_keyed(&grid(), &frame);
        assert_eq!(blocks.len(), 4, "four blocks");
        let net = |order: Vec<&ocw_world::grid::cut::BlockGraph>| {
            let mut part = GraphPart::new();
            for b in order {
                part.add(b.info.block, b, None).unwrap();
            }
            part.set_identity(0xE1);
            assert!(part.is_whole());
            let g = part.graph();
            let fp = g.fingerprint();
            let j = part.junctions(&g, fp).expect("a keyed part names its keys");
            Arc::new(RoadNetwork::new(g).with_wire_numbering(j.wire))
        };
        (
            net(blocks.values().collect()),
            net(blocks.values().rev().collect()),
        )
    }

    impl Harness {
        /// [`Harness::free`] on [`keyed_nets`]: the server's and the
        /// client's graphs number the vertices differently.
        fn free_keyed() -> Self {
            let (server_net, client_net) = keyed_nets();
            let at = |net: &RoadNetwork, p: [f64; 2]| {
                (0..net.graph().vertices.len())
                    .find(|&v| net.graph().vertices[v] == p)
                    .unwrap()
            };
            // Junction A by number differs, by key not.
            let (a, b) = (at(&server_net, [600.0, 0.0]), at(&client_net, [600.0, 0.0]));
            assert_ne!(a, b, "other numbers on both sides");
            assert_eq!(
                server_net.vertex_key(ocw_world::graph::VertexId(a as u32)),
                client_net.vertex_key(ocw_world::graph::VertexId(b as u32))
            );
            assert_eq!(server_net.fingerprint(), client_net.fingerprint());
            // The start: the piece of the road from (300, 0) east.
            let start = |net: &RoadNetwork| {
                (0..net.graph().edges.len())
                    .find(|&e| {
                        net.edge(e).points[0] == [300.0, 0.0] && net.edge(e).points[1][1] == 0.0
                    })
                    .unwrap()
            };
            let server = GameServer::new(
                ocw_server::Course::FreeRide {
                    net: server_net.clone(),
                    start: ocw_sim::FreeRideStart {
                        edge: start(&server_net),
                        offset_m: 50.0,
                        forward: true,
                    },
                },
                ServerConfig {
                    allow_dev_commands: true,
                    bots: 0,
                    start_m: 0.0,
                    allow_local_events: true,
                    voice: None,
                    ..Default::default()
                },
            );
            Self::with(
                server,
                ClientCore::free_ride(client_net, "Free", RiderProfile::default()),
            )
        }
    }

    /// A page opened for a route holds that route's graph blocks only (spec
    /// 10G *Where a phone's memory goes*); the server rides another one
    /// through blocks that are not here: the rider sees its name, and rides
    /// it as soon as its roads have come – nobody joins again.
    #[test]
    fn a_servers_route_is_ridden_when_its_roads_come() {
        use ocw_world::grid::keyed::cut_graph_keyed;
        use ocw_world::grid::part::GraphPart;
        let frame = ocw_world::geo::UtmFrame {
            zone: ocw_world::geo::UtmZone::new(32, false).unwrap(),
            easting0: 456_000.0 - 450.0,
            northing0: 5_344_000.0 + 500.0,
        };
        let (blocks, _) = cut_graph_keyed(&grid(), &frame);
        let net = |part: &GraphPart| {
            let g = part.graph();
            let wire = part.junctions(&g, g.fingerprint()).unwrap().wire;
            Arc::new(RoadNetwork::new(g).with_wire_numbering(wire))
        };
        let mut all = GraphPart::new();
        for b in blocks.values() {
            all.add(b.info.block, b, None).unwrap();
        }
        all.set_identity(0xE1);
        let server_net = net(&all);
        // East along the first row: from the start's block into the next.
        let east = |net: &RoadNetwork, x: f64| {
            (0..net.graph().edges.len())
                .find(|&e| {
                    let p = &net.edge(e).points;
                    p[0] == [x, 0.0] && p[p.len() - 1][1] == 0.0
                })
                .unwrap()
        };
        let steps = [0.0, 300.0, 450.0]
            .map(|x| ocw_world::Segment::whole(&server_net, east(&server_net, x), true));
        let plan =
            Arc::new(RoutePlan::new(&server_net, "Ada's Mile", steps.to_vec(), false).unwrap());
        let mut server = GameServer::new(
            ocw_server::Course::RouteRide {
                net: server_net.clone(),
                plan: plan.clone(),
            },
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        server.set_send_route_text(true);
        let mut part = GraphPart::new();
        let first = blocks
            .values()
            .find(|b| b.graph.vertices.contains(&[0.0, 0.0]))
            .unwrap();
        part.add(first.info.block, first, None).unwrap();
        part.set_identity(0xE1);
        let client = ClientCore::free_ride(net(&part), "Bea Climber", RiderProfile::default());
        let mut h = Harness::with(server, client);
        h.ride(150.0, 1.0);
        assert!(h.client.waits_for_roads());
        assert!(h.client.route_plan().is_none());
        assert_eq!(h.client.course_name(), "Ada's Mile");
        for b in blocks.values() {
            part.add(b.info.block, b, None).unwrap();
        }
        assert!(h.client.grow_network(net(&part)));
        assert!(!h.client.waits_for_roads());
        let ridden = h.client.route_plan().expect("the server's route");
        assert!((ridden.length_m() - plan.length_m()).abs() < 1.0);
        assert_eq!(h.client.route_edges().len(), 3);
        h.ride(150.0, 1.0);
        assert_eq!(h.client.on_route(), Some(true));
    }

    /// Spec 4.7.5 E1 (rider layer, 11.4.3 T4): the free ride of
    /// [`junction_choices_take_effect`] on `OCWBLK03` blocks – a block line
    /// between the start and junction A, another beyond junction B, the
    /// server's and the client's graphs joined from the blocks in other
    /// orders: the turn intents name the junctions by key, both exits take
    /// effect on the server, the paths agree and the drawn rider never
    /// jumps (also not where the road crosses the block lines), locally and
    /// over a network.
    #[test]
    fn junction_choices_by_vertex_key_across_block_lines() {
        let mut h = Harness::free_keyed();
        h.ride(250.0, 1.0);
        h.client.turn(1).expect("junction A ahead");
        let msg = h.client.turn_message().expect("turn intent");
        match ocw_protocol::decode_client(&msg).unwrap() {
            C::Turn(t) => assert!(
                t.junction_key.is_some() && t.junction_id == u32::MAX,
                "named by key: {t:?}"
            ),
            other => panic!("unexpected {other:?}"),
        }
        for (up, down) in [(0, 0), (3, 3), (1, 5)] {
            for at in [ChooseAt::Fan, ChooseAt::AfterLock] {
                let mut wire = Wire {
                    up,
                    down,
                    ..Default::default()
                };
                junction_choices_take_effect_on(Harness::free_keyed(), &mut wire, at);
            }
        }
    }

    /// Spec 2.2.1, 5.2 (bug of 2026-11-30): with the local server (no
    /// delay), both junctions' choices take effect.
    #[test]
    fn junction_choice_changes_the_path_local() {
        for at in [ChooseAt::Fan, ChooseAt::AfterLock] {
            junction_choices_take_effect(&mut Wire::default(), at);
        }
    }

    /// Spec 2.2.1, 6.5 (bug of 2026-11-30): over a network – 60 ms each
    /// way, lopsided delays, 200 ms each way – the server applies the
    /// client's choices at its own lock point, the prediction agrees, no
    /// snap.
    #[test]
    fn junction_choice_changes_the_path_network() {
        for (up, down) in [(3, 3), (1, 5), (5, 1), (10, 10)] {
            for at in [ChooseAt::Fan, ChooseAt::AfterLock] {
                let mut wire = Wire {
                    up,
                    down,
                    ..Default::default()
                };
                junction_choices_take_effect(&mut wire, at);
            }
        }
    }

    /// U-turn (spec §2.2.2): predicted at once, the server builds the same
    /// loop from the client's position; rate limited.
    #[test]
    fn free_ride_u_turn_on_client_and_server() {
        let mut h = Harness::free(0);
        h.ride(250.0, 8.0);
        let msg = h.client.u_turn(h.time_s).expect("u-turn");
        assert!(h.client.u_turn(h.time_s + 1.0).is_none(), "rate limited");
        assert_eq!(
            h.client
                .notice()
                .as_deref()
                .map(|n| n.starts_with("U-turn")),
            Some(true)
        );
        h.send(&msg);
        // The U-turn's animation cue (spec §2.6): the run-up, then the
        // loop, in the own rider's view.
        let mut seen = (false, false);
        for _ in 0..100 {
            h.ride(250.0, 0.25);
            if let Some(u) = h.client.view(h.time_s, 0.0)[0].cue.uturn {
                seen.0 |= u.progress < 0.0;
                seen.1 |= u.progress > 0.3 && u.progress < 0.7;
            }
        }
        assert_eq!(seen, (true, true), "the run-up and the loop");
        let (c, s) = h.positions();
        assert!(c.direction[0] < -0.99, "{c:?}");
        assert!(close(c.position, s.position, 0.5), "{c:?} vs {s:?}");
        assert!(h.client.prediction_error().abs() < 0.5);
    }

    /// Spec 4.7.5 W3 (a), E5, at the client: riding a grid world to the
    /// edge of what is built, the rider is told "End of the built world –
    /// not built yet" before and through the U-turn, and client and
    /// server agree on the turn.
    #[test]
    fn at_the_edge_of_the_built_world_the_rider_is_told_and_turned() {
        let mut g = grid();
        // One road along z = 0 that ends at the edge (x = 900 m).
        g.edges.retain(|e| e.from.0 < 4 && e.to.0 < 4);
        g.boundary_vertices.insert(ocw_world::graph::VertexId(3));
        let mut numbering = ocw_world::grid::part::WireNumbering::default();
        numbering.keyed = true;
        let net = Arc::new(RoadNetwork::new(g).with_wire_numbering(Some(Arc::new(numbering))));
        let edge = (0..net.graph().edges.len())
            .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
            .unwrap();
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m: 50.0,
                    forward: true,
                },
            },
            ServerConfig {
                allow_dev_commands: true,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::free_ride(net, "Edge", RiderProfile::default()),
        );
        h.ride(250.0, 4.0);
        let n = h.client.notice().unwrap_or_default();
        assert!(
            n.starts_with("End of the built world – not built yet – U-turn in"),
            "{n}"
        );
        assert!(n.ends_with(" m"), "{n}");
        // In imperial units the same notice, as the HUD draws it, says
        // feet or miles.
        h.client.set_units(Units::Imperial);
        let mut view = ocw_render::RideView::new(Route::test_loop());
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            0.0,
            0.0,
            Default::default(),
            false,
        );
        let drawn = view.notice.unwrap_or_default();
        assert!(drawn.ends_with(" ft") || drawn.ends_with(" mi"), "{drawn}");
        h.client.set_units(Units::Metric);
        let mut in_loop = false;
        for _ in 0..800 {
            h.ride(250.0, 0.25);
            in_loop |= h.client.notice().as_deref() == Some(BUILT_EDGE_NOTICE);
            // Out of the loop and riding back along the road.
            let c = h.positions().0;
            if in_loop && c.position[0] < 800.0 && c.direction[0] < -0.99 {
                break;
            }
        }
        assert!(in_loop, "the notice through the loop");
        let (c, s) = h.positions();
        assert!(c.direction[0] < -0.99, "turned round: {c:?}");
        assert!(c.position[0] < 800.0, "{c:?}");
        assert!(close(c.position, s.position, 0.5), "{c:?} vs {s:?}");
    }

    /// Regression (pilot package, Fürst-Franz-Josef-Strasse in Vaduz): a
    /// U-turn on a one-way street sent the rider back against it; at the
    /// vertex behind there was no exit, so an automatic U-turn followed a
    /// few metres on and the rider turned back and forth in place. Now the
    /// rider rides on against the one-way road to the first legal exit, and
    /// client and server agree.
    #[test]
    fn free_ride_u_turn_on_a_one_way_street_rides_back() {
        use ocw_world::graph::Oneway;
        let mut g = grid();
        // The top row one-way eastwards; vertex 1 only joins it (no road
        // south), so riding back west it has no legal exit.
        g.edges.retain(|e| !(e.from.0 == 1 && e.to.0 == 5));
        for e in &mut g.edges {
            if e.from.0 < 3 && e.to.0 == e.from.0 + 1 {
                e.oneway = Oneway::Forward;
            }
        }
        let net = Arc::new(RoadNetwork::new(g));
        let edge = (0..net.graph().edges.len())
            .find(|&e| net.edge(e).from.0 == 1 && net.edge(e).to.0 == 2)
            .unwrap();
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net: net.clone(),
                start: ocw_sim::FreeRideStart {
                    edge,
                    offset_m: 100.0,
                    forward: true,
                },
            },
            ServerConfig {
                allow_dev_commands: true,
                bots: 0,
                start_m: 0.0,
                allow_local_events: true,
                voice: None,
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::free_ride(net, "Oneway", RiderProfile::default()),
        );
        h.ride(250.0, 3.0);
        let msg = h.client.u_turn(h.time_s).expect("u-turn");
        h.send(&msg);
        // Back west past vertex 1 (x = 300) on the one-way road against it.
        let mut west_of_vertex_1 = false;
        for _ in 0..50 {
            h.ride(250.0, 1.0);
            let (c, s) = h.positions();
            assert!(close(c.position, s.position, 0.5), "{c:?} vs {s:?}");
            west_of_vertex_1 |= c.position[0] < 250.0;
        }
        let (c, _) = h.positions();
        assert!(west_of_vertex_1, "still near the U-turn: {c:?}");
        assert!(h.client.prediction_error().abs() < 0.5);
    }

    /// A route on the grid: from vertex 1 east to 2, south to 6 and 10,
    /// east to 11.
    fn grid_route(net: &RoadNetwork) -> Arc<RoutePlan> {
        let e = |a: u32, b: u32| {
            (0..net.graph().edges.len())
                .find_map(|i| {
                    let x = net.edge(i);
                    if (x.from.0, x.to.0) == (a, b) {
                        Some(ocw_world::Segment::whole(net, i, true))
                    } else if (x.from.0, x.to.0) == (b, a) {
                        Some(ocw_world::Segment::whole(net, i, false))
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        let steps = vec![e(1, 2), e(2, 6), e(6, 10), e(10, 11)];
        Arc::new(RoutePlan::new(net, "Grid route", steps, false).unwrap())
    }

    impl Harness {
        /// A route ride on the grid with `bots` bots.
        fn route_ride(bots: u32) -> Self {
            let net = Arc::new(RoadNetwork::new(grid()).with_package_name("Grid"));
            let plan = grid_route(&net);
            let server = GameServer::new(
                ocw_server::Course::RouteRide {
                    net: net.clone(),
                    plan: plan.clone(),
                },
                ServerConfig {
                    allow_dev_commands: true,
                    bots,
                    start_m: 0.0,
                    allow_local_events: true,
                    voice: None,
                    ..Default::default()
                },
            );
            Self::with(
                server,
                ClientCore::free_ride(net, "Routed", RiderProfile::default()).with_route_plan(plan),
            )
        }
    }

    /// Spec 2.7 *Off-road parts of a route*: a client that joins a route
    /// ride without having the route takes it from the Welcome, off-road
    /// part included, and its own rider rides across the field between the
    /// two roads – where the server has it – and on to the finish.
    #[test]
    fn a_joined_route_with_an_off_road_part_is_ridden_across_the_field() {
        use ocw_world::Track as _;
        use ocw_world::graph::{Edge, EdgeId, Oneway, RoadClass, RoadGraph, VertexId};
        let edge = |id: u64, a: u32, b: u32, z: f64| Edge {
            id: EdgeId(id),
            from: VertexId(a),
            to: VertexId(b),
            points: vec![[0.0, z], [400.0, z]],
            class: RoadClass::Tertiary,
            name: Some("Field Road".into()),
            width_m: 6.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: id as i64,
            profile: Vec::new(),
        };
        let net = Arc::new(
            RoadNetwork::new(RoadGraph {
                vertices: vec![[0.0, 0.0], [400.0, 0.0], [0.0, 200.0], [400.0, 200.0]],
                edges: vec![edge(9, 0, 1, 0.0), edge(10, 2, 3, 200.0)],
                boundary_vertices: Default::default(),
            })
            .with_package_name("Fieldland"),
        );
        let text = "ocw-graph-route 1\nname Field\nedge 9 0 150\ntrack from 9 150 to 10 250\npoint 170 60 - grass\npoint 230 140 - grass\nedge 10 250 400\n";
        let (route, _) = ocw_world::GraphRoute::parse(text).unwrap();
        let plan = Arc::new(route.resolve(&net).unwrap());
        let server = GameServer::new(
            ocw_server::Course::RouteRide {
                net: net.clone(),
                plan: plan.clone(),
            },
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        // The client knows the world, not the route.
        let mut h = Harness::with(
            server,
            ClientCore::free_ride(net, "Cleo Gravel", RiderProfile::default()),
        );
        assert!(h.client.rider_id().is_some(), "joined: {:?}", h.notices);
        let fr = h.client.free.as_ref().unwrap();
        assert_eq!(fr.plan.as_deref(), Some(&*plan), "the server's route");
        assert_eq!(fr.plan.as_ref().unwrap().tracks.len(), 1);
        let mut crossed = false;
        for _ in 0..240 {
            h.ride(300.0, 0.5);
            let d = h.client.state().distance;
            let own = h.client.free.as_ref().unwrap().own.clone().unwrap();
            if own.off_road_at(d).is_some() {
                let p = own.sample(d).position;
                // In the field, well away from both roads.
                if p[2] > 60.0 && p[2] < 140.0 {
                    crossed = true;
                    assert_eq!(own.name_at(d), ocw_world::path::OFF_ROAD_NAME);
                    let server_d = h
                        .server
                        .session()
                        .rider_state(h.client.rider_id().unwrap())
                        .map(|s| s.distance)
                        .unwrap();
                    assert!(
                        (server_d - d).abs() < 5.0,
                        "client {d:.1} server {server_d:.1}"
                    );
                }
            }
            if h.client
                .route_status()
                .is_some_and(|s| s.contains("(finished)"))
            {
                break;
            }
        }
        assert!(crossed, "the rider rode across the field");
        assert!(
            h.client
                .route_status()
                .is_some_and(|s| s.contains("(finished)")),
            "{:?}",
            h.client.route_status()
        );
    }

    /// Regression (spec 3.40): `with_route_plan` replaced the route with a
    /// placeholder without the package's geographic origin (since
    /// fae1547), so route rides on world packages – desktop `--world PKG
    /// --route NAME`, the browser's `?world=…&route=…` – had no GPS line.
    /// The view fill sets the GPS position in a route ride.
    #[test]
    fn a_route_ride_keeps_its_geo_origin_for_the_gps_line() {
        let origin = (47.14, 9.52);
        let net = Arc::new(RoadNetwork::new(grid()).with_package_name("Grid"));
        let plan = grid_route(&net);
        let c = ClientCore::free_ride(net.clone(), "Routed", RiderProfile::default())
            .with_geo_origin(origin)
            .with_route_plan(plan.clone());
        assert_eq!(c.geo_origin(), Some(origin));
        let server = GameServer::new(
            ocw_server::Course::RouteRide {
                net: net.clone(),
                plan: plan.clone(),
            },
            ServerConfig {
                bots: 0,
                start_m: 0.0,
                voice: None,
                ..Default::default()
            },
        );
        let mut h = Harness::with(server, c);
        h.ride(250.0, 5.0);
        let mut view = ocw_render::RideView::new(Route::test_loop());
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            h.time_s,
            0.0,
            crate::view::Notices::default(),
            false,
        );
        let (lat, lon, _) = view.position.expect("a GPS position in a route ride");
        assert!((lat - origin.0).abs() < 0.05 && (lon - origin.1).abs() < 0.05);
        // The same rider without a geographic origin: no GPS line.
        let c = ClientCore::free_ride(net, "Routed", RiderProfile::default()).with_route_plan(plan);
        assert_eq!(c.geo_origin(), None);
    }

    /// Regression (the public server, 2026-11-27): the browser joined a
    /// free-ride server (`?together=1`) with its own route of the package
    /// and kept saying "Vaduz - Malbun (off the route)"; it follows the
    /// server's course like the desktop: a free ride, or the server's route.
    #[test]
    fn a_route_rider_joining_a_free_ride_server_rides_free() {
        let free = Harness::free(0);
        let net = free.client.free.as_ref().unwrap().net.clone();
        let plan = grid_route(&net);
        let client = ClientCore::free_ride(net.clone(), "Routed", RiderProfile::default())
            .with_geo_origin((47.14, 9.52))
            .with_route_plan(plan);
        assert_eq!(client.course_name(), "Grid route");
        let mut h = Harness::with(free.server, client);
        h.ride(250.0, 2.0);
        assert_eq!(h.client.course_name(), "Free ride");
        assert_eq!(h.client.route_status(), None, "no route of its own");
        assert_eq!(h.client.on_route(), None);
        assert_eq!(
            h.client.geo_origin(),
            Some((47.14, 9.52)),
            "the GPS line stays"
        );
        let mut view = ocw_render::RideView::new(Route::test_loop());
        view.route_status = Some("Grid route (off the route)".into());
        crate::view::fill(
            &mut view,
            &h.client,
            h.time_s,
            h.time_s,
            0.0,
            crate::view::Notices::default(),
            false,
        );
        assert_eq!(view.route_status, None);
        // A server riding a route this client has no plan for: its name.
        let mut c = ClientCore::free_ride(net, "Free", RiderProfile::default());
        let w = v1::Welcome {
            rider_id: 7,
            free_ride: true,
            graph_route: "Lake Loop".into(),
            ..Default::default()
        };
        c.follow_server_course(&w);
        assert_eq!(c.course_name(), "Lake Loop");
        assert_eq!(c.route_status().as_deref(), Some("Lake Loop"));
    }

    /// Route ride (spec §2.7, §2.2.1): the overlay shows the route's exit
    /// as the default, the client and the server follow it; another exit
    /// leaves the route, `ride.rejoin` brings the rider back; bots stay on
    /// it.
    #[test]
    fn route_ride_follow_leave_and_rejoin() {
        let mut h = Harness::route_ride(1);
        h.ride(250.0, 1.0);
        assert_eq!(h.client.course_name(), "Grid route");
        assert!(
            matches!(&h.notices[0], Notice::Joined { route_id, .. } if route_id == "Grid route")
        );
        assert_eq!(h.client.on_route(), Some(true));
        assert!(
            h.client
                .route_status()
                .unwrap()
                .starts_with("Grid route 0.0 / 1.2 km"),
            "{:?}",
            h.client.route_status()
        );
        h.client.set_units(Units::Imperial);
        let status = h.client.route_status().unwrap();
        assert!(status.starts_with("Grid route 0.0 / 0.7 mi"), "{status}");
        h.client.set_units(Units::Metric);
        // At vertex 2 the route turns right (south): that is the default.
        let mut saw_route_arrow = false;
        for _ in 0..450 {
            h.ride(250.0, 0.1);
            if let Some(j) = h.client.junction_view() {
                assert_eq!(j.route, Some(j.default), "{j:?}");
                assert_eq!(j.selected, j.default);
                assert!(j.exits[j.default].angle_deg > 60.0, "right: {j:?}");
                saw_route_arrow = true;
            }
        }
        assert!(saw_route_arrow);
        let (c, s) = h.positions();
        assert!(c.direction[1] > 0.99, "south on the route: {c:?}");
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        assert_eq!(h.client.on_route(), Some(true));
        // Vertex 6: leave the route (straight on is the route; turn left).
        h.ride(250.0, 5.0);
        let said = h.client.choose_direction("left").expect("junction at 6");
        assert!(said.contains("leaves the route"), "{said}");
        let msg = h.client.turn_message().unwrap();
        h.send(&msg);
        h.ride(250.0, 40.0);
        let (c, s) = h.positions();
        assert!(c.direction[0] > 0.99, "left = east, off the route: {c:?}");
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        assert_eq!(h.client.on_route(), Some(false));
        assert!(h.client.notice().unwrap().contains("ride.rejoin"));
        assert!(h.client.route_status().unwrap().contains("off the route"));
        // Back to the route: predicted, and the server agrees.
        let msg = h.client.rejoin_route().expect("a way back");
        assert!(h.client.rejoin_route().unwrap_err().contains("already"));
        h.send(&msg);
        h.ride(250.0, 150.0);
        let status = h.client.route_status().unwrap();
        assert!(!status.contains("off the route"), "{status}");
        let (c, s) = h.positions();
        assert!(close(c.position, s.position, 1.0), "{c:?} vs {s:?}");
        // The bot never left the route.
        let bot = h
            .server
            .session()
            .snapshot()
            .iter()
            .map(|r| r.id)
            .find(|&id| Some(id) != h.client.rider_id())
            .unwrap();
        let bd = h.server.session().rider_state(bot).unwrap().distance;
        let bp = h.server.session().path(bot).unwrap();
        assert!(bp.on_route_at(bd) || bp.route_progress(bd).unwrap().finished);
        assert_eq!(h.client.stats().malformed, 0);
    }

    /// The direction a rider travels in the world (x, z): the track's
    /// direction turned by the heading (positive = right).
    fn travel(track: &dyn Track, st: &RiderState) -> [f64; 2] {
        let p = track.sample(st.distance);
        let (s, c) = st.heading.sin_cos();
        [
            p.direction[0] * c - p.direction[1] * s,
            p.direction[0] * s + p.direction[1] * c,
        ]
    }

    /// Regression (the user's Sterzo test rides, 2026-12-12: "in wild mode
    /// … it's still not letting me go counterclockwise … against the
    /// original loaded route"; spec 5.2.1 *Wild mode rides in any
    /// direction*): with a route loaded and wild mode on, leaning round
    /// held the rider at ~83° to the road. Now the lean (the Sterzo's bar
    /// angle, keys and pads all send it) turns the rider round on the
    /// server and in the prediction: they ride against the route and keep
    /// going without any route guidance or off-route warnings.
    #[test]
    fn wild_mode_turns_round_against_the_route() {
        let mut h = Harness::route_ride(0);
        h.ride(250.0, 4.0);
        let own = h.client.rider_id().unwrap();
        assert_eq!(h.client.on_route(), Some(true));
        let east = travel(h.client.track(), &h.client.state());
        assert!(east[0] > 0.99, "the route starts east: {east:?}");
        h.client.set_wild(true);
        h.client.set_lean(0.5);
        let msg = h.client.steer_message(h.time_s).expect("wild lean intent");
        h.send(&msg);
        // Lean right until riding west (east → south → west).
        let mut turned = false;
        for _ in 0..200 {
            h.ride(250.0, 0.05);
            let dir = travel(h.client.track(), &h.client.state());
            if dir[0] < -0.95 {
                turned = true;
                break;
            }
        }
        assert!(turned, "turned round: {:?}", h.client.state());
        // Straight on west.
        h.client.set_lean(0.0);
        let msg = h
            .client
            .steer_message(h.time_s + 1.0)
            .expect("upright intent");
        h.send(&msg);
        h.ride(250.0, 1.0);
        let server = h.server.session().rider_state(own).unwrap();
        let at = |track: &dyn Track, st: &RiderState| {
            track.sample(st.distance).offset_position(st.lateral_offset)
        };
        let x0 = at(h.server.session().track(own), &server)[0];
        let dir = travel(h.server.session().track(own), &server);
        assert!(dir[0] < -0.95, "the server rides west: {dir:?} {server:?}");
        let mine = travel(h.client.track(), &h.client.state());
        assert!(mine[0] < -0.95, "the prediction rides west: {mine:?}");
        assert_eq!(h.client.on_route(), None);
        assert!(h.client.notice().is_none());
        assert!(h.client.route_status().is_none());
        assert!(h.server.session().path(own).unwrap().plan().is_none());
        // And keeps going west: nothing turns it back or holds it.
        h.ride(250.0, 10.0);
        let server = h.server.session().rider_state(own).unwrap();
        let x1 = at(h.server.session().track(own), &server)[0];
        assert!(x1 < x0 - 50.0, "rode on west: {x0} -> {x1}");
        assert!(server.speed > 5.0, "{server:?}");
        let dir = travel(h.server.session().track(own), &server);
        assert!(dir[0] < -0.95, "{dir:?}");
        let (c, s) = (
            at(h.client.track(), &h.client.state()),
            at(h.server.session().track(own), &server),
        );
        assert!(
            close(c, s, 1.5),
            "prediction and server agree: {c:?} vs {s:?}"
        );
        assert!(h.client.notice().is_none());
    }

    /// The drawn own rider's place and direction of travel in the world:
    /// (x, z, travel angle in rad).
    fn drawn_pose(c: &ClientCore, now_s: f64) -> (f64, f64, f64) {
        let own = c.view(now_s, 1.0).into_iter().find(|r| r.is_local).unwrap();
        let at = c
            .track()
            .sample(own.state.distance)
            .offset_position(own.state.lateral_offset);
        let d = travel(c.track(), &own.state);
        (at[0], at[2], d[1].atan2(d[0]))
    }

    /// The turn round in wild mode is drawn without a jump (the user's
    /// report of 2026-12-12 on the first videos: "the kind of almost
    /// teleporting … looked strange"): through the whole U-turn and the
    /// ride back, the drawn rider moves at most its speed's step per
    /// prediction step (plus 5 cm) and its direction of travel turns at
    /// most 3 degrees a step, even when the new position reverses
    /// the road frame without a path reset.
    #[test]
    fn the_wild_turn_round_is_drawn_without_a_jump() {
        let mut h = Harness::route_ride(0);
        h.ride(250.0, 4.0);
        h.client.set_wild(true);
        h.client.set_lean(0.5);
        let msg = h.client.steer_message(h.time_s).expect("wild lean intent");
        h.send(&msg);
        let mut last = drawn_pose(&h.client, h.time_s);
        let (mut worst_m, mut worst_deg) = (0.0f64, 0.0f64);
        let mut straight = false;
        for _ in 0..(12.0 / ocw_core::SIM_DT) as usize {
            h.ride(250.0, ocw_core::SIM_DT);
            let now = drawn_pose(&h.client, h.time_s);
            let v = h.client.state().speed;
            let step = (now.0 - last.0).hypot(now.1 - last.1) - v * ocw_core::SIM_DT;
            let mut turn = (now.2 - last.2).abs();
            if turn > std::f64::consts::PI {
                turn = std::f64::consts::TAU - turn;
            }
            worst_m = worst_m.max(step);
            worst_deg = worst_deg.max(turn.to_degrees());
            last = now;
            if !straight && now.2.cos() < -0.95 {
                straight = true;
                h.client.set_lean(0.0);
                let msg = h.client.steer_message(h.time_s + 1.0).expect("upright");
                h.send(&msg);
            }
        }
        assert!(straight, "turned round");
        assert!(worst_m < 0.05, "largest extra step {worst_m:.3} m");
        assert!(worst_deg < 3.0, "largest turn in a step {worst_deg:.2} deg");
    }

    /// The decision of 2026-12-21 (the user rode in wild mode and was told
    /// "missed the turn: the server took the other road"): wild mode's
    /// turn round never tells a missed turn or receives a new route.
    #[test]
    fn the_wild_turn_round_tells_no_missed_turn() {
        let mut h = Harness::route_ride(0);
        h.ride(250.0, 4.0);
        let resets = h.client.sync_stats().path_resets;
        h.client.set_wild(true);
        h.client.set_lean(0.5);
        let msg = h.client.steer_message(h.time_s).expect("wild lean intent");
        h.send(&msg);
        let mut straight = false;
        for _ in 0..(12.0 / ocw_core::SIM_DT) as usize {
            h.ride(250.0, ocw_core::SIM_DT);
            assert_eq!(h.client.missed_turn_notice(h.time_s), None);
            let dir = travel(h.client.track(), &h.client.state());
            if !straight && dir[0] < -0.95 {
                straight = true;
                h.client.set_lean(0.0);
                let msg = h.client.steer_message(h.time_s + 1.0).expect("upright");
                h.send(&msg);
            }
        }
        assert!(straight, "turned round");
        let s = h.client.sync_stats();
        assert_eq!(s.turns_not_taken, 0, "{s:?}");
        assert_eq!(s.path_resets, resets, "position updates only: {s:?}");
        assert_eq!(h.server.turns_refused().total(), 0);
    }

    /// Without wild mode the route keeps its direction: the same lean
    /// steers within the road and the rider stays on the route.
    #[test]
    fn without_wild_mode_a_lean_does_not_turn_round_on_the_route() {
        let mut h = Harness::route_ride(0);
        h.ride(250.0, 4.0);
        h.client.set_autodrive(false);
        h.client.set_lean(0.5);
        let msg = h.client.steer_message(h.time_s).expect("lean intent");
        h.send(&msg);
        h.ride(250.0, 5.0);
        let own = h.client.rider_id().unwrap();
        let server = h.server.session().rider_state(own).unwrap();
        assert!(server.heading.abs() <= ocw_sim::physics::MAX_HEADING + 1e-9);
        assert!(travel(h.server.session().track(own), &server)[0] > 0.9);
        assert_eq!(h.client.on_route(), Some(true));
    }

    /// Package version check (spec §6.5): a client with another build of the
    /// package is refused, by the server or (for servers that do not check)
    /// by the client itself.
    #[test]
    fn another_world_package_is_refused() {
        let net = Arc::new(RoadNetwork::new(grid()).with_package_name("Grid"));
        let mut other = grid();
        other.edges[0].points[1][0] += 1.0;
        let other = Arc::new(RoadNetwork::new(other).with_package_name("Grid"));
        let server = GameServer::new(
            ocw_server::Course::FreeRide {
                net,
                start: ocw_sim::FreeRideStart {
                    edge: 1,
                    offset_m: 10.0,
                    forward: true,
                },
            },
            ServerConfig::default(),
        );
        let mut h = Harness::with(
            server,
            ClientCore::free_ride(other.clone(), "Old", RiderProfile::default()),
        );
        assert!(
            matches!(&h.notices[..], [Notice::Rejected(r)] if r.contains("world package mismatch")),
            "{:?}",
            h.notices
        );
        assert_eq!(h.client.rider_id(), None);
        // A Welcome naming another graph is refused by the client too.
        let welcome = encode(&ocw_protocol::server_message(S::Welcome(v1::Welcome {
            protocol_version: PROTOCOL_VERSION,
            rider_id: 7,
            tick_rate_hz: 50,
            broadcast_rate_hz: 10,
            route_id: String::new(),
            free_ride: true,
            world: Some(v1::WorldPackageId {
                name: "Grid".into(),
                graph_hash: other.fingerprint() ^ 1,
            }),
            graph_route: String::new(),
            voice: false,
            clock: None,
            world_access: 0,
            god_access: 0,
            echo_bot: false,
            dev_commands: false,
            ..Default::default()
        })));
        h.receive(&welcome);
        assert!(matches!(h.notices.last(), Some(Notice::Rejected(_))));
        assert_eq!(h.client.rider_id(), None);
    }

    #[test]
    fn a_server_on_another_course_is_refused() {
        // Server on the loop, client on the hills: riding on would place
        // everyone at the right distance on the wrong road.
        let server = GameServer::new(Route::test_loop(), ServerConfig::default());
        let h = Harness::with(
            server,
            ClientCore::new(Route::test_hills(), "Hills", RiderProfile::default()),
        );
        assert!(
            matches!(&h.notices[..], [Notice::Rejected(r)] if r.contains("course mismatch") && r.contains("--route")),
            "{:?}",
            h.notices
        );
        assert_eq!(h.client.rider_id(), None);
        // A free-ride client on a route server, too.
        let server = GameServer::new(Route::test_loop(), ServerConfig::default());
        let net = Arc::new(RoadNetwork::new(grid()));
        let h = Harness::with(
            server,
            ClientCore::free_ride(net, "Free", RiderProfile::default()),
        );
        assert!(matches!(&h.notices[..], [Notice::Rejected(r)] if r.contains("course mismatch")));
    }

    #[test]
    fn reordered_snapshots_are_dropped() {
        let mut h = Harness::new(1, false);
        h.ride(250.0, 2.0);
        let before = h.client.stats().clone();
        assert!(before.snapshots >= 10);
        // A late datagram: an older tick than the last one.
        let late = encode(&ocw_protocol::server_message(S::Snapshot(v1::Snapshot {
            server_tick: before.last_snapshot_tick - 5,
            riders: Vec::new(),
            human_riders: 1,
            clock: None,
            ..Default::default()
        })));
        h.receive(&late);
        let after = h.client.stats();
        assert_eq!(after.stale_snapshots, 1);
        assert_eq!(after.snapshots, before.snapshots);
        assert_eq!(after.last_snapshot_tick, before.last_snapshot_tick);
        // The other rider was not dropped by the empty, stale snapshot.
        assert_eq!(h.client.view(h.time_s, 1.0).len(), 2);
    }

    #[test]
    fn snapshot_age_extrapolates_the_reconciled_state() {
        // Same ride twice; one client believes snapshots are 100 ms old
        // (the reconcile by age: a server without the input ack, 6.2.1
        // O2; with it the age is not needed).
        let mut fresh = Harness::new(0, false);
        let mut aged = Harness::new(0, false);
        fresh.client.sync.input_ack = false;
        aged.client.sync.input_ack = false;
        aged.client.set_snapshot_age(0.1);
        fresh.ride(300.0, 3.0);
        aged.ride(300.0, 3.0);
        let (a, b) = (fresh.client.state(), aged.client.state());
        assert!(b.distance > a.distance, "{} vs {}", b.distance, a.distance);
        // Ages are clamped.
        aged.client.set_snapshot_age(-1.0);
        assert_eq!(aged.client.snapshot_age_s, 0.0);
    }

    #[test]
    fn exit_selection_steps_through_the_exits() {
        let mut h = Harness::free(0);
        h.ride(250.0, 1.0);
        // The top row's junction: straight on (the default) or right.
        // The keys turn around the exits and wrap (spec 2.2.1,
        // 2026-12-20): clockwise from straight is right, clockwise from
        // right comes straight again; counterclockwise from straight
        // (nothing to its left) wraps to right.
        assert!(h.client.turn(1).unwrap().contains("right"));
        assert!(h.client.turn(1).unwrap().contains("default"));
        assert!(h.client.turn(-1).unwrap().contains("right"));
        // Back to straight: the default, "no choice".
        assert!(h.client.turn(-1).unwrap().contains("default"));
        assert!(h.client.choose_direction("left").is_none());
        assert!(
            h.client
                .choose_direction("right")
                .unwrap()
                .contains("right")
        );
        assert!(h.client.clear_exit().unwrap().contains("default"));
        assert!(h.client.choose_exit(9).is_none());
        // Route rides have no junctions.
        let mut r = Harness::new(0, false);
        r.ride(200.0, 1.0);
        assert!(r.client.turn(1).is_none());
        assert!(r.client.u_turn(1.0).is_none());
        assert!(r.client.junction_view().is_none());
    }

    #[test]
    fn race_countdown_holds_the_prediction_then_ranks() {
        let mut h = Harness::new(5, true);
        h.ride(200.0, 3.0);
        h.client.steer_to(1.5);
        h.ride(200.0, 1.0);
        let race = ocw_sim::EventSpec::Race {
            laps: None,
            length_m: Some(300.0),
        };
        h.send(&ClientCore::event_start_message(&race, Some(3)));
        assert!(
            matches!(&h.notices[..], [.., Notice::CommandResult(m)] if m.contains("4 riders")),
            "{:?}",
            h.notices
        );
        h.ride(200.0, 2.5);
        // Lined up at the start line, in the front row's centre: the
        // prediction stays there although the rider pedals.
        let line = h.client.event_info().unwrap().start_line_m;
        let st = h.client.state();
        assert!(
            (st.distance - line).abs() < 0.01,
            "{} at {line}",
            st.distance
        );
        // From its place in the formation to the riding line (offset 0).
        assert_eq!(h.client.lateral_target(), Some(0.0), "steers to the line");
        let v = h.client.event_view(h.time_s).unwrap();
        assert_eq!(v.countdown.as_deref(), Some("3"));
        assert_eq!(v.title, "Race - 0.3 km");
        h.ride(200.0, 6.0);
        assert!(h.client.state().distance > line + 5.0);
        let v = h.client.event_view(h.time_s).unwrap();
        assert!(
            v.lines[0].starts_with('P') && v.lines[0].contains("/4"),
            "{v:?}"
        );
        assert!(h.client.prediction_error().abs() < 1.0);
        // To the finish: the results panel, until dismissed.
        h.ride(200.0, 60.0);
        assert!(h.client.results_showing(h.time_s));
        let v = h.client.event_view(h.time_s).unwrap();
        assert!(v.lines[0].starts_with("Finished P"), "{v:?}");
        assert_eq!(v.results.unwrap().rows.len(), 4);
        assert!(h.client.dismiss_results(h.time_s));
        assert!(h.client.event_view(h.time_s).unwrap().results.is_none());
        // No ghost for races.
        assert!(h.client.wants_ghost().is_none());
        assert!(h.client.take_finished_trace().is_none());
        // Cancelled: no event any more.
        h.send(&ClientCore::event_cancel_message());
        h.ride(200.0, 0.2);
        assert!(h.client.event_view(h.time_s).is_none());
    }

    /// K6 (spec §14 Phase 12): the organiser's aids rule reaches the
    /// client, which turns the warning and the proximity cue off while it
    /// races (a race by default) and on again after its finish; the
    /// winner's finish cue drives the victory pose (spec §2.6).
    #[test]
    fn the_organisers_aids_rule_and_the_victory_cue() {
        let mut h = Harness::new(0, true);
        h.client.set_proximity_cue(true);
        h.ride(200.0, 1.0);
        assert!(h.client.aids_allowed());
        let race = ocw_sim::EventSpec::Race {
            laps: None,
            length_m: Some(200.0),
        };
        // Allowed by default, races too (Phase 12 Q8); the organiser may
        // forbid them.
        h.send(&ClientCore::event_start_message(&race, Some(0)));
        h.ride(200.0, 1.0);
        assert!(h.client.aids_allowed(), "races too, by default");
        let forbidden = ocw_sim::event::Rules {
            aids: Some(false),
            ..Default::default()
        };
        h.send(&ClientCore::event_start_message_organiser(
            &race,
            Some(0),
            None,
            &forbidden,
        ));
        h.ride(200.0, 1.0);
        assert!(!h.client.aids_allowed(), "forbidden by the organiser");
        assert_eq!(
            (h.client.proximity(), h.client.proximity_arrow()),
            (None, None)
        );
        let allowed = ocw_sim::event::Rules {
            aids: Some(true),
            ..Default::default()
        };
        h.send(&ClientCore::event_start_message_organiser(
            &race,
            Some(0),
            None,
            &allowed,
        ));
        h.ride(200.0, 1.0);
        assert!(h.client.aids_allowed());
        // Forbidden again; ride to the line: the winner raises the arms.
        h.send(&ClientCore::event_start_message_organiser(
            &race,
            Some(0),
            None,
            &forbidden,
        ));
        let mut finished = false;
        for _ in 0..240 {
            h.ride(350.0, 0.5);
            let me = h.client.rider_id().unwrap();
            let info = h.client.event_info().unwrap();
            if info
                .standings
                .iter()
                .any(|s| s.id == me && s.finish_s.is_some())
            {
                finished = true;
                break;
            }
        }
        assert!(finished, "the race ends");
        h.ride(300.0, 1.0);
        assert!(h.client.aids_allowed(), "after the own finish");
        let cue = h.client.view(h.time_s, 0.0)[0].cue;
        let f = cue.finish.expect("a finish cue");
        assert!(f.winner && (0.0..3.0).contains(&f.since_s), "{f:?}");
    }

    #[test]
    fn time_trial_records_the_effort_and_rides_against_it() {
        let mut h = Harness::new(2, true);
        let tt = ocw_sim::EventSpec::TimeTrial {
            laps: None,
            length_m: Some(250.0),
        };
        h.send(&ClientCore::event_start_message(&tt, None));
        h.ride(250.0, 0.5);
        // Alone: the bots are gone.
        assert_eq!(h.server.session().rider_count(), 1);
        let key = h.client.wants_ghost().unwrap();
        assert_eq!(key.length_m, 250);
        h.client.set_ghost(key.clone(), None);
        assert!(h.client.ghost_state(h.time_s).is_none());
        h.ride(250.0, 60.0);
        let (k, first) = h.client.take_finished_trace().unwrap();
        assert_eq!(k, key);
        assert_eq!(first.length_m(), 250.0);
        assert!(first.samples().len() > 20);
        h.client
            .set_ghost_outcome(crate::event::GhostOutcome::First);
        let r = h.client.event_view(h.time_s).unwrap().results.unwrap();
        assert!(r.footer[0].contains("your ghost now"), "{r:?}");
        // Again, slower, against the first effort.
        h.send(&ClientCore::event_start_message(&tt, None));
        h.ride(150.0, 0.5);
        let key = h.client.wants_ghost().unwrap();
        h.client.set_ghost(key, Some(first.clone()));
        h.ride(150.0, 15.0);
        let ghost = h.client.ghost_state(h.time_s).unwrap();
        let me = h.client.state();
        assert!(ghost.distance > me.distance, "{ghost:?} {me:?}");
        assert!(ghost.speed > 1.0);
        let v = h.client.event_view(h.time_s).unwrap();
        assert!(
            v.lines.last().unwrap().contains("(behind)"),
            "{:?}",
            v.lines
        );
        h.ride(150.0, 60.0);
        let (_, second) = h.client.take_finished_trace().unwrap();
        assert!(second.duration_s() > first.duration_s());
        assert!(
            h.client.ghost_state(h.time_s).is_none(),
            "gone at the finish"
        );
    }

    /// Regression (v4.38): the game time the photographer runs on exists
    /// only from the first snapshot – the welcome comes before it, and a 0
    /// then started the photographer's ride at the session's start (a
    /// photo at once after joining a server that had run for minutes).
    #[test]
    fn the_shared_game_time_starts_with_the_first_snapshot() {
        let server = GameServer::new(route(), ServerConfig::default());
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        );
        assert!(h.client.rider_id().is_some(), "welcomed");
        assert_eq!(h.client.server_time_s(h.time_s), None);
        assert_eq!(h.client.photo_time_s(h.time_s), None);
        h.ride(200.0, 1.0);
        let t = h.client.server_time_s(h.time_s).unwrap();
        assert!((t - h.server.game_time_s()).abs() < 0.2, "{t}");
        let p = h.client.photo_time_s(h.time_s).unwrap();
        // The others' playback delay (spec 6.2.1 R2: 120 ms on a clean
        // link).
        let d = t - p;
        assert!((0.1..0.15).contains(&d), "{d}");
    }

    /// The ride photographer seen by another rider (spec §2.11 Q2, v4.38):
    /// the first rider's client shares its drone shot through the server;
    /// the second rider's client draws the same pilot and the same drone
    /// flight at the same game time, the flash at the photo's moment.
    #[test]
    fn another_rider_sees_the_photographer_at_the_same_place_and_time() {
        use crate::photographer::{Limits, Photographer, RemoteShot, remote_scene};
        use ocw_world::photo::{Conditions, FnScene};
        use ocw_world::photo_share::SharedShot;
        let mut h = Harness::new(0, true);
        h.ride(250.0, 2.0);
        let me = h.client.rider_id().unwrap();
        let conn = h.server.connect();
        let mut guest = ClientCore::new(route(), "Bea Climber", RiderProfile::default());
        for r in h.server.handle(conn, &guest.hello()) {
            guest.on_server_message(&r, h.time_s);
        }
        let scene = FnScene {
            ground: |_, _| Some(-5.0),
            water: |x: f64, _| x > 400.0,
            canopy: |_, _| 0.0,
            solids: Vec::new(),
            landmarks: Vec::new(),
        };
        let mut p = Photographer::new(Limits::scaled(10.0), 5);
        p.force_drone();
        let mut sent: Option<SharedShot> = None;
        let mut first: Option<SharedShot> = None;
        let mut owner = Vec::new();
        let mut live = Vec::new();
        let mut taken = None;
        let mut gone = false;
        let ticks = 450 * ocw_core::SIM_TICK_HZ;
        for _ in 0..ticks {
            if (h.time_s * 4.0).fract() < 1e-9
                && let Some(sample) = h.client.on_device_event(power(250.0, h.time_s))
            {
                h.send(&sample);
            }
            for msg in h.server.tick() {
                h.receive(&msg);
                guest.on_server_message(&msg, h.time_s);
            }
            h.client.predict_step();
            let t = h.client.server_time_s(h.time_s).unwrap();
            let st = h.client.state();
            let (sc, ev) = p.frame(
                t,
                h.client.track(),
                st.distance,
                st.lateral_offset,
                st.speed,
                &scene,
                &Conditions::default(),
                &|_| false,
            );
            if ev.photo.is_some() && taken.is_none() {
                taken = Some(t);
            }
            if let Some(s) = p.shared()
                && sent.as_ref() != Some(s)
            {
                let bytes = ClientCore::photo_message(s);
                h.send(&bytes);
                if s.shot == 1 {
                    // (the next shot is planned after this one)
                    first = Some(s.clone());
                    gone = s.gone_at.is_some();
                }
                sent = Some(s.clone());
            }
            if let Some(sc) = sc
                && first
                    .as_ref()
                    .is_some_and(|f| f.ended().is_none_or(|e| t < e))
            {
                owner.push((t, sc));
            }
            let gt = guest.photo_time_s(h.time_s).unwrap_or(f64::NEG_INFINITY);
            let near = guest.track().sample(guest.state().distance).position;
            if let Some(r) = guest
                .remote_shots()
                .scenes(gt, &scene, near)
                .iter()
                .find(|r| r.shot == 1)
            {
                live.push((gt, r.scene.clone()));
            }
            h.time_s += ocw_core::SIM_DT;
            h.time_s = (h.time_s * 1000.0).round() / 1000.0;
            if gone && taken.is_some() && guest.photo_time_s(h.time_s).is_some_and(|g| g > t + 1.0)
            {
                break;
            }
        }
        let taken = taken.expect("the photo");
        assert!(
            gone,
            "the photographer left: taken {taken}, now {}, {:?}, visit {:?}",
            h.client.server_time_s(h.time_s).unwrap(),
            p.shared()
                .map(|s| (s.shot, s.taken_at, s.gone_at, s.aborted_at)),
            p.visit()
                .map(|v| matches!(v, crate::photographer::Visit::Drone { .. }))
        );
        let shot: &RemoteShot = guest
            .remote_shots()
            .get(me.0, 1)
            .expect("the guest got the shot");
        assert!(shot.shot.flight.is_some(), "a drone's shot");
        assert_eq!(shot.shot.taken_at, Some(taken));
        assert_eq!(shot.flash_at, Some(taken), "the flash at the photo's time");
        let mine = first.unwrap();
        assert_eq!(
            SharedShot {
                rider: me.0,
                ..mine
            },
            shot.shot
        );
        // The guest draws at every moment what the owner drew then.
        let mut drone_frames = 0;
        for (t, o) in &owner {
            let r = remote_scene(shot, *t, &scene).expect("drawn by the guest");
            assert_eq!(r.person, o.person, "t {t}");
            assert_eq!(r.flash, o.flash, "t {t}");
            assert_eq!(r.seed, o.seed);
            match (r.drone, o.drone) {
                (Some(a), Some(b)) => {
                    assert_eq!(
                        (a.pos, a.look, a.phase, a.rotor),
                        (b.pos, b.look, b.phase, b.rotor)
                    );
                    drone_frames += 1;
                }
                (a, b) => assert_eq!(a.is_some(), b.is_some(), "t {t}"),
            }
        }
        assert!(drone_frames > 30 * 50, "the drone flew: {drone_frames}");
        // And the guest's own frames, with what it knew then, agree.
        assert!(!live.is_empty());
        for (t, l) in &live {
            let r = remote_scene(shot, *t, &scene).unwrap();
            assert_eq!(
                l.drone.map(|d| d.pos),
                r.drone.map(|d| d.pos),
                "the guest at {t}"
            );
        }
        assert!(
            live.iter().any(|(_, l)| l.flash.is_some()),
            "the guest saw the flash"
        );
        assert_eq!(h.server.photos_taken(me).first(), Some(&taken));
    }

    /// God mode end to end (spec §14 Phase 13F): enter, the poses reach the
    /// server and another client sees the unicorn; the road position stays
    /// frozen; leaving in free ride lands on the nearest road, standing,
    /// and the prediction stands there with the server.
    #[test]
    fn god_mode_flies_others_see_the_unicorn_and_it_lands_on_the_nearest_road() {
        use crate::god_state::{GodEvent, Phase};
        use ocw_sim::god::FlightInput;
        let mut h = Harness::free(0);
        h.ride(150.0, 1.0);
        let net = Arc::new(RoadNetwork::new(grid()));
        let conn = h.server.connect();
        let mut guest = ClientCore::free_ride(net, "Guest", RiderProfile::default());
        for reply in h.server.handle(conn, &guest.hello()) {
            guest.on_server_message(&reply, h.time_s);
        }
        let me = h.client.rider_id().unwrap();
        assert!(h.client.may_use_god(), "the host may");
        assert!(!guest.may_use_god(), "a guest may not (the default)");
        let msg = h.client.god_mut().request_enter(h.time_s).unwrap();
        h.send(&msg);
        assert!(
            matches!(
                h.notices.last(),
                Some(Notice::God {
                    event: Some(GodEvent::Entered),
                    ..
                })
            ),
            "{:?}",
            h.notices.last()
        );
        let frozen = h.server.session().rider_state(me).unwrap().distance;
        let took_off = h.client.god().flight().pos;
        // Fly 3 s along the riding direction at the speed law.
        let ahead = FlightInput {
            forward: 1.0,
            ..Default::default()
        };
        let flat = |_: f64, _: f64| Some(0.0);
        for _ in 0..150 {
            let t = h.time_s;
            h.client
                .god_mut()
                .step(&ahead, (0.0, 0.0), 0.0, ocw_core::SIM_DT, t, &flat, None);
            if let Some(m) = h.client.god_mut().pose_message(t) {
                h.send(&m);
            }
            for msg in h.server.tick() {
                h.receive(&msg);
                guest.on_server_message(&msg, t);
            }
            h.client.predict_step();
            h.time_s += ocw_core::SIM_DT;
        }
        let pos = h.client.god().flight().pos;
        let flown = (pos[0] - took_off[0]).hypot(pos[2] - took_off[2]);
        assert!(flown > 40.0, "flew: {pos:?} from {took_off:?}");
        assert_eq!(h.server.session().rider_state(me).unwrap().distance, frozen);
        assert!(
            (h.client.state().distance - frozen).abs() < 0.01,
            "no prediction"
        );
        // The guest sees the unicorn near the flight, with the name.
        let seen = guest.unicorns(h.time_s);
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].name, "Free");
        assert!(!seen[0].is_local);
        let d = (seen[0].pos[0] - pos[0]).hypot(seen[0].pos[2] - pos[2]);
        assert!(d < 15.0, "{d}");
        assert_eq!(h.client.unicorns(h.time_s).len(), 1, "the own unicorn");
        // G over (610, 450) of the grid: lands on x = 600 (nearest road).
        h.client
            .god_mut()
            .teleport([610.0, 60.0, 450.0], None, None);
        let spot = h.client.landing_spot(610.0, 450.0).unwrap();
        assert!((spot[0] - 600.0).abs() < 1e-6 && (spot[2] - 450.0).abs() < 1e-6);
        h.client.god_mut().set_landing(Some(spot));
        let msg = h.client.god_mut().request_leave(false, h.time_s).unwrap();
        h.send(&msg);
        let mut landed = false;
        for _ in 0..200 {
            let t = h.time_s;
            if h.client
                .god_mut()
                .step(&ahead, (0.0, 0.0), 0.0, ocw_core::SIM_DT, t, &flat, None)
                == Some(GodEvent::Landed)
            {
                landed = true;
            }
            for msg in h.server.tick() {
                h.receive(&msg);
            }
            h.client.predict_step();
            h.time_s += ocw_core::SIM_DT;
        }
        assert!(landed && h.client.god().phase() == Phase::Riding);
        let at = h
            .server
            .session()
            .track(me)
            .sample(h.server.session().rider_state(me).unwrap().distance);
        assert!((at.position[0] - 600.0).abs() < 5.0, "{:?}", at.position);
        let mine = h.client.track().sample(h.client.state().distance);
        assert!(
            close(mine.position, at.position, 5.0),
            "{:?} vs {:?}",
            mine.position,
            at.position
        );
    }

    /// The junction fan is off in Unicorn mode and back once the rider
    /// rides again (decision of 2026-11-23, spec 2.2.1: it flickered in
    /// flight – the view had it until a later system took it out).
    #[test]
    fn the_junction_fan_hides_in_flight_and_comes_back_when_riding() {
        use crate::god_state::{GodEvent, Phase};
        use ocw_sim::god::FlightInput;
        let mut h = Harness::free(0);
        // 350 m: the junction at x = 600 m is within the look-ahead.
        for _ in 0..400 {
            h.ride(250.0, 0.1);
            if h.client.junction_view().is_some() {
                break;
            }
        }
        assert!(h.client.junction_view().is_some(), "a junction ahead");
        let msg = h.client.god_mut().request_enter(h.time_s).unwrap();
        h.send(&msg);
        assert!(h.client.god().flying());
        let still = FlightInput::default();
        let flat = |_: f64, _: f64| Some(0.0);
        let step = |h: &mut Harness| {
            let t = h.time_s;
            let ev =
                h.client
                    .god_mut()
                    .step(&still, (0.0, 0.0), 0.0, ocw_core::SIM_DT, t, &flat, None);
            for msg in h.server.tick() {
                h.receive(&msg);
            }
            h.client.predict_step();
            h.time_s += ocw_core::SIM_DT;
            ev
        };
        for _ in 0..50 {
            step(&mut h);
            assert!(h.client.junction_view().is_none(), "no fan in flight");
        }
        // Gliding down to land: still none.
        let pos = h.client.god().flight().pos;
        let spot = h.client.landing_spot(pos[0], pos[2]).unwrap();
        h.client.god_mut().set_landing(Some(spot));
        let msg = h.client.god_mut().request_leave(false, h.time_s).unwrap();
        h.send(&msg);
        let mut landed = false;
        for _ in 0..300 {
            if h.client.god().active() {
                assert!(h.client.junction_view().is_none(), "none while leaving");
            }
            if step(&mut h) == Some(GodEvent::Landed) {
                landed = true;
                break;
            }
        }
        assert!(landed && h.client.god().phase() == Phase::Riding);
        // Riding again: the fan comes back before the next junction.
        let mut back = false;
        for _ in 0..600 {
            h.ride(250.0, 0.1);
            if h.client.junction_view().is_some() {
                back = true;
                break;
            }
        }
        assert!(back, "the fan is back when riding");
    }

    /// Collisions on the client (spec §14 Phase 12D, 12H): a bump the
    /// server resolves is blended into the prediction without a visible
    /// snap; a crash shows only once the server says so, with the HUD line
    /// and the feed.
    #[test]
    fn bumps_reconcile_smoothly_and_crashes_come_only_from_the_server() {
        let server = GameServer::new(route(), local_config_fixed(4, 0));
        let client = ClientCore::new(route(), "Tester", RiderProfile::default());
        let mut h = Harness::with(server, client);
        h.ride(250.0, 10.0);
        assert_eq!(h.client.collision_mode(), ocw_sim::collide::Mode::Full);
        let stage = ClientCore::stage_message(false);
        h.send(&stage);
        // The drawn rider (spec 6.2.1 O4: the physics takes a correction
        // at once, the drawn rider blends it).
        let drawn = |h: &Harness| h.client.view(h.time_s, 1.0)[0].state;
        let mut last = drawn(&h);
        let (mut lateral_jump, mut along_jump) = (0.0f64, 0.0f64);
        for _ in 0..100 {
            h.ride(250.0, 0.02);
            let st = drawn(&h);
            lateral_jump = lateral_jump.max((st.lateral_offset - last.lateral_offset).abs());
            along_jump =
                along_jump.max((st.distance - last.distance - last.speed * ocw_core::SIM_DT).abs());
            last = st;
        }
        assert!(
            h.server.session().collision_stats().bumps > 0,
            "{:?}",
            h.server.session().collision_stats()
        );
        assert!(lateral_jump < 0.06, "no sideways snap: {lateral_jump}");
        assert!(along_jump < 0.1, "no snap along: {along_jump}");
        assert!(h.client.prediction_error().abs() < ocw_sim::prediction::SNAP_THRESHOLD_M);
        assert!(h.client.own_crash(h.time_s).is_none());
        // The staged crash: nothing on the client before a snapshot says so.
        h.ride(250.0, 4.0);
        let stage = ClientCore::stage_message(true);
        for reply in h.server.handle(h.conn, &stage) {
            h.receive(&reply);
        }
        assert!(
            h.client.own_crash(h.time_s).is_none(),
            "only from the server"
        );
        h.ride(250.0, 0.4);
        let c = h.client.own_crash(h.time_s).expect("the server's crash");
        assert_eq!(c.kind, ocw_sim::collide::ContactKind::WheelTouch);
        let view = h.client.view(h.time_s, 0.0);
        assert!(view[0].crash.is_some());
        assert!(
            h.client
                .crash_notice(h.time_s)
                .unwrap()
                .starts_with("Crash!")
        );
        assert!(
            h.client
                .crash_feed(h.time_s)
                .iter()
                .any(|l| l.starts_with("You crashed")),
            "{:?}",
            h.client.crash_feed(h.time_s)
        );
        // ↑ now says why it moves nobody (spec 3.2 *The power keys: seen,
        // logged and in flight*).
        let mut key = crate::input::KeyThrottle::default();
        let up = crate::input::ThrottleKeys {
            up_pressed: true,
            up_held: true,
            ..Default::default()
        };
        key.update(&mut h.client, up, 0.02, h.time_s);
        assert!(h.client.key_hint().unwrap().starts_with("you are down"));
        h.client.override_key_power(0.0);
        h.client.set_key_hint(None);
        // While down the prediction holds the server's state; afterwards
        // the rider rides on from where the server put them.
        h.ride(0.0, 2.0);
        assert!(h.client.state().speed < 0.5);
        h.ride(250.0, 12.0);
        assert!(h.client.own_crash(h.time_s).is_none());
        assert!(h.client.state().speed > 3.0);
    }

    /// A group bump with 60 ms from the server to the client: the own
    /// rider leans into a bot riding beside (steady 250 W, its lane 0.6 m
    /// to the right), the gusts of weather `seed`. The prediction's
    /// lateral error against the server (the best of a few ticks' offsets,
    /// the two clocks count from different ticks), the largest sideways
    /// and along steps, the bumps.
    fn group_bump_lateral_error(predict: bool, seed: u64) -> (f64, f64, f64, u64) {
        let server = GameServer::new(route(), local_config_fixed(1, seed));
        let client = ClientCore::new(route(), "Ada Rider", RiderProfile::default());
        let mut h = Harness::with(server, client);
        h.client.set_predict_rider_contacts(predict);
        h.ride(250.0, 20.0);
        let me = h.client.rider_id().unwrap();
        let bot = h.client.others_now[0].0;
        h.send(&ClientCore::bot_bike_message(v1::BotBike {
            rider_id: bot.0,
            power_w: Some(250.0),
            lane_m: Some(0.6),
            ..Default::default()
        }));
        h.send(&ClientCore::stage_message(false));
        h.ride(250.0, 1.0);
        assert!(h.client.own_crash(h.time_s).is_none());
        let bumps_before = h.server.session().collision_stats().bumps;
        // From here the snapshots take 3 ticks to arrive.
        const DELAY: usize = 3;
        h.client.set_snapshot_age(DELAY as f64 * ocw_core::SIM_DT);
        let mut queue: std::collections::VecDeque<(usize, Vec<u8>)> = Default::default();
        let (mut server_d, mut client_d) = (Vec::new(), Vec::new());
        // The drawn rider (6.2.1 O4).
        let mut last = h.client.view(h.time_s, 1.0)[0].state;
        let (mut step, mut along) = (0.0f64, 0.0f64);
        for tick in 0..150 {
            if tick == 5 {
                h.client.set_lean(0.08);
            }
            if tick == 30 {
                h.client.set_lean(0.0);
            }
            if let Some(m) = h.client.steer_message(h.time_s) {
                h.send(&m);
            }
            if (h.time_s * 4.0).fract() < 1e-9
                && let Some(sample) = h.client.on_device_event(power(250.0, h.time_s))
            {
                h.send(&sample);
            }
            for msg in h.server.tick() {
                queue.push_back((tick, msg));
            }
            while queue.front().is_some_and(|(t, _)| t + DELAY <= tick) {
                let (_, msg) = queue.pop_front().unwrap();
                h.receive(&msg);
            }
            h.client.predict_step();
            h.time_s = ((h.time_s + ocw_core::SIM_DT) * 1000.0).round() / 1000.0;
            server_d.push(h.server.session().rider_state(me).unwrap().lateral_offset);
            client_d.push(h.client.state().lateral_offset);
            // The drawn rider for the steps (6.2.1 O4).
            let st = h.client.view(h.time_s, 1.0)[0].state;
            step = step.max((st.lateral_offset - last.lateral_offset).abs());
            along = along.max((st.distance - last.distance - last.speed * ocw_core::SIM_DT).abs());
            last = st;
        }
        let bumps = h.server.session().collision_stats().bumps - bumps_before;
        let err = (-2i32..=2)
            .map(|off| {
                (0..server_d.len())
                    .filter_map(|i| {
                        let j = usize::try_from(i as i32 + off).ok()?;
                        Some((client_d.get(j)? - server_d[i]).abs())
                    })
                    .fold(0.0f64, f64::max)
            })
            .fold(f64::INFINITY, f64::min);
        assert!(h.client.own_crash(h.time_s).is_none(), "a bump, no crash");
        (err, step, along, bumps)
    }

    /// Spec §14 Phase 12 (6.1): the client predicts its own bumps with
    /// other riders with the server's code; the server stays the truth
    /// (its answer is blended in: no sideways step over 6 cm, no snap),
    /// and the lateral error against it is smaller than when only the
    /// server's bumps are blended in.
    #[test]
    fn bumps_with_other_riders_are_predicted_and_reconciled() {
        // Seed 0: the bot ends up 4 mm behind, level beside (the case of
        // the next test).
        let (err, step, along, bumps) = group_bump_lateral_error(true, 0);
        let (blind_err, blind_step, blind_along, blind_bumps) = group_bump_lateral_error(false, 0);
        eprintln!(
            "group bump, 60 ms: lateral error {:.1} cm predicted ({bumps} bumps, step {:.1} cm, along {:.1} cm), {:.1} cm server only ({blind_bumps} bumps, step {:.1} cm, along {:.1} cm)",
            err * 100.0,
            step * 100.0,
            along * 100.0,
            blind_err * 100.0,
            blind_step * 100.0,
            blind_along * 100.0
        );

        assert!(bumps > 0 && blind_bumps > 0);
        assert!(step < 0.06, "no sideways snap: {step}");
        assert!(along < 0.1, "no snap along: {along}");
        assert!(err < blind_err * 0.7, "{err} vs {blind_err}");
    }

    /// The group bump over many gusts (spec 6.3, regression of
    /// 2026-11-26): the bot rides level beside, a few millimetres ahead or
    /// behind by the seed. Where the prediction put it a hair ahead while
    /// the server had it behind, the virtual brake shed 3.4 m/s in one
    /// tick on the client only, and the next snapshot gave it back at once
    /// (a step of 10 cm along: the test failed by the wall clock's seed in
    /// about one run of ten). Braking at most `VIRTUAL_BRAKE_MPS2`, the
    /// mismatch costs at most 0.1 m/s a tick until a snapshot corrects it.
    #[test]
    fn bumps_with_other_riders_stay_smooth_in_any_gusts() {
        let mut worst = (0.0f64, 0.0f64, 0.0f64);
        for seed in 0..24 {
            for predict in [true, false] {
                let (err, step, along, bumps) = group_bump_lateral_error(predict, seed);
                worst.1 = worst.1.max(step);
                worst.2 = worst.2.max(along);
                if predict {
                    worst.0 = worst.0.max(err);
                }
                assert!(bumps > 0, "seed {seed}");
                assert!(step < 0.06, "seed {seed} {predict}: sideways {step}");
                assert!(along < 0.05, "seed {seed} {predict}: along {along}");
                if predict {
                    assert!(err < 0.02, "seed {seed}: lateral error {err}");
                }
            }
        }
        eprintln!(
            "group bump, 24 seeds: worst lateral error {:.1} cm predicted, step {:.1} cm, along {:.1} cm",
            worst.0 * 100.0,
            worst.1 * 100.0,
            worst.2 * 100.0
        );
    }

    /// What the trainer was sent on a steady climb: the SIM commands of
    /// one trainer control following the client frame by frame, and the
    /// load each puts on an FTMS trainer turning at `speed` (N: gravity on
    /// the gradient, rolling, the air with the headwind sent).
    struct ClimbRecord {
        sent: Vec<(f64, ocw_devices::SimulationParameters)>,
    }

    impl ClimbRecord {
        fn load_n(p: &ocw_devices::SimulationParameters, speed: f64) -> f64 {
            let g = ocw_core::GRAVITY;
            let air = speed + p.wind_speed_mps;
            p.mass_kg * g * p.grade.atan().sin()
                + p.crr * p.mass_kg * g * p.grade.atan().cos()
                + p.cw_kg_per_m * air * air.abs()
        }

        /// (min, max) of `f` over the commands sent.
        fn span(&self, f: impl Fn(&ocw_devices::SimulationParameters) -> f64) -> (f64, f64) {
            self.sent
                .iter()
                .map(|(_, p)| f(p))
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| {
                    (lo.min(v), hi.max(v))
                })
        }

        /// How often a Wahoo KICKR (its own control point, every write
        /// answered at once) is written each op code for these commands.
        fn wahoo_writes(&self) -> std::collections::BTreeMap<u8, usize> {
            use ocw_devices::ble::protocol::TrainerProtocol;
            use ocw_devices::gatt::uuids;
            let mut proto = TrainerProtocol::new(
                &[
                    uuids::CYCLING_POWER_MEASUREMENT,
                    uuids::WAHOO_TRAINER_CONTROL,
                ],
                None,
            );
            let mut count = std::collections::BTreeMap::new();
            for (t, p) in &self.sent {
                let now = Duration::from_secs_f64(*t);
                let mut out = proto
                    .on_command(ocw_devices::DeviceCommand::SetSimulation(*p), now)
                    .control_writes;
                while let Some(w) = out.pop() {
                    *count.entry(w[0]).or_insert(0) += 1;
                    out.extend(
                        proto
                            .on_notification(uuids::WAHOO_TRAINER_CONTROL, &[0x01, w[0], 0x01], now)
                            .control_writes,
                    );
                }
            }
            count
        }
    }

    /// A straight road climbing at exactly 10 % for 3 km.
    fn ten_percent() -> Route {
        let points = (0..=120)
            .map(|i| {
                let x = f64::from(i) * 25.0;
                [x, 0.1 * x, 0.0]
            })
            .collect();
        Route::from_points("ten", "Ten percent", points, false, 6.0).unwrap()
    }

    /// Rides `seconds` of the 10 % climb at 300 W in `weather`, the
    /// trainer control following the client every physics step.
    fn ride_the_climb(weather: ocw_weather::WeatherState, seconds: f64) -> ClimbRecord {
        let mut h = Harness::with(
            GameServer::new(
                ten_percent(),
                ServerConfig {
                    weather: Some(weather),
                    weather_seed: Some(7),
                    // The clock too (the season, the light): not the wall's.
                    real_epoch_ms: Some(1_795_000_000_000),
                    // As in the app's solo ride (spec §14 Phase 9, Q4).
                    weather_physics: true,
                    allow_local_events: true,
                    ..Default::default()
                },
            ),
            ClientCore::new(ten_percent(), "Ada Rider", RiderProfile::default()),
        );
        h.ride(300.0, 20.0); // up to speed on the climb
        let mut t = crate::trainer::TrainerControl::new(RiderProfile::default());
        let mut sent = Vec::new();
        let steps = (seconds * f64::from(ocw_core::SIM_TICK_HZ)) as u32;
        for _ in 0..steps {
            h.ride(300.0, ocw_core::SIM_DT);
            let grade = h.client.track().sample(h.client.state().distance).grade;
            assert!(
                (grade - 0.1).abs() < 1e-6,
                "the road is 10 % everywhere: {grade}"
            );
            if let Some(ocw_devices::DeviceCommand::SetSimulation(p)) =
                t.follow(h.time_s, &h.client)
            {
                sent.push((h.time_s, p));
            }
        }
        ClimbRecord { sent }
    }

    /// Bug report by the user (2026-11-16): "while the road was constantly
    /// at 10 % inclination, the resistance [of the Wahoo trainer] varied a
    /// bit". The road under the rider and its gradient are exactly 10 %
    /// (asserted every step); this test looks at everything else SIM sends
    /// on that climb, per weather. The cause: the weather's gusts reached
    /// the trainer step by step and the thinning air re-sent the KICKR's
    /// SIM mode (fixed in `ocw_sim::trainer`: the wind smoothed over
    /// `TRAINER_WIND_TAU_S` with a hysteresis, the coefficients re-sent
    /// for the air only from `CW_RESEND_SHARE`).
    #[test]
    fn a_steady_climb_gives_the_trainer_a_steady_load() {
        let calm = ocw_weather::WeatherState {
            wind_mps: 0.0,
            gust_mps: 0.0,
            ..Default::default()
        };
        let speed = 3.5; // m/s, about 300 W at 10 %
        // (weather, the load's variation at most, the Wahoo wind writes at
        // most in 300 s). Before the fix: the default weather 2.2 % with 47
        // wind writes (each gust step a jump), windy 24 % with 114, and the
        // thinning air re-sent the KICKR's whole SIM mode on the climb.
        for (name, weather, max_span, max_wind_writes) in [
            ("still air", calm, 0.001, 0),
            (
                "the default weather",
                ocw_weather::WeatherState::default(),
                0.012,
                4,
            ),
            (
                "windy",
                ocw_weather::presets::preset("windy").unwrap(),
                0.10,
                30,
            ),
        ] {
            let r = ride_the_climb(weather, 300.0);
            let (g0, g1) = r.span(|p| p.grade);
            let (w0, w1) = r.span(|p| p.wind_speed_mps);
            let (c0, c1) = r.span(|p| p.crr);
            let (a0, a1) = r.span(|p| p.cw_kg_per_m);
            let (m0, m1) = r.span(|p| p.mass_kg);
            let (l0, l1) = r.span(|p| ClimbRecord::load_n(p, speed));
            eprintln!(
                "{name}: {} commands in 300 s; grade {g0:.4}..{g1:.4}, wind {w0:+.1}..{w1:+.1} m/s, \
                 crr {c0:.5}..{c1:.5}, cw {a0:.4}..{a1:.4} kg/m, mass {m0:.1}..{m1:.1} kg; \
                 FTMS load at {speed} m/s {l0:.1}..{l1:.1} N ({:.1} %); Wahoo writes {:?}",
                r.sent.len(),
                100.0 * (l1 - l0) / l0,
                r.wahoo_writes(),
            );
            assert!((g0, g1) == (0.05, 0.05), "{name}: 10 % at 50 % difficulty");
            assert!(
                (l1 - l0) / l0 <= max_span,
                "{name}: the load varies {l0:.1}..{l1:.1} N"
            );
            let writes = r.wahoo_writes();
            let wind_writes = writes.get(&ocw_devices::gatt::wahoo::op::SET_WIND_SPEED);
            assert!(
                wind_writes.copied().unwrap_or(0) <= max_wind_writes,
                "{name}: {writes:?}"
            );
            assert_eq!(
                writes.get(&ocw_devices::gatt::wahoo::op::SET_SIM_MODE),
                Some(&1),
                "{name}: the KICKR's SIM mode once, not again for the thinning air"
            );
        }
    }

    /// The SIM parameters a fresh trainer control sends for the client
    /// now (its first update goes out at once).
    fn trainer_sim(h: &Harness) -> ocw_devices::SimulationParameters {
        let mut t = crate::trainer::TrainerControl::new(RiderProfile::default());
        match t.follow(h.time_s, &h.client) {
            Some(ocw_devices::DeviceCommand::SetSimulation(p)) => p,
            other => panic!("expected SIM parameters, got {other:?}"),
        }
    }

    /// What a mock trainer is written for `p` through its own protocol
    /// (the pure `ble::protocol` state machine; every control write
    /// answered with success): an FTMS trainer's *Set Indoor Bike
    /// Simulation Parameters* (Crr in 0.0001, cw in 0.01 kg/m), a Wahoo
    /// KICKR's SIM mode (mass in 0.01 kg, Crr in 0.0001, cw in 0.001 kg/m).
    fn mock_trainer_writes(p: ocw_devices::SimulationParameters) -> ((f64, f64), (f64, f64, f64)) {
        use ocw_devices::ble::protocol::TrainerProtocol;
        use ocw_devices::gatt::{ftms, uuids};
        let run = |mut proto: TrainerProtocol, control: u16, ok: u8, want: u8| -> Vec<u8> {
            let mut out = proto
                .on_command(ocw_devices::DeviceCommand::SetSimulation(p), Duration::ZERO)
                .control_writes;
            for i in 1..8 {
                if let Some(w) = out.iter().find(|w| w[0] == want) {
                    return w.clone();
                }
                let op = out.last().expect("a control write")[0];
                let reply = if ok == 0x80 {
                    vec![0x80, op, 0x01]
                } else {
                    vec![0x01, op, 0x01]
                };
                out = proto
                    .on_notification(control, &reply, Duration::from_millis(100 * i))
                    .control_writes;
            }
            panic!("no SIM write");
        };
        let mut features = ((1u32 << 1) | (1 << 14)).to_le_bytes().to_vec();
        features.extend(((1u32 << 3) | (1 << 13)).to_le_bytes());
        let ftms_proto = TrainerProtocol::new(
            &[
                uuids::FITNESS_MACHINE_FEATURE,
                uuids::INDOOR_BIKE_DATA,
                uuids::FITNESS_MACHINE_CONTROL_POINT,
            ],
            Some(ftms::Features::parse(&features).unwrap()),
        );
        let w = run(ftms_proto, uuids::FITNESS_MACHINE_CONTROL_POINT, 0x80, 0x11);
        let ftms_sent = (f64::from(w[5]) * 1e-4, f64::from(w[6]) * 0.01);
        let wahoo_proto = TrainerProtocol::new(
            &[
                uuids::CYCLING_POWER_MEASUREMENT,
                uuids::WAHOO_TRAINER_CONTROL,
            ],
            None,
        );
        let w = run(wahoo_proto, uuids::WAHOO_TRAINER_CONTROL, 0x01, 0x43);
        let u16_at = |i: usize| f64::from(u16::from_le_bytes([w[i], w[i + 1]]));
        let wahoo_sent = (u16_at(1) * 0.01, u16_at(3) * 1e-4, u16_at(5) * 1e-3);
        (ftms_sent, wahoo_sent)
    }

    /// Spec §14 Phase 4 (4G) / §5.3: the trainer's SIM parameters come
    /// from the build in force, not the profile's values – Crr, the wind
    /// coefficient and (Wahoo) the mass of the build in free ride (Open);
    /// the frame's curated profile in a Profile race; the `road` profile
    /// with the rider's weight in an Equal race. Checked down to the bytes
    /// a mock FTMS and a mock Wahoo trainer are written.
    #[test]
    fn the_trainer_gets_the_build_in_force_per_race_mode() {
        let parts: Vec<String> = UPGRADES.map(String::from).to_vec();
        let client = ClientCore::new(route(), "Fitted", RiderProfile::default()).with_parts(&parts);
        let mut h = Harness::with(
            GameServer::new(
                route(),
                ServerConfig {
                    allow_local_events: true,
                    ..Default::default()
                },
            ),
            client,
        );
        h.ride(250.0, 2.0);
        let stock = RiderProfile::default();
        let built = h.client.effective_profile();
        assert!(built.crr < stock.crr && built.cda_m2 < stock.cda_m2);
        assert!(built.bike_mass_kg < stock.bike_mass_kg);
        // Open (free ride): the build.
        let p = trainer_sim(&h);
        assert!(
            (p.crr - built.crr).abs() < 1e-12,
            "{} vs {}",
            p.crr,
            built.crr
        );
        // cw = ½ ρ CdA at the air's density (the standard one, or the
        // weather's while it counts, S6).
        let half_rho = p.cw_kg_per_m / built.cda_m2;
        assert!((0.5..0.7).contains(&half_rho), "{half_rho}");
        assert!((p.mass_kg - (built.rider_mass_kg + built.bike_mass_kg)).abs() < 1e-9);
        let ((f_crr, _), (w_mass, w_crr, w_cw)) = mock_trainer_writes(p);
        assert!((f_crr - built.crr).abs() < 0.6e-4, "FTMS Crr {f_crr}");
        assert!((w_mass - p.mass_kg).abs() < 0.006, "Wahoo mass {w_mass}");
        assert!((w_crr - built.crr).abs() < 0.6e-4 && (w_cw - p.cw_kg_per_m).abs() < 0.6e-3);
        let open = mock_trainer_writes(p);
        // A race in Profile mode (the default): the profile's values.
        h.send(&ClientCore::event_start_message(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(2000.0),
            },
            None,
        ));
        h.ride(250.0, 1.0);
        assert_eq!(h.client.physics_mode(), ocw_sim::PhysicsMode::Profile);
        let p = trainer_sim(&h);
        assert_eq!(p.crr, stock.crr);
        assert!((p.cw_kg_per_m - half_rho * stock.cda_m2).abs() < 0.01 * half_rho * stock.cda_m2);
        assert!((p.mass_kg - (stock.rider_mass_kg + stock.bike_mass_kg)).abs() < 1e-9);
        let profile = mock_trainer_writes(p);
        assert!(profile.0.0 > open.0.0, "FTMS: the stock tyres' Crr again");
        assert!(
            profile.1.0 > open.1.0 && profile.1.2 > open.1.2,
            "Wahoo: mass and cw"
        );
        h.send(&ClientCore::event_cancel_message());
        h.ride(250.0, 0.5);
        // Equal: a gravel bike with fast tyres rides as the road profile.
        let gravel = RiderProfile::curated(ProfileId::Gravel, 75.0);
        let client = ClientCore::new(route(), "Gravel", gravel)
            .with_parts(&["tyres.gravel.fast".to_string()]);
        let mut h = Harness::with(
            GameServer::new(
                route(),
                ServerConfig {
                    allow_local_events: true,
                    ..Default::default()
                },
            ),
            client,
        );
        h.ride(250.0, 2.0);
        let p = trainer_sim(&h);
        assert!(p.crr < gravel.crr, "Open: the fast tyres");
        h.send(&ClientCore::event_start_message_with(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(2000.0),
            },
            None,
            Some(ocw_sim::PhysicsMode::Equal),
        ));
        h.ride(250.0, 1.0);
        assert_eq!(h.client.physics_mode(), ocw_sim::PhysicsMode::Equal);
        let road = RiderProfile::curated(ProfileId::Road, 75.0);
        let p = trainer_sim(&h);
        assert_eq!(p.crr, road.crr);
        let half_rho = p.cw_kg_per_m / road.cda_m2;
        assert!((0.5..0.7).contains(&half_rho), "{half_rho}");
        let ((f_crr, _), (_, w_crr, _)) = mock_trainer_writes(p);
        assert!((f_crr - road.crr).abs() < 0.6e-4 && (w_crr - road.crr).abs() < 0.6e-4);
    }

    const UPGRADES: [&str; 4] = [
        "wheels.road-carbon.top",
        "tyres.road.race",
        "groupset.road-electronic.top",
        "cockpit.road.integrated",
    ];

    /// W3 (spec §14 Phase 4, 4G): the own build goes out in the hello and
    /// rides in the prediction as on the server; the server's word on it
    /// (the effect after the caps) comes back; in a race (Profile mode by
    /// default) the prediction drops the parts like the server.
    #[test]
    fn the_own_build_rides_in_the_prediction_and_the_race_mode_counts() {
        let parts: Vec<String> = UPGRADES.map(String::from).to_vec();
        let client = ClientCore::new(route(), "Fitted", RiderProfile::default()).with_parts(&parts);
        let mut h = Harness::with(
            GameServer::new(
                route(),
                ServerConfig {
                    allow_local_events: true,
                    ..Default::default()
                },
            ),
            client,
        );
        let id = h.client.rider_id().unwrap();
        h.ride(250.0, 2.0);
        let server = h.server.session().rider_profile(id).unwrap();
        assert_eq!(h.client.effective_profile(), server);
        assert!(server.cda_m2 < RiderProfile::default().cda_m2);
        let effect = h.client.own_effect().expect("the server's RiderBuild");
        let b = h.client.own_build().unwrap();
        assert!((effect.effect.flat - b.flat_gain).abs() < 1e-4);
        assert_eq!(effect.parts, b.parts);
        h.ride(250.0, 20.0);
        let (c, s) = (
            h.client.state(),
            h.server.session().rider_state(id).unwrap(),
        );
        assert!(
            (c.speed - s.speed).abs() < 0.05,
            "{} vs {}",
            c.speed,
            s.speed
        );
        // A race: Profile mode, the parts are cosmetic on both sides.
        h.send(&ClientCore::event_start_message(
            &ocw_sim::EventSpec::Race {
                laps: None,
                length_m: Some(2000.0),
            },
            None,
        ));
        h.ride(250.0, 1.0);
        assert_eq!(h.client.physics_mode(), ocw_sim::PhysicsMode::Profile);
        assert_eq!(h.client.effective_profile(), RiderProfile::default());
        assert_eq!(
            h.server.session().rider_profile(id).unwrap(),
            RiderProfile::default()
        );
        // A bike change in the race waits for its end, on both sides.
        assert!(h.client.bike_change_waits());
        let msg = h
            .client
            .change_bike("gravel", ProfileId::Gravel, RiderLook::default(), &[]);
        h.send(&msg);
        assert_eq!(h.client.profile().bike, ProfileId::Road);
        assert!(
            h.notices
                .iter()
                .any(|n| matches!(n, Notice::CommandResult(m) if m.contains("next start")))
        );
        h.send(&ClientCore::event_cancel_message());
        h.ride(250.0, 0.5);
        assert_eq!(
            h.client.profile().bike,
            ProfileId::Gravel,
            "the server's RiderBuild"
        );
        assert_eq!(h.client.own_build(), None);
        assert_eq!(
            h.client.effective_profile(),
            h.server.session().rider_profile(id).unwrap()
        );
    }

    /// The others' parts (the W2 open issue): sent once per change, drawn
    /// while the snapshots' hash matches; a joining client gets them too.
    #[test]
    fn other_riders_parts_reach_the_view() {
        let mut h = Harness::new(0, true);
        let conn = h.server.connect();
        let parts: Vec<String> = UPGRADES.map(String::from).to_vec();
        let mut other =
            ClientCore::new(route(), "Other", RiderProfile::default()).with_parts(&parts);
        for reply in h.server.handle(conn, &other.hello()) {
            other.on_server_message(&reply, 0.0);
        }
        let oid = other.rider_id().unwrap();
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        let o = view.iter().find(|r| r.id == oid).expect("the other rider");
        let expected = other.own_build().unwrap().parts.clone();
        assert_eq!(o.parts, expected);
        assert!(view[0].parts.is_empty(), "the own stock bike");
        // A newcomer learns the build with its welcome.
        let conn2 = h.server.connect();
        let mut late = ClientCore::new(route(), "Late", RiderProfile::default());
        for reply in h.server.handle(conn2, &late.hello()) {
            late.on_server_message(&reply, 0.0);
        }
        for b in (0..5).flat_map(|_| h.server.tick()) {
            late.on_server_message(&b, 0.1);
        }
        assert_eq!(late.rider_parts(oid), expected);
        // Back to the stock bike: hash 0, nothing drawn.
        let back = other.change_bike("road", ProfileId::Road, RiderLook::default(), &[]);
        h.server.handle(conn, &back);
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        assert!(view.iter().find(|r| r.id == oid).unwrap().parts.is_empty());
    }

    /// The cycling glasses (spec 14 Phase 4, 4C *Cycling glasses*): worn as
    /// a part, so the others draw the pair in its frame colour; the look
    /// sent with it carries the free glasses closest to it in the pair's
    /// lens, for apps that do not know the pair – the rider's own choice is
    /// untouched and goes out again when the pair comes off.
    #[test]
    fn cycling_glasses_reach_the_others_with_free_ones_for_older_apps() {
        use ocw_core::glasses::PAIRS;
        let mut h = Harness::new(0, true);
        let conn = h.server.connect();
        let frame = Some(ocw_core::Rgb(0x1E88E5));
        let look = RiderLook {
            character: ocw_core::Character {
                glasses: 0,
                glasses_frame: frame,
                ..Default::default()
            },
            ..Default::default()
        };
        let casual = vec!["glasses.casual.mid".to_string()];
        let mut other = ClientCore::new(route(), "Bea Climber", RiderProfile::default())
            .with_look(look)
            .with_parts(&casual);
        for reply in h.server.handle(conn, &other.hello()) {
            other.on_server_message(&reply, 0.0);
        }
        let oid = other.rider_id().unwrap();
        let seen = |h: &mut Harness| {
            h.ride(200.0, 1.0);
            let view = h.client.view(h.time_s, 1.0);
            let o = view.iter().find(|r| r.id == oid).expect("the other rider");
            (o.parts.clone(), o.look.unwrap().character)
        };
        let (parts, c) = seen(&mut h);
        assert_eq!(parts, casual);
        assert_eq!((c.glasses, c.lens), (2, Some(PAIRS[2].lens)));
        assert_eq!(c.glasses_frame, frame);
        // The self-tinting lens: a part too, the fixed smoke in the look.
        let tinting = vec![
            "glasses.casual.mid".to_string(),
            ocw_core::glasses::SELF_TINTING_PART.to_string(),
        ];
        let m = other.change_bike("road", ProfileId::Road, look, &tinting);
        h.server.handle(conn, &m);
        let (parts, c) = seen(&mut h);
        assert_eq!(parts, tinting);
        let smoke = Some(ocw_core::glasses::SELF_TINTING_FIXED);
        assert_eq!((c.glasses, c.lens), (2, smoke));
        // Another pair on the road, then none: the rider's own choice.
        let shield = vec!["glasses.shield-full.top".to_string()];
        let m = other.change_bike("road", ProfileId::Road, look, &shield);
        h.server.handle(conn, &m);
        let (parts, c) = seen(&mut h);
        assert_eq!((parts, c.glasses), (shield, 1));
        let m = other.change_bike_with_damage("road", ProfileId::Road, look, &[], None);
        h.server.handle(conn, &m);
        let (parts, c) = seen(&mut h);
        assert_eq!((parts, c), (Vec::new(), look.character));
    }

    /// Others see your look (spec §14 Phase 4, 4C, W4): the character goes
    /// out once in a RiderBuild (not in the snapshots), the worn kit as
    /// catalogue ids with the parts; a change of the character alone sends
    /// it again; a joining client gets both.
    #[test]
    fn other_riders_character_and_kit_reach_the_view() {
        let mut h = Harness::new(0, true);
        let conn = h.server.connect();
        let character = ocw_core::Character {
            height_cm: 188,
            shape: ocw_core::BodyShape::Slim,
            skin: 7,
            hair: 2,
            ..Default::default()
        };
        let look = RiderLook {
            jersey: ocw_core::Rgb(0x1E88E5),
            character,
            ..Default::default()
        };
        let kit = vec![
            "helmet.tt.top".to_string(),
            "jersey.skinsuit.top".to_string(),
        ];
        let mut other = ClientCore::new(route(), "Other", RiderProfile::default())
            .with_look(look)
            .with_parts(&kit);
        for reply in h.server.handle(conn, &other.hello()) {
            other.on_server_message(&reply, 0.0);
        }
        let oid = other.rider_id().unwrap();
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        let o = view.iter().find(|r| r.id == oid).expect("the other rider");
        assert_eq!(o.look.unwrap().character, character);
        assert_eq!(o.look.unwrap().jersey, look.jersey);
        assert_eq!(
            o.parts,
            vec!["jersey.skinsuit.top".to_string(), "helmet.tt.top".into()]
        );
        // The snapshots carry only the colours.
        let snap = h
            .server
            .tick()
            .into_iter()
            .chain((0..5).flat_map(|_| h.server.tick()))
            .find_map(|m| match ocw_protocol::decode_server(&m) {
                Ok(v1::server_message::Msg::Snapshot(s)) => Some(s),
                _ => None,
            })
            .expect("a snapshot");
        let u = snap.riders.iter().find(|u| u.rider_id == oid.0).unwrap();
        // (A compact snapshot has no look at all: the colours come in
        // RiderInfo, spec 6.2.1 T1.)
        assert!(u.look.as_ref().is_none_or(|l| l.height_cm.is_none()));
        // A new character alone: once more in a RiderBuild.
        let bald = RiderLook {
            character: ocw_core::Character {
                hair: 5,
                ..character
            },
            ..look
        };
        let m = other.change_bike("road", ProfileId::Road, bald, &kit);
        h.server.handle(conn, &m);
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        let o = view.iter().find(|r| r.id == oid).unwrap();
        assert_eq!(o.look.unwrap().character.hair, 5);
        // A newcomer gets the look with its welcome.
        let conn2 = h.server.connect();
        let mut late = ClientCore::new(route(), "Late", RiderProfile::default());
        for reply in h.server.handle(conn2, &late.hello()) {
            late.on_server_message(&reply, 0.0);
        }
        for b in (0..5).flat_map(|_| h.server.tick()) {
            late.on_server_message(&b, 0.1);
        }
        assert_eq!(late.rider_character(oid).map(|c| c.hair), Some(5));
        assert_eq!(late.rider_parts(oid).len(), 2);
    }

    /// Others see your kit design (spec §14 Phase 8 T6): the pattern with
    /// the snapshots' colours, the design (second and third colour, race
    /// number, kit colours, finishes) once per change in a RiderBuild, as
    /// the character; a joining client gets it too.
    #[test]
    fn other_riders_kit_design_reaches_the_view() {
        let mut h = Harness::new(0, true);
        let conn = h.server.connect();
        let design = ocw_core::KitDesign {
            second: Some(ocw_core::Rgb(0xFDD835)),
            third: Some(ocw_core::Rgb(0x1E1E22)),
            number: 77,
            helmet_pattern: true,
            shorts: Some(ocw_core::Rgb(0x3949AB)),
            gloves: Some(ocw_core::Rgb(0xF2F2EE)),
            helmet_finish: ocw_core::Finish::Matte,
            ..Default::default()
        };
        let look = RiderLook {
            jersey: ocw_core::Rgb(0x1E88E5),
            pattern: ocw_core::KitPattern::Stripes,
            design,
            ..Default::default()
        };
        let mut other = ClientCore::new(route(), "Other", RiderProfile::default()).with_look(look);
        for reply in h.server.handle(conn, &other.hello()) {
            other.on_server_message(&reply, 0.0);
        }
        let oid = other.rider_id().unwrap();
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        let o = view.iter().find(|r| r.id == oid).expect("the other rider");
        assert_eq!(o.look, Some(look));
        // A new design alone: once more.
        let numbered = RiderLook {
            design: ocw_core::KitDesign {
                number: 5,
                ..design
            },
            pattern: ocw_core::KitPattern::Gradient,
            ..look
        };
        let m = other.change_bike("road", ProfileId::Road, numbered, &[]);
        h.server.handle(conn, &m);
        h.ride(200.0, 1.0);
        let view = h.client.view(h.time_s, 1.0);
        let o = view.iter().find(|r| r.id == oid).unwrap();
        assert_eq!(o.look, Some(numbered));
        // A newcomer: the design with the welcome (a design alone, no
        // parts and the default character, is reason enough to send it).
        let conn2 = h.server.connect();
        let mut late = ClientCore::new(route(), "Late", RiderProfile::default());
        for reply in h.server.handle(conn2, &late.hello()) {
            late.on_server_message(&reply, 0.0);
        }
        for b in (0..5).flat_map(|_| h.server.tick()) {
            late.on_server_message(&b, 0.1);
        }
        assert_eq!(late.rider_design(oid).map(|d| d.number), Some(5));
    }

    /// The rider status signs end to end (spec §2.6, §7.1.7 Q11): rider A
    /// muted → everybody sees the X mouth; B does not hear A → only A
    /// sees headphones on B; C in the menu → everybody sees the phone.
    /// The headphones come from the server per viewer (spec §7.1.7 Q17):
    /// no client ever gets B's list of whom B does not hear.
    #[test]
    fn status_signs_reach_the_others_per_viewer() {
        let mut server = GameServer::new(route(), ServerConfig::default());
        let names = ["Ada Rider", "Bea Climber", "Cleo Sprinter"];
        let mut conns = Vec::new();
        let mut clients: Vec<ClientCore> = names
            .iter()
            .map(|n| ClientCore::new(route(), *n, RiderProfile::default()))
            .collect();
        for c in &mut clients {
            let conn = server.connect();
            for reply in server.handle(conn, &c.hello()) {
                c.on_server_message(&reply, 0.0);
            }
            conns.push(conn);
        }
        let mut t = 0.0;
        let conns_run = conns.clone();
        let mut run = |server: &mut GameServer, clients: &mut Vec<ClientCore>, ticks: usize| {
            for _ in 0..ticks {
                t += ocw_core::SIM_DT;
                let out = server.tick();
                let directed = server.take_directed();
                for (c, conn) in clients.iter_mut().zip(&conns_run) {
                    let mine = directed.iter().filter(|(to, _)| to == conn).map(|(_, m)| m);
                    for b in out.iter().chain(mine) {
                        c.on_server_message(b, t);
                    }
                }
                for c in clients.iter() {
                    assert!(
                        c.statuses.values().all(|st| st.not_hearing.is_empty()),
                        "no list reaches a client"
                    );
                }
            }
            t
        };
        run(&mut server, &mut clients, 40);
        let ids: Vec<RiderId> = clients.iter().map(|c| c.rider_id().unwrap()).collect();
        let (a, b, c) = (ids[0], ids[1], ids[2]);
        // Everybody in the call; A muted; B muted A for themselves; C reads.
        let st = |muted: bool, menu: bool, not_hearing: Vec<u32>| v1::RiderStatus {
            voice_muted: muted,
            in_menu: menu,
            in_voice: true,
            not_hearing,
            ..Default::default()
        };
        let wanted = [
            st(true, false, vec![]),
            st(false, false, vec![a.0]),
            st(false, true, vec![]),
        ];
        for ((cl, conn), w) in clients.iter_mut().zip(&conns).zip(wanted) {
            let msg = cl.set_status(w.clone()).expect("a change is sent at once");
            server.handle(*conn, &msg);
            assert!(cl.set_status(w).is_none(), "no change, nothing sent");
        }
        let now = run(&mut server, &mut clients, 40);
        let seen = |viewer: usize, of: RiderId| -> ocw_render::Signs {
            clients[viewer]
                .view(now, 1.0)
                .into_iter()
                .find(|r| r.id == of)
                .expect("rider in view")
                .signs
        };
        for v in 0..3 {
            assert!(seen(v, a).voice_muted, "viewer {v} sees A's X mouth");
            assert!(!seen(v, b).voice_muted && !seen(v, c).voice_muted);
            assert!(seen(v, c).in_menu, "viewer {v} sees C's phone");
        }
        assert!(seen(0, b).cannot_hear_you, "A sees headphones on B");
        assert!(!seen(2, b).cannot_hear_you, "C does not");
        assert!(!seen(1, b).cannot_hear_you, "never on the own rider");
        assert!(!seen(1, a).cannot_hear_you && !seen(0, c).cannot_hear_you);
        // B mutes the speaker: everybody in the call sees the headphones,
        // unless the viewer is not in the call.
        let msg = clients[1]
            .set_status(v1::RiderStatus {
                hears_nobody: true,
                ..st(false, false, vec![])
            })
            .unwrap();
        server.handle(conns[1], &msg);
        let msg = clients[2].set_status(st(false, true, vec![])).map(|_| ());
        assert!(msg.is_none());
        let msg = clients[2]
            .set_status(v1::RiderStatus {
                in_voice: false,
                ..st(false, true, vec![])
            })
            .unwrap();
        server.handle(conns[2], &msg);
        let now = run(&mut server, &mut clients, 40);
        let seen = |viewer: usize, of: RiderId| -> ocw_render::Signs {
            clients[viewer]
                .view(now, 1.0)
                .into_iter()
                .find(|r| r.id == of)
                .unwrap()
                .signs
        };
        assert!(seen(0, b).cannot_hear_you);
        assert!(!seen(2, b).cannot_hear_you, "C is not in the call");
        // A leaves: the status goes with the rider.
        server.disconnect(conns[0]);
        let now = run(&mut server, &mut clients, 40);
        assert!(clients[1].view(now, 1.0).iter().all(|r| r.id != a));
    }

    /// Spec Phase 8 Q12: the server and the prediction feel the same road
    /// damage – the prediction stays smooth (no snap, no sideways step
    /// over 6 cm) while the bumps cost speed on the server, and the client
    /// presents each bump once: the shake (unless off) and the sound cue.
    #[test]
    fn road_damage_is_ridden_alike_by_server_and_prediction() {
        use ocw_world::graph::RoadClass;
        use ocw_world::road_condition::Smoothness;
        use ocw_world::road_feel::fixture;
        let ride = |sm: Option<Smoothness>| {
            let net = fixture::network(RoadClass::Residential, sm, 6.0, 980.0);
            let server = GameServer::new(
                ocw_server::Course::FreeRide {
                    net: net.clone(),
                    start: ocw_sim::FreeRideStart {
                        edge: 0,
                        offset_m: 20.0,
                        forward: true,
                    },
                },
                ServerConfig {
                    bots: 0,
                    start_m: 0.0,
                    ..Default::default()
                },
            );
            let mut h = Harness::with(
                server,
                ClientCore::free_ride(net, "Ada Rider", RiderProfile::default()),
            );
            h.ride(250.0, 2.0);
            let mut last = h.client.state();
            let mut shaken = false;
            for _ in 0..(40 * 50) {
                h.ride(250.0, ocw_core::SIM_DT);
                let s = h.client.state();
                assert!(
                    (s.lateral_offset - last.lateral_offset).abs() <= 0.06,
                    "{last:?} → {s:?}"
                );
                assert!(
                    h.client.prediction_error().abs() < ocw_sim::prediction::SNAP_THRESHOLD_M,
                    "{}",
                    h.client.prediction_error()
                );
                shaken |= h.client.camera_fx(h.time_s, true).shake != [0.0; 3];
                assert_eq!(h.client.camera_fx(h.time_s, false).shake, [0.0; 3]);
                last = s;
            }
            let (c, s) = h.positions();
            assert!(close(c.position, s.position, 0.5), "{c:?} vs {s:?}");
            let own = h.client.rider_id().unwrap();
            let server = h.server.session().rider_state(own).unwrap();
            (server.distance, h.client.road_bumps().count(), shaken)
        };
        let (clean, none, still) = ride(None);
        assert_eq!((none, still), (0, false));
        let (good, good_bumps, _) = ride(Some(Smoothness::Good));
        assert_eq!(good_bumps, 0);
        assert!((good - clean).abs() < 1e-6, "{good} vs {clean}");
        let (bad, bumps, shaken) = ride(Some(Smoothness::VeryBad));
        assert!(bumps > 3 && shaken, "{bumps}");
        assert!(bad < clean - 2.0, "{bad} vs {clean}");
    }

    /// Spec Phase 8 Q12: each bump over road damage plays its sound once.
    #[test]
    fn a_road_bump_plays_its_cue_once() {
        use ocw_world::graph::RoadClass;
        use ocw_world::road_condition::Smoothness;
        use ocw_world::road_feel::fixture;
        let net = fixture::network(
            RoadClass::Residential,
            Some(Smoothness::Horrible),
            6.0,
            980.0,
        );
        let path = ocw_world::RidePath::start(net, 0, 0.0, true, 0.0, 0);
        let mut bumps = crate::road_bumps::RoadBumps::default();
        let mut s = RiderState {
            lateral_offset: -1.5,
            distance: 10.0,
            ..Default::default()
        };
        let mut seen = Vec::new();
        while s.distance < 900.0 {
            let before = s;
            s.distance += 0.2;
            if let Some(b) = bumps.observe(&path, &before, &s) {
                seen.push(b.id);
            }
        }
        assert!(!seen.is_empty());
        let n = bumps.count();
        // Back over the last metre (a reconciliation): nothing new.
        let back = RiderState {
            distance: s.distance - 1.0,
            ..s
        };
        for _ in 0..5 {
            let mut a = back;
            while a.distance < s.distance {
                let b = a;
                a.distance += 0.2;
                bumps.observe(&path, &b, &a);
            }
        }
        assert_eq!(bumps.count(), n);
        let mut dedup = seen.clone();
        dedup.dedup();
        assert_eq!(dedup, seen, "each feature once");
        let cue = bumps.last().unwrap().cue();
        assert!(matches!(
            cue,
            ocw_audio::cues::Cue::Pothole | ocw_audio::cues::Cue::Dip | ocw_audio::cues::Cue::Crack
        ));
    }

    /// The riders' motion as drawn, frame by frame (see [`motion_probe`]).
    #[derive(Debug, Clone, Copy)]
    struct Motion {
        /// Change of the own rider's drawn velocity per frame (m/s): RMS
        /// and largest.
        own_rms: f64,
        own_max: f64,
        /// Snapshots that moved the prediction by more than 2 cm, and the
        /// mean distance error at a snapshot (m).
        corrections: u32,
        mean_error: f64,
        /// The same change of velocity for the other riders (m/s).
        others_rms: f64,
        others_max: f64,
    }

    /// Rides 60 s with `bots` others at `frame_hz` frames per second, as
    /// the desktop app does: the server's messages first (`PreUpdate`),
    /// then the fixed 50 Hz prediction steps (and, when `stepped`, the
    /// frame capture's server ticks with them), then the view at the
    /// frame's overstep. A threaded server ticks on its own clock, 7 ms
    /// out of phase. `stamped`: each message carries its arrival time
    /// (the server's tick on its own clock), as the browser's network
    /// worker stamps them (spec 14 Phase 10, 10G *B3 worker*).
    fn motion_probe(bots: u32, frame_hz: f64, stepped: bool, stamped: bool) -> Motion {
        let server = GameServer::new(
            route(),
            ServerConfig {
                bots,
                start_m: 0.0,
                collisions: true,
                ..Default::default()
            },
        );
        let mut h = Harness::with(
            server,
            ClientCore::new(route(), "Ada Rider", RiderProfile::default()),
        );
        h.ride(260.0, 10.0);
        let track = route();
        let dt = 1.0 / frame_hz;
        let mut t = h.time_s;
        let mut server_clock = t + 0.007;
        let mut acc = 0.0;
        // The game time of the last prediction step (`Time<Fixed>`).
        let mut step_t = t;
        let mut inbox: Vec<(f64, Vec<u8>)> = Vec::new();
        let mut last_sample = t;
        let mut own: Vec<[f64; 3]> = Vec::new();
        let mut others: BTreeMap<RiderId, Vec<Option<[f64; 3]>>> = BTreeMap::new();
        let (mut corrections, mut snaps, mut err_sum) = (0u32, 0u32, 0.0);
        for _ in 0..(60.0 * frame_hz) as usize {
            t += dt;
            h.time_s = t;
            if !stepped {
                while server_clock <= t {
                    let at = server_clock;
                    inbox.extend(h.server.tick().into_iter().map(|m| (at, m)));
                    server_clock += ocw_core::SIM_DT;
                }
            }
            // PreUpdate: the messages that came since the last frame.
            for (at, m) in std::mem::take(&mut inbox) {
                let before = h.client.stats().snapshots;
                if stamped {
                    if let Some(n) = h.client.on_server_message_at(&m, t, at, step_t) {
                        h.notices.push(n);
                    }
                } else {
                    h.receive(&m);
                }
                if h.client.stats().snapshots > before {
                    snaps += 1;
                    let e = h.client.prediction_error().abs();
                    err_sum += e;
                    corrections += u32::from(e > 0.02);
                }
            }
            if t - last_sample >= 0.25 {
                last_sample = t;
                if let Some(s) = h.client.on_device_event(power(260.0, t)) {
                    for reply in h.server.handle(h.conn, &s) {
                        inbox.push((t, reply));
                    }
                }
            }
            // FixedUpdate: the prediction (and the capture's server).
            acc += dt;
            while acc >= ocw_core::SIM_DT - 1e-9 {
                if stepped {
                    inbox.extend(h.server.tick().into_iter().map(|m| (t, m)));
                }
                h.client.predict_step();
                step_t += ocw_core::SIM_DT;
                acc -= ocw_core::SIM_DT;
            }
            // Update: the frame's view.
            let all = h.client.view(t, acc.max(0.0) / ocw_core::SIM_DT);
            let at = |v: &RiderView| {
                track
                    .sample(v.state.distance)
                    .offset_position(v.state.lateral_offset)
            };
            own.push(at(&all[0]));
            for o in &all[1..] {
                let seq = others.entry(o.id).or_default();
                seq.resize(own.len() - 1, None);
                seq.push(Some(at(o)));
            }
        }
        let change = |a: &[f64; 3], b: &[f64; 3], c: &[f64; 3]| {
            (0..3)
                .map(|k| (c[k] - 2.0 * b[k] + a[k]).powi(2))
                .sum::<f64>()
                .sqrt()
                / dt
        };
        let stats = |v: &[f64]| {
            let rms = (v.iter().map(|j| j * j).sum::<f64>() / v.len().max(1) as f64).sqrt();
            (rms, v.iter().copied().fold(0.0, f64::max))
        };
        let own_changes: Vec<f64> = own
            .windows(3)
            .map(|w| change(&w[0], &w[1], &w[2]))
            .collect();
        let mut other_changes = Vec::new();
        for seq in others.values() {
            for w in seq.windows(3) {
                if let [Some(a), Some(b), Some(c)] = w {
                    other_changes.push(change(a, b, c));
                }
            }
        }
        let (own_rms, own_max) = stats(&own_changes);
        let (others_rms, others_max) = stats(&other_changes);
        Motion {
            own_rms,
            own_max,
            corrections,
            mean_error: err_sum / f64::from(snaps.max(1)),
            others_rms,
            others_max,
        }
    }

    /// The numbers for comparing commits (`cargo test -p ocw-client
    /// motion_probe_numbers -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn motion_probe_numbers() {
        for (bots, hz, stepped, stamped) in [
            (6, 60.0, false, false),
            (6, 60.0, false, true),
            (6, 144.0, false, false),
            (6, 30.0, false, false),
            (6, 25.0, false, false),
            (6, 25.0, false, true),
            (6, 14.0, false, false),
            (6, 14.0, false, true),
            (6, 25.0, true, false),
            (6, 30.0, true, false),
        ] {
            let m = motion_probe(bots, hz, stepped, stamped);
            eprintln!(
                "MOTION {hz:5} Hz {}{}: own dv rms {:.4} max {:.4} m/s, corrections > 2 cm {}, mean |error| {:.1} mm; others dv rms {:.4} max {:.4} m/s",
                if stepped { "capture " } else { "threaded" },
                if stamped { " stamped" } else { "" },
                m.own_rms,
                m.own_max,
                m.corrections,
                m.mean_error * 1000.0,
                m.others_rms,
                m.others_max
            );
        }
    }

    /// Snapshots stamped on arrival (the browser's network worker, 10G *B3
    /// worker*): the others move more smoothly than with the tick-rounded
    /// estimate of a late read, the own rider as before. Measured: at 25 Hz
    /// the others 0.077 → 0.038 m/s RMS (max 2.96 → 0.30), at 14 Hz
    /// 0.45 → 0.049; the own rider unchanged (0.017 / 0.025).
    #[test]
    fn stamped_snapshots_make_the_others_smoother() {
        for (hz, rms, max) in [(25.0, 0.06, 0.6), (14.0, 0.1, 0.6), (60.0, 0.04, 0.6)] {
            let read = motion_probe(6, hz, false, false);
            let stamped = motion_probe(6, hz, false, true);
            assert!(
                stamped.others_rms < rms && stamped.others_max < max,
                "{hz} Hz: {stamped:?}"
            );
            assert!(
                stamped.others_rms <= read.others_rms,
                "{hz} Hz: {stamped:?} vs {read:?}"
            );
            assert!(
                (stamped.own_rms - read.own_rms).abs() < 0.005
                    && stamped.corrections <= read.corrections,
                "{hz} Hz: {stamped:?} vs {read:?}"
            );
        }
    }

    /// Regression test for the jumping riders (spec 6.5, fixed v5.38): at
    /// 25 frames a second – a slow machine, and every `--capture` video –
    /// snapshots are read up to two ticks late, with a beat against the
    /// 10 Hz. Taken as fresh, they pulled the own rider back at every
    /// snapshot (599 corrections a minute, 9 cm on average, its velocity
    /// changing by 0.16 m/s RMS from frame to frame) and stretched the
    /// others' interpolation (1.4 m/s RMS, up to 3.6 m/s).
    #[test]
    fn riders_move_smoothly_when_snapshots_are_read_late() {
        // (frames a second, capture, the others' limit): measured after
        // the fix 0.11 / 0.08 / 0.03 / 0.45 m/s, before 1.43 / 1.43 /
        // 0.03 / 1.94; the own rider 0.017 – 0.025 m/s, before up to 0.42.
        for (hz, stepped, others) in [
            (25.0, true, 0.3),
            (25.0, false, 0.3),
            (60.0, false, 0.1),
            (14.0, false, 0.8),
        ] {
            let m = motion_probe(6, hz, stepped, false);
            assert!(
                m.own_rms < 0.04 && m.mean_error < 0.01 && m.corrections < 30,
                "{hz} Hz, stepped {stepped}: own rider {m:?}"
            );
            assert!(
                m.others_rms < others,
                "{hz} Hz, stepped {stepped}: others {m:?}"
            );
        }
    }
}
