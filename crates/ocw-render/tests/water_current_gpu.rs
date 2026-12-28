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
use ocw_render::water::{KIND_POND, KIND_RIVER, KIND_STREAM, WaterMaterial, water_material};
use ocw_render::world_globals::WorldGlobals;
use ocw_render::{OcwRenderPlugins, RideView};

const W: u32 = 320;
const H: u32 = 160;
const LAYER: usize = 27;

#[derive(Resource)]
struct Target(Handle<Image>);

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<WaterMaterial>>,
    mut world: ResMut<WorldGlobals>,
) {
    // No wind contribution. All four strips share the same camera and
    // material. The last one has no UV1, like an old Earth tile.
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
            let point = Vec3::new(x, 0., z + i as f32 - 2.);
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
    let t = images.add(Image::new_target_texture(
        W,
        H,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    commands.spawn((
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
                height: 4.,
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
    ));
    commands.insert_resource(Target(t));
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
    let shots = Arc::new(Mutex::new([None, None]));
    for n in 0..300 {
        app.update();
        if n == 60 || n == 66 {
            let t = app.world().resource::<Target>().0.clone();
            let captures = shots.clone();
            app.world_mut().spawn(Screenshot::image(t)).observe(
                move |shot: On<ScreenshotCaptured>| {
                    captures.lock().unwrap()[usize::from(n == 66)] = shot.image.data.clone();
                },
            );
        }
        if shots.lock().unwrap().iter().all(Option::is_some) {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let [a, b] = std::mem::take(&mut *shots.lock().unwrap()).map(|s| s.expect("water image"));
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
}
