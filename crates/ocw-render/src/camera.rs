//! Camera that follows the local rider.
//!
//! In chase mode the camera can be orbited around the rider: drag with the
//! left mouse button to turn and tilt, mouse wheel to zoom, `C` to reset (`R`
//! restarts the whole app).
//!
//! # What moves the camera (spec §3.2, "Camera and avatar")
//!
//! Every world object is in one of two classes, [`CameraInteraction`]:
//!
//! - **Solid** – terrain, the road and (later) buildings. The camera avoids
//!   them: it stays above them and lifts until the line of sight to the
//!   rider clears them. The terrain comes in as [`crate::Ground`]; other
//!   solid objects register the height of their top per area in
//!   [`CameraObstacles`].
//! - **See-through** – trees (later bushes, signs, other riders). They
//!   never change the camera position. Where one would block the view (in
//!   front of the lens, or between the camera and the rider) it fades out
//!   instead ([`crate::see_through`]).
//!
//! # Tilting with the road (spec §3.2, "Gradient feel")
//!
//! A level chase camera makes climbs look flat. The chase orbit is
//! therefore tilted with the road ([`CameraTilt`]): around the rider's
//! right axis by a fraction of the slope angle (smoothed over about a
//! second, capped), so uphill the eye drops behind the rider and looks up
//! the road, downhill it rises and looks down. The tilt is applied to the
//! orbit before the solid-object code ([`place_eye`]) sees the eye, so the
//! camera still never ends up in a slope or behind a building; the mouse
//! orbit and `C` (reset) stay relative to the tilted frame. Side and top
//! views are not tilted.
//!
//! # Tunnels (spec §3.2)
//!
//! Where the road runs under the terrain ([`crate::tunnel`]) the solid
//! terrain above would push the camera over the hill and hide the rider.
//! There the camera (in every mode) blends into a tunnel camera close
//! behind the rider inside the tube, below the terrain; terrain and
//! buildings above do not move it, and the mouse orbit is ignored.
//!
//! # The right stick, the automatic reset and the reset (spec 3.2.6)
//!
//! Every device moves the one [`CameraOrbit`]: the mouse and the fingers
//! directly, the right stick, Shift + arrows and + / − through
//! [`CameraInput`] and [`orbit_step`] (the pure maths in
//! [`crate::camera_stick`]: dead zone, curve, rate ramp, zoom). Each of
//! them is camera input and restarts the one idle timer: the mouse's drag
//! and wheel, the fingers' drag and pinch, the stick's look and LB zoom,
//! Shift + arrows and + / −. After the rider's *Reset camera view after*
//! (`controls.camera_reset_after`: 2 s, 10 s, 20 s, 30 s or never, the
//! default) without camera input the orbit eases back behind the rider,
//! the direction and the zoom in one motion over 0.6 – 1.0 s (twice that
//! with reduced motion); a reset (C, R3, the middle click, a two-finger
//! double tap) eases everything home over 0.4 s. An orbit set by a command or the character editor stays until
//! the next camera input. [`follow`] smooths the orbit in orbit space and
//! carries the eye along the circle (a fast sweep keeps its distance),
//! moves the eye in towards the rider before it lifts it when orbited to
//! the side or the front, and reports a lifted elevation ([`CameraLift`])
//! so pushing further into the ground does not wind up. The stick is
//! ignored when the orbit is not what the camera shows ([`OrbitShown`]:
//! side and top views, tunnels, close-ups, sky looks, guided paths, the
//! drone camera, unicorn flight, VR).

use bevy::input::mouse::{AccumulatedMouseMotion, AccumulatedMouseScroll, MouseScrollUnit};
use bevy::prelude::*;

use std::collections::HashMap;
use std::sync::Arc;

use crate::menu::InputContext;
use crate::riders::avatar_transform_on;
use crate::{RideView, world};

pub struct CameraPlugin;

impl Plugin for CameraPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<FlightOrbit>()
            .init_resource::<SkyLook>()
            .init_resource::<CameraLens>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .init_resource::<CameraTilt>()
            .init_resource::<CloseUp>()
            .init_resource::<crate::drone_camera::DroneCamera>()
            .init_resource::<CameraInput>()
            .init_resource::<CameraFeel>()
            .init_resource::<OrbitControl>()
            .init_resource::<OrbitShown>()
            .init_resource::<CameraLift>()
            .add_systems(Startup, spawn_camera)
            .add_systems(Update, orbit_input)
            .add_systems(
                PostUpdate,
                (orbit_step, follow, crate::drone_camera::drone_camera)
                    .chain()
                    .before(TransformSystems::Propagate),
            );
    }
}

/// How the camera treats a world object (see the module docs).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CameraInteraction {
    /// The camera avoids it: stays above it and keeps the line of sight to
    /// the rider clear of it (terrain, road, buildings). Its shape reaches
    /// the camera as [`crate::Ground`] or a [`CameraObstacles`] layer.
    Solid,
    /// Never moves the camera; faded out where it would block the view
    /// (trees, bushes, signs, other riders).
    SeeThrough,
}

impl CameraInteraction {
    /// Whether objects of this class can change the camera position.
    pub fn moves_camera(self) -> bool {
        self == Self::Solid
    }
}

/// Height of the top of a solid object at world (x, z), `None` where it
/// has none (keep it cheap: reject by bounding box first).
pub type SolidTop = Arc<dyn Fn(f64, f64) -> Option<f64> + Send + Sync>;

/// One set of solid obstacles, e.g. the buildings of one tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ObstacleLayer {
    /// What they are ("buildings", …).
    pub kind: &'static str,
    /// The world package of the tile (index in the world set: 0 = the
    /// home package, neighbours from 1, spec §2.2.2).
    pub package: u32,
    /// The tile they belong to (route mode: (0, 0)).
    pub tile: (i32, i32),
}

/// Solid obstacles besides the terrain ([`CameraInteraction::Solid`]): the
/// camera stays above them and sees the rider over them like over terrain.
/// Streaming code inserts a layer per tile when it loads the tile and
/// removes it with the tile. See-through objects are never registered.
#[derive(Resource, Default, Clone)]
pub struct CameraObstacles {
    layers: HashMap<ObstacleLayer, SolidTop>,
}

impl CameraObstacles {
    /// Adds (or replaces) a layer.
    pub fn insert(
        &mut self,
        layer: ObstacleLayer,
        top: impl Fn(f64, f64) -> Option<f64> + Send + Sync + 'static,
    ) {
        self.layers.insert(layer, Arc::new(top));
    }

    /// Removes all layers (a ride switch).
    pub fn clear(&mut self) {
        self.layers.clear();
    }

    pub fn remove(&mut self, layer: ObstacleLayer) {
        self.layers.remove(&layer);
    }

    /// Removes every layer of a tile of a package (when the tile is
    /// unloaded).
    pub fn remove_tile(&mut self, package: u32, tile: (i32, i32)) {
        self.layers
            .retain(|l, _| (l.package, l.tile) != (package, tile));
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    /// The drawn world rebased by `f` (old drawn metres → new ones, spec
    /// 4.7.5 E3 part 2): every layer answers in the new metres (asked
    /// back through the frame); layers added later are in them already.
    pub fn rebased(&mut self, f: &ocw_world::world_set::Frame) {
        let back = f.inverse();
        for top in self.layers.values_mut() {
            let old = top.clone();
            *top = Arc::new(move |x, z| {
                let q = back.apply([x, z]);
                old(q[0], q[1])
            });
        }
    }

    /// Highest solid top at (x, z) over all layers.
    pub fn top_at(&self, x: f64, z: f64) -> Option<f64> {
        self.layers
            .values()
            .filter_map(|top| top(x, z))
            .reduce(f64::max)
    }
}

/// Distance kept between the camera and the walls of a solid prism (m):
/// points this close to a footprint count as inside it.
pub const WALL_CLEARANCE_M: f32 = 0.5;

/// Solid prisms – a footprint polygon from the ground up to a flat top –
/// with a grid index, as a [`CameraObstacles`] layer (e.g. the buildings
/// of one tile; a gable roof counts with its ridge height, courtyards as
/// solid). Built off the main thread with the tile's meshes.
#[derive(Debug, Clone, Default)]
pub struct SolidFootprints {
    prisms: Vec<Prism>,
    origin: [f32; 2],
    cell: f32,
    cols: usize,
    rows: usize,
    grid: Vec<Vec<u32>>,
}

#[derive(Debug, Clone)]
struct Prism {
    outline: Vec<[f32; 2]>,
    top: f32,
    min: [f32; 2],
    max: [f32; 2],
}

impl Prism {
    /// Inside the footprint or within [`WALL_CLEARANCE_M`] of it.
    fn covers(&self, x: f32, z: f32) -> bool {
        let m = WALL_CLEARANCE_M;
        if x < self.min[0] - m || x > self.max[0] + m || z < self.min[1] - m || z > self.max[1] + m
        {
            return false;
        }
        let ring = &self.outline;
        let mut inside = false;
        let mut near = false;
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if (a[1] > z) != (b[1] > z) && x < a[0] + (z - a[1]) / (b[1] - a[1]) * (b[0] - a[0]) {
                inside = !inside;
            }
            let (ab, ap) = (
                Vec2::new(b[0] - a[0], b[1] - a[1]),
                Vec2::new(x - a[0], z - a[1]),
            );
            let t = (ap.dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
            near |= (ap - ab * t).length_squared() < m * m;
        }
        inside || near
    }
}

/// Grid cell of the [`SolidFootprints`] index (m).
const FOOTPRINT_CELL_M: f32 = 16.0;

impl SolidFootprints {
    /// From (outline in world (x, z), top height) pairs; outlines with
    /// fewer than three points are skipped.
    pub fn new(prisms: impl IntoIterator<Item = (Vec<[f32; 2]>, f32)>) -> Self {
        let prisms: Vec<Prism> = prisms
            .into_iter()
            .filter(|(o, _)| o.len() >= 3)
            .map(|(outline, top)| {
                let (min, max) = outline.iter().fold(
                    ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
                    |(lo, hi), p| {
                        (
                            [lo[0].min(p[0]), lo[1].min(p[1])],
                            [hi[0].max(p[0]), hi[1].max(p[1])],
                        )
                    },
                );
                Prism {
                    outline,
                    top,
                    min,
                    max,
                }
            })
            .collect();
        if prisms.is_empty() {
            return Self::default();
        }
        let m = WALL_CLEARANCE_M;
        let (lo, hi) = prisms.iter().fold(
            ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]),
            |(lo, hi), p| {
                (
                    [lo[0].min(p.min[0] - m), lo[1].min(p.min[1] - m)],
                    [hi[0].max(p.max[0] + m), hi[1].max(p.max[1] + m)],
                )
            },
        );
        // At most 256 cells a side (a tile is 1 km: 63 cells of 16 m).
        let cell = FOOTPRINT_CELL_M.max((hi[0] - lo[0]).max(hi[1] - lo[1]) / 256.0);
        let cols = (((hi[0] - lo[0]) / cell).ceil() as usize).max(1);
        let rows = (((hi[1] - lo[1]) / cell).ceil() as usize).max(1);
        let mut grid = vec![Vec::new(); cols * rows];
        let at = |v: f32, o: f32, n: usize| (((v - o) / cell) as usize).min(n - 1);
        for (i, p) in prisms.iter().enumerate() {
            for r in at(p.min[1] - m, lo[1], rows)..=at(p.max[1] + m, lo[1], rows) {
                for c in at(p.min[0] - m, lo[0], cols)..=at(p.max[0] + m, lo[0], cols) {
                    grid[r * cols + c].push(i as u32);
                }
            }
        }
        Self {
            prisms,
            origin: lo,
            cell,
            cols,
            rows,
            grid,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.prisms.is_empty()
    }

    pub fn len(&self) -> usize {
        self.prisms.len()
    }

    /// Highest top of the prisms covering (x, z) (see [`Prism::covers`]).
    pub fn top_at(&self, x: f64, z: f64) -> Option<f64> {
        if self.prisms.is_empty() {
            return None;
        }
        let (x, z) = (x as f32, z as f32);
        let (c, r) = (
            ((x - self.origin[0]) / self.cell).floor(),
            ((z - self.origin[1]) / self.cell).floor(),
        );
        if c < 0.0 || r < 0.0 || c as usize >= self.cols || r as usize >= self.rows {
            return None;
        }
        self.grid[r as usize * self.cols + c as usize]
            .iter()
            .map(|&i| &self.prisms[i as usize])
            .filter(|p| p.covers(x, z))
            .map(|p| f64::from(p.top))
            .reduce(f64::max)
    }
}

/// A guided camera path (spec §14 Phase 13 G5) keeps at least this much
/// above the ground and solid objects (m).
pub const GUIDED_CLEARANCE_M: f32 = 3.0;

/// Height of everything solid at (x, z): the terrain and the obstacles.
pub fn solid_height(
    ground: Option<&crate::Ground>,
    obstacles: &CameraObstacles,
    x: f64,
    z: f64,
) -> Option<f64> {
    let terrain = ground.and_then(|g| (g.0)(x, z));
    match (terrain, obstacles.top_at(x, z)) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// The point the camera keeps in view (the local rider's head), for fading
/// see-through objects between it and the camera. `None` without a rider.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct CameraFocus(pub Option<Vec3>);

/// Camera perspective, switchable with the console command `camera.mode`.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CameraMode {
    /// Behind and above the rider.
    #[default]
    Chase,
    /// From the side of the road.
    Side,
    /// High above, looking down.
    Top,
}

impl std::str::FromStr for CameraMode {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "chase" => Ok(Self::Chase),
            "side" => Ok(Self::Side),
            "top" => Ok(Self::Top),
            other => Err(format!("unknown camera mode '{other}' (chase, side, top)")),
        }
    }
}

#[derive(Component)]
pub struct FollowCamera;

/// A fixed look at the sky from just behind and above the rider
/// (`camera.look AZ EL`, spec §14 Phase 9 S2: the moon, the planets, the
/// Milky Way in scenes): azimuth clockwise from north and elevation, °.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct SkyLook(pub Option<(f32, f32)>);

/// The lens of the chase camera for photo matching (`camera.fov`,
/// `camera.aim`; scenes that repeat a real photo): a vertical field of
/// view instead of the default 45°, and the view turned from looking at
/// the rider by `aim_yaw` (positive = to the right) and `aim_pitch`
/// (positive = up), so the rider can stand off the picture's middle as
/// in the photo. The default changes nothing.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraLens {
    /// Vertical field of view (rad); `None` = [`DEFAULT_FOV`].
    pub fov_y: Option<f32>,
    pub aim_yaw: f32,
    pub aim_pitch: f32,
}

/// Narrowest and widest vertical field of view `camera.fov` takes (°).
pub const LENS_FOV_DEG: (f32, f32) = (10.0, 120.0);
/// Largest turn of `camera.aim` either way (°).
pub const LENS_AIM_MAX_DEG: f32 = 60.0;

impl CameraLens {
    /// The vertical field of view of the ride cameras (rad).
    pub fn fov(&self) -> f32 {
        self.fov_y.unwrap_or(DEFAULT_FOV)
    }

    /// `rotation` (a camera looking at the rider, up = world up) turned by
    /// the aim: first about the world's up (yaw, right positive), then
    /// about the camera's own right axis (pitch, up positive) – so the
    /// horizon stays level.
    pub fn aimed(&self, rotation: Quat) -> Quat {
        if self.aim_yaw == 0.0 && self.aim_pitch == 0.0 {
            return rotation;
        }
        // Bevy turns left for a positive rotation about Y; the camera's
        // local X is its right.
        Quat::from_rotation_y(-self.aim_yaw) * rotation * Quat::from_rotation_x(self.aim_pitch)
    }
}

/// Eye and view direction of a [`SkyLook`] at the rider: 6 m behind the
/// rider (away from the view) and 2.2 m up, looking along the direction.
pub fn sky_look_eye(rider: Vec3, az_deg: f32, el_deg: f32) -> (Vec3, Vec3) {
    let dir = crate::sky::sun_direction(f64::from(az_deg), f64::from(el_deg));
    let flat = Vec3::new(dir.x, 0.0, dir.z).normalize_or(Vec3::NEG_Z);
    (rider - flat * 6.0 + Vec3::Y * 2.2, dir)
}

/// Orbit of the chase camera around the rider, relative to the riding
/// direction. The default reproduces the classic chase view.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct CameraOrbit {
    /// Rotation around the rider (radians, 0 = behind, π = in front).
    pub yaw: f32,
    /// Elevation above the horizon (radians).
    pub pitch: f32,
    /// Distance from the rider in metres.
    pub distance: f32,
}

impl Default for CameraOrbit {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: (2.6f32).atan2(6.5),
            distance: (6.5f32 * 6.5 + 2.6 * 2.6).sqrt(),
        }
    }
}

/// A close-up of the local rider's head (spec §14 Phase 4, 4N *Visual
/// editor*: the character editor's face, hair, facial-hair and glasses
/// pages): while set, the chase camera stands this close to the head,
/// whatever [`CameraOrbit`] says ([`close_up_eye`]); `None`: the orbit.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct CloseUp(pub Option<CloseUpShot>);

/// Where the close-up camera stands around the head.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CloseUpShot {
    /// Around the head, relative to the riding direction (0 = behind,
    /// π = straight in front, π − 0.5 = a three-quarter view from the
    /// rider's right).
    pub yaw: f32,
    /// Above the head's level (rad).
    pub pitch: f32,
    /// From the head's centre (m).
    pub distance: f32,
    /// Where the head sits across the picture (normalised device x, −1 …
    /// 1; positive: right of the middle, beside a panel on the left).
    pub screen_x: f32,
    /// What it looks at: the face, or a hand (`camera.closeup`).
    pub on: CloseUpOn,
    /// Whose face: another rider's (`camera.closeup face … --rider N`,
    /// scenes such as the lips while speaking, Phase 4 Q24); `None`: the
    /// own rider's.
    pub rider: Option<ocw_core::RiderId>,
}

/// What a close-up looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CloseUpOn {
    #[default]
    Face,
    /// The hand (0 left, 1 right; spec §14 Phase 4, 4N, the hands).
    Hand(usize),
}

impl CloseUpShot {
    /// A hand from `yaw` / `pitch` (rad) at `distance` (m), in the middle.
    pub fn hand(side: usize, yaw: f32, pitch: f32, distance: f32) -> Self {
        Self {
            yaw,
            pitch,
            distance,
            screen_x: 0.0,
            on: CloseUpOn::Hand(side.min(1)),
            rider: None,
        }
    }
}

impl CloseUpShot {
    /// The face from a three-quarter view (the ears, the side of the hair).
    pub const THREE_QUARTER: CloseUpShot = CloseUpShot {
        yaw: std::f32::consts::PI - 0.55,
        pitch: 0.2,
        distance: 0.74,
        screen_x: 0.36,
        on: CloseUpOn::Face,
        rider: None,
    };
    /// The face straight from the front (the glasses, the eyes).
    pub const FRONT: CloseUpShot = CloseUpShot {
        yaw: std::f32::consts::PI - 0.12,
        pitch: 0.15,
        distance: 0.72,
        screen_x: 0.36,
        on: CloseUpOn::Face,
        rider: None,
    };
}

/// The face's centre in the head node's frame (the node's origin is the
/// head's joint under the skull, `ocw_assets::rider::HEAD_JOINT` above the
/// neck's; `ocw_assets::pose::EYES` are a little above and ahead).
pub const FACE_IN_HEAD: Vec3 = Vec3::new(
    0.0,
    0.09 - ocw_assets::rider::HEAD_JOINT[1],
    -0.04 - ocw_assets::rider::HEAD_JOINT[2],
);

/// The vertical extent of the head the close-up keeps in the picture
/// (m: chin to helmet top, about).
pub const HEAD_HEIGHT_M: f32 = 0.34;

/// Eye and look-at point of a close-up of a head at `head` (its centre)
/// on a rider riding along `forward`, for a camera of vertical field of
/// view `fov_y` in a window of `aspect`: the eye `shot.distance` from the
/// head, the head at `shot.screen_x` across the picture.
pub fn close_up_eye(
    head: Vec3,
    forward: Vec3,
    shot: &CloseUpShot,
    fov_y: f32,
    aspect: f32,
) -> (Vec3, Vec3) {
    let forward = Vec3::new(forward.x, 0.0, forward.z).normalize_or(Vec3::NEG_Z);
    let back = Quat::from_rotation_y(shot.yaw) * -forward;
    let eye = head + (back * shot.pitch.cos() + Vec3::Y * shot.pitch.sin()) * shot.distance;
    // Look beside the head so that it sits at `screen_x`.
    let to_head = (head - eye).normalize_or(Vec3::NEG_Z);
    let right = to_head.cross(Vec3::Y).normalize_or(Vec3::X);
    let half_w = (fov_y * 0.5).tan() * aspect.max(0.1) * shot.distance;
    (eye, head - right * shot.screen_x * half_w)
}

/// Marks the head node of a rider's avatar (the close-up's target), with
/// the avatar's root, the rider and whether it is the local rider.
#[derive(Component, Debug, Clone, Copy)]
pub struct RiderHead {
    pub root: Entity,
    pub rider: ocw_core::RiderId,
    pub local: bool,
}

/// Marks a hand node of the local rider's avatar (`camera.closeup`), with
/// the avatar's root and the side.
#[derive(Component, Debug, Clone, Copy)]
pub struct RiderHand {
    pub root: Entity,
    pub side: usize,
}

/// The middle of the palm in the hand node's frame.
pub const PALM_IN_HAND: Vec3 = Vec3::new(0.0, -0.06, 0.0);

pub use crate::camera_stick::{MAX_DISTANCE, MAX_PITCH, MIN_DISTANCE, MIN_PITCH};
/// Radians per pixel of mouse movement.
const DRAG_SENSITIVITY: f32 = 0.005;

impl From<CameraOrbit> for crate::camera_stick::Pose {
    fn from(o: CameraOrbit) -> Self {
        Self {
            yaw: o.yaw,
            pitch: o.pitch,
            distance: o.distance,
        }
    }
}

impl From<crate::camera_stick::Pose> for CameraOrbit {
    fn from(p: crate::camera_stick::Pose) -> Self {
        Self {
            yaw: p.yaw,
            pitch: p.pitch,
            distance: p.distance,
        }
    }
}

impl CameraOrbit {
    /// Applies a mouse drag (pixels) and wheel steps; keeps the limits.
    pub fn apply(&mut self, drag: Vec2, wheel_steps: f32) {
        self.yaw = (self.yaw - drag.x * DRAG_SENSITIVITY).rem_euclid(std::f32::consts::TAU);
        self.pitch = (self.pitch + drag.y * DRAG_SENSITIVITY).clamp(MIN_PITCH, MAX_PITCH);
        self.distance =
            (self.distance * (-wheel_steps * 0.12).exp()).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// Eye and look-at target for a rider at `rider` riding along `forward`.
    pub fn eye_and_target(&self, rider: Vec3, forward: Vec3) -> (Vec3, Vec3) {
        let back = Quat::from_rotation_y(self.yaw) * -forward;
        let eye = rider + (back * self.pitch.cos() + Vec3::Y * self.pitch.sin()) * self.distance;
        // Behind the rider, look a bit ahead of them; when orbited to the
        // side or front, look at the rider.
        let ahead = self.yaw.cos().max(0.0) * 6.0;
        (eye, rider + Vec3::Y * 1.0 + forward * ahead)
    }
}

impl CameraOrbit {
    /// [`Self::eye_and_target`] in a frame tilted by `tilt` radians around
    /// the rider's right axis (positive = nose up, on climbs): the eye and
    /// the look-ahead point turn around the rider; the rider stays put.
    pub fn eye_and_target_tilted(&self, rider: Vec3, forward: Vec3, tilt: f32) -> (Vec3, Vec3) {
        let (eye, target) = self.eye_and_target(rider, forward);
        let right = Vec3::new(-forward.z, 0.0, forward.x).normalize_or_zero();
        if tilt == 0.0 || right == Vec3::ZERO {
            return (eye, target);
        }
        let q = Quat::from_axis_angle(right, tilt);
        let head = rider + Vec3::Y;
        (rider + q * (eye - rider), head + q * (target - head))
    }
}

/// How the chase camera tilts with the road (see the module docs; console
/// command `camera.tilt`).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct CameraTilt {
    pub enabled: bool,
    /// Fraction of the road's slope angle the camera follows (0 … 1).
    pub fraction: f32,
    /// Largest tilt either way (radians).
    pub max: f32,
    /// Time constant of the smoothing (s).
    pub smoothing_s: f32,
}

impl Default for CameraTilt {
    /// 70 % of the slope angle, at most 8°, smoothed over 1.2 s (tuned by
    /// eye: a 10 % climb tilts the view by 4°).
    fn default() -> Self {
        Self {
            enabled: true,
            fraction: 0.7,
            max: 8f32.to_radians(),
            smoothing_s: 1.2,
        }
    }
}

/// The road gradient the tilt follows is averaged from this far behind
/// the rider (m) …
pub const TILT_BEHIND_M: f64 = 5.0;
/// … to this far ahead (m): about the camera's view of the road near the
/// rider, so single bumps do not rock the view.
pub const TILT_AHEAD_M: f64 = 20.0;

impl CameraTilt {
    /// The tilt (radians) the camera heads for on road gradient `grade`
    /// (rise over run).
    pub fn target(&self, grade: f64) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        ((grade.atan() as f32) * self.fraction.clamp(0.0, 1.0)).clamp(-self.max, self.max)
    }

    /// One smoothing step from `current` towards `target` over `dt` seconds.
    pub fn smooth(&self, current: f32, target: f32, dt: f32) -> f32 {
        if self.smoothing_s <= 0.0 {
            return target;
        }
        current + (target - current) * (1.0 - (-dt.max(0.0) / self.smoothing_s).exp())
    }
}

/// Smoothed tilt of the follow camera and where the rider was (a jump
/// snaps it).
#[derive(Debug, Default)]
pub(crate) struct TiltState {
    tilt: f32,
    rider: Option<Vec3>,
    /// 0 = chase (or side, top) camera … 1 = tunnel camera ([`crate::tunnel`]).
    tunnel: f32,
    /// The smoothed eye of the chase camera while the tunnel camera blends in.
    outside_eye: Option<Vec3>,
    /// The smoothed eye of the tunnel camera.
    tunnel_eye: Option<Vec3>,
    /// The shake's offset added to the eye last frame (spec §14 Phase
    /// 12C): taken off again before the smoothing, so the shake never
    /// drags the camera.
    shaken: Vec3,
    /// The chase orbit smoothed in orbit space (spec 3.2.6 C3).
    orbit: Option<CameraOrbit>,
}

/// The chase orbit widened while the own rider is down (spec §14 Phase
/// 12C, [`crate::CameraFx::orbit`] 0–1): up to 1.8 × as far, 0.3 rad
/// higher and turned 0.6 rad to the side the rider fell to, so the fall
/// and the bike lying apart are in view.
pub fn widened(orbit: &CameraOrbit, fx: &crate::CameraFx) -> CameraOrbit {
    let w = fx.orbit.clamp(0.0, 1.0);
    if w == 0.0 {
        return *orbit;
    }
    CameraOrbit {
        yaw: orbit.yaw + 0.6 * w * fx.side,
        pitch: (orbit.pitch + 0.3 * w).min(MAX_PITCH),
        distance: (orbit.distance * (1.0 + 0.8 * w)).min(MAX_DISTANCE),
    }
}

/// The shake's offset of the eye (world space) for a camera at `cam`
/// (spec §14 Phase 12C: to its right, up and forwards).
pub fn shake_offset(cam: &Transform, fx: &crate::CameraFx) -> Vec3 {
    cam.right().as_vec3() * fx.shake[0]
        + cam.up().as_vec3() * fx.shake[1]
        + cam.forward().as_vec3() * fx.shake[2]
}

/// This frame's camera input of the devices that do not move the orbit
/// themselves (spec 3.2.6 C2): the right stick, Shift + arrows, + / −,
/// the resets (R3, C, the middle click, a two-finger double tap), and
/// whether the mouse or the fingers moved it. Written in `Update`
/// (`ocw_ui::controls`, [`orbit_input`], `ocw_ui::touch`), taken by
/// [`orbit_step`] in `PostUpdate`.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraInput(pub crate::camera_stick::Input);

impl CameraInput {
    /// Adds a look (the larger deflection per axis wins).
    pub fn look(&mut self, look: (f32, f32)) {
        let pick = |a: f32, b: f32| if b.abs() > a.abs() { b } else { a };
        self.0.look = (pick(self.0.look.0, look.0), pick(self.0.look.1, look.1));
    }

    /// Adds a zoom (−1 … 1; the larger wins).
    pub fn zoom(&mut self, z: f32) {
        if z.abs() > self.0.zoom.abs() {
            self.0.zoom = z;
        }
    }
}

/// The rider's camera settings (spec 3.2.6; written by `ocw_ui` from
/// `controls.camera_*` – `camera_reset_after` among them –,
/// `controls.invert_y`, `display.reduced_motion`).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct CameraFeel {
    pub settings: crate::camera_stick::Settings,
    /// `controls.camera_stick orbit` (off: the stick does nothing; the
    /// mouse, keys and touch still orbit).
    pub stick: bool,
}

impl Default for CameraFeel {
    fn default() -> Self {
        Self {
            settings: Default::default(),
            stick: true,
        }
    }
}

/// The orbit's controller ([`crate::camera_stick::Control`]) and what
/// [`orbit_step`] wrote last (an orbit set by anyone else – a command,
/// the character editor – stays there until the next camera input).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct OrbitControl {
    pub control: crate::camera_stick::Control,
    written: Option<CameraOrbit>,
    held: bool,
}

/// Whether the chase orbit is what the camera shows now (written by
/// [`follow`]): not in the side or top view, a tunnel, a close-up, a sky
/// look, a guided path, the look around with the phone, the drone camera or unicorn flight. The stick
/// only moves the orbit while it is.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrbitShown(pub bool);

impl Default for OrbitShown {
    fn default() -> Self {
        Self(true)
    }
}

/// The elevation (rad, in the orbit's frame) the solids hold the eye at
/// while they lift it above the orbit's; `None` while they do not
/// (written by [`follow`], read by [`orbit_step`]: no wind-up).
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct CameraLift(pub Option<f32>);

/// Mouse orbit (left button drag), zoom (wheel) and reset (the middle
/// button, spec 3.2.6), only in the ride's input context (not while the
/// menu or the console is open). The drag and the wheel move the orbit at
/// once (`controls.invert_y` turns the drag's up and down round); the
/// reset goes through [`CameraInput`] (eased). The bindable reset (C or
/// its key / pad button, spec 3.2.5) is the shared bindings'
/// `ocw_ui::bindings::camera_reset`, into [`CameraInput`] too.
#[allow(clippy::too_many_arguments)] // a Bevy system
fn orbit_input(
    buttons: Res<ButtonInput<MouseButton>>,
    motion: Res<AccumulatedMouseMotion>,
    scroll: Res<AccumulatedMouseScroll>,
    context: Option<Res<InputContext>>,
    view: Option<Res<RideView>>,
    touches: Option<Res<bevy::input::touch::Touches>>,
    (mut orbit, mut input, feel): (
        ResMut<CameraOrbit>,
        ResMut<CameraInput>,
        Option<Res<CameraFeel>>,
    ),
) {
    if !crate::menu::ride_input(context) {
        return;
    }
    // In god mode the mouse looks and the wheel sets the speed (the app's
    // god module); looking around with the phone leaves the orbit alone.
    if view.is_some_and(|v| v.flight.is_some() || v.look_around.is_some()) {
        return;
    }
    if buttons.just_pressed(MouseButton::Middle) {
        input.0.reset = true;
        return;
    }
    // A finger is not the mouse (spec §3.2.3 Q7: one finger steers, two
    // move the camera – `ocw_ui::touch`): the mouse Windows emulates
    // from a touch does not orbit.
    let touching = touches
        .is_some_and(|t| t.iter().next().is_some() || t.iter_just_released().next().is_some());
    let invert = feel.is_some_and(|f| f.settings.feel.invert_y);
    let drag = if buttons.pressed(MouseButton::Left) && !touching {
        let d = motion.delta;
        if invert { Vec2::new(d.x, -d.y) } else { d }
    } else {
        Vec2::ZERO
    };
    let steps = match scroll.unit {
        MouseScrollUnit::Line => scroll.delta.y,
        MouseScrollUnit::Pixel => scroll.delta.y / 40.0,
    };
    if drag != Vec2::ZERO || steps != 0.0 {
        orbit.apply(drag, steps);
        input.0.moved = true;
    }
}

/// One frame of the orbit's controller (spec 3.2.6 C1 / C3): the look and
/// the zoom of the stick and the keys (only while the orbit is shown and
/// no headset shows the ride), the reset, the automatic reset
/// (*Reset camera view after*), no wind-up against a lifted eye. The
/// stick's own switch (`controls.camera_stick off`) is applied where the
/// stick is read (`ocw_ui::controls::camera_input`), so it never turns
/// off the keys.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub fn orbit_step(
    time: Res<Time>,
    mut input: ResMut<CameraInput>,
    feel: Option<Res<CameraFeel>>,
    shown: Option<Res<OrbitShown>>,
    lift: Option<Res<CameraLift>>,
    vr: Option<Res<crate::vr::VrSession>>,
    mut ctl: ResMut<OrbitControl>,
    mut orbit: ResMut<CameraOrbit>,
) {
    let mut i = std::mem::take(&mut input.0);
    let feel = feel.as_deref().copied().unwrap_or_default();
    let in_vr = vr.is_some_and(|v| v.shown);
    if !shown.is_none_or(|s| s.0) || in_vr {
        i.look = (0.0, 0.0);
        i.zoom = 0.0;
        i.zoom_held = false;
    }
    if in_vr {
        // The head is the camera (spec 3.2.6 Q5): R3 recentres there
        // (`ocw_ui::controls`), the orbit stays.
        i.reset = false;
    }
    // Someone else set the orbit (a command, the character editor): it
    // stays there until the next camera input.
    if ctl.written.is_none_or(|w| w != *orbit) && !i.moved {
        ctl.held = true;
    }
    if i.any() {
        ctl.held = false;
    }
    let mut s = feel.settings;
    if ctl.held {
        s.reset_after = crate::camera_stick::ResetAfter::Never;
    }
    let mut pose: crate::camera_stick::Pose = (*orbit).into();
    ctl.control.step(&mut pose, &i, &s, time.delta_secs());
    ctl.control.unwind(&mut pose, lift.and_then(|l| l.0));
    let next = CameraOrbit::from(pose);
    if next != *orbit {
        *orbit = next;
    }
    ctl.written = Some(*orbit);
}

fn spawn_camera(mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(0.0, 10.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
        world::fog(),
        // Soft shadow edges (9-tap filter); less flicker than hardware 2×2.
        bevy::light::ShadowFilteringMethod::Gaussian,
        FollowCamera,
    ));
}

/// Lowest camera height above the ground (no looking through road or terrain).
pub const MIN_CAMERA_CLEARANCE_M: f32 = 0.6;

/// Lifts `eye` so it stays at least `MIN_CAMERA_CLEARANCE_M` above `ground`.
pub fn above_ground(eye: Vec3, ground: Option<f64>) -> Vec3 {
    match ground {
        Some(h) => eye.with_y(eye.y.max(h as f32 + MIN_CAMERA_CLEARANCE_M)),
        None => eye,
    }
}

/// Clearance kept between the line of sight and the terrain.
pub const SIGHT_CLEARANCE_M: f32 = 0.5;
/// Highest lift of the eye to see over terrain (m).
const MAX_SIGHT_LIFT_M: f32 = 40.0;

/// Lifts `eye` until the line of sight to `target` clears `ground` (with
/// [`SIGHT_CLEARANCE_M`]): a hill or embankment between the camera and the
/// rider would otherwise cut through the view. Raising the eye by Δ raises
/// the line at fraction t of the way by Δ·(1 − t), so the lift needed is the
/// largest (ground + clearance − line) / (1 − t) along the line; the last
/// part next to the rider is skipped (the rider stands on that ground).
pub fn clear_line_of_sight(
    eye: Vec3,
    target: Vec3,
    ground: &dyn Fn(f64, f64) -> Option<f64>,
) -> Vec3 {
    const SAMPLES: usize = 24;
    let mut lift = 0.0f32;
    for i in 1..SAMPLES {
        let t = i as f32 / SAMPLES as f32;
        if t > 0.85 {
            break;
        }
        let p = eye.lerp(target, t);
        if let Some(h) = ground(f64::from(p.x), f64::from(p.z)) {
            let need = (h as f32 + SIGHT_CLEARANCE_M - p.y) / (1.0 - t);
            lift = lift.max(need);
        }
    }
    eye + Vec3::Y * lift.clamp(0.0, MAX_SIGHT_LIFT_M)
}

/// Keeps `eye` clear of solid objects (`solid` = their height at (x, z)):
/// above them, and lifted until the line of sight to `rider_head` clears
/// them. See-through objects are not part of `solid`.
pub fn place_eye(eye: Vec3, rider_head: Vec3, solid: &dyn Fn(f64, f64) -> Option<f64>) -> Vec3 {
    let eye = above_ground(eye, solid(f64::from(eye.x), f64::from(eye.z)));
    clear_line_of_sight(eye, rider_head, solid)
}

/// The closest the eye moves in towards the rider before it lifts (m;
/// spec 3.2.6: orbits to the side and the front).
pub const MOVE_IN_MIN_M: f32 = 2.5;

/// How much an orbit at `yaw` moves in before it lifts: 0 behind the
/// rider (up to 20° off), 1 from 40° off (half at the 30° of spec 3.2.6),
/// smooth in between.
pub fn move_in_weight(yaw: f32) -> f32 {
    let off = crate::camera_stick::short_way(yaw, 0.0).abs().to_degrees();
    crate::camera_stick::smoothstep((off - 20.0) / 20.0)
}

/// [`place_eye`] for an orbit to the side or the front (`weight` from
/// [`move_in_weight`]): where the solids would lift the eye (the
/// hillside beside the road would put it high above the rider), it
/// first moves in along the line to `rider_head`, down to
/// [`MOVE_IN_MIN_M`] (by `weight`), and only lifts what is still needed
/// there.
pub fn place_eye_moving_in(
    eye: Vec3,
    rider_head: Vec3,
    solid: &dyn Fn(f64, f64) -> Option<f64>,
    weight: f32,
) -> Vec3 {
    let plain = place_eye(eye, rider_head, solid);
    let free = |e: Vec3| place_eye(e, rider_head, solid).distance_squared(e) < 1e-6;
    if weight <= 0.0 || plain.distance_squared(eye) < 1e-6 {
        return plain;
    }
    let off = eye - rider_head;
    let d0 = off.length();
    if d0 <= MOVE_IN_MIN_M {
        return plain;
    }
    let dir = off / d0;
    let floor = d0 + (MOVE_IN_MIN_M - d0) * weight.clamp(0.0, 1.0);
    const STEPS: usize = 24;
    let mut blocked = d0;
    for i in 1..=STEPS {
        let d = d0 + (floor - d0) * i as f32 / STEPS as f32;
        if free(rider_head + dir * d) {
            // Between the last blocked and this free distance: the
            // farthest free one (bisection; no jumps from frame to frame).
            let (mut lo, mut hi) = (d, blocked);
            for _ in 0..10 {
                let mid = 0.5 * (lo + hi);
                if free(rider_head + dir * mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return rider_head + dir * lo;
        }
        blocked = d;
    }
    place_eye(rider_head + dir * floor, rider_head, solid)
}

/// The orbit smoothed towards `goal` by `k` (0 … 1) in orbit space: the
/// yaw the short way round, the elevation and the distance.
pub fn smooth_orbit(from: CameraOrbit, goal: CameraOrbit, k: f32) -> CameraOrbit {
    let dyaw = crate::camera_stick::short_way(from.yaw, goal.yaw);
    CameraOrbit {
        yaw: (from.yaw + dyaw * k).rem_euclid(std::f32::consts::TAU),
        pitch: from.pitch + (goal.pitch - from.pitch) * k,
        distance: from.distance + (goal.distance - from.distance) * k,
    }
}

/// Bevy's default vertical field of view (rad).
pub const DEFAULT_FOV: f32 = std::f32::consts::FRAC_PI_4;
/// The flight camera's distance behind the unicorn (m) and height above
/// its line of view.
pub const FLIGHT_BACK_M: f32 = 8.0;
pub const FLIGHT_UP_M: f32 = 2.0;
/// The flight camera keeps at least this much above the ground (m).
pub const FLIGHT_CLEARANCE_M: f32 = 1.0;

/// The field of view in flight: widened by up to 10° at 400 m/s.
pub fn flight_fov(speed_mps: f64) -> f32 {
    DEFAULT_FOV + 10f32.to_radians() * (speed_mps as f32 / 400.0).clamp(0.0, 1.0)
}

/// The direction the flight view looks along (yaw counter-clockwise from
/// −z, pitch up).
pub fn view_direction(yaw: f64, pitch: f64) -> Vec3 {
    let (y, p) = (yaw as f32, pitch as f32);
    Vec3::new(-y.sin() * p.cos(), p.sin(), -y.cos() * p.cos())
}

/// The first-person mount and the local head use the same axes. A turn
/// of the view must not take the camera through the base of the horn.
pub(crate) fn flight_frame(f: &crate::FlightView) -> Quat {
    Quat::from_rotation_y(f.yaw as f32)
        * Quat::from_rotation_x(f.pitch as f32)
        * Quat::from_rotation_z(-f.roll as f32)
}

/// Eye and look-at point of the flight camera: behind and a little above
/// the unicorn, looking along the view; with C from the unicorn's head
/// (the horn in view). Never under the ground (`solid`).
pub fn flight_eye(f: &crate::FlightView, solid: &dyn Fn(f64, f64) -> Option<f64>) -> (Vec3, Vec3) {
    let body = crate::to_vec3(f.pos);
    let dir = view_direction(f.yaw, f.pitch);
    let eye = if f.first_person {
        // The tip in the resting pose is at (0, 1.16, -2.08). Frame
        // just its end low in the 45–55° field, clear of the near plane.
        body + flight_frame(f) * Vec3::new(0.0, 1.52, -0.98)
    } else {
        body - dir * FLIGHT_BACK_M + Vec3::Y * FLIGHT_UP_M
    };
    let eye = match solid(f64::from(eye.x), f64::from(eye.z)) {
        Some(h) => eye.with_y(eye.y.max(h as f32 + FLIGHT_CLEARANCE_M)),
        None => eye,
    };
    (eye, eye + dir * 50.0)
}

/// The orbit around the unicorn the console's `camera.orbit` asked for
/// ([`flight_orbit_eye`]); `None`: the normal flight camera. Its own
/// resource, not the ride's [`CameraOrbit`]: a chase camera the rider had
/// zoomed or turned while riding used to take over the flight, and as the
/// orbit's height is its own, looking up and down then changed nothing
/// (the user's report of 2026-12-26). It ends when the rider looks around
/// and with the flight.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq)]
pub struct FlightOrbit(pub Option<CameraOrbit>);

/// The flight camera orbited by the console's `camera.orbit` (scenes and
/// videos: the unicorn from the side, its wings beating): around the
/// unicorn at the orbit's yaw from behind its view, pitch and distance,
/// looking at it, never under the ground. `None` while the orbit is the
/// default (the normal flight camera) or in the first-person view.
pub fn flight_orbit_eye(
    f: &crate::FlightView,
    orbit: &CameraOrbit,
    solid: &dyn Fn(f64, f64) -> Option<f64>,
) -> Option<(Vec3, Vec3)> {
    if f.first_person || *orbit == CameraOrbit::default() {
        return None;
    }
    let body = crate::to_vec3(f.pos);
    let forward = view_direction(f.yaw, 0.0);
    let back = Quat::from_rotation_y(orbit.yaw) * -forward;
    let eye = body + (back * orbit.pitch.cos() + Vec3::Y * orbit.pitch.sin()) * orbit.distance;
    let eye = match solid(f64::from(eye.x), f64::from(eye.z)) {
        Some(h) => eye.with_y(eye.y.max(h as f32 + FLIGHT_CLEARANCE_M)),
        None => eye,
    };
    Some((eye, body + Vec3::Y * 0.3))
}

/// The flight camera's up: the world's up rolled about the view by the
/// flight's roll (a right bank rolls the camera to the right).
pub fn flight_up(f: &crate::FlightView) -> Vec3 {
    let dir = view_direction(f.yaw, f.pitch).normalize();
    Quat::from_axis_angle(dir, f.roll as f32) * Vec3::Y
}

/// The sky look, the orbit's link, the lens and the ride frame's rebases
/// (spec 4.7.5 E3 part 2) for [`follow`].
type FollowExtras<'w, 's> = (
    Option<Res<'w, SkyLook>>,
    OrbitLink<'w>,
    Option<Res<'w, CameraLens>>,
    (Option<Res<'w, crate::drawn::DrawnFrame>>, Local<'s, u64>),
    Option<Res<'w, FlightOrbit>>,
);

/// The close-up's resource and the local rider's head and avatar.
type CloseUpParams<'w, 's> = (
    Option<Res<'w, CloseUp>>,
    Query<
        'w,
        's,
        (
            AnyOf<(&'static RiderHead, &'static RiderHand)>,
            &'static GlobalTransform,
        ),
    >,
    Query<'w, 's, &'static GlobalTransform, With<crate::riders::Avatar>>,
    // Where the rider was last frame while in a close-up.
    Local<'s, Option<Vec3>>,
);

/// What [`follow`] tells [`orbit_step`] (spec 3.2.6 C3) and the drone
/// camera's mode (the orbit is not shown while the drone has the camera).
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct OrbitLink<'w> {
    shown: Option<ResMut<'w, OrbitShown>>,
    lift: Option<ResMut<'w, CameraLift>>,
    drone: Option<Res<'w, crate::drone_camera::DroneCamera>>,
}

impl OrbitLink<'_> {
    fn set(&mut self, shown: bool, lift: Option<f32>) {
        if let Some(s) = self.shown.as_deref_mut()
            && s.0 != shown
        {
            s.0 = shown;
        }
        if let Some(l) = self.lift.as_deref_mut()
            && l.0 != lift
        {
            l.0 = lift;
        }
    }
}

#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
pub(crate) fn follow(
    view: Res<RideView>,
    mode: Res<CameraMode>,
    orbit: Res<CameraOrbit>,
    ground: Option<Res<crate::Ground>>,
    pavement: Option<Res<crate::Pavement>>,
    obstacles: Res<CameraObstacles>,
    tilt_cfg: Res<CameraTilt>,
    tunnels: Option<Res<crate::tunnel::Tunnels>>,
    time: Res<Time>,
    mut camera: Query<&mut Transform, With<FollowCamera>>,
    mut projections: Query<&mut Projection, With<FollowCamera>>,
    mut focus: ResMut<CameraFocus>,
    mut smoothed_target: Local<Option<Vec3>>,
    mut tilt: Local<TiltState>,
    (sky_look, mut link, lens, (drawn, mut seen), flight_orbit): FollowExtras,
    mut close: CloseUpParams,
) {
    // The ride frame rebased at a zone seam (spec 4.7.5 E3 part 2): the
    // smoothed places move with the world, so nothing snaps.
    if let Some(f) = drawn.as_deref().and_then(|d| d.rebased_since(&mut seen)) {
        let mv = |v: &mut Option<Vec3>| {
            if let Some(p) = v.as_mut() {
                *p = crate::drawn::move_vec3(&f, *p);
            }
        };
        mv(&mut smoothed_target);
        mv(&mut tilt.rider);
        mv(&mut tilt.outside_eye);
        mv(&mut tilt.tunnel_eye);
        mv(&mut close.3);
    }
    let lens = lens.as_deref().copied().unwrap_or_default();
    // Not the orbit until the chase view below says so.
    link.set(false, None);
    // A guided camera path (spec §14 Phase 13 G5, flyover videos): the
    // camera stands where the path says, whatever the rider does.
    if let Some(g) = &view.guided_camera {
        for mut p in &mut projections {
            if let Projection::Perspective(pp) = &mut *p
                && (pp.fov - lens.fov()).abs() > 1e-4
            {
                pp.fov = lens.fov();
            }
        }
        let Ok(mut cam) = camera.single_mut() else {
            return;
        };
        // Never under the ground or a solid object (a key too low, a
        // spline swinging into a slope).
        let mut eye = crate::to_vec3(g.eye);
        if let Some(h) = solid_height(ground.as_deref(), &obstacles, g.eye[0], g.eye[2]) {
            eye.y = eye.y.max(h as f32 + GUIDED_CLEARANCE_M);
        }
        let look = Vec3::new(g.look[0] as f32, g.look[1] as f32, g.look[2] as f32);
        cam.translation = eye;
        cam.look_to(look.normalize_or(Vec3::NEG_Z), Vec3::Y);
        focus.set_if_neq(CameraFocus(Some(eye + look * 20.0)));
        tilt.rider = None;
        tilt.shaken = Vec3::ZERO;
        tilt.orbit = None;
        *smoothed_target = None;
        return;
    }
    // Looking around with the phone (spec 3.2.9): the eye stands at
    // the rider's real place, the picture turns with the phone. No
    // smoothing here (it is the sensors'), no tree faded out.
    if let (Some(l), None) = (&view.look_around, &view.flight) {
        for mut p in &mut projections {
            if let Projection::Perspective(pp) = &mut *p {
                let fov = crate::look_around::fov_deg(f64::from(pp.aspect_ratio)).1;
                let fov = fov.to_radians() as f32;
                if (pp.fov - fov).abs() > 1e-4 {
                    pp.fov = fov;
                }
            }
        }
        let Ok(mut cam) = camera.single_mut() else {
            return;
        };
        let dir = |v: [f64; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
        cam.translation = crate::to_vec3(l.eye);
        cam.look_to(dir(l.look), dir(l.up));
        focus.set_if_neq(CameraFocus(None));
        tilt.rider = None;
        tilt.shaken = Vec3::ZERO;
        tilt.orbit = None;
        *smoothed_target = None;
        return;
    }
    // God mode (spec §14 Phase 13D): the flight camera.
    let fov = view
        .flight
        .as_ref()
        .map_or(lens.fov(), |f| flight_fov(f.speed_mps));
    for mut p in &mut projections {
        if let Projection::Perspective(pp) = &mut *p
            && (pp.fov - fov).abs() > 1e-4
        {
            pp.fov = fov;
        }
    }
    if let Some(f) = &view.flight {
        let Ok(mut cam) = camera.single_mut() else {
            return;
        };
        let solid = |x: f64, z: f64| solid_height(ground.as_deref(), &obstacles, x, z);
        let around = flight_orbit.and_then(|o| o.0);
        if let Some((eye, target)) = around.and_then(|o| flight_orbit_eye(f, &o, &solid)) {
            cam.translation = eye;
            cam.look_at(target, Vec3::Y);
        } else {
            let (eye, target) = flight_eye(f, &solid);
            cam.translation = eye;
            cam.look_at(target, flight_up(f));
        }
        focus.set_if_neq(CameraFocus(Some(crate::to_vec3(f.pos))));
        // Back on the road the chase camera starts afresh.
        tilt.rider = None;
        tilt.shaken = Vec3::ZERO;
        tilt.orbit = None;
        *smoothed_target = None;
        return;
    }
    let Some(local) = view.local() else {
        focus.set_if_neq(CameraFocus(None));
        return;
    };
    let Ok(mut cam) = camera.single_mut() else {
        return;
    };
    // Follow the avatar itself: on the terrain off the road (wild mode) and
    // along the rider's own heading, not the road's.
    let track = view.track(local.id);
    let rider = avatar_transform_on(
        track,
        &local.state,
        ground.as_deref(),
        pavement.as_deref(),
        &ocw_assets::shipped::bike_rig(local.bike),
    );
    // A fixed look at the sky (scenes of the night sky, `camera.look`).
    if let Some((az, el)) = sky_look.as_deref().and_then(|l| l.0) {
        let (eye, dir) = sky_look_eye(rider.translation, az, el);
        let solid = |x: f64, z: f64| solid_height(ground.as_deref(), &obstacles, x, z);
        let eye = match solid(f64::from(eye.x), f64::from(eye.z)) {
            Some(h) => eye.with_y(eye.y.max(h as f32 + 1.5)),
            None => eye,
        };
        cam.translation = eye;
        cam.look_to(dir, Vec3::Y);
        focus.set_if_neq(CameraFocus(Some(rider.translation + Vec3::Y * 1.2)));
        *smoothed_target = None;
        tilt.shaken = Vec3::ZERO;
        tilt.orbit = None;
        return;
    }
    let p = track.sample(local.state.distance);
    let road = Vec3::new(p.direction[0] as f32, 0.0, p.direction[1] as f32);
    // Positive heading = to the right; Bevy turns left for a positive Y rotation.
    let forward = Quat::from_rotation_y(-local.state.heading as f32) * road;
    let right = Vec3::new(-forward.z, 0.0, forward.x);
    // Tilt with the road (chase view only); snap after a jump (teleport).
    let d = local.state.distance;
    let grade = ocw_world::average_grade(track, d - TILT_BEHIND_M, TILT_BEHIND_M + TILT_AHEAD_M);
    let goal = tilt_cfg.target(grade);
    let jumped = tilt
        .rider
        .is_none_or(|prev| prev.distance(rider.translation) >= 50.0);
    tilt.tilt = if jumped {
        goal
    } else {
        tilt_cfg.smooth(tilt.tilt, goal, time.delta_secs())
    };
    tilt.rider = Some(rider.translation);
    // In a tunnel the camera follows close behind the rider inside the
    // tube; blended in before the portal and out after the exit.
    let in_tunnel = tunnels.as_deref().is_some_and(|t| {
        crate::tunnel::tunnel_camera_wanted(&t.camera_stretches(), local.state.distance)
    });
    let was_in_tunnel = tilt.tunnel > 0.0;
    tilt.tunnel = if jumped {
        if in_tunnel { 1.0 } else { 0.0 }
    } else {
        crate::tunnel::smooth_blend(tilt.tunnel, in_tunnel, time.delta_secs())
    };
    // The chase orbit, smoothed in orbit space (spec 3.2.6 C3): a fast
    // sweep runs along the circle instead of cutting its chord; the eye
    // of last frame is carried along by the orbit's own move below.
    let k = 1.0 - (-8.0 * time.delta_secs()).exp();
    let goal_orbit = widened(&orbit, &view.camera_fx);
    let (smooth, carry) = match tilt.orbit {
        Some(old) if !jumped && *mode == CameraMode::Chase => {
            let new = smooth_orbit(old, goal_orbit, k);
            let (a, _) = old.eye_and_target_tilted(rider.translation, forward, tilt.tilt);
            let (b, _) = new.eye_and_target_tilted(rider.translation, forward, tilt.tilt);
            (new, b - a)
        }
        _ => (goal_orbit, Vec3::ZERO),
    };
    tilt.orbit = (*mode == CameraMode::Chase).then_some(smooth);
    let (eye, target) = match *mode {
        // Wider while the rider is down after a crash (spec §14 Phase 12C).
        CameraMode::Chase => smooth.eye_and_target_tilted(rider.translation, forward, tilt.tilt),
        CameraMode::Side => (
            rider.translation + right * 7.0 + Vec3::Y * 1.5,
            rider.translation + Vec3::Y * 0.9,
        ),
        CameraMode::Top => (
            rider.translation - forward * 30.0 + Vec3::Y * 60.0,
            rider.translation,
        ),
    };
    // The character editor's close-up of the head (spec §14 Phase 4, 4N):
    // the head where it is drawn now (its offset in the avatar of the last
    // frame, on the avatar of this one: no lag while riding).
    let (close_up, heads, roots, mut close_rider) = close;
    let close_up = close_up.and_then(|c| c.0);
    let head_now = close_up.and_then(|shot| {
        let (root, at) =
            heads
                .iter()
                .find_map(|((head, hand), g)| match (shot.on, head, hand) {
                    (CloseUpOn::Face, Some(h), _)
                        if shot.rider.map_or(h.local, |id| h.rider == id) =>
                    {
                        Some((h.root, g.transform_point(FACE_IN_HEAD)))
                    }
                    (CloseUpOn::Hand(side), _, Some(h)) if h.side == side => {
                        Some((h.root, g.transform_point(PALM_IN_HAND)))
                    }
                    _ => None,
                })?;
        // Another rider's face: where it was drawn (Q24 scenes).
        if shot
            .rider
            .is_some_and(|id| Some(id) != view.local().map(|l| l.id))
        {
            return Some(at);
        }
        let root = roots.get(root).ok()?;
        let local = root.affine().inverse().transform_point3(at);
        Some(rider.transform_point(local))
    });
    // A close-up stays at the face (or the hand) in a tunnel too: its eye is
    // inside the tube already, so neither the tunnel camera nor the terrain
    // over the tube moves it.
    let close_in_tunnel = head_now.is_some() && in_tunnel;
    if head_now.is_some() {
        tilt.tunnel = 0.0;
    }
    let (eye, target) = match (close_up, head_now) {
        (Some(shot), Some(head)) => {
            let (fov, aspect) = projections
                .iter()
                .find_map(|p| match p {
                    Projection::Perspective(pp) => Some((pp.fov, pp.aspect_ratio)),
                    _ => None,
                })
                .unwrap_or((DEFAULT_FOV, 16.0 / 9.0));
            close_up_eye(head, forward, &shot, fov, aspect)
        }
        _ => (eye, target),
    };
    // Smooth the eye position; snap if far away (teleport, mode switch at start).
    // While the tunnel camera is (partly) on, the chase eye is kept apart.
    let mut prev = match tilt.outside_eye {
        Some(e) if was_in_tunnel => e,
        _ => cam.translation - tilt.shaken,
    } + if head_now.is_none() {
        carry
    } else {
        Vec3::ZERO
    };
    // In a close-up the camera rides along: smoothed in the rider's frame
    // (in the world's it would trail a metre behind a rider at speed –
    // behind the head, 0.6 m in front of which it should be).
    // (Another rider's close-up rides along with that head.)
    let other = close_up
        .and_then(|c| c.rider)
        .is_some_and(|id| Some(id) != view.local().map(|l| l.id));
    if let Some(head) = head_now {
        let anchor = if other { head } else { rider.translation };
        if let Some(last) = *close_rider {
            let moved = anchor - last;
            if moved.length() < 50.0 {
                prev += moved;
                if let Some(t) = (*smoothed_target).as_mut() {
                    *t += moved;
                }
            }
        }
        *close_rider = Some(anchor);
    } else {
        *close_rider = None;
    }
    cam.translation = if prev.distance(eye) > 50.0 {
        eye
    } else {
        prev.lerp(eye, k)
    };
    let rider_head = head_now.unwrap_or(rider.translation + Vec3::Y * 1.2);
    focus.set_if_neq(CameraFocus(Some(rider_head)));
    // Only solid objects move the camera: never below them (also while
    // smoothing towards a low eye), and none between the eye and the rider
    // (the rider, not the look-ahead point: uphill that is in the slope).
    // Trees are see-through: they fade out instead (see_through.rs).
    let solid = |x: f64, z: f64| solid_height(ground.as_deref(), &obstacles, x, z);
    // Orbited to the side or the front, the eye moves in towards the
    // rider before the hillside lifts it (spec 3.2.6).
    let chase = *mode == CameraMode::Chase && head_now.is_none();
    let weight = if chase {
        move_in_weight(smooth.yaw)
    } else {
        0.0
    };
    let wanted = cam.translation;
    if !close_in_tunnel {
        cam.translation = place_eye_moving_in(wanted, rider_head, &solid, weight);
    }
    let drone = link
        .drone
        .as_deref()
        .is_some_and(|d| *d != crate::drone_camera::DroneCamera::Off)
        && crate::drone_camera::drone_of(&view).is_some();
    let shown = chase && tilt.tunnel < 1e-3 && !drone;
    // Lifted above the orbit's eye: the elevation it is held at, in the
    // orbit's (untilted) frame – no wind-up (spec 3.2.6 C1).
    let lift = (shown && cam.translation.y > wanted.y + 0.05).then(|| {
        let rel = cam.translation - rider.translation;
        (rel.y / rel.length().max(1e-3)).clamp(-1.0, 1.0).asin() + tilt.tilt * smooth.yaw.cos()
    });
    link.set(shown, lift);
    let mut target = target;
    if let Some(g) = ground.as_deref().filter(|_| !close_in_tunnel) {
        // The look-ahead point stays above the ground too, but not so far
        // above the rider that the rider leaves the picture.
        if let Some(h) = (g.0)(f64::from(target.x), f64::from(target.z)) {
            let rider_y = rider.translation.y;
            target.y = target.y.max(h as f32 + 1.0).min(rider_y + 3.0);
        }
    }
    // Smooth the look-at point like the eye (bumpy ground ahead would make
    // the view jerk); snap when far (teleport).
    let target = match *smoothed_target {
        Some(t) if t.distance(target) < 50.0 => t.lerp(target, k),
        _ => target,
    };
    *smoothed_target = Some(target);
    let target = if tilt.tunnel > 0.0 {
        tilt.outside_eye = Some(cam.translation);
        let (eye, inside) =
            crate::tunnel::tunnel_eye(track, local.state.distance, local.state.lateral_offset);
        // A very quick glide (smooths the eye's steps along the road).
        let eye = match tilt.tunnel_eye {
            Some(prev) if !jumped && prev.distance(eye) < 20.0 => {
                prev.lerp(eye, 1.0 - (-time.delta_secs() / 0.05).exp())
            }
            _ => eye,
        };
        tilt.tunnel_eye = Some(eye);
        // Smoothstep: no jerk where the blend starts and ends.
        let u = tilt.tunnel * tilt.tunnel * (3.0 - 2.0 * tilt.tunnel);
        let blended = cam.translation.lerp(eye, u);
        // Never in the hill beside or over the tube while blending at a
        // portal (the chase eye behind and above the rider lies in the
        // slope there): pulled into the tube's envelope along the road.
        let at = |x: f32, z: f32| {
            ground
                .as_deref()
                .and_then(|g| (g.0)(f64::from(x), f64::from(z)))
                .map(|h| h as f32)
        };
        cam.translation =
            crate::tunnel::envelope_eye(blended, eye, rider.translation + Vec3::Y * 1.2, &at);
        target.lerp(inside, u)
    } else {
        tilt.outside_eye = None;
        tilt.tunnel_eye = None;
        target
    };
    cam.look_at(target, Vec3::Y);
    // A photo's framing (`camera.aim`): the view turned off the rider.
    cam.rotation = lens.aimed(cam.rotation);
    // The shake after a crash or a hard bump (spec §14 Phase 12C): on top
    // of the smoothed eye, with a little roll.
    let fx = view.camera_fx;
    let offset = shake_offset(&cam, &fx);
    cam.translation += offset;
    if fx.roll != 0.0 {
        cam.rotate_local_z(fx.roll);
    }
    tilt.shaken = offset;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-4
    }

    /// `camera.aim` (photo matching): yaw turns the view about the world's
    /// up (positive = right) and pitch about the camera's right axis, the
    /// horizon stays level, and the default lens changes nothing.
    #[test]
    fn the_lens_aim_turns_the_view_and_keeps_the_horizon_level() {
        let eye = Vec3::new(2.0, 1.6, 5.0);
        let rider = Vec3::new(2.0, 1.6, -3.0); // straight ahead along −z
        let look = Transform::from_translation(eye).looking_at(rider, Vec3::Y);
        let lens = CameraLens::default();
        assert_eq!(lens.aimed(look.rotation), look.rotation);
        assert_eq!(lens.fov(), DEFAULT_FOV);
        let right = CameraLens {
            aim_yaw: 10f32.to_radians(),
            ..lens
        };
        let dir = right.aimed(look.rotation) * Vec3::NEG_Z;
        // −z forward, +x to the right: 10° to the right, level.
        assert!(
            (dir.x.atan2(-dir.z).to_degrees() - 10.0).abs() < 1e-3,
            "{dir}"
        );
        assert!(dir.y.abs() < 1e-5);
        let up = CameraLens {
            aim_yaw: -20f32.to_radians(),
            aim_pitch: 5f32.to_radians(),
            ..lens
        };
        let r = up.aimed(look.rotation);
        let dir = r * Vec3::NEG_Z;
        assert!(
            (dir.x.atan2(-dir.z).to_degrees() + 20.0).abs() < 1e-3,
            "{dir}"
        );
        assert!((dir.y.asin().to_degrees() - 5.0).abs() < 1e-3, "{dir}");
        // No roll: the camera's right stays horizontal.
        assert!((r * Vec3::X).y.abs() < 1e-5);
        assert!(close(
            Transform::from_rotation(r).right().into(),
            (r * Vec3::X).normalize()
        ));
    }

    /// `p` in normalised device coordinates for a camera at `eye`
    /// looking at `target`.
    #[allow(deprecated)]
    fn ndc(eye: Vec3, target: Vec3, fov: f32, aspect: f32, p: Vec3) -> Vec2 {
        let m =
            Mat4::perspective_rh(fov, aspect, 0.05, 100.0) * Mat4::look_at_rh(eye, target, Vec3::Y);
        let c = m * p.extend(1.0);
        assert!(c.w > 0.0, "in front of the camera");
        Vec2::new(c.x / c.w, c.y / c.w)
    }

    /// The character editor's close-up (spec §14 Phase 4, 4N): the camera
    /// stands well under a metre in front of the face, the whole head –
    /// chin to helmet – in the picture and filling much of it, beside the
    /// panel (right of the middle), for both shots and any riding
    /// direction.
    #[test]
    fn the_close_up_frames_the_head_beside_the_panel() {
        let aspect = 16.0 / 9.0;
        for forward in [Vec3::NEG_Z, Vec3::X, Vec3::new(0.6, 0.0, 0.8)] {
            let head = Vec3::new(3.0, 1.55, -7.0);
            for shot in [CloseUpShot::THREE_QUARTER, CloseUpShot::FRONT] {
                let (eye, target) = close_up_eye(head, forward, &shot, DEFAULT_FOV, aspect);
                assert!(
                    eye.distance(head) < 0.8,
                    "really close: {}",
                    eye.distance(head)
                );
                // In front of the face (the riding direction), not behind.
                assert!(
                    (eye - head).dot(forward) > 0.4 * shot.distance,
                    "{forward} {shot:?}"
                );
                let c = ndc(eye, target, DEFAULT_FOV, aspect, head);
                assert!((c.x - shot.screen_x).abs() < 0.08, "{c}");
                assert!(c.y.abs() < 0.15, "{c}");
                let top = ndc(
                    eye,
                    target,
                    DEFAULT_FOV,
                    aspect,
                    head + Vec3::Y * HEAD_HEIGHT_M * 0.5,
                );
                let chin = ndc(
                    eye,
                    target,
                    DEFAULT_FOV,
                    aspect,
                    head - Vec3::Y * HEAD_HEIGHT_M * 0.5,
                );
                assert!(
                    top.y < 0.95 && chin.y > -0.95,
                    "the whole head: {top} {chin}"
                );
                assert!(
                    top.y - chin.y > 0.7,
                    "it fills the picture: {}",
                    top.y - chin.y
                );
            }
        }
        // The three-quarter view shows the side of the face, the front
        // view looks straight at it.
        let side = |shot: CloseUpShot| {
            let (eye, _) = close_up_eye(Vec3::ZERO, Vec3::NEG_Z, &shot, DEFAULT_FOV, aspect);
            eye.x.abs() / eye.length()
        };
        assert!(side(CloseUpShot::THREE_QUARTER) > 0.4);
        assert!(side(CloseUpShot::FRONT) < 0.2);
    }

    #[test]
    fn camera_stays_above_the_ground() {
        let eye = Vec3::new(1.0, 100.2, 2.0);
        assert_eq!(
            above_ground(eye, Some(100.0)).y,
            100.0 + MIN_CAMERA_CLEARANCE_M
        );
        assert_eq!(above_ground(eye, Some(90.0)), eye);
        assert_eq!(above_ground(eye, None), eye);
    }

    #[test]
    fn camera_sees_over_a_hill_between_it_and_the_rider() {
        // Rider at x = 0 on flat ground (0 m); a 5 m ridge at x 3 … 5 m
        // between the rider and the eye at x = 8, 2 m high.
        let ridge = |x: f64, _z: f64| Some(if (3.0..=5.0).contains(&x) { 5.0 } else { 0.0 });
        let target = Vec3::new(0.0, 1.0, 0.0);
        let eye = clear_line_of_sight(Vec3::new(8.0, 2.0, 0.0), target, &ridge);
        assert!(eye.y > 2.0 && eye.x == 8.0 && eye.z == 0.0, "{eye}");
        // Now the whole line is above the ridge (+ clearance).
        for i in 1..20 {
            let p = eye.lerp(target, i as f32 / 20.0);
            if (3.0..=5.0).contains(&p.x) {
                assert!(p.y >= 5.0 + SIGHT_CLEARANCE_M - 0.3, "{p}");
            }
        }
        // Nothing in the way: unchanged.
        let flat = |_: f64, _: f64| Some(0.0);
        assert_eq!(
            clear_line_of_sight(Vec3::new(8.0, 2.0, 0.0), target, &flat),
            Vec3::new(8.0, 2.0, 0.0)
        );
        // Outside the terrain data: unchanged.
        let none = |_: f64, _: f64| None;
        assert_eq!(
            clear_line_of_sight(Vec3::new(8.0, 2.0, 0.0), target, &none),
            Vec3::new(8.0, 2.0, 0.0)
        );
    }

    #[test]
    fn only_solid_objects_move_the_camera() {
        assert!(CameraInteraction::Solid.moves_camera());
        assert!(!CameraInteraction::SeeThrough.moves_camera());
    }

    #[test]
    fn obstacle_layers_add_to_the_terrain_and_go_with_their_tile() {
        let mut obstacles = CameraObstacles::default();
        assert!(obstacles.is_empty());
        let ground = crate::Ground(Arc::new(|_, _| Some(100.0)));
        assert_eq!(
            solid_height(Some(&ground), &obstacles, 5.0, 5.0),
            Some(100.0)
        );
        // A 12 m house at x 0 … 10 (any z) on tile (0, 0).
        let house = ObstacleLayer {
            kind: "buildings",
            package: 0,
            tile: (0, 0),
        };
        obstacles.insert(house, |x, _| (0.0..=10.0).contains(&x).then_some(112.0));
        assert_eq!(
            solid_height(Some(&ground), &obstacles, 5.0, 5.0),
            Some(112.0)
        );
        assert_eq!(
            solid_height(Some(&ground), &obstacles, 20.0, 5.0),
            Some(100.0)
        );
        assert_eq!(solid_height(None, &obstacles, 5.0, 0.0), Some(112.0));
        assert_eq!(solid_height(None, &obstacles, 20.0, 0.0), None);
        // The highest layer wins.
        let tower = ObstacleLayer {
            kind: "towers",
            package: 0,
            tile: (0, 0),
        };
        obstacles.insert(tower, |x, _| (x < 6.0).then_some(130.0));
        assert_eq!(obstacles.top_at(5.0, 0.0), Some(130.0));
        obstacles.remove(tower);
        assert_eq!(obstacles.top_at(5.0, 0.0), Some(112.0));
        obstacles.remove_tile(0, (1, 0));
        assert!(!obstacles.is_empty());
        // The same tile key of a neighbouring package is another tile.
        obstacles.remove_tile(1, (0, 0));
        assert!(!obstacles.is_empty());
        obstacles.remove_tile(0, (0, 0));
        assert!(obstacles.is_empty());
    }

    #[test]
    fn footprints_cover_their_outline_and_a_wall_clearance() {
        // An L-shaped 8 m house and a 20 m tower inside its bounding box gap.
        let l = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        let tower = vec![[30.0, 30.0], [32.0, 30.0], [32.0, 32.0], [30.0, 32.0]];
        let f = SolidFootprints::new([(l, 8.0), (tower, 20.0), (vec![[0.0, 0.0]], 99.0)]);
        assert_eq!(f.len(), 2);
        assert_eq!(f.top_at(2.0, 2.0), Some(8.0));
        assert_eq!(f.top_at(8.0, 2.0), Some(8.0));
        // The notch of the L is free, except within the wall clearance.
        assert_eq!(f.top_at(8.0, 8.0), None);
        assert_eq!(f.top_at(4.3, 8.0), Some(8.0));
        assert_eq!(f.top_at(-0.4, 5.0), Some(8.0));
        assert_eq!(f.top_at(-0.6, 5.0), None);
        assert_eq!(f.top_at(31.0, 31.0), Some(20.0));
        assert_eq!(f.top_at(500.0, -500.0), None);
        assert!(SolidFootprints::new([]).top_at(0.0, 0.0).is_none());
    }

    #[test]
    fn a_solid_obstacle_lifts_the_eye_like_terrain() {
        let flat = |_: f64, _: f64| Some(0.0);
        let head = Vec3::new(0.0, 1.2, 0.0);
        let eye = Vec3::new(8.0, 2.0, 0.0);
        assert_eq!(place_eye(eye, head, &flat), eye);
        // A 6 m wall at x 3 … 5 between the eye and the rider.
        let mut obstacles = CameraObstacles::default();
        obstacles.insert(
            ObstacleLayer {
                kind: "buildings",
                package: 0,
                tile: (0, 0),
            },
            |x, _| (3.0..=5.0).contains(&x).then_some(6.0),
        );
        let ground = crate::Ground(Arc::new(|_, _| Some(0.0)));
        let solid = |x: f64, z: f64| solid_height(Some(&ground), &obstacles, x, z);
        let lifted = place_eye(eye, head, &solid);
        assert!(lifted.y > 6.0 && lifted.xz() == eye.xz(), "{lifted}");
        // An eye inside the wall goes on top of it.
        let on_roof = place_eye(Vec3::new(4.0, 3.0, 0.0), Vec3::new(4.0, 7.2, 0.0), &solid);
        assert!(on_roof.y >= 6.0 + MIN_CAMERA_CLEARANCE_M, "{on_roof}");
    }

    /// The real `follow` system with see-through trees at the eye and in
    /// the line of sight: the camera stays exactly where the orbit puts it;
    /// a solid block in the same place lifts it.
    #[test]
    fn trees_never_move_the_camera_but_solid_obstacles_do() {
        use ocw_core::RiderId;
        use ocw_world::Route;

        let route = Route::test_loop();
        let mut view = RideView::new(route.clone());
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 100.0,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let road_y = route.sample(100.0).position[1];
        let ground = crate::Ground(Arc::new(move |_, _| Some(road_y - 0.1)));
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .insert_resource(ground)
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .init_resource::<CameraTilt>()
            .add_systems(Update, follow);
        let cam = app
            .world_mut()
            .spawn((Transform::from_xyz(1e4, 0.0, 1e4), FollowCamera))
            .id();
        app.update();
        let free = app.world().get::<Transform>(cam).unwrap().translation;
        let focus = app.world().resource::<CameraFocus>().0.expect("rider");
        let mid = free.lerp(focus, 0.5);
        // Trees at the eye and half way to the rider.
        for p in [free, mid] {
            app.world_mut().spawn((
                Transform::from_translation(p.with_y(road_y as f32)),
                CameraInteraction::SeeThrough,
            ));
        }
        app.update();
        let with_trees = app.world().get::<Transform>(cam).unwrap().translation;
        assert!((with_trees - free).length() < 1e-3, "{free} → {with_trees}");
        // A solid 8 m block around the half-way point lifts the eye.
        app.world_mut().resource_mut::<CameraObstacles>().insert(
            ObstacleLayer {
                kind: "buildings",
                package: 0,
                tile: (0, 0),
            },
            move |x, z| {
                ((x - f64::from(mid.x)).abs() < 1.5 && (z - f64::from(mid.z)).abs() < 1.5)
                    .then_some(road_y + 8.0)
            },
        );
        app.update();
        let lifted = app.world().get::<Transform>(cam).unwrap().translation;
        assert!(lifted.y > free.y + 2.0, "{free} → {lifted}");
    }

    #[test]
    fn default_orbit_is_the_classic_chase_view() {
        let (eye, target) = CameraOrbit::default().eye_and_target(Vec3::ZERO, Vec3::NEG_Z);
        assert!(close(eye, Vec3::new(0.0, 2.6, 6.5)), "{eye}");
        assert!(close(target, Vec3::new(0.0, 1.0, -6.0)), "{target}");
    }

    #[test]
    fn tilt_follows_a_fraction_of_the_slope_and_is_capped() {
        let t = CameraTilt::default();
        // 10 %: 5.7° slope, 70 % of it.
        assert!((t.target(0.10).to_degrees() - 0.7 * 5.711).abs() < 0.01);
        assert!((t.target(-0.10) + t.target(0.10)).abs() < 1e-6);
        assert_eq!(t.target(0.0), 0.0);
        // A 30 % wall: capped at 8°.
        assert!((t.target(0.30) - 8f32.to_radians()).abs() < 1e-6);
        assert!((t.target(-0.30) + 8f32.to_radians()).abs() < 1e-6);
        let off = CameraTilt {
            enabled: false,
            ..t
        };
        assert_eq!(off.target(0.2), 0.0);
        let full = CameraTilt { fraction: 1.0, ..t };
        assert!((full.target(0.05) - 0.05f32.atan()).abs() < 1e-6);
    }

    #[test]
    fn tilt_is_smoothed_over_about_a_second() {
        let t = CameraTilt::default();
        let goal = 0.1;
        // After one time constant ~63 %, after five ~99 %; independent of
        // the frame rate.
        let mut a = 0.0;
        for _ in 0..12 {
            a = t.smooth(a, goal, 0.1);
        }
        let b = t.smooth(0.0, goal, 1.2);
        assert!(
            (a - b).abs() < 1e-5 && (b / goal - 0.632).abs() < 0.01,
            "{a} {b}"
        );
        assert!((t.smooth(0.0, goal, 6.0) / goal) > 0.99);
        assert_eq!(t.smooth(0.05, goal, 0.0), 0.05);
        let instant = CameraTilt {
            smoothing_s: 0.0,
            ..t
        };
        assert_eq!(instant.smooth(0.0, goal, 0.01), goal);
    }

    #[test]
    fn tilted_orbit_looks_up_the_climb() {
        let o = CameraOrbit::default();
        let rider = Vec3::new(3.0, 50.0, 7.0);
        let (eye0, target0) = o.eye_and_target(rider, Vec3::NEG_Z);
        assert_eq!(
            o.eye_and_target_tilted(rider, Vec3::NEG_Z, 0.0),
            (eye0, target0)
        );
        let a = 5f32.to_radians();
        let (eye, target) = o.eye_and_target_tilted(rider, Vec3::NEG_Z, a);
        // Same distance, the eye lower behind the rider, the look-ahead
        // point higher; nothing moves sideways.
        assert!((eye.distance(rider) - o.distance).abs() < 1e-4);
        assert!(eye.y < eye0.y && target.y > target0.y, "{eye} {target}");
        assert!((eye.x - rider.x).abs() < 1e-5 && (target.x - rider.x).abs() < 1e-5);
        // The elevation above the rider drops by exactly the tilt.
        let elev = ((eye.y - rider.y) / o.distance).asin();
        assert!((elev - (o.pitch - a)).abs() < 1e-4, "{elev}");
        // Downhill the other way.
        let (eye_down, _) = o.eye_and_target_tilted(rider, Vec3::NEG_Z, -a);
        assert!(eye_down.y > eye0.y);
        // Orbited to the side, the eye is on the tilt axis: it stays.
        let side = CameraOrbit {
            yaw: std::f32::consts::FRAC_PI_2,
            pitch: 0.0,
            ..o
        };
        let (e0, _) = side.eye_and_target(rider, Vec3::NEG_Z);
        let (e1, _) = side.eye_and_target_tilted(rider, Vec3::NEG_Z, a);
        assert!(close(e0, e1), "{e0} {e1}");
    }

    /// On a climb the real `follow` system tilts the chase camera (eye
    /// lower than with a level orbit, looking further up) and still keeps
    /// it above the slope.
    #[test]
    fn follow_tilts_on_a_climb() {
        use ocw_core::RiderId;
        use ocw_world::Route;

        // A straight 10 % ramp along +x.
        let pts: Vec<[f64; 3]> = (0..=100)
            .map(|i| {
                let x = f64::from(i) * 5.0;
                [x, x * 0.1, 0.0]
            })
            .collect();
        let route = Route::from_points("ramp", "Ramp", pts, false, 6.0).unwrap();
        let run = |tilt: CameraTilt| {
            let mut view = RideView::new(route.clone());
            view.riders.push(crate::RiderView {
                id: RiderId(1),
                name: "me".into(),
                state: ocw_sim::RiderState {
                    distance: 200.0,
                    ..default()
                },
                power_w: 0.0,
                cadence_rpm: None,
                heart_rate_bpm: None,
                is_local: true,
                bike: Default::default(),
                look: None,
                parts: Vec::new(),
                crash: None,
                wobble: 0.0,
                damage: None,
                cue: Default::default(),
                signs: Default::default(),
            });
            let mut app = App::new();
            app.add_plugins(MinimalPlugins)
                .insert_resource(view)
                .insert_resource(crate::Ground(Arc::new(|x: f64, _: f64| Some(x * 0.1))))
                .insert_resource(tilt)
                .init_resource::<CameraMode>()
                .init_resource::<CameraOrbit>()
                .init_resource::<CameraObstacles>()
                .init_resource::<CameraFocus>()
                .add_systems(Update, follow);
            let cam = app
                .world_mut()
                .spawn((Transform::from_xyz(1e4, 0.0, 1e4), FollowCamera))
                .id();
            app.update();
            *app.world().get::<Transform>(cam).unwrap()
        };
        let level = run(CameraTilt {
            enabled: false,
            ..default()
        });
        let tilted = run(CameraTilt::default());
        assert!(
            tilted.translation.y < level.translation.y - 0.2,
            "{level:?} {tilted:?}"
        );
        // Above the slope behind the rider.
        let ground = tilted.translation.x * 0.1;
        assert!(tilted.translation.y >= ground + MIN_CAMERA_CLEARANCE_M - 1e-3);
        // Looking further up.
        assert!(tilted.forward().y > level.forward().y);
    }

    /// In a tunnel (the road under a hill) the real `follow` system puts
    /// the camera close behind the rider inside the tube, below the
    /// terrain, instead of lifting it over the hill; outside it is the
    /// chase camera above the ground again.
    #[test]
    fn follow_stays_in_the_tunnel_with_the_rider() {
        use crate::tunnel::{TUBE_WALL_M, Tunnels, covered_stretches};
        use ocw_core::RiderId;
        use ocw_world::Route;

        // A straight road at 100 m along +x, under a 40 m hill at x 800 … 1200.
        let pts: Vec<[f64; 3]> = (0..=400)
            .map(|i| [f64::from(i) * 5.0, 100.0, 0.0])
            .collect();
        let route = Route::from_points("tunnel", "Tunnel", pts, false, 6.0).unwrap();
        let hill = |x: f64, _: f64| {
            Some(if (800.0..=1200.0).contains(&x) {
                140.0
            } else {
                99.7
            })
        };
        let run = |distance: f64, close: bool| {
            let mut view = RideView::new(route.clone());
            view.riders.push(crate::RiderView {
                id: RiderId(1),
                name: "me".into(),
                state: ocw_sim::RiderState {
                    distance,
                    ..default()
                },
                power_w: 0.0,
                cadence_rpm: None,
                heart_rate_bpm: None,
                is_local: true,
                bike: Default::default(),
                look: None,
                parts: Vec::new(),
                crash: None,
                wobble: 0.0,
                damage: None,
                cue: Default::default(),
                signs: Default::default(),
            });
            let mut tunnels = Tunnels::default();
            tunnels.stretches = covered_stretches(&route, &hill, 0.0, 2000.0);
            let mut app = App::new();
            app.add_plugins(MinimalPlugins)
                .insert_resource(view)
                .insert_resource(crate::Ground(Arc::new(hill)))
                .insert_resource(tunnels)
                .init_resource::<CameraTilt>()
                .init_resource::<CameraMode>()
                .init_resource::<CameraOrbit>()
                .init_resource::<CameraObstacles>()
                .init_resource::<CameraFocus>()
                .add_systems(Update, follow);
            if close {
                app.insert_resource(CloseUp(Some(CloseUpShot::FRONT)));
                let at = GlobalTransform::from_xyz(0.0, 0.0, 0.0);
                let avatar = crate::riders::Avatar {
                    id: RiderId(1),
                    is_local: true,
                };
                let root = app.world_mut().spawn((avatar, at)).id();
                app.world_mut().spawn((
                    RiderHead {
                        root,
                        rider: RiderId(1),
                        local: true,
                    },
                    GlobalTransform::from_xyz(0.0, 1.5, 0.0),
                ));
            }
            let cam = app
                .world_mut()
                .spawn((Transform::from_xyz(1e4, 0.0, 1e4), FollowCamera))
                .id();
            app.update();
            *app.world().get::<Transform>(cam).unwrap()
        };
        // A close-up of the face stays at the face, under the hill as
        // outside it (S2: the self-tinting lens in a tunnel).
        let (deep, open) = (run(1000.0, true), run(500.0, true));
        assert!(deep.translation.y < 100.0 + TUBE_WALL_M as f32, "{deep:?}");
        assert!(
            (deep.translation - Vec3::X * 500.0).distance(open.translation) < 0.05,
            "{deep:?} {open:?}"
        );
        assert!(deep.forward().x < -0.5, "looks back at the face");
        let run = |distance: f64| run(distance, false);
        let inside = run(1000.0);
        let p = inside.translation;
        assert!(
            p.y > 100.0 + MIN_CAMERA_CLEARANCE_M && p.y < 100.0 + TUBE_WALL_M as f32,
            "{p}"
        );
        assert!(p.x < 1000.0 && p.x > 1000.0 - 6.0, "close behind: {p}");
        assert!(p.z.abs() < 3.0, "on the road: {p}");
        assert!(inside.forward().y.abs() < 0.2, "looking along the tube");
        // Just before the portal the tunnel camera is already on …
        assert!(run(790.0).translation.y < 100.0 + TUBE_WALL_M as f32);
        // … and well outside it is the chase camera again, above the ground.
        let outside = run(500.0).translation;
        let chase = CameraOrbit::default();
        assert!(outside.x < 500.0 - chase.distance * 0.5, "{outside}");
        assert!(outside.y >= 99.7 + MIN_CAMERA_CLEARANCE_M, "{outside}");
    }

    #[test]
    fn dragging_orbits_and_limits_apply() {
        let mut o = CameraOrbit::default();
        // Drag far to the left/right: half a turn puts the camera in front.
        o.apply(
            Vec2::new(-std::f32::consts::PI / DRAG_SENSITIVITY, 0.0),
            0.0,
        );
        let (eye, target) = o.eye_and_target(Vec3::ZERO, Vec3::NEG_Z);
        assert!(eye.z < -6.0, "{eye}");
        assert!(close(target, Vec3::Y), "looks at the rider: {target}");
        // Pitch and zoom are clamped.
        o.apply(Vec2::new(0.0, 1e6), 0.0);
        assert_eq!(o.pitch, MAX_PITCH);
        o.apply(Vec2::new(0.0, -1e6), 100.0);
        assert_eq!((o.pitch, o.distance), (MIN_PITCH, MIN_DISTANCE));
        o.apply(Vec2::ZERO, -100.0);
        assert_eq!(o.distance, MAX_DISTANCE);
    }

    /// The mouse / key part of the orbit with the controller, 20 ms a
    /// frame.
    fn orbit_app(orbit: CameraOrbit) -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .init_resource::<ButtonInput<MouseButton>>()
            .init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<AccumulatedMouseMotion>()
            .init_resource::<AccumulatedMouseScroll>()
            .init_resource::<CameraInput>()
            .init_resource::<OrbitControl>()
            .insert_resource(orbit)
            .add_systems(Update, orbit_input)
            .add_systems(PostUpdate, orbit_step);
        app.update();
        app
    }

    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.update();
        }
    }

    const ASIDE: CameraOrbit = CameraOrbit {
        yaw: 2.0,
        pitch: 1.0,
        distance: 30.0,
    };

    fn near(a: CameraOrbit, b: CameraOrbit) -> bool {
        crate::camera_stick::short_way(a.yaw, b.yaw).abs() < 1e-3
            && (a.pitch - b.pitch).abs() < 1e-3
            && (a.distance - b.distance).abs() < 1e-2
    }

    /// The middle click and a reset through [`CameraInput`] (C, R3: the
    /// shared bindings' `camera_reset`) reset the orbit, eased over 0.4 s
    /// (spec 3.2.6: before, C jumped).
    #[test]
    fn the_middle_click_and_the_reset_input_ease_the_orbit_home() {
        for middle in [false, true] {
            let mut app = orbit_app(ASIDE);
            if middle {
                app.world_mut()
                    .resource_mut::<ButtonInput<MouseButton>>()
                    .press(MouseButton::Middle);
            } else {
                app.world_mut().resource_mut::<CameraInput>().0.reset = true;
            }
            app.update();
            app.world_mut()
                .resource_mut::<ButtonInput<KeyCode>>()
                .clear();
            app.world_mut()
                .resource_mut::<ButtonInput<MouseButton>>()
                .clear();
            let o = *app.world().resource::<CameraOrbit>();
            assert!(!near(o, ASIDE) && !near(o, CameraOrbit::default()), "{o:?}");
            frames(&mut app, 20);
            assert!(
                near(
                    *app.world().resource::<CameraOrbit>(),
                    CameraOrbit::default()
                ),
                "middle {middle}"
            );
        }
    }

    #[test]
    fn the_mouse_does_not_move_the_camera_while_the_menu_is_open() {
        let mut app = orbit_app(ASIDE);
        app.insert_resource(AccumulatedMouseMotion {
            delta: Vec2::new(40.0, 10.0),
        })
        .insert_resource(InputContext::Menu);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Middle);
        app.update();
        assert_eq!(*app.world().resource::<CameraOrbit>(), ASIDE);
        // An orbit set from outside stays (no automatic reset).
        frames(&mut app, 150);
        assert_eq!(*app.world().resource::<CameraOrbit>(), ASIDE);
        // Back in the ride: the middle click resets.
        *app.world_mut().resource_mut::<InputContext>() = InputContext::Ride;
        app.insert_resource(AccumulatedMouseMotion::default());
        app.update();
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .clear();
        frames(&mut app, 25);
        assert!(near(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        ));
    }

    /// *Reset camera view after* through the app glue (spec 3.2.6,
    /// decided 2026-12-16): the mouse's drag and its wheel are camera input
    /// like the stick – with `2s` the orbit stays exactly 2 s after the
    /// last one and then eases home, the direction and the zoom; with
    /// `never` it stays. `invert_y` turns the drag's up and down round.
    #[test]
    fn the_mouse_drag_and_wheel_follow_reset_camera_view_after() {
        use crate::camera_stick::ResetAfter;
        for wheel in [false, true] {
            for after in [ResetAfter::S2, ResetAfter::Never] {
                let mut app = orbit_app(CameraOrbit::default());
                app.insert_resource(CameraFeel {
                    settings: crate::camera_stick::Settings {
                        reset_after: after,
                        ..Default::default()
                    },
                    stick: true,
                });
                if wheel {
                    app.insert_resource(AccumulatedMouseScroll {
                        unit: MouseScrollUnit::Line,
                        delta: Vec2::new(0.0, -3.0),
                    });
                } else {
                    app.insert_resource(AccumulatedMouseMotion {
                        delta: Vec2::new(-200.0, 0.0),
                    });
                    app.world_mut()
                        .resource_mut::<ButtonInput<MouseButton>>()
                        .press(MouseButton::Left);
                }
                app.update();
                app.world_mut()
                    .resource_mut::<ButtonInput<MouseButton>>()
                    .release(MouseButton::Left);
                app.insert_resource(AccumulatedMouseMotion::default())
                    .insert_resource(AccumulatedMouseScroll::default());
                let moved = *app.world().resource::<CameraOrbit>();
                let what = format!("wheel {wheel}, {after:?}: {moved:?}");
                if wheel {
                    assert!(
                        moved.distance > CameraOrbit::default().distance + 1.0,
                        "{what}"
                    );
                } else {
                    assert!((moved.yaw - 1.0).abs() < 1e-4, "{what}");
                }
                // 99 idle frames of 20 ms: 1.98 s – still there.
                frames(&mut app, 99);
                assert_eq!(*app.world().resource::<CameraOrbit>(), moved, "{what}");
                // The 100th (2.0 s) starts the reset; home within 1 s.
                frames(&mut app, 1);
                let started = *app.world().resource::<CameraOrbit>() != moved;
                assert_eq!(started, after == ResetAfter::S2, "{what}");
                frames(&mut app, 50);
                let o = *app.world().resource::<CameraOrbit>();
                assert_eq!(
                    near(o, CameraOrbit::default()),
                    after == ResetAfter::S2,
                    "{what}: {o:?}"
                );
                if after == ResetAfter::Never {
                    assert_eq!(o, moved, "never: {what}");
                }
            }
        }
        let mut app = orbit_app(CameraOrbit::default());
        app.insert_resource(CameraFeel {
            settings: crate::camera_stick::Settings {
                feel: crate::camera_stick::Feel {
                    invert_y: true,
                    ..Default::default()
                },
                ..Default::default()
            },
            stick: true,
        })
        .insert_resource(AccumulatedMouseMotion {
            delta: Vec2::new(0.0, -40.0),
        });
        app.world_mut()
            .resource_mut::<ButtonInput<MouseButton>>()
            .press(MouseButton::Left);
        app.update();
        assert!(
            app.world().resource::<CameraOrbit>().pitch > CameraOrbit::default().pitch,
            "inverted: up looks down"
        );
    }

    /// The stick's look through [`CameraInput`]: 180°/s at full right;
    /// nothing while the orbit is not shown (side / top views, tunnels,
    /// the overrides), but R3's reset still works there.
    #[test]
    fn the_stick_turns_the_orbit_only_while_it_is_shown() {
        let push = |app: &mut App, n: usize| {
            for _ in 0..n {
                app.world_mut()
                    .resource_mut::<CameraInput>()
                    .look((1.0, 0.0));
                app.update();
            }
        };
        let mut app = orbit_app(CameraOrbit::default());
        app.init_resource::<OrbitShown>();
        push(&mut app, 25);
        let turned = crate::camera_stick::short_way(app.world().resource::<CameraOrbit>().yaw, 0.0)
            .abs()
            .to_degrees();
        assert!((turned - (90.0 - 14.4)).abs() < 3.0, "{turned}");
        let mut app = orbit_app(ASIDE);
        app.insert_resource(OrbitShown(false));
        push(&mut app, 25);
        assert_eq!(*app.world().resource::<CameraOrbit>(), ASIDE, "ignored");
        app.world_mut().resource_mut::<CameraInput>().0.reset = true;
        frames(&mut app, 25);
        assert!(near(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        ));
        // A headset shows the ride: the head is the camera (Q5).
        let mut app = orbit_app(CameraOrbit::default());
        app.insert_resource(crate::vr::VrSession {
            shown: true,
            ..Default::default()
        });
        push(&mut app, 25);
        assert_eq!(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        );
    }

    /// A hillside rising beside the road (to −z of a rider riding +x).
    fn hillside(_x: f64, z: f64) -> Option<f64> {
        Some(if z < -2.0 { (-z - 2.0) * 1.2 } else { -0.1 })
    }

    /// Orbited to the side over a hillside, the eye moves in along the
    /// line to the rider before it lifts (spec 3.2.6).
    #[test]
    fn at_the_side_the_eye_moves_in_before_it_lifts() {
        let rider = Vec3::ZERO;
        let head = rider + Vec3::Y * 1.2;
        let forward = Vec3::X;
        // Yaw 90° one way puts the eye over the slope.
        let side = [
            std::f32::consts::FRAC_PI_2,
            3.0 * std::f32::consts::FRAC_PI_2,
        ]
        .into_iter()
        .map(|yaw| CameraOrbit {
            yaw,
            ..CameraOrbit::default()
        })
        .find(|o| o.eye_and_target(rider, forward).0.z < -2.0)
        .expect("one side is the hill");
        let (eye, _) = side.eye_and_target(rider, forward);
        let lifted = place_eye(eye, head, &hillside);
        assert!(
            lifted.y > eye.y + 2.0,
            "plain: lifted high {eye} → {lifted}"
        );
        let moved = place_eye_moving_in(eye, head, &hillside, move_in_weight(side.yaw));
        let d = moved.distance(head);
        assert!(d < eye.distance(head) - 0.5, "moved in: {d}");
        assert!(d >= MOVE_IN_MIN_M - 1e-3);
        assert!(
            moved.y < lifted.y - 1.0,
            "lower than the lift: {moved} vs {lifted}"
        );
        // Still clear: above the ground, the line of sight free.
        assert!(place_eye(moved, head, &hillside).distance(moved) < 0.05);
        // Behind the rider it does not move in (the plain lift).
        assert_eq!(move_in_weight(0.0), 0.0);
        assert_eq!(move_in_weight(std::f32::consts::PI), 1.0);
        assert!((move_in_weight(30f32.to_radians()) - 0.5).abs() < 1e-3);
    }

    /// On a slope and beside a wall, for every yaw in 15° steps and every
    /// elevation, the placed eye is at least 0.6 m above the ground and
    /// the rider in view.
    #[test]
    fn every_orbit_stays_above_the_solids_with_the_rider_in_view() {
        let walls = SolidFootprints::new([(
            vec![[-3.0, 3.0], [12.0, 3.0], [12.0, 4.0], [-3.0, 4.0]],
            6.0,
        )]);
        let slope = move |x: f64, z: f64| {
            let g = x * 0.08 + if z < -2.0 { (-z - 2.0) * 0.9 } else { 0.0 };
            Some(match walls.top_at(x, z) {
                Some(w) => g.max(w),
                None => g,
            })
        };
        let rider = Vec3::ZERO;
        let head = rider + Vec3::Y * 1.2;
        for yaw_step in 0..24 {
            let yaw = (yaw_step as f32 * 15.0).to_radians();
            for pitch_step in 0..=10 {
                let pitch = MIN_PITCH + (MAX_PITCH - MIN_PITCH) * pitch_step as f32 / 10.0;
                for distance in [MIN_DISTANCE, 7.0, 20.0] {
                    let o = CameraOrbit {
                        yaw,
                        pitch,
                        distance,
                    };
                    let (eye, _) = o.eye_and_target(rider, Vec3::X);
                    let p = place_eye_moving_in(eye, head, &slope, move_in_weight(yaw));
                    let g = slope(f64::from(p.x), f64::from(p.z)).unwrap() as f32;
                    assert!(
                        p.y >= g + MIN_CAMERA_CLEARANCE_M - 1e-3,
                        "{o:?}: {p} over {g}"
                    );
                    assert!(
                        clear_line_of_sight(p, head, &slope).distance(p) < 0.05,
                        "{o:?}: the rider hidden from {p}"
                    );
                }
            }
        }
    }

    /// A fast sweep of the orbit (the stick's full 180°/s) keeps the eye's
    /// distance to the rider within 5 % (orbit-space smoothing: no chord
    /// cut towards the rider); the side view is not the orbit.
    #[test]
    fn a_fast_sweep_keeps_the_distance() {
        use ocw_core::RiderId;
        use ocw_world::Route;
        let pts: Vec<[f64; 3]> = (0..=100).map(|i| [f64::from(i) * 5.0, 0.0, 0.0]).collect();
        let route = Route::from_points("flat", "Flat", pts, false, 6.0).unwrap();
        let mut view = RideView::new(route);
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 200.0,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(16),
            ))
            .insert_resource(view)
            .insert_resource(CameraTilt {
                enabled: false,
                ..default()
            })
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .init_resource::<CameraInput>()
            .init_resource::<OrbitControl>()
            .init_resource::<OrbitShown>()
            .init_resource::<CameraLift>()
            .add_systems(Update, (orbit_step, follow).chain());
        let cam = app
            .world_mut()
            .spawn((Transform::from_xyz(1e4, 0.0, 1e4), FollowCamera))
            .id();
        frames(&mut app, 30);
        let rider = Vec3::new(200.0, 0.0, 0.0);
        let dist = |app: &App| {
            app.world()
                .get::<Transform>(cam)
                .unwrap()
                .translation
                .distance(rider)
        };
        let d0 = dist(&app);
        let mut turned = 0.0f32;
        let mut last = app.world().resource::<CameraOrbit>().yaw;
        for _ in 0..90 {
            app.world_mut()
                .resource_mut::<CameraInput>()
                .look((1.0, 0.0));
            app.update();
            let d = dist(&app);
            assert!((d - d0).abs() < 0.05 * d0, "{d} vs {d0}");
            let yaw = app.world().resource::<CameraOrbit>().yaw;
            turned += crate::camera_stick::short_way(last, yaw).abs();
            last = yaw;
        }
        assert!(turned.to_degrees() > 200.0, "swept {}", turned.to_degrees());
        assert!(app.world().resource::<OrbitShown>().0);
        // The side view: not the orbit.
        app.insert_resource(CameraMode::Side);
        app.update();
        assert!(!app.world().resource::<OrbitShown>().0);
    }

    /// God mode (spec §14 Phase 13D): behind and above the unicorn,
    /// looking along the view; C: from the head; never under the ground;
    /// a wider field of view at speed.
    #[test]
    fn the_flight_camera_follows_the_unicorn_and_stays_above_the_ground() {
        let f = crate::FlightView {
            pos: [100.0, 50.0, 200.0],
            yaw: 0.0,
            pitch: 0.0,
            ..Default::default()
        };
        let none = |_: f64, _: f64| None;
        let (eye, target) = flight_eye(&f, &none);
        assert!(close(eye, Vec3::new(100.0, 52.0, 208.0)), "{eye}");
        assert!((target - eye).normalize().dot(Vec3::NEG_Z) > 0.999);
        // First person: at the head, in front of the body.
        let fp = crate::FlightView {
            first_person: true,
            ..f.clone()
        };
        let (eye, _) = flight_eye(&fp, &none);
        assert!(eye.z < 200.0 && eye.y > 50.0);
        // Looking steeply up from low over a hill (the eye behind and
        // below): lifted above the hill.
        let low = crate::FlightView {
            pos: [0.0, 12.0, 0.0],
            pitch: 1.2,
            ..f.clone()
        };
        let hill = |_: f64, _: f64| Some(10.0);
        let (eye, _) = flight_eye(&low, &hill);
        assert!(eye.y >= 10.0 + FLIGHT_CLEARANCE_M - 1e-4, "{eye}");
        assert_eq!(flight_fov(0.0), DEFAULT_FOV);
        assert!((flight_fov(800.0) - DEFAULT_FOV - 10f32.to_radians()).abs() < 1e-6);
        // The direction: yaw turns left (counter-clockwise from above).
        assert!(close(
            view_direction(std::f64::consts::FRAC_PI_2, 0.0),
            Vec3::NEG_X
        ));
        // Level: the world's up; a right bank rolls the camera to the
        // right (looking north, its up leans east), a left one to the left.
        assert!(close(flight_up(&f), Vec3::Y));
        let banked = crate::FlightView {
            roll: 0.4,
            ..f.clone()
        };
        let up = flight_up(&banked);
        assert!(
            up.x > 0.3 && up.y > 0.9 && up.dot(Vec3::NEG_Z).abs() < 1e-5,
            "{up}"
        );
        let left = crate::FlightView {
            roll: -0.4,
            ..f.clone()
        };
        assert!(flight_up(&left).x < -0.3);
        let mut cam = Transform::from_translation(Vec3::ZERO);
        cam.look_at(Vec3::NEG_Z, up);
        assert!(
            cam.right().y < -0.3,
            "the horizon tilts: the right side dips"
        );
        // camera.orbit in flight (scenes): off by default; 90° looks at the
        // unicorn from its side, at the orbit's distance.
        assert_eq!(flight_orbit_eye(&f, &CameraOrbit::default(), &none), None);
        let side = CameraOrbit {
            yaw: 90f32.to_radians(),
            pitch: 0.1,
            distance: 7.0,
        };
        let (eye, target) = flight_orbit_eye(&f, &side, &none).unwrap();
        let body = crate::to_vec3(f.pos);
        assert!((eye.distance(body) - 7.0).abs() < 1e-3);
        assert!((eye.x - body.x).abs() > 6.5, "to the side: {eye}");
        assert!(target.distance(body) < 0.5);
        let fp = crate::FlightView {
            first_person: true,
            ..f.clone()
        };
        assert_eq!(flight_orbit_eye(&fp, &side, &none), None);
    }

    #[test]
    fn camera_mode_parses() {
        assert_eq!("chase".parse::<CameraMode>(), Ok(CameraMode::Chase));
        assert_eq!("side".parse::<CameraMode>(), Ok(CameraMode::Side));
        assert_eq!("top".parse::<CameraMode>(), Ok(CameraMode::Top));
        assert!("Top".parse::<CameraMode>().is_err());
        assert!("".parse::<CameraMode>().is_err());
        assert_eq!(CameraMode::default(), CameraMode::Chase);
    }

    #[test]
    fn the_orbit_widens_while_down() {
        let o = CameraOrbit::default();
        assert_eq!(widened(&o, &crate::CameraFx::default()), o);
        let fx = crate::CameraFx {
            orbit: 1.0,
            side: -1.0,
            ..Default::default()
        };
        let w = widened(&o, &fx);
        assert!((w.distance - o.distance * 1.8).abs() < 1e-5);
        assert!(w.pitch > o.pitch && w.yaw < o.yaw);
        let half = widened(&o, &crate::CameraFx { orbit: 0.5, ..fx });
        assert!(half.distance > o.distance && half.distance < w.distance);
    }

    /// A straight flat road along +x, the local rider at 200 m; the real
    /// `follow` system after `frames` updates with the camera effects of
    /// each frame.
    fn chase(fx: &[crate::CameraFx], guided: Option<crate::GuidedCamera>) -> Transform {
        chase_on(fx, guided, None)
    }

    /// [`chase`] over flat ground at `ground` m (`None`: no terrain).
    fn chase_on(
        fx: &[crate::CameraFx],
        guided: Option<crate::GuidedCamera>,
        ground: Option<f64>,
    ) -> Transform {
        use ocw_core::RiderId;
        use ocw_world::Route;
        let pts: Vec<[f64; 3]> = (0..=100).map(|i| [f64::from(i) * 5.0, 0.0, 0.0]).collect();
        let route = Route::from_points("flat", "Flat", pts, false, 6.0).unwrap();
        let mut view = RideView::new(route);
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 200.0,
                ..default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        view.guided_camera = guided;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(view)
            .init_resource::<CameraTilt>()
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .add_systems(Update, follow);
        if let Some(h) = ground {
            app.insert_resource(crate::Ground(Arc::new(move |_: f64, _: f64| Some(h))));
        }
        let cam = app
            .world_mut()
            .spawn((Transform::from_xyz(1e4, 0.0, 1e4), FollowCamera))
            .id();
        for f in fx {
            app.world_mut().resource_mut::<RideView>().camera_fx = *f;
            app.update();
        }
        *app.world().get::<Transform>(cam).unwrap()
    }

    #[test]
    fn the_chase_camera_shakes_and_comes_back_exactly() {
        let calm = crate::CameraFx::default();
        let shake = crate::CameraFx {
            shake: [0.1, -0.05, 0.02],
            roll: 0.03,
            ..calm
        };
        let still = chase(&[calm, calm, calm], None);
        let shaken = chase(&[calm, calm, shake], None);
        // Moved by the shake in the camera's own axes, and rolled.
        let d = shaken.translation - still.translation;
        assert!(
            (d.length() - Vec3::new(0.1, -0.05, 0.02).length()).abs() < 1e-3,
            "{d}"
        );
        assert!((shaken.right().dot(d) - 0.1).abs() < 0.01);
        assert!(shaken.up().y < still.up().y, "rolled");
        // After the shake the eye is where it would have been: the shake
        // never drags the smoothing.
        let after = chase(&[calm, calm, shake, calm], None);
        let ref_ = chase(&[calm, calm, calm, calm], None);
        assert!(after.translation.distance(ref_.translation) < 1e-4);
        assert!(after.up().distance(*ref_.up()) < 1e-5);
        // Down after a crash: the eye further from the rider.
        let rider = Vec3::new(200.0, 0.0, 0.0);
        let down = crate::CameraFx {
            orbit: 1.0,
            side: 1.0,
            ..calm
        };
        let wide = chase(&[down, down, down], None);
        assert!(wide.translation.distance(rider) > still.translation.distance(rider) + 3.0);
    }

    /// Looking around with the phone: the camera takes the eye and the whole
    /// rotation as they are – a landmark is where its bearing says –, and
    /// afterwards the lens and the chase view are those of before.
    #[test]
    fn looking_around_shows_a_landmark_at_its_bearing_and_gives_the_camera_back() {
        use crate::look_around::{LookView, fov_deg};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .init_resource::<CameraTilt>()
            .init_resource::<CameraMode>()
            .init_resource::<CameraOrbit>()
            .init_resource::<CameraObstacles>()
            .init_resource::<CameraFocus>()
            .add_systems(Update, follow);
        let aspect = 390.0 / 844.0;
        let cam = app
            .world_mut()
            .spawn((
                Transform::default(),
                Projection::Perspective(PerspectiveProjection {
                    aspect_ratio: aspect,
                    fov: DEFAULT_FOV,
                    ..default()
                }),
                FollowCamera,
            ))
            .id();
        let eye = [300.0, 51.6, -120.0];
        let (hfov, vfov) = fov_deg(f64::from(aspect));
        // A tower's top 100 m away, 30° east of north, 8° up.
        let (bearing, up_deg) = (30.0f64, 8.0f64);
        let r = bearing.to_radians();
        let mark = Vec3::new(
            (eye[0] + 100.0 * r.sin()) as f32,
            (eye[1] + 100.0 * up_deg.to_radians().tan()) as f32,
            (eye[2] - 100.0 * r.cos()) as f32,
        );
        for turn in [-12.0f64, 0.0, 12.0] {
            let a = (bearing + turn).to_radians();
            app.world_mut().resource_mut::<RideView>().look_around = Some(LookView {
                eye,
                look: [a.sin(), 0.0, -a.cos()],
                up: [0.0, 1.0, 0.0],
            });
            app.update();
            let t = *app.world().get::<Transform>(cam).unwrap();
            assert!(t.translation.distance(crate::to_vec3(eye)) < 1e-4);
            let Some(Projection::Perspective(p)) = app.world().get::<Projection>(cam) else {
                panic!("a perspective camera");
            };
            assert!((f64::from(p.fov) - vfov.to_radians()).abs() < 1e-4);
            // Where it is in the picture (−1 … 1, right and up).
            let c = t.compute_affine().inverse().transform_point3(mark);
            let x = f64::from(c.x / -c.z) / (hfov / 2.0).to_radians().tan();
            let y = f64::from(c.y / -c.z) / (vfov / 2.0).to_radians().tan();
            let tan = |d: f64| d.to_radians().tan();
            assert!(
                (x - tan(-turn) / tan(hfov / 2.0)).abs() < 1e-3,
                "{turn}: {x}"
            );
            let want = tan(up_deg) / turn.to_radians().cos() / tan(vfov / 2.0);
            assert!((y - want).abs() < 1e-3, "{turn}: {y} for {want}");
        }
        // Straight up at the sky, the picture's edge to the south.
        app.world_mut().resource_mut::<RideView>().look_around = Some(LookView {
            eye,
            look: [0.0, 1.0, 0.0],
            up: [0.0, 0.0, 1.0],
        });
        app.update();
        let t = *app.world().get::<Transform>(cam).unwrap();
        assert!(t.forward().distance(Vec3::Y) < 1e-5 && t.up().distance(Vec3::Z) < 1e-5);
        // Off again: the lens of before, and the orbit untouched.
        app.world_mut().resource_mut::<RideView>().look_around = None;
        app.update();
        let Some(Projection::Perspective(p)) = app.world().get::<Projection>(cam) else {
            panic!("a perspective camera");
        };
        assert!((p.fov - DEFAULT_FOV).abs() < 1e-6);
        assert_eq!(
            *app.world().resource::<CameraOrbit>(),
            CameraOrbit::default()
        );
    }

    #[test]
    fn a_guided_path_puts_the_camera_where_it_says() {
        let g = crate::GuidedCamera {
            eye: [50.0, 300.0, -40.0],
            look: [0.0, -0.6, -0.8],
            velocity: [0.0, 0.0],
        };
        let t = chase(&[crate::CameraFx::default()], Some(g));
        assert!(t.translation.distance(Vec3::new(50.0, 300.0, -40.0)) < 1e-4);
        assert!(t.forward().as_vec3().distance(Vec3::new(0.0, -0.6, -0.8)) < 1e-4);
        // Never under the ground: a key in a hill is lifted above it.
        let t = chase_on(&[crate::CameraFx::default()], Some(g), Some(400.0));
        assert!((t.translation.y - (400.0 + GUIDED_CLEARANCE_M)).abs() < 1e-3);
    }
}
