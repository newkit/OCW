//! The globe on the start room's wall (spec 3.2.8 stage 6): a lit school
//! globe on a wooden bracket beside the roller door, with a gold pin at each
//! listed map. The same sphere mesh and land mask as the big globe
//! ([`crate::globe`]), only smaller; it stands wherever the board of open
//! rooms hangs. Pressing it is the row *Where to ride*
//! ([`crate::open_rooms`]'s things), whose focus its gold rim shows.

use std::sync::{Arc, Mutex};

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::RenderLayers;
use bevy::image::{ImageAddressMode, ImageFilterMode, ImageSampler, ImageSamplerDescriptor};
use bevy::light::NotShadowCaster;
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use ocw_client::globe::geo::{EARTH_RADIUS_KM, unit};
use ocw_client::globe::{mesh, natural_earth};
use ocw_client::menu::room::RoomRow;
use ocw_render::workshop::{LAYER, WorkshopView};

use crate::menu::MenuState;
use crate::world_list::StreamedWorldsMenu;

/// Which of the wall's places it takes: the one beside the roller door.
pub const PLACE: usize = 0;
/// Its radius, and its middle in front of the wall (m).
const RADIUS: f32 = 0.36;
const OUT: f32 = 0.44;
/// The land mask's size (px): it is seen from metres away.
const MASK: (usize, usize) = (1024, 512);
/// The Earth's axis (degrees), as on a school globe.
const TILT: f32 = 23.4;
/// Bent towards the rider, so that Europe looks at the room (degrees).
const NOD: f32 = 22.0;
/// It swings slowly to both sides of the maps' longitude: so far (degrees),
/// in so long (s). Still with *Reduced motion*.
const SWING: f32 = 30.0;
const SWING_S: f32 = 120.0;
/// Longitude towards the room while no map is listed.
const FACING: f64 = 8.0;

const SEA: [u8; 3] = [0x2F, 0x62, 0x86];
const LAND: [u8; 3] = [0xD9, 0xC5, 0x8C];

/// Its root, the sphere that turns, the rim of the focus.
#[derive(Component)]
pub struct WallGlobe;
#[derive(Component)]
struct Ball;
#[derive(Component)]
pub struct GlobeRim;
#[derive(Component)]
struct Pins;

type OnTheWall = Or<(
    With<WallGlobe>,
    With<ocw_render::room_board::RoomBoard>,
    With<ocw_render::wall_calendar::Calendar>,
)>;

type Mask = Arc<Mutex<Option<Vec<u8>>>>;

#[derive(Resource, Default)]
struct Hung {
    /// The root, its ball, and the bikes the room was laid out for.
    root: Option<(Entity, Entity, usize)>,
    paint: Handle<StandardMaterial>,
    gold: Handle<StandardMaterial>,
    mask: Option<Mask>,
    picture: Option<Handle<Image>>,
    /// The list's revision the pins were made from.
    pins: Option<u64>,
    facing: f64,
}

pub(crate) fn build(app: &mut App) {
    app.init_resource::<Hung>()
        .add_systems(Update, (hang, paint, pin, turn, behind).chain());
}

/// While the big globe is open, a picture over the wall, neither this one nor
/// the board or the calendar looks out behind it and the panels; nor in a
/// narrow window beside *Planned rides*.
fn behind(
    big: Option<Res<crate::globe::GlobeView>>,
    state: Option<Res<crate::workshop::WorkshopState>>,
    mut things: Query<&mut Visibility, OnTheWall>,
) {
    let narrow = crate::planned::hides_calendar(state.as_deref());
    let want = if narrow || big.is_some_and(|g| g.shown) {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    for mut v in &mut things {
        v.set_if_neq(want);
    }
}

/// The land mask as a picture's bytes.
fn painted() -> Vec<u8> {
    let mask = natural_earth::bundled().land_mask(MASK.0, MASK.1);
    mask.into_iter()
        .flat_map(|m| {
            let t = f32::from(m) / 255.0;
            let c =
                |i: usize| (f32::from(SEA[i]) + (f32::from(LAND[i]) - f32::from(SEA[i])) * t) as u8;
            [c(0), c(1), c(2), 255]
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn hang(
    mut commands: Commands,
    view: Option<Res<WorkshopView>>,
    menu: Option<Res<MenuState>>,
    mut hung: ResMut<Hung>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    mut rim: Query<&mut Visibility, With<GlobeRim>>,
) {
    let (Some(view), Some(mut meshes), Some(mut materials)) = (view, meshes, materials) else {
        return;
    };
    let want = view.open && view.board.is_some();
    let bikes = view.bikes.len();
    if let Some((e, _, n)) = hung.root
        && (!want || n != bikes)
    {
        commands.entity(e).despawn();
        // The picture stays: the room comes back after every ride.
        *hung = Hung {
            picture: hung.picture.clone(),
            ..default()
        };
    }
    if !want {
        return;
    }
    let focused = menu.is_some_and(|m| m.menu.focused_row() == Some(RoomRow::Where));
    let seen = if focused {
        Visibility::Inherited
    } else {
        Visibility::Hidden
    };
    if hung.root.is_some() {
        for mut v in &mut rim {
            v.set_if_neq(seen);
        }
        return;
    }
    let mut mat = |c: Color, rough: f32, metal: f32| {
        materials.add(StandardMaterial {
            base_color: c,
            perceptual_roughness: rough,
            metallic: metal,
            ..default()
        })
    };
    let [r, g, b] = SEA;
    let ball_mat = mat(Color::srgb_u8(r, g, b), 0.45, 0.0);
    let wood = mat(Color::srgb_u8(0x6B, 0x44, 0x26), 0.7, 0.0);
    let brass = mat(Color::srgb_u8(0xB8, 0x8A, 0x3C), 0.35, 0.8);
    let gold = materials.add(StandardMaterial {
        base_color: ocw_render::menu::FOCUS,
        emissive: LinearRgba::from(ocw_render::menu::FOCUS) * 2.0,
        ..default()
    });
    let layer = || RenderLayers::layer(LAYER);
    let at = ocw_assets::workshop::layout(bikes).wall_places()[PLACE];
    let centre = at - Vec3::Z * OUT;
    let root = commands
        .spawn((
            Transform::from_translation(centre),
            Visibility::default(),
            WallGlobe,
            layer(),
        ))
        .id();
    let mut part = |m: Mesh, mat: &Handle<StandardMaterial>, t: Transform| {
        commands
            .spawn((
                Mesh3d(meshes.add(m)),
                MeshMaterial3d(mat.clone()),
                t,
                NotShadowCaster,
                ChildOf(root),
                layer(),
            ))
            .id()
    };
    // The bracket: a round plate on the wall, an arm down under the globe,
    // a foot the axis stands in.
    let flat = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let low = -(RADIUS + 0.075);
    part(
        Cylinder::new(0.13, 0.04).into(),
        &wood,
        Transform::from_xyz(0.0, low, OUT - 0.02).with_rotation(flat),
    );
    part(
        Cuboid::new(0.07, 0.05, OUT).into(),
        &wood,
        Transform::from_xyz(0.0, low, OUT * 0.5),
    );
    part(
        Cylinder::new(0.10, 0.045).into(),
        &wood,
        Transform::from_xyz(0.0, low, 0.0),
    );
    // The meridian ring and the axis' two knobs, tilted with the ball.
    let axis = Quat::from_rotation_z(-TILT.to_radians());
    let ring = Torus {
        minor_radius: 0.011,
        major_radius: RADIUS + 0.028,
    }
    .mesh()
    .major_resolution(96)
    .minor_resolution(8)
    .build();
    part(ring, &brass, Transform::from_rotation(axis * flat));
    for s in [1.0, -1.0] {
        part(
            Sphere::new(0.022).into(),
            &brass,
            Transform::from_translation(axis * Vec3::Y * s * (RADIUS + 0.03)),
        );
    }
    let r = part(
        Torus {
            minor_radius: 0.014,
            major_radius: RADIUS + 0.12,
        }
        .mesh()
        .major_resolution(96)
        .minor_resolution(8)
        .build(),
        &gold,
        Transform::from_rotation(flat),
    );
    let ball = part(
        crate::globe::to_mesh(&mesh::sphere(36, 72), PrimitiveTopology::TriangleList),
        &ball_mat,
        Transform::default(),
    );
    commands.entity(r).insert((GlobeRim, seen));
    commands.entity(ball).insert(Ball);
    hung.root = Some((root, ball, bikes));
    hung.paint = ball_mat;
    hung.gold = gold;
    hung.pins = None;
    hung.facing = FACING;
}

/// The land on it, made once: off the main thread where there are threads.
fn paint(
    mut hung: ResMut<Hung>,
    images: Option<ResMut<Assets<Image>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    if hung.root.is_none() {
        return;
    }
    let (Some(mut images), Some(mut materials)) = (images, materials) else {
        return;
    };
    if hung.picture.is_none() {
        let Some(job) = hung.mask.clone() else {
            let job = Mask::default();
            hung.mask = Some(job.clone());
            let make = move || {
                let rgba = painted();
                if let Ok(mut g) = job.lock() {
                    *g = Some(rgba);
                }
            };
            #[cfg(target_arch = "wasm32")]
            make();
            #[cfg(not(target_arch = "wasm32"))]
            if let Err(e) = std::thread::Builder::new()
                .name("wall-globe".into())
                .spawn(make)
            {
                warn!("the wall's globe has no land: {e}");
            }
            return;
        };
        let Some(rgba) = job.lock().ok().and_then(|mut g| g.take()) else {
            return;
        };
        let mut img = Image::new(
            Extent3d {
                width: MASK.0 as u32,
                height: MASK.1 as u32,
                depth_or_array_layers: 1,
            },
            TextureDimension::D2,
            rgba,
            TextureFormat::Rgba8UnormSrgb,
            RenderAssetUsages::RENDER_WORLD,
        );
        img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
            address_mode_u: ImageAddressMode::Repeat,
            mag_filter: ImageFilterMode::Linear,
            min_filter: ImageFilterMode::Linear,
            ..default()
        });
        hung.picture = Some(images.add(img));
        hung.mask = None;
    }
    let bare = materials
        .get(&hung.paint)
        .is_some_and(|m| m.base_color_texture.is_none());
    if bare && let Some(mut m) = materials.get_mut(&hung.paint) {
        m.base_color = Color::WHITE;
        m.base_color_texture = hung.picture.clone();
    }
}

/// A gold pin where each listed map is, one mesh for all.
fn pin(
    mut commands: Commands,
    mut hung: ResMut<Hung>,
    worlds: Option<Res<StreamedWorldsMenu>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    old: Query<Entity, With<Pins>>,
) {
    let (Some((_, ball, _)), Some(worlds), Some(mut meshes)) = (hung.root, worlds, meshes) else {
        return;
    };
    if hung.pins == Some(worlds.0.revision) {
        return;
    }
    hung.pins = Some(worlds.0.revision);
    for e in &old {
        commands.entity(e).despawn();
    }
    let at: Vec<(f64, f64)> = worlds
        .0
        .globe_worlds()
        .iter()
        .filter_map(|w| w.area.as_ref().and_then(middle))
        .collect();
    hung.facing = if at.is_empty() {
        FACING
    } else {
        at.iter().map(|p| p.1).sum::<f64>() / at.len() as f64
    };
    let mut all: Option<Mesh> = None;
    for (lat, lon) in at {
        let d = Vec3::from(unit(lat, lon).map(|v| v as f32));
        let one = Sphere::new(0.013)
            .mesh()
            .uv(12, 8)
            .translated_by(d * RADIUS);
        match all.as_mut() {
            None => all = Some(one),
            Some(m) => {
                if let Err(e) = m.merge(&one) {
                    warn!("a pin of the wall's globe: {e}");
                }
            }
        }
    }
    if let Some(m) = all {
        commands.spawn((
            Pins,
            Mesh3d(meshes.add(m)),
            MeshMaterial3d(hung.gold.clone()),
            // (The ball is scaled from kilometres.)
            Transform::from_scale(Vec3::splat(EARTH_RADIUS_KM as f32 / RADIUS)),
            NotShadowCaster,
            ChildOf(ball),
            RenderLayers::layer(LAYER),
        ));
    }
}

/// The middle of a map.
fn middle(a: &ocw_worldstore::world_list::ListedArea) -> Option<(f64, f64)> {
    let rings = a.rings();
    let pts = || rings.iter().flatten();
    let span = |i: usize| pts().fold((f64::MAX, f64::MIN), |s, p| (s.0.min(p[i]), s.1.max(p[i])));
    pts().next()?;
    let mid = |(a, b): (f64, f64)| (a + b) / 2.0;
    Some((mid(span(0)), mid(span(1))))
}

fn turn(
    time: Option<Res<Time>>,
    hung: Res<Hung>,
    still: Option<Res<ocw_render::access::Accessibility>>,
    mut ball: Query<&mut Transform, With<Ball>>,
) {
    let (Ok(mut t), Some(time)) = (ball.single_mut(), time) else {
        return;
    };
    let swing = if still.is_some_and(|a| a.reduced_motion) {
        0.0
    } else {
        SWING * (time.elapsed_secs() / SWING_S * std::f32::consts::TAU).sin()
    };
    let want = Transform {
        rotation: attitude(hung.facing as f32 + swing),
        scale: Vec3::splat(RADIUS / EARTH_RADIUS_KM as f32),
        ..default()
    };
    if *t != want {
        *t = want;
    }
}

/// The ball with longitude `lon` towards the room (−Z).
fn attitude(lon: f32) -> Quat {
    Quat::from_rotation_z(-TILT.to_radians())
        * Quat::from_rotation_x(-NOD.to_radians())
        * Quat::from_rotation_y(std::f32::consts::PI - lon.to_radians())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_client::menu::model::{Action, Page};

    /// Where the maps are looks at the room, north up.
    #[test]
    fn the_maps_look_at_the_room() {
        let v = |lat: f64, lon: f64| attitude(9.0) * Vec3::from(unit(lat, lon).map(|v| v as f32));
        let maps = v(47.0, 9.5);
        assert!(maps.z < -0.8, "{maps}");
        assert!(v(28.3, -16.6).z < -0.6);
        assert!(v(90.0, 0.0).y > 0.8);
        // East is right of west for a rider in the room, who looks along +Z:
        // his right hand is −X.
        assert!(v(47.0, 30.0).x < v(47.0, -10.0).x);
    }

    /// It hangs with the board, its rim follows the row, and the land comes.
    #[test]
    fn it_hangs_while_the_room_is_open() {
        let mut app = App::new();
        app.insert_resource(Time::<()>::default())
            .insert_resource(Assets::<Mesh>::default())
            .insert_resource(Assets::<Image>::default())
            .insert_resource(Assets::<StandardMaterial>::default())
            .insert_resource(WorkshopView {
                open: true,
                ..default()
            });
        build(&mut app);
        let n = |app: &mut App| {
            let w = app.world_mut();
            w.query_filtered::<(), With<WallGlobe>>().iter(w).count()
        };
        app.update();
        assert_eq!(n(&mut app), 0, "the workshop has none");
        app.world_mut().resource_mut::<WorkshopView>().board = Some(default());
        for _ in 0..2000 {
            app.update();
            if app.world().resource::<Hung>().picture.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(n(&mut app), 1);
        assert!(app.world().resource::<Hung>().picture.is_some(), "no land");
        // Its rim is there while the row *Where to ride* has the focus.
        let seen = |app: &mut App| {
            let w = app.world_mut();
            let rim = *w
                .query_filtered::<&Visibility, With<GlobeRim>>()
                .single(w)
                .unwrap();
            rim != Visibility::Hidden
        };
        assert!(!seen(&mut app), "no menu, no focus");
        app.init_resource::<MenuState>();
        let rows = |app: &App| {
            app.world()
                .resource::<MenuState>()
                .menu
                .room_rows()
                .to_vec()
        };
        let act = |app: &mut App, a: Action| {
            app.world_mut().resource_mut::<MenuState>().menu.apply(a);
            app.update();
        };
        act(&mut app, Action::Show(Page::Room));
        let at = |app: &App, r: RoomRow| {
            let i = rows(app).iter().position(|x| *x == Some(r));
            i.expect("the row")
        };
        let i = at(&app, RoomRow::Rooms);
        act(&mut app, Action::Hover(i));
        assert!(!seen(&mut app));
        let i = at(&app, RoomRow::Where);
        act(&mut app, Action::Hover(i));
        assert!(seen(&mut app));
        // Behind the big globe neither it nor the board is drawn.
        let board = app
            .world_mut()
            .spawn((Visibility::default(), ocw_render::room_board::RoomBoard))
            .id();
        for shown in [true, false, true] {
            app.insert_resource(crate::globe::GlobeView { shown, ..default() });
            app.update();
            let w = app.world_mut();
            let globe = *w
                .query_filtered::<&Visibility, With<WallGlobe>>()
                .single(w)
                .unwrap();
            assert_eq!(globe == Visibility::Hidden, shown);
            assert_eq!(*w.get::<Visibility>(board).unwrap(), globe);
        }
        app.world_mut().resource_mut::<WorkshopView>().board = None;
        app.update();
        assert_eq!(n(&mut app), 0);
        assert!(app.world().resource::<Hung>().picture.is_some());
    }
}
