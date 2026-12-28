//! Road vehicles in the frame (spec 14 Phase 18, 18E T5, T7): the view
//! type the client fills ([`VehicleView`] in [`RideView::vehicles`]), the
//! vehicles drawn with their models ([`models`]: instanced, levels of
//! detail within the quality's budget ([`lod`]), lamps ([`lamps`]), the
//! colours of the region ([`look`]), turning wheels, the trailer, spray),
//! and a **debug view** – one plain box per vehicle in its class's size
//! and a colour from its look seed, with red brake lamps – instead of the
//! models behind the dev switch [`TrafficDebug`] (`OCW_TRAFFIC_BOXES=1` in
//! the environment, or the console command `traffic.boxes on`).

pub mod lamps;
pub mod lod;
pub mod look;
pub mod models;
pub mod sheet;
pub mod signs;
pub mod skin;

use std::collections::BTreeMap;

use bevy::prelude::*;
use ocw_sim::traffic::VehicleClass;
use ocw_sim::traffic::stand::Stand;

use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
use crate::{RideView, to_vec3};

/// A road vehicle as the renderer sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleView {
    pub id: u32,
    pub class: VehicleClass,
    /// Seeds the look: body shape and colour (T7).
    pub look: u32,
    /// The ground under the centre of the vehicle (local metres, y up),
    /// in its lane.
    pub pos: [f64; 3],
    /// The direction it drives (unit, x, z).
    pub heading: [f64; 2],
    /// Metres right of the road's centreline (its lane).
    pub lateral: f64,
    pub lane: u8,
    pub speed: f64,
    /// Braking or standing: the brake lamps are lit.
    pub braking: bool,
    /// The indicator set: turning at the next junction or pulling out.
    pub indicator: Indicator,
    /// A bus on its line (spec 18B): its line's id (`ocw_sim::traffic::
    /// bus::LineId`; 0 none) and its doors open at a stop.
    pub line: u32,
    pub doors: bool,
    /// A parked car (static, its lamps off).
    pub parked: bool,
    /// The plane a parked car's wheels stand on (from the simulation, the
    /// same for everybody; `None`: the vehicle tilts with the ground).
    pub stand: Option<Stand>,
    /// The drawn road under a driving vehicle (`None`: it stands on the
    /// ground's slope, e.g. a parked car).
    pub road: Option<RoadUnder>,
}

/// The heights of the drawn road under a vehicle, relative to its `pos`
/// (the surfaces the riders' wheels stand on, junctions included): the
/// body's pitch, roll and height come from them. The terrain mesh does not
/// give them: it lies anywhere below the road (spec 4.8.3), and its 5 m
/// triangles made cars rise and fall on a flat road.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct RoadUnder {
    /// How far ahead of and behind the middle the heights are (m) …
    pub reach_m: f32,
    pub ahead: f32,
    pub behind: f32,
    /// … and how far to each side of it.
    pub half_m: f32,
    pub right: f32,
    pub left: f32,
}

impl RoadUnder {
    /// How far ahead of and behind the middle (m) and to each side the
    /// heights are taken for `class`: about its axles and wheels.
    pub fn reach(class: VehicleClass) -> (f64, f64) {
        let size = class_size(class);
        (f64::from(0.3 * size.z), f64::from(0.4 * size.x))
    }

    /// The road's height `along` metres ahead of the middle.
    pub fn along(&self, along: f32) -> f32 {
        let h = if along >= 0.0 {
            self.ahead
        } else {
            self.behind
        };
        h * along.abs() / self.reach_m.max(0.1)
    }

    /// How a body with its axles `df` and `dr` metres ahead of the middle
    /// (`dr` < `df`) at height `y` sits on the road.
    pub fn tilt(&self, y: f64, df: f32, dr: f32) -> BodyTilt {
        let (hf, hr) = (self.along(df), self.along(dr));
        BodyTilt {
            pitch: ((hf - hr) / (df - dr).max(0.1))
                .atan()
                .clamp(-MAX_PITCH, MAX_PITCH),
            roll: ((self.right - self.left) / (2.0 * self.half_m).max(0.1))
                .atan()
                .clamp(-MAX_ROLL, MAX_ROLL),
            mid_y: y as f32 + 0.5 * (hf + hr) + crate::ROAD_SURFACE_LIFT_M,
        }
    }
}

/// What a vehicle did to the local rider (the server's T4 events, spec
/// 18E T7), numbered by the client.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VehicleCue {
    /// Rising: a new cue has a higher number.
    pub seq: u64,
    pub vehicle: u32,
    pub kind: VehicleCueKind,
    /// The client time it came (s).
    pub at_s: f64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum VehicleCueKind {
    /// A short honk (mostly polite, some realism, lunatics; Q8).
    Honk,
    /// It finished passing the rider.
    Passed,
    /// It closes in from behind, reaching the rider in `seconds`.
    Approaching { seconds: f64 },
}

/// A vehicle's indicator (spec 18E T7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Indicator {
    #[default]
    Off,
    Left,
    Right,
}

impl VehicleView {
    /// The yaw of the heading (rad, about +Y; 0 = −Z, as the riders).
    pub fn yaw(&self) -> f32 {
        (-self.heading[0]).atan2(-self.heading[1]) as f32
    }
}

/// How a vehicle's body sits on the road under it (the car-on-a-slope fix):
/// pitched from the road heights under its axles, rolled from those under
/// its left and right wheels, and set so the wheels' contacts lie on the
/// surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyTilt {
    /// Nose up (rad, about +X in the model's frame).
    pub pitch: f32,
    /// Right side up (rad, about +Z).
    pub roll: f32,
    /// The surface height under the middle between the axles (NaN: level
    /// on the view's own height).
    pub mid_y: f32,
}

impl BodyTilt {
    pub const LEVEL: BodyTilt = BodyTilt {
        pitch: 0.0,
        roll: 0.0,
        mid_y: f32::NAN,
    };
}

/// The tilt of a parked car on the plane it stands on, its axles' middle
/// `mid` metres ahead of the view's point `pos`.
pub fn stand_tilt(pos: [f64; 3], stand: Stand, mid: f32) -> BodyTilt {
    let pitch = stand.along.atan();
    BodyTilt {
        pitch: pitch as f32,
        // About the pitched body's own long axis.
        roll: (stand.across * pitch.cos()).atan() as f32,
        mid_y: (pos[1] + stand.along * f64::from(mid)) as f32 + crate::ROAD_SURFACE_LIFT_M,
    }
}

/// The most a body tilts (rad): steeper readings are a tunnel, a bridge or
/// a seam in the data, not a slope.
const MAX_PITCH: f32 = 0.45;
const MAX_ROLL: f32 = 0.14;

/// The tilt of a vehicle at `pos` (local metres; `pos[1]` is the road
/// profile's height under it, which is what the vehicle stands on) heading
/// `heading`, with its front axle `df` metres ahead of the view's point, its
/// rear axle `dr` metres behind it (`dr` < `df`, both signed along the
/// heading) and `half_track` the wheels' half distance. `surface` is the
/// surface height at local (x, z), as [`crate::Ground`]: only its *slope*
/// is used (the terrain mesh may lie a little off the drawn road, so the
/// height itself stays the road's own); a reading far from the vehicle's
/// own height (a tunnel roof, a bridge deck over it) is not the road under
/// it and gives a level body on `pos`'s own height. The road surface is
/// drawn [`crate::ROAD_SURFACE_LIFT_M`] above the profile.
pub fn body_tilt(
    pos: [f64; 3],
    heading: [f64; 2],
    df: f32,
    dr: f32,
    half_track: f32,
    surface: &dyn Fn(f64, f64) -> Option<f64>,
) -> BodyTilt {
    let right = [-heading[1], heading[0]];
    let at = |along: f32, side: f32| -> Option<f64> {
        let (a, s) = (f64::from(along), f64::from(side));
        surface(
            pos[0] + heading[0] * a + right[0] * s,
            pos[2] + heading[1] * a + right[1] * s,
        )
    };
    let lift = crate::ROAD_SURFACE_LIFT_M;
    let level = BodyTilt {
        pitch: 0.0,
        roll: 0.0,
        mid_y: pos[1] as f32 + lift,
    };
    let (Some(h0), Some(hf), Some(hr)) = (at(0.0, 0.0), at(df, 0.0), at(dr, 0.0)) else {
        return level;
    };
    // Plausible: within a grade of 30 % over the reach, plus a margin.
    let plausible = |h: f64, reach: f32| (h - h0).abs() <= 0.3 + 0.3 * f64::from(reach);
    if !plausible(hf, df.abs()) || !plausible(hr, dr.abs()) {
        return level;
    }
    let mid = 0.5 * (df + dr);
    let span = (df - dr).max(0.1);
    let pitch = (((hf - hr) as f32) / span)
        .atan()
        .clamp(-MAX_PITCH, MAX_PITCH);
    // The sides at the middle between the axles.
    let roll = match (at(mid, half_track), at(mid, -half_track)) {
        (Some(r), Some(l)) if plausible(r, half_track) && plausible(l, half_track) => {
            (((r - l) as f32) / (2.0 * half_track).max(0.1))
                .atan()
                .clamp(-MAX_ROLL, MAX_ROLL)
        }
        _ => 0.0,
    };
    BodyTilt {
        pitch,
        roll,
        // The road's own height under the middle between the axles.
        mid_y: pos[1] as f32 + (0.5 * (hf + hr) - h0) as f32 + lift,
    }
}

/// The root transform of a body whose model has the middle between its
/// axles at model z `axle_mid_z`, the lowest points of its wheels at model
/// y `ground_y` and the middle of its length at `centre_z`, on the view's
/// point `pos`, tilted by `tilt`: the point under the middle between the
/// axles (at the wheels' lowest points) stays on the surface.
pub fn tilted_root(
    pos: [f64; 3],
    yaw: f32,
    centre_z: f32,
    axle_mid_z: f32,
    ground_y: f32,
    tilt: BodyTilt,
) -> Transform {
    let mut p = to_vec3(pos);
    p.y += crate::ROAD_SURFACE_LIFT_M;
    if !tilt.mid_y.is_nan() {
        p.y = tilt.mid_y;
    }
    let yaw_q = Quat::from_rotation_y(yaw);
    // The point between the axles on the ground, in the world.
    let mid = p + yaw_q * Vec3::new(0.0, 0.0, axle_mid_z - centre_z);
    let rot = yaw_q * Quat::from_rotation_x(tilt.pitch) * Quat::from_rotation_z(tilt.roll);
    let p = mid - rot * Vec3::new(0.0, ground_y, axle_mid_z);
    Transform::from_translation(p).with_rotation(rot)
}

/// Length, width and height of a class's debug box (m; the T6 models'
/// typical sizes).
pub fn class_size(class: VehicleClass) -> Vec3 {
    match class {
        VehicleClass::Car => Vec3::new(1.8, 1.5, 4.5),
        VehicleClass::Van => Vec3::new(2.0, 2.4, 5.4),
        VehicleClass::Lorry => Vec3::new(2.5, 3.6, 12.0),
        VehicleClass::Bus => Vec3::new(2.55, 3.1, 12.0),
        VehicleClass::Motorbike => Vec3::new(0.8, 1.4, 2.2),
        VehicleClass::Tractor => Vec3::new(2.4, 2.8, 4.5),
    }
}

/// The body colour of a look seed: mostly greys, whites and blacks, a
/// few colours (18B's palette of real-world car colours).
pub fn look_colour(look: u32) -> Color {
    const PALETTE: [[f32; 3]; 12] = [
        [0.92, 0.92, 0.92],
        [0.85, 0.86, 0.88],
        [0.55, 0.56, 0.58],
        [0.35, 0.36, 0.38],
        [0.08, 0.08, 0.09],
        [0.12, 0.13, 0.15],
        [0.65, 0.66, 0.68],
        [0.95, 0.95, 0.93],
        [0.55, 0.06, 0.06],
        [0.08, 0.18, 0.45],
        [0.12, 0.32, 0.18],
        [0.75, 0.55, 0.15],
    ];
    let c = PALETTE[(look.wrapping_mul(2_654_435_761) >> 28) as usize % PALETTE.len()];
    Color::srgb(c[0], c[1], c[2])
}

/// The dev switch of the debug boxes (off: nothing is drawn; T7 draws
/// the models).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrafficDebug {
    pub boxes: bool,
}

impl Default for TrafficDebug {
    fn default() -> Self {
        Self {
            boxes: std::env::var("OCW_TRAFFIC_BOXES").is_ok_and(|v| v != "0" && !v.is_empty()),
        }
    }
}

/// The dev switch `traffic.demo`: a fixed set of cars, a van, a bus and a
/// lorry standing in both lanes, for pictures of how they sit on a grade and
/// in the light.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TrafficDemo {
    #[default]
    Off,
    /// Around the local rider (`on`).
    Around,
    /// All of them before the rider (`ahead`): on a free ride, whose path
    /// begins where the rider was put.
    Ahead,
    /// One vehicle of a class ahead in the rider's lane, with
    /// this look seed, so far ahead (m) (`car`, `van`, … `[SEED] [--at M]`).
    One(VehicleClass, u32, u32),
    /// Parked cars and a van close behind each other at the right edge
    /// (`parked`).
    Parked,
    /// As many cars and vans as the High preset draws in full detail, four
    /// rows of 15 before the rider (`jam`): the worst case, for measuring.
    Jam,
    /// A summer weekend's street before the rider: motorbikes between cars
    /// and a van, in both lanes (`street`).
    Street,
}

/// How far ahead of the rider the demo's single vehicle stands by itself (m).
pub const DEMO_ONE_M: u32 = 14;

/// The demo vehicles at the local rider on their way, in their lanes: the
/// right lane drives the rider's way, the left lane against it.
pub fn demo_vehicles(view: &RideView, demo: TrafficDemo) -> Vec<VehicleView> {
    let Some(rider) = view.riders.iter().find(|r| r.is_local) else {
        return Vec::new();
    };
    let d0 = rider.state.distance;
    let track = view.track(rider.id);
    // (class, metres ahead, metres right of the centre line, look)
    let metres = match demo {
        TrafficDemo::Off => return Vec::new(),
        TrafficDemo::One(c, look, at) => {
            return demo_at(track, d0, &[(c, f64::from(at), 1.8, look)], false);
        }
        TrafficDemo::Parked => {
            let set: Vec<_> = (0..7u32)
                .map(|i| {
                    let c = if i == 1 {
                        VehicleClass::Van
                    } else {
                        VehicleClass::Car
                    };
                    (c, 7.0 + 6.2 * f64::from(i), 2.1, 101 + 37 * i)
                })
                .collect();
            return demo_at(track, d0, &set, true);
        }
        TrafficDemo::Jam => return demo_at(track, d0, &jam(), false),
        TrafficDemo::Street => {
            use VehicleClass::{Car, Motorbike, Van};
            // (Class, metres ahead, look; to the right, to the left.)
            let right = [
                (Motorbike, 9.0, 3),
                (Motorbike, 14.0, 12),
                (Car, 21.0, 23),
                (Motorbike, 27.5, 21),
                (Van, 35.0, 12),
                (Motorbike, 42.5, 34),
            ];
            let left = [
                (Motorbike, 11.5, 45),
                (Car, 18.0, 41),
                (Motorbike, 24.0, 58),
                (Motorbike, 28.5, 66),
                (Car, 35.0, 7),
                (Motorbike, 41.5, 70),
            ];
            let set: Vec<_> = right
                .map(|(c, at, look)| (c, at, if c == Motorbike { 1.6 } else { 1.8 }, look))
                .into_iter()
                .chain(left.map(|(c, at, look)| (c, at, -1.8, look)))
                .collect();
            return demo_at(track, d0, &set, false);
        }
        TrafficDemo::Around => [-5.0, 11.0, -3.0, 15.0],
        TrafficDemo::Ahead => [7.0, 26.0, 9.0, 17.0],
    };
    // (class, metres ahead of the rider, right lane?)
    let set = [
        (VehicleClass::Car, metres[0], 1.8, 7),
        (VehicleClass::Bus, metres[1], 1.8, 18),
        (VehicleClass::Van, metres[2], -1.8, 29),
        (VehicleClass::Lorry, metres[3], -1.8, 40),
    ];
    demo_at(track, d0, &set, false)
}

/// The jam's vehicles as [`demo_at`] takes them.
fn jam() -> Vec<(VehicleClass, f64, f64, u32)> {
    (0..60u32)
        .map(|i| {
            let c = if i % 6 == 5 {
                VehicleClass::Van
            } else {
                VehicleClass::Car
            };
            let row = [1.8, -1.8, 4.6, -4.6][i as usize % 4];
            (c, 9.0 + 9.0 * f64::from(i / 4), row, 11 + 37 * i)
        })
        .collect()
}

/// Vehicles standing on `track`: (class, metres from `d0`, metres right of
/// the centre line, look); left of it they face the other way. They take the
/// road's own slope: the terrain's beside a gallery or on a deck is another.
fn demo_at(
    track: &dyn ocw_world::Track,
    d0: f64,
    set: &[(VehicleClass, f64, f64, u32)],
    parked: bool,
) -> Vec<VehicleView> {
    set.iter()
        .enumerate()
        .map(|(i, &(class, ahead, lateral, look))| {
            let at = (d0 + ahead).max(0.0);
            let p = track.sample(at);
            let right = lateral >= 0.0;
            let pos = p.offset_position(lateral);
            let (reach, half) = RoadUnder::reach(class);
            let way = if right { 1.0 } else { -1.0 };
            let rise = |d: f64| (track.sample((at + way * d).max(0.0)).position[1] - pos[1]) as f32;
            let road = RoadUnder {
                reach_m: reach as f32,
                ahead: rise(reach),
                behind: rise(-reach),
                half_m: half as f32,
                right: 0.0,
                left: 0.0,
            };
            let dir = if right {
                p.direction
            } else {
                [-p.direction[0], -p.direction[1]]
            };
            VehicleView {
                id: 900_001 + i as u32,
                class,
                look,
                pos,
                heading: dir,
                lateral,
                lane: u8::from(!right),
                speed: 0.0,
                braking: false,
                indicator: Indicator::Off,
                line: 0,
                doors: false,
                parked,
                stand: None,
                road: Some(road),
            }
        })
        .collect()
}

fn demo_command(world: &mut World, m: &clap::ArgMatches) -> Result<String, String> {
    if let Some(v) = m.get_one::<String>("on") {
        world.insert_resource(match v.as_str() {
            "on" => TrafficDemo::Around,
            "ahead" => TrafficDemo::Ahead,
            "parked" => TrafficDemo::Parked,
            "jam" => TrafficDemo::Jam,
            "street" => TrafficDemo::Street,
            "car" | "van" | "lorry" | "bus" | "motorbike" | "tractor" => TrafficDemo::One(
                match v.as_str() {
                    "car" => VehicleClass::Car,
                    "van" => VehicleClass::Van,
                    "lorry" => VehicleClass::Lorry,
                    "bus" => VehicleClass::Bus,
                    "motorbike" => VehicleClass::Motorbike,
                    _ => VehicleClass::Tractor,
                },
                m.get_one::<u32>("look").copied().unwrap_or(7),
                m.get_one::<u32>("at").copied().unwrap_or(DEMO_ONE_M),
            ),
            _ => TrafficDemo::Off,
        });
    }
    Ok(format!(
        "traffic demo: {:?}",
        world
            .get_resource::<TrafficDemo>()
            .copied()
            .unwrap_or_default()
    ))
}

/// Draws [`RideView::vehicles`] as boxes while [`TrafficDebug::boxes`],
/// else with their models ([`models::VehicleModelsPlugin`]).
pub struct TrafficDebugPlugin;

impl Plugin for TrafficDebugPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TrafficDebug>()
            .init_resource::<BoxEntities>()
            .add_systems(PostUpdate, draw_boxes)
            .console_command(ConsoleCommand::new(
                Permission::User,
                clap::Command::new("traffic.boxes")
                    .about("Road vehicles as debug boxes instead of their models (spec 18E T5, T7)")
                    .arg(
                        clap::Arg::new("on")
                            .value_parser(["on", "off"])
                            .help("on | off (without: what it is)"),
                    ),
                boxes_command,
            ))
            .init_resource::<TrafficDemo>()
            .console_command(ConsoleCommand::new(
                Permission::User,
                clap::Command::new("traffic.demo")
                    .about("Dev: a car, a van, a bus and a lorry in both lanes around the rider (on) or all before them (ahead, for free rides), one of a class before them (car, van, lorry, bus, motorbike, tractor with a look seed), a row of parked cars (parked), 60 cars and vans in four rows (jam) or motorbikes between cars in both lanes (street), for pictures of vehicles on slopes and in the light")
                    .arg(
                        clap::Arg::new("on")
                            .value_parser([
                                "on",
                                "ahead",
                                "car",
                                "van",
                                "lorry",
                                "bus",
                                "motorbike",
                                "tractor",
                                "parked",
                                "jam",
                                "street",
                                "off",
                            ])
                            .help("on | ahead | CLASS [LOOK] | parked | street | off"),
                    )
                    .arg(
                        clap::Arg::new("look")
                            .value_parser(clap::value_parser!(u32))
                            .help("The look seed of a CLASS (its colour, plate and age)"),
                    )
                    .arg(
                        clap::Arg::new("at")
                            .long("at")
                            .value_parser(clap::value_parser!(u32))
                            .help("How far ahead a CLASS stands (m; 14)"),
                    ),
                demo_command,
            ));
    }
}

fn boxes_command(world: &mut World, m: &clap::ArgMatches) -> Result<String, String> {
    if let Some(v) = m.get_one::<String>("on") {
        world.resource_mut::<TrafficDebug>().boxes = v == "on";
    }
    let n = world.resource::<RideView>().vehicles.len();
    let d = world
        .get_resource::<models::TrafficDrawStats>()
        .cloned()
        .unwrap_or_default();
    Ok(format!(
        "traffic boxes: {} ({n} vehicles near the rider; models drawn: {} near, {} lod1, {} boxes, {} not drawn; {} with headlights, {} braking, {} indicating, {} spot lights, {} spray plumes)",
        if world.resource::<TrafficDebug>().boxes {
            "on"
        } else {
            "off"
        },
        d.near,
        d.lod1,
        d.boxes,
        d.culled,
        d.head,
        d.brake,
        d.blinking,
        d.spots,
        d.spray
    ))
}

#[derive(Component)]
struct VehicleBox;

#[derive(Resource, Default)]
struct BoxEntities {
    boxes: BTreeMap<u32, Entity>,
    mesh: Option<Handle<Mesh>>,
    lamp_mesh: Option<Handle<Mesh>>,
    lamp_on: Option<Handle<StandardMaterial>>,
    lamp_off: Option<Handle<StandardMaterial>>,
    colours: BTreeMap<u32, Handle<StandardMaterial>>,
}

#[derive(Component)]
struct BrakeLamp;

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
fn draw_boxes(
    mut commands: Commands,
    view: Res<RideView>,
    debug: Res<TrafficDebug>,
    mut ents: ResMut<BoxEntities>,
    ground: Option<Res<crate::Ground>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    mut boxes: Query<&mut Transform, With<VehicleBox>>,
    children: Query<&Children>,
    mut lamps: Query<&mut MeshMaterial3d<StandardMaterial>, With<BrakeLamp>>,
) {
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    let ents = &mut *ents;
    let shown: &[VehicleView] = if debug.boxes { &view.vehicles } else { &[] };
    ents.boxes.retain(|id, e| {
        let keep = shown.iter().any(|v| v.id == *id);
        if !keep {
            commands.entity(*e).despawn();
        }
        keep
    });
    if shown.is_empty() {
        return;
    }
    let mesh = ents
        .mesh
        .get_or_insert_with(|| meshes.add(Cuboid::new(1.0, 1.0, 1.0)))
        .clone();
    let lamp_mesh = ents
        .lamp_mesh
        .get_or_insert_with(|| meshes.add(Cuboid::new(0.3, 0.15, 0.05)))
        .clone();
    let lamp_on = ents
        .lamp_on
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.1, 0.05),
                emissive: LinearRgba::rgb(12.0, 0.6, 0.3),
                unlit: true,
                ..default()
            })
        })
        .clone();
    let lamp_off = ents
        .lamp_off
        .get_or_insert_with(|| {
            materials.add(StandardMaterial {
                base_color: Color::srgb(0.35, 0.04, 0.03),
                ..default()
            })
        })
        .clone();
    for v in shown {
        let size = class_size(v.class);
        // The wheels at about 0.15 and 0.85 of the box's length.
        let (df, dr) = (0.35 * size.z, -0.35 * size.z);
        let tilt = match (v.road, ground.as_ref()) {
            (Some(r), _) => r.tilt(v.pos[1], df, dr),
            (None, Some(g)) => body_tilt(v.pos, v.heading, df, dr, 0.4 * size.x, &*g.0),
            (None, None) => BodyTilt::LEVEL,
        };
        let base = tilted_root(v.pos, v.yaw(), 0.0, 0.0, 0.0, tilt);
        let t = Transform {
            translation: base.translation + base.rotation * (Vec3::Y * size.y / 2.0),
            rotation: base.rotation,
            scale: size,
        };
        let e = *ents.boxes.entry(v.id).or_insert_with(|| {
            let colour = ents
                .colours
                .entry(v.look % 64)
                .or_insert_with(|| {
                    materials.add(StandardMaterial {
                        base_color: look_colour(v.look),
                        perceptual_roughness: 0.5,
                        ..default()
                    })
                })
                .clone();
            commands
                .spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(colour),
                    t,
                    VehicleBox,
                    crate::profile::ProfileGroup(crate::profile::Category::Traffic),
                ))
                .with_children(|c| {
                    // The lamps at the back (+Z in the box's frame, unit
                    // cube: undo the scale for their own size).
                    for side in [-0.35_f32, 0.35] {
                        c.spawn((
                            Mesh3d(lamp_mesh.clone()),
                            MeshMaterial3d(lamp_off.clone()),
                            Transform {
                                translation: Vec3::new(side, 0.1, 0.51),
                                scale: Vec3::ONE / size,
                                ..default()
                            },
                            BrakeLamp,
                        ));
                    }
                })
                .id()
        });
        if let Ok(mut tf) = boxes.get_mut(e) {
            *tf = t;
        }
        if let Ok(kids) = children.get(e) {
            for k in kids.iter() {
                if let Ok(mut m) = lamps.get_mut(k) {
                    let want = if v.braking { &lamp_on } else { &lamp_off };
                    if m.0 != *want {
                        m.0 = want.clone();
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_follows_the_heading() {
        let v = |h: [f64; 2]| VehicleView {
            id: 1,
            class: VehicleClass::Car,
            look: 0,
            pos: [0.0; 3],
            heading: h,
            lateral: 0.0,
            lane: 0,
            speed: 0.0,
            braking: false,
            indicator: Indicator::Off,
            line: 0,
            doors: false,
            parked: false,
            stand: None,
            road: None,
        };
        // Facing −Z: no turn; +X (east): a quarter turn clockwise seen
        // from above (−π/2 about +Y).
        assert!(v([0.0, -1.0]).yaw().abs() < 1e-6);
        let r = Quat::from_rotation_y(v([1.0, 0.0]).yaw()) * Vec3::NEG_Z;
        assert!((r - Vec3::X).length() < 1e-5, "{r}");
    }

    /// A road climbing `grade` (rise per metre) along +Z-minus, i.e. height
    /// = base - grade * z, with an optional crest or dip.
    fn road(grade: f64, bump: f64) -> impl Fn(f64, f64) -> Option<f64> {
        move |_x, z| Some(-grade * z + bump * (-(z / 6.0).powi(2)).exp())
    }

    /// The four wheels' contact points of a 2.7 m wheelbase car: world y
    /// error against the road.
    fn wheel_errors(grade: f64, bump: f64, yaw_heading: [f64; 2]) -> Vec<f32> {
        let f = road(grade, bump);
        let pos = [3.0, f(3.0, 0.0).unwrap(), 0.0];
        let (df, dr, half) = (1.35_f32, -1.35_f32, 0.8_f32);
        let tilt = body_tilt(pos, yaw_heading, df, dr, half, &f);
        // Model: axles at z = -1.35 / 1.35 about the centre (centre_z 0).
        let tf = tilted_root(
            pos,
            VehicleView {
                heading: yaw_heading,
                ..test_view()
            }
            .yaw(),
            0.0,
            0.0,
            0.0,
            tilt,
        );
        let mut out = Vec::new();
        for z in [-1.35_f32, 1.35] {
            for x in [-0.8_f32, 0.8] {
                let w = tf.transform_point(Vec3::new(x, 0.0, z));
                let h = f(f64::from(w.x), f64::from(w.z)).unwrap() as f32;
                out.push(w.y - h - crate::ROAD_SURFACE_LIFT_M);
            }
        }
        out
    }

    fn test_view() -> VehicleView {
        VehicleView {
            id: 1,
            class: VehicleClass::Car,
            look: 0,
            pos: [0.0; 3],
            heading: [0.0, -1.0],
            lateral: 0.0,
            lane: 0,
            speed: 0.0,
            braking: false,
            indicator: Indicator::Off,
            line: 0,
            doors: false,
            parked: false,
            stand: None,
            road: None,
        }
    }

    #[test]
    fn a_car_on_a_grade_has_all_wheels_on_the_road() {
        // 10 % uphill (heading -Z, height rises with -z) and downhill.
        for (grade, heading) in [
            (0.10, [0.0, -1.0]),
            (0.10, [0.0, 1.0]),
            (-0.10, [0.0, -1.0]),
        ] {
            let e = wheel_errors(grade, 0.0, heading);
            assert!(
                e.iter().all(|e| e.abs() < 0.03),
                "{grade} {heading:?}: {e:?}"
            );
        }
        // Level stays level.
        let e = wheel_errors(0.0, 0.0, [0.0, -1.0]);
        assert!(e.iter().all(|e| e.abs() < 1e-4), "{e:?}");
    }

    #[test]
    fn a_car_over_a_crest_and_a_dip_keeps_its_axles_on_the_road() {
        // The axles rule: both axles touch; the body between may float or
        // sink a little (the surface is not straight between them).
        for bump in [0.6, -0.6] {
            let e = wheel_errors(0.05, bump, [0.0, -1.0]);
            assert!(e.iter().all(|e| e.abs() < 0.12), "{bump}: {e:?}");
        }
    }

    #[test]
    fn a_tunnel_roof_is_not_the_road() {
        let f = |_x: f64, _z: f64| Some(9.0);
        let t = body_tilt([0.0, 0.0, 0.0], [0.0, -1.0], 1.35, -1.35, 0.8, &f);
        assert_eq!((t.pitch, t.roll), (0.0, 0.0));
        assert!((t.mid_y - crate::ROAD_SURFACE_LIFT_M).abs() < 1e-6);
    }

    #[test]
    fn a_terrain_below_the_road_does_not_sink_the_body() {
        // The terrain mesh lies 0.3 m under the drawn road: only its slope
        // is taken, the height stays the road's.
        let f = |_x: f64, z: f64| Some(-0.1 * z - 0.3);
        let t = body_tilt([0.0, 5.0, 0.0], [0.0, -1.0], 1.35, -1.35, 0.8, &f);
        assert!(
            (t.mid_y - 5.0 - crate::ROAD_SURFACE_LIFT_M).abs() < 1e-4,
            "{t:?}"
        );
        assert!(t.pitch > 0.09 && t.pitch < 0.11);
    }

    #[test]
    fn looks_vary_and_sizes_fit_the_classes() {
        let colours: std::collections::BTreeSet<String> = (0..64u32)
            .map(|l| format!("{:?}", look_colour(l.wrapping_mul(7919))))
            .collect();
        assert!(colours.len() >= 6, "{}", colours.len());
        assert!(class_size(VehicleClass::Lorry).z > class_size(VehicleClass::Car).z * 2.0);
        assert!(class_size(VehicleClass::Motorbike).x < 1.0);
    }

    /// The demo's vehicles tilt with their road, not with the ground beside
    /// it: along a grade they pitch, and they never lean.
    #[test]
    fn the_demo_vehicles_do_not_lean() {
        let view = RideView::new(ocw_world::Route::test_loop());
        assert!(
            demo_vehicles(&view, TrafficDemo::Ahead).is_empty(),
            "no rider"
        );
        let track = view.track(ocw_core::RiderId(0));
        let set = [
            (VehicleClass::Car, 5.0, 1.8, 7),
            (VehicleClass::Van, 60.0, -1.8, 8),
        ];
        for d0 in [0.0, 300.0, 700.0] {
            for v in demo_at(track, d0, &set, false) {
                let r = v.road.expect("on the road");
                let tilt = r.tilt(v.pos[1], 1.3, -1.3);
                assert_eq!(tilt.roll, 0.0);
                let p = track.sample(d0 + if v.lateral > 0.0 { 5.0 } else { 60.0 });
                let up = p.grade as f32 * v.lateral.signum() as f32;
                assert!((tilt.pitch.tan() - up).abs() < 0.03, "{tilt:?} {up}");
            }
        }
    }

    #[test]
    fn the_jam_fills_the_budget_of_near_vehicles() {
        let near = lod::budget(crate::quality::QualityLevel::High).near;
        let jam = jam();
        assert_eq!(jam.len(), near);
        assert!(jam.iter().all(|v| v.1 < f64::from(lod::NEAR_M)));
    }

    #[test]
    fn boxes_follow_the_view_behind_the_switch() {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .add_plugins(TrafficDebugPlugin);
        app.insert_resource(TrafficDebug { boxes: true });
        let car = VehicleView {
            id: 7,
            class: VehicleClass::Car,
            look: 3,
            pos: [10.0, 2.0, -5.0],
            heading: [0.0, -1.0],
            lateral: 1.5,
            lane: 0,
            speed: 10.0,
            braking: true,
            indicator: Indicator::Off,
            line: 0,
            doors: false,
            parked: false,
            stand: None,
            road: None,
        };
        app.world_mut().resource_mut::<RideView>().vehicles = vec![car];
        app.update();
        let n = app
            .world_mut()
            .query::<&VehicleBox>()
            .iter(app.world())
            .count();
        assert_eq!(n, 1);
        let t = app
            .world_mut()
            .query_filtered::<&Transform, With<VehicleBox>>()
            .single(app.world())
            .unwrap();
        assert!(
            (t.translation - Vec3::new(10.0, 2.75 + crate::ROAD_SURFACE_LIFT_M, -5.0)).length()
                < 1e-4
        );
        // Off: the boxes go.
        app.insert_resource(TrafficDebug { boxes: false });
        app.update();
        let n = app
            .world_mut()
            .query::<&VehicleBox>()
            .iter(app.world())
            .count();
        assert_eq!(n, 0);
    }
}
