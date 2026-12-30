//! The light grid as drawn (global illumination, stage GI3, spec 4.6.6):
//! around the rider the ambient light on the world comes from a grid of
//! probes ([`ocw_world::light::LightGrid`]) that know the bridges, tunnels,
//! gorges, houses and trees there, instead of from the open sky and ground
//! everywhere ([`crate::hemisphere`]).
//!
//! - **The work** ([`engine`]) – the light's geometry from the package's
//!   tiles and the probes' rays – runs on one thread of its own, for a
//!   share of each frame's time; in the browser, which has no threads, for
//!   [`BROWSER_MS`] of the frame.
//! - **The graphics card** ([`gpu`]) has one 3D texture, made once and bound
//!   by every view; a step of the rider or the light writes only the boxes
//!   of it that changed. Where the grid is and how bright its numbers count
//!   ([`LightGridUniform`]) is a part of the globals every view binds
//!   ([`crate::hemisphere::scene_globals`]), written in the same frame. So
//!   no material binds or changes anything for it.
//! - **The shader** (`light_grid.wesl`) reads it for the world
//!   (`terrain_shadow::lit`, `wet::lit`: three reads a level, half a cell
//!   off the surface) and for riders, bikes, vehicles, animals and whatever
//!   else has Bevy's own material (`pbr_ambient::sky_light`: the same reads
//!   at the point itself). At the coarsest level's edge and while the grid
//!   is being filled the hemisphere light takes over, softly.
//!
//! **Where:** [`supported`] – a graphics API with 3D textures and enough
//! texture units (WebGPU and native, not WebGL 2) – and at the levels Medium
//! and High on a screen. Everywhere else, and while it is off, the shaders
//! have the hemisphere light alone and nothing is computed or kept.
//!
//! The switch is [`DEFAULT_ON`]; `light.grid on|off|PERCENT` in the console
//! compares.

pub mod engine;
pub mod gpu;

use std::f32::consts::PI;
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use bevy::render::renderer::RenderDevice;
use ocw_sky::season::Ramp;
use ocw_world::light::texels::Layout;
use ocw_world::light::trace::Lighting;
use ocw_world::light::{KeyLight, LightLook, Sky, SurfaceWeather};
use ocw_world::world_set::{Frame, WorldSet};

use crate::RideView;
use crate::package::{PackageWorld, TileStreamer};
use crate::world_globals::WorldGlobals;
use engine::{Budget, Engine, Order, Shown, Size};

/// Whether the light grid is drawn without being asked for. On since the
/// pictures with and without it and its cost were looked at (2026-12-24):
/// the shade has its real darkness.
pub const DEFAULT_ON: bool = true;

/// The thread's share of the time, and the most at once (ms).
const THREAD_SHARE: f32 = 0.35;
const THREAD_MS: f32 = 12.0;
/// It gets an order at most this often (s): what it shows changes no
/// faster, also at 200 frames a second.
const ORDER_S: f32 = 1.0 / 60.0;
/// … until it is shown, the first seconds of a ride, and while the start's
/// cover lies over it until all the bounces are measured: without a pause (ms
/// at a time).
const FILL_MS: f32 = 40.0;
/// Without threads: of every frame, until the light round the rider is
/// there, and while the start's cover lies over it all.
const BROWSER_MS: f32 = 1.5;
const BROWSER_FILL_MS: f32 = 3.0;
const BROWSER_COVER_MS: f32 = 8.0;
/// Probes per frame in runs with a fixed step (pictures and videos: the
/// same on every machine), about what the thread does in the time of one at
/// 25 a second.
const STEPPED_PROBES: usize = 96;
/// The light goes back to the hemisphere's in this time before the grid
/// starts anew in another package (s).
const LEAVE_S: f32 = 1.0;
/// The sky's brightness by direction is made again when the sun has moved
/// this far (degrees).
const SKY_TURN_DEG: f32 = 0.5;
/// The rider's eyes over the road (m): where the grid's middle is.
const EYES_M: f64 = 1.2;
/// The tiles' look is compared every this many frames.
const LOOK_EVERY: u32 = 30;

/// What the shaders know of the grid (`light_grid.wesl`'s places in
/// `globals.scene`, field by field).
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct LightGridUniform {
    /// The drawn metres → the map's (cos, sin, shift x, shift z).
    pub frame: Vec4,
    /// rgb: one over the flat ambient light; w: how much the grid counts (0:
    /// not at all).
    pub share: Vec4,
    /// rgb: the least light from any side; w: how far off a surface its
    /// light is read (cells).
    pub floor: Vec4,
    /// The probes along x, y, z; w: the levels.
    pub size: Vec4,
    /// The rider (map metres), w: how many layers of probes are below them.
    /// The levels fade out around here.
    pub middle: Vec4,
    /// Per level: where its first probe is (map metres), w: one over the
    /// probes' distance.
    pub first: [Vec4; 3],
    /// Per level: the first probe's texel along x, its row in a band and its
    /// slice; w: the row where the level's bands begin.
    pub wrap: [Vec4; 3],
}

impl Default for LightGridUniform {
    /// No grid.
    fn default() -> Self {
        Self {
            frame: Vec4::new(1.0, 0.0, 0.0, 0.0),
            share: Vec4::ZERO,
            floor: Vec4::ZERO,
            size: Vec4::ONE,
            middle: Vec4::ZERO,
            first: [Vec4::ZERO; 3],
            wrap: [Vec4::ZERO; 3],
        }
    }
}

/// The vectors of a [`LightGridUniform`].
pub const VECTORS: usize = 11;

impl LightGridUniform {
    /// Its fields in a row, as `light_grid.wesl` reads them.
    pub fn vectors(&self) -> [Vec4; VECTORS] {
        let [a, b, c] = self.first;
        let [d, e, f] = self.wrap;
        [
            self.frame,
            self.share,
            self.floor,
            self.size,
            self.middle,
            a,
            b,
            c,
            d,
            e,
            f,
        ]
    }

    /// For `shown`, `frame` the drawn metres → the package's, under `feed`,
    /// counting `weight` (0 – 1).
    pub fn new(shown: &Shown, size: &Size, frame: &Frame, feed: &Feed, weight: f32) -> Self {
        let [x, z] = shown.origin;
        let layout = layout(size);
        let mut u = Self {
            frame: crate::terrain_shadow::frame_vec4(&frame.then(&Frame::shift([-x, -z]))),
            share: (Vec3::ONE / feed.flat.max(Vec3::splat(1e-9))).extend(weight),
            floor: feed.floor.extend(size.grid.lift),
            size: Vec3::from(layout.probes.map(|n| n as f32)).extend(layout.levels as f32),
            middle: shown.middle.extend(size.grid.below as f32),
            ..Self::default()
        };
        for (i, v) in shown.views.iter().enumerate().take(3) {
            u.first[i] = v.first.extend(1.0 / v.cell_m);
            let row = i as u32 * 6 * layout.band();
            u.wrap[i] = Vec3::from(v.wrap.map(|w| w as f32)).extend(row as f32);
        }
        u
    }
}

/// The texture's layout for a grid of `size`.
pub fn layout(size: &Size) -> Layout {
    Layout {
        probes: size.grid.probes.map(|n| n as u32),
        levels: size.grid.cells.len() as u32,
    }
}

/// Whether the graphics card can draw with the grid: WebGL 2 has no storage
/// buffers and no texture unit to spare; the ground's shader binds 16
/// textures with the grid's, which is what WebGPU promises.
pub fn supported(device: &RenderDevice) -> bool {
    let l = device.limits();
    enough(
        l.max_storage_buffers_per_shader_stage,
        l.max_sampled_textures_per_shader_stage,
    )
}

/// The textures of the ground's fragment shader with the light grid's.
pub const GROUND_TEXTURES: u32 = 16;

fn enough(storage_buffers: u32, textures: u32) -> bool {
    storage_buffers > 0 && textures >= GROUND_TEXTURES
}

/// The scene's light without what is only at the rider (a tunnel over them,
/// a heap's shadow) or for a moment (lightning): the grid finds the shade by
/// itself. Written by the sky ([`crate::sky`]), in the renderer's units.
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct Feed {
    /// Towards the sun or the moon, in the drawn metres.
    pub towards: Vec3,
    /// What a white surface facing it shines behind the average clouds.
    pub key: Vec3,
    /// It is the moon.
    pub moon: bool,
    /// The sky's own light on open level ground: the sun's by day and in the
    /// twilight, the moon's, the stars', the towns' ([`sky_of`]).
    pub sky: Vec3,
    /// Towards the sky's bright side, in the drawn metres.
    pub sky_side: Vec3,
    /// What the night brightness adds to it on every side.
    pub base: Vec3,
    /// How much of the sky is clouds (0 – 1).
    pub overcast: f32,
    /// The flat ambient light Bevy adds, without lightning.
    pub flat: Vec3,
    /// The night brightness: no surface gets less.
    pub floor: Vec3,
}

/// The sky's brightness by direction as last made: its adding up is too
/// much for every frame.
#[derive(Debug, Clone, Copy)]
struct SkyShape {
    sun: Vec3,
    scale: f32,
}

/// The open sky's light as the grid takes it: its own, its bright side and
/// what the night brightness adds ([`Feed::sky`], [`Feed::sky_side`],
/// [`Feed::base`]). `rgb` is the sky's colour, `open` how much of the light
/// comes through the clouds; `sun` and `moon` the directions to them.
///
/// The night brightness is no light from the sky: a flat one would light the
/// ground under a bridge as well, and what the moon does would drown in the
/// bounces of it. So the rays carry only the night's own light, and the
/// brightness comes on top of it.
pub fn sky_of(
    parts: &ocw_sky::night::SkyParts,
    rgb: Vec3,
    open: f32,
    [sun, moon]: [Vec3; 2],
) -> (Vec3, Vec3, Vec3) {
    let glow = Vec3::from(ocw_sky::night::glow_like(rgb.to_array()));
    let sky = rgb * (parts.sun + parts.moon + parts.stars) + glow * parts.town;
    // Under stars alone no side is brighter.
    let side = if parts.moon > parts.sun && moon.y > 0.0 {
        moon
    } else if parts.sun > parts.stars {
        sun
    } else {
        Vec3::Y
    };
    (sky * open, side, rgb * parts.base * open)
}

/// `feed` as the probes take it, with its directions to the light and to the
/// sky's bright side in the package's metres.
fn lighting(
    feed: &Feed,
    [towards, side]: [Vec3; 2],
    weather: SurfaceWeather,
    shape: &mut Option<SkyShape>,
) -> Lighting {
    // Before the first sky there is none.
    let side = side.try_normalize().unwrap_or(Vec3::Y);
    let cos = SKY_TURN_DEG.to_radians().cos();
    let made = match *shape {
        Some(s) if s.sun.dot(side) >= cos => s,
        _ => {
            let scale = match Sky::clear([1.0; 3], side) {
                Sky::Clear { scale, .. } => scale,
                Sky::Even(_) => 1.0,
            };
            let s = SkyShape { sun: side, scale };
            *shape = Some(s);
            s
        }
    };
    Lighting {
        key: (feed.key.max_element() > 0.0 && towards.y > 0.0).then(|| KeyLight {
            dir: towards,
            white: feed.key.to_array(),
            moon: feed.moon,
        }),
        sky: Sky::Clear {
            mean: feed.sky.to_array(),
            sun: made.sun,
            scale: made.scale,
            overcast: feed.overcast.clamp(0.0, 1.0),
        },
        weather,
        base: feed.base.to_array(),
    }
}

/// What a white surface facing a light of `lux` shines.
pub fn white(lux: f32, rgb: Vec3) -> Vec3 {
    rgb * (lux / PI)
}

/// Where the engine works: a thread, or here.
enum Runner {
    #[cfg(not(target_arch = "wasm32"))]
    Thread {
        orders: std::sync::mpsc::Sender<Order>,
        shown: std::sync::Mutex<std::sync::mpsc::Receiver<Shown>>,
        busy: bool,
    },
    Here {
        engine: Box<Engine>,
        shown: Option<Shown>,
    },
}

impl Runner {
    fn here(size: Size) -> Self {
        Self::Here {
            engine: Box::new(Engine::new(size)),
            shown: None,
        }
    }

    /// `stepped`: the run has a fixed step, every frame waits for its light.
    fn new(size: Size, stepped: bool) -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        if !stepped {
            let (orders, inbox) = std::sync::mpsc::channel::<Order>();
            let (out, shown) = std::sync::mpsc::channel();
            let thread = std::thread::Builder::new()
                .name("light grid".into())
                .spawn(move || {
                    let mut engine = Engine::new(size);
                    // Ends when the switch goes off (the sender is gone).
                    while let Ok(o) = inbox.recv() {
                        if out.send(engine.step(&o)).is_err() {
                            break;
                        }
                    }
                });
            match thread {
                Ok(_) => {
                    return Self::Thread {
                        orders,
                        shown: std::sync::Mutex::new(shown),
                        busy: false,
                    };
                }
                Err(e) => warn!("the light grid has no thread of its own: {e}"),
            }
        }
        let _ = stepped;
        Self::here(size)
    }

    /// What the last order brought, once.
    fn take(&mut self) -> Option<Shown> {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Thread { shown, busy, .. } => {
                let s = shown.get_mut().ok()?.try_recv().ok()?;
                *busy = false;
                Some(s)
            }
            Self::Here { shown, .. } => shown.take(),
        }
    }

    fn idle(&self) -> bool {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Thread { busy, .. } => !busy,
            Self::Here { .. } => true,
        }
    }

    fn threaded(&self) -> bool {
        !matches!(self, Self::Here { .. })
    }

    /// Gives it an order; one at a time.
    fn send(&mut self, o: Order) {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Self::Thread { orders, busy, .. } => *busy = orders.send(o).is_ok(),
            Self::Here { engine, shown } => *shown = Some(engine.step(&o)),
        }
    }
}

/// The package the grid is in.
#[derive(Debug, Clone, PartialEq)]
struct Place {
    scene: u64,
    member: String,
}

/// The light grid's switch and state (main world).
#[derive(Resource)]
pub struct GridLight {
    /// The switch (`light.grid on|off`).
    pub on: bool,
    /// How much of the grid's light counts (0 – 1; `light.grid PERCENT`).
    pub strength: f32,
    /// `light.grid world`: riders, vehicles and other free things keep the
    /// hemisphere light, as before they had this one.
    pub world_only: bool,
    /// Whether the graphics card can (known once there is one).
    supported: Option<bool>,
    runner: Option<Runner>,
    /// Counts the places: the engine starts anew with each.
    scene: u64,
    place: Option<Place>,
    /// 1, going to 0 before another package's grid starts.
    fade: f32,
    look: Option<(Arc<LightLook>, u64)>,
    looked: u32,
    shape: Option<SkyShape>,
    /// What the shaders have.
    shown: Option<Shown>,
    /// A step arrived this frame. Several frames may show the same step.
    advanced: bool,
    /// The start's cover hides the picture ([`GridLight::cover`]).
    covered: bool,
    /// A picture waits for the light ([`GridLight::hurry`]).
    hurried: bool,
    /// This platform, level and world are drawn with the grid.
    wanted: bool,
    /// Seconds since the last order.
    waited: f32,
    /// Bytes written to the texture so far.
    sent: u64,
}

impl Default for GridLight {
    fn default() -> Self {
        Self {
            on: DEFAULT_ON,
            strength: 1.0,
            world_only: false,
            supported: None,
            runner: None,
            scene: 0,
            place: None,
            fade: 1.0,
            look: None,
            looked: 0,
            shape: None,
            shown: None,
            advanced: false,
            covered: false,
            hurried: false,
            wanted: false,
            waited: 0.0,
            sent: 0,
        }
    }
}

impl GridLight {
    /// Work completed since the last frame. With the threaded runner
    /// this is worker time and must not be added to the main thread.
    pub fn completed_step(&self) -> Option<engine::Stats> {
        self.shown
            .as_ref()
            .filter(|_| self.advanced)
            .map(|s| s.stats)
    }

    /// Forgets everything but the switch: the thread ends, the memory is
    /// free.
    fn stop(&mut self) {
        *self = Self {
            on: self.on,
            strength: self.strength,
            world_only: self.world_only,
            supported: self.supported,
            covered: self.covered,
            hurried: self.hurried,
            scene: self.scene,
            sent: self.sent,
            ..Self::default()
        };
    }

    /// How much the grid's light counts now.
    fn weight(&self) -> f32 {
        let mix = self.shown.as_ref().map_or(0.0, |s| s.mix);
        // Softly in and out.
        let soft = |t: f32| t * t * (3.0 - 2.0 * t);
        soft(mix) * soft(self.fade) * self.strength
    }

    /// Whether a picture taken now shows its light in full, round the rider
    /// with all its bounces, or it is not drawn here at all.
    pub fn in_pictures(&self) -> bool {
        !self.wanted || self.fade >= 1.0 && self.shown.as_ref().is_some_and(|s| s.ready)
    }

    /// Whether the start's cover hides the picture: frames may take a little
    /// longer then.
    pub fn cover(&mut self, covered: bool) {
        self.covered = covered;
    }

    /// Whether an automated run's picture waits for the light: it is
    /// measured without regard to the frame rate then.
    pub fn hurry(&mut self, hurried: bool) {
        self.hurried = hurried;
    }

    /// A line about it (`light.grid`).
    pub fn status(&self) -> String {
        let state = format!(
            "light grid {}, {:.0} %{}",
            if self.on { "on" } else { "off" },
            self.strength * 100.0,
            if self.world_only {
                ", without riders and vehicles"
            } else {
                ""
            }
        );
        if self.supported == Some(false) {
            return format!("{state}: not on this graphics card (WebGL 2, or too few textures)");
        }
        let Some(s) = &self.shown else {
            return format!("{state}: nothing shown");
        };
        let t = s.stats;
        format!(
            "{state}: {}, counts {:.0} %, {} of {} squares, {} probes in {:.1} ms{}, {} waiting and {} that can wait, {:.1} MB, {:.1} MB sent",
            if self.in_pictures() {
                "ready"
            } else {
                "filling"
            },
            self.weight() * 100.0,
            t.squares[0],
            t.squares[1],
            t.probes,
            t.ms,
            if self.runner.as_ref().is_some_and(Runner::threaded) {
                " on its thread"
            } else {
                ""
            },
            t.waiting[0],
            t.waiting[1],
            t.bytes as f32 / 1048576.0,
            self.sent as f32 / 1048576.0,
        )
    }
}

/// Where the grid's middle goes (drawn metres): the rider's head, in god
/// mode the unicorn, on a camera's path the camera.
fn middle(view: &RideView) -> Option<[f64; 3]> {
    if let Some(g) = &view.guided_camera {
        return Some(g.eye);
    }
    if let Some(f) = &view.flight {
        return Some(f.pos);
    }
    if let Some(l) = &view.look_around {
        return Some(l.eye);
    }
    let l = view.local()?;
    let p = view.track(l.id).sample(l.state.distance).position;
    Some([p[0], p[1] + EYES_M, p[2]])
}

/// The member of the set the grid at `p` is made from: the one it is in
/// already as far as its tiles go, else the point's own.
fn member(set: &WorldSet, now: Option<&Place>, p: [f64; 2]) -> Option<usize> {
    let there = |i: &usize| {
        let m = &set.members()[*i];
        m.has_tile_at(p) && m.is_resident()
    };
    now.and_then(|n| set.members().iter().position(|m| m.id == n.member))
        .filter(there)
        .or_else(|| set.owner(p).filter(there))
}

/// The resources the driver only looks at.
type Around<'w> = (
    Option<Res<'w, RideView>>,
    Option<Res<'w, PackageWorld>>,
    Option<Res<'w, TileStreamer>>,
    Option<Res<'w, crate::ortho::OrthoSettings>>,
    Option<Res<'w, crate::terrain_shadow::TerrainShadowMap>>,
    Option<Res<'w, crate::late::SceneGeneration>>,
);
type Machine<'w> = (
    Option<Res<'w, RenderDevice>>,
    Option<Res<'w, crate::quality::RenderQuality>>,
    Option<Res<'w, crate::quality::ShadowMapCap>>,
    Option<Res<'w, crate::vr::VrConfig>>,
    Option<Res<'w, bevy::time::TimeUpdateStrategy>>,
);

/// Whether the platform and the quality level draw with the grid.
fn wanted(
    quality: Option<&crate::quality::RenderQuality>,
    phone: Option<&crate::quality::ShadowMapCap>,
    headset: bool,
) -> bool {
    use crate::quality::QualityLevel;
    let level = quality.map_or(QualityLevel::High, |q| q.0.level);
    matches!(level, QualityLevel::Medium | QualityLevel::High)
        && phone.is_none_or(|p| p.0.is_none())
        && !headset
}

/// Takes what the engine made, tells the shaders where it is and gives the
/// next order. After a rebase of the drawn world ([`crate::drawn`]), before
/// the frame goes to the render world.
#[allow(clippy::too_many_arguments)] // a Bevy system
pub(crate) fn drive(
    (view, world, streamer, photo, mountains, generation): Around,
    (device, quality, phone, headset, step): Machine,
    time: Res<Time>,
    feed: Res<Feed>,
    mut grid: ResMut<GridLight>,
    mut uploads: ResMut<gpu::Uploads>,
    globals: Res<WorldGlobals>,
    mut uniform: ResMut<LightGridUniform>,
) {
    let grid = &mut *grid;
    grid.advanced = false;
    if grid.supported.is_none() {
        grid.supported = device.as_deref().map(supported);
    }
    let on = grid.on
        && grid.strength > 0.0
        && grid.supported == Some(true)
        && wanted(quality.as_deref(), phone.as_deref(), headset.is_some());
    let set = world.as_deref().map(|w| &w.set).filter(|_| on);
    grid.wanted = set.is_some();
    let (Some(set), Some(view)) = (set, view.as_deref()) else {
        if grid.runner.is_some() {
            grid.stop();
        }
        uniform.set_if_neq(LightGridUniform::default());
        return;
    };
    let size = Size::HERE;
    let dt = time.delta_secs();
    let stepped = matches!(
        step.as_deref(),
        Some(bevy::time::TimeUpdateStrategy::ManualDuration(_))
    );
    // Another world: at once. Another package: once the light has gone back.
    let scene = crate::late::current(generation.as_deref());
    if grid.place.as_ref().is_some_and(|p| p.scene != scene) {
        grid.place = None;
        grid.shown = None;
        grid.look = None;
    }
    let at = middle(view);
    let there = at.and_then(|p| member(set, grid.place.as_ref(), [p[0], p[2]]));
    let next = there.map(|i| Place {
        scene,
        member: set.members()[i].id.clone(),
    });
    let stays = next.is_none() || next == grid.place;
    if stays {
        grid.fade = (grid.fade + dt / LEAVE_S).min(1.0);
    } else {
        grid.fade = (grid.fade - dt / LEAVE_S).max(0.0);
        if grid.shown.is_none() || grid.weight() <= 0.0 {
            grid.place = next;
            grid.scene += 1;
            grid.shown = None;
            grid.look = None;
            grid.fade = 1.0;
        }
    }
    grid.waited += dt;
    let runner = grid
        .runner
        .get_or_insert_with(|| Runner::new(size, stepped));
    let take = |runner: &mut Runner, uploads: &mut gpu::Uploads| {
        let mut s = runner.take()?;
        // Of the place before: its texels must not reach the card after the
        // new place's.
        uploads.0.append(&mut s.patches);
        (s.scene == grid.scene).then_some(s)
    };
    let mut new = take(runner, &mut uploads);
    let i = there.filter(|&i| {
        grid.place
            .as_ref()
            .is_some_and(|p| p.member == set.members()[i].id)
    });
    if let (Some(i), Some(at)) = (i, at)
        && runner.idle()
        && (!runner.threaded() || grid.waited >= ORDER_S * 0.9)
        && let Some(pkg) = set.members()[i].package()
    {
        let m = &set.members()[i];
        grid.looked = grid.looked.wrapping_add(1);
        if grid.look.is_none() || grid.looked.is_multiple_of(LOOK_EVERY) {
            let mut look = streamer
                .as_deref()
                .and_then(|s| s.looks.get(i))
                .map(|l| l.light())
                .unwrap_or_default();
            look.photo = photo.as_deref().is_some_and(|p| p.enabled);
            if grid.look.as_ref().is_none_or(|l| *l.0 != look) {
                let n = grid.look.as_ref().map_or(0, |l| l.1 + 1);
                grid.look = Some((Arc::new(look), n));
            }
        }
        if let Some((look, version)) = grid.look.clone() {
            let q = m.frame.invert([at[0], at[2]]);
            let back = m.frame.inverse();
            let towards = [feed.towards, feed.sky_side].map(|d| {
                let t = back.turn([f64::from(d.x), f64::from(d.z)]);
                Vec3::new(t[0] as f32, d.y, t[1] as f32)
            });
            let mut feed = *feed;
            // The mountains beyond the map: the sun reaches nothing here.
            if let Some(s) = mountains.as_deref() {
                feed.key *= s.sun_around([at[0], at[2]], at[1] as f32);
            }
            let weather = SurfaceWeather {
                wet: globals.weather.x,
                snow: globals.weather.z,
                ramp: Ramp {
                    a: globals.season[0].x,
                    b: globals.season[0].y,
                },
            };
            let ready = grid.shown.as_ref().is_some_and(|s| s.ready);
            let seen = grid.shown.as_ref().is_some_and(|s| s.mix > 0.0);
            let ms = match (runner.threaded(), ready) {
                // (As long as a slow frame of software drawing.)
                (true, false) if grid.covered || grid.hurried || !seen => {
                    (dt * 900.0).clamp(FILL_MS, 10.0 * FILL_MS)
                }
                (true, _) => (grid.waited * 1000.0 * THREAD_SHARE).min(THREAD_MS),
                (false, false) if grid.hurried => FILL_MS,
                (false, _) if grid.covered => BROWSER_COVER_MS,
                (false, true) => BROWSER_MS,
                // (A tenth of a slow frame: software drawing gets there
                // too.)
                (false, false) => BROWSER_FILL_MS.max(dt * 100.0).min(FILL_MS),
            };
            runner.send(Order {
                pkg: pkg.clone(),
                look,
                look_version: version,
                scene: grid.scene,
                at: [q[0], at[1], q[1]],
                light: lighting(&feed, towards, weather, &mut grid.shape),
                dt: std::mem::take(&mut grid.waited),
                budget: if stepped {
                    Budget::Probes(STEPPED_PROBES)
                } else {
                    Budget::Time(Duration::from_secs_f32(ms / 1000.0))
                },
            });
            if !runner.threaded() {
                new = take(runner, &mut uploads);
            }
        }
    }
    if let Some(mut s) = new {
        s.patches = Vec::new();
        grid.shown = Some(s);
        grid.advanced = true;
    }
    grid.sent += uploads.bytes() as u64;
    let weight = grid.weight();
    let shown_in = grid
        .place
        .as_ref()
        .and_then(|p| set.members().iter().find(|m| m.id == p.member));
    let u = match (&grid.shown, shown_in) {
        (Some(s), Some(m)) if weight > 0.0 => {
            LightGridUniform::new(s, &size, &m.frame.inverse(), &feed, weight)
        }
        _ => LightGridUniform::default(),
    };
    uniform.set_if_neq(u);
}

/// After [`crate::world_globals`], before the materials.
pub struct LightGridPlugin;

impl Plugin for LightGridPlugin {
    fn build(&self, app: &mut App) {
        use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
        bevy::shader::load_shader_library!(app, "light_grid.wesl");
        app.init_resource::<GridLight>()
            .init_resource::<gpu::Uploads>()
            .init_resource::<Feed>()
            .init_resource::<LightGridUniform>()
            .init_resource::<WorldGlobals>()
            .add_systems(PostUpdate, drive);
        gpu::build(app);
        app.console_command(ConsoleCommand::new(
            Permission::User,
            clap::Command::new("light.grid")
                .about("The indirect light from the probes around the rider (spec 4.6.6: under bridges, in tunnels' mouths, gorges, narrow streets, forests): on, off, how much of it counts in percent, or world (not on riders, vehicles and the like), for comparisons; without arguments: what it does now")
                .arg(clap::Arg::new("state").value_parser(parse_state)),
            |world, m| {
                let mut grid = world.resource_mut::<GridLight>();
                match m.get_one::<Set>("state") {
                    Some(Set::On(on)) => (grid.on, grid.world_only) = (*on, false),
                    Some(Set::World) => (grid.on, grid.world_only) = (true, true),
                    Some(Set::Percent(p)) => {
                        grid.on = *p > 0.0;
                        grid.strength = if *p > 0.0 { p / 100.0 } else { 1.0 };
                    }
                    None => {}
                }
                Ok(grid.status())
            },
        ));
    }
}

/// `light.grid`'s argument.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Set {
    On(bool),
    World,
    Percent(f32),
}

fn parse_state(s: &str) -> Result<Set, String> {
    match s {
        "on" => Ok(Set::On(true)),
        "off" => Ok(Set::On(false)),
        "world" => Ok(Set::World),
        _ => s
            .trim_end_matches('%')
            .parse::<f32>()
            .ok()
            .filter(|p| (0.0..=100.0).contains(p))
            .map(Set::Percent)
            .ok_or_else(|| "on, off, world or 0 – 100".to_owned()),
    }
}

#[cfg(test)]
#[path = "light_grid/tests.rs"]
mod tests;
