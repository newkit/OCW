//! The in-game menu as a panel in the PC headset (spec 14 Phase 11 Q11
//! (a), decided 2026-11-26 – v6.61 – and built with the laser pointer of
//! 14I stage 2): the same panel as WebXR's, about a metre ahead of the
//! rider's eye point in the world while the menu is open
//! (`ocw_xr::pointer::menu_panel_pose`).
//!
//! The flat UI (the menu, the globe, the HUD under the menu's veil) draws
//! into the panel's picture while the menu is open: its camera
//! ([`VrUiCamera`]) is then the default UI camera; closed, the UI goes
//! back to the mirror on the monitor and the panel hides. The quad carries
//! [`super::pointer::VrPanel`], so the laser pointer points at it.

use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::prelude::*;
use bevy::render::render_resource::TextureFormat;
use bevy::transform::TransformSystems;
use bevy::ui::IsDefaultUiCamera;
use ocw_xr::pointer;

use super::pointer::VrPanel;
use super::{VR_LAYER, VrState};
use crate::menu::MenuView;

/// The desktop's menu panel in the world.
#[derive(Component, Debug)]
pub struct VrMenuPanel;

/// The camera drawing the flat UI into the panel's picture.
#[derive(Component, Debug)]
pub struct VrUiCamera;

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, spawn)
        .add_systems(Update, show)
        .add_systems(
            PostUpdate,
            place
                .after(super::place_vr)
                .before(TransformSystems::Propagate),
        );
}

fn spawn(
    mut commands: Commands,
    images: Option<ResMut<Assets<Image>>>,
    meshes: Option<ResMut<Assets<Mesh>>>,
    materials: Option<ResMut<Assets<StandardMaterial>>>,
) {
    let (Some(mut images), Some(mut meshes), Some(mut materials)) = (images, meshes, materials)
    else {
        return;
    };
    let [w, h] = pointer::MENU_PANEL_PX;
    let picture = images.add(Image::new_target_texture(
        w,
        h,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    commands.spawn((
        Camera2d,
        Camera {
            order: 20,
            is_active: false,
            clear_color: ClearColorConfig::Custom(Color::srgba(0.02, 0.03, 0.04, 0.92)),
            ..default()
        },
        RenderTarget::Image(picture.clone().into()),
        VrUiCamera,
    ));
    let panel = VrPanel::menu();
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(panel.size_m.x, panel.size_m.y))),
        MeshMaterial3d(materials.add(StandardMaterial {
            base_color_texture: Some(picture),
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            ..default()
        })),
        Transform::default(),
        Visibility::Hidden,
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        panel,
        VrMenuPanel,
    ));
}

/// The panel and its camera on while the menu is open. Its camera takes
/// the default UI camera's place only when no other one holds it (the
/// workshop's scene camera does).
#[allow(clippy::type_complexity)] // Bevy queries
fn show(
    mut commands: Commands,
    menu: Option<Res<MenuView>>,
    mut cams: Query<(Entity, &mut Camera, Has<IsDefaultUiCamera>), With<VrUiCamera>>,
    others: Query<(), (With<IsDefaultUiCamera>, Without<VrUiCamera>)>,
    mut panels: Query<&mut Visibility, With<VrMenuPanel>>,
) {
    let open = menu.is_some_and(|m| m.open);
    for (e, mut cam, default) in &mut cams {
        let want = open && others.is_empty();
        if cam.is_active != want {
            cam.is_active = want;
        }
        match (want, default) {
            (true, false) => {
                commands.entity(e).insert(IsDefaultUiCamera);
            }
            (false, true) => {
                commands.entity(e).remove::<IsDefaultUiCamera>();
            }
            _ => {}
        }
    }
    let want = if open {
        Visibility::Visible
    } else {
        Visibility::Hidden
    };
    for mut v in &mut panels {
        if *v != want {
            *v = want;
        }
    }
}

/// Ahead of the rider's eye point, turned with the bike (the anchor).
fn place(state: Res<VrState>, mut panels: Query<&mut Transform, With<VrMenuPanel>>) {
    let Some(anchor) = state.anchor else {
        return;
    };
    let pose = pointer::menu_panel_pose(anchor.position, pointer::yaw_of(anchor.orientation));
    for mut t in &mut panels {
        *t = Transform::from_translation(pose.position).with_rotation(pose.orientation);
    }
}
