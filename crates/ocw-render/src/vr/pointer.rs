//! The VR menu's laser pointer in both headset apps (spec 14 Phase 14, 14I
//! *Sticks everywhere*, stage 2 of the decision of 2026-12-20).
//!
//! While the menu is open, a thin ray leaves the pointing hand's aim pose
//! (the right controller; the left one once its trigger was pulled last –
//! `ocw_xr::pointer::ActiveHand`) and a dot sits where it meets the menu's
//! panel ([`VrPanel`]: WebXR's panel and the desktop's, [`super::panel`]).
//! The dot on a row or tile moves the focus there (the highlight), the
//! trigger clicks it, a drag along a value row steps its value, a pull on
//! a ‹ / › arrow steps once; on the globe ([`VrPointerGlobe`]) the trigger
//! grabs and turns it and a short pull picks the point under the dot
//! (`ocw_ui::globe` reads [`VrPointer::globe`]).
//!
//! The backends write the world rays into [`VrSession::aim`] each frame
//! (the desktop's OpenXR `aim` poses through the rig, WebXR's
//! `targetRaySpace` through its reference space); everything else is
//! here, one path for both apps, its maths in `ocw_xr::pointer`
//! (unit-tested there). `--vr-sim` has no hands: [`VrPointer::sim_uv`]
//! aims a simulated right hand at a point of the panel (`vr aim U V`).

use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::transform::TransformSystems;
use ocw_xr::pointer::{
    self, ActiveHand, GlobeGrab, Hand, LaserPointer, PanelLayout, PointerEvent, Ray, Target,
};

use super::{VR_LAYER, VrSession};
use crate::menu::{MenuPanelBoxes, MenuPointer, MenuPointerEvent, MenuView};

/// A panel the pointer points at: its size in the world (m, at scale 1)
/// and its picture's pixels (the menu's UI camera's target).
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct VrPanel {
    pub size_m: Vec2,
    pub px: Vec2,
}

impl VrPanel {
    /// The menu's panel (`ocw_xr::pointer::MENU_PANEL_*`).
    pub fn menu() -> Self {
        let [w, h] = pointer::menu_panel_size_m();
        let [pw, ph] = pointer::MENU_PANEL_PX;
        Self {
            size_m: Vec2::new(w, h),
            px: Vec2::new(pw as f32, ph as f32),
        }
    }
}

/// The globe's picture on the menu (the UI node `ocw_ui::globe` shows its
/// camera's image in).
#[derive(Component, Debug, Default)]
pub struct VrPointerGlobe;

/// The ray's and the dot's meshes.
#[derive(Component)]
struct VrRay;

#[derive(Component)]
struct VrDot;

/// The ray's length when it misses the panel (m).
pub const RAY_MISS_M: f32 = 1.2;
/// The ray's radius and the dot's (m).
const RAY_RADIUS_M: f32 = 0.002;
const DOT_RADIUS_M: f32 = 0.009;

/// The pointer's state (both apps; `ocw_ui::globe` reads [`Self::globe`]).
#[derive(Resource, Debug, Default)]
pub struct VrPointer {
    machine: LaserPointer,
    hands: ActiveHand,
    /// The hand whose ray is on the panel this frame (`None`: no ray on
    /// it – the menu closed, no aim pose, pointing elsewhere).
    pub hand: Option<Hand>,
    /// What the dot is on.
    pub target: Option<Target>,
    /// The globe under the dot or grabbed.
    pub globe: Option<GlobeGrab>,
    /// The trigger holds (the dot drawn larger).
    pub down: bool,
    /// The dot in the world.
    pub dot: Option<Vec3>,
    /// `--vr-sim`: a simulated right hand aims at this point of the panel
    /// (UV, 0 … 1 from the top left; `vr aim U V`) while no backend writes
    /// a ray.
    pub sim_uv: Option<[f32; 2]>,
    /// Clicks and value steps so far (status, tests).
    pub clicks: u32,
    pub steps: u32,
}

impl VrPointer {
    /// One line for `vr status` and the page's JSON.
    pub fn line(&self) -> String {
        let Some(hand) = self.hand else {
            return "off the menu".into();
        };
        let on = match self.target {
            Some(Target::Row(i)) => format!("row {i}"),
            Some(Target::Arrow(i, d)) => {
                format!("row {i}'s {} arrow", if d < 0 { "left" } else { "right" })
            }
            Some(Target::Globe([u, v])) => format!("the globe at ({u:.2}, {v:.2})"),
            _ => "the panel".into(),
        };
        format!(
            "{} hand on {on}{} ({} clicks, {} steps)",
            hand.name(),
            if self.down { ", trigger held" } else { "" },
            self.clicks,
            self.steps
        )
    }
}

/// The pointer runs in this set (PostUpdate, after the transforms): a
/// backend that places its panel after the transforms (WebXR) does so
/// before it.
#[derive(SystemSet, Debug, Clone, PartialEq, Eq, Hash)]
pub struct VrPointerSet;

pub fn plugin(app: &mut App) {
    app.init_resource::<VrPointer>()
        .add_systems(Update, spawn_parts)
        .add_systems(
            PostUpdate,
            point
                .in_set(VrPointerSet)
                .after(TransformSystems::Propagate)
                .before(bevy::camera::visibility::VisibilitySystems::UpdateFrusta),
        );
}

/// The ray and the dot (once, where meshes exist: not in headless tests).
fn spawn_parts(
    mut commands: Commands,
    mut done: Local<bool>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    if *done {
        return;
    }
    let (Some(mut meshes), Some(mut materials)) = (meshes, materials) else {
        return;
    };
    *done = true;
    let ray = materials.add(StandardMaterial {
        base_color: Color::srgba(0.55, 0.85, 1.0, 0.75),
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..default()
    });
    let dot = materials.add(StandardMaterial {
        base_color: Color::srgb(1.0, 1.0, 1.0),
        emissive: LinearRgba::rgb(0.6, 0.8, 1.0),
        unlit: true,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(RAY_RADIUS_M, 1.0))),
        MeshMaterial3d(ray),
        Transform::default(),
        Visibility::Hidden,
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        Name::new("VR pointer ray"),
        VrRay,
    ));
    commands.spawn((
        Mesh3d(meshes.add(Sphere::new(DOT_RADIUS_M))),
        MeshMaterial3d(dot),
        Transform::default(),
        Visibility::Hidden,
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        Name::new("VR pointer dot"),
        VrDot,
    ));
}

/// The simulated right hand of `--vr-sim` ([`VrPointer::sim_uv`]): on the
/// bar below and right of the eyes, aiming at `uv` of the panel.
pub fn sim_ray(panel: &ocw_xr::Pose, size_m: Vec2, uv: [f32; 2]) -> Ray {
    let hand = panel.transform_point(Vec3::new(0.25, -0.45, 0.8));
    let to = panel.transform_point(Vec3::new(
        (uv[0] - 0.5) * size_m.x,
        (0.5 - uv[1]) * size_m.y,
        0.0,
    ));
    Ray::towards(hand, to)
}

/// The world rays of a backend's aim poses: `to_world` maps a tracking
/// space pose into the world (the rig); invalid poses give none.
pub fn aim_rays(
    aims: [Option<ocw_xr::Pose>; 2],
    to_world: impl Fn(&ocw_xr::Pose) -> ocw_xr::Pose,
) -> [Option<Ray>; 2] {
    aims.map(|p| {
        p.filter(ocw_xr::Pose::is_valid)
            .map(|p| Ray::from_pose(&to_world(&p)))
            .filter(Ray::is_valid)
    })
}

/// The pointer for this frame: the ray against the visible panel, the
/// menu's targets, the trigger → the menu's pointer events and the globe's
/// grab; the ray and the dot placed.
#[allow(clippy::type_complexity, clippy::too_many_arguments)] // a Bevy system
fn point(
    session: Res<VrSession>,
    mut ptr: ResMut<VrPointer>,
    menu: Option<Res<MenuView>>,
    boxes: Option<Res<MenuPanelBoxes>>,
    events: Option<ResMut<MenuPointer>>,
    panels: Query<(&VrPanel, &GlobalTransform, &Visibility)>,
    globe: Query<(&ComputedNode, &UiGlobalTransform), With<VrPointerGlobe>>,
    mut rays: Query<
        (&mut Transform, &mut GlobalTransform, &mut Visibility),
        (With<VrRay>, Without<VrPanel>, Without<VrDot>),
    >,
    mut dots: Query<
        (&mut Transform, &mut GlobalTransform, &mut Visibility),
        (With<VrDot>, Without<VrPanel>, Without<VrRay>),
    >,
) {
    let menu_open = menu.as_deref().is_some_and(|m| m.open);
    let panel = panels
        .iter()
        .find(|(_, _, v)| **v != Visibility::Hidden)
        .map(|(p, g, _)| {
            let (_, r, t) = g.to_scale_rotation_translation();
            (*p, ocw_xr::Pose::new(r, t))
        });
    let (Some(c), Some((panel, pose)), true) = (session.controllers, panel, menu_open) else {
        if ptr.hand.is_some() || ptr.down || ptr.globe.is_some() || ptr.dot.is_some() {
            ptr.machine.reset();
            ptr.hand = None;
            ptr.target = None;
            ptr.globe = None;
            ptr.down = false;
            ptr.dot = None;
        }
        hide(&mut rays, &mut dots);
        return;
    };
    let mut world_rays = session.aim;
    if world_rays == [None; 2]
        && let Some(uv) = ptr.sim_uv
    {
        world_rays[Hand::Right.index()] = Some(sim_ray(&pose, panel.size_m, uv));
    }
    use ocw_xr::controllers::Input;
    let triggers = [c.value(Input::LeftTrigger), c.value(Input::RightTrigger)];
    let Some(hand) = ptr.hands.update(triggers, world_rays.map(|r| r.is_some())) else {
        ptr.machine.reset();
        ptr.hand = None;
        ptr.target = None;
        ptr.globe = None;
        ptr.down = false;
        ptr.dot = None;
        hide(&mut rays, &mut dots);
        return;
    };
    let Some(ray) = world_rays[hand.index()] else {
        return;
    };
    let hit = pointer::hit_panel(&ray, &pose, panel.size_m.to_array());
    let boxes = boxes.as_deref().cloned().unwrap_or_default();
    let layout = PanelLayout {
        px: panel.px.to_array(),
        rows: boxes.rows,
        arrows: boxes.arrows,
        globe: globe
            .iter()
            .find(|(c, _)| c.size().x > 0.0)
            .map(|(c, t)| crate::menu::target_rect(c, t)),
    };
    let items = menu.as_deref().map(|m| m.items.as_slice()).unwrap_or(&[]);
    let frame = ptr.machine.update(
        &layout,
        hit.map(|h| layout.to_px(h.uv)),
        triggers[hand.index()],
        |i| {
            items
                .get(i)
                .is_some_and(|l| crate::menu::split_value(l).is_some())
        },
    );
    if let Some(mut out) = events {
        for e in &frame.events {
            out.0.push(match *e {
                PointerEvent::Aim(i) => MenuPointerEvent::Aim(i),
                PointerEvent::Click(i) => MenuPointerEvent::Click(i),
                PointerEvent::Step(i, d) => MenuPointerEvent::Step(i, d),
            });
        }
    }
    for e in &frame.events {
        match e {
            PointerEvent::Click(_) => ptr.clicks += 1,
            PointerEvent::Step(..) => ptr.steps += 1,
            PointerEvent::Aim(_) => {}
        }
    }
    let globe_held = frame.globe.is_some_and(|g| g.down);
    ptr.hand = (hit.is_some() || globe_held).then_some(hand);
    ptr.target = frame.target;
    ptr.globe = frame.globe;
    ptr.down = frame.down;
    ptr.dot = hit.map(|h| h.point);
    // The ray to the dot (or a short one into the air), the dot on the
    // panel just in front of it.
    let normal = pose.orientation * Vec3::Z;
    let len = hit.map_or(RAY_MISS_M, |h| h.distance);
    for (mut t, mut g, mut v) in &mut rays {
        *t = Transform {
            translation: ray.at(len * 0.5),
            rotation: Quat::from_rotation_arc(Vec3::Y, ray.dir),
            scale: Vec3::new(1.0, len.max(0.01), 1.0),
        };
        *g = GlobalTransform::from(*t);
        if *v != Visibility::Inherited {
            *v = Visibility::Inherited;
        }
    }
    for (mut t, mut g, mut v) in &mut dots {
        let want = match hit {
            Some(h) => {
                *t = Transform::from_translation(h.point + normal * 0.004)
                    .with_scale(Vec3::splat(if frame.down { 1.4 } else { 1.0 }));
                *g = GlobalTransform::from(*t);
                Visibility::Inherited
            }
            None => Visibility::Hidden,
        };
        if *v != want {
            *v = want;
        }
    }
}

#[allow(clippy::type_complexity)] // Bevy queries
fn hide(
    rays: &mut Query<
        (&mut Transform, &mut GlobalTransform, &mut Visibility),
        (With<VrRay>, Without<VrPanel>, Without<VrDot>),
    >,
    dots: &mut Query<
        (&mut Transform, &mut GlobalTransform, &mut Visibility),
        (With<VrDot>, Without<VrPanel>, Without<VrRay>),
    >,
) {
    for (_, _, mut v) in rays.iter_mut().chain(dots.iter_mut()) {
        if *v != Visibility::Hidden {
            *v = Visibility::Hidden;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_xr::controllers::{ControllerState, Input, InputValue};

    /// A headless app with the pointer, a menu panel 1.1 m ahead of the
    /// origin and a menu of four rows (row 2 a value row).
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<VrSession>()
            .init_resource::<MenuPointer>()
            .insert_resource(MenuView {
                open: true,
                items: vec![
                    "Ride".into(),
                    "World".into(),
                    "Clouds:  < 60 % >".into(),
                    "Back".into(),
                ],
                ..default()
            })
            .insert_resource(MenuPanelBoxes {
                rows: (0..4)
                    .map(|i| Some([700.0, 100.0 + 60.0 * i as f32, 500.0, 50.0]))
                    .collect(),
                arrows: vec![
                    (2, -1, [1040.0, 220.0, 40.0, 50.0]),
                    (2, 1, [1160.0, 220.0, 40.0, 50.0]),
                ],
            });
        plugin(&mut app);
        let pose = pointer::menu_panel_pose(Vec3::new(0.0, 1.5, 0.0), 0.0);
        let t = Transform::from_translation(pose.position).with_rotation(pose.orientation);
        app.world_mut().spawn((
            VrPanel::menu(),
            t,
            GlobalTransform::from(t),
            Visibility::Visible,
        ));
        app
    }

    /// The right hand at (0.2, 1.0, −0.3) aiming at the panel's px `at`;
    /// the right trigger as given.
    fn aim(app: &mut App, at: [f32; 2], trigger: f32) {
        let pose = pointer::menu_panel_pose(Vec3::new(0.0, 1.5, 0.0), 0.0);
        let p = VrPanel::menu();
        let to = pose.transform_point(Vec3::new(
            (at[0] / p.px.x - 0.5) * p.size_m.x,
            (0.5 - at[1] / p.px.y) * p.size_m.y,
            0.0,
        ));
        let mut c = ControllerState::at_rest(true);
        c.set(Input::RightTrigger, InputValue::Value(trigger));
        let mut s = app.world_mut().resource_mut::<VrSession>();
        s.controllers = Some(c);
        s.aim = [None, Some(Ray::towards(Vec3::new(0.2, 1.0, -0.3), to))];
        app.update();
    }

    fn taken(app: &mut App) -> Vec<MenuPointerEvent> {
        std::mem::take(&mut app.world_mut().resource_mut::<MenuPointer>().0)
    }

    #[test]
    fn the_ray_aims_clicks_and_drags_rows_of_the_panel() {
        let mut app = app();
        aim(&mut app, [900.0, 185.0], 0.0);
        assert_eq!(taken(&mut app), [MenuPointerEvent::Aim(1)]);
        assert_eq!(app.world().resource::<VrPointer>().hand, Some(Hand::Right));
        aim(&mut app, [900.0, 185.0], 1.0);
        aim(&mut app, [900.0, 185.0], 0.0);
        assert_eq!(taken(&mut app), [MenuPointerEvent::Click(1)]);
        // The value row dragged to the right: two steps, no click.
        aim(&mut app, [800.0, 245.0], 0.0);
        aim(&mut app, [800.0, 245.0], 1.0);
        aim(&mut app, [800.0 + 2.2 * pointer::DRAG_STEP_PX, 245.0], 1.0);
        aim(&mut app, [800.0 + 2.2 * pointer::DRAG_STEP_PX, 245.0], 0.0);
        assert_eq!(
            taken(&mut app),
            [
                MenuPointerEvent::Aim(2),
                MenuPointerEvent::Step(2, 1),
                MenuPointerEvent::Step(2, 1)
            ]
        );
        assert!(
            app.world()
                .resource::<VrPointer>()
                .line()
                .contains("right hand")
        );
        // The menu closed: the pointer rests.
        app.world_mut().resource_mut::<MenuView>().open = false;
        aim(&mut app, [900.0, 185.0], 1.0);
        assert!(taken(&mut app).is_empty());
        assert_eq!(app.world().resource::<VrPointer>().hand, None);
    }

    #[test]
    fn the_simulated_hand_aims_at_a_panel_point() {
        let mut app = app();
        app.world_mut().resource_mut::<VrSession>().controllers =
            Some(ControllerState::at_rest(true));
        app.world_mut().resource_mut::<VrPointer>().sim_uv = Some([900.0 / 1280.0, 305.0 / 720.0]);
        app.update();
        assert_eq!(taken(&mut app), [MenuPointerEvent::Aim(3)]);
        let p = app.world().resource::<VrPointer>();
        assert_eq!(p.target, Some(Target::Row(3)));
        assert!(p.dot.is_some());
    }

    #[test]
    fn aim_poses_become_world_rays_through_the_rig() {
        let shift = |p: &ocw_xr::Pose| {
            ocw_xr::Pose::new(p.orientation, p.position + Vec3::new(10.0, 0.0, 0.0))
        };
        let rays = aim_rays(
            [
                None,
                Some(ocw_xr::Pose::from_position(Vec3::new(0.2, 1.0, -0.3))),
            ],
            shift,
        );
        let r = rays[1].expect("the right ray");
        assert!((r.origin - Vec3::new(10.2, 1.0, -0.3)).length() < 1e-5);
        assert!((r.dir - Vec3::NEG_Z).length() < 1e-5);
        assert_eq!(rays[0], None);
        let bad = ocw_xr::Pose::new(Quat::from_xyzw(0.0, 0.0, 0.0, 0.0), Vec3::ZERO);
        assert_eq!(aim_rays([Some(bad), None], shift), [None, None]);
    }
}
