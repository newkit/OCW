//! The pre-tonemap capture (spec 11.4 *HDR capture*, realism plan C1b):
//! `shot.hdr PATH` saves the follow camera's picture as the tonemapper gets
//! it – linear 16-bit floats, before colour grading, tonemapping and the
//! HUD – as `PATH.ocwhdr`, and the normal screenshot of the **same frame**
//! next to it as `PATH.png`. Grades and tonemappers are then compared
//! offline (`scripts/hdr_shot.py`), without rendering again.
//!
//! **The same frame.** One entity carries both requests: Bevy's
//! [`Screenshot`] and [`HdrRequest`]. Bevy takes a new screenshot entity in
//! the first extraction after it was spawned, and [`extract_requests`] takes
//! what was [`Added`] since the last one: the same extraction, hence the
//! same render frame, also with pipelined rendering. Within that frame
//! [`copy_hdr`] runs right before the tonemapping pass, and the screenshot is
//! what that pass (then the HUD) drew. When one half is missing (Bevy
//! dropped the screenshot, the camera did not draw, another size) nothing is
//! written.
//!
//! **No cost without a request.** [`copy_hdr`] and [`map_copies`] do not run
//! (`run_if`), no texture or buffer exists; the buffer lives for the one
//! capture.
//!
//! **Pixels that are no light.** A pixel that is not a number or infinite is
//! a fault of a material, and one of them spoils every mean, blur or fit
//! over the picture. The files are written all the same (to look at), but
//! the capture logs an error with their count and place ([`not_finite`]),
//! the header has them, and `drive.sh` fails the run.
//!
//! An effect that runs between the main passes and the tonemapper (bloom,
//! auto exposure) has to order itself before [`HdrCopySet`], or the capture
//! misses it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use bevy::camera::{Exposure, Hdr, RenderTarget};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping, tonemapping};
use bevy::core_pipeline::{Core3d, Core3dSystems};
use bevy::prelude::*;
use bevy::render::camera::ExtractedCamera;
use bevy::render::render_resource::{
    Buffer, BufferDescriptor, BufferUsages, Extent3d, MapMode, TexelCopyBufferInfo,
    TexelCopyBufferLayout, TextureFormat,
};
use bevy::render::renderer::{RenderAdapterInfo, RenderContext, RenderDevice, ViewQuery};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::render::view::{ColorGrading, ColorGradingSection, ExtractedView, ViewTarget};
use bevy::render::{Extract, ExtractSchedule, Render, RenderApp, RenderSystems};
use clap::{Arg, Command};
use serde_json::{Value, json};

use crate::camera::FollowCamera;
use crate::console::{ConsoleAppExt, ConsoleCommand, Permission};
use crate::stamp::{ShotMeta, write_shot};

/// The file's extension.
pub const EXTENSION: &str = "ocwhdr";
/// The first bytes of a capture.
pub const MAGIC: &[u8; 8] = b"OCWHDR1\n";
/// The pixels start at a multiple of this.
const ALIGN: usize = 64;
/// Bytes of a pixel: four 16-bit floats.
const PIXEL: usize = 8;
/// App frames until a capture that did not come back counts as lost.
const LOST_AFTER_FRAMES: u32 = 900;

/// The capture of the follow camera's HDR view.
pub struct HdrShotPlugin;

/// The copy in Bevy's [`Core3d`] schedule, right before the tonemapper.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct HdrCopySet;

impl Plugin for HdrShotPlugin {
    fn build(&self, app: &mut App) {
        let (tx, rx) = channel();
        app.init_resource::<HdrShots>()
            .insert_resource(FromRender(Mutex::new(rx)))
            .add_systems(
                PostUpdate,
                finish_shots.run_if(|s: Res<HdrShots>| !s.pending.is_empty()),
            )
            .console_command(ConsoleCommand::new(
                Permission::User,
                Command::new("shot.hdr")
                    .about("Save the follow camera's picture before grading and tonemapping (linear 16-bit floats, without the HUD) as PATH.ocwhdr and the normal screenshot of the same frame as PATH.png (`hud off` first to compare them; scripts/hdr_shot.py reads both). HDR views only: desktop with the atmosphere sky")
                    .arg(Arg::new("path").required(true)),
                |world, m| {
                    let path = m.get_one::<String>("path").expect("required");
                    let (hdr, picture) = shot_paths(path)?;
                    request(world, &hdr, &picture)?;
                    Ok(format!(
                        "saving the HDR view to {} and its screenshot to {}",
                        hdr.display(),
                        picture.display()
                    ))
                },
            ));
        let Some(render_app) = app.get_sub_app_mut(RenderApp) else {
            return;
        };
        let asked = |jobs: Res<HdrJobs>| !jobs.0.is_empty();
        render_app
            .insert_resource(ToMain(tx))
            .init_resource::<HdrJobs>()
            .add_systems(ExtractSchedule, extract_requests)
            .add_systems(
                Core3d,
                copy_hdr
                    .in_set(HdrCopySet)
                    .in_set(Core3dSystems::PostProcess)
                    .before(tonemapping)
                    .run_if(asked),
            )
            .add_systems(
                Render,
                map_copies.in_set(RenderSystems::Cleanup).run_if(asked),
            );
    }
}

/// On the [`Screenshot`]'s entity: the camera whose HDR view belongs to it.
#[derive(Component, Debug, Clone, Copy)]
struct HdrRequest {
    camera: Entity,
}

/// What the renderer used for the captured frame.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewFacts {
    pub size: UVec2,
    pub ev100: f32,
    /// What the shaders multiplied the scene's light with; already in the
    /// captured values.
    pub exposure: f32,
    pub tonemapping: Tonemapping,
    pub dither: bool,
    pub grading: ColorGrading,
    pub msaa: u32,
}

/// A captured view: RGBA half floats (little endian), rows top-down without
/// padding.
#[derive(Debug, Clone, PartialEq)]
pub struct HdrFrame {
    pub facts: ViewFacts,
    pub data: Vec<u8>,
}

// ---------------------------------------------------------------- file ----

/// `v` as the shortest decimal that reads back as the same `f32` (0.2, not
/// 0.20000000298).
fn num(v: f32) -> Value {
    v.to_string()
        .parse::<f64>()
        .ok()
        .and_then(serde_json::Number::from_f64)
        .map_or(Value::Null, Value::Number)
}

fn section(s: &ColorGradingSection) -> Value {
    json!({
        "saturation": num(s.saturation),
        "contrast": num(s.contrast),
        "gamma": num(s.gamma),
        "gain": num(s.gain),
        "lift": num(s.lift),
    })
}

/// How many places of bad pixels the error and the header name.
const PLACES: usize = 8;

/// The pixels of a capture whose light is not a number or infinite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotFinite {
    pub nan: usize,
    pub infinite: usize,
    /// The corners of the rectangle they lie in (pixels from the top left,
    /// both inside).
    pub min: UVec2,
    pub max: UVec2,
    /// The first few, row by row.
    pub first: Vec<UVec2>,
}

/// Looks for them in RGBA half floats `width` pixels wide (alpha is no
/// light); `None`: all fine.
pub fn not_finite(data: &[u8], width: u32) -> Option<NotFinite> {
    let mut found: Option<NotFinite> = None;
    for (i, px) in data.as_chunks::<PIXEL>().0.iter().enumerate() {
        // A half float's exponent all ones: infinite, or NaN with any bit
        // of the fraction set.
        let magnitude = |c: usize| u16::from_le_bytes([px[2 * c], px[2 * c + 1]]) & 0x7fff;
        let worst = magnitude(0).max(magnitude(1)).max(magnitude(2));
        if worst < 0x7c00 {
            continue;
        }
        let i = i as u32;
        let at = UVec2::new(i % width, i / width);
        let f = found.get_or_insert_with(|| NotFinite {
            nan: 0,
            infinite: 0,
            min: at,
            max: at,
            first: Vec::new(),
        });
        if worst > 0x7c00 {
            f.nan += 1;
        } else {
            f.infinite += 1;
        }
        f.min = f.min.min(at);
        f.max = f.max.max(at);
        if f.first.len() < PLACES {
            f.first.push(at);
        }
    }
    found
}

impl std::fmt::Display for NotFinite {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let n = self.nan + self.infinite;
        write!(
            f,
            "{n} pixels are not finite ({} NaN, {} infinite), from {},{} to {},{}:",
            self.nan, self.infinite, self.min.x, self.min.y, self.max.x, self.max.y
        )?;
        for p in &self.first {
            write!(f, " {},{}", p.x, p.y)?;
        }
        f.write_str(if n > self.first.len() { " …" } else { "" })
    }
}

/// The commit in a build label (`Open Cycling World 0.2.16-ab12cd3 …`).
fn commit_of(software: &str) -> Option<&str> {
    let id = software.split_whitespace().find(|w| {
        w.starts_with(|c: char| c.is_ascii_digit()) && w.contains('.') && w.contains('-')
    })?;
    id.split_once('-').map(|(_, commit)| commit)
}

/// What else the header says: when, which build and GPU, whether the HUD is
/// in the screenshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub meta: ShotMeta,
    /// The graphics adapter and its API (`… (Vulkan)`); rounding differs
    /// between GPUs.
    pub gpu: Option<String>,
    pub hud: bool,
}

/// The header of a capture (spec 11.4 *HDR capture* lists the fields).
pub fn header(f: &ViewFacts, about: &About, picture: &str) -> Value {
    let meta = &about.meta;
    let g = &f.grading.global;
    json!({
        "format": "ocw-hdr",
        "version": 1,
        "width": f.size.x,
        "height": f.size.y,
        "channels": "RGBA",
        "type": "float16le",
        "rows": "top-down",
        "colour_space": {
            "primaries": "Rec.709",
            "white": "D65",
            "transfer": "linear",
        },
        // The values are scene light × multiplier (multiplier =
        // 1 / (1.2 · 2^ev100)): another EV100 is a factor on them.
        "exposure": {
            "ev100": num(f.ev100),
            "multiplier": num(f.exposure),
            "applied": true,
        },
        "tonemapping": format!("{:?}", f.tonemapping),
        "deband_dither": f.dither,
        // Not applied to the values.
        "color_grading": {
            "global": {
                "exposure": num(g.exposure),
                "temperature": num(g.temperature),
                "tint": num(g.tint),
                "hue": num(g.hue),
                "post_saturation": num(g.post_saturation),
                "midtones_range": [num(g.midtones_range.start), num(g.midtones_range.end)],
            },
            "shadows": section(&f.grading.shadows),
            "midtones": section(&f.grading.midtones),
            "highlights": section(&f.grading.highlights),
        },
        "msaa": f.msaa,
        "software": meta.software,
        "commit": commit_of(&meta.software),
        "time": meta.time.iso_local(),
        "gpu": about.gpu,
        // The normal screenshot of the same frame, next to this file.
        "picture": { "file": picture, "hud": about.hud },
    })
}

/// The file: [`MAGIC`], the header's length (u32 LE), the header (JSON,
/// padded with spaces so the pixels start at a multiple of 64), the pixels.
pub fn encode(header: &Value, data: &[u8]) -> Result<Vec<u8>, String> {
    let (w, h) = size_of(header)?;
    if data.len() != w * h * PIXEL {
        return Err(format!("{} bytes for {w}x{h} pixels", data.len()));
    }
    let mut text = header.to_string().into_bytes();
    let start = MAGIC.len() + 4;
    text.resize((start + text.len()).next_multiple_of(ALIGN) - start, b' ');
    let mut out = Vec::with_capacity(start + text.len() + data.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(&text);
    out.extend_from_slice(data);
    Ok(out)
}

/// Header and pixels of a capture's bytes.
pub fn decode(bytes: &[u8]) -> Result<(Value, &[u8]), String> {
    let rest = bytes
        .strip_prefix(MAGIC.as_slice())
        .ok_or("not an OCW HDR capture")?;
    let (len, rest) = rest.split_first_chunk::<4>().ok_or("cut off")?;
    let (text, data) = rest
        .split_at_checked(u32::from_le_bytes(*len) as usize)
        .ok_or("cut off")?;
    let header: Value = serde_json::from_slice(text).map_err(|e| format!("header: {e}"))?;
    let (w, h) = size_of(&header)?;
    if data.len() != w * h * PIXEL {
        return Err(format!("{} bytes for {w}x{h} pixels", data.len()));
    }
    Ok((header, data))
}

fn size_of(header: &Value) -> Result<(usize, usize), String> {
    let side = |k: &str| header[k].as_u64().map(|v| v as usize);
    side("width")
        .zip(side("height"))
        .ok_or_else(|| "no size in the header".into())
}

/// The capture and the picture of `path`: `x` or `x.ocwhdr` → `x.ocwhdr`
/// and `x.png`; another extension is refused.
pub fn shot_paths(path: &str) -> Result<(PathBuf, PathBuf), String> {
    let p = Path::new(path);
    if p.file_name().is_none() {
        return Err(format!("not a file name: {path}"));
    }
    match p.extension().and_then(|e| e.to_str()) {
        Some(e) if e.eq_ignore_ascii_case(EXTENSION) => Ok((p.into(), p.with_extension("png"))),
        Some(e) if ["exr", "hdr", "png", "jpg", "jpeg"].contains(&&*e.to_ascii_lowercase()) => Err(
            format!("the capture is an .{EXTENSION} file (the picture goes next to it as .png)"),
        ),
        _ => Ok((
            format!("{path}.{EXTENSION}").into(),
            format!("{path}.png").into(),
        )),
    }
}

// ---------------------------------------------------------- main world ----

/// The captures under way.
#[derive(Resource, Default)]
struct HdrShots {
    pending: HashMap<Entity, Pending>,
}

struct Pending {
    hdr_path: PathBuf,
    picture_path: PathBuf,
    about: About,
    image: Option<Image>,
    frame: Option<HdrFrame>,
    age: u32,
}

/// A capture ended: both files are written, or none and why.
#[derive(Event, Debug, Clone, PartialEq, Eq)]
pub struct HdrShotDone {
    pub path: PathBuf,
    pub result: Result<(), String>,
}

type Rendered = (Entity, Result<HdrFrame, String>);

#[derive(Resource)]
struct FromRender(Mutex<Receiver<Rendered>>);

/// Asks for a capture of the next frame: the follow camera's HDR view to
/// `hdr_path` and the normal screenshot to `picture_path`. An error when
/// there is no HDR view to capture; then nothing is written.
pub fn request(world: &mut World, hdr_path: &Path, picture_path: &Path) -> Result<Entity, String> {
    if world.contains_resource::<crate::stamp::ShotSink>() {
        return Err("the HDR capture needs the desktop app (it writes files)".into());
    }
    if world.contains_resource::<crate::vr::VrConfig>() {
        return Err("no HDR capture in VR (it takes the follow camera's window)".into());
    }
    if !world.contains_resource::<HdrShots>() {
        return Err("this app has no HDR capture".into());
    }
    let mut cameras =
        world.query_filtered::<(Entity, &Camera, &RenderTarget, Has<Hdr>), With<FollowCamera>>();
    let (camera, target) = match cameras.iter(world).find(|(_, c, ..)| c.is_active) {
        None => return Err("no follow camera is drawing".into()),
        Some((_, c, ..)) if c.viewport.is_some() => {
            return Err("the follow camera draws only a part of the window".into());
        }
        Some((.., false)) => {
            return Err("this view is not HDR (simple sky, or a GPU without the atmosphere such as WebGL 2): its colours are tonemapped inside the mesh shaders, there is nothing to capture before. No file written; `sky.mode atmosphere` gives an HDR view where the GPU can".into());
        }
        Some((e, _, target, true)) => (e, target.clone()),
    };
    let pending = Pending {
        hdr_path: hdr_path.into(),
        picture_path: picture_path.into(),
        about: About {
            meta: ShotMeta::of(world),
            gpu: world
                .get_resource::<RenderAdapterInfo>()
                .map(|i| format!("{} ({:?})", i.name, i.backend)),
            hud: world
                .get_resource::<crate::hud::ShowHud>()
                .is_some_and(|h| h.0),
        },
        image: None,
        frame: None,
        age: 0,
    };
    let e = world
        .spawn((Screenshot(target), HdrRequest { camera }))
        .observe(
            |shot: On<ScreenshotCaptured>, mut shots: ResMut<HdrShots>| {
                if let Some(p) = shots.pending.get_mut(&shot.entity) {
                    p.image = Some(shot.image.clone());
                }
            },
        )
        .id();
    world.resource_mut::<HdrShots>().pending.insert(e, pending);
    Ok(e)
}

/// Writes the captures whose two halves are there; gives up on lost ones.
fn finish_shots(
    mut commands: Commands,
    mut shots: ResMut<HdrShots>,
    from_render: Res<FromRender>,
    alive: Query<(), With<HdrRequest>>,
) {
    let mut ended: Vec<(Entity, Result<(), String>)> = Vec::new();
    for (e, result) in from_render
        .0
        .lock()
        .expect("the sender never panics")
        .try_iter()
    {
        match (shots.pending.get_mut(&e), result) {
            (Some(p), Ok(frame)) => p.frame = Some(frame),
            (Some(_), Err(why)) => ended.push((e, Err(why))),
            (None, _) => {}
        }
    }
    for (e, p) in &mut shots.pending {
        p.age += 1;
        if let (Some(image), Some(frame)) = (&p.image, &p.frame) {
            ended.push((*e, write_pair(p, image, frame)));
        } else if p.image.is_none() && !alive.contains(*e) {
            ended.push((
                *e,
                Err("another screenshot or video took this frame's picture".into()),
            ));
        } else if p.age > LOST_AFTER_FRAMES {
            ended.push((*e, Err("the renderer did not deliver the frame".into())));
        }
    }
    for (e, result) in ended {
        let Some(p) = shots.pending.remove(&e) else {
            continue;
        };
        match &result {
            Ok(()) => info!(
                "HDR capture saved to {} (its screenshot: {})",
                p.hdr_path.display(),
                p.picture_path.display()
            ),
            Err(why) => error!("HDR capture failed, nothing written: {why}"),
        }
        commands.trigger(HdrShotDone {
            path: p.hdr_path,
            result,
        });
    }
}

/// Writes both files, or none. Bad pixels ([`not_finite`]) are an error in
/// the log and a field of the header.
fn write_pair(p: &Pending, image: &Image, frame: &HdrFrame) -> Result<(), String> {
    if image.size() != frame.facts.size {
        return Err(format!(
            "the screenshot is {}, the HDR view {}",
            image.size(),
            frame.facts.size
        ));
    }
    let picture = p
        .picture_path
        .file_name()
        .map_or(String::new(), |n| n.to_string_lossy().into_owned());
    let mut head = header(&frame.facts, &p.about, &picture);
    if let Some(bad) = not_finite(&frame.data, frame.facts.size.x) {
        // (`drive.sh` looks for these words.)
        error!("HDR capture {}: {bad}", p.hdr_path.display());
        head["not_finite"] = json!({
            "nan": bad.nan,
            "infinite": bad.infinite,
            "min": bad.min.to_array(),
            "max": bad.max.to_array(),
        });
    }
    let bytes = encode(&head, &frame.data)?;
    let part = p.hdr_path.with_extension(format!("{EXTENSION}.part"));
    let written = std::fs::write(&part, bytes)
        .map_err(|e| format!("{}: {e}", part.display()))
        .and_then(|()| write_shot(image, &p.picture_path, &p.about.meta))
        .and_then(|()| {
            std::fs::rename(&part, &p.hdr_path)
                .map_err(|e| format!("{}: {e}", p.hdr_path.display()))
        });
    if written.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    written
}

// -------------------------------------------------------- render world ----

#[derive(Resource)]
struct ToMain(Sender<Rendered>);

/// The captures of this render frame.
#[derive(Resource, Default)]
struct HdrJobs(Vec<Job>);

struct Job {
    shot: Entity,
    camera: Entity,
    ev100: f32,
    /// The copy, or why there is none.
    copy: Result<Copied, String>,
}

struct Copied {
    buffer: Buffer,
    row_bytes: usize,
    facts: ViewFacts,
}

fn extract_requests(
    mut jobs: ResMut<HdrJobs>,
    asked: Extract<Query<(Entity, &HdrRequest), Added<HdrRequest>>>,
    exposures: Extract<Query<&Exposure>>,
) {
    for (shot, r) in &asked {
        jobs.0.push(Job {
            shot,
            camera: r.camera,
            ev100: exposures.get(r.camera).copied().unwrap_or_default().ev100,
            copy: Err("the camera did not draw this frame".into()),
        });
    }
}

type HdrView = (
    &'static ExtractedView,
    &'static ExtractedCamera,
    &'static ViewTarget,
    Option<&'static Tonemapping>,
    Option<&'static DebandDither>,
);

/// Copies the view's main texture – what the tonemapper reads next – into a
/// buffer the CPU can map.
fn copy_hdr(view: ViewQuery<HdrView>, mut jobs: ResMut<HdrJobs>, mut ctx: RenderContext) {
    let (view, camera, target, tonemapping, dither) = view.into_inner();
    let entity = view.retained_view_entity.main_entity.id();
    for job in jobs.0.iter_mut().filter(|j| j.camera == entity) {
        let format = target.main_texture_format();
        if !camera.hdr || format != TextureFormat::Rgba16Float {
            job.copy = Err(format!("the view is not HDR ({format:?})"));
            continue;
        }
        let texture = target.main_texture();
        let size = UVec2::new(texture.width(), texture.height());
        let row_bytes = RenderDevice::align_copy_bytes_per_row(size.x as usize * PIXEL);
        let buffer = ctx.render_device().create_buffer(&BufferDescriptor {
            label: Some("hdr-shot"),
            size: (row_bytes * size.y as usize) as u64,
            usage: BufferUsages::MAP_READ | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        ctx.command_encoder().copy_texture_to_buffer(
            texture.as_image_copy(),
            TexelCopyBufferInfo {
                buffer: &buffer,
                layout: TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes as u32),
                    rows_per_image: None,
                },
            },
            Extent3d {
                width: size.x,
                height: size.y,
                depth_or_array_layers: 1,
            },
        );
        job.copy = Ok(Copied {
            buffer,
            row_bytes,
            facts: ViewFacts {
                size,
                ev100: job.ev100,
                exposure: camera.exposure,
                tonemapping: tonemapping.copied().unwrap_or(Tonemapping::None),
                dither: dither == Some(&DebandDither::Enabled),
                grading: view.color_grading.clone(),
                msaa: target
                    .sampled_main_texture()
                    .map_or(1, |t| t.sample_count()),
            },
        });
    }
}

/// After the frame's commands went to the GPU: maps the copies and sends
/// them to the main world.
fn map_copies(mut jobs: ResMut<HdrJobs>, to_main: Res<ToMain>) {
    for job in jobs.0.drain(..) {
        let (shot, tx) = (job.shot, to_main.0.clone());
        let Copied {
            buffer,
            row_bytes,
            facts,
        } = match job.copy {
            Ok(c) => c,
            Err(why) => {
                let _ = tx.send((shot, Err(why)));
                continue;
            }
        };
        let mapped = buffer.clone();
        buffer.slice(..).map_async(MapMode::Read, move |result| {
            let frame = match result {
                Ok(()) => mapped
                    .slice(..)
                    .get_mapped_range()
                    .map(|bytes| HdrFrame {
                        data: unpad(&bytes, facts.size.x as usize * PIXEL, row_bytes),
                        facts,
                    })
                    .map_err(|e| format!("reading the GPU buffer: {e}")),
                Err(e) => Err(format!("mapping the GPU buffer: {e}")),
            };
            mapped.unmap();
            let _ = tx.send((shot, frame));
        });
    }
}

/// The rows of `padded` (each `stride` long) without their padding.
fn unpad(padded: &[u8], row: usize, stride: usize) -> Vec<u8> {
    padded
        .chunks(stride)
        .flat_map(|r| &r[..row])
        .copied()
        .collect()
}

#[cfg(test)]
#[path = "hdr_shot/tests.rs"]
mod tests;
