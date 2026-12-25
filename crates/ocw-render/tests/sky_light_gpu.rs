//! The sky light from above and the ground's from below against a real
//! renderer (spec 4.6.7): needs a GPU or a software Vulkan driver, so it is
//! ignored by default and runs with `make test-hdr-shot`.
//!
//! Small squares that face the camera, with normals up, sideways and down,
//! in the world's material (a wall), Bevy's own, the riders' and the
//! vehicles', lit by nothing but the ambient light. One camera draws them
//! like the ride's, one with an ambient light of its own like the
//! workshop's.

use std::sync::{Arc, Mutex};

use bevy::app::PluginsState;
use bevy::camera::visibility::RenderLayers;
use bevy::camera::{RenderTarget, ScalingMode};
use bevy::core_pipeline::tonemapping::{DebandDither, Tonemapping};
use bevy::light::AmbientLight;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::render::view::screenshot::{Screenshot, ScreenshotCaptured};
use bevy::window::ExitCondition;
use ocw_render::gear::{GearExtension, GearLook, GearMaterial};
use ocw_render::hemisphere::HemisphereLight;
use ocw_render::sky::SkyView;
use ocw_render::traffic::models::{Dressed, VehicleGlow, VehicleMaterial, sheet_placeholder};
use ocw_render::{OcwRenderPlugins, RideView, RiderView};

/// Pixels a square.
const PX: u32 = 32;
const MATERIALS: [&str; 4] = ["wall", "plain", "rider", "vehicle"];
const NORMALS: [Vec3; 3] = [Vec3::Y, Vec3::X, Vec3::NEG_Y];
/// A layer nothing else is on: no sun, no lamps.
const LAYER: usize = 27;

#[derive(Resource)]
struct Targets([Handle<Image>; 2]);

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut plain: ResMut<Assets<StandardMaterial>>,
    mut walls: ResMut<Assets<ocw_render::see_through::SeeThroughMaterial>>,
    mut gear: ResMut<Assets<GearMaterial>>,
    mut vehicles: ResMut<Assets<VehicleMaterial>>,
) {
    let base = StandardMaterial {
        base_color: Color::linear_rgb(0.5, 0.5, 0.5),
        perceptual_roughness: 0.6,
        ..default()
    };
    let grey = LinearRgba::from(base.base_color).to_vec4();
    let wall = walls.add(ocw_render::see_through::see_through(base.clone()));
    let rider = gear.add(GearMaterial {
        base: base.clone(),
        extension: GearExtension {
            // Kind and garment 0: the base colour, no detail.
            look: GearLook {
                mode: Vec4::ZERO,
                params: Vec4::ZERO,
                base: grey,
                first: grey,
                second: Vec4::ZERO,
                third: grey,
                layers: [Vec4::ONE; 3],
                name: UVec4::ZERO,
            },
            albedo: None,
            normal: None,
        },
    });
    let vehicle = vehicles.add(VehicleMaterial {
        base: base.clone(),
        // (The drawn material on undrawn sheets: a part of role 0 mirrors
        // nothing. `Dressed::Plain` takes the faces' normals, not these.)
        extension: VehicleGlow {
            level: Vec4::ZERO,
            dressed: Dressed::Fine,
            sheet: Some(images.add(sheet_placeholder())),
            ..default()
        },
    });
    let plain = plain.add(base);
    for (i, n) in NORMALS.into_iter().enumerate() {
        // The vehicles' role 0 (fixed) and roughness 0.6 in the uvs.
        let mesh = Mesh::from(Rectangle::new(1.0, 1.0))
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![n.to_array(); 4])
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, vec![[0.0f32, 0.6]; 4])
            .with_inserted_attribute(Mesh::ATTRIBUTE_UV_1, vec![[0.0f32, 0.0]; 4]);
        let mesh = meshes.add(mesh);
        for k in 0..MATERIALS.len() {
            let mut e = commands.spawn((
                Mesh3d(mesh.clone()),
                Transform::from_xyz(i as f32 - 1.0, 1.5 - k as f32, 0.0),
                RenderLayers::layer(LAYER),
            ));
            match k {
                0 => e.insert(MeshMaterial3d(wall.clone())),
                1 => e.insert(MeshMaterial3d(plain.clone())),
                2 => e.insert(MeshMaterial3d(rider.clone())),
                _ => e.insert(MeshMaterial3d(vehicle.clone())),
            };
        }
    }
    let targets = [0, 1].map(|i| {
        let t = images.add(Image::new_target_texture(
            3 * PX,
            4 * PX,
            TextureFormat::Rgba8UnormSrgb,
            None,
        ));
        let mut c = commands.spawn((
            Camera3d::default(),
            Camera {
                order: 10 + i,
                clear_color: ClearColorConfig::Custom(Color::BLACK),
                ..default()
            },
            RenderTarget::Image(t.clone().into()),
            Projection::Orthographic(OrthographicProjection {
                scaling_mode: ScalingMode::Fixed {
                    width: 3.0,
                    height: 4.0,
                },
                ..OrthographicProjection::default_3d()
            }),
            Transform::from_xyz(0.0, 0.0, 5.0),
            RenderLayers::layer(LAYER),
            Tonemapping::None,
            DebandDither::Disabled,
            // The walls' shader reads the fog every ride camera has
            // (`wet.wesl`); this one begins far behind them.
            DistanceFog {
                falloff: FogFalloff::Linear {
                    start: 1.0e6,
                    end: 2.0e6,
                },
                ..default()
            },
            Msaa::Off,
        ));
        if i == 1 {
            c.insert(AmbientLight {
                color: Color::WHITE,
                brightness: 600.0,
                ..default()
            });
        }
        t
    });
    commands.insert_resource(Targets(targets));
}

fn app() -> App {
    let zone = ocw_sky::Zone::get("Europe/Vaduz").unwrap();
    let (ms, _) = zone.instant((2026, 6, 21), (13, 30, 0)).unwrap();
    let sky = ocw_sky::Sky::at(ms, &zone, ocw_sky::zone::DEFAULT_PLACE, 0.1);
    let mut view = RideView::new(ocw_world::Route::test_loop());
    view.sky = Some(SkyView {
        hud: sky.hud_clock(),
        sky,
    });
    // A rider at the route's start: the road they stand on is in the light.
    view.riders.push(RiderView {
        id: ocw_core::RiderId(1),
        name: "Ada Rider".into(),
        state: default(),
        power_w: 0.0,
        cadence_rpm: None,
        heart_rate_bpm: None,
        is_local: true,
        bike: default(),
        look: None,
        parts: Vec::new(),
        crash: None,
        wobble: 0.0,
        damage: None,
        cue: default(),
        signs: default(),
    });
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
    .insert_resource(view)
    .add_plugins(OcwRenderPlugins)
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

/// The colour (linear) of every square: [camera][material][normal].
fn colours(app: &mut App) -> [[[Vec3; 3]; 4]; 2] {
    step(app, 5);
    let shots = Shots::default();
    let targets = app.world().resource::<Targets>().0.clone();
    for (i, t) in targets.into_iter().enumerate() {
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
        if shots.lock().unwrap().len() == 2 {
            break;
        }
    }
    let mut v = std::mem::take(&mut *shots.lock().unwrap());
    v.sort_by_key(|(i, _)| *i);
    assert_eq!(v.len(), 2, "two pictures");
    std::array::from_fn(|c| {
        std::array::from_fn(|k| {
            std::array::from_fn(|n| {
                let (x, y) = (n as u32 * PX + PX / 2, k as u32 * PX + PX / 2);
                let at = ((y * 3 * PX + x) * 4) as usize;
                let p = &v[c].1[at..at + 3];
                let l = Color::srgb_u8(p[0], p[1], p[2]).to_linear();
                Vec3::new(l.red, l.green, l.blue)
            })
        })
    })
}

fn near(a: Vec3, b: Vec3, what: &str) {
    let d = (a - b).abs().max_element();
    assert!(d < 0.02 * b.max_element() + 0.004, "{what}: {a} {b}");
}

#[test]
#[ignore = "needs a GPU or a software Vulkan driver (make test-hdr-shot)"]
fn riders_and_cars_get_the_walls_light() {
    let mut app = app();
    // Until every pipeline is there.
    let mut c = colours(&mut app);
    for _ in 0..60 {
        if c.iter().flatten().flatten().all(|v| v.max_element() > 0.01) {
            break;
        }
        step(&mut app, 50);
        c = colours(&mut app);
    }
    let [ride, own] = c;
    println!("ride {ride:?}\nown {own:?}");
    let light = app.world().resource::<HemisphereLight>();
    let (h, road) = (light.now(), light.road_now());
    assert!(
        road.half_m > 1.0,
        "the route's road is under them: {road:?}"
    );
    // The squares' places: the road counts by the height over it.
    let over = |k: usize, n: usize| {
        let p = Vec3::new(n as f32 - 1.0, 1.5 - k as f32, 0.0);
        h.factor_over(&road, p, NORMALS[n], 1.0)
    };
    let wall = ride[0];
    assert!(wall[0].z > 1.05 * wall[0].x, "blue from above: {}", wall[0]);
    for (k, name) in MATERIALS.iter().enumerate().skip(1) {
        // Up: the wall's light.
        near(ride[k][0], wall[0], &format!("{name} up"));
        // Sideways and down: the twin's, with the road under it and without
        // the shade an eave gives itself.
        for (n, side) in [(1, "sideways"), (2, "down")] {
            let want = ride[k][0] * over(k, n) / over(k, 0);
            near(ride[k][n], want, &format!("{name} {side}"));
        }
        // The workshop's camera: the same from everywhere, and white.
        for n in 1..3 {
            near(own[k][n], own[k][0], &format!("{name} in the workshop"));
        }
        assert!((own[k][0].x - own[k][0].z).abs() < 0.01, "{}", own[k][0]);
    }
    // The switch: flat for all of them.
    app.world_mut().resource_mut::<HemisphereLight>().off = true;
    let [flat, _] = colours(&mut app);
    for (k, name) in MATERIALS.iter().enumerate() {
        for n in 1..3 {
            near(flat[k][n], flat[k][0], &format!("{name} switched off"));
        }
        near(flat[k][0], flat[0][0], &format!("{name} as the wall"));
    }
}
