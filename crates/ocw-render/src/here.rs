//! The rider's real place in the world (spec 3.2.9 *Where I am*): a blue
//! pin above the ground with a slender column of light, and on the ground
//! the circle the device is sure of. A sign on the screen, not a thing of
//! the world: no collision, no shadow, and the pin floats above the
//! headroom of a road (spec 4.8.6), so nothing stands in a rider's way.
//! The app writes [`crate::RideView::here`]; nothing here is logged.

use crate::{Ground, RideView};
use bevy::asset::RenderAssetUsages;
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;

/// Where the marker stands. No value in `Debug`: this is the rider's own
/// place, and views get printed.
#[derive(Clone, Copy, PartialEq)]
pub struct HereView {
    /// Drawn metres (x, z); the height is the ground's.
    pub at: [f64; 2],
    /// The radius the device is sure of (m).
    pub accuracy_m: f64,
}

impl std::fmt::Debug for HereView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HereView(kept to this device)")
    }
}

/// The marker's blue, as on the maps everybody knows.
pub const HERE_BLUE: Color = Color::srgb(0.10, 0.45, 0.95);
/// The circle on the maps.
pub const HERE_CIRCLE: Color = Color::srgba(0.10, 0.45, 0.95, 0.22);

/// The pin's point is this far over the ground: above a road's headroom.
const TIP_M: f32 = 4.7;
const COLUMN_M: f32 = 160.0;
/// Up to here the circle is filled; a larger one is only a line, which a
/// hill between two points of it does not hide.
const FILL_M: f64 = 300.0;
/// Over the ground, so that it does not flicker with it (m).
const LIFT_M: f64 = 0.2;
const SPOKES: usize = 72;

pub struct HerePlugin;

impl Plugin for HerePlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<HereEntities>().add_systems(
            Update,
            marker.run_if(|view: Option<Res<RideView>>, previous: Res<HereEntities>| {
                // While off, do not request the mesh or material stores,
                // query transforms, or mark the entity handles as changed.
                previous.ents.is_some()
                    || view.is_some_and(|v| v.here.is_some() && v.look_around.is_none())
            }),
        );
    }
}

#[derive(Resource, Default)]
struct HereEntities {
    /// The pin's root and the circle's entity.
    ents: Option<(Entity, Entity)>,
    circle: Option<Handle<Mesh>>,
    /// The circle as built: centre, radius, whether the ground was there
    /// everywhere, and when (s).
    built: Option<([f64; 2], f64, bool, f32)>,
}

/// The pin above the ground.
#[derive(Component)]
pub struct HerePin;

/// The circle on the ground.
#[derive(Component)]
pub struct HereCircle;

/// Whether the circle is built anew: it moved or changed by more than the
/// eye sees, or a part of the ground was still missing.
fn stale(built: Option<([f64; 2], f64, bool, f32)>, at: [f64; 2], r: f64, now_s: f32) -> bool {
    let Some((c, r0, whole, t)) = built else {
        return true;
    };
    let moved = (at[0] - c[0]).hypot(at[1] - c[1]);
    let changed = moved > (r * 0.03).max(0.4) || (r - r0).abs() > r0 * 0.03;
    (changed && now_s - t > 0.2) || (!whole && now_s - t > 2.0)
}

/// The circle of `r` metres round `at` on the ground, relative to
/// (`at`, `base`): a line at its edge, filled up to [`FILL_M`], and the dot
/// in the middle. `false`: the ground was missing somewhere.
fn circle_mesh(
    ground: &dyn Fn(f64, f64) -> Option<f64>,
    at: [f64; 2],
    base: f64,
    r: f64,
) -> (Mesh, bool) {
    let mut pos: Vec<[f32; 3]> = Vec::new();
    let mut col: Vec<[f32; 4]> = Vec::new();
    let mut idx: Vec<u32> = Vec::new();
    let mut whole = true;
    // A band between two radii.
    let mut band = |r0: f64, r1: f64, lift: f64, colour: [f32; 4]| {
        let first = pos.len() as u32;
        let mut there = Vec::with_capacity(2 * SPOKES);
        for i in 0..SPOKES {
            let (s, c) = (i as f64 / SPOKES as f64 * std::f64::consts::TAU).sin_cos();
            for rr in [r0, r1] {
                let d = [c * rr, s * rr];
                let h = ground(at[0] + d[0], at[1] + d[1]);
                there.push(h.is_some());
                pos.push([
                    d[0] as f32,
                    (h.unwrap_or(base) - base + LIFT_M + lift) as f32,
                    d[1] as f32,
                ]);
                col.push(colour);
            }
        }
        for i in 0..SPOKES {
            let j = (i + 1) % SPOKES;
            let q = [2 * i, 2 * i + 1, 2 * j, 2 * j + 1];
            if q.iter().all(|k| there[*k]) {
                let [a, b, c, d] = q.map(|k| first + k as u32);
                idx.extend([a, c, b, b, c, d]);
            } else {
                whole = false;
            }
        }
    };
    let blue = |a: f32| {
        let c = HERE_BLUE.to_linear();
        [c.red, c.green, c.blue, a]
    };
    if r <= FILL_M {
        let n = ((r / 4.0).ceil() as usize).clamp(2, 14);
        for i in 0..n {
            let at = |k: usize| r * k as f64 / n as f64;
            band(at(i), at(i + 1), 0.0, blue(0.18));
        }
    }
    let line = (r * 0.012).clamp(0.25, 12.0);
    band((r - line).max(0.0), r, 0.02, blue(0.85));
    band(0.0, 0.8, 0.04, [1.0, 1.0, 1.0, 0.95]);
    band(0.0, 0.6, 0.06, blue(1.0));
    let n = pos.len();
    let mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, pos)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]; n])
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, col)
    .with_inserted_indices(Indices::U32(idx));
    (mesh, whole)
}

fn material(colour: Color) -> StandardMaterial {
    StandardMaterial {
        base_color: colour,
        unlit: true,
        fog_enabled: false,
        cull_mode: None,
        alpha_mode: if colour.alpha() < 1.0 {
            AlphaMode::Blend
        } else {
            AlphaMode::Opaque
        },
        ..default()
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn marker(
    mut commands: Commands,
    view: Option<Res<RideView>>,
    ground: Option<Res<Ground>>,
    time: Res<Time>,
    mut ents: ResMut<HereEntities>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
    mut at: Query<&mut Transform, Or<(With<HerePin>, With<HereCircle>)>>,
) {
    // Where the marker is, and the ground there; the ground not loaded: no
    // marker (the maps still have the dot).
    let now = view
        .as_ref()
        // Standing in it, looking around: the sign would hide the world.
        .filter(|v| v.look_around.is_none())
        .and_then(|v| v.here)
        .zip(ground.as_ref())
        .and_then(|(h, g)| Some((h, (g.0)(h.at[0], h.at[1])?)));
    let Some((h, y)) = now else {
        if let Some((a, b)) = ents.ents.take() {
            commands.entity(a).despawn();
            commands.entity(b).despawn();
        }
        ents.circle = None;
        ents.built = None;
        return;
    };
    let (Some(mut meshes), Some(mut materials), Some(ground)) = (meshes, materials, ground) else {
        return;
    };
    let foot = Vec3::new(h.at[0] as f32, y as f32, h.at[1] as f32);
    let r = h.accuracy_m.max(1.0);
    let now_s = time.elapsed_secs();
    let rebuilt = stale(ents.built, h.at, r, now_s).then(|| {
        let (mesh, whole) = circle_mesh(&*ground.0, h.at, y, r);
        ents.built = Some((h.at, r, whole, now_s));
        mesh
    });
    let (pin, circle) = match ents.ents {
        Some(e) => {
            if let (Some(m), Some(id)) = (rebuilt, ents.circle.clone()) {
                let _ = meshes.insert(id.id(), m);
                if let Ok(mut t) = at.get_mut(e.1) {
                    *t = Transform::from_translation(foot);
                }
            }
            e
        }
        None => {
            let Some(m) = rebuilt else { return };
            let mesh = meshes.add(m);
            ents.circle = Some(mesh.clone());
            let circle = commands
                .spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(materials.add(StandardMaterial {
                        alpha_mode: AlphaMode::Blend,
                        depth_bias: 4.0,
                        ..material(Color::WHITE)
                    })),
                    Transform::from_translation(foot),
                    // Its mesh changes under the same handle.
                    bevy::camera::visibility::NoFrustumCulling,
                    NotShadowCaster,
                    HereCircle,
                ))
                .id();
            let blue = materials.add(material(HERE_BLUE));
            let white = materials.add(material(Color::WHITE));
            let light = materials.add(material(HERE_BLUE.with_alpha(0.38)));
            let pin = commands
                .spawn((
                    Transform::from_translation(foot),
                    Visibility::default(),
                    HerePin,
                ))
                .with_children(|p| {
                    let mut part = |mesh: Mesh, m: &Handle<StandardMaterial>, t: Transform| {
                        p.spawn((
                            Mesh3d(meshes.add(mesh)),
                            MeshMaterial3d(m.clone()),
                            t,
                            NotShadowCaster,
                        ));
                    };
                    let up = |y: f32| Transform::from_xyz(0.0, TIP_M + y, 0.0);
                    part(
                        Cone::new(1.12, 2.6).mesh().resolution(24).build(),
                        &blue,
                        up(1.3).with_rotation(Quat::from_rotation_x(std::f32::consts::PI)),
                    );
                    part(Sphere::new(1.3).mesh().uv(24, 16), &blue, up(3.1));
                    // The white dot of a map's pin, seen from every side.
                    part(
                        Cylinder::new(1.36, 0.5).mesh().resolution(24).build(),
                        &white,
                        up(3.1),
                    );
                    part(
                        Cylinder::new(0.22, COLUMN_M).mesh().resolution(10).build(),
                        &light,
                        up(4.4 + COLUMN_M / 2.0),
                    );
                })
                .id();
            ents.ents = Some((pin, circle));
            (pin, circle)
        }
    };
    let _ = circle;
    if let Ok(mut t) = at.get_mut(pin)
        && t.translation != foot
    {
        t.translation = foot;
    }
}

/// A map's node for the place: `true` the dot, `false` the circle.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct HereMapPart(pub bool);

/// The dot's side on a map (UI px).
pub const HERE_DOT_PX: f32 = 14.0;

/// What a map shows of the place at `s` (points) with the circle's radius
/// `r` (points): the two boxes (left, top, side), `None` where there is
/// nothing to see.
pub fn map_boxes(s: [f32; 2], r: f32, size: [f32; 2]) -> [Option<[f32; 3]>; 2] {
    let d = HERE_DOT_PX;
    let inside = s[0] > 0.0 && s[1] > 0.0 && s[0] < size[0] && s[1] < size[1];
    // (The circle reaches the map, is more than the dot, and its edge is
    // not all outside it.)
    let near = [
        s[0].clamp(0.0, size[0]) - s[0],
        s[1].clamp(0.0, size[1]) - s[1],
    ];
    let reaches = near[0].hypot(near[1]) < r && r > d / 2.0 && r < 4000.0;
    [
        inside.then_some([s[0] - d / 2.0, s[1] - d / 2.0, d]),
        reaches.then_some([s[0] - r, s[1] - r, 2.0 * r]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .add_plugins(HerePlugin);
        app.insert_resource(RideView::new(ocw_world::Route::test_loop()));
        app.insert_resource(Ground(std::sync::Arc::new(|x, _| {
            (x < 50.0).then_some(100.0 + x * 0.1)
        })));
        app
    }

    fn count(app: &mut App) -> (usize, usize) {
        let w = app.world_mut();
        (
            w.query::<&HerePin>().iter(w).count(),
            w.query::<&HereCircle>().iter(w).count(),
        )
    }

    #[test]
    fn the_marker_stands_on_the_ground_moves_and_goes() {
        let mut app = app();
        app.update();
        assert_eq!(count(&mut app), (0, 0));
        let at = |app: &mut App, x: f64| {
            app.world_mut().resource_mut::<RideView>().here = Some(HereView {
                at: [x, 5.0],
                accuracy_m: 12.0,
            });
            app.update();
            app.update();
        };
        at(&mut app, 10.0);
        assert_eq!(count(&mut app), (1, 1));
        let w = app.world_mut();
        let t = w.query::<(&HerePin, &Transform)>().single(w).unwrap().1;
        assert_eq!(t.translation, Vec3::new(10.0, 101.0, 5.0));
        // Nothing of the pin is within a road's headroom.
        const { assert!(TIP_M > 4.5) };
        at(&mut app, 20.0);
        let w = app.world_mut();
        let t = w.query::<(&HerePin, &Transform)>().single(w).unwrap().1;
        assert_eq!(t.translation, Vec3::new(20.0, 102.0, 5.0));
        // No ground there (yet): nothing hangs in the air.
        at(&mut app, 80.0);
        assert_eq!(count(&mut app), (0, 0));
        at(&mut app, 10.0);
        assert_eq!(count(&mut app), (1, 1));
        app.world_mut().resource_mut::<RideView>().here = None;
        app.update();
        assert_eq!(count(&mut app), (0, 0));
    }

    #[test]
    fn the_circle_lies_on_the_ground_and_is_as_wide_as_told() {
        let hill = |x: f64, z: f64| Some(200.0 + 0.3 * x - 0.1 * z);
        let (m, whole) = circle_mesh(&hill, [100.0, 40.0], 226.0, 35.0);
        assert!(whole);
        let pos = m
            .attribute(Mesh::ATTRIBUTE_POSITION)
            .and_then(|a| a.as_float3())
            .unwrap();
        let mut far = 0f64;
        for p in pos {
            let (x, z) = (f64::from(p[0]), f64::from(p[2]));
            let lift = f64::from(p[1]) + 226.0 - hill(x + 100.0, z + 40.0).unwrap();
            assert!((0.15..0.3).contains(&lift), "{lift}");
            far = far.max(x.hypot(z));
        }
        assert!((far - 35.0).abs() < 0.01, "{far}");
        // Where the ground is missing nothing is drawn, and it is tried
        // again.
        let half = |x: f64, _: f64| (x < 100.0).then_some(200.0);
        let (m, whole) = circle_mesh(&half, [100.0, 40.0], 200.0, 5000.0);
        assert!(!whole);
        assert!(m.indices().unwrap().len() < 6 * SPOKES * 3);
        assert!(!stale(
            Some(([0.0; 2], 9.0, true, 0.0)),
            [0.1, 0.0],
            9.0,
            9.0
        ));
        assert!(stale(
            Some(([0.0; 2], 9.0, true, 0.0)),
            [2.0, 0.0],
            9.0,
            9.0
        ));
        assert!(stale(Some(([0.0; 2], 9.0, false, 0.0)), [0.0; 2], 9.0, 9.0));
    }

    #[test]
    fn the_map_shows_the_dot_and_the_circle() {
        let size = [200.0, 200.0];
        let [dot, circle] = map_boxes([100.0, 60.0], 30.0, size);
        assert_eq!(dot, Some([93.0, 53.0, 14.0]));
        assert_eq!(circle, Some([70.0, 30.0, 60.0]));
        // A circle smaller than the dot; a place off the map whose circle
        // reaches in; far off.
        assert_eq!(map_boxes([100.0, 60.0], 3.0, size)[1], None);
        let [dot, circle] = map_boxes([230.0, 60.0], 50.0, size);
        assert!(dot.is_none() && circle.is_some());
        assert_eq!(map_boxes([330.0, 60.0], 50.0, size), [None, None]);
    }

    #[test]
    fn a_printed_view_does_not_tell_the_place() {
        let h = HereView {
            at: [1234.5, 6789.5],
            accuracy_m: 4.0,
        };
        assert!(!format!("{h:?}").contains("1234"));
    }
}
