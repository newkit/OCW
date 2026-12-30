//! The drawn world's ride frame (spec 4.7.5 W1, stage E3 part 2): when the
//! rider is more than 2 km past a UTM zone seam, the drawn world rebases
//! into the new zone's own metres – one rigid rotation plus shift – and
//! the picture does not change.
//!
//! - The game server, the wire and the client's prediction keep the
//!   **session's metres** (the zone the ride started in) for the whole
//!   ride; the renderer draws in the **drawn metres**, the world set's
//!   ([`ocw_world::ride_frame::RideFrame::from_session`] maps one into the
//!   other).
//! - [`DrawnFrame`] keeps that map. The app's view writers map what they
//!   put into the [`RideView`] from the session's metres
//!   ([`DrawnFrame::map_fill`], [`DrawnFrame::map`]); while no rebase has
//!   happened the map is the identity and nothing is copied.
//! - [`rebase`] runs in its own schedule between `Update` and
//!   `PostUpdate` (every writer has written, nothing has been placed yet):
//!   it checks the 2 km rule at the rider and, when due, rebases the
//!   world set ([`ocw_world::WorldSet::rebase`]) and moves everything that
//!   holds drawn metres by the same frame at once – the root entities'
//!   transforms (tiles, far view, riders, the camera …), the view itself,
//!   the camera's and the flight's obstacles, the tile streamer's focus,
//!   the terrain shadow's frames, the tunnels' cut and the clouds' drift –
//!   and sends [`Rebased`]; systems that keep drawn places to themselves
//!   (the cameras' smoothing) ask [`DrawnFrame::rebased_since`], which
//!   works without the plugin too.
//! - World-space patterns (ground layers, noise, ripples) are made in the
//!   session's metres in the shaders (`terrain_shadow.wesl`'s `pattern`
//!   frame), so they stay on the ground through a rebase.
//! - [`RideView::grid_north_deg`]: true north in the drawn grid at the
//!   rider, for the sun's, the moon's, the wind's and the lightning's
//!   true bearings.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use bevy::app::MainScheduleOrder;
use bevy::camera::visibility::RenderLayers;
use bevy::ecs::schedule::ScheduleLabel;
use bevy::prelude::*;
use ocw_core::RiderId;
use ocw_world::ground::OffRoadTrack;
use ocw_world::ride_frame::{RideFrame, ZoneFrames};
use ocw_world::world_set::Frame;
use ocw_world::{RidePath, RoadNetwork};

use crate::RideView;

/// The schedule [`rebase`] runs in: after `Update`, before `PostUpdate`.
#[derive(ScheduleLabel, Debug, Clone, PartialEq, Eq, Hash)]
pub struct RebaseSchedule;

/// The drawn world rebased by `frame` (old drawn metres → new ones) in
/// this frame: systems that keep drawn positions to themselves move them.
#[derive(Message, Debug, Clone, Copy, PartialEq)]
pub struct Rebased {
    pub frame: Frame,
}

/// A root entity [`rebase`] leaves where it is (a scene of its own).
#[derive(Component, Debug, Clone, Copy, Default)]
pub struct KeepPlace;

/// The map from the session's metres into the drawn ones (see the module
/// docs).
#[derive(Resource, Default)]
pub struct DrawnFrame {
    ride: RideFrame,
    /// The scene ([`crate::late::SceneGeneration`]) the frame belongs to:
    /// a world switch starts from the session's metres again.
    scene: u64,
    /// The drawn road network (the rebased set's graph): the riders'
    /// paths are moved onto it.
    net: Option<Arc<RoadNetwork>>,
    /// Paths and off-road tracks moved already (by the source's pointer;
    /// the source kept so the pointer is not reused).
    paths: HashMap<usize, (Arc<RidePath>, Arc<RidePath>)>,
    off_road: HashMap<usize, (Arc<OffRoadTrack>, Arc<OffRoadTrack>)>,
    /// True north in the drawn grid at the rider (degrees, clockwise).
    pub north_deg: f64,
    /// The last rebase's frame (old drawn → new drawn).
    pub last: Option<Frame>,
    /// Rebases so far (kept through a world switch), for
    /// [`DrawnFrame::rebased_since`].
    count: u64,
}

impl DrawnFrame {
    pub fn ride(&self) -> &RideFrame {
        &self.ride
    }

    /// Whether the drawn metres are the session's (no rebase).
    pub fn is_session(&self) -> bool {
        self.ride.is_session()
    }

    /// The session's metres → the drawn ones.
    pub fn from_session(&self) -> Frame {
        self.ride.from_session
    }

    /// The drawn metres → the session's.
    pub fn to_session(&self) -> Frame {
        self.ride.from_session.inverse()
    }

    /// A drawn point (x, z) in the session's metres.
    pub fn session_point(&self, p: [f64; 2]) -> [f64; 2] {
        self.ride.to_session(p)
    }

    /// A session point (x, y, z) in the drawn metres.
    pub fn view_point3(&self, p: [f64; 3]) -> [f64; 3] {
        self.ride.to_view3(p)
    }

    /// Back to the session's metres (a world switch).
    fn reset(&mut self, scene: u64) {
        *self = Self {
            scene,
            count: self.count,
            ..Self::default()
        };
    }

    /// The last rebase's frame if the world rebased since `seen` (a
    /// system's `Local`, updated): for systems that keep drawn places of
    /// their own and run without the rebase's message (tests, apps without
    /// the plugin). One rebase at most happens per frame.
    pub fn rebased_since(&self, seen: &mut u64) -> Option<Frame> {
        if *seen == self.count {
            return None;
        }
        *seen = self.count;
        self.last
    }

    /// Maps `x` (in the session's metres) into the drawn ones.
    pub fn map<T: Drawn + ?Sized>(&self, x: &mut T) {
        if !self.is_session() {
            x.drawn(&self.ride.from_session);
        }
    }

    /// Maps what [`ocw_client`'s `view::fill`] writes – the paths, the
    /// off-road tracks, the vehicles, the parked cars and the closure
    /// signs – from the session's metres into the drawn ones (the moved
    /// paths kept while their source does not change).
    pub fn map_fill(&mut self, view: &mut RideView) {
        if self.is_session() {
            self.paths.clear();
            self.off_road.clear();
            return;
        }
        let f = self.ride.from_session;
        let paths = std::mem::take(&mut view.paths);
        view.paths = self.map_paths(paths);
        let tracks = std::mem::take(&mut view.off_road);
        view.off_road = self.map_off_road(tracks);
        view.vehicles.drawn(&f);
        view.parked.drawn(&f);
        view.closure_signs.drawn(&f);
    }

    fn map_paths(
        &mut self,
        paths: BTreeMap<RiderId, Arc<RidePath>>,
    ) -> BTreeMap<RiderId, Arc<RidePath>> {
        let f = self.ride.from_session;
        let mut keep: HashMap<usize, (Arc<RidePath>, Arc<RidePath>)> = HashMap::new();
        let out = paths
            .into_iter()
            .map(|(id, p)| {
                let key = Arc::as_ptr(&p) as usize;
                let mapped = match self.paths.get(&key) {
                    Some((src, m)) if Arc::ptr_eq(src, &p) => m.clone(),
                    _ => match moved_path(&p, self.net.as_ref(), &f) {
                        Some(m) => Arc::new(m),
                        None => p.clone(),
                    },
                };
                keep.insert(key, (p, mapped.clone()));
                (id, mapped)
            })
            .collect();
        self.paths = keep;
        out
    }

    fn map_off_road(
        &mut self,
        tracks: BTreeMap<RiderId, Arc<OffRoadTrack>>,
    ) -> BTreeMap<RiderId, Arc<OffRoadTrack>> {
        let f = self.ride.from_session;
        let mut keep = HashMap::new();
        let out = tracks
            .into_iter()
            .map(|(id, t)| {
                let key = Arc::as_ptr(&t) as usize;
                let mapped = match self.off_road.get(&key) {
                    Some((src, m)) if Arc::ptr_eq(src, &t) => m.clone(),
                    _ => Arc::new(t.drawn(&f)),
                };
                keep.insert(key, (t, mapped.clone()));
                (id, mapped)
            })
            .collect();
        self.off_road = keep;
        out
    }
}

/// `path` moved by `f` onto `net` (the same network's graph, moved):
/// `None` when there is no such network (the graphs differ).
fn moved_path(path: &RidePath, net: Option<&Arc<RoadNetwork>>, f: &Frame) -> Option<RidePath> {
    let net = net?;
    (net.graph().edges.len() == path.network().graph().edges.len())
        .then(|| path.mapped(net.clone(), f))
}

/// Something with positions that a rigid frame moves (spec 4.7.5 E3
/// part 2): points moved, directions and yaws turned, lengths kept.
pub trait Drawn {
    fn drawn(&mut self, f: &Frame);
}

impl<T: Drawn> Drawn for Vec<T> {
    fn drawn(&mut self, f: &Frame) {
        for x in self {
            x.drawn(f);
        }
    }
}

impl<T: Drawn> Drawn for [T] {
    fn drawn(&mut self, f: &Frame) {
        for x in self {
            x.drawn(f);
        }
    }
}

impl<T: Drawn> Drawn for Option<T> {
    fn drawn(&mut self, f: &Frame) {
        if let Some(x) = self {
            x.drawn(f);
        }
    }
}

/// A point (x, y, z).
pub fn point3(f: &Frame, p: [f64; 3]) -> [f64; 3] {
    f.apply3(p)
}

/// A direction or velocity (x, y, z): turned about the vertical.
pub fn dir3(f: &Frame, d: [f64; 3]) -> [f64; 3] {
    let t = f.turn([d[0], d[2]]);
    [t[0], d[1], t[1]]
}

/// A point of the scene (`Vec3`) moved by `f`.
pub fn move_vec3(f: &Frame, v: Vec3) -> Vec3 {
    let q = f.apply3([f64::from(v.x), f64::from(v.y), f64::from(v.z)]);
    Vec3::new(q[0] as f32, q[1] as f32, q[2] as f32)
}

/// A yaw counted counter-clockwise from above (as
/// `Quat::from_rotation_y`): the frame's rotation added.
pub fn yaw_ccw(f: &Frame, yaw: f64) -> f64 {
    yaw + f.rotation
}

/// A yaw or bearing counted clockwise (a compass bearing).
pub fn yaw_cw(f: &Frame, yaw: f64) -> f64 {
    yaw - f.rotation
}

impl Drawn for crate::traffic::VehicleView {
    fn drawn(&mut self, f: &Frame) {
        self.pos = point3(f, self.pos);
        self.heading = f.turn(self.heading);
    }
}

impl Drawn for crate::traffic::signs::ClosureSignView {
    fn drawn(&mut self, f: &Frame) {
        self.pos = point3(f, self.pos);
        self.facing = f.turn(self.facing);
    }
}

impl Drawn for crate::FlightView {
    fn drawn(&mut self, f: &Frame) {
        self.pos = point3(f, self.pos);
        self.yaw = yaw_ccw(f, self.yaw);
        self.landing = self.landing.map(|p| point3(f, p));
        self.velocity = f.turn(self.velocity);
    }
}

impl Drawn for crate::UnicornView {
    fn drawn(&mut self, f: &Frame) {
        self.pos = point3(f, self.pos);
        self.yaw = yaw_ccw(f, self.yaw);
    }
}

impl Drawn for crate::PinView {
    fn drawn(&mut self, f: &Frame) {
        self.pos = point3(f, self.pos);
    }
}

impl Drawn for crate::here::HereView {
    fn drawn(&mut self, f: &Frame) {
        self.at = f.apply(self.at);
    }
}

impl Drawn for crate::GuidedCamera {
    fn drawn(&mut self, f: &Frame) {
        self.eye = point3(f, self.eye);
        self.look = dir3(f, self.look);
        self.velocity = f.turn(self.velocity);
    }
}

impl Drawn for crate::look_around::LookView {
    fn drawn(&mut self, f: &Frame) {
        self.eye = point3(f, self.eye);
        self.look = dir3(f, self.look);
        self.up = dir3(f, self.up);
    }
}

impl Drawn for crate::photographer::PhotographerView {
    fn drawn(&mut self, f: &Frame) {
        if let Some(p) = &mut self.person {
            p.feet = point3(f, p.feet);
            p.lens = point3(f, p.lens);
            // Clockwise from north (`photographer::facing`).
            p.yaw = yaw_cw(f, p.yaw);
        }
        if let Some(d) = &mut self.drone {
            d.pos = point3(f, d.pos);
            d.look = dir3(f, d.look);
        }
        if let Some((p, _)) = &mut self.flash {
            *p = point3(f, *p);
        }
    }
}

impl Drawn for crate::photographer::PhotoRequest {
    fn drawn(&mut self, f: &Frame) {
        self.eye = point3(f, self.eye);
        self.look = dir3(f, self.look);
    }
}

impl Drawn for crate::aircraft::AirView {
    fn drawn(&mut self, f: &Frame) {
        for a in &mut self.aircraft {
            a.pos = point3(f, a.pos);
            a.vel = dir3(f, a.vel);
            if let Some(t) = &mut a.trail {
                for p in &mut t.points {
                    p.pos = point3(f, p.pos);
                }
            }
        }
        for h in &mut self.heard {
            h.pos = point3(f, h.pos);
            h.vel = dir3(f, h.vel);
        }
        self.listener = point3(f, self.listener);
        self.listener_forward = f.turn(self.listener_forward);
    }
}

impl Drawn for crate::ufo::UfoView {
    fn drawn(&mut self, f: &Frame) {
        for u in &mut self.ufos {
            u.pos = point3(f, u.pos);
            u.vel = dir3(f, u.vel);
        }
        for c in &mut self.cows {
            c.pos = point3(f, c.pos);
            c.yaw = yaw_ccw(f, c.yaw);
        }
        for c in &mut self.circles {
            c.centre = f.apply(c.centre);
            for (o, _, _) in &mut c.shapes {
                *o = f.turn(*o);
            }
        }
        self.listener = point3(f, self.listener);
        self.listener_forward = f.turn(self.listener_forward);
    }
}

/// Everything of `view` in drawn metres moved by `f` (a rebase: old drawn
/// metres → new ones), the paths onto `net` (the rebased set's network).
pub fn map_view(view: &mut RideView, f: &Frame, net: Option<&Arc<RoadNetwork>>) {
    view.route = view.route.mapped(f, None);
    for p in view.paths.values_mut() {
        if let Some(m) = moved_path(p, net, f) {
            *p = Arc::new(m);
        }
    }
    for t in view.off_road.values_mut() {
        *t = Arc::new(t.drawn(f));
    }
    view.vehicles.drawn(f);
    view.parked.drawn(f);
    view.closure_signs.drawn(f);
    view.flight.drawn(f);
    view.unicorns.drawn(f);
    view.pins.drawn(f);
    view.here.drawn(f);
    view.guided_camera.drawn(f);
    view.look_around.drawn(f);
    view.photographer.drawn(f);
    view.photographers.drawn(f);
    view.air.drawn(f);
    view.ufo.drawn(f);
}

/// A root entity's transform after the rebase `f`: the frame's transform
/// before it (rigid: no scale).
pub fn rebased_transform(f: &Frame, t: &Transform) -> Transform {
    crate::package::frame_transform(f).mul_transform(*t)
}

pub struct DrawnFramePlugin;

impl Plugin for DrawnFramePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<DrawnFrame>()
            .add_message::<Rebased>()
            .init_schedule(RebaseSchedule)
            .add_systems(RebaseSchedule, rebase);
        app.world_mut()
            .resource_mut::<MainScheduleOrder>()
            .insert_after(Update, RebaseSchedule);
    }
}

/// Where the drawn world is centred: the rider, the flight or the guided
/// camera (as the tiles stream).
fn focus(view: &RideView) -> Option<[f64; 2]> {
    crate::flight_world::stream_focus(view).map(|f| f.centre)
}

/// The 2 km rule at the rider, the rebase when due and true north there
/// (see the module docs).
pub fn rebase(world: &mut World) {
    let scene = crate::late::current(world.get_resource::<crate::late::SceneGeneration>());
    let Some(set) = world
        .get_resource::<crate::package::PackageWorld>()
        .map(|w| w.set.clone())
    else {
        if let Some(mut d) = world.get_resource_mut::<DrawnFrame>()
            && !d.is_session()
        {
            d.reset(scene);
        }
        return;
    };
    let Some(mut drawn) = world.remove_resource::<DrawnFrame>() else {
        return;
    };
    // A new world (a ride switch) starts in the session's metres.
    if drawn.scene != scene || set.frame_member() != drawn.ride.member {
        drawn.reset(scene);
        drawn.ride.member = set.frame_member();
    }
    let mut at = world.get_resource::<RideView>().and_then(focus);
    let mut zones = ZoneFrames::of(&set);
    if let Some(p) = at
        && zones.rebase_target(p).is_some()
        && let Some(f) = rebase_now(world, &mut drawn, p)
    {
        at = Some(f.apply(p));
        if let Some(pw) = world.get_resource::<crate::package::PackageWorld>() {
            zones = ZoneFrames::of(&pw.set);
        }
    }
    // True north at the rider in the drawn grid (UTM worlds; 0 for the
    // local rule and test routes).
    let north = match (at, zones.projection()) {
        (Some(p), ocw_world::geo::Projection::Utm(_)) => {
            let n = zones.true_north_deg(p);
            if n.is_finite() { n } else { 0.0 }
        }
        _ => 0.0,
    };
    drawn.north_deg = north;
    if let Some(mut v) = world.get_resource_mut::<RideView>()
        && v.grid_north_deg != north
    {
        v.grid_north_deg = north;
    }
    let to_session = drawn.to_session();
    if let Some(mut m) = world.get_resource_mut::<crate::terrain_shadow::TerrainShadowMap>() {
        m.set_pattern(to_session);
    }
    world.insert_resource(drawn);
}

/// Rebases the drawn world for the rider at `p` (drawn metres) and moves
/// everything that holds drawn metres by the same frame; returns it.
fn rebase_now(world: &mut World, drawn: &mut DrawnFrame, p: [f64; 2]) -> Option<Frame> {
    let t0 = bevy::platform::time::Instant::now();
    let mut pw = world.get_resource_mut::<crate::package::PackageWorld>()?;
    let old_generation = pw.set.generation();
    let set = Arc::make_mut(&mut pw.set);
    let f = drawn.ride.follow(set, p)?;
    let new_generation = set.generation();
    let net = set
        .graph_arc()
        .cloned()
        .map(|g| Arc::new(RoadNetwork::new(g).with_package_name(set.name())));
    let (ground, pavement) = (pw.ground(), pw.pavement());
    drawn.net = net.clone();
    drawn.paths.clear();
    drawn.off_road.clear();
    drawn.last = Some(f);
    drawn.count += 1;
    world.insert_resource(ground);
    world.insert_resource(pavement);
    if let Some(mut o) = world.get_resource_mut::<crate::camera::CameraObstacles>() {
        o.rebased(&f);
    }
    if let Some(mut o) = world.get_resource_mut::<crate::flight_world::FlightObstacles>() {
        o.0.rebased(&f);
    }
    if let Some(mut c) = world.get_resource_mut::<crate::camera::CameraFocus>()
        && let Some(v) = c.0
    {
        c.0 = Some(move_vec3(&f, v));
    }
    crate::package::rebased_streamer(world, &f, old_generation, new_generation);
    crate::ortho::rebased_streamer(world, old_generation, new_generation);
    let to_session = drawn.to_session();
    if let Some(mut m) = world.get_resource_mut::<crate::terrain_shadow::TerrainShadowMap>() {
        m.rebased(&f, to_session);
    }
    if let Some(mut t) = world.get_resource_mut::<crate::tunnel::Tunnels>() {
        t.rebased(&f);
    }
    if let Some(mut c) = world.get_resource_mut::<crate::weather::clouds::CloudState>() {
        let q = f.apply(p);
        c.drift += Vec2::new((q[0] - p[0]) as f32, (q[1] - p[1]) as f32);
    }
    // Every placed root entity (tiles, far view, riders, the camera …).
    let mut roots = world.query_filtered::<(
        &mut Transform,
        Option<&Camera>,
        Option<&crate::camera::FollowCamera>,
        Option<&RenderLayers>,
    ), (Without<ChildOf>, Without<Node>, Without<KeepPlace>)>();
    let mut moved = 0usize;
    for (mut t, camera, follow, layers) in roots.iter_mut(world) {
        if camera.is_some() && follow.is_none() {
            continue;
        }
        if layers.is_some_and(|l| !l.intersects(&RenderLayers::default())) {
            continue;
        }
        *t = rebased_transform(&f, &t);
        moved += 1;
    }
    if let Some(mut v) = world.get_resource_mut::<RideView>() {
        map_view(&mut v, &f, net.as_ref());
    }
    world.write_message(Rebased { frame: f });
    info!(
        "ride frame: rebased into member {} past the zone seam ({:.3}° and {:.0} m, {} roots moved, {:.0} ms; spec 4.7.5 E3)",
        drawn.ride.member,
        f.rotation.to_degrees(),
        f.offset[0].hypot(f.offset[1]),
        moved,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Some(f)
}

#[cfg(test)]
mod tests;
