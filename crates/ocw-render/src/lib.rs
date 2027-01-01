//! Bevy plugins for the Open Cycling World desktop client.
//!
//! This is one of only two crates allowed to depend on Bevy (spec §10). It
//! renders whatever the app puts into [`RideView`]; it knows nothing about
//! networking or devices.

/// The pure looks both the renderer and the light geometry use
/// (`ocw_world::looks`), under their former names here.
pub use ocw_world::looks::{house_site, house_style, region_look};

pub mod access;
pub mod aids_hud;
pub mod air_lights;
pub mod aircraft;
pub mod autoshot;
pub mod bark;
pub mod barrier_cut;
pub mod bike_level;
pub mod bridges;
pub mod building_material;
pub mod camera;
pub mod camera_smooth;
pub mod camera_stick;
pub mod capture;
pub mod carriageways;
pub mod close_plants;
pub mod colour;
pub mod completion;
pub mod console;
pub mod crowns;
pub mod damage_hud;
pub mod damage_icon;
pub mod damage_look;
pub mod drawn;
pub mod drone_camera;
pub mod echo_scope;
pub mod echo_tag;
pub mod event_hud;
pub mod far_terrain;
pub mod far_view;
pub mod flight_world;
pub mod flora;
pub mod flora_files;
pub mod font;
pub mod frame_load;
pub mod frame_rate;
pub mod gear;
pub mod ground;
pub mod ground_detail;
pub mod ground_plants;
pub mod ground_slopes;
pub mod hdr_shot;
pub mod heart;
pub mod heart_hud;
pub mod hemisphere;
pub mod here;
pub mod house_check;
pub mod houses;
pub mod hud;
pub mod hud_fit;
pub mod hud_icons;
pub mod inspect_hud;
pub mod junction;
pub mod junction_clear;
pub mod junction_mesh;
pub mod late;
pub mod lazy_houses;
pub mod lazy_scan;
pub mod lens;
pub mod light_grid;
pub mod light_look;
pub mod lod;
pub mod lod_blend;
pub mod look_around;
mod maps_library;
pub mod material_stream;
pub mod materials;
pub mod media;
pub mod memory;
pub mod menu;
pub mod menu_beside;
pub mod mesh_kind;
pub mod navi_bar;
pub mod navi_config;
pub mod navi_map;
pub mod navi_screens;
pub mod navi_unit;
pub mod net_overlay;
pub mod night_sky;
pub mod obstacles;
pub mod one_surface;
pub mod ortho;
pub mod package;
pub mod passages;
pub mod perf_graph;
pub mod photo_preview;
pub mod photographer;
pub mod picture_gate;
pub mod place_mesh;
pub mod platform;
pub mod portal_earth;
#[cfg(not(target_arch = "wasm32"))]
pub mod portal_rules;
// The rider's portrait (spec 9.2.1 P1): head and shoulders, transparent.
pub mod portrait;
pub mod profile;
pub mod quality;
pub mod ragdoll;
#[cfg(test)]
mod real_light_tests;
#[cfg(test)]
mod relief;
pub mod render_counts;
pub mod ride_line;
pub mod riders;
pub mod road_corners;
pub mod road_ends;
pub mod road_far;
pub mod road_holes;
pub mod road_material;
pub mod road_mesh;
pub mod road_rules;
pub mod road_seams;
pub mod road_style;
pub mod road_walls;
pub mod room_board;
pub mod room_icons;
pub mod safe_area;
pub mod season;
pub mod see_through;
pub mod shader_ready;
pub mod shadow_fit;
pub mod sharing;
pub mod sheen;
pub mod sky;
pub mod sky_dome;
pub mod stamp;
pub mod status_line;
pub mod status_signs;
pub mod stream_budget;
pub mod street_lamps;
pub mod switches;
pub mod terrain;
pub mod terrain_shadow;
pub mod texture_patch;
pub mod thumb_shots;
pub mod thumbs;
pub mod tile_swap;
pub mod tiles_ahead;
pub mod touch_hud;
pub mod wall_calendar;
pub mod wall_picture;
// Road vehicles: the view type, the models and the debug boxes (spec 18E
// T5, T7).
pub mod traffic;
pub mod tree_path;
pub mod tunnel;
pub mod tunnel_clear;
pub mod tunnel_cut;
pub mod tunnel_lamps;
pub mod tunnel_material;
pub mod tunnel_mesh;
pub mod turns;
pub mod ufo;
pub mod unicorn;
pub mod upload_pace;
pub mod vegetation;
pub mod voice;
pub mod voice_panel;
pub mod warmup;
pub mod water;
// VR (spec §14 Phase 11 / 14I W2): the bike computer on the bars and the
// controllers as a gamepad; added by an app only when it has a headset
// mode (`VrPlugin`; the browser's WebXR build).
#[cfg(test)]
mod streamed_roads;
pub mod vr;
pub mod weather;
pub mod webgl;
pub mod wet;
#[cfg(test)]
mod wheel_contact;
pub mod workout;
pub mod workshop;
pub mod workshop_decor;
pub mod workshop_floor;
pub mod workshop_page;
pub mod world;
pub mod world_globals;

use std::collections::BTreeMap;
use std::sync::Arc;

pub use aids_hud::{CameraFx, HitWarningView, WarningKind};

use bevy::prelude::*;
use ocw_core::RiderId;
use ocw_sim::RiderState;
use ocw_world::{RidePath, Route, Track};

/// What the renderer should show this frame. Written by the app.
#[derive(Resource)]
pub struct RideView {
    /// The route (in free ride: where the ride started; riders ride their
    /// own paths, see [`RideView::paths`]).
    pub route: Route,
    /// Free ride: every rider's path through the road graph.
    pub paths: BTreeMap<RiderId, Arc<RidePath>>,
    /// Riders off the road on the terrain (spec §14 Phase 13A): the
    /// terrain's track each rides now (before their path).
    pub off_road: BTreeMap<RiderId, Arc<ocw_world::ground::OffRoadTrack>>,
    /// Free ride on the road graph (no route centre line or start arch).
    pub free_ride: bool,
    /// The local rider is steering freely. Keep the map and physical
    /// tracks, omit all route guidance (including fixed-road rides).
    pub wild: bool,
    /// No ride at all: the app is in its start room (spec 3.2.8).
    /// [`Self::route`] is a placeholder then and nothing of it is drawn
    /// (no terrain, road, trees or sun).
    pub no_ride: bool,
    /// The junction ahead of the local rider (free ride, spec §2.2.1).
    pub junction: Option<JunctionView>,
    /// A message for the rider (e.g. "Dead end in 800 m", spec §2.2.2).
    pub notice: Option<String>,
    /// Route ride: name and progress for the HUD ("Rheintal 3.2 / 12.4 km").
    pub route_status: Option<String>,
    /// What is left of the route (m; spec 3.2 *The status line*): to its
    /// finish, or to the end of the lap on a loop; `None` without a route
    /// (a free ride) or off the route – the status line leaves it out.
    pub route_to_go_m: Option<f64>,
    /// The round of a loop route (0 = the first; `None` off a loop) and the
    /// event's part (its number, then the start, each lap, the finish):
    /// where the navi's lap fields start a new lap (spec 3.2 H3).
    pub route_lap: Option<u32>,
    pub event_lap: Option<(u32, u32)>,
    /// The own rider's weight (kg; the navi's power per kg, spec 3.2 H3).
    pub rider_mass_kg: Option<f64>,
    pub riders: Vec<RiderView>,
    /// The own Echo rider among [`Self::riders`] (spec 7 *Echo bot*): drawn
    /// with its speaker label ([`echo_tag`]), its dot on the map in cyan.
    pub echo: Option<RiderId>,
    /// Session time in seconds.
    pub elapsed_s: f64,
    /// The game time (s): the server's tick time every client shares
    /// (`None` before the first snapshot) – the riders' grip schedule
    /// (spec 14 Phase 4 Q31).
    pub game_s: Option<f64>,
    /// The own ride's elevation gain so far (m; spec 3.2 *Climbing next
    /// to the distance*): shown next to the distance ridden, "↑ 1234 m".
    pub climbing_m: Option<f64>,
    /// The power keys' part on top of a trainer's power (W; spec 3.2
    /// *Power source and the power keys*): the HUD shows it beside the
    /// total, "220 W (+100 keys)"; 0: not shown.
    pub key_power_w: f64,
    /// Device and trainer status for the HUD.
    pub status: String,
    /// The status in the compact HUD (a phone, spec 3.2 *Phone layout*):
    /// without the devices' and the trainer's part, which the browser's
    /// Devices panel shows (`None`: [`Self::status`]).
    pub status_compact: Option<String>,
    /// A lean grid ride's road blocks ("road blocks 3 of 168 (5 dropped),
    /// 12 MB"; spec 4.7.5 E2): a debug line, shown with the HUD details
    /// (spec 3.2 H2: the trainer's line moved to the navi's Status
    /// screen, the road blocks stay a debug aid).
    pub road_blocks: Option<String>,
    /// Real terrain around the route (from a route file); `None` = terrain
    /// generated from the route's own elevation (test routes).
    pub terrain_base: Option<ocw_world::ElevationGrid>,
    /// A video recording is running: its length so far (s), for the "REC"
    /// indicator.
    pub recording_s: Option<f64>,
    /// A short app message shown under the REC indicator for a few seconds
    /// (e.g. "Video saved: <file>").
    pub app_message: Option<String>,
    /// The local rider's GPS position (lat °, lon °, altitude m), if the
    /// ride has a geographic origin (route files, world packages).
    pub position: Option<(f64, f64, f64)>,
    /// The current event (spec §2.3): countdown, standings, results.
    pub event: Option<EventView>,
    /// A time trial's ghost (the rider's best previous effort) on the
    /// local rider's track, drawn as a translucent rider.
    pub ghost: Option<RiderState>,
    /// The running workout's panel (spec §2.8), if any.
    pub workout: Option<ocw_sim::workout::WorkoutPanel>,
    /// The sky at the local rider (spec §14 Phase 9): local time, sun and
    /// light; `None` until the server's clock is known (fixed daylight).
    pub sky: Option<sky::SkyView>,
    /// The weather at the local rider (spec §14 Phase 9, S4); `None`
    /// until the server's weather is known (clear, nothing drawn).
    pub weather: Option<weather::WeatherView>,
    /// God mode (spec §14 Phase 13): the local rider's flight (the flight
    /// camera and the flight HUD follow it); `None` while riding.
    pub flight: Option<FlightView>,
    /// Riders in god mode, drawn as unicorns (the local one too); their
    /// avatars are hidden once the transformation has turned them.
    pub unicorns: Vec<UnicornView>,
    /// God mode's pins (P, spec §14 Phase 13D): kept for the ride, drawn
    /// as glowing beams with their number.
    pub pins: Vec<PinView>,
    /// The rider's real place (spec 3.2.9 *Where I am*), while its icon is
    /// on: on this screen only.
    pub here: Option<here::HereView>,
    /// The proximity cue (spec §14 Phase 12D, an optional aid): someone
    /// close on the left (-1), right (+1) or in front (0).
    pub proximity: Option<i32>,
    /// The damage widget of the local rider (spec §14 Phase 12F); `None`
    /// with `ride.damage` off (hidden).
    pub damage: Option<damage_hud::DamageWidgetView>,
    /// The proximity arrow (spec §14 Phase 12D, with the proximity cue):
    /// the direction to a rider close beside, in front or behind (rad: 0
    /// ahead, positive to the right); `None`: nobody close, or the cue off.
    pub proximity_arrow: Option<f32>,
    /// The "last moment" warning (spec §14 Phase 12D, an optional aid).
    pub hit_warning: Option<HitWarningView>,
    /// The chase camera's shake and wider orbit after the own rider's
    /// crash or a hard bump (spec §14 Phase 12C).
    pub camera_fx: CameraFx,
    /// A guided camera path being played (spec §14 Phase 13 G5, flyover
    /// videos): the camera is put here instead of following the rider.
    pub guided_camera: Option<GuidedCamera>,
    /// Looking around with the phone at the rider's real place (spec
    /// 3.2.9): the camera stands there; the ride goes on.
    pub look_around: Option<look_around::LookView>,
    /// The phone view is on but its ground tile has yet to arrive.
    /// Stream around the marker while keeping the ride camera.
    pub look_waiting: bool,
    /// The ride photographer (spec §2.11): the person or the drone and
    /// the flash; `None`: nobody there.
    pub photographer: Option<photographer::PhotographerView>,
    /// The other riders' photographers near this rider (spec §2.11 Q2,
    /// v4.38): the same people, drones and flashes they see.
    pub photographers: Vec<photographer::PhotographerView>,
    /// The Strava recording (spec §2.8.1): seconds recorded so far (the
    /// "● Strava" badge) and its notice (started, saved, not set up).
    pub strava_s: Option<f64>,
    pub strava_message: Option<String>,
    /// The road vehicles near the local rider (spec 14 Phase 18, 18E T5):
    /// as the client extrapolates them from the server's plans.
    pub vehicles: Vec<traffic::VehicleView>,
    /// The parked cars near the local rider (spec 18B): static, from the
    /// package; drawn with the vehicles' models within their own budget.
    pub parked: Vec<traffic::VehicleView>,
    /// What the vehicles did to the local rider lately (spec 18E T7: honks,
    /// passes, one closing in from behind), for the sounds and the HUD.
    pub vehicle_cues: Vec<traffic::VehicleCue>,
    /// Road vehicles are heard (`traffic.enabled` and `traffic.sound`).
    pub vehicle_sound: bool,
    /// The live road source's credit while its events apply to the road
    /// traffic (spec 18E T13: "Fuente: DGT"; `None`: the statistics).
    pub live_road_credit: Option<String>,
    /// "Road closed" signs at the ends of the live closures near the local
    /// rider (spec 18D, 18L), on the verge.
    pub closure_signs: Vec<traffic::signs::ClosureSignView>,
    /// The simulated aircraft (spec 14 Phase 18, T8; `None`: none drawn –
    /// `traffic.air off`, or no ride).
    pub air: Option<aircraft::AirView>,
    /// The UFOs (spec 14 Phase 18, T9; `None`: none drawn – `traffic.ufo
    /// off`, a race or event, or no ride).
    pub ufo: Option<ufo::UfoView>,
    /// True north in the drawn metres' grid at the rider (degrees,
    /// clockwise from the grid's north, −z; spec 4.7.5 E3 part 2): the
    /// sun, the moon, the wind and the lightning are drawn at their true
    /// bearing plus this – the zone's grid convergence and the ride
    /// frame's rotation ([`drawn::DrawnFrame`] writes it every frame).
    pub grid_north_deg: f64,
}

/// The camera's pose on a guided path (spec §14 Phase 13 G5).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GuidedCamera {
    /// The eye (local metres, y up).
    pub eye: [f64; 3],
    /// The unit direction it looks along.
    pub look: [f64; 3],
    /// Its speed (m/s; x, z): the tiles stream ahead of it.
    pub velocity: [f64; 2],
}

/// A pin put in god mode (spec §14 Phase 13D).
#[derive(Debug, Clone, PartialEq)]
pub struct PinView {
    /// Its number (1, 2, …), shown over the beam.
    pub number: u32,
    /// Where it stands (local metres; the foot, on the ground).
    pub pos: [f64; 3],
}

/// What the landing ring marks (spec §14 Phase 13A, Q8 (a)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LandingKind {
    /// On the road (or the route): the gold ring.
    #[default]
    Road,
    /// On the ground off the road: green, riding the terrain in wild mode.
    Ground,
    /// Not here (water, a building, an obstacle, outside the world): red.
    Refused,
}

impl LandingKind {
    /// The ring's colour and glow.
    pub fn colour(self) -> ([f32; 3], [f32; 3]) {
        match self {
            LandingKind::Road => ([1.0, 0.9, 0.5], [6.0, 4.4, 1.6]),
            LandingKind::Ground => ([0.45, 1.0, 0.45], [1.6, 6.0, 1.6]),
            LandingKind::Refused => ([1.0, 0.25, 0.2], [7.0, 0.9, 0.6]),
        }
    }
}

/// The local rider's flight in god mode (spec §14 Phase 13B, 13D).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlightView {
    /// The unicorn (local metres; x, y up, z).
    pub pos: [f64; 3],
    /// View yaw (rad, counter-clockwise from north) and pitch (rad, up).
    pub yaw: f64,
    pub pitch: f64,
    /// The camera's roll (rad, positive = rolled to the right): the plane
    /// flight banks the view with the unicorn (spec §14 Phase 13B).
    pub roll: f64,
    pub speed_mps: f64,
    /// Height above the ground below (m).
    pub height_m: f64,
    /// The wheel's base-speed scale (×0.25 … ×8).
    pub scale: f64,
    /// C: the view from the unicorn's head.
    pub first_person: bool,
    /// Where leaving (G) lands: the glowing ring on the road.
    pub landing: Option<[f64; 3]>,
    /// What is there (spec §14 Phase 13A): a road (gold), the ground
    /// (green: riding off the road) or nowhere to land (red).
    pub landing_kind: LandingKind,
    /// Gliding down / back (G, Shift + G).
    pub leaving: bool,
    /// The keys line of the flight HUD.
    pub keys: String,
    /// The rider's power while flying (spec 3.2 *The rider's watts in
    /// flight*): "rider 220 W (+100 keys)"; empty: not shown.
    pub rider: String,
    /// Horizontal velocity (m/s; x, z): the tiles stream ahead of it
    /// (spec §14 Phase 13D).
    pub velocity: [f64; 2],
    /// The inspection panel (I): position, latitude / longitude, tile,
    /// local time, what the middle of the view points at (named here only:
    /// nothing marks the middle of the picture); empty = hidden.
    pub panel: Vec<String>,
    /// The touch controls of the flight are shown (the last input was a
    /// touch, spec §3.2.2).
    pub touch: bool,
}

/// A unicorn to draw (spec §14 Phase 13C): a rider in god mode.
#[derive(Debug, Clone, PartialEq)]
pub struct UnicornView {
    pub id: RiderId,
    pub name: String,
    pub is_local: bool,
    /// The unicorn's body (local metres).
    pub pos: [f64; 3],
    /// Where it looks (rad): the body turns with the yaw.
    pub yaw: f64,
    pub pitch: f64,
    pub speed_mps: f64,
    /// Climb rate (m/s), turn rate (rad/s) and acceleration (m/s²): the
    /// wings flap and bank with them.
    pub climb_mps: f64,
    pub turn_rate: f64,
    pub accel: f64,
    /// Seconds since the rider turned into the unicorn (the 0.6 s
    /// transformation, the sparkle burst).
    pub age_s: f64,
    /// Landing / flying back: the wings fold.
    pub landing: bool,
    /// The rider's colours: the saddle cloth and the mane's first band.
    pub colour: ocw_core::Rgb,
}

impl UnicornView {
    /// Whether the transformation has turned the rider into the unicorn
    /// (the rider's avatar is hidden from then on).
    pub fn turned(&self) -> bool {
        self.age_s >= ocw_sim::god::TRANSFORM_S * 0.5
    }
}

impl RideView {
    /// The fixed road still supplies geometry while guidance is suspended.
    pub fn course_name(&self) -> &str {
        if self.wild {
            "Wild mode"
        } else {
            self.route.name()
        }
    }

    pub fn new(route: Route) -> Self {
        Self {
            route,
            grid_north_deg: 0.0,
            off_road: BTreeMap::new(),
            riders: Vec::new(),
            echo: None,
            elapsed_s: 0.0,
            game_s: None,
            climbing_m: None,
            key_power_w: 0.0,
            status: String::new(),
            status_compact: None,
            road_blocks: None,
            terrain_base: None,
            paths: BTreeMap::new(),
            free_ride: false,
            wild: false,
            no_ride: false,
            junction: None,
            notice: None,
            proximity: None,
            damage: None,
            recording_s: None,
            app_message: None,
            position: None,
            route_status: None,
            route_to_go_m: None,
            route_lap: None,
            event_lap: None,
            rider_mass_kg: None,
            event: None,
            ghost: None,
            workout: None,
            sky: None,
            weather: None,
            flight: None,
            unicorns: Vec::new(),
            pins: Vec::new(),
            here: None,
            proximity_arrow: None,
            hit_warning: None,
            camera_fx: CameraFx::default(),
            guided_camera: None,
            look_around: None,
            look_waiting: false,
            photographer: None,
            photographers: Vec::new(),
            strava_s: None,
            strava_message: None,
            vehicles: Vec::new(),
            parked: Vec::new(),
            vehicle_cues: Vec::new(),
            vehicle_sound: false,
            live_road_credit: None,
            closure_signs: Vec::new(),
            air: None,
            ufo: None,
        }
    }

    pub fn local(&self) -> Option<&RiderView> {
        self.riders.iter().find(|r| r.is_local)
    }

    /// What rider `id` rides along: the terrain's track off the road,
    /// their free-ride path, or the route.
    pub fn track(&self, id: RiderId) -> &dyn Track {
        if let Some(t) = self.off_road.get(&id) {
            return t.as_ref();
        }
        match self.paths.get(&id) {
            Some(p) => p.as_ref(),
            None => &self.route,
        }
    }
}

/// What the HUD shows of an event (spec §2.3); the app computes the
/// texts (Bevy-free), the HUD only lays them out.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EventView {
    /// The big centre text: the start's calls ("2 minutes to the start",
    /// "10" … "1", "Gooo!").
    pub countdown: Option<String>,
    /// "Race - 1 lap (4.0 km)".
    pub title: String,
    /// "P3/11  +4.2 s to Bot 4", "2.31 km to go", "Ghost -1.8 s".
    pub lines: Vec<String>,
    /// The results panel, until dismissed.
    pub results: Option<ResultsView>,
    /// The start's announcement now (spec 6.2 *Start pen*): the big text
    /// shows it, the audio speaks it once when it changes.
    pub call: Option<ocw_sim::event::StartCall>,
    /// Whose voice speaks the calls (drawn per event by the server).
    pub announcer: ocw_sim::event::Announcer,
}

/// The results panel of a race or time trial.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResultsView {
    pub title: String,
    pub rows: Vec<ResultRow>,
    /// Under the table: the ghost comparison, how to close the panel.
    pub footer: Vec<String>,
}

/// One row of the results: "3", "Bot 4", "10:12.3", "+0:04.2".
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ResultRow {
    pub position: String,
    pub name: String,
    pub time: String,
    pub gap: String,
    pub is_local: bool,
    /// The rider's damage dot (spec §14 Phase 12F: amber / red when hurt
    /// or the bike is damaged; with its icon) and the crashes.
    pub damage: Option<ocw_sim::damage::Status>,
    pub crashes: u32,
    /// The rider's id (0: unknown).
    pub rider: u32,
}

/// The junction ahead in free ride, for the overlay (spec §2.2.1).
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionView {
    /// Distance to the junction (m; negative just after it).
    pub distance_m: f64,
    /// Exits from leftmost to rightmost.
    pub exits: Vec<ExitView>,
    /// The exit that will be taken, and the default one.
    pub selected: usize,
    pub default: usize,
    /// The choice is locked (within ~20 m of the junction).
    pub locked: bool,
    /// Route ride: the route's exit (spec §2.2.1: arrows show the route
    /// direction; another exit leaves the route).
    pub route: Option<usize>,
}

/// One exit of a junction in the overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct ExitView {
    /// Turn angle (degrees, positive = right).
    pub angle_deg: f64,
    /// Street name or ref, or the road class.
    pub name: String,
    pub dead_end: bool,
    pub unpaved: bool,
    pub steep: bool,
    /// Leads only out of the built world: dimmed, "not built yet" (spec
    /// 4.7.5 W3 (a)).
    pub not_built: bool,
}

/// Ground height lookup (terrain or world package) at local (x, z), for
/// keeping the camera above the ground (the terrain is camera-solid, see
/// [`camera::CameraInteraction`]).
#[derive(Resource, Clone)]
pub struct Ground(pub std::sync::Arc<dyn Fn(f64, f64) -> Option<f64> + Send + Sync>);

/// The sidewalks' surface at local (x, z) as drawn (kerb included; spec
/// §14 Phase 8 T5), `None` off them: riders beside the road (wild mode)
/// roll up the kerb onto it instead of through it. Only with a world
/// package.
#[derive(Resource, Clone)]
pub struct Pavement(pub std::sync::Arc<ocw_world::world_set::WorldPavement>);

/// The drawn road surface lies this far above the road profile (the
/// track's height, which the conformed terrain meets: the same height would
/// z-fight). Every road surface (route ribbon, package road strips, tunnel
/// floor) is drawn at it, and the riders' tyres stand on it. The same as
/// the package's [`ocw_world::package::ROAD_LIFT_M`].
pub const ROAD_SURFACE_LIFT_M: f32 = ocw_world::package::ROAD_LIFT_M as f32;

/// One rider to draw.
#[derive(Debug, Clone)]
pub struct RiderView {
    pub id: RiderId,
    pub name: String,
    pub state: RiderState,
    pub power_w: f64,
    pub cadence_rpm: Option<f64>,
    pub heart_rate_bpm: Option<f64>,
    pub is_local: bool,
    /// The rider's bike (physics profile; picks the model, spec §2.5).
    pub bike: ocw_core::ProfileId,
    /// The rider's cosmetic look; `None` (an old server): colours by id.
    pub look: Option<ocw_core::RiderLook>,
    /// The catalogue ids of the parts fitted on the bike (spec §14 Phase
    /// 4, 4G; empty: the stock bike): drawn with their part variants.
    pub parts: Vec<String>,
    /// A crash under way, from the server (spec §14 Phase 12C): the
    /// avatar falls as a ragdoll and remounts.
    pub crash: Option<ocw_sim::collide::CrashView>,
    /// The wobble after a soft bump (rad of lean, positive = right, 12B).
    pub wobble: f64,
    /// What the damage shows on the bike and the rider (spec §14 Phase
    /// 12E, K5): scuffs, a bent wheel, a dropped chain, dust, a torn kit;
    /// `None` without damage.
    pub damage: Option<ocw_sim::damage::Visible>,
    /// What the client knows for the animation beyond speed and power
    /// (spec §2.6): a U-turn loop, the finish, the winner.
    pub cue: AnimCue,
    /// The rider status signs as the local rider sees them (spec §2.6):
    /// the X mouth, the phone, the VR headset, headphones ("cannot hear
    /// you", per viewer).
    pub signs: Signs,
}

pub use ocw_assets::anim::{Cue as AnimCue, FINISH_CUE_S, FinishCue, Signs, UTurnCue};

/// All rendering plugins of the desktop client.
pub struct OcwRenderPlugins;

impl Plugin for OcwRenderPlugins {
    fn build(&self, app: &mut App) {
        // The blended level switches and the Earth's curvature (spec 4.7.4
        // Q12), used by the far, terrain, road, house, water and
        // see-through materials: registered before any of them.
        bevy::shader::load_shader_library!(app, "lod_blend.wesl");
        bevy::shader::load_shader_library!(app, "ground_noise.wesl");
        maps_library::add(app);
        bevy::shader::load_shader_library!(app, "structure.wesl");
        bevy::shader::load_shader_library!(app, "joinery.wesl");
        bevy::asset::embedded_asset!(app, "curved.wesl");
        // The values every world material shares (11.4.2 *World globals*):
        // before any of them too.
        app.add_plugins(world_globals::WorldGlobalsPlugin);
        // The light around the rider they all read (4.6.6).
        app.add_plugins((light_grid::LightGridPlugin, picture_gate::PictureGatePlugin));
        // What the app holds (`perf memory`, the world-switch tests).
        app.add_plugins(memory::MemoryPlugin);
        app.add_plugins(upload_pace::UploadPacePlugin);
        app.add_plugins((
            font::UiFontPlugin,
            (
                see_through::SeeThroughPlugin,
                bark::BarkPlugin,
                crowns::CrownPlugin,
            ),
            world::WorldPlugin,
            package::PackagePlugin,
            riders::RidersPlugin,
            camera::CameraPlugin,
            tunnel::TunnelPlugin,
            tunnel_cut::TunnelCutPlugin,
            hud::HudPlugin,
            event_hud::EventHudPlugin,
            junction::JunctionPlugin,
            menu::MenuPlugin,
            console::ConsolePlugin,
            workout::WorkoutPanelPlugin,
            voice::VoiceHudPlugin,
        ))
        // The Echo rider's speaker label (spec 7 *Echo bot*).
        .add_plugins(echo_tag::EchoTagPlugin)
        // The ride frame's rebase at a zone seam (spec 4.7.5 E3 part 2).
        .add_plugins(drawn::DrawnFramePlugin)
        // The sky where the atmosphere cannot run (realism plan L1).
        .add_plugins(sky_dome::SkyDomePlugin)
        .add_plugins((
            sky::SkyPlugin,
            night_sky::NightSkyPlugin,
            // Clouds, rain, snow, fog, wet roads (spec §14 Phase 9, S4).
            weather::WeatherPlugin,
            // Seasons: leaves, meadows, fields, snow (spec §14 Phase 9, S8).
            season::SeasonPlugin,
            street_lamps::StreetLampsPlugin,
            // World objects (spec §14 Phase 12 K3): fences, walls, posts
            // and the road barriers of `display.road_barriers`.
            obstacles::ObstaclesPlugin,
            materials::MaterialsPlugin,
            ortho::OrthoPlugin,
            road_material::RoadMaterialPlugin,
            unicorn::UnicornPlugin,
            building_material::BuildingMaterialPlugin,
            // Rider and bike materials (spec §14 Phase 8 T6).
            gear::GearMaterialPlugin,
            (inspect_hud::InspectHudPlugin, here::HerePlugin),
            // Ragdoll falls with Avian (spec §14 Phase 12C, Q5).
            ragdoll::RagdollPlugin,
            // The workshop scene (spec §14 Phase 4, 4A).
            workshop::WorkshopPlugin,
        ))
        .add_plugins((
            // The damage indicator (spec §14 Phase 12F) and the marks on
            // the avatars (12E, K5).
            damage_hud::DamageHudPlugin,
            damage_look::DamageLookPlugin,
            // The warning and the proximity arrow (spec §14 Phase 12D).
            aids_hud::AidsHudPlugin,
            // Quality presets (spec §14 Phase 10 B7).
            quality::QualityPlugin,
            // WebGL 2's texture arrays (B7; nothing elsewhere).
            webgl::WebGlPlugin,
            // Colour-safe status colours, high contrast (spec §3.2.1 M9).
            access::AccessPlugin,
            // Touch steering's hints (spec §3.2.3).
            touch_hud::TouchHudPlugin,
            // The ride photographer: person, drone, flash, photos (§2.11).
            photographer::PhotographerPlugin,
            // The HUD's navigation map, bottom right (spec §3.2).
            navi_map::NaviMapPlugin,
            // The HUD keeps clear of a phone's notch (spec §3.2.3).
            safe_area::SafeAreaPlugin,
            // Lakes, rivers and the sea (spec 4.6, v6.58).
            water::WaterPlugin,
            // The far terrain's crowns and stones (spec 4.5, v6.58).
            far_terrain::FarMaterialPlugin,
            // The bisect switches and the pipeline budget (10G).
            switches::SwitchesPlugin,
            profile::ProfilePartsPlugin,
            // The simulated aircraft and their contrails (Phase 18, T8).
            aircraft::AircraftPlugin,
        ))
        // Road vehicles with their models (18E T7), as debug boxes behind
        // a dev switch (T5).
        .add_plugins((
            traffic::models::VehicleModelsPlugin,
            traffic::TrafficDebugPlugin,
            // "Road closed" signs at live closures (18D, 18L).
            traffic::signs::ClosureSignsPlugin,
            // The UFOs, their beams, the cow and the crop circles (T9).
            ufo::UfoPlugin,
            // The mountains' shadows from the height field (spec 4.5).
            terrain_shadow::TerrainShadowPlugin,
            // The sun's one shadow map on a wide phone (spec 4.5).
            shadow_fit::ShadowFitPlugin,
            // The pipelines compiled under the start cover (10G).
            warmup::PipelineWarmupPlugin,
            // The 3D views wait for Bevy's mesh bindings (the page log of
            // 2026-12-16: "module not found" at the start).
            shader_ready::ShaderLibraryPlugin,
            // `shot.hdr`: the picture before the tonemapper (spec 11.4).
            hdr_shot::HdrShotPlugin,
            // The colour look of the ride views, `look.*` (spec 11.4.5).
            colour::ColourPlugin,
        ));
    }
}

/// A ride switch (spec §3.2.1, M3): despawns the world of the old ride
/// (light, terrain, road, trees, streamed package tiles, avatars), then
/// spawns it again from the current [`RideView`] and
/// [`package::PackageWorld`] (the caller replaced them before). Camera,
/// HUD, menu and console stay. Without the render plugins (headless tests
/// with `MinimalPlugins`) only the despawning runs.
pub fn rebuild_scene(world: &mut World) {
    // A new scene: background results still queued for the old one are
    // dropped ([`late`]).
    world.get_resource_or_init::<late::SceneGeneration>().0 += 1;
    let old: Vec<Entity> = world
        .query_filtered::<Entity, With<world::SceneEntity>>()
        .iter(world)
        .collect();
    for e in old {
        if let Ok(e) = world.get_entity_mut(e) {
            e.despawn();
        }
    }
    package::reset_streaming(world);
    riders::reset_avatars(world);
    if let Some(mut o) = world.get_resource_mut::<camera::CameraObstacles>() {
        o.clear();
    }
    if let Some(mut o) = world.get_resource_mut::<flight_world::FlightObstacles>() {
        o.0.clear();
    }
    if let Some(mut t) = world.get_resource_mut::<tunnel::Tunnels>() {
        t.reset();
    }
    world.remove_resource::<Ground>();
    let renders = world.contains_resource::<Assets<Mesh>>()
        && world.contains_resource::<Assets<StandardMaterial>>()
        && world.contains_resource::<Assets<see_through::SeeThroughMaterial>>()
        && world.contains_resource::<RideView>();
    if renders {
        use bevy::ecs::system::RunSystemOnce;
        if let Err(e) = world.run_system_once(world::spawn_world) {
            error!("rebuilding the world: {e}");
        }
    }
}

/// Converts route coordinates (f64, metres) to a Bevy vector.
///
/// Phase 1 routes are small enough for f32. Large worlds use tile-local
/// coordinates and a floating origin (spec §4.5).
pub fn to_vec3(p: [f64; 3]) -> Vec3 {
    Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)
}

/// Horizontal bounding box of a route: `([min_x, min_z], [max_x, max_z])`.
pub fn route_bounds(route: &Route) -> ([f64; 2], [f64; 2]) {
    route.points().iter().fold(
        ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        |(min, max), p| {
            (
                [min[0].min(p[0]), min[1].min(p[2])],
                [max[0].max(p[0]), max[1].max(p[2])],
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(app: &mut App) -> Vec<Entity> {
        let w = app.world_mut();
        let mut q = w.query_filtered::<Entity, With<world::SceneEntity>>();
        let mut v: Vec<Entity> = q.iter(w).collect();
        v.sort();
        v
    }

    fn avatars(app: &mut App) -> usize {
        let w = app.world_mut();
        w.query::<&riders::Avatar>().iter(w).count()
    }

    /// The shadow-casting lights: (directional lights, those of them
    /// casting shadows, spot and point lights casting shadows).
    fn shadow_lights(app: &mut App) -> (usize, usize, usize) {
        let w = app.world_mut();
        let dirs: Vec<bool> = w
            .query::<&DirectionalLight>()
            .iter(w)
            .map(|d| d.shadow_maps_enabled)
            .collect();
        let spots = w
            .query::<&SpotLight>()
            .iter(w)
            .filter(|s| s.shadow_maps_enabled)
            .count();
        let points = w
            .query::<&PointLight>()
            .iter(w)
            .filter(|p| p.shadow_maps_enabled)
            .count();
        (
            dirs.len(),
            dirs.iter().filter(|s| **s).count(),
            spots + points,
        )
    }

    /// Regression (user report 2026-11-13, "two shadows of the rider"):
    /// one sun, the only light that casts shadows, at every time of day
    /// (with the bike lights on at dusk and night) and after ride
    /// switches; the bike lamps cast none.
    #[test]
    fn one_shadow_casting_light_at_every_time_and_after_switches() {
        let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
        let sky = |hour: u32, minute: u32| {
            let (ms, _) = zone.instant((2026, 11, 13), (hour, minute, 0)).unwrap();
            let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
            sky::SkyView {
                hud: sky.hud_clock(),
                sky,
            }
        };
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(RiderView {
            id: RiderId(1),
            name: "a".into(),
            state: RiderState::default(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: ocw_core::ProfileId::Road,
            look: None,
            // Lights fitted (Phase 9 Q3): the lamps are the set's.
            parts: vec!["lights.set".into()],
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        view.sky = Some(sky(12, 0));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<crate::gear::GearMaterial>()
            .init_asset::<see_through::SeeThroughMaterial>()
            .insert_resource(view)
            .add_plugins(console::ConsoleCorePlugin)
            .add_plugins((world::WorldPlugin, riders::RidersPlugin, sky::SkyPlugin));
        app.world_mut().resource_mut::<sky::SkySettings>().mode = sky::SkyMode::Simple;
        app.update();
        app.update();
        assert_eq!(shadow_lights(&mut app), (1, 1, 0), "noon");
        for round in 0..3 {
            for (h, m) in [
                (7, 40),
                (8, 0),
                (10, 0),
                (16, 30),
                (16, 55),
                (17, 15),
                (22, 0),
                (12, 0),
            ] {
                app.world_mut().resource_mut::<RideView>().sky = Some(sky(h, m));
                app.update();
                app.update();
                let (dirs, casting, others) = shadow_lights(&mut app);
                assert_eq!(dirs, 1, "{h}:{m:02} round {round}: one sun");
                assert!(casting <= 1, "{h}:{m:02} round {round}");
                assert_eq!(others, 0, "{h}:{m:02}: no lamp casts shadows");
                let w = app.world_mut();
                let lamp_meshes = w
                    .query_filtered::<Has<bevy::light::NotShadowCaster>, (With<sky::BikeLamp>, With<Mesh3d>)>()
                    .iter(w)
                    .collect::<Vec<_>>();
                assert_eq!(
                    lamp_meshes.len(),
                    3,
                    "front and rear lamp's halo, the drawn light pool"
                );
                assert!(lamp_meshes.iter().all(|off| *off), "lamps cast no shadow");
            }
            // A ride switch: the old sun goes with the old world.
            app.world_mut().resource_mut::<RideView>().route = if round % 2 == 0 {
                Route::test_hills()
            } else {
                Route::test_loop()
            };
            rebuild_scene(app.world_mut());
            app.update();
            app.update();
            assert_eq!(shadow_lights(&mut app).0, 1, "after switch {round}");
        }
    }

    #[test]
    fn a_ride_switch_rebuilds_the_world_and_the_riders() {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(RiderView {
            id: RiderId(1),
            name: "a".into(),
            state: RiderState::default(),
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: ocw_core::ProfileId::Road,
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<crate::gear::GearMaterial>()
            .init_asset::<see_through::SeeThroughMaterial>()
            .insert_resource(view)
            .add_plugins((world::WorldPlugin, riders::RidersPlugin));
        app.update();
        let first = scene(&mut app);
        assert!(first.len() > 100, "light, terrain, road, trees, arch");
        assert!(app.world().contains_resource::<Ground>());
        assert_eq!(avatars(&mut app), 1);
        // The app replaces the view (another route, a new session), then
        // rebuilds: nothing of the old world is left.
        app.world_mut().resource_mut::<RideView>().route = Route::test_hills();
        rebuild_scene(app.world_mut());
        let second = scene(&mut app);
        assert!(second.len() > 100);
        assert!(second.iter().all(|e| !first.contains(e)));
        assert_eq!(avatars(&mut app), 0, "the avatars are spawned afresh");
        app.update();
        assert_eq!(avatars(&mut app), 1);
        assert_eq!(scene(&mut app), second, "built once");
        // Without the render assets (headless app tests) only the despawning runs.
        let mut bare = App::new();
        bare.add_plugins(MinimalPlugins);
        rebuild_scene(bare.world_mut());
    }
}
