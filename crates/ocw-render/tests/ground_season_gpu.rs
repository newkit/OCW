//! Check grass in the terrain and road shaders on a 4 m square chart.
//! Run with a GPU or a software Vulkan driver and --ignored.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bevy::app::PluginsState;
use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::ExitCondition;
use ocw_render::ground::{GROUND_LAYERS, TerrainMaterial, terrain_base, terrain_material};
use ocw_render::package::{MeshArrays, ROAD_HALF_SCALE};
use ocw_render::road_material::{RoadMaterial, RoadMaterials};
use ocw_render::road_mesh::{Kind, RoadContext, decode_b, road_meshes};
use ocw_render::season::{crop_colour, grass_colour, terrain_uniform};
use ocw_render::world_globals::WorldGlobals;
use ocw_render::{OcwRenderPlugins, RideView};
use ocw_sky::season::SeasonModel;
use ocw_world::graph::RoadClass;
use ocw_world::road_dress::MarkCode;
use ocw_world::{RoadDress, RoadLit, RoadStrip, RoadSurface};

const W: u32 = 128;
const H: u32 = 128;
const LAYER: usize = 26;

#[derive(Resource)]
struct Target(Handle<Image>);

fn texture(pixel: [u8; 4]) -> Image {
    Image::new_fill(
        Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: GROUND_LAYERS as u32,
        },
        TextureDimension::D2,
        &pixel,
        TextureFormat::Rgba8Unorm,
        RenderAssetUsages::RENDER_WORLD,
    )
}

// Use height as a test coordinate. Each row samples a different stage
// in one frame. The field below has zero degree days, like a sown field.
fn seasons() -> impl Fn(ResMut<WorldGlobals>) {
    let day = SeasonModel::for_place(48.7985, 8.436).day(364.);
    let mut ramps = terrain_uniform(Some(&day.ramps(365., None)), 0., 0.);
    ramps[0] = Vec4::W;
    ramps[1] = Vec4::new(0., 0., -1., 1.);
    ramps[2] = Vec4::ZERO;
    move |mut world: ResMut<WorldGlobals>| world.season = ramps
}

fn terrain(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<TerrainMaterial>>,
) {
    // Measured on the winter ride in Bad Herrenalb. Blue is a small
    // part of the green source photo, so its correction can be large.
    let tint = Vec3::new(1.7443, 1.2011, 2.5);
    let grass = [29, 37, 8, 255];
    let albedo = images.add(texture(grass));
    let normal = images.add(texture([128, 128, 255, 255]));
    let mut layer_splat = |layer: usize| {
        let mut pixels = vec![0; 8];
        pixels[layer] = 255;
        images.add(Image::new(
            Extent3d {
                width: 2,
                height: 1,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            pixels,
            TextureFormat::Rgba8Unorm,
            RenderAssetUsages::RENDER_WORLD,
        ))
    };
    let splats = [layer_splat(0), layer_splat(1)];
    let plane = meshes.add(Plane3d::default().mesh().size(2., 1.));
    let base = Vec3::from_array([grass[0], grass[1], grass[2]].map(f32::from)) / 255.;
    let c = (base * tint).to_array();
    let rows = [
        (0, grass_colour(c, 0., 0.)),    // winter straw
        (0, grass_colour(c, 1., 0.)),    // green
        (0, grass_colour(c, 1., 1.)),    // dry
        (1, crop_colour(c, 0., 0., 0.)), // cereal
    ];
    for (row, (layer, [r, g, b])) in rows.into_iter().enumerate() {
        for textured in [true, false] {
            let mut m = terrain_material(terrain_base(None), &default());
            let e = &mut m.extension.0;
            if textured {
                e.look.mode.x = 1.;
                e.look.mode.y = 0.;
                e.look.params.x = 0.;
                e.look.material_tint[layer] = tint.extend(1.);
                e.albedo = Some(albedo.clone());
                e.normal = Some(normal.clone());
                e.splat = Some(splats[layer].clone());
                // The colour map encodes the share of summer crops in alpha.
                m.base.base_color = Color::linear_rgba(1., 1., 1., 0.);
            } else {
                m.base.base_color = Color::linear_rgb(r, g, b);
                e.look.sheen[GROUND_LAYERS] = e.look.sheen[layer];
            }
            commands.spawn((
                Mesh3d(plane.clone()),
                MeshMaterial3d(materials.add(m)),
                Transform::from_xyz(
                    if textured { -1. } else { 1. },
                    row as f32,
                    row as f32 - 1.5,
                ),
                RenderLayers::layer(LAYER),
            ));
        }
    }
}

fn camera(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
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
                width: 4.,
                height: 4.,
            },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(0., 8., 0.).looking_at(Vec3::ZERO, Vec3::NEG_Z),
        AmbientLight {
            color: Color::WHITE,
            brightness: 300.,
            ..default()
        },
        bevy::camera::Exposure { ev100: 8. },
        RenderLayers::layer(LAYER),
        DistanceFog {
            falloff: FogFalloff::Linear {
                start: 500.,
                end: 1500.,
            },
            ..default()
        },
        Tonemapping::None,
        DebandDither::Disabled,
        Msaa::Off,
    ));
    commands.insert_resource(Target(t));
}

fn render(scene: impl FnOnce(&mut App)) -> impl Fn(usize, usize) -> [u8; 3] {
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
    .add_plugins(OcwRenderPlugins)
    .add_systems(Startup, camera);
    scene(&mut app);
    while app.plugins_state() == PluginsState::Adding {
        bevy::tasks::tick_global_task_pools_on_main_thread();
    }
    app.finish();
    app.cleanup();
    let result = Arc::new(Mutex::new(None));
    for n in 0..300 {
        app.update();
        if n >= 20 && n % 15 == 0 {
            let sink = result.clone();
            let target = app.world().resource::<Target>().0.clone();
            app.world_mut().spawn(Screenshot::image(target)).observe(
                move |shot: On<ScreenshotCaptured>| {
                    // Both sides must have rendered. Cold drivers can
                    // return the clear colour while pipelines compile.
                    let Some(data) = &shot.image.data else { return };
                    if [32, 96].iter().all(|&x| {
                        let start = 4 * (16 * W as usize + x);
                        data[start..start + 3].iter().any(|&v| v > 0)
                    }) {
                        *sink.lock().unwrap() = Some(data.clone());
                    }
                },
            );
        }
        if result.lock().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    let img = result.lock().unwrap().take().expect("chart image");
    move |x, y| {
        let start = 4 * (W as usize * y + x);
        [img[start], img[start + 1], img[start + 2]]
    }
}

#[test]
#[ignore = "needs a GPU or a software Vulkan driver"]
fn textured_ground_matches_the_seasonal_colour_map() {
    let pixel = render(|app| {
        app.add_systems(Startup, terrain)
            .add_systems(Last, seasons());
    });
    let values = [16, 48, 80, 112].map(|y| (pixel(32, y), pixel(96, y)));
    assert!(
        values.iter().all(|(near, far)| {
            far.iter().all(|v| (5..250).contains(v))
                && near.iter().zip(far).all(|(a, b)| a.abs_diff(*b) <= 3)
        }),
        "textured and reference colours {values:?}"
    );
    assert_ne!(values[0].1, values[1].1, "the season must change the chart");
}

// Each row is a real road strip. Guschgerstrasse and the gravel control
// above Triesen show why tracktype alone would get both surfaces wrong.
fn roads() -> [(RoadClass, RoadSurface, bool); 8] {
    use RoadClass::{Service, Track};
    let tagged = |surface, grade| {
        RoadSurface::from_osm(Track, |key| match key {
            "surface" => surface,
            "tracktype" => Some(grade),
            _ => None,
        })
    };
    [
        (Track, tagged(Some("asphalt"), "grade2"), false),
        (Track, tagged(Some("asphalt"), "grade1"), false),
        (Track, tagged(None, "grade1"), false),
        (Track, RoadSurface::Paving, false),
        (Track, tagged(Some("gravel"), "grade1"), true),
        (Track, RoadSurface::Dirt, true),
        (Track, RoadSurface::of_class(Track), true), // no RSRF
        (Service, RoadSurface::Gravel, false),
    ]
}

fn strip(class: RoadClass, surface: RoadSurface) -> MeshArrays {
    let road = RoadStrip {
        class,
        surface,
        width_m: 3.,
        points: vec![[0., 0., -0.25], [0., 0., 0.25]],
        dress: RoadDress::of_class(class, 3.),
        lit: RoadLit::Unknown,
        condition: default(),
    };
    road_meshes(
        &[road],
        &RoadContext {
            colours: Some(&[[0.18; 3]; 5]),
            ground: &|_, _| Some(0.),
            deck: &|_| false,
            style: &default(),
            dead_ends: &[],
            clip: None,
            passages: None,
        },
    )
    .roads
}

#[test]
fn track_class_and_surface_reach_the_shader_independently() {
    for (class, surface, grass) in roads() {
        let m = strip(class, surface);
        let mut count = 0;
        for [code, lines] in m.uvs_b {
            let (layer, kind, extra) = decode_b(code);
            if kind == Kind::Surface as u8 {
                let track = MarkCode::decode(lines as u32, extra).track;
                assert_eq!(track, class == RoadClass::Track);
                assert_eq!(layer, surface.code());
                assert_eq!(grass, track && !ocw_render::place_mesh::paved(surface));
                count += 1;
            }
        }
        assert!(count > 0);
    }
}

fn strips(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<RoadMaterial>>,
) {
    let material = RoadMaterials::new(&mut materials, None, &default()).strips;
    // Keep the track ruts and centre visible without random damage.
    let mut road = materials.get_mut(&material).unwrap();
    road.extension.look.line_colour.w = 0.;
    for (row, (class, surface, _)) in roads().into_iter().enumerate() {
        let mut mesh = strip(class, surface);
        for colour in &mut mesh.colors {
            colour[3] /= ROAD_HALF_SCALE;
        }
        commands.spawn((
            Mesh3d(meshes.add(mesh.mesh())),
            MeshMaterial3d(material.clone()),
            Transform::from_xyz(0., 0., row as f32 * 0.5 - 1.75),
            RenderLayers::layer(LAYER),
        ));
    }
}

#[test]
#[ignore = "needs a GPU or a software Vulkan driver"]
fn grass_only_between_the_ruts_of_unpaved_tracks() {
    let pixel = render(|app| {
        app.add_systems(Startup, strips);
    });
    for (row, (class, surface, grass)) in roads().into_iter().enumerate() {
        let y = 16 * row + 8;
        let centre = pixel(64, y);
        let rut = pixel(89, y); // 0.8 m from the centre
        let side = pixel(105, y);
        let green = |[r, g, b]: [u8; 3]| g.saturating_sub(r.max(b)) >= 5;
        let colours = [centre, rut, side];
        assert!(
            colours.iter().flatten().all(|v| (5..250).contains(v))
                && green(centre) == grass
                && !green(rut)
                && !green(side)
                && (class != RoadClass::Track || rut[1] < side[1]),
            "{class:?} {surface:?}: expected grass={grass}, centre, rut and side {colours:?}"
        );
    }
}
