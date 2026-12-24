//! The rider's portrait (spec 9.2.1 *Rendering details*, P1): one
//! deterministic scene used by the portrait worker (`ocw-portrait`), both
//! apps (`portrait` console command, `ocw-desktop --portrait`) and the
//! tests – the rider standing at ease at the idle pose's time 0 (never
//! animated), framed on the **head and shoulders** (the jersey's collar
//! and colours show) from a fixed three-quarter view from the front left,
//! under a fixed key, fill and rim light, against a **transparent**
//! background (the page puts its light or dark backdrop behind it), at
//! [`PORTRAIT_SIZE`] px; no bike, no unicorn, no world. The look is the
//! whole character and the worn kit (the helmet taken off with
//! `helmet-off`, Q3).
//!
//! [`Portraits`] takes requests and hands back the RGBA pixels: the
//! camera renders into an image on its own render layer
//! ([`PORTRAIT_LAYER`]) and the image is read back until two readings in a
//! row are equal (the first frames may still wait for meshes and
//! pipelines). [`downscale`], [`encode_png`] and [`differs`] (the golden
//! images' tolerance) are pure.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use bevy::camera::visibility::RenderLayers;
use bevy::camera::{ClearColorConfig, RenderTarget};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use ocw_core::RiderLook;

use crate::gear::GearMaterial;
use crate::thumbs::head_centre;

/// The portrait's render layer (no other camera sees it).
pub const PORTRAIT_LAYER: usize = 14;
/// The rendered size (px, square; `ocw_account_api::portrait::SIZES[0]`).
pub const PORTRAIT_SIZE: u32 = 512;
/// The camera's vertical field of view (rad): a portrait lens.
pub const FOV_Y: f32 = 0.42;
/// Half the height the picture shows of a rider of the default height
/// (m): the crown with a helmet or a bun down to the upper chest.
pub const SHOT_HALF: f32 = 0.28;
/// How far below the head's middle the picture's middle is (m, default
/// height): between the chin and the shoulders.
pub const BELOW_HEAD: f32 = 0.08;
/// The view's turn from straight ahead towards the rider's left (rad): a
/// three-quarter view from the front left.
pub const VIEW_ANGLE: f32 = 0.55;
/// The view's rise (the camera a little above the eyes).
pub const VIEW_UP: f32 = 0.06;
/// Frames before the first reading, between readings, and the most a
/// portrait may take before its last reading is taken as it is.
pub const FIRST_READ: u32 = 12;
pub const READ_EVERY: u32 = 6;
pub const MAX_FRAMES: u32 = 900;

/// Where the portrait's rider stands (far from any world and from the
/// thumbnails' spots).
const SPOT: Vec3 = Vec3::new(-6000.0, -3000.0, 0.0);

/// The camera of the portrait of a rider `scale` times the default height
/// standing at ease with `hunch` (the age's, `Age::idle_hunch`), the feet
/// at the origin, facing −Z: (eye, target).
pub fn portrait_framing(scale: f32, hunch: f32) -> (Vec3, Vec3) {
    let half = (FOV_Y * 0.5).tan();
    // From the rider's front (−Z), turned towards its left (−X).
    let dir = Vec3::new(-VIEW_ANGLE.sin(), VIEW_UP, -VIEW_ANGLE.cos()).normalize();
    let target = head_centre(scale, hunch) - Vec3::Y * BELOW_HEAD * scale;
    (target + dir * (SHOT_HALF * scale / half), target)
}

/// The shoulders (left, right) of the rider of [`portrait_framing`],
/// the feet at the origin: where the upper arms hang from.
pub fn shoulders(scale: f32, hunch: f32) -> [Vec3; 2] {
    let rig = ocw_assets::shipped::rider_rig();
    let p = ocw_assets::pose::idle_aged(&rig, 0.0, hunch);
    let torso = p.pelvis.1 * p.torso;
    let origin = p.pelvis.0 + p.pelvis.1 * rig.torso;
    rig.shoulders
        .map(|s| (origin + torso * s + Vec3::Y * (rig.leg() - rig.cleat.y)) * scale)
}

/// A point's place in the portrait (−1 … 1 both ways, +y up) seen by the
/// camera at `eye` looking at `target`.
pub fn project(eye: Vec3, target: Vec3, p: Vec3) -> Vec2 {
    let f = (target - eye).normalize();
    let r = f.cross(Vec3::Y).normalize();
    let u = r.cross(f);
    let d = p - eye;
    let t = (FOV_Y * 0.5).tan() * d.dot(f);
    Vec2::new(d.dot(r) / t, d.dot(u) / t)
}

/// A portrait to render.
#[derive(Debug, Clone, PartialEq)]
pub struct PortraitRequest {
    /// The caller's id (handed back with the pixels).
    pub id: u64,
    pub look: RiderLook,
    /// The worn kit's rider variants (`ocw_assets::rider::VARIANTS`;
    /// `helmet-off` for the bare head).
    pub kit: Vec<String>,
}

/// A rendered portrait: [`PORTRAIT_SIZE`]² RGBA pixels (straight alpha,
/// sRGB), rows from the top.
#[derive(Debug, Clone, PartialEq)]
pub struct PortraitPixels {
    pub id: u64,
    pub rgba: Vec<u8>,
    /// Frames it took (pipelines, readings).
    pub frames: u32,
}

/// Readings of the image (job serial, RGBA) from the screenshot observer.
type Readings = Arc<Mutex<Vec<(u64, Vec<u8>)>>>;

/// A portrait being rendered.
struct Job {
    req: PortraitRequest,
    image: Handle<Image>,
    ents: Vec<Entity>,
    frame: u32,
    /// The reading asked for and not back yet.
    asked: bool,
    last: Option<Vec<u8>>,
    /// No pipeline was waiting when the last reading and the one asked
    /// for now were asked for.
    last_ready: bool,
    asked_ready: bool,
    /// Bumped per job: a late reading of an earlier job is ignored.
    serial: u64,
}

/// The portraits: requests in, pixels out (one at a time).
#[derive(Resource, Default)]
pub struct Portraits {
    queue: VecDeque<PortraitRequest>,
    job: Option<Job>,
    done: Vec<PortraitPixels>,
    serial: u64,
    readings: Readings,
    meshes: HashMap<usize, crate::workshop::NodeMeshes>,
    materials: HashMap<Vec<u32>, Handle<GearMaterial>>,
    lights: Option<Entity>,
}

impl Portraits {
    /// Queues a portrait.
    pub fn request(&mut self, r: PortraitRequest) {
        self.queue.push_back(r);
    }

    /// The portraits rendered since the last call.
    pub fn take_done(&mut self) -> Vec<PortraitPixels> {
        std::mem::take(&mut self.done)
    }

    /// Requests waiting or under way.
    pub fn pending(&self) -> usize {
        self.queue.len() + usize::from(self.job.is_some())
    }
}

/// Renders the [`Portraits`].
pub struct PortraitPlugin;

impl Plugin for PortraitPlugin {
    fn build(&self, app: &mut App) {
        let waiting = PipelinesWaiting::default();
        // The render world counts the pipelines still being compiled: a
        // material whose pipeline is not ready yet (the glasses' on a
        // fast GPU, measured 2026-12-01) is missing from two equal
        // readings in a row, so a reading counts only when none waits.
        if let Some(render) = app.get_sub_app_mut(bevy::render::RenderApp) {
            render.insert_resource(waiting.clone()).add_systems(
                bevy::render::Render,
                count_waiting.in_set(bevy::render::RenderSystems::Cleanup),
            );
        } else {
            waiting.0.store(0, Ordering::Relaxed);
        }
        app.init_resource::<Portraits>()
            .insert_resource(waiting)
            .add_systems(PostUpdate, render_portraits);
    }
}

/// The render world's pipelines still waiting to be compiled (shared with
/// the main world; `usize::MAX` until the first count).
#[derive(Resource, Clone)]
pub struct PipelinesWaiting(pub Arc<AtomicUsize>);

impl Default for PipelinesWaiting {
    fn default() -> Self {
        Self(Arc::new(AtomicUsize::new(usize::MAX)))
    }
}

fn count_waiting(
    cache: Option<Res<bevy::render::render_resource::PipelineCache>>,
    waiting: Res<PipelinesWaiting>,
) {
    let n = cache.map_or(0, |c| c.waiting_pipelines().count());
    waiting.0.store(n, Ordering::Relaxed);
}

fn layer() -> RenderLayers {
    RenderLayers::layer(PORTRAIT_LAYER)
}

/// What a reading means for the job (pure): keep it as the last, or the
/// portrait is done – two equal readings in a row with the rider in it,
/// asked for while no pipeline was waiting (`ready`), or the time is up.
pub fn reading_done(last: Option<&[u8]>, now: &[u8], ready: bool, frame: u32) -> bool {
    (ready && last == Some(now) && coverage(now) > 0.0) || frame >= MAX_FRAMES
}

/// The share of pixels that are not fully transparent.
pub fn coverage(rgba: &[u8]) -> f32 {
    let n = rgba.len() / 4;
    if n == 0 {
        return 0.0;
    }
    rgba.as_chunks::<4>().0.iter().filter(|p| p[3] > 0).count() as f32 / n as f32
}

fn render_portraits(world: &mut World) {
    let has_renderer = world.contains_resource::<Assets<Mesh>>()
        && world.contains_resource::<Assets<GearMaterial>>()
        && world.contains_resource::<Assets<Image>>();
    if !has_renderer {
        return;
    }
    let none_waiting = world
        .get_resource::<PipelinesWaiting>()
        .is_none_or(|w| w.0.load(Ordering::Relaxed) == 0);
    let mut p = world.resource_mut::<Portraits>();
    let readings: Vec<(u64, Vec<u8>)> =
        std::mem::take(&mut *p.readings.lock().unwrap_or_else(|e| e.into_inner()));
    let mut finished = None;
    let mut read = None;
    if let Some(job) = p.job.as_mut() {
        job.frame += 1;
        for (serial, rgba) in readings {
            if serial != job.serial || !job.asked {
                continue;
            }
            job.asked = false;
            let ready = job.last_ready && job.asked_ready;
            if reading_done(job.last.as_deref(), &rgba, ready, job.frame) {
                finished = Some(PortraitPixels {
                    id: job.req.id,
                    rgba,
                    frames: job.frame,
                });
            } else {
                job.last = Some(rgba);
                job.last_ready = job.asked_ready;
            }
        }
        if finished.is_none()
            && !job.asked
            && job.frame >= FIRST_READ
            && (job.frame - FIRST_READ).is_multiple_of(READ_EVERY)
        {
            job.asked = true;
            job.asked_ready = none_waiting;
            read = Some((job.image.clone(), job.serial));
        }
    }
    if let Some(done) = finished {
        let job = p.job.take().expect("a job");
        p.done.push(done);
        for e in job.ents {
            if let Ok(e) = world.get_entity_mut(e) {
                e.despawn();
            }
        }
    }
    if let Some((image, serial)) = read {
        let sink = world.resource::<Portraits>().readings.clone();
        world
            .spawn(Screenshot::image(image))
            .observe(
                move |ev: On<ScreenshotCaptured>| match ev.image.clone().try_into_dynamic() {
                    Ok(img) => {
                        let mut rgba = img.to_rgba8().into_raw();
                        straight_alpha(&mut rgba);
                        sink.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push((serial, rgba));
                    }
                    Err(e) => error!("portrait: cannot read the image back: {e}"),
                },
            );
    }
    let start = {
        let mut p = world.resource_mut::<Portraits>();
        if p.job.is_none() {
            p.queue.pop_front()
        } else {
            None
        }
    };
    if let Some(req) = start {
        start_job(world, req);
    }
}

fn start_job(world: &mut World, req: PortraitRequest) {
    let image = world
        .resource_mut::<Assets<Image>>()
        .add(Image::new_target_texture(
            PORTRAIT_SIZE,
            PORTRAIT_SIZE,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
    let c = req.look.character.validated();
    let scale = c.scale();
    let hunch = c.age.idle_hunch();
    let rig = ocw_assets::shipped::rider_rig();
    let pose = ocw_assets::pose::idle_aged(&rig, 0.0, hunch);
    world.resource_scope(|world, mut p: Mut<Portraits>| {
        world.resource_scope(|world, mut meshes: Mut<Assets<Mesh>>| {
            world.resource_scope(|world, mut materials: Mut<Assets<GearMaterial>>| {
                let mut queue = bevy::ecs::world::CommandQueue::default();
                let mut commands = Commands::new(&mut queue, world);
                if p.lights.is_none() {
                    p.lights = Some(spawn_lights(&mut commands));
                }
                let Portraits {
                    meshes: mesh_cache,
                    materials: mat_cache,
                    ..
                } = &mut *p;
                let (root, _) = crate::workshop::spawn_rider_model(
                    &mut commands,
                    &req.look,
                    // No name on the newk.it kit in the portrait (the
                    // request carries only the look; 8E).
                    "",
                    &portrait_kit(&req.kit),
                    layer(),
                    scale,
                    Some(&pose),
                    crate::gear::LensTint::Level(crate::workshop::ROOM_TINT),
                    &mut meshes,
                    mesh_cache,
                    &mut materials,
                    mat_cache,
                );
                let sole = rig.leg() - rig.cleat.y;
                commands
                    .entity(root)
                    .insert(Transform::from_translation(SPOT + Vec3::Y * sole * scale));
                let (eye, target) = portrait_framing(scale, hunch);
                let camera = commands
                    .spawn((
                        Camera3d::default(),
                        Camera {
                            order: -40,
                            clear_color: ClearColorConfig::Custom(Color::NONE),
                            ..default()
                        },
                        RenderTarget::Image(image.clone().into()),
                        Projection::Perspective(PerspectiveProjection {
                            fov: FOV_Y,
                            near: 0.02,
                            ..default()
                        }),
                        Transform::from_translation(SPOT + eye).looking_at(SPOT + target, Vec3::Y),
                        AmbientLight {
                            color: Color::WHITE,
                            brightness: 260.0,
                            ..default()
                        },
                        bevy::camera::Exposure { ev100: 7.5 },
                        layer(),
                    ))
                    .id();
                p.serial += 1;
                p.job = Some(Job {
                    req,
                    image: image.clone(),
                    ents: vec![camera, root],
                    frame: 0,
                    asked: false,
                    last: None,
                    last_ready: false,
                    asked_ready: false,
                    serial: p.serial,
                });
                queue.apply(world);
            });
        });
    });
}

/// The fixed key, fill and rim light (on the portrait's layer only; the
/// directions are the same wherever the rider stands).
fn spawn_lights(commands: &mut Commands) -> Entity {
    let light = |lux: f32, colour: Color, from: Vec3| {
        (
            DirectionalLight {
                illuminance: lux,
                shadow_maps_enabled: false,
                color: colour,
                ..default()
            },
            Transform::from_translation(from).looking_at(Vec3::ZERO, Vec3::Y),
            layer(),
        )
    };
    // Key: high from the front left (the camera's side).
    let key = commands
        .spawn(light(1200.0, Color::WHITE, Vec3::new(-1.0, 1.3, -1.0)))
        .id();
    // Fill: low from the front right, cooler.
    commands.spawn((
        light(
            420.0,
            Color::srgb(0.9, 0.94, 1.0),
            Vec3::new(1.0, 0.3, -0.7),
        ),
        ChildOf(key),
    ));
    // Rim: from behind, above (an edge on the hair and the shoulders).
    commands.spawn((
        light(
            900.0,
            Color::srgb(1.0, 0.97, 0.92),
            Vec3::new(0.5, 0.9, 1.0),
        ),
        ChildOf(key),
    ));
    key
}

/// The kit as the portrait draws it: the helmet taken off (`helmet-off`,
/// the account's default, Q3 (c)) keeps a worn cap and the glasses
/// ("glasses and cap stay as worn") – `ocw_assets::rider::HELMET_HIDDEN`;
/// the workshop's `helmet-off` (4N Q28) takes the cap off too.
pub fn portrait_kit(kit: &[String]) -> Vec<String> {
    kit.iter()
        .map(|k| {
            if k == ocw_assets::rider::HELMET_OFF {
                ocw_assets::rider::HELMET_HIDDEN.to_string()
            } else {
                k.clone()
            }
        })
        .collect()
}

/// Undoes the blending with the transparent background (the edges come
/// back premultiplied: colour × coverage): straight alpha for PNG.
pub fn straight_alpha(rgba: &mut [u8]) {
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        if a == 0 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
        } else if a < 255 {
            for c in &mut p[..3] {
                *c = ((u32::from(*c) * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

/// Scales `rgba` (`size`² px) down by `factor` with a box filter weighted
/// by alpha (a transparent pixel adds no colour to an edge).
pub fn downscale(rgba: &[u8], size: u32, factor: u32) -> Vec<u8> {
    let (size, f) = (size as usize, factor.max(1) as usize);
    let out = size / f;
    let mut v = vec![0u8; out * out * 4];
    for oy in 0..out {
        for ox in 0..out {
            let (mut r, mut g, mut b, mut a) = (0u64, 0u64, 0u64, 0u64);
            for y in oy * f..(oy + 1) * f {
                for x in ox * f..(ox + 1) * f {
                    let p = &rgba[(y * size + x) * 4..][..4];
                    let pa = u64::from(p[3]);
                    r += u64::from(p[0]) * pa;
                    g += u64::from(p[1]) * pa;
                    b += u64::from(p[2]) * pa;
                    a += pa;
                }
            }
            let o = &mut v[(oy * out + ox) * 4..][..4];
            let n = (f * f) as u64;
            let avg = |c: u64| (c + a / 2).checked_div(a).unwrap_or(0) as u8;
            o[0] = avg(r);
            o[1] = avg(g);
            o[2] = avg(b);
            o[3] = ((a + n / 2) / n) as u8;
        }
    }
    v
}

/// The three sizes of a portrait (512, 128, 64) from the rendered pixels.
pub fn sizes(rgba512: &[u8]) -> [Vec<u8>; 3] {
    let s128 = downscale(rgba512, PORTRAIT_SIZE, 4);
    let s64 = downscale(&s128, PORTRAIT_SIZE / 4, 2);
    [rgba512.to_vec(), s128, s64]
}

/// RGBA (straight alpha) as a PNG file.
pub fn encode_png(rgba: &[u8], size: u32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new_with_quality(
        &mut out,
        image::codecs::png::CompressionType::Best,
        image::codecs::png::FilterType::Adaptive,
    )
    .write_image(rgba, size, size, image::ExtendedColorType::Rgba8)
    .map_err(|e| e.to_string())?;
    Ok(out)
}

/// A PNG file as RGBA (straight alpha) and its size (the golden images).
pub fn decode_png(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let img = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Ok((img.into_raw(), w, h))
}

/// The golden images' tolerance (spec 9.2.1 P1): lavapipe and GPUs differ
/// a little, so a rendering passes when at most this share of pixels
/// differs by more than [`GOLDEN_LEVEL`] in any channel.
pub const GOLDEN_SHARE: f32 = 0.02;
pub const GOLDEN_LEVEL: u8 = 8;

/// The share of pixels whose any channel (alpha included) differs by more
/// than `level`; 1.0 for images of different sizes.
pub fn differs(a: &[u8], b: &[u8], level: u8) -> f32 {
    if a.len() != b.len() || !a.len().is_multiple_of(4) {
        return 1.0;
    }
    let n = a.len() / 4;
    if n == 0 {
        return 0.0;
    }
    let bad = a
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.as_chunks::<4>().0)
        .filter(|(p, q)| p.iter().zip(q.iter()).any(|(x, y)| x.abs_diff(*y) > level))
        .count();
    bad as f32 / n as f32
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_core::character::{Age, HEIGHT_RANGE_CM};

    fn inside(eye: Vec3, target: Vec3, p: Vec3, margin: f32) -> bool {
        let q = project(eye, target, p);
        q.x.abs() <= 1.0 - margin && q.y.abs() <= 1.0 - margin
    }

    /// Head and shoulders inside the square for the smallest and the
    /// tallest rider, the hunched ages, a bun and a helmet.
    #[test]
    fn head_and_shoulders_fill_the_square() {
        let default = f32::from(ocw_core::character::DEFAULT_HEIGHT_CM);
        for h in [HEIGHT_RANGE_CM.0, 178, HEIGHT_RANGE_CM.1] {
            let scale = f32::from(h) / default;
            for age in [Age::default(), Age::Sixties, Age::Seventies] {
                let hunch = age.idle_hunch();
                let (eye, target) = portrait_framing(scale, hunch);
                let head = head_centre(scale, hunch);
                // The crown under a helmet, a bun behind (the rider faces
                // −Z), the chin.
                let helmet = head + Vec3::Y * 0.17 * scale;
                let bun = head + Vec3::new(0.0, 0.05, 0.13) * scale;
                let chin = head - Vec3::Y * 0.1 * scale;
                for (what, p) in [("helmet", helmet), ("bun", bun), ("chin", chin)] {
                    let q = project(eye, target, p);
                    assert!(
                        inside(eye, target, p, 0.04),
                        "{what} at {h} cm, {age:?}: {q}"
                    );
                }
                // The head in the upper half, the shoulders in the lower,
                // both shoulders (with the arm's width) in the picture.
                let hq = project(eye, target, head);
                assert!(hq.y > 0.1, "head {hq} at {h} cm");
                for s in shoulders(scale, hunch) {
                    let q = project(eye, target, s);
                    assert!(q.y < 0.0 && q.y > -0.9, "shoulder {q} at {h} cm");
                    let out = s + Vec3::X * s.x.signum() * 0.05 * scale;
                    let oq = project(eye, target, out);
                    assert!(
                        inside(eye, target, out, 0.0),
                        "shoulder's edge {oq} at {h} cm"
                    );
                }
                // The head fills a good part of the picture: chin to crown
                // more than a quarter of its height.
                let span = project(eye, target, head + Vec3::Y * 0.1 * scale).y
                    - project(eye, target, chin).y;
                assert!(span > 0.55, "head {span} of 2 at {h} cm");
            }
        }
    }

    /// From the front left: the rider's left shoulder is nearer the
    /// camera than its right, the face turned to the camera.
    #[test]
    fn a_three_quarter_view_from_the_front_left() {
        let (eye, target) = portrait_framing(1.0, 0.0);
        assert!(eye.z < target.z, "in front (the rider faces −Z)");
        assert!(eye.x < target.x, "on the rider's left (−X)");
        assert!(eye.y > target.y, "a little above");
        let [l, r] = shoulders(1.0, 0.0);
        assert!(l.x < r.x, "left is −X");
        assert!(eye.distance(l) < eye.distance(r));
        // Pure and the same every time.
        assert_eq!(portrait_framing(1.0, 0.0), (eye, target));
    }

    #[test]
    fn downscaling_averages_and_keeps_edges_clean() {
        // 4 × 4: the left half opaque red, the right half transparent.
        let mut rgba = Vec::new();
        for _ in 0..4 {
            for x in 0..4 {
                rgba.extend_from_slice(if x < 2 {
                    &[200, 0, 0, 255]
                } else {
                    &[0, 0, 0, 0]
                });
            }
        }
        let half = downscale(&rgba, 4, 2);
        assert_eq!(&half[..4], &[200, 0, 0, 255]);
        assert_eq!(&half[4..8], &[0, 0, 0, 0]);
        // By 4: one pixel, red at half coverage (no dark fringe).
        assert_eq!(downscale(&rgba, 4, 4), vec![200, 0, 0, 128]);
        // A checkerboard of black and white averages to grey.
        let mut cb = Vec::new();
        for y in 0..2 {
            for x in 0..2 {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                cb.extend_from_slice(&[v, v, v, 255]);
            }
        }
        assert_eq!(downscale(&cb, 2, 2), vec![128, 128, 128, 255]);
        // The three sizes.
        let big = vec![7u8; (PORTRAIT_SIZE * PORTRAIT_SIZE * 4) as usize];
        let [a, b, c] = sizes(&big);
        assert_eq!(
            (a.len(), b.len(), c.len()),
            (512 * 512 * 4, 128 * 128 * 4, 64 * 64 * 4)
        );
        assert!(c.iter().all(|v| *v == 7));
    }

    #[test]
    fn straight_alpha_undoes_the_blend() {
        let mut p = vec![100, 50, 0, 128, 9, 9, 9, 0, 10, 20, 30, 255];
        straight_alpha(&mut p);
        assert_eq!(p, vec![199, 100, 0, 128, 0, 0, 0, 0, 10, 20, 30, 255]);
    }

    #[test]
    fn png_round_trip_and_the_tolerance() {
        let mut rgba = Vec::new();
        for i in 0..64u32 * 64 {
            rgba.extend_from_slice(&[(i % 251) as u8, (i % 13) as u8, 40, (i % 256) as u8]);
        }
        let png = encode_png(&rgba, 64).unwrap();
        assert_eq!(ocw_account_api_png_size(&png), (64, 64));
        assert_eq!(encode_png(&rgba, 64).unwrap(), png, "deterministic");
        let (back, w, h) = decode_png(&png).unwrap();
        assert_eq!((w, h), (64, 64));
        assert_eq!(back, rgba);
        // The tolerance: small noise passes, a changed area does not.
        let mut noisy = rgba.clone();
        for v in noisy.iter_mut().step_by(7) {
            *v = v.saturating_add(5);
        }
        assert_eq!(differs(&rgba, &noisy, GOLDEN_LEVEL), 0.0);
        let mut moved = rgba.clone();
        for v in moved[..64 * 4 * 3].iter_mut() {
            *v = v.wrapping_add(100);
        }
        let d = differs(&rgba, &moved, GOLDEN_LEVEL);
        assert!(d > GOLDEN_SHARE && d <= 3.0 / 64.0 + 1e-6, "{d}");
        assert_eq!(differs(&rgba, &rgba[4..], 8), 1.0);
    }

    /// The PNG's size from its header (as the accounts service checks it).
    fn ocw_account_api_png_size(png: &[u8]) -> (u32, u32) {
        let be = |i: usize| u32::from_be_bytes([png[i], png[i + 1], png[i + 2], png[i + 3]]);
        assert_eq!(&png[12..16], b"IHDR");
        (be(16), be(20))
    }

    /// The bare head keeps a worn cap (Q3: "glasses and cap stay as
    /// worn").
    #[test]
    fn the_helmet_off_keeps_the_cap() {
        let kit = vec!["cap-cotton".to_string(), "helmet-off".to_string()];
        let drawn = portrait_kit(&kit);
        assert_eq!(drawn, vec!["cap-cotton", "helmet-hidden"]);
        let look = RiderLook::default();
        let hidden = crate::riders::hidden_rider_nodes(Some(&look), &drawn);
        assert!(!hidden.contains(&ocw_assets::pose::nodes::CAP));
        assert!(
            crate::riders::hidden_rider_nodes(Some(&look), &kit)
                .contains(&ocw_assets::pose::nodes::CAP)
        );
    }

    #[test]
    fn readings_settle() {
        let a = vec![0, 0, 0, 255, 0, 0, 0, 0];
        let empty = vec![0u8; 8];
        assert!(!reading_done(None, &a, true, 20));
        assert!(reading_done(Some(&a), &a, true, 26));
        // A pipeline still compiling: not yet, however stable.
        assert!(!reading_done(Some(&a), &a, false, 26));
        // An empty picture twice is not done (the meshes are not in yet).
        assert!(!reading_done(Some(&empty), &empty, true, 26));
        assert!(reading_done(Some(&empty), &empty, false, MAX_FRAMES));
        assert_eq!(coverage(&a), 0.5);
    }
}
