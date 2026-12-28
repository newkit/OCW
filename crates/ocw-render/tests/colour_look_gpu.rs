//! The colour look against a real renderer (spec 11.4.5 *Looks in the
//! app*): needs a GPU or a software Vulkan driver, so it is ignored by
//! default and runs with `make test-hdr-shot`.
//!
//! Three cameras draw the same chart: the ride's (HDR, the tonemapping
//! pass), a ride camera without HDR (WebGL 2: the tonemapper runs in the
//! mesh shader) and one like the workshop's.

use std::sync::{Arc, Mutex};

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::camera::{Hdr, RenderTarget, ScalingMode};
use bevy::image::ImageSampler;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::ExitCondition;
use half::f16;
use ocw_render::camera::FollowCamera;
use ocw_render::colour::{ColourLook, ColourPlugin, Table};
use ocw_render::console::ConsoleCorePlugin;

const W: u32 = 256;
const H: u32 = 192;

#[derive(Resource)]
struct Targets([Handle<Image>; 3]);

/// Hue across, 2^-10 to 2^5 down, in bands from grey to nearly pure.
fn chart() -> Image {
    let mut data = Vec::new();
    for y in 0..H {
        let level = 2f32.powf(-10.0 + 15.0 * y as f32 / (H - 1) as f32);
        let depth = [0.0, 0.3, 0.6, 0.9][(y / 4 % 4) as usize];
        for x in 0..W {
            let hue = x as f32 / W as f32 * std::f32::consts::TAU;
            for shift in [0.0, 2.0944, 4.1888] {
                let v = level * (1.0 + depth * (hue + shift).cos());
                data.extend(f16::from_f32(v).to_le_bytes());
            }
            data.extend(f16::ONE.to_le_bytes());
        }
    }
    let mut image = Image::new(
        Extent3d {
            width: W,
            height: H,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba16Float,
        RenderAssetUsages::default(),
    );
    image.sampler = ImageSampler::nearest();
    image
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(4.0, 3.0))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(images.add(chart())),
            unlit: true,
            ..default()
        })),
    ));
    let targets = [0, 1, 2].map(|i| {
        let t = images.add(Image::new_target_texture(
            W,
            H,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let mut c = commands.spawn((
            Camera3d::default(),
            Camera {
                order: i,
                ..default()
            },
            RenderTarget::Image(t.clone().into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed {
                    width: 4.0,
                    height: 3.0,
                },
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(0.0, 0.0, 5.0),
            Msaa::Off,
        ));
        match i {
            0 => c.insert((Hdr, FollowCamera)),
            1 => c.insert(FollowCamera),
            _ => c.insert(Hdr),
        };
        t
    });
    commands.insert_resource(Targets(targets));
}

fn app() -> App {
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
    .add_plugins((ConsoleCorePlugin, ColourPlugin))
    .add_systems(Startup, setup);
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    app
}

fn step(app: &mut App, n: usize) {
    for _ in 0..n {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

type Shots = Arc<Mutex<Vec<(usize, Vec<u8>)>>>;

/// The three cameras' pictures, once their pipelines are there.
fn pictures(app: &mut App) -> [Vec<u8>; 3] {
    step(app, 80);
    let shots = Shots::default();
    for (i, t) in app
        .world()
        .resource::<Targets>()
        .0
        .clone()
        .into_iter()
        .enumerate()
    {
        let shots = shots.clone();
        app.world_mut()
            .spawn(Screenshot::image(t))
            .observe(move |shot: On<ScreenshotCaptured>| {
                let data = shot.image.data.clone().unwrap();
                shots.lock().unwrap().push((i, data));
            });
    }
    for _ in 0..300 {
        step(app, 1);
        if shots.lock().unwrap().len() == 3 {
            break;
        }
    }
    let mut v = std::mem::take(&mut *shots.lock().unwrap());
    v.sort_by_key(|(i, _)| *i);
    let v: Vec<Vec<u8>> = v.into_iter().map(|(_, d)| d).collect();
    v.try_into().expect("three pictures")
}

/// The largest and the mean difference of two pictures.
fn apart(a: &[u8], b: &[u8]) -> (u8, f32) {
    assert_eq!(a.len(), b.len());
    let d = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y));
    (
        d.clone().max().unwrap(),
        d.map(f32::from).sum::<f32>() / a.len() as f32,
    )
}

/// A look far from today's: warm, with more contrast.
fn look() -> Table {
    let mut t = Vec::new();
    let v = |i: usize| {
        if i == 0 {
            0.0
        } else {
            0.18 * 2f32.powf(-11.0 + 23.0 * i as f32 / 63.0)
        }
    };
    for b in 0..64 {
        for g in 0..64 {
            for r in 0..64 {
                let f = |x: f32| x.powf(1.3) / (x.powf(1.3) + 0.4);
                t.push([f(1.3 * v(r)), f(v(g)), f(0.6 * v(b))]);
            }
        }
    }
    Table::new(t).unwrap()
}

fn set(app: &mut App, f: impl FnOnce(&mut ColourLook)) {
    f(&mut app.world_mut().resource_mut::<ColourLook>());
}

#[test]
#[ignore = "needs a GPU or a software Vulkan driver (make test-hdr-shot)"]
fn the_table_reaches_the_ride_views_and_leaves_the_workshop_alone() {
    let mut app = app();
    set(&mut app, ColourLook::clear_table);
    let today = pictures(&mut app);
    assert!(today[0].iter().any(|v| *v > 200), "the chart is there");
    // The pass and the mesh shader make the same picture (their dither
    // aside).
    let (_, mean) = apart(&today[0], &today[1]);
    assert!(mean < 0.6, "today: HDR against the mesh shader {mean}");

    // Strength 0: today's pictures to the bit, on every camera.
    set(&mut app, |l| l.set_table("test", look(), 0.0));
    assert!(pictures(&mut app) == today, "strength 0 is today's picture");

    // The table: both ride views change alike, the workshop's not a bit.
    set(&mut app, |l| assert!(l.set_strength(1.0)));
    let full = pictures(&mut app);
    for i in [0, 1] {
        let (_, mean) = apart(&full[i], &today[i]);
        assert!(mean > 8.0, "camera {i} shows the table ({mean})");
    }
    assert!(full[2] == today[2], "the workshop keeps its picture");
    let (_, mean) = apart(&full[0], &full[1]);
    assert!(mean < 0.6, "the table: HDR against the mesh shader {mean}");

    // Another strength is drawn at once: the table is written anew under
    // the camera, in between and back.
    set(&mut app, |l| assert!(l.set_strength(0.5)));
    let half = pictures(&mut app);
    for i in [0, 1] {
        let (a, b) = (apart(&half[i], &today[i]).1, apart(&half[i], &full[i]).1);
        assert!(a > 3.0 && b > 3.0, "camera {i}: half way ({a}, {b})");
    }
    set(&mut app, |l| assert!(l.set_strength(1.0)));
    assert!(pictures(&mut app) == full);
    // A hair above 0 no step shows against the plain tonemapper.
    set(&mut app, |l| assert!(l.set_strength(0.001)));
    let near = pictures(&mut app);
    let (max, mean) = apart(&near[0], &today[0]);
    assert!(mean < 0.3 && max <= 4, "0 to 0.1 %: {max}, {mean}");

    set(&mut app, ColourLook::clear_table);
    assert!(pictures(&mut app) == today, "off is today's picture");

    // "Vivid color mode": 100 % changes both ride views alike, 0 % is the
    // picture before to the bit, whatever was between.
    set(&mut app, |l| l.set_vivid(1.0));
    let vivid = pictures(&mut app);
    for i in [0, 1] {
        assert!(apart(&vivid[i], &today[i]).1 > 2.0, "camera {i}: vivid");
    }
    assert!(apart(&vivid[0], &vivid[1]).1 < 0.6);
    assert!(vivid[2] == today[2], "the workshop");
    for s in [0.4, 0.0] {
        set(&mut app, |l| l.set_vivid(s));
        step(&mut app, 60);
    }
    assert!(pictures(&mut app) == today, "0 % is the picture before");
}
