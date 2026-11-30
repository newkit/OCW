//! "Road closed" barriers at the ends of live closures (spec 14 Phase 18,
//! 18D: "a 'Road closed' sign stands at its ends"; 18L; decided
//! 2026-11-30: "the road closed barrier should be placed on the road, but
//! such that you can ride around if you want"): the client places them
//! ([`ocw_sim::traffic::live::closure_signs`]) on the carriageway where
//! traffic would enter a closed direction, and they are drawn here from
//! [`RideView::closure_signs`].
//!
//! The look is our own, generic one: red and white striped boards on legs
//! across the road with a steady amber lamp at each end, and over the
//! board on the side traffic keeps to a round sign on a post – a red ring
//! on a white field, the common shape for "no vehicles". The middle of the
//! road stays free ([`ocw_sim::traffic::live::CLOSURE_GAP_M`]): riders may
//! ride a closed road (only the cars are kept off), and their line goes
//! through the gap.

use bevy::prelude::*;

use crate::{RideView, to_vec3};

/// A barrier as the renderer sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClosureSignView {
    /// The middle of the road at the barrier (local metres, y up: the
    /// road's height).
    pub pos: [f64; 3],
    /// The way its face looks (unit, x, z): towards the traffic coming.
    pub facing: [f64; 2],
    /// The boards across the road, each (from, to) along the barrier's
    /// local x – m right of the centreline for the traffic coming, which
    /// is the barrier's +x – (`None`: no second board).
    pub boards: [Option<(f32, f32)>; 2],
    /// Where the sign's post stands along local x.
    pub post: f32,
}

/// The barrier's measures (m).
pub const POST_H: f32 = 2.15;
pub const POST_R: f32 = 0.035;
pub const DISC_R: f32 = 0.42;
pub const DISC_T: f32 = 0.025;
/// The white field inside the red ring.
pub const FIELD_R: f32 = 0.31;
pub const DISC_Y: f32 = 1.72;
pub const BOARD_H: f32 = 0.24;
pub const BOARD_Y: f32 = 0.95;
pub const BOARD_T: f32 = 0.03;
/// The stripes are about this wide (m), an odd number per board so both
/// ends are red.
pub const STRIPE_W: f32 = 0.35;
pub const LEG_W: f32 = 0.05;
pub const LAMP_R: f32 = 0.08;
/// The barrier's depth along the road (m): everything stays within
/// ±this of its line.
pub const DEPTH_M: f32 = 0.1;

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

/// The kinds of pieces a barrier is made of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    Post,
    /// The red ring (front) …
    Disc,
    /// … the white field on it …
    Field,
    /// … the grey back.
    Back,
    RedStripe,
    WhiteStripe,
    Leg,
    Lamp,
}

#[cfg(test)]
impl Piece {
    /// Half its size before the piece's own scale (x, y, z in the
    /// barrier's frame, after its rotation).
    fn half(self) -> Vec3 {
        match self {
            Piece::Post => Vec3::new(POST_R, POST_H / 2.0, POST_R),
            Piece::Disc | Piece::Back => Vec3::new(DISC_R, DISC_R, DISC_T / 2.0),
            Piece::Field => Vec3::new(FIELD_R, FIELD_R, 0.005),
            // Unit cubes, scaled.
            Piece::RedStripe | Piece::WhiteStripe | Piece::Leg => Vec3::splat(0.5),
            Piece::Lamp => Vec3::splat(LAMP_R),
        }
    }
}

/// The meshes and materials shared by every barrier.
#[derive(Clone)]
struct Parts {
    post: Handle<Mesh>,
    disc: Handle<Mesh>,
    field: Handle<Mesh>,
    cube: Handle<Mesh>,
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
            post: meshes.add(Cylinder::new(POST_R, POST_H).mesh().resolution(10)),
            disc: meshes.add(Cylinder::new(DISC_R, DISC_T).mesh().resolution(32)),
            field: meshes.add(Cylinder::new(FIELD_R, 0.01).mesh().resolution(32)),
            cube: meshes.add(Cuboid::new(1.0, 1.0, 1.0)),
            lamp: meshes.add(Sphere::new(LAMP_R).mesh().uv(12, 8)),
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

    fn of(&self, p: Piece) -> (Handle<Mesh>, Handle<StandardMaterial>) {
        match p {
            Piece::Post => (self.post.clone(), self.grey.clone()),
            Piece::Disc => (self.disc.clone(), self.red.clone()),
            Piece::Field => (self.field.clone(), self.white.clone()),
            Piece::Back => (self.disc.clone(), self.grey.clone()),
            Piece::RedStripe => (self.cube.clone(), self.red.clone()),
            Piece::WhiteStripe => (self.cube.clone(), self.white.clone()),
            Piece::Leg => (self.cube.clone(), self.grey.clone()),
            Piece::Lamp => (self.lamp.clone(), self.amber.clone()),
        }
    }
}

/// The barrier's turn about y: its face (local +z) looks along `facing`
/// (and its +x is then the right of the traffic coming).
pub fn sign_rotation(facing: [f64; 2]) -> Quat {
    Quat::from_rotation_y((facing[0] as f32).atan2(facing[1] as f32))
}

/// The pieces of one barrier in its own frame (local +z: the face; x
/// across the road, as [`ClosureSignView::boards`]).
fn layout(v: &ClosureSignView) -> Vec<(Piece, Transform)> {
    // Discs lie in x / y with their axis along z.
    let upright = Quat::from_rotation_x(std::f32::consts::FRAC_PI_2);
    let mut out = vec![
        (
            Piece::Post,
            Transform::from_xyz(v.post, POST_H / 2.0, -0.03),
        ),
        (
            Piece::Disc,
            Transform::from_xyz(v.post, DISC_Y, 0.0).with_rotation(upright),
        ),
        (
            Piece::Field,
            Transform::from_xyz(v.post, DISC_Y, 0.016).with_rotation(upright),
        ),
        // The sign's back: plain grey metal, as seen by the traffic leaving.
        (
            Piece::Back,
            Transform::from_xyz(v.post, DISC_Y, -0.016).with_rotation(upright),
        ),
    ];
    let leg_h = BOARD_Y + BOARD_H / 2.0;
    for (a, b) in v.boards.iter().flatten().copied() {
        let len = (b - a).max(0.0);
        let n = ((len / STRIPE_W).round() as usize).max(1) | 1;
        let w = len / n as f32;
        for i in 0..n {
            let x = a + w * (i as f32 + 0.5);
            let piece = if i % 2 == 0 {
                Piece::RedStripe
            } else {
                Piece::WhiteStripe
            };
            out.push((
                piece,
                Transform::from_xyz(x, BOARD_Y, 0.04).with_scale(Vec3::new(w, BOARD_H, BOARD_T)),
            ));
        }
        for x in [a + LAMP_R, b - LAMP_R] {
            out.push((
                Piece::Leg,
                Transform::from_xyz(x, leg_h / 2.0, 0.0).with_scale(Vec3::new(LEG_W, leg_h, LEG_W)),
            ));
            out.push((Piece::Lamp, Transform::from_xyz(x, leg_h + LAMP_R, 0.0)));
        }
    }
    out
}

/// A piece's box in the barrier's frame (min, max).
#[cfg(test)]
fn bounds(piece: Piece, tf: &Transform) -> (Vec3, Vec3) {
    let h = piece.half() * tf.scale;
    // The discs are turned upright: their half sizes above are already
    // given in the turned frame.
    (tf.translation - h, tf.translation + h)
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
    let mut roots = Vec::with_capacity(wanted.len());
    for s in wanted {
        let pieces = layout(s);
        let root = commands
            .spawn((
                Transform::from_translation(to_vec3(s.pos)).with_rotation(sign_rotation(s.facing)),
                Visibility::Visible,
                ClosureSign,
            ))
            .with_children(|c| {
                for (piece, tf) in &pieces {
                    let (mesh, mat) = parts.of(*piece);
                    c.spawn((Mesh3d(mesh), MeshMaterial3d(mat), *tf));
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

    fn view(boards: [Option<(f32, f32)>; 2], post: f32) -> ClosureSignView {
        ClosureSignView {
            pos: [0.0; 3],
            facing: [0.0, 1.0],
            boards,
            post,
        }
    }

    #[test]
    fn the_face_turns_to_the_traffic_and_x_is_its_right() {
        for f in [[1.0, 0.0], [0.0, 1.0], [-1.0, 0.0], [0.6, -0.8]] {
            let r = sign_rotation(f);
            let z = r * Vec3::Z;
            assert!((z.x - f[0] as f32).abs() < 1e-5 && (z.z - f[1] as f32).abs() < 1e-5);
            assert!(z.y.abs() < 1e-6);
            // The traffic comes along d = −facing; its right in x / z is
            // (−d_z, d_x) = (f_z, −f_x): the barrier's +x.
            let x = r * Vec3::X;
            assert!((x.x - f[1] as f32).abs() < 1e-5 && (x.z + f[0] as f32).abs() < 1e-5);
        }
    }

    #[test]
    fn the_barrier_stays_within_its_footprint_and_leaves_the_gap() {
        // A 7 m road closed both ways (right-hand traffic): boards from
        // the edges to 0.8 m off the middle, the post on the right one;
        // a narrow road closed one way: one short board; left-hand
        // traffic: mirrored.
        for (boards, post) in [
            ([Some((0.8, 3.5)), Some((-3.5, -0.8))], 2.15),
            ([Some((0.8, 1.3)), None], 1.05),
            ([Some((-3.5, -0.8)), None], -2.15),
        ] {
            let v = view(boards, post);
            let pieces = layout(&v);
            let spans: Vec<(f32, f32)> = boards.iter().flatten().copied().collect();
            for (piece, tf) in &pieces {
                let (lo, hi) = bounds(*piece, tf);
                // Within a board's span (the post's sign over its board),
                // never in the gap.
                let inside = spans
                    .iter()
                    .any(|&(a, b)| lo.x >= a - DISC_R - 1e-4 && hi.x <= b + DISC_R + 1e-4);
                assert!(inside, "{piece:?} at {lo}..{hi} outside {spans:?}");
                if !matches!(
                    piece,
                    Piece::Post | Piece::Disc | Piece::Field | Piece::Back
                ) {
                    assert!(
                        spans
                            .iter()
                            .any(|&(a, b)| lo.x >= a - 1e-4 && hi.x <= b + 1e-4),
                        "{piece:?} reaches out of its board"
                    );
                }
                // Thin along the road, on the ground, under the sign's top.
                assert!(lo.z >= -DEPTH_M && hi.z <= DEPTH_M, "{piece:?} depth");
                assert!(lo.y >= -1e-4 && hi.y <= POST_H + 0.1, "{piece:?} height");
            }
            // The post stands on a board.
            assert!(spans.iter().any(|&(a, b)| post > a && post < b));
            // Each board: odd stripes, red at both ends, two legs, two
            // lamps.
            let stripes = pieces
                .iter()
                .filter(|(p, _)| matches!(p, Piece::RedStripe | Piece::WhiteStripe))
                .count();
            let reds = pieces
                .iter()
                .filter(|(p, _)| *p == Piece::RedStripe)
                .count();
            assert_eq!(reds * 2, stripes + spans.len());
            let legs = pieces.iter().filter(|(p, _)| *p == Piece::Leg).count();
            let lamps = pieces.iter().filter(|(p, _)| *p == Piece::Lamp).count();
            assert_eq!((legs, lamps), (2 * spans.len(), 2 * spans.len()));
        }
        // The white field in front of the red ring, the grey back behind.
        let pieces = layout(&view([Some((0.8, 3.5)), None], 2.15));
        let at = |k: Piece| pieces.iter().find(|(p, _)| *p == k).unwrap().1.translation;
        assert!(at(Piece::Field).z > at(Piece::Disc).z);
        assert!(at(Piece::Back).z < at(Piece::Disc).z);
        const { assert!(FIELD_R < DISC_R && DISC_Y + DISC_R < POST_H + 0.1) };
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
                boards: [Some((0.8, 3.5)), Some((-3.5, -0.8))],
                post: 2.15,
            },
            ClosureSignView {
                pos: [-30.0, 2.0, 0.0],
                facing: [0.0, -1.0],
                boards: [Some((0.8, 2.0)), None],
                post: 1.4,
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
