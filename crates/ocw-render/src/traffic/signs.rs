//! "Road closed" signs at the ends of live closures (spec 14 Phase 18, 18D:
//! "a 'Road closed' sign stands at its ends"; 18L): the client places them
//! ([`ocw_sim::traffic::live::closure_signs`]) on the verge where traffic
//! would enter a closed direction, and they are drawn here from
//! [`RideView::closure_signs`].
//!
//! The look is our own, generic one: a round sign on a post – a red ring
//! on a white field, the common shape for "no vehicles" – over a red and
//! white striped barrier board on two legs with a steady amber lamp. It
//! stands beside the road, never in a lane: riders may ride a closed road
//! (only the cars are kept off).

use bevy::prelude::*;

use crate::{RideView, to_vec3};

/// A sign as the renderer sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClosureSignView {
    /// Its foot (local metres, y up: the road's height).
    pub pos: [f64; 3],
    /// The way its face looks (unit, x, z): towards the traffic coming.
    pub facing: [f64; 2],
}

/// The sign's measures (m).
pub const POST_H: f32 = 2.15;
pub const DISC_R: f32 = 0.42;
/// The white field inside the red ring.
pub const FIELD_R: f32 = 0.31;
pub const DISC_Y: f32 = 1.72;
pub const BOARD_W: f32 = 1.4;
pub const BOARD_H: f32 = 0.24;
pub const BOARD_Y: f32 = 0.95;
/// Red and white stripes on the board.
pub const STRIPES: usize = 7;

pub struct ClosureSignsPlugin;

impl Plugin for ClosureSignsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Drawn>()
            .add_systems(PostUpdate, sync_signs);
    }
}

/// What is drawn: the views and their root entities.
#[derive(Resource, Default)]
struct Drawn {
    views: Vec<ClosureSignView>,
    roots: Vec<Entity>,
    parts: Option<Parts>,
}

#[derive(Component)]
struct ClosureSign;

/// The meshes and materials shared by every sign.
#[derive(Clone)]
struct Parts {
    post: Handle<Mesh>,
    disc: Handle<Mesh>,
    field: Handle<Mesh>,
    stripe: Handle<Mesh>,
    leg: Handle<Mesh>,
    lamp: Handle<Mesh>,
    grey: Handle<StandardMaterial>,
    red: Handle<StandardMaterial>,
    white: Handle<StandardMaterial>,
    amber: Handle<StandardMaterial>,
}

impl Parts {
    fn new(meshes: &mut Assets<Mesh>, materials: &mut Assets<StandardMaterial>) -> Self {
        let paint = |c: Color, materials: &mut Assets<StandardMaterial>| {
            materials.add(StandardMaterial {
                base_color: c,
                perceptual_roughness: 0.55,
                ..default()
            })
        };
        Self {
            post: meshes.add(Cylinder::new(0.035, POST_H).mesh().resolution(10)),
            disc: meshes.add(Cylinder::new(DISC_R, 0.025).mesh().resolution(32)),
            field: meshes.add(Cylinder::new(FIELD_R, 0.01).mesh().resolution(32)),
            stripe: meshes.add(Cuboid::new(BOARD_W / STRIPES as f32, BOARD_H, 0.03)),
            leg: meshes.add(Cuboid::new(0.05, BOARD_Y + BOARD_H / 2.0, 0.05)),
            lamp: meshes.add(Sphere::new(0.08).mesh().uv(12, 8)),
            grey: paint(Color::srgb(0.55, 0.56, 0.58), materials),
            red: paint(Color::srgb(0.78, 0.06, 0.06), materials),
            white: paint(Color::srgb(0.95, 0.95, 0.93), materials),
            amber: materials.add(StandardMaterial {
                base_color: Color::srgb(1.0, 0.62, 0.1),
                emissive: LinearRgba::rgb(6.0, 3.0, 0.4),
                ..default()
            }),
        }
    }
}

/// The sign's turn about y: its face (local +z) looks along `facing`.
pub fn sign_rotation(facing: [f64; 2]) -> Quat {
    Quat::from_rotation_y((facing[0] as f32).atan2(facing[1] as f32))
}

/// The parts of one sign in its own frame (local +z: the face; x across):
/// (mesh, material, transform).
fn layout(p: &Parts) -> Vec<(Handle<Mesh>, Handle<StandardMaterial>, Transform)> {
    // Discs lie in x / y with their axis along z.
    let upright = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let mut out = vec![
        (
            p.post.clone(),
            p.grey.clone(),
            Transform::from_xyz(0.0, POST_H / 2.0, -0.03),
        ),
        (
            p.disc.clone(),
            p.red.clone(),
            Transform::from_xyz(0.0, DISC_Y, 0.0).with_rotation(upright),
        ),
        (
            p.field.clone(),
            p.white.clone(),
            Transform::from_xyz(0.0, DISC_Y, 0.016).with_rotation(upright),
        ),
    ];
    let w = BOARD_W / STRIPES as f32;
    for i in 0..STRIPES {
        let x = -BOARD_W / 2.0 + w * (i as f32 + 0.5);
        let m = if i % 2 == 0 { &p.red } else { &p.white };
        out.push((
            p.stripe.clone(),
            m.clone(),
            Transform::from_xyz(x, BOARD_Y, 0.04),
        ));
    }
    let leg_h = BOARD_Y + BOARD_H / 2.0;
    for x in [-BOARD_W / 2.0 + 0.06, BOARD_W / 2.0 - 0.06] {
        out.push((
            p.leg.clone(),
            p.grey.clone(),
            Transform::from_xyz(x, leg_h / 2.0, 0.0),
        ));
    }
    out.push((
        p.lamp.clone(),
        p.amber.clone(),
        Transform::from_xyz(-BOARD_W / 2.0 + 0.06, leg_h + 0.08, 0.0),
    ));
    // The sign's back: plain grey metal, as seen by the traffic leaving.
    out.push((
        p.disc.clone(),
        p.grey.clone(),
        Transform::from_xyz(0.0, DISC_Y, -0.016).with_rotation(upright),
    ));
    out
}

fn sync_signs(
    mut commands: Commands,
    view: Option<Res<RideView>>,
    mut drawn: ResMut<Drawn>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    let wanted: &[ClosureSignView] = view.as_deref().map_or(&[], |v| &v.closure_signs);
    if wanted == drawn.views.as_slice() {
        return;
    }
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    for e in drawn.roots.drain(..) {
        commands.entity(e).despawn();
    }
    let parts = drawn
        .parts
        .get_or_insert_with(|| Parts::new(&mut meshes, &mut materials))
        .clone();
    let pieces = layout(&parts);
    let mut roots = Vec::with_capacity(wanted.len());
    for s in wanted {
        let root = commands
            .spawn((
                Transform::from_translation(to_vec3(s.pos)).with_rotation(sign_rotation(s.facing)),
                Visibility::Visible,
                ClosureSign,
            ))
            .with_children(|c| {
                for (mesh, mat, tf) in &pieces {
                    c.spawn((Mesh3d(mesh.clone()), MeshMaterial3d(mat.clone()), *tf));
                }
            })
            .id();
        roots.push(root);
    }
    drawn.roots = roots;
    drawn.views = wanted.to_vec();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_face_turns_to_the_traffic() {
        for f in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.6, -0.8]] {
            let z = sign_rotation(f) * Vec3::Z;
            assert!((z.x - f[0] as f32).abs() < 1e-5 && (z.z - f[1] as f32).abs() < 1e-5);
            assert!(z.y.abs() < 1e-6);
        }
    }

    #[test]
    fn the_sign_stays_within_its_footprint_and_the_field_lies_on_the_ring() {
        let mut meshes = Assets::<Mesh>::default();
        let mut materials = Assets::<StandardMaterial>::default();
        let parts = Parts::new(&mut meshes, &mut materials);
        let pieces = layout(&parts);
        // Post, ring, field, the stripes, two legs, the lamp, the back.
        assert_eq!(pieces.len(), 3 + STRIPES + 4);
        for (_, _, tf) in &pieces {
            // Nothing reaches further across than half the board (it
            // stands on the verge, out of the lanes) or below the ground.
            assert!(tf.translation.x.abs() <= BOARD_W / 2.0);
            assert!(tf.translation.y > 0.0);
        }
        // The white field in front of the red ring, smaller.
        let ring = pieces[1].2.translation;
        let field = pieces[2].2.translation;
        assert!(field.z > ring.z && (field.y - ring.y).abs() < 1e-6);
        const { assert!(FIELD_R < DISC_R && DISC_Y + DISC_R < POST_H + 0.1) };
        // The board's stripes alternate red and white, red at both ends.
        let stripes = &pieces[3..3 + STRIPES];
        assert_eq!(stripes[0].1, parts.red);
        assert_eq!(stripes[1].1, parts.white);
        assert_eq!(stripes[STRIPES - 1].1, parts.red);
        // The back is grey and behind the ring.
        let back = pieces.last().unwrap();
        assert_eq!(back.1, parts.grey);
        assert!(back.2.translation.z < ring.z);
    }

    #[test]
    fn signs_follow_the_view() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .add_plugins(ClosureSignsPlugin);
        let mut view = RideView::new(ocw_world::Route::test_loop());
        view.closure_signs = vec![
            ClosureSignView {
                pos: [10.0, 5.0, 20.0],
                facing: [1.0, 0.0],
            },
            ClosureSignView {
                pos: [-30.0, 2.0, 0.0],
                facing: [0.0, -1.0],
            },
        ];
        app.insert_resource(view);
        app.update();
        let count = |app: &mut App| {
            app.world_mut()
                .query_filtered::<&Transform, With<ClosureSign>>()
                .iter(app.world())
                .map(|t| t.translation)
                .collect::<Vec<_>>()
        };
        let at = count(&mut app);
        assert_eq!(at.len(), 2);
        assert!(at.contains(&Vec3::new(10.0, 5.0, 20.0)));
        // Lifted: gone.
        app.world_mut()
            .resource_mut::<RideView>()
            .closure_signs
            .clear();
        app.update();
        assert!(count(&mut app).is_empty());
    }
}
