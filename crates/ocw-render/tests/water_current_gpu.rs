//! An overhead flow ruler for the real water shader. No external files,
//! live world, adapter-specific timing or recorded frames required.
//! Run with a GPU or a software Vulkan driver and --ignored.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::app::PluginsState;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::ExitCondition;
use ocw_render::package::MeshArrays;
use ocw_render::water::{
    KIND_DRAPED, KIND_POND, KIND_RIVER, KIND_STREAM, WaterMaterial, water_material,
};
use ocw_render::world_globals::WorldGlobals;
use ocw_render::{OcwRenderPlugins, RideView};

const W: u32 = 320;
const H: u32 = 200;
const LAYER: usize = 27;

#[derive(Resource)]
struct Target(Handle<Image>, Entity);

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<WaterMaterial>>,
    mut world: ResMut<WorldGlobals>,
) {
    // No wind contribution. All five strips share the same camera and
    // material. The fourth one has no UV1, like an old Earth tile.
    world.water = Vec4::new(0., 0., 0., 1.);
    let material = materials.add(water_material());
    // The second tile has a different origin and frame. Its local -Z
    // current must turn towards world -X, without adding the offset.
    let turned = Transform::from_xyz(32., 0., 48.)
        .with_rotation(Quat::from_rotation_y(std::f32::consts::FRAC_PI_2));
    for (i, (pose, velocity)) in [
        (Transform::IDENTITY, Some([1., 0.])),
        (turned, Some([0., -1.])),
        (Transform::IDENTITY, Some([0., 0.])),
        (Transform::IDENTITY, None),
    ]
    .into_iter()
    .enumerate()
    {
        let mut m = MeshArrays::default();
        let local_from_world = pose.to_matrix().inverse();
        for [x, z] in [[-4., 0.], [4., 0.], [-4., 1.], [4., 1.]] {
            let point = Vec3::new(x, 0., z + i as f32 - 2.5);
            m.positions
                .push(local_from_world.transform_point3(point).to_array());
            m.normals.push([0., 1., 0.]);
            m.colors.push([1.; 4]);
            // The original foam animation only shows in shallow
            // water. A windless fitted pond must stay still here too.
            m.uvs.push(if i == 2 {
                [0.12, KIND_POND]
            } else if velocity.is_some() {
                [0.4, KIND_STREAM]
            } else {
                [0.4, KIND_RIVER]
            });
            if let Some(v) = velocity {
                m.uvs_b.push(v);
            }
        }
        m.indices = vec![0, 2, 1, 1, 2, 3];
        commands.spawn((
            Mesh3d(meshes.add(m.mesh())),
            MeshMaterial3d(material.clone()),
            pose,
            RenderLayers::layer(LAYER),
        ));
    }
    // Across the last strip, the current stops at x = 0 and the next
    // tile has no UV1. From front to back, sample centre through shore.
    for (x, fitted) in [(-4., true), (0., false)] {
        let mut m = MeshArrays::default();
        for u in [0., 1.] {
            for v in [0., 1.] {
                m.positions.push([x + 4. * u, 0., 1.5 + v]);
                m.normals.push([0., 1., 0.]);
                // The right end joins a continuing stream. Check the
                // taper with the same two backgrounds as the snow test.
                let cover = if !fitted && u == 1. { 0. } else { 1. };
                m.colors.push([1., 1., 1., cover]);
                let kind = if fitted && u == 0. {
                    KIND_STREAM
                } else {
                    KIND_DRAPED
                };
                m.uvs.push([0.35 - 0.37 * v, kind]);
                if fitted {
                    m.uvs_b.push([1. - u, 0.]);
                }
            }
        }
        m.indices = vec![0, 1, 2, 2, 1, 3];
        commands.spawn((
            Mesh3d(meshes.add(m.mesh())),
            MeshMaterial3d(material.clone()),
            RenderLayers::layer(LAYER),
        ));
    }
    let t = images.add(Image::new_target_texture(
        W,
        H,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let camera = commands
        .spawn((
            Camera3d::default(),
            Camera {
                order: 10,
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(t.clone().into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed {
                    width: 8.,
                    height: 5.,
                },
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(0., 8., 0.).looking_at(Vec3::ZERO, Vec3::NEG_Z),
            RenderLayers::layer(LAYER),
            Tonemapping::None,
            DebandDither::Disabled,
            DistanceFog {
                color: Color::srgb(0.65, 0.82, 0.91),
                falloff: FogFalloff::Linear {
                    start: 500.,
                    end: 1500.,
                },
                ..default()
            },
            Msaa::Off,
        ))
        .id();
    commands.insert_resource(Target(t, camera));
}

// Mean absolute difference over the interior of a strip, matching
// each pixel in the first frame with the shifted one in the second.
fn error(a: &[u8], b: &[u8], strip: usize, shift: isize) -> f64 {
    let mut total = 0u64;
    let mut samples = 0;
    for z in strip * 40 + 4..strip * 40 + 36 {
        for x in 12..W as usize - 12 {
            let from = (z * W as usize + x) * 4;
            let to = from.checked_add_signed(shift * 4).unwrap();
            for c in 0..3 {
                total += u64::from(a[from + c].abs_diff(b[to + c]));
                samples += 1;
            }
        }
    }
    total as f64 / f64::from(samples)
}

#[test]
#[ignore = "needs a GPU or a software Vulkan driver"]
fn flow_follows_the_channel_with_wind_off() {
    let mut app = App::new();
    app.add_plugins(
        DefaultPlugins
            // Capture at fixed frame numbers even on a busy machine.
            .set(bevy::render::RenderPlugin {
                synchronous_pipeline_compilation: true,
                ..default()
            })
            .set(WindowPlugin {
                primary_window: None,
                exit_condition: ExitCondition::DontExit,
                ..default()
            })
            .disable::<bevy::winit::WinitPlugin>(),
    )
    .insert_resource(RideView::new(ocw_world::Route::test_loop()))
    .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
        Duration::from_secs_f64(1. / 60.),
    ))
    .add_plugins(OcwRenderPlugins)
    .add_systems(Startup, setup);
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let shots = Arc::new(Mutex::new([None, None, None, None]));
    for n in 0..300 {
        // Repeat over dark and bright ground with full snow cover.
        // Set it after the weather system, before the GPU receives it.
        if n == 72 {
            app.add_systems(Last, |mut world: ResMut<WorldGlobals>| {
                world.weather.z = 1.;
            });
        }
        if n == 84 {
            let camera = app.world().resource::<Target>().1;
            app.world_mut()
                .get_mut::<Camera>(camera)
                .unwrap()
                .clear_color = ClearColorConfig::Custom(Color::WHITE);
        }
        app.update();
        if let Some(slot) = [60, 66, 78, 90].iter().position(|&frame| n == frame) {
            let t = app.world().resource::<Target>().0.clone();
            let captures = shots.clone();
            app.world_mut().spawn(Screenshot::image(t)).observe(
                move |shot: On<ScreenshotCaptured>| {
                    captures.lock().unwrap()[slot] = shot.image.data.clone();
                },
            );
        }
        if shots.lock().unwrap().iter().all(Option::is_some) {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let [a, b, dark, bright] =
        std::mem::take(&mut *shots.lock().unwrap()).map(|s| s.expect("water image"));
    // 40 px/m × 1 m/s × 6/60 s = 4 px in opposite directions.
    for (strip, expected) in [(0, 4), (1, -4)] {
        let at_rest = error(&a, &b, strip, 0);
        let (shift, diff) = (-8..=8)
            .map(|d| (d, error(&a, &b, strip, d)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        assert!(
            (shift - expected).abs() <= 1,
            "strip {strip} moved {shift} px"
        );
        assert!(
            at_rest > 0.5 && diff < 0.7 * at_rest,
            "strip {strip}, shifted {diff}, still {at_rest}"
        );
    }
    let pond = error(&a, &b, 2, 0);
    assert!(pond < 0.001, "a calm pond's shallows moved by {pond}");
    assert!(error(&a, &b, 3, 0) < 0.2, "undirected strip moved");

    // One pixel on either side of the join, below the gravel margin.
    // A missing tile also has zero contrast, so require visible water.
    for pixels in [&a, &b] {
        let mut rgb = 0u32;
        let mut step = 0u32;
        for z in 164..180 {
            let right = (z * W as usize + W as usize / 2) * 4;
            for i in right..right + 3 {
                rgb += u32::from(pixels[i]);
                step += u32::from(pixels[i].abs_diff(pixels[i - 4]));
            }
        }
        assert!(rgb > 16 * 3 * 5, "stream missing at the join");
        assert!(step < 16 * 3 * 2, "colour step of {step} over 48 channels");
    }

    // A snow patch below the water must not show through the middle
    // of either reach. Keep the outside of the bank transparent.
    let change = |x: usize, z: usize| {
        let start = (z * W as usize + x) * 4;
        (start..start + 3)
            .map(|i| u32::from(dark[i].abs_diff(bright[i])))
            .sum::<u32>()
    };
    for x in [80, 160, 260] {
        let delta = (164..180).map(|z| change(x, z)).sum::<u32>();
        assert!(
            delta < 16 * 3 * 36,
            "snow shows through at x={x}, total {delta}"
        );
        assert!(change(x, 199) > 3 * 192, "opaque bank at x={x}");
    }
    assert!(change(318, 166) > 3 * 192, "opaque tributary end");
    assert!(change(274, 166) < 3 * 45, "tributary fades too early");
}
