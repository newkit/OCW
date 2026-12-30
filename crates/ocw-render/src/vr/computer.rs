//! The bike computer in VR (spec §14 Phase 11, 11B; decided 2026-11-17,
//! v4.68): all ride information on a GPS unit on an out-front mount at the
//! centre of the handlebar – no floating panel in front of the rider. The
//! model file is `parts/computer/computer-head-unit-wedge.glb` (Phase 15,
//! `ocw_assets::computer`); its place, size and tilt are `ocw_xr::computer`
//! (fitted to every bike's bar: drop, flat, the TT extensions). The screen
//! is a Bevy UI drawn into a texture on a quad over the model's screen
//! window.
//!
//! **The screen** (spec 3.2 *VR (H4)*) shows the navi's screens – the
//! rider's own, in their order, with their fields and automatic switches,
//! the same state and settings as the desktop's navi ([`super::computer_view`]
//! has what is shown and how large). A tap on the left grip shows the next
//! one (`ocw_ui::bindings`, the navi's pad button). Messages and the
//! controls come as a banner over the bottom.
//!
//! **It is drawn only when it changes**: [`Redraw`] looks at the ride four
//! times a second and the screen's camera is on for the frames that have a
//! new picture; the texture keeps the last one. The texture has as many
//! pixels as the headset can show ([`ocw_xr::computer::texture_scale`]):
//! larger would shimmer on the Quest's display and cost memory.
//!
//! One bike computer for both headsets (the desktop's OpenXR and `--vr-sim`,
//! the browser's WebXR, spec 14I W2): the session's facts come from
//! [`super::VrSession`], which each backend writes; the steady eye is
//! `AvatarRig::eye_point(0.0)` (v5.77), and the screen's camera draws
//! only while the headset shows the ride.
//!
//! The unit follows the local rider's sway entity (it rocks and turns
//! with the bike; placed in the same frame as the eyes, before the
//! transforms propagate) on the eyes' render layer only: the monitor's chase
//! mirror, the desktop HUD and the other riders do not see it.

use bevy::asset::RenderAssetUsages;
use bevy::camera::RenderTarget;
use bevy::camera::visibility::RenderLayers;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureFormat};
use bevy::text::LineHeight;
use ocw_map::style::{Palette, Shade};
use ocw_xr::computer::{self, BarMount, ComputerSetup, MIN_FONT_PX, Placement};

use super::VR_LAYER;
use super::computer_view::{self as cv, ComputerSource, ComputerView, Redraw, Urgent};
use crate::RideView;
use crate::hud::{LookAhead, Units};
use crate::hud_icons::HudIcons;
use crate::navi_map::{MapViewer, NaviMapFrame, NaviMapLabels, NaviMapMaterial};
use crate::navi_screens::{FieldSource, NaviScreens, NaviShown, RideTotals};
use crate::navi_unit::{self, CELL, GROUND, LABEL, UnitPlace, VALUE};
use crate::riders::{Avatar, AvatarRig};

/// The model file (`ocw_assets::computer::FILE` without `.glb`).
pub const MODEL: &str = "parts/computer/computer-head-unit-wedge";
/// The rider's size and tilt (settings `vr.computer_size`,
/// `vr.computer_tilt`; console `vr computer …`); the screen aims at the
/// rider's steady eye (where a recentre puts the head).
#[derive(Resource, Debug, Clone, Copy, PartialEq, Default)]
pub struct ComputerSettings {
    pub setup: ComputerSetup,
}

/// The screen's nodes; each has what [`apply`] sets for it.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Title,
    Clock,
    Led(usize),
    StatusRow,
    Status,
    HeaderRow,
    Speed,
    SpeedUnit,
    Power,
    TurnRow,
    Arrow,
    Distance,
    Street,
    Map,
    MapArrow,
    North,
    ScaleBar,
    ScaleText,
    Dot(usize),
    /// The rider's real place: 0 the dot, 1 its circle.
    Here(usize),
    Name(usize),
    Bars,
    Bar(usize),
    BarRider,
    Cells,
    Cell(usize),
    CellIcon(usize),
    CellLabel(usize),
    CellValue(usize),
    CellUnit(usize),
    Line(usize),
    ToastBox,
    Toast,
}

/// The unit's root (where the sway entity is) and its parts.
#[derive(Component)]
pub struct ComputerRoot;

#[derive(Component)]
struct ComputerUnit;

#[derive(Component)]
struct ComputerArm;

/// The seven lamps on the unit's housing (the model's `computer_led`
/// slot, one mesh): each vertex has its lamp's colour ([`lamp_colors`]).
#[derive(Resource)]
struct LampMesh(Handle<Mesh>);

/// The lamps' vertex colours: the same lights as in the screen's top row,
/// from the rider's left. The lamps lie side by side along the unit's width
/// with gaps between them, so a vertex's place across says its lamp.
fn lamp_colors(mesh: &Mesh, lights: &navi_unit::Lights) -> Vec<[f32; 4]> {
    let Some(at) = mesh
        .attribute(Mesh::ATTRIBUTE_POSITION)
        .and_then(|a| a.as_float3())
    else {
        return Vec::new();
    };
    let (lo, hi) = at
        .iter()
        .fold((f32::MAX, f32::MIN), |(l, h), p| (l.min(p[0]), h.max(p[0])));
    let n = navi_unit::LIGHTS;
    at.iter()
        .map(|p| {
            let share = (p[0] - lo) / (hi - lo).max(1e-6);
            let i = ((share * n as f32) as usize).min(n - 1);
            LinearRgba::from(lights.color(i)).to_f32_array()
        })
        .collect()
}

/// Where the unit was placed (to redo it only on a change), and the
/// layout's pixels per degree there.
#[derive(Resource, Default)]
struct Mounted {
    key: Option<(BarMount, Vec3, ComputerSetup)>,
    layout_px_per_degree: f32,
}

/// The screen's redraws ([`Redraw`]; for the tests, `vr computer` and the
/// browser's `window.ocw.xr()`).
#[derive(Resource, Debug, Clone, Default)]
pub struct ScreenDraws(pub Redraw);

/// The screen's own materials: the quad on the unit and the map.
#[derive(Resource)]
struct ScreenMaterials {
    quad: Handle<StandardMaterial>,
    map: Option<Handle<NaviMapMaterial>>,
}

/// The map's arrow and compass, and the banner's arrow (drawn again for
/// another turn).
#[derive(Resource)]
struct MapMarks {
    turn: Handle<Image>,
    arrow: Handle<Image>,
    compass: Handle<Image>,
}

/// The screen's image.
#[derive(Resource, Debug, Clone)]
pub struct ComputerImage(pub Handle<Image>);

/// The camera drawing the screen (on only while the headset shows the
/// ride: the flat view never pays for it).
#[derive(Component)]
pub struct ScreenCamera;

pub fn plugin(app: &mut App) {
    app.init_resource::<ComputerSettings>()
        .init_resource::<Mounted>()
        .init_resource::<ControlsHint>()
        .init_resource::<ScreenDraws>()
        .init_resource::<MapViewer>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (controls_hint, fit_texture, show_screen)
                .chain()
                .after(crate::navi_screens::update_screens),
        )
        .add_systems(
            PostUpdate,
            mount
                .after(crate::riders::animate)
                .before(bevy::transform::TransformSystems::Propagate),
        );
}

/// A text of the screen: on one line, no taller than its font.
fn text(s: &str, px: f32, color: Color) -> impl Bundle + use<> {
    (
        Text::new(s),
        TextFont {
            font_size: px.into(),
            ..default()
        },
        LineHeight::RelativeToFont(cv::LINE_EM),
        TextLayout::no_wrap(),
        TextColor(color),
    )
}

/// The model's meshes per slot (in the unit's frame).
fn meshes_of(model: &ocw_assets::model::Model) -> Vec<(Mesh, String, [f32; 4])> {
    let mut out = Vec::new();
    for (i, n) in model.nodes.iter().enumerate() {
        let w = model.world(i);
        for p in &n.primitives {
            let mut m = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            let pos: Vec<[f32; 3]> = p
                .positions
                .iter()
                .map(|v| w.transform_point3(Vec3::from(*v)).to_array())
                .collect();
            let nor: Vec<[f32; 3]> = p
                .normals
                .iter()
                .map(|v| {
                    w.transform_vector3(Vec3::from(*v))
                        .normalize_or_zero()
                        .to_array()
                })
                .collect();
            m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
            m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
            m.insert_indices(Indices::U32(p.indices.clone()));
            let mat = &model.materials[p.material];
            out.push((m, mat.name.clone(), mat.color));
        }
    }
    out
}

fn hidden() -> Node {
    Node {
        display: Display::None,
        ..default()
    }
}

/// A box placed on the map.
fn on_map(w: f32, h: f32) -> Node {
    Node {
        position_type: PositionType::Absolute,
        width: px(w),
        height: px(h),
        ..default()
    }
}

/// The screen's nodes, once; [`apply`] fills them.
#[allow(clippy::too_many_lines)] // one UI tree
fn spawn_screen(s: &mut ChildSpawnerCommands<'_>, map: Option<&Handle<NaviMapMaterial>>) {
    let row = |h: f32| Node {
        width: percent(100),
        height: px(h),
        flex_shrink: 0.0,
        flex_direction: FlexDirection::Row,
        justify_content: JustifyContent::SpaceBetween,
        align_items: AlignItems::Center,
        padding: UiRect::horizontal(px(6)),
        ..default()
    };
    s.spawn(row(cv::TOP_H)).with_children(|r| {
        r.spawn((text("", MIN_FONT_PX, LABEL), Slot::Title));
        r.spawn((text("", MIN_FONT_PX, VALUE), Slot::Clock));
    });
    s.spawn(Node {
        justify_content: JustifyContent::Center,
        column_gap: px(10),
        padding: UiRect::vertical(px(2)),
        ..row(cv::LED_H)
    })
    .with_children(|r| {
        for i in 0..navi_unit::LIGHTS {
            r.spawn((
                Node {
                    width: px(70),
                    height: percent(100),
                    ..default()
                },
                BackgroundColor(navi_unit::LIGHT_OFF),
                Slot::Led(i),
            ));
        }
    });
    s.spawn((
        Node {
            display: Display::None,
            ..row(cv::STATUS_H)
        },
        Slot::StatusRow,
    ))
    .with_children(|r| {
        r.spawn((text("", MIN_FONT_PX, LABEL), Slot::Status));
    });
    s.spawn((
        Node {
            padding: UiRect::horizontal(px(10)),
            ..row(cv::HEADER_H)
        },
        Slot::HeaderRow,
    ))
    .with_children(|r| {
        let part = || Node {
            flex_direction: FlexDirection::Row,
            align_items: AlignItems::Baseline,
            column_gap: px(6),
            ..default()
        };
        r.spawn(part()).with_children(|p| {
            p.spawn((text("", 80.0, VALUE), Slot::Speed));
            p.spawn((text("", MIN_FONT_PX, LABEL), Slot::SpeedUnit));
        });
        r.spawn(part()).with_children(|p| {
            p.spawn((text("", 80.0, VALUE), Slot::Power));
            p.spawn(text("W", MIN_FONT_PX, LABEL));
        });
    });
    s.spawn((
        Node {
            justify_content: JustifyContent::FlexStart,
            column_gap: px(14),
            border_radius: BorderRadius::all(px(12)),
            ..row(cv::BANNER_H)
        },
        BackgroundColor(navi_unit::TURN_DAY),
        Slot::TurnRow,
    ))
    .with_children(|r| {
        r.spawn((
            Node {
                width: px(cv::ARROW_FONT),
                height: px(cv::ARROW_FONT),
                flex_shrink: 0.0,
                ..default()
            },
            ImageNode::default(),
            Slot::Arrow,
        ));
        r.spawn((text("", cv::DISTANCE_FONT, Color::WHITE), Slot::Distance));
        r.spawn((text("", MIN_FONT_PX, navi_unit::STREET), Slot::Street));
    });
    if let Some(map) = map {
        spawn_map(s, map);
    }
    s.spawn((
        Node {
            align_items: AlignItems::FlexEnd,
            padding: UiRect::ZERO,
            display: Display::None,
            ..row(0.0)
        },
        Slot::Bars,
    ))
    .with_children(|r| {
        for i in 0..cv::BARS {
            r.spawn((
                Node {
                    flex_grow: 1.0,
                    flex_basis: px(0),
                    height: percent(0),
                    // They overlap a little: no dark line between two.
                    margin: UiRect::right(px(-3)),
                    ..default()
                },
                BackgroundColor(Color::NONE),
                Slot::Bar(i),
            ));
        }
        r.spawn((
            Node {
                position_type: PositionType::Absolute,
                width: px(6),
                top: px(0),
                bottom: px(0),
                display: Display::None,
                ..default()
            },
            BackgroundColor(Color::WHITE),
            Slot::BarRider,
        ));
    });
    s.spawn((
        Node {
            width: percent(100),
            flex_direction: FlexDirection::Row,
            flex_wrap: FlexWrap::Wrap,
            align_content: AlignContent::FlexStart,
            row_gap: px(cv::GAP),
            column_gap: px(cv::GAP),
            flex_shrink: 0.0,
            ..default()
        },
        Slot::Cells,
    ))
    .with_children(|g| {
        for i in 0..cv::MAX_CELLS {
            g.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    justify_content: JustifyContent::SpaceEvenly,
                    padding: UiRect::horizontal(px(cv::CELL_PAD)),
                    border_radius: BorderRadius::all(px(10)),
                    ..hidden()
                },
                BackgroundColor(CELL),
                Slot::Cell(i),
            ))
            .with_children(|c| {
                c.spawn(Node {
                    align_items: AlignItems::Center,
                    column_gap: px(8),
                    height: px(cv::LABEL_H),
                    flex_shrink: 0.0,
                    ..default()
                })
                .with_children(|l| {
                    l.spawn((
                        Node {
                            width: px(cv::ICON_PX),
                            height: px(cv::ICON_PX),
                            flex_shrink: 0.0,
                            ..hidden()
                        },
                        ImageNode::default().with_color(LABEL),
                        UiTransform::default(),
                        Slot::CellIcon(i),
                    ));
                    l.spawn((text("", MIN_FONT_PX, LABEL), Slot::CellLabel(i)));
                });
                c.spawn(Node {
                    align_items: AlignItems::Baseline,
                    column_gap: px(6),
                    ..default()
                })
                .with_children(|v| {
                    v.spawn((text("", 76.0, VALUE), Slot::CellValue(i)));
                    v.spawn((text("", MIN_FONT_PX, LABEL), Slot::CellUnit(i)));
                });
            });
        }
    });
    for i in 0..cv::MAX_LINES {
        s.spawn((
            Node {
                height: px(cv::LINE_H),
                padding: UiRect::horizontal(px(6)),
                flex_shrink: 0.0,
                ..hidden()
            },
            text("", MIN_FONT_PX, VALUE),
            Slot::Line(i),
        ));
    }
    // The message banner over the bottom.
    s.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: px(8),
            right: px(8),
            bottom: px(8),
            padding: UiRect::all(px(10)),
            border_radius: BorderRadius::all(px(12)),
            justify_content: JustifyContent::Center,
            ..hidden()
        },
        BackgroundColor(Color::srgb(0.85, 0.55, 0.1)),
        ZIndex(5),
        Slot::ToastBox,
    ))
    .with_child((
        Text::new(""),
        TextFont {
            font_size: MIN_FONT_PX.into(),
            ..default()
        },
        TextColor(Color::BLACK),
        TextLayout::justify(Justify::Center),
        Slot::Toast,
    ));
}

/// The Map screen: the navi's ring textures, over them the riders, the
/// names, the rider's arrow, north and the scale.
fn spawn_map(s: &mut ChildSpawnerCommands<'_>, map: &Handle<NaviMapMaterial>) {
    s.spawn((
        Node {
            width: percent(100),
            flex_shrink: 0.0,
            overflow: Overflow::clip(),
            border_radius: BorderRadius::all(px(12)),
            ..hidden()
        },
        MaterialNode(map.clone()),
        Slot::Map,
    ))
    .with_children(|m| {
        for i in 0..cv::MAX_DOTS {
            m.spawn((
                Node {
                    border: UiRect::all(px(4)),
                    border_radius: BorderRadius::all(px(DOT_PX / 2.0)),
                    display: Display::None,
                    ..on_map(DOT_PX, DOT_PX)
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Color::WHITE),
                Slot::Dot(i),
            ));
        }
        for i in [1, 0] {
            m.spawn((
                Node {
                    border: UiRect::all(px(if i == 0 { 5 } else { 2 })),
                    border_radius: BorderRadius::MAX,
                    display: Display::None,
                    ..on_map(DOT_PX, DOT_PX)
                },
                BackgroundColor(if i == 0 {
                    crate::here::HERE_BLUE
                } else {
                    crate::here::HERE_CIRCLE
                }),
                BorderColor::all(if i == 0 {
                    Color::WHITE
                } else {
                    crate::here::HERE_BLUE
                }),
                Slot::Here(i),
            ));
        }
        for i in 0..cv::MAX_NAMES {
            m.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    justify_content: JustifyContent::Center,
                    border_radius: BorderRadius::all(px(12)),
                    ..hidden()
                },
                text("", MIN_FONT_PX, VALUE),
                BackgroundColor(Color::NONE),
                Slot::Name(i),
            ));
        }
        m.spawn((
            on_map(ARROW_PX, ARROW_PX),
            ImageNode::default(),
            UiTransform::default(),
            Slot::MapArrow,
        ));
        m.spawn((
            Node {
                top: px(6),
                right: px(6),
                ..on_map(COMPASS_PX, COMPASS_PX)
            },
            ImageNode::default(),
            UiTransform::default(),
            Slot::North,
        ));
        m.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(12),
                bottom: px(10),
                ..default()
            },
            text("", MIN_FONT_PX, VALUE),
            Slot::ScaleText,
        ));
        m.spawn((
            Node {
                left: px(12),
                bottom: px(6),
                ..on_map(100.0, 8.0)
            },
            BackgroundColor(VALUE),
            Slot::ScaleBar,
        ));
    });
}

/// The map's marks (layout px; the desktop's, larger).
const ARROW_PX: f32 = 78.0;
const COMPASS_PX: f32 = 64.0;
const DOT_PX: f32 = 30.0;

/// The screen's texture at `scale` times the layout ([`computer::TEXTURE_PX`]).
fn texture_px(scale: f32) -> (u32, u32) {
    let (w, h) = computer::TEXTURE_PX;
    let at = |v: u32| (v as f32 * scale).round().max(1.0) as u32;
    (at(w), at(h))
}

fn setup(
    mut commands: Commands,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    map_materials: Option<ResMut<Assets<NaviMapMaterial>>>,
) {
    let (tw, th) = computer::TEXTURE_PX;
    let image = images.add(Image::new_target_texture(
        tw,
        th,
        TextureFormat::Rgba8UnormSrgb,
        None,
    ));
    let cam = commands
        .spawn((
            Camera2d,
            Camera {
                order: -10,
                is_active: false,
                clear_color: ClearColorConfig::Custom(GROUND),
                ..default()
            },
            RenderTarget::Image(image.clone().into()),
            ScreenCamera,
        ))
        .id();
    let map = map_materials.map(|mut m| {
        m.add(NaviMapMaterial {
            params: default(),
            base: images.add(crate::navi_map::ring_image(1)),
            route: images.add(crate::navi_map::ring_image(1)),
        })
    });
    let marks = MapMarks {
        turn: images.add(crate::navi_map::turn_icon(0)),
        arrow: images.add(crate::navi_map::arrow_icon()),
        compass: images.add(crate::navi_map::compass_icon()),
    };
    commands.insert_resource(marks);
    commands
        .spawn((
            Node {
                width: px(tw as f32),
                height: px(th as f32),
                flex_direction: FlexDirection::Column,
                row_gap: px(cv::GAP),
                padding: UiRect::all(px(cv::PAD)),
                ..default()
            },
            UiTargetCamera(cam),
        ))
        .with_children(|s| spawn_screen(s, map.as_ref()));
    // The unit: the model file's meshes, the live screen over its window.
    let model = ocw_assets::library::library().get(MODEL);
    let root = commands
        .spawn((
            Transform::default(),
            Visibility::Hidden,
            RenderLayers::layer(VR_LAYER),
            ComputerRoot,
        ))
        .id();
    let unit = commands
        .spawn((
            Transform::default(),
            Visibility::Inherited,
            RenderLayers::layer(VR_LAYER),
            ComputerUnit,
            ChildOf(root),
        ))
        .id();
    let mut led = None;
    let mut screen_at = Vec3::new(0.0, 0.5 * computer::BODY_M.y, -computer::SCREEN_AHEAD_M);
    match &model {
        Ok(m) => {
            if let Some(p) = m.position(ocw_assets::computer::SCREEN_ANCHOR) {
                screen_at = p;
            }
            for (mut mesh, slot, color) in meshes_of(m) {
                let mut mat = StandardMaterial {
                    base_color: Color::srgba(color[0], color[1], color[2], color[3]),
                    perceptual_roughness: 0.5,
                    ..default()
                };
                let s = ocw_assets::slots::get(&slot);
                if let Some(s) = s {
                    mat.metallic = s.metallic;
                    mat.perceptual_roughness = s.roughness;
                }
                let is_led = slot == "computer_led";
                if is_led {
                    // Unlit like the screen: the same colours in the sun
                    // and at night (a glow strong enough to see by day
                    // washed them out).
                    mat.base_color = Color::WHITE;
                    mat.unlit = true;
                    let off = lamp_colors(&mesh, &navi_unit::Lights::default());
                    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, off);
                }
                let mesh = meshes.add(mesh);
                if is_led {
                    led = Some(mesh.clone());
                }
                commands.spawn((
                    Mesh3d(mesh),
                    MeshMaterial3d(materials.add(mat)),
                    Transform::default(),
                    RenderLayers::layer(VR_LAYER),
                    bevy::light::NotShadowCaster,
                    ChildOf(unit),
                ));
            }
        }
        Err(e) => warn!("VR bike computer: no model ({e}); the screen only"),
    }
    if let Some(h) = led {
        commands.insert_resource(LampMesh(h));
    }
    // The live screen: unlit (it glows like a backlit display), over the
    // window, its picture's top toward the nose (−Z).
    let (sw, sl) = computer::SCREEN_M;
    let screen_mat = materials.add(StandardMaterial {
        base_color_texture: Some(image.clone()),
        unlit: true,
        alpha_mode: AlphaMode::Opaque,
        ..default()
    });
    commands.insert_resource(ScreenMaterials {
        quad: screen_mat.clone(),
        map,
    });
    commands.spawn((
        Mesh3d(meshes.add(Rectangle::new(sw, sl))),
        MeshMaterial3d(screen_mat),
        Transform::from_translation(screen_at + Vec3::Y * 0.0003)
            .with_rotation(Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2)),
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        ChildOf(unit),
    ));
    // The mount's arm: a unit cylinder, stretched by `mount`.
    let arm_mat = materials.add(StandardMaterial {
        base_color: Color::srgb(0.08, 0.08, 0.09),
        perceptual_roughness: 0.45,
        metallic: 0.3,
        ..default()
    });
    commands.spawn((
        Mesh3d(meshes.add(Cylinder::new(1.0, 1.0))),
        MeshMaterial3d(arm_mat),
        Transform::default(),
        RenderLayers::layer(VR_LAYER),
        bevy::light::NotShadowCaster,
        ComputerArm,
        ChildOf(root),
    ));
    commands.insert_resource(ComputerImage(image));
}

/// The bar of a bike rig (bike frame).
pub fn bar_mount(bike: &ocw_assets::pose::BikeRig) -> BarMount {
    BarMount {
        clamp: bike.bar_clamp,
        aero_tips: bike
            .aero_bars
            .then(|| 0.5 * (bike.hoods[0] + bike.hoods[1])),
    }
}

/// The arm's transform: a unit cylinder (along Y, radius 1) from `a` to `b`.
fn arm_transform(a: Vec3, b: Vec3, radius: f32) -> Transform {
    let d = b - a;
    let len = d.length().max(1e-4);
    Transform::from_translation(0.5 * (a + b))
        .with_rotation(Quat::from_rotation_arc(Vec3::Y, d / len))
        .with_scale(Vec3::new(radius, len, radius))
}

fn transform_of(p: &ocw_xr::Pose, scale: f32) -> Transform {
    Transform::from_translation(p.position)
        .with_rotation(p.orientation)
        .with_scale(Vec3::splat(scale))
}

/// Puts the unit on the local rider's bar: where the bike and its sway
/// are this frame, and the unit on the mount (again when the bike, the
/// size, the tilt or the aim changed).
#[allow(clippy::type_complexity)]
fn mount(
    settings: Res<ComputerSettings>,
    mut mounted: ResMut<Mounted>,
    avatars: Query<(&Avatar, &AvatarRig, &Transform), Without<ComputerRoot>>,
    transforms: Query<
        &Transform,
        (
            Without<ComputerRoot>,
            Without<ComputerUnit>,
            Without<ComputerArm>,
        ),
    >,
    mut root: Query<(&mut Transform, &mut Visibility), With<ComputerRoot>>,
    mut unit: Query<
        &mut Transform,
        (
            With<ComputerUnit>,
            Without<ComputerArm>,
            Without<ComputerRoot>,
            Without<Avatar>,
        ),
    >,
    mut arm: Query<
        &mut Transform,
        (
            With<ComputerArm>,
            Without<ComputerUnit>,
            Without<ComputerRoot>,
            Without<Avatar>,
        ),
    >,
) {
    let Ok((mut root_t, mut vis)) = root.single_mut() else {
        return;
    };
    let Some((_, rig, bike_t)) = avatars.iter().find(|(a, _, _)| a.is_local) else {
        if *vis != Visibility::Hidden {
            *vis = Visibility::Hidden;
        }
        return;
    };
    // The sway is a child of the avatar: the same chain, this frame.
    let sway = transforms
        .get(rig.sway_entity())
        .copied()
        .unwrap_or_default();
    let at = bike_t.mul_transform(sway);
    if *root_t != at {
        *root_t = at;
    }
    if *vis != Visibility::Inherited {
        *vis = Visibility::Inherited;
    }
    let bar = bar_mount(rig.bike_rig());
    // The seated eye without the pedal strokes (main's VR eye point, 14I
    // Q8): where a recentre puts the head.
    let eye = rig.eye_point(0.0);
    let key = (bar, eye, settings.setup);
    if mounted.key == Some(key) {
        return;
    }
    let p: Placement = computer::place(&bar, eye, &settings.setup);
    if let Ok(mut t) = unit.single_mut() {
        *t = transform_of(&p.bike_from_unit, p.scale);
    }
    if let Ok(mut t) = arm.single_mut() {
        *t = arm_transform(p.arm_from, p.arm_to, 0.006 * p.scale.sqrt());
    }
    mounted.key = Some(key);
    mounted.layout_px_per_degree = p.texture_px_per_degree(eye);
}

/// The controls, shown on the screen for [`HINT_S`] when the headset
/// starts showing the ride (Q10, 2026-11-17; the desktop's OpenXR map –
/// a backend with another map sets [`super::VrSession::controls_hint`]).
pub const CONTROLS_HINT: &str =
    "Right stick: ride · L grip: next screen · Left stick: menu · trigger: select · hold R: log";
/// How long the hint stays (s).
pub const HINT_S: f32 = 5.0;

/// When the controls hint ends (s of app time), and whether the ride was
/// shown last frame.
#[derive(Resource, Default)]
struct ControlsHint {
    until_s: Option<f32>,
    shown: bool,
    text: String,
}

/// The hint starts each time the headset starts showing the ride (a new
/// session, the headset put on again).
fn controls_hint(time: Res<Time>, vr: Res<super::VrSession>, mut hint: ResMut<ControlsHint>) {
    if vr.shown && !hint.shown {
        hint.until_s = Some(time.elapsed_secs() + HINT_S);
        hint.text = if vr.controls_hint.is_empty() {
            CONTROLS_HINT.to_string()
        } else {
            vr.controls_hint.clone()
        };
    }
    hint.shown = vr.shown;
}

/// The screen's texture in the headset's resolution (again when the bike,
/// the size or the headset changes).
#[allow(clippy::too_many_arguments)] // a Bevy system
fn fit_texture(
    vr: Res<super::VrSession>,
    mounted: Res<Mounted>,
    image: Option<Res<ComputerImage>>,
    quad: Option<Res<ScreenMaterials>>,
    mut images: ResMut<Assets<Image>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut cams: Query<&mut RenderTarget, With<ScreenCamera>>,
    mut draws: ResMut<ScreenDraws>,
    mut viewer: ResMut<MapViewer>,
) {
    let want = MapViewer {
        size: vr.shown.then(cv::largest_map),
        density4: (scale_now(&vr, &mounted) * cv::MAP_K * 4.0).round() as u32,
    };
    viewer.set_if_neq(want);
    let (Some(image), Some(quad), Ok(mut target)) = (image, quad, cams.single_mut()) else {
        return;
    };
    let scale = scale_now(&vr, &mounted);
    let RenderTarget::Image(at) = &*target else {
        return;
    };
    if !vr.shown || at.scale_factor == scale {
        return;
    }
    if let Some(mut i) = images.get_mut(&image.0) {
        let (w, h) = texture_px(scale);
        i.resize(Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        });
    }
    if let RenderTarget::Image(at) = &mut *target {
        at.scale_factor = scale;
    }
    // The quad's binding follows the new texture.
    if let Some(mut m) = materials.get_mut(&quad.quad) {
        m.base_color_texture = Some(image.0.clone());
    }
    draws.0.draw_again();
}

fn scale_now(vr: &super::VrSession, mounted: &Mounted) -> f32 {
    computer::texture_scale(mounted.layout_px_per_degree, vr.px_per_degree)
}

/// The voice call for the status row (spec 7.1.13): the voice status
/// panel's short line; empty without a call or with `hud.voice off`.
pub fn voice_line(
    hud: Option<&crate::voice::VoiceHud>,
    fake: Option<&crate::voice_panel::FakeVoicePanel>,
    mode: crate::voice_panel::VoicePanelMode,
) -> String {
    if mode == crate::voice_panel::VoicePanelMode::Off {
        return String::new();
    }
    fake.and_then(|f| f.0.as_ref())
        .or(hud.map(|h| &h.panel))
        .map(crate::voice_panel::VoicePanelView::short)
        .unwrap_or_default()
}

/// The banner's text: the controls hint while it lasts (unless something
/// more urgent is shown), else the ride's message.
fn toast_text(hint: Option<&str>, ride: Option<String>) -> Option<String> {
    ride.or_else(|| hint.map(str::to_string))
}

/// The images the screen's nodes show.
struct Pictures<'a> {
    icons: Option<&'a HudIcons>,
    marks: Option<&'a MapMarks>,
}

/// Looks at the ride a few times a second ([`Redraw`]), fills the nodes
/// when something shown has changed and turns the screen's camera on for
/// those frames only.
#[allow(clippy::too_many_arguments, clippy::type_complexity)] // a Bevy system
fn show_screen(
    (time, hint, vr): (Res<Time>, Res<ControlsHint>, Res<super::VrSession>),
    view: Option<Res<RideView>>,
    voice: (
        Option<Res<crate::voice::VoiceHud>>,
        Option<Res<crate::voice_panel::FakeVoicePanel>>,
        Option<Res<crate::voice_panel::VoicePanelMode>>,
    ),
    (ahead, units, heart): (
        Option<Res<LookAhead>>,
        Option<Res<Units>>,
        Option<Res<crate::heart_hud::HeartState>>,
    ),
    navi: (
        Option<Res<NaviScreens>>,
        Option<Res<NaviShown>>,
        Option<Res<RideTotals>>,
    ),
    (frame, labels): (Option<Res<NaviMapFrame>>, Option<Res<NaviMapLabels>>),
    (mut images, icons, marks, led, screen_materials): (
        ResMut<Assets<Image>>,
        Option<Res<HudIcons>>,
        Option<Res<MapMarks>>,
        Option<Res<LampMesh>>,
        Option<Res<ScreenMaterials>>,
    ),
    mut meshes: ResMut<Assets<Mesh>>,
    map_materials: Option<ResMut<Assets<NaviMapMaterial>>>,
    mut cams: Query<&mut Camera, With<ScreenCamera>>,
    mut nodes: Query<SlotParts>,
    mut draws: ResMut<ScreenDraws>,
    mut names: Local<std::collections::BTreeSet<u32>>,
) {
    let mut on = false;
    if !vr.shown {
        // The next headset session starts anew.
        if draws.0.view.is_some() {
            draws.0 = Redraw::default();
        }
    } else if let (Some(view), (Some(screens), Some(shown), Some(totals))) = (&view, &navi) {
        let now = time.elapsed_secs_f64();
        let urgent = Urgent {
            screen: shown.screen,
            automatic: shown.automatic,
            toast: banner(&vr, &hint, time.elapsed_secs(), view),
        };
        if draws.0.look(now, &urgent) {
            let local = view.local().filter(|_| view.flight.is_none());
            let track = local.map(|l| match &ahead {
                Some(a) => a.track(view, l.id),
                None => view.track(l.id),
            });
            let voice = voice_line(
                voice.0.as_deref(),
                voice.1.as_deref(),
                voice.2.as_deref().copied().unwrap_or_default(),
            );
            let from = ComputerSource {
                fields: FieldSource {
                    view,
                    track,
                    climb: shown.climb.as_ref(),
                    totals,
                    units: units.map(|u| *u).unwrap_or_default(),
                },
                screens,
                screen: shown.screen,
                automatic: shown.automatic,
                link: &vr.link,
                frame: &vr.frame,
                voice: &voice,
                toast: urgent.toast,
                heart_rising: heart.is_some_and(|h| h.rising()),
                map: frame
                    .as_deref()
                    .zip(labels.as_deref())
                    .map(|(f, l)| (f, l.0.as_slice())),
            };
            let new = cv::computer_view(&from, &mut names);
            let old = draws.0.view.as_ref();
            let lamps = old.is_none_or(|v| v.top.lights != new.top.lights);
            let deg = |v: &ComputerView| v.turn.as_ref().map(|t| t.deg);
            let turned = deg(&new).filter(|d| old.and_then(deg) != Some(*d));
            if let (Some(deg), Some(m)) = (turned, &marks)
                && let Some(mut i) = images.get_mut(&m.turn)
            {
                i.data = crate::navi_map::turn_icon(deg).data;
            }
            if draws.0.take(new) {
                let v = draws.0.view.as_ref().expect("taken");
                let pictures = Pictures {
                    icons: icons.as_deref(),
                    marks: marks.as_deref(),
                };
                apply(v, &cv::layout(v), &pictures, &mut nodes);
                if let (Some(m), Some(f), Some(mut all), Some(own)) =
                    (&v.body.map, &frame, map_materials, screen_materials)
                    && let Some(h) = &own.map
                    && let Some(mut mat) = all.get_mut(h)
                {
                    mat.params = f.params(&m.frame);
                    mat.base = f.base.clone();
                    mat.route = f.route.clone();
                }
                // The housing's lamps show the same lights.
                if lamps
                    && let Some(h) = led
                    && let Some(mut m) = meshes.get_mut(&h.0)
                {
                    let c = lamp_colors(&m, &v.top.lights);
                    m.insert_attribute(Mesh::ATTRIBUTE_COLOR, c);
                }
            }
        }
        on = draws.0.draw(now, crate::switches::pipelines_pending());
    }
    for mut c in &mut cams {
        if c.is_active != on {
            c.is_active = on;
        }
    }
}

/// The banner now: the ride's message; else the open page's controls (the
/// globe's, 14I) or the start's controls hint while it lasts.
fn banner(
    vr: &super::VrSession,
    hint: &ControlsHint,
    now_s: f32,
    view: &RideView,
) -> Option<String> {
    let shown_hint = if vr.page_hint.is_empty() {
        hint.until_s
            .is_some_and(|t| now_s < t)
            .then_some(hint.text.as_str())
    } else {
        Some(vr.page_hint.as_str())
    };
    let ride = view
        .notice
        .as_ref()
        .or(view.app_message.as_ref())
        .or(view.strava_message.as_ref())
        .map(|m| navi_unit::fit(m, 40));
    toast_text(shown_hint, ride)
}

/// What a node of the screen has.
type SlotParts = (
    &'static Slot,
    &'static mut Node,
    Option<&'static mut Text>,
    Option<&'static mut TextFont>,
    Option<&'static mut TextColor>,
    Option<&'static mut BackgroundColor>,
    Option<&'static mut ImageNode>,
    Option<&'static mut UiTransform>,
);

/// What a slot gets: only what is set is written.
#[derive(Default)]
struct Look {
    /// `Some(false)`: not shown.
    on: Option<bool>,
    text: Option<String>,
    font: Option<f32>,
    color: Option<Color>,
    back: Option<Color>,
    image: Option<Handle<Image>>,
    turn_deg: Option<f32>,
    left: Option<f32>,
    top: Option<f32>,
    width: Option<f32>,
    height: Option<Val>,
}

impl Look {
    fn on(on: bool) -> Self {
        Self {
            on: Some(on),
            ..default()
        }
    }

    fn text(s: &str) -> Self {
        Self {
            text: Some(s.to_string()),
            ..default()
        }
    }
}

fn rgb(c: [u8; 4]) -> Color {
    Color::srgb_u8(c[0], c[1], c[2])
}

/// What slot `slot` shows of `v`.
#[allow(clippy::too_many_lines)] // one arm per node
fn look_of(slot: Slot, v: &ComputerView, l: &cv::Layout, pictures: &Pictures) -> Look {
    let body = &v.body;
    let map = body.map.as_ref();
    let ink = if v.night {
        Color::srgb(0.93, 0.94, 0.97)
    } else {
        Color::srgb(0.08, 0.08, 0.1)
    };
    match slot {
        Slot::Title => Look::text(&v.top.title),
        Slot::Clock => Look::text(&v.top.clock),
        Slot::Led(i) => Look {
            back: Some(v.top.lights.color(i)),
            ..default()
        },
        Slot::StatusRow => Look::on(v.status.is_some()),
        Slot::Status => Look::text(v.status.as_deref().unwrap_or("")),
        Slot::HeaderRow => Look::on(v.header.is_some()),
        Slot::Speed | Slot::Power | Slot::SpeedUnit => {
            let Some((speed, unit, power)) = &v.header else {
                return Look::default();
            };
            match slot {
                Slot::SpeedUnit => Look::text(unit),
                _ => Look {
                    font: Some(l.header),
                    ..Look::text(if slot == Slot::Speed { speed } else { power })
                },
            }
        }
        Slot::TurnRow => Look {
            back: Some(navi_unit::turn_ground(v.night)),
            ..Look::on(v.turn.is_some())
        },
        Slot::Arrow => Look {
            image: pictures.marks.map(|p| p.turn.clone()),
            ..default()
        },
        Slot::Distance => {
            let d = v.turn.as_ref().map_or("", |t| t.distance.as_str());
            Look {
                on: Some(!d.is_empty()),
                ..Look::text(d)
            }
        }
        Slot::Street => Look::text(v.turn.as_ref().map_or("", |t| t.street.as_str())),
        Slot::Map => Look {
            height: Some(px(l.body_h)),
            ..Look::on(map.is_some())
        },
        Slot::MapArrow => map.map_or_else(Look::default, |m| {
            let a = m.frame.anchor();
            Look {
                image: pictures.marks.map(|p| p.arrow.clone()),
                turn_deg: Some(m.arrow_deg as f32),
                left: Some(a[0] * cv::MAP_K - ARROW_PX / 2.0),
                top: Some(a[1] * cv::MAP_K - ARROW_PX / 2.0),
                ..default()
            }
        }),
        Slot::North => Look {
            image: pictures.marks.map(|p| p.compass.clone()),
            turn_deg: map.map(|m| m.north_deg as f32),
            ..default()
        },
        Slot::ScaleBar => Look {
            width: map.map(|m| m.scale.0),
            back: Some(ink),
            ..default()
        },
        Slot::ScaleText => Look {
            color: Some(ink),
            ..Look::text(map.map_or("", |m| m.scale.1.as_str()))
        },
        Slot::Dot(i) => match map.and_then(|m| m.dots.get(i).map(|d| (m, d))) {
            Some((m, (at, echo))) => Look {
                left: Some(at[0] - DOT_PX / 2.0),
                top: Some(at[1] - DOT_PX / 2.0),
                back: Some(if *echo {
                    let c = ocw_core::ECHO_CYAN.0;
                    Color::srgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
                } else {
                    rgb(Palette::of(m.shade).rider_dot)
                }),
                ..Look::on(true)
            },
            None => Look::on(false),
        },
        Slot::Here(i) => match map.and_then(|m| m.here[i]) {
            Some([left, top, side]) => Look {
                left: Some(left),
                top: Some(top),
                width: Some(side),
                height: Some(px(side)),
                ..Look::on(true)
            },
            None => Look::on(false),
        },
        Slot::Name(i) => match map.and_then(|m| m.names.get(i)) {
            Some(n) => Look {
                font: Some(n.font),
                left: Some(n.at[0]),
                top: Some(n.at[1]),
                width: Some(n.at[2]),
                color: Some(ink),
                back: Some(
                    rgb(Palette::of(if v.night { Shade::Night } else { Shade::Day }).ground)
                        .with_alpha(0.8),
                ),
                ..Look {
                    on: Some(true),
                    ..Look::text(&n.text)
                }
            },
            None => Look::on(false),
        },
        Slot::Bars => Look {
            height: Some(px(l.bars_h)),
            ..Look::on(!body.bars.is_empty())
        },
        Slot::Bar(i) => match body.bars.get(i) {
            Some((h, c)) => Look {
                height: Some(percent(h * 100.0)),
                back: Some(*c),
                ..default()
            },
            None => Look::default(),
        },
        Slot::BarRider => Look {
            left: body.rider_at.map(|x| (x * (cv::W - 2.0 * cv::PAD)).round()),
            ..Look::on(body.rider_at.is_some())
        },
        Slot::Cells => Look::on(!body.cells.is_empty()),
        Slot::Cell(i) => match l.cells.get(i) {
            Some(b) => Look {
                width: Some(b.w),
                height: Some(px(b.h)),
                ..Look::on(true)
            },
            None => Look::on(false),
        },
        Slot::CellIcon(i) => match body.cells.get(i).zip(l.cells.get(i)) {
            Some((c, b)) if b.icon => {
                let image = c.icon.and_then(|ic| pictures.icons?.get(ic).cloned());
                Look {
                    turn_deg: Some(c.turn_deg),
                    on: Some(image.is_some()),
                    image,
                    ..default()
                }
            }
            _ => Look::on(false),
        },
        Slot::CellLabel(i) => match body.cells.get(i).zip(l.cells.get(i)) {
            Some((c, b)) => Look::text(&b.label(c)),
            None => Look::text(""),
        },
        Slot::CellUnit(i) => match body.cells.get(i).zip(l.cells.get(i)) {
            Some((c, b)) if b.unit == UnitPlace::Value => Look::text(&c.unit),
            _ => Look::text(""),
        },
        Slot::CellValue(i) => match body.cells.get(i).zip(l.cells.get(i)) {
            Some((c, b)) => Look {
                font: Some(b.value),
                color: Some(c.color),
                ..Look::text(&c.value)
            },
            None => Look::text(""),
        },
        Slot::Line(i) => match body.lines.get(i) {
            Some((s, c)) => Look {
                on: Some(true),
                color: Some(*c),
                ..Look::text(s)
            },
            None => Look::on(false),
        },
        Slot::ToastBox => Look::on(v.toast.is_some()),
        Slot::Toast => Look::text(v.toast.as_deref().unwrap_or("")),
    }
}

/// Fills the nodes with `v` (only what differs, so that only it is laid
/// out again).
fn apply(v: &ComputerView, l: &cv::Layout, pictures: &Pictures, nodes: &mut Query<SlotParts>) {
    for (slot, mut node, text, font, color, back, image, turn) in nodes.iter_mut() {
        let k = look_of(*slot, v, l, pictures);
        let mut n = node.clone();
        if let Some(on) = k.on {
            n.display = if on { Display::Flex } else { Display::None };
        }
        if let Some(x) = k.left {
            n.left = px(x);
        }
        if let Some(y) = k.top {
            n.top = px(y);
        }
        if let Some(w) = k.width {
            n.width = px(w);
        }
        if let Some(h) = k.height {
            n.height = h;
        }
        node.set_if_neq(n);
        if let (Some(mut t), Some(s)) = (text, k.text)
            && t.0 != s
        {
            t.0 = s;
        }
        if let (Some(mut f), Some(size)) = (font, k.font)
            && f.font_size != FontSize::Px(size)
        {
            f.font_size = FontSize::Px(size);
        }
        if let (Some(mut c), Some(want)) = (color, k.color)
            && c.0 != want
        {
            c.0 = want;
        }
        if let (Some(mut b), Some(want)) = (back, k.back)
            && b.0 != want
        {
            b.0 = want;
        }
        if let (Some(mut i), Some(want)) = (image, k.image)
            && i.image != want
        {
            i.image = want;
        }
        if let (Some(mut t), Some(deg)) = (turn, k.turn_deg) {
            let r = Rot2::degrees(deg);
            if t.rotation != r {
                t.rotation = r;
            }
        }
    }
}

/// `vr computer size PERCENT | tilt DEG` (the settings `vr.computer_size`,
/// `vr.computer_tilt`), the same in both apps (the desktop's `vr`, the
/// browser's `vr` for WebXR): kept when VR is off, applied when it runs.
pub fn command(
    world: &mut World,
    what: Option<&str>,
    amount: Option<&str>,
) -> Result<String, String> {
    let mut s = world
        .get_resource::<ComputerSettings>()
        .copied()
        .unwrap_or_default();
    let show = |s: &ComputerSettings| {
        format!(
            "bike computer: size {:.0} %, tilt {:+.0}° (toward the rider)",
            s.setup.size * 100.0,
            s.setup.tilt_deg
        )
    };
    let Some(what) = what else {
        let drawn = world.get_resource::<ScreenDraws>().map(|d| {
            format!(
                "; the screen has made {} pictures in {} frames",
                d.0.pictures, d.0.frames
            )
        });
        return Ok(show(&s) + &drawn.unwrap_or_default());
    };
    let n: f32 = amount
        .ok_or("a number: vr computer size 275 | vr computer tilt -10")?
        .trim_end_matches(['%', '°'])
        .parse()
        .map_err(|_| "a number")?;
    s.setup = match what {
        "size" => ComputerSetup::new(n, s.setup.tilt_deg),
        "tilt" => ComputerSetup::new(s.setup.size * 100.0, n),
        _ => return Err("size or tilt".into()),
    };
    world.insert_resource(s);
    Ok(show(&s))
}

#[cfg(test)]
mod tests {
    /// Q10 (2026-11-17): the controls are on the screen for 5 s when the
    /// headset starts showing the ride, unless a ride message needs it.
    #[test]
    fn the_controls_hint_shows_unless_a_message_needs_the_banner() {
        let hint = Some(super::CONTROLS_HINT);
        assert_eq!(
            super::toast_text(hint, None).as_deref(),
            Some(super::CONTROLS_HINT)
        );
        assert_eq!(
            super::toast_text(hint, Some("Dead end in 800 m".into())).as_deref(),
            Some("Dead end in 800 m")
        );
        assert_eq!(super::toast_text(None, None), None);
        assert!(super::CONTROLS_HINT.contains("Right stick: ride"));
        assert!(super::CONTROLS_HINT.contains("L grip: next screen"));
        assert!(super::CONTROLS_HINT.contains("Left stick: menu"));
        assert!(super::CONTROLS_HINT.contains("hold R: log"));
        assert_eq!(super::HINT_S, 5.0);
    }

    use super::*;
    use crate::navi_screens::NaviScreen;
    use ocw_core::ProfileId;

    /// Every bike of the game gets the unit on its bar: ahead of the bar
    /// (or the TT extensions' tips), readable at the default size from the
    /// rider's steady eye.
    #[test]
    fn the_unit_fits_every_bike() {
        let rig = ocw_assets::shipped::rider_rig();
        for p in ProfileId::ALL {
            let bike = ocw_assets::shipped::bike_rig(p);
            let bar = bar_mount(&bike);
            let body = ocw_assets::pose::BodyFit::new(&rig, &bike, 1.0);
            // The seated eye, the cranks level (main's VR eye point).
            let eye = ocw_assets::pose::eye_point(&body, 0.0);
            let pl = computer::place(&bar, eye, &ComputerSetup::default());
            let front = match bar.aero_tips {
                Some(t) => t.z - 0.02,
                None => bar.clamp.z - computer::BAR_RADIUS_M,
            };
            for c in pl.corners() {
                assert!(c.z < front, "{p:?}: {c} behind {front}");
            }
            let deg = pl.glyph_deg(eye, computer::MIN_FONT_PX);
            assert!(deg >= computer::LEGIBLE_DEG, "{p:?}: {deg}°");
            // Below the eye, in front of it.
            let (c, _) = pl.screen();
            assert!(c.y < eye.y - 0.2 && c.z < eye.z, "{p:?}: {c} eye {eye}");
            assert_eq!(bar.aero_tips.is_some(), p == ProfileId::TimeTrial);
        }
    }

    /// The model file is there and is the generator's.
    #[test]
    fn the_model_file_is_the_generators() {
        assert_eq!(format!("{MODEL}.glb"), ocw_assets::computer::FILE);
        let m = ocw_assets::library::library()
            .get(MODEL)
            .expect("in the library");
        assert!(m.position(ocw_assets::computer::SCREEN_ANCHOR).is_some());
        let parts = meshes_of(&m);
        assert!(parts.iter().any(|(_, s, _)| s == "computer_led"));
        assert!(parts.iter().any(|(_, s, _)| s == "computer_body"));
    }

    /// The app's side with a fake headset: `secs` of frames at 72 Hz.
    fn app(view: RideView) -> App {
        use crate::navi_map::{NaviMapInfo, ShowMap};
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Image>()
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<NaviMapMaterial>()
            .init_resource::<ShowMap>()
            .init_resource::<NaviMapInfo>()
            .init_resource::<NaviMapFrame>()
            .init_resource::<NaviMapLabels>()
            .insert_resource(super::super::VrSession {
                shown: true,
                px_per_degree: computer::QUEST1_PX_PER_DEGREE,
                ..default()
            })
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_secs_f64(1.0 / 72.0),
            ))
            .insert_resource(view)
            .add_systems(Update, crate::navi_screens::update_screens);
        crate::navi_screens::add(&mut app);
        plugin(&mut app);
        // No avatar here: the layout's density at the default size.
        app.world_mut()
            .resource_mut::<Mounted>()
            .layout_px_per_degree = 70.0;
        app
    }

    fn run(app: &mut App, secs: f64) {
        for _ in 0..(secs * 72.0).round() as usize {
            app.update();
        }
    }

    fn pictures(app: &App) -> u64 {
        app.world().resource::<ScreenDraws>().0.pictures
    }

    fn slot_text(app: &mut App, slot: Slot) -> String {
        let w = app.world_mut();
        w.query::<(&Slot, &Text)>()
            .iter(w)
            .find(|(s, _)| **s == slot)
            .map(|(_, t)| t.0.clone())
            .unwrap()
    }

    fn drawing(app: &mut App) -> bool {
        let w = app.world_mut();
        w.query_filtered::<&Camera, With<ScreenCamera>>()
            .single(w)
            .unwrap()
            .is_active
    }

    /// The screen is drawn only when something it shows changes: nothing
    /// while the ride stands still, at most four pictures a second while
    /// every number moves, a new screen in the next frame.
    #[test]
    fn the_screen_is_drawn_only_when_it_changes() {
        let mut app = app(crate::status_line::tests::full_view());
        run(&mut app, 8.0);
        let still = pictures(&app);
        assert!(!drawing(&mut app));
        run(&mut app, 10.0);
        assert_eq!(pictures(&app), still, "nothing changed");
        // The power changes in every frame.
        for i in 0..720 {
            app.world_mut().resource_mut::<RideView>().riders[0].power_w = 200.0 + f64::from(i);
            app.update();
        }
        let ten_s = pictures(&app) - still;
        assert!((35..=41).contains(&ten_s), "{ten_s} pictures in 10 s");
        // The next screen comes with the next frame.
        run(&mut app, 1.0);
        let before = pictures(&app);
        app.world_mut()
            .resource_mut::<NaviScreens>()
            .choose(NaviScreen::Ride);
        app.update();
        assert_eq!(pictures(&app), before + 1);
        assert!(drawing(&mut app));
        assert_eq!(slot_text(&mut app, Slot::Title), "RIDE 2/5");
        assert_eq!(slot_text(&mut app, Slot::CellValue(0)), "32.4");
        // The headset off: nothing is drawn, on again it starts anew.
        let shown = |app: &mut App, on: bool| {
            app.world_mut()
                .resource_mut::<super::super::VrSession>()
                .shown = on;
            app.update();
        };
        shown(&mut app, false);
        assert!(!drawing(&mut app));
        shown(&mut app, true);
        assert!(drawing(&mut app));
    }

    /// The texture takes the headset's resolution (Quest 1: 240 × 348).
    #[test]
    fn the_texture_takes_the_headsets_resolution() {
        let mut app = app(crate::status_line::tests::full_view());
        app.update();
        let size = |app: &mut App| {
            let h = app.world().resource::<ComputerImage>().0.clone();
            let s = app.world().resource::<Assets<Image>>().get(&h).unwrap();
            (s.width(), s.height())
        };
        assert_eq!(size(&mut app), (240, 348));
        app.world_mut()
            .resource_mut::<super::super::VrSession>()
            .px_per_degree = 25.0;
        app.update();
        assert_eq!(size(&mut app), (420, 609));
    }

    /// After a hit the Status screen shows by itself, as on the desktop.
    #[test]
    fn a_hit_shows_the_status_screen_by_itself() {
        let mut app = app(crate::status_line::tests::full_view());
        run(&mut app, 1.0);
        assert_eq!(slot_text(&mut app, Slot::Title), "MAP 1/5");
        let mut v = app.world_mut().resource_mut::<RideView>();
        v.damage.as_mut().unwrap().loss = Some("−12 % bike".into());
        app.update();
        app.update();
        assert_eq!(slot_text(&mut app, Slot::Title), "STATUS AUTO");
        assert_eq!(slot_text(&mut app, Slot::CellLabel(1)), "Bike");
    }

    /// With the navi hidden the unit keeps speed, power and the profile.
    #[test]
    fn the_hidden_step_keeps_speed_and_power() {
        let mut app = app(crate::status_line::tests::full_view());
        app.world_mut().resource_mut::<crate::navi_map::ShowMap>().0 = false;
        run(&mut app, 1.0);
        assert_eq!(slot_text(&mut app, Slot::Title), "");
        assert_eq!(slot_text(&mut app, Slot::CellValue(0)), "32.4");
        assert_eq!(slot_text(&mut app, Slot::CellValue(1)), "245");
    }

    /// The navi on the screen and the unit in VR are the same device (spec
    /// 3.2 *One device*): as drawn, every screen, layout and value has the
    /// same name, number and unit on both, and the same title, clock,
    /// lights and colours.
    #[test]
    #[allow(clippy::too_many_lines)] // one app, every screen
    fn the_navi_and_the_unit_show_the_same() {
        use crate::navi_config::{LAYOUTS, NaviValue};
        use crate::navi_map::{NaviMapInfo, ShowMap};
        use crate::navi_screens::{
            Cell, CellLabel, CellUnit, CellValue, Light, NaviScreens, ScreenClock, ScreenTitle,
            draw_screens, draw_top, spawn_panel, spawn_top, update_screens,
        };
        let mut view = crate::status_line::tests::full_view();
        view.sky = Some(crate::sky::SkyView {
            sky: ocw_sky::Sky::at(1_782_907_200_000, &ocw_sky::Zone::utc(), (47.1, 9.5), 0.0),
            hud: String::new(),
        });
        view.rider_mass_kg = Some(70.0);
        view.position = Some((47.1, 9.5, 1234.4));
        view.climbing_m = Some(1049.0);
        let mut app = app(view);
        app.insert_resource(NaviMapInfo {
            rect: Some([0.0, 0.0, 254.0, 350.0]),
            map: [240.0, 264.0],
            max_h: 600.0,
            max_w: 400.0,
            ..default()
        })
        .insert_resource(ShowMap(true))
        .insert_resource(Units::Metric)
        .add_systems(
            Update,
            (draw_screens, draw_top).chain().after(update_screens),
        );
        app.world_mut()
            .commands()
            .spawn(Node::default())
            .with_children(|d| {
                spawn_top(d);
                spawn_panel(d);
            });
        run(&mut app, 2.0);
        // "Speed km/h" + "32.4" and "Speed" + "32.4" + "km/h" read the same.
        fn read(cells: Vec<(String, String, String)>) -> Vec<(String, String)> {
            let one = |(name, value, unit): (String, String, String)| {
                (format!("{name} {unit}").trim_end().to_string(), value)
            };
            cells.into_iter().map(one).collect()
        }
        fn on_screen(app: &mut App) -> Vec<(String, String)> {
            let w = app.world_mut();
            let mut on: Vec<usize> = w
                .query::<(&Cell, &Node)>()
                .iter(w)
                .filter(|(_, n)| n.display == Display::Flex)
                .map(|(c, _)| c.0)
                .collect();
            on.sort_unstable();
            let mut q = w.query::<(
                &Text,
                Option<&CellLabel>,
                Option<&CellValue>,
                Option<&CellUnit>,
            )>();
            let mut cells = vec![(String::new(), String::new(), String::new()); on.len()];
            for (t, l, v, u) in q.iter(w) {
                let at = |i: usize| on.iter().position(|x| *x == i);
                if let Some(i) = l.and_then(|l| at(l.0)) {
                    cells[i].0 = t.0.clone();
                }
                if let Some(i) = v.and_then(|v| at(v.0)) {
                    cells[i].1 = t.0.clone();
                }
                if let Some(i) = u.and_then(|u| at(u.0)) {
                    cells[i].2 = t.0.clone();
                }
            }
            read(cells)
        }
        fn in_vr(app: &mut App) -> Vec<(String, String)> {
            let n = (0..cv::MAX_CELLS)
                .filter(|i| {
                    let w = app.world_mut();
                    let mut q = w.query::<(&Slot, &Node)>();
                    q.iter(w)
                        .any(|(s, n)| *s == Slot::Cell(*i) && n.display == Display::Flex)
                })
                .count();
            let cell = |app: &mut App, i| {
                (
                    slot_text(app, Slot::CellLabel(i)),
                    slot_text(app, Slot::CellValue(i)),
                    slot_text(app, Slot::CellUnit(i)),
                )
            };
            read((0..n).map(|i| cell(app, i)).collect())
        }
        let check = |app: &mut App, what: &str| {
            // Until the unit looked at the ride again.
            run(app, 0.6);
            let (screen, vr) = (on_screen(app), in_vr(app));
            assert!(!vr.is_empty(), "{what}");
            // With damage the unit has the rider's and the bike's condition
            // as fields (the navi has the damage widget) and no room for the
            // rain.
            let damage = what.contains("damage");
            let vr_fields = if damage { &vr[2..] } else { &vr[..] };
            assert_eq!(&screen[..vr_fields.len()], vr_fields, "{what}");
            if damage {
                let v = app.world().resource::<RideView>();
                let d = v.damage.as_ref().unwrap();
                for (m, name, cell) in [(&d.rider, "Rider %", &vr[0]), (&d.bike, "Bike %", &vr[1])]
                {
                    assert_eq!(cell.0, name);
                    assert_eq!(cell.1, format!("{}{}", m.status.icon(), m.pct));
                }
            } else {
                assert_eq!(screen.len(), vr.len(), "{what}");
            }
            let title = slot_text(app, Slot::Title);
            let clock = slot_text(app, Slot::Clock);
            assert_eq!(clock, "☼ 12:00");
            let w = app.world_mut();
            let mut q = w.query::<(&Text, Has<ScreenTitle>, Has<ScreenClock>)>();
            for (t, is_title, is_clock) in q.iter(w) {
                if is_title {
                    assert_eq!(t.0, title, "{what}");
                }
                if is_clock {
                    assert_eq!(t.0, clock, "{what}");
                }
            }
            let mut q = w.query::<(&Light, &BackgroundColor)>();
            let mut lights: Vec<_> = q.iter(w).map(|(l, c)| (l.0, c.0)).collect();
            lights.sort_by_key(|l| l.0);
            let mut q = w.query::<(&Slot, &BackgroundColor)>();
            let mut leds: Vec<_> = q
                .iter(w)
                .filter_map(|(s, c)| match s {
                    Slot::Led(i) => Some((*i, c.0)),
                    _ => None,
                })
                .collect();
            leds.sort_by_key(|l| l.0);
            assert_eq!(lights.len(), navi_unit::LIGHTS);
            assert_eq!(lights, leds, "{what}");
            // The seven lamps on the housing too, left to right (the model
            // builds them in that order).
            let mesh = w.resource::<LampMesh>().0.clone();
            let mesh = w.resource::<Assets<Mesh>>().get(&mesh).unwrap();
            let Some(bevy::mesh::VertexAttributeValues::Float32x4(lamps)) =
                mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("the lamps have their colours");
            };
            assert_eq!(lamps.len() % navi_unit::LIGHTS, 0);
            for (i, lamp) in lamps.chunks(lamps.len() / navi_unit::LIGHTS).enumerate() {
                let want = LinearRgba::from(lights[i].1).to_f32_array();
                assert!(lamp.iter().all(|c| *c == want), "{what}: lamp {i}");
            }
        };
        for units in [Units::Metric, Units::Imperial] {
            app.insert_resource(units);
            // Every value there is, in every layout, on an own screen.
            app.world_mut()
                .resource_mut::<NaviScreens>()
                .configure(|c| c.set_screens("own1, map, ride, climb, totals, status"))
                .unwrap();
            for n in LAYOUTS {
                for from in (0..NaviValue::ALL.len()).step_by(n) {
                    let words: Vec<&str> = (from..from + n)
                        .map(|i| NaviValue::ALL[i % NaviValue::ALL.len()].word())
                        .collect();
                    let words = words.join(", ");
                    let mut s = app.world_mut().resource_mut::<NaviScreens>();
                    s.configure(|c| c.set_fields(NaviScreen::Own(1), &words))
                        .unwrap();
                    s.choose(NaviScreen::Own(1));
                    check(&mut app, &format!("{units:?} own: {words}"));
                }
            }
            for s in &NaviScreen::DEFAULT[1..] {
                app.world_mut().resource_mut::<NaviScreens>().choose(*s);
                let what = match s {
                    NaviScreen::Status => "damage".to_string(),
                    s => format!("{units:?} {s:?}"),
                };
                check(&mut app, &what);
            }
            let damage = app.world_mut().resource_mut::<RideView>().damage.take();
            check(&mut app, "Status, nothing to hurt");
            app.world_mut().resource_mut::<RideView>().damage = damage;
        }
    }

    /// The status row says the voice call (spec 7.1.13): the panel's
    /// short line, nothing without a call or with the panel off.
    #[test]
    fn the_status_row_says_the_voice_call() {
        use crate::voice::VoiceHud;
        use crate::voice_panel::{FakeVoicePanel, VoicePanelMode, demo};
        let mode = VoicePanelMode::default();
        assert_eq!(voice_line(None, None, mode), "");
        let mut hud = VoiceHud::default();
        assert_eq!(voice_line(Some(&hud), None, mode), "", "no voice");
        hud.panel = demo("mic-off").unwrap();
        assert_eq!(voice_line(Some(&hud), None, mode), "MIC off (4)");
        assert_eq!(voice_line(Some(&hud), None, VoicePanelMode::Off), "");
        let fake = FakeVoicePanel(demo("others"));
        let line = voice_line(Some(&hud), Some(&fake), mode);
        assert_eq!(line, "MIC on (6) Bea+4");
        assert!(line.chars().count() <= 16, "fits the row");
    }
}
