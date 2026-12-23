//! The HDR capture against a real renderer (spec 11.4 *HDR capture*): needs
//! a GPU or a software Vulkan driver, so it is ignored by default and runs
//! with `make test-hdr-shot`, which then compares the first capture with
//! its screenshot through the offline emulator (`scripts/hdr_shot.py`).

use std::path::PathBuf;

use bevy::app::PluginsState;
use bevy::camera::{Hdr, RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::window::ExitCondition;
use half::f16;
use ocw_render::camera::FollowCamera;
use ocw_render::hdr_shot::{HdrShotDone, HdrShotPlugin, decode, request};

/// Not a multiple of 32 pixels: the GPU's rows are padded.
const SIZE: UVec2 = UVec2::new(500, 360);
const COLUMNS: usize = 10;
const ROWS: usize = 6;

#[derive(Resource, Default)]
struct Ended(Vec<(PathBuf, Result<(), String>)>);

/// The patches' materials with their radiance at frame 0.
#[derive(Resource)]
struct Patches(Vec<(Handle<StandardMaterial>, Vec3)>);

/// The frame's factor on every patch (0: they stand still).
#[derive(Resource, Default)]
struct Flicker {
    on: bool,
    frame: u32,
}

impl Flicker {
    fn factor(&self) -> f32 {
        if self.on {
            1.0 + 0.08 * (self.frame % 12) as f32
        } else {
            1.0
        }
    }
}

/// Radiance from 1/500 to 30, in many hues.
fn radiance(i: usize) -> Vec3 {
    let level = 0.002 * 15000f32.powf(i as f32 / (COLUMNS * ROWS - 1) as f32);
    let hue = i as f32 * 0.7;
    level * (Vec3::ONE + 0.9 * Vec3::new(hue.sin(), (hue + 2.1).sin(), (hue + 4.2).sin()))
}

fn app(tonemapping: Tonemapping, dither: DebandDither) -> App {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>(),
    )
    .add_plugins(HdrShotPlugin)
    .init_resource::<Ended>()
    .init_resource::<Flicker>()
    .add_observer(|done: On<HdrShotDone>, mut ended: ResMut<Ended>| {
        ended.0.push((done.path.clone(), done.result.clone()));
    })
    .add_systems(
        Startup,
        move |mut commands: Commands,
              mut images: ResMut<Assets<Image>>,
              mut meshes: ResMut<Assets<Mesh>>,
              mut materials: ResMut<Assets<StandardMaterial>>| {
            let target = images.add(Image::new_target_texture(
                SIZE.x,
                SIZE.y,
                TextureFormat::Rgba8UnormSrgb,
                None,
            ));
            commands.spawn((
                Camera3d::default(),
                Hdr,
                tonemapping,
                dither,
                RenderTarget::Image(target.into()),
                Projection::Orthographic(OrthographicProjection {
                    scaling_mode: ScalingMode::Fixed {
                        width: COLUMNS as f32,
                        height: ROWS as f32,
                    },
                    ..OrthographicProjection::default_3d()
                }),
                Transform::from_xyz(COLUMNS as f32 / 2.0, -(ROWS as f32) / 2.0, 5.0),
                FollowCamera,
            ));
            let quad = meshes.add(Rectangle::new(1.0, 1.0));
            let mut patches = Vec::new();
            for i in 0..COLUMNS * ROWS {
                let material = materials.add(unlit(radiance(i)));
                commands.spawn((
                    Mesh3d(quad.clone()),
                    MeshMaterial3d(material.clone()),
                    Transform::from_xyz(
                        (i % COLUMNS) as f32 + 0.5,
                        -((i / COLUMNS) as f32) - 0.5,
                        0.0,
                    ),
                ));
                patches.push((material, radiance(i)));
            }
            commands.insert_resource(Patches(patches));
        },
    )
    .add_systems(
        Update,
        |mut flicker: ResMut<Flicker>,
         patches: Res<Patches>,
         mut materials: ResMut<Assets<StandardMaterial>>| {
            if !flicker.on {
                return;
            }
            flicker.frame += 1;
            let f = flicker.factor();
            for (h, v) in &patches.0 {
                let _ = materials.insert(h.id(), unlit(*v * f));
            }
        },
    );
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    // The pipelines compile in the background.
    for _ in 0..100 {
        step(&mut app);
    }
    app
}

fn unlit(v: Vec3) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::linear_rgb(v.x, v.y, v.z),
        unlit: true,
        ..default()
    }
}

fn step(app: &mut App) {
    app.update();
    std::thread::sleep(std::time::Duration::from_millis(10));
}

/// Runs until `n` captures ended.
fn wait(app: &mut App, n: usize) -> Vec<(PathBuf, Result<(), String>)> {
    for _ in 0..500 {
        step(app);
        if app.world().resource::<Ended>().0.len() >= n {
            return std::mem::take(&mut app.world_mut().resource_mut::<Ended>().0);
        }
    }
    panic!("the captures did not end");
}

fn out_dir() -> PathBuf {
    let d = std::env::var_os("OCW_HDR_OUT").map_or_else(
        || std::env::temp_dir().join(format!("ocw-hdr-gpu-{}", std::process::id())),
        PathBuf::from,
    );
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The capture's RGB values, row by row.
fn hdr_values(path: &PathBuf) -> Vec<Vec3> {
    let bytes = std::fs::read(path).unwrap();
    let (h, data) = decode(&bytes).unwrap();
    assert_eq!(h["width"], SIZE.x);
    assert_eq!(h["height"], SIZE.y);
    data.chunks(8)
        .map(|p| {
            let v = |i: usize| f16::from_le_bytes([p[2 * i], p[2 * i + 1]]).to_f32();
            Vec3::new(v(0), v(1), v(2))
        })
        .collect()
}

/// Every patch's middle against its known radiance: one f16 step.
fn assert_radiance(values: &[Vec3], factor: f32) {
    for i in 0..COLUMNS * ROWS {
        let x = (i % COLUMNS * 2 + 1) * SIZE.x as usize / (2 * COLUMNS);
        let y = (i / COLUMNS * 2 + 1) * SIZE.y as usize / (2 * ROWS);
        let got = values[y * SIZE.x as usize + x];
        let want = radiance(i) * factor;
        for (g, w) in got.to_array().into_iter().zip(want.to_array()) {
            assert!(
                (g - w).abs() <= w / 1024.0 + 6e-8,
                "patch {i}: {got} instead of {want}"
            );
        }
    }
}

/// A synthetic scene of known radiance round-trips through the renderer and
/// the file; its screenshot is written for the emulator's comparison
/// (TonyMcMapface with dithering: the ride camera's settings).
#[test]
#[ignore = "needs a GPU or a software Vulkan driver (make test-hdr-shot)"]
fn known_radiance_round_trips() {
    let d = out_dir();
    let mut app = app(Tonemapping::TonyMcMapface, DebandDither::Enabled);
    let hdr = d.join("synthetic.ocwhdr");
    request(app.world_mut(), &hdr, &d.join("synthetic.png")).unwrap();
    assert_eq!(wait(&mut app, 1), [(hdr.clone(), Ok(()))]);
    assert_radiance(&hdr_values(&hdr), 1.0);
}

/// The two files show the same frame, with pipelined rendering and a scene
/// that changes every frame (8 % per frame: a neighbouring frame would
/// differ by several grey levels). With the linear tonemapper and no
/// dithering the screenshot is just the capture, clipped and sRGB-encoded.
#[test]
#[ignore = "needs a GPU or a software Vulkan driver (make test-hdr-shot)"]
fn capture_and_screenshot_are_the_same_frame() {
    let d = out_dir();
    let mut app = app(Tonemapping::Linear, DebandDither::Disabled);
    app.world_mut().resource_mut::<Flicker>().on = true;
    for n in 0..7 {
        for _ in 0..n {
            step(&mut app);
        }
        let hdr = d.join(format!("moving-{n}.ocwhdr"));
        let png = d.join(format!("moving-{n}.png"));
        request(app.world_mut(), &hdr, &png).unwrap();
        // The next update advances the scene, then the frame is extracted.
        let mut next = Flicker {
            on: true,
            ..*app.world().resource::<Flicker>()
        };
        next.frame += 1;
        assert_eq!(wait(&mut app, 1), [(hdr.clone(), Ok(()))]);
        let values = hdr_values(&hdr);
        assert_radiance(&values, next.factor());

        let picture = image::open(&png).unwrap().to_rgb8();
        let mut worst = 0;
        for (p, v) in picture.pixels().zip(&values) {
            let want = Color::linear_rgb(v.x.min(1.0), v.y.min(1.0), v.z.min(1.0))
                .to_srgba()
                .to_u8_array_no_alpha();
            for (a, b) in p.0.into_iter().zip(want) {
                worst = worst.max(a.abs_diff(b));
            }
        }
        assert!(worst <= 1, "capture {n}: {worst}/255 apart");
    }
}

/// Two captures of one frame: Bevy takes one screenshot per window and
/// frame, so one pair is written and the other ends with an error.
#[test]
#[ignore = "needs a GPU or a software Vulkan driver (make test-hdr-shot)"]
fn a_second_capture_of_the_frame_fails_cleanly() {
    let d = out_dir();
    let mut app = app(Tonemapping::TonyMcMapface, DebandDither::Enabled);
    for n in ["two-a", "two-b"] {
        let _ = std::fs::remove_file(d.join(format!("{n}.ocwhdr")));
        let (hdr, png) = (d.join(format!("{n}.ocwhdr")), d.join(format!("{n}.png")));
        request(app.world_mut(), &hdr, &png).unwrap();
    }
    let ended = wait(&mut app, 2);
    assert_eq!(ended.iter().filter(|(_, r)| r.is_ok()).count(), 1);
    for (path, r) in ended {
        assert_eq!(path.exists(), r.is_ok(), "{r:?}");
    }
}
