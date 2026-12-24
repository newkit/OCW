//! The simulated aircraft in the sky (spec 14 Phase 18, 18C, 18E T8):
//! what [`RideView::air`] holds – the airliners, small planes,
//! helicopters, gliders and balloons of `ocw_sim::air` – drawn with their
//! model files (T6, `artwork/3dmodels/vehicles/`).
//!
//! - **Level of detail:** the near model close by, its `lod1` beyond
//!   ([`lod_m`]), and far away the `lod1` kept at least
//!   [`MIN_PX`] pixels big – an airliner at cruise is a lit dot with its
//!   trail, not nothing; no new textures (the WebGL 2 budget, the iPhone's
//!   memory).
//! - **Lights** ([`crate::air_lights`]): the steady position lights (red
//!   left, green right, white tail) from dusk on, the flashing red beacon
//!   and white strobes day and night, as faint or bright as their candela
//!   at that distance: all of them one mesh of soft points. The lamp
//!   lenses on the model go on and off with them; the balloon's burner is
//!   a dot when it fires.
//! - **Moving parts:** propellers and rotors spin with the aircraft's
//!   rotor speed; an airliner's gear is down near the ground only.
//! - **Contrails:** one ribbon mesh for all trails, facing the camera,
//!   widening and fading with age, tinted by the low sun, without fog –
//!   seen above the haze as in life.
//!
//! - **Live aircraft** (18E T10) are drawn the same way; while they are,
//!   their source's credit ([`AirView::attribution`], "Aircraft data:
//!   adsb.lol (ODbL)") stands small in the lower left corner, above the
//!   place line (the lower right holds the map).
//!
//! Aircraft are never shadow casters and never touch anything.

use std::collections::HashMap;

use bevy::asset::RenderAssetUsages;
use bevy::camera::visibility::{NoFrustumCulling, VisibilityRange};
use bevy::light::NotShadowCaster;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::prelude::*;
use ocw_assets::model::Model;
use ocw_sim::air::upper::Contrail;
use ocw_sim::air::{AirKind, AircraftNow, Heard};

use crate::RideView;
use crate::air_lights::{self, Cover, Eye, Glow, Lamp, LampSpot};
use crate::camera::FollowCamera;

/// What the sky's aircraft are this frame (written by the client, spec
/// 18A: the rider's own view, `traffic.air`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AirView {
    /// The aircraft drawn (the nearest within the quality's budget).
    pub aircraft: Vec<AircraftNow>,
    /// The aircraft heard, each from where its sound now arriving left
    /// (empty with `traffic.sound off`).
    pub heard: Vec<Heard>,
    /// Where the listener is and which way it faces (x, z).
    pub listener: [f64; 3],
    pub listener_forward: [f64; 2],
    /// The live data's credit while live aircraft are drawn (ODbL:
    /// attribution); `None` for the simulated sky.
    pub attribution: Option<String>,
}

/// Never smaller than this on the screen (px).
pub const MIN_PX: f32 = 3.0;
/// The size on the screen (px) of the UFO's lights and a balloon's burner.
pub const DOT_PX: f32 = 2.2;

/// How much an aircraft of `size_m` is enlarged at `dist` m with `focal`
/// px per radian: never smaller than [`MIN_PX`] on the screen, and true
/// size (1) whenever it is that big anyway – up close and well beyond the
/// switch to `lod1` – so only far dots grow.
pub fn draw_scale(dist: f32, focal: f32, size_m: f32) -> f32 {
    (MIN_PX * dist.max(1.0) / focal / size_m).clamp(1.0, 80.0)
}

/// Where a kind switches to `lod1` (m): aircraft are big and far.
pub fn lod_m(kind: AirKind) -> f32 {
    match kind {
        AirKind::Airliner => 900.0,
        AirKind::Balloon => 500.0,
        _ => 300.0,
    }
}

/// How many aircraft and whether contrails, by the quality level (18A's
/// budget table).
pub fn budget(level: crate::quality::QualityLevel) -> (usize, bool) {
    use crate::quality::QualityLevel as Q;
    match level {
        Q::High => (30, true),
        Q::Medium | Q::Vr => (20, true),
        Q::Low => (10, true),
        Q::Quest1 => (6, false),
        Q::Headset => (4, false),
    }
}

pub struct AircraftPlugin;

impl Plugin for AircraftPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<AirModels>()
            .init_resource::<Planes>()
            .add_systems(
                PostUpdate,
                (sync_aircraft, air_glows, contrails)
                    .chain()
                    .before(TransformSystems::Propagate),
            )
            .add_systems(Startup, spawn_credit)
            .add_systems(Update, (dock_credit, update_credit).chain());
    }
}

/// The live data's credit on the screen.
#[derive(Component)]
struct AirCredit;

fn spawn_credit(mut commands: Commands) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            bottom: px(40),
            left: px(12),
            ..default()
        },
        Text::new(""),
        TextFont {
            font_size: 14.0.into(),
            ..default()
        },
        TextColor(Color::srgba(1.0, 1.0, 1.0, 0.7)),
        Visibility::Hidden,
        AirCredit,
    ));
}

/// The credit's widest line on a compact HUD (UI px): it wraps there, as
/// wide as the compact elevation profile below it.
fn credit_width(layout: Option<&crate::hud_fit::HudLayout>) -> Val {
    match layout {
        Some(l) if l.compact => px(crate::hud::profile_size(l.ui_px, true).x.max(120.0)),
        _ => Val::Auto,
    }
}

/// Puts the credit at the top of the HUD's bottom-left column, above the
/// elevation profile (spec 18J; before, it stood at a fixed 40 px from the
/// bottom and covered the profile): the column's children flow, so it
/// never overlaps the profile or the GPS line, on any window size. Without
/// a HUD it keeps its own place, bottom left.
fn dock_credit(
    mut commands: Commands,
    layout: Option<Res<crate::hud_fit::HudLayout>>,
    column: Query<Entity, With<crate::hud::HudBottomLeft>>,
    mut credit: Query<(Entity, &mut Node, Has<ChildOf>), With<AirCredit>>,
) {
    let Ok(column) = column.single() else { return };
    for (e, mut node, docked) in &mut credit {
        if !docked {
            node.position_type = PositionType::Relative;
            node.bottom = Val::Auto;
            node.left = Val::Auto;
            commands.entity(column).insert_children(0, &[e]);
        }
        let width = credit_width(layout.as_deref());
        if node.max_width != width {
            node.max_width = width;
        }
    }
}

/// The credit text of a view (`None`: hidden).
pub fn credit(view: Option<&AirView>) -> Option<&str> {
    view?.attribution.as_deref().filter(|a| !a.is_empty())
}

fn update_credit(
    view: Option<Res<RideView>>,
    mut q: Query<(&mut Text, &mut Visibility), With<AirCredit>>,
) {
    let want = view.as_deref().and_then(|v| credit(v.air.as_ref()));
    for (mut text, mut vis) in &mut q {
        // Visible, not inherited: the ODbL credit stays while the HUD is
        // hidden (`hud off`), at its place in the column.
        let shown = if want.is_some() {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
        if *vis != shown {
            *vis = shown;
        }
        if let Some(c) = want
            && text.0 != c
        {
            text.0 = c.to_owned();
        }
    }
}

/// A mesh part with its slot colour.
#[derive(Clone)]
struct Part {
    mesh: Handle<Mesh>,
    slot: String,
    color: [f32; 4],
    /// A lamp's lens: on and off with its light.
    lamp: Option<Lamp>,
}

/// A spinning part: its pivot in the model and its axis.
#[derive(Clone)]
struct Spinner {
    pivot: Transform,
    axis: Vec3,
    /// Revolutions per second at full speed (the real rate, v7.08).
    rate: f32,
    blades: u32,
    parts: Vec<Part>,
    /// The motion-blur disc in the pivot's frame (drawn as the blades
    /// blur, [`disc_blend`]).
    disc: Option<Handle<Mesh>>,
}

/// A landing-gear leg (`gear_*`): it swings about `pivot` (the leg's
/// top) by `up_angle` about `axis` into the bay as it retracts.
#[derive(Clone)]
struct Leg {
    pivot: Transform,
    axis: Vec3,
    up_angle: f32,
    parts: Vec<Part>,
}

/// Seconds the gear takes to swing in or out (v7.08).
pub const GEAR_TRAVEL_S: f32 = 5.0;

/// A spinner's real rate (revolutions per second in flight) and its
/// blades, by model and node (v7.08; the user, 2026-11-28: "the rotor of
/// a helicopter spins way faster"): a light helicopter's main rotor
/// ~450 rpm and its tail rotor ~2,000, the medium transport helicopter's
/// ~215 and ~1,150, a piston plane's propeller ~2,400 rpm.
pub fn spin_rate(model: &str, node: &str) -> (f32, u32) {
    let medium = model.contains("medium");
    match node {
        "prop" => (40.0, 2),
        "rotor_main" if medium => (3.6, 5),
        "rotor_main" => (7.5, 3),
        "rotor_tail" if medium => (19.0, 3),
        "rotor_tail" => (33.0, 2),
        _ => (5.0, 2),
    }
}

/// How much a rotor of `blades` turning `rev_s` is drawn as its blur disc
/// (0: solid blades … 1: the disc only): by the blades' passing rate
/// alone – solid under 6 Hz, the disc from 15 Hz – so it looks the same at
/// any video or frame rate (at 30 or 60 fps such rates alias: the blades
/// would seem slow, still or turning backwards).
pub fn disc_blend(rev_s: f32, blades: u32) -> f32 {
    let pass = rev_s.abs() * blades as f32;
    ((pass - 6.0) / 9.0).clamp(0.0, 1.0)
}

/// The rotor's angle after `dt` seconds at `rev_s` (time-based, so the
/// same after a second at any frame rate).
pub fn spin_step(angle: f32, dt: f32, rev_s: f32) -> f32 {
    (angle + dt * rev_s * std::f32::consts::TAU).rem_euclid(std::f32::consts::TAU)
}

/// The blur disc of a rotor of radius `r` about `axis` (in its pivot's
/// frame): an annulus of soft radial streaks in `color`, its rim a little
/// darker, coned up by `cone` (rad) as a main rotor in flight.
fn disc_mesh(axis: Vec3, r: f32, color: [f32; 4], blades: u32, cone: f32) -> Mesh {
    let n = 48u32;
    let u = if axis.y.abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let v = axis.cross(u).normalize();
    let u = v.cross(axis).normalize();
    let mut pos = Vec::new();
    let mut col = Vec::new();
    let mut idx = Vec::new();
    let rings = [0.12f32, 0.55, 0.97, 1.0];
    let alpha = [0.18f32, 0.5, 0.62, 0.85];
    // A blur reads as a grey veil of the blades' dark colour.
    let color = [
        color[0] * 0.5 + 0.05,
        color[1] * 0.5 + 0.05,
        color[2] * 0.5 + 0.05,
        1.0,
    ];
    for k in 0..n {
        let th = k as f32 / n as f32 * std::f32::consts::TAU;
        let streak = 0.75 + 0.25 * (th * blades as f32 * 2.0).sin();
        for (ri, rf) in rings.iter().enumerate() {
            let rr = r * rf;
            pos.push(((u * th.cos() + v * th.sin()) * rr + axis * (rr * cone.tan())).to_array());
            col.push([color[0], color[1], color[2], alpha[ri] * streak]);
        }
    }
    let m = rings.len() as u32;
    for k in 0..n {
        let k2 = (k + 1) % n;
        for ri in 0..m - 1 {
            let (a, b, c, d) = (k * m + ri, k2 * m + ri, k2 * m + ri + 1, k * m + ri + 1);
            idx.extend_from_slice(&[a, b, c, a, c, d]);
        }
    }
    let nor = vec![axis.to_array(); pos.len()];
    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    mesh.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
    mesh.insert_indices(Indices::U32(idx));
    mesh
}

/// One model's meshes (a kind has one or more, 18G).
#[derive(Clone)]
struct KindModel {
    near: Vec<Part>,
    far: Vec<Part>,
    gear: Vec<Leg>,
    spinners: Vec<Spinner>,
    lamps: Vec<LampSpot>,
    /// The model's largest extent (m).
    size_m: f32,
}

#[derive(Resource, Default)]
struct AirModels {
    /// By model id ([`AircraftNow::model_id`]).
    kinds: HashMap<&'static str, KindModel>,
    materials: HashMap<(String, [u32; 4], bool), Handle<StandardMaterial>>,
    /// The burner's dot.
    dot: Option<(Handle<Mesh>, Handle<StandardMaterial>)>,
    /// The lights' points.
    glow: Option<Handle<Mesh>>,
    trail: Option<(Handle<Mesh>, Handle<StandardMaterial>)>,
}

#[derive(Resource, Default)]
struct Planes {
    roots: HashMap<u64, Entity>,
    trail: Option<Entity>,
    glow: Option<Entity>,
}

#[derive(Component)]
struct Plane {
    /// The attitude of the last frame (kept while standing).
    last: Quat,
}

#[derive(Component)]
struct Spin {
    pivot: Transform,
    axis: Vec3,
    rate: f32,
    angle: f32,
    owner: u64,
}

/// The solid blades of a spinner (hidden once its disc takes over).
#[derive(Component)]
struct Blades {
    owner: u64,
    rate: f32,
    blades: u32,
}

/// A spinner's blur disc and its own material (its alpha the blend).
#[derive(Component)]
struct Disc {
    owner: u64,
    rate: f32,
    blades: u32,
    material: Handle<StandardMaterial>,
    /// The alpha set last.
    alpha: f32,
}

#[derive(Component)]
struct GearPart {
    owner: u64,
    pivot: Transform,
    axis: Vec3,
    up_angle: f32,
    /// 0 up … 1 down.
    ext: f32,
}

impl GearPart {
    /// The leg swung `up_angle` × (1 − ext) about its top.
    fn transform(&self) -> Transform {
        self.pivot
            * Transform::from_rotation(Quat::from_axis_angle(
                self.axis,
                self.up_angle * (1.0 - self.ext),
            ))
    }
}

/// The gear's extension (0 up … 1 down) after `dt` s moving towards
/// `down` over [`GEAR_TRAVEL_S`] (eased by the caller's transform).
pub fn gear_travel(ext: f32, down: bool, dt: f32) -> f32 {
    let step = dt / GEAR_TRAVEL_S;
    if down {
        (ext + step).min(1.0)
    } else {
        (ext - step).max(0.0)
    }
}

/// A blur disc's material: unlit, alpha-blended, both sides, its vertex
/// colours (the blades' colour and streaks) times `alpha`.
fn disc_material(alpha: f32) -> StandardMaterial {
    StandardMaterial {
        base_color: Color::linear_rgba(1.0, 1.0, 1.0, alpha),
        alpha_mode: AlphaMode::Blend,
        unlit: true,
        cull_mode: None,
        double_sided: true,
        fog_enabled: false,
        ..default()
    }
}

/// A balloon's burner as a dot.
#[derive(Component)]
struct Dot {
    owner: u64,
    at: Vec3,
}

/// A lamp's lens on the model, with its material off and on.
#[derive(Component)]
struct Lens {
    lamp: Lamp,
    owner: u64,
    off: Handle<StandardMaterial>,
    on: Handle<StandardMaterial>,
}

/// About the size of a lens (m): farther than this shows on a pixel only
/// the light's point is drawn.
const LENS_M: f32 = 0.2;

/// The mesh of all aircraft's lights.
#[derive(Component)]
struct LightGlow;

#[derive(Component)]
struct TrailRibbon;

/// The group a node's meshes belong to.
#[derive(Debug, Clone, PartialEq)]
enum Group {
    Body,
    Far,
    Gear(usize),
    Spin(usize),
}

pub(crate) fn mesh_of(
    p: &ocw_assets::model::Primitive,
    xf: bevy::math::Affine3A,
    shade: f32,
) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    let pos: Vec<[f32; 3]> = p
        .positions
        .iter()
        .map(|v| xf.transform_point3(Vec3::from(*v)).to_array())
        .collect();
    let nor: Vec<[f32; 3]> = p
        .normals
        .iter()
        .map(|v| {
            xf.transform_vector3(Vec3::from(*v))
                .normalize_or_zero()
                .to_array()
        })
        .collect();
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, nor);
    if p.colors.len() == p.positions.len() {
        let c: Vec<[f32; 4]> = p
            .colors
            .iter()
            .map(|c| ocw_assets::model::shaded(*c, shade))
            .collect();
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, c);
    }
    m.insert_indices(Indices::U32(p.indices.clone()));
    m
}

/// The meshes of one model file, grouped.
fn kind_model(id: &str, model: &Model, meshes: &mut Assets<Mesh>) -> KindModel {
    let lod = model.node("lod1");
    let spin_names = [
        ("prop", Vec3::Z),
        ("rotor_main", Vec3::Y),
        ("rotor_tail", Vec3::X),
    ];
    let mut spinners: Vec<Spinner> = spin_names
        .iter()
        .filter_map(|(n, axis)| {
            let i = model.node(n)?;
            let w = model.world(i);
            let (rate, blades) = spin_rate(id, n);
            Some(Spinner {
                pivot: Transform::from_matrix(Mat4::from(w)),
                axis: *axis,
                rate,
                blades,
                parts: Vec::new(),
                disc: None,
            })
        })
        .collect();
    let spin_nodes: Vec<usize> = spin_names
        .iter()
        .filter_map(|(n, _)| model.node(n))
        .collect();
    let mut radius = vec![0.0f32; spin_nodes.len()];
    let mut blade_color = vec![[0.1f32, 0.1, 0.1, 1.0]; spin_nodes.len()];
    // The gear legs: the outermost `gear_*` nodes of the near model.
    let leg_nodes: Vec<usize> = (0..model.nodes.len())
        .filter(|&i| {
            model.nodes[i].name.starts_with("gear_")
                && !lod.is_some_and(|l| model.is_below(i, l))
                && model.nodes[i]
                    .parent
                    .is_none_or(|p| !model.under_named(p, |s| s.starts_with("gear_")))
        })
        .collect();
    let mut legs: Vec<Leg> = leg_nodes
        .iter()
        .map(|&g| {
            let at = Vec3::from(model.world(g).translation);
            let top = model
                .bounds_where(|i| model.is_below(i, g))
                .map_or(at.y, |(_, hi)| hi.y);
            let name = model.nodes[g].name.as_str();
            // Nose legs fold forward, main legs inwards.
            let (axis, up_angle) = if name.contains("nose") {
                (Vec3::X, std::f32::consts::FRAC_PI_2)
            } else if at.x < -0.01 {
                (Vec3::Z, std::f32::consts::FRAC_PI_2)
            } else if at.x > 0.01 {
                (Vec3::Z, -std::f32::consts::FRAC_PI_2)
            } else {
                (Vec3::X, 0.0)
            };
            Leg {
                pivot: Transform::from_translation(Vec3::new(at.x, top, at.z)),
                axis,
                up_angle,
                parts: Vec::new(),
            }
        })
        .collect();
    let mut out = KindModel {
        near: Vec::new(),
        far: Vec::new(),
        gear: Vec::new(),
        spinners: Vec::new(),
        lamps: Vec::new(),
        size_m: 10.0,
    };
    let shade = model.shade_scale();
    for (i, n) in model.nodes.iter().enumerate() {
        let far = lod.is_some_and(|l| model.is_below(i, l));
        if !far && let Some(l) = Lamp::of(&n.name) {
            let at = Vec3::from(model.world(i).translation);
            let cover = match l {
                Lamp::Strobe if at.x < -0.5 => Cover::Left,
                Lamp::Strobe if at.x > 0.5 => Cover::Right,
                _ => Cover::All,
            };
            out.lamps.push(LampSpot { at, lamp: l, cover });
        }
        if n.primitives.is_empty() {
            continue;
        }
        let group = if far {
            Group::Far
        } else if let Some(k) = spin_nodes.iter().position(|&s| model.is_below(i, s)) {
            Group::Spin(k)
        } else if let Some(k) = leg_nodes.iter().position(|&g| model.is_below(i, g)) {
            Group::Gear(k)
        } else {
            Group::Body
        };
        let world = model.world(i);
        let xf = match &group {
            Group::Spin(k) => {
                let pivot = model.world(spin_nodes[*k]);
                pivot.inverse() * world
            }
            Group::Gear(k) => {
                bevy::math::Affine3A::from_translation(-legs[*k].pivot.translation) * world
            }
            _ => world,
        };
        let lamp = Lamp::of(&n.name);
        for p in &n.primitives {
            let mat = &model.materials[p.material];
            let lens = ocw_assets::slots::LIGHTS.contains(&mat.name.as_str());
            if lens && far {
                // Smaller than a pixel there: the light's point is enough.
                continue;
            }
            let part = Part {
                mesh: meshes.add(mesh_of(p, xf, shade)),
                slot: mat.name.clone(),
                color: mat.color,
                lamp: lamp.filter(|_| lens),
            };
            match &group {
                Group::Body => out.near.push(part),
                Group::Far => out.far.push(part),
                Group::Gear(k) => legs[*k].parts.push(part),
                Group::Spin(k) => {
                    let axis = spinners[*k].axis;
                    for v in &p.positions {
                        let q = xf.transform_point3(Vec3::from(*v));
                        let r = (q - axis * q.dot(axis)).length();
                        if r > radius[*k] {
                            radius[*k] = r;
                            if !ocw_assets::slots::LIGHTS.contains(&mat.name.as_str()) {
                                blade_color[*k] = mat.color;
                            }
                        }
                    }
                    spinners[*k].parts.push(part);
                }
            }
        }
    }
    if let Some((lo, hi)) = model.near_bounds() {
        out.size_m = (hi - lo).max_element().max(1.0);
    }
    add_lights(id, model, lod, &mut out.lamps);
    for (k, s) in spinners.iter_mut().enumerate() {
        if radius[k] > 0.1 {
            let cone = if s.axis == Vec3::Y { 0.05 } else { 0.0 };
            s.disc = Some(meshes.add(disc_mesh(s.axis, radius[k], blade_color[k], s.blades, cone)));
        }
    }
    out.spinners = spinners
        .into_iter()
        .filter(|s| !s.parts.is_empty())
        .collect();
    out.gear = legs.into_iter().filter(|l| !l.parts.is_empty()).collect();
    out
}

/// The height of a triangle where the vertical line through `at` (a little
/// off the model's middle, where its edges run) meets it.
fn height_in([a, b, c]: [Vec3; 3], at: Vec3) -> Option<f32> {
    let p = Vec2::new(at.x + 0.013, at.z + 0.017);
    let [a2, b2, c2] = [a, b, c].map(|v| Vec2::new(v.x, v.z));
    let area = (b2 - a2).perp_dot(c2 - a2);
    if area.abs() < 1.0e-6 {
        return None;
    }
    let u = (b2 - p).perp_dot(c2 - p) / area;
    let v = (c2 - p).perp_dot(a2 - p) / area;
    let w = 1.0 - u - v;
    (u >= 0.0 && v >= 0.0 && w >= 0.0).then_some(u * a.y + v * b.y + w * c.y)
}

/// The lights the model file has no lens for: the beacon's twin on the
/// belly of an airliner or a helicopter (its one on the top hides behind
/// the fuselage from the ground), a small plane's strobes at its wing tips
/// and a helicopter's at its tail.
fn add_lights(id: &str, model: &Model, lod: Option<usize>, lamps: &mut Vec<LampSpot>) {
    let at = |lamps: &[LampSpot], l| lamps.iter().find(|s| s.lamp == l).map(|s| s.at);
    let small = id.contains("plane-");
    if !small && let Some(b) = lamps.iter_mut().find(|s| s.lamp == Lamp::Beacon) {
        b.cover = Cover::Top;
        let top = b.at;
        // Straight down through the fuselage (no gear, no far model).
        let mut low = top.y;
        for (i, n) in model.nodes.iter().enumerate() {
            if lod.is_some_and(|l| model.is_below(i, l))
                || model.under_named(i, |s| s.starts_with("gear_"))
            {
                continue;
            }
            let w = model.world(i);
            for p in &n.primitives {
                let at = |k: u32| w.transform_point3(Vec3::from(p.positions[k as usize]));
                for t in p.indices.as_chunks::<3>().0 {
                    if let Some(y) = height_in([at(t[0]), at(t[1]), at(t[2])], top) {
                        low = low.min(y);
                    }
                }
            }
        }
        lamps.push(LampSpot {
            at: Vec3::new(top.x, low - 0.1, top.z),
            lamp: Lamp::Beacon,
            cover: Cover::Belly,
        });
    }
    if at(lamps, Lamp::Strobe).is_some() {
        return;
    }
    if small {
        for (tip, cover) in [(Lamp::Red, Cover::Left), (Lamp::Green, Cover::Right)] {
            if let Some(at) = at(lamps, tip) {
                lamps.push(LampSpot {
                    at,
                    lamp: Lamp::Strobe,
                    cover,
                });
            }
        }
    } else if id.contains("helicopter")
        && let Some(tail) = at(lamps, Lamp::White)
    {
        lamps.push(LampSpot {
            at: tail + Vec3::Y * 0.25,
            lamp: Lamp::Strobe,
            cover: Cover::All,
        });
    }
}

/// A made-up airline's or owner's colour (no real company).
const LIVERIES: [u32; 10] = [
    0x284B8C, 0xB3262E, 0x1E7A4C, 0xE0A21B, 0x5B2C83, 0x0F8A9D, 0xD2582A, 0x3A3F47, 0x8C1D4F,
    0x2E6FD0,
];

/// The colour of `slot` on aircraft `kind` with look seed `look`.
fn paint(kind: AirKind, slot: &str, model: [f32; 4], look: u32) -> [f32; 4] {
    let pick = |salt: u32| {
        let i = (look.rotate_left(salt) as usize) % LIVERIES.len();
        ocw_assets::model::srgb(LIVERIES[i])
    };
    match (kind, slot) {
        (AirKind::Airliner, "livery") => pick(0),
        (AirKind::SmallPlane, "livery") | (AirKind::Glider, "livery") => pick(3),
        (AirKind::Balloon, "body") => pick(5),
        (AirKind::Balloon, "livery") => pick(11),
        _ => model,
    }
}

fn material(
    models: &mut AirModels,
    materials: &mut Assets<StandardMaterial>,
    slot: &str,
    color: [f32; 4],
    lit: bool,
) -> Handle<StandardMaterial> {
    let key = (slot.to_string(), color.map(f32::to_bits), lit);
    models
        .materials
        .entry(key)
        .or_insert_with(|| {
            let s = ocw_assets::slots::get(slot);
            let base = Color::linear_rgba(color[0], color[1], color[2], color[3]);
            materials.add(StandardMaterial {
                base_color: base,
                metallic: s.map_or(0.0, |s| s.metallic),
                perceptual_roughness: s.map_or(0.6, |s| s.roughness),
                emissive: if lit {
                    base.to_linear() * 3.0
                } else {
                    LinearRgba::BLACK
                },
                fog_enabled: false,
                ..default()
            })
        })
        .clone()
}

fn ensure_models(
    models: &mut AirModels,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<StandardMaterial>,
) {
    if !models.kinds.is_empty() {
        return;
    }
    for k in AirKind::ALL {
        for &id in k.model_ids() {
            let m = ocw_assets::shipped::model(id);
            models.kinds.insert(id, kind_model(id, &m, meshes));
        }
    }
    models.dot = Some((
        meshes.add(Sphere::new(1.0).mesh().ico(1).expect("ico sphere")),
        materials.add(burner_material()),
    ));
}

/// The burner's dot: unlit, so it draws its base colour – which must be
/// the bright one (the dots were dark until v6.96: an unlit material
/// ignores its emissive).
fn burner_material() -> StandardMaterial {
    let [r, g, b] = Lamp::Burner.rgb();
    StandardMaterial {
        base_color: Color::linear_rgb(10.0 * r, 10.0 * g, 10.0 * b),
        unlit: true,
        fog_enabled: false,
        ..default()
    }
}

/// The camera's eye and its pixels per radian (vertical).
pub(crate) fn eye_and_focal(
    cams: &Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
) -> Option<(Vec3, f32)> {
    let (cam, t, proj) = cams.iter().next()?;
    let h = cam.logical_viewport_size().map_or(720.0, |s| s.y);
    let fov = match proj {
        Projection::Perspective(p) => p.fov,
        _ => 0.8,
    };
    Some((t.translation(), h / (2.0 * (fov / 2.0).tan())))
}

/// The aircraft's attitude: along its velocity with its bank (balloons
/// upright, helicopters nose down a little in forward flight).
fn attitude(a: &AircraftNow, last: Quat) -> Quat {
    let v = Vec3::new(a.vel[0] as f32, a.vel[1] as f32, a.vel[2] as f32);
    let flat = v.with_y(0.0);
    if a.kind == AirKind::Balloon {
        return Quat::from_rotation_y((a.id % 628) as f32 / 100.0);
    }
    if flat.length() < 0.5 {
        // Standing or hovering straight up: keep the heading.
        let (yaw, _, _) = last.to_euler(EulerRot::YXZ);
        return Quat::from_rotation_y(yaw);
    }
    let dir = match a.kind {
        AirKind::Helicopter => {
            let speed = flat.length();
            let pitch = -(speed / 60.0).min(1.2) * 0.1;
            (flat.normalize() + Vec3::Y * pitch).normalize()
        }
        _ if a.on_ground => flat.normalize(),
        _ => v.normalize(),
    };
    let nose_up = match a.kind {
        AirKind::Airliner if !a.on_ground && v.length() < 110.0 => 0.05,
        _ => 0.0,
    };
    let look = Transform::default().looking_to(dir, Vec3::Y).rotation;
    look * Quat::from_rotation_x(nose_up) * Quat::from_rotation_z(-(a.bank as f32))
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn sync_aircraft(
    mut commands: Commands,
    view: Res<RideView>,
    time: Res<Time>,
    mut models: ResMut<AirModels>,
    mut planes: ResMut<Planes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cams: Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
    mut roots: Query<
        (&mut Plane, &mut Transform),
        (Without<Spin>, Without<Dot>, Without<GearPart>),
    >,
    mut spins: Query<
        (&mut Spin, &mut Transform),
        (Without<Plane>, Without<Dot>, Without<GearPart>),
    >,
    mut gears: Query<
        (&mut GearPart, &mut Transform, &mut Visibility),
        (Without<Dot>, Without<Plane>, Without<Spin>),
    >,
    mut rotors: Query<
        (Option<&Blades>, Option<&mut Disc>, &mut Visibility),
        (
            Or<(With<Blades>, With<Disc>)>,
            Without<GearPart>,
            Without<Dot>,
        ),
    >,
    (mut dots, mut lenses): (
        Query<
            (&Dot, &mut Transform, &mut Visibility),
            (Without<Plane>, Without<Spin>, Without<GearPart>),
        >,
        Query<
            (
                &Lens,
                &mut MeshMaterial3d<StandardMaterial>,
                &mut Visibility,
            ),
            (
                Without<Dot>,
                Without<GearPart>,
                Without<Blades>,
                Without<Disc>,
            ),
        >,
    ),
) {
    let list = view.air.as_ref().map_or(&[][..], |a| &a.aircraft[..]);
    // Gone: despawn.
    let alive: std::collections::HashSet<u64> = list.iter().map(|a| a.id).collect();
    planes.roots.retain(|id, e| {
        let keep = alive.contains(id);
        if !keep && let Ok(mut c) = commands.get_entity(*e) {
            c.despawn();
        }
        keep
    });
    if list.is_empty() {
        return;
    }
    ensure_models(&mut models, &mut meshes, &mut materials);
    let Some((eye, focal)) = eye_and_focal(&cams) else {
        return;
    };
    let dark = position_lights_on(&view);
    let (t, frame) = (time.elapsed_secs_f64(), time.delta_secs_f64());
    let mut info: HashMap<u64, (&AircraftNow, f32)> = HashMap::new();
    for a in list {
        let pos = place(a);
        let km = models
            .kinds
            .get(a.model_id())
            .cloned()
            .expect("every model");
        let scale = draw_scale(eye.distance(pos), focal, km.size_m);
        info.insert(a.id, (a, scale));
        if let Some(&e) = planes.roots.get(&a.id) {
            if let Ok((mut p, mut tf)) = roots.get_mut(e) {
                let rot = attitude(a, p.last);
                p.last = rot;
                *tf = Transform::from_translation(pos)
                    .with_rotation(rot)
                    .with_scale(Vec3::splat(scale));
            }
            continue;
        }
        // New: the root and its parts.
        let lod = lod_m(a.kind);
        let near_range = VisibilityRange {
            start_margin: 0.0..0.0,
            end_margin: lod * 0.95..lod * 1.05,
            use_aabb: false,
        };
        let far_range = VisibilityRange {
            start_margin: lod * 0.95..lod * 1.05,
            end_margin: 1.0e7..1.0e7,
            use_aabb: false,
        };
        let rot = attitude(a, Quat::IDENTITY);
        let root = commands
            .spawn((
                Plane { last: rot },
                Transform::from_translation(pos)
                    .with_rotation(rot)
                    .with_scale(Vec3::splat(scale)),
                Visibility::default(),
            ))
            .id();
        let mut kids = Vec::new();
        let disc_mats: Vec<Option<Handle<StandardMaterial>>> = km
            .spinners
            .iter()
            .map(|s| s.disc.as_ref().map(|_| materials.add(disc_material(0.0))))
            .collect();
        let mut part = |commands: &mut Commands, p: &Part, range: &VisibilityRange| {
            let c = paint(a.kind, &p.slot, p.color, a.look);
            let off = material(&mut models, &mut materials, &p.slot, c, false);
            let mut e = commands.spawn((
                Mesh3d(p.mesh.clone()),
                MeshMaterial3d(off.clone()),
                Transform::default(),
                range.clone(),
                NotShadowCaster,
            ));
            if let Some(lamp) = p.lamp {
                let on = material(&mut models, &mut materials, &p.slot, c, true);
                let owner = a.id;
                e.insert((
                    Visibility::default(),
                    Lens {
                        lamp,
                        owner,
                        off,
                        on,
                    },
                ));
            }
            e.id()
        };
        for p in &km.near {
            kids.push(part(&mut commands, p, &near_range));
        }
        for p in &km.far {
            kids.push(part(&mut commands, p, &far_range));
        }
        for leg in &km.gear {
            let ext = if a.gear_down { 1.0 } else { 0.0 };
            let g = GearPart {
                owner: a.id,
                pivot: leg.pivot,
                axis: leg.axis,
                up_angle: leg.up_angle,
                ext,
            };
            let pivot = commands
                .spawn((
                    g.transform(),
                    if a.gear_down {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    },
                    g,
                ))
                .id();
            for p in &leg.parts {
                let e = part(&mut commands, p, &near_range);
                commands.entity(pivot).add_child(e);
            }
            kids.push(pivot);
        }
        for (s, disc_mat) in km.spinners.iter().zip(disc_mats) {
            let pivot = commands
                .spawn((
                    s.pivot,
                    Visibility::default(),
                    Spin {
                        pivot: s.pivot,
                        axis: s.axis,
                        rate: s.rate,
                        angle: 0.0,
                        owner: a.id,
                    },
                ))
                .id();
            let blades = commands
                .spawn((
                    Transform::default(),
                    Visibility::default(),
                    Blades {
                        owner: a.id,
                        rate: s.rate,
                        blades: s.blades,
                    },
                ))
                .id();
            commands.entity(pivot).add_child(blades);
            for p in &s.parts {
                let e = part(&mut commands, p, &near_range);
                commands.entity(blades).add_child(e);
            }
            kids.push(pivot);
            // The blur disc stands still at the pivot (a turning streak
            // pattern would alias too).
            if let (Some(mesh), Some(material)) = (&s.disc, disc_mat) {
                kids.push(
                    commands
                        .spawn((
                            Mesh3d(mesh.clone()),
                            MeshMaterial3d(material.clone()),
                            s.pivot,
                            Visibility::Hidden,
                            near_range.clone(),
                            NotShadowCaster,
                            Disc {
                                owner: a.id,
                                rate: s.rate,
                                blades: s.blades,
                                material,
                                alpha: 0.0,
                            },
                        ))
                        .id(),
                );
            }
        }
        let (dot_mesh, dot_mat) = models.dot.clone().expect("dot");
        for l in km.lamps.iter().filter(|l| l.lamp == Lamp::Burner) {
            kids.push(
                commands
                    .spawn((
                        Mesh3d(dot_mesh.clone()),
                        MeshMaterial3d(dot_mat.clone()),
                        Transform::from_translation(l.at).with_scale(Vec3::splat(0.4)),
                        Visibility::Hidden,
                        NotShadowCaster,
                        Dot {
                            owner: a.id,
                            at: l.at,
                        },
                    ))
                    .id(),
            );
        }
        commands.entity(root).add_children(&kids);
        planes.roots.insert(a.id, root);
    }
    // Spinning parts, gear, lights.
    let dt = time.delta_secs();
    for (mut s, mut tf) in &mut spins {
        let Some((a, _)) = info.get(&s.owner) else {
            continue;
        };
        s.angle = spin_step(s.angle, dt, s.rate * a.rotor as f32);
        *tf = s.pivot * Transform::from_rotation(Quat::from_axis_angle(s.axis, s.angle));
    }
    for (blades, disc, mut vis) in &mut rotors {
        let (owner, rate, n) = if let Some(b) = blades {
            (b.owner, b.rate, b.blades)
        } else if let Some(d) = disc.as_ref() {
            (d.owner, d.rate, d.blades)
        } else {
            continue;
        };
        let Some((a, _)) = info.get(&owner) else {
            continue;
        };
        let blend = disc_blend(rate * a.rotor as f32, n);
        let shown = if blades.is_some() {
            blend < 0.85
        } else {
            blend > 0.0
        };
        vis.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        if let Some(mut d) = disc
            && (d.alpha - blend).abs() > 0.02
        {
            d.alpha = blend;
            if let Some(mut m) = materials.get_mut(&d.material) {
                m.base_color = Color::linear_rgba(1.0, 1.0, 1.0, blend);
            }
        }
    }
    for (mut g, mut tf, mut vis) in &mut gears {
        if let Some((a, _)) = info.get(&g.owner) {
            g.ext = gear_travel(g.ext, a.gear_down, dt);
            *tf = g.transform();
            vis.set_if_neq(if g.ext > 0.001 {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
    }
    for (d, mut tf, mut vis) in &mut dots {
        let Some((a, scale)) = info.get(&d.owner) else {
            continue;
        };
        vis.set_if_neq(if a.burner {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
        if a.burner {
            let r = (DOT_PX * eye.distance(place(a)).max(1.0) / focal).max(0.8);
            *tf = Transform::from_translation(d.at).with_scale(Vec3::splat(r / scale));
        }
    }
    for (l, mut mat, mut vis) in &mut lenses {
        let Some((a, _)) = info.get(&l.owner) else {
            continue;
        };
        let on = match l.lamp {
            Lamp::Burner => a.burner,
            lamp => lamp_share(lamp, a, dark, t, frame) > 0.0,
        };
        let want = if on { &l.on } else { &l.off };
        if mat.0 != *want {
            mat.0 = want.clone();
        }
        let big = l.lamp == Lamp::Burner || LENS_M * focal >= eye.distance(place(a));
        vis.set_if_neq(if big {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
}

/// Where an aircraft is.
fn place(a: &AircraftNow) -> Vec3 {
    Vec3::new(a.pos[0] as f32, a.pos[1] as f32, a.pos[2] as f32)
}

/// Whether the position lights are on: from dusk to dawn.
fn position_lights_on(view: &RideView) -> bool {
    view.sky
        .as_ref()
        .is_some_and(|s| s.sky.sun.elevation_deg < 6.0)
}

/// The share of the frame's time (`frame` s up to `t`) `lamp` of aircraft
/// `a` is on: the beacon and the strobes flash day and night, the position
/// lights are steady when it is `dark`.
fn lamp_share(lamp: Lamp, a: &AircraftNow, dark: bool, t: f64, frame: f64) -> f32 {
    match air_lights::blink(lamp, a.model_id(), a.id) {
        Some(b) => b.share(t, frame),
        None => (dark && lamp != Lamp::Burner) as u8 as f32,
    }
}

/// What the lights of the sky's aircraft are seen by.
struct Air<'a> {
    eye: Vec3,
    /// Pixels per radian.
    focal: f32,
    sight: Eye,
    visibility_m: f32,
    /// The base (scene height, m) and cover of a cloud layer.
    clouds: Option<(f32, f32)>,
    dark: bool,
    t: f64,
    frame: f64,
    kinds: &'a HashMap<&'static str, KindModel>,
}

impl Air<'_> {
    /// The points of aircraft `a`, drawn at `tf`.
    fn glows(&self, a: &AircraftNow, tf: &Transform, out: &mut Vec<Glow>) {
        let Some(km) = self.kinds.get(a.model_id()) else {
            return;
        };
        for l in km.lamps.iter().filter(|l| l.lamp != Lamp::Burner) {
            let share = lamp_share(l.lamp, a, self.dark, self.t, self.frame);
            if share <= 0.0 {
                continue;
            }
            let at = tf.transform_point(l.at);
            let to_eye = self.eye - at;
            let dist = to_eye.length().max(1.0);
            let cd = air_lights::intensity_cd(
                l,
                a.kind == AirKind::Helicopter,
                tf.rotation.inverse() * to_eye,
            );
            if cd <= 0.0 {
                continue;
            }
            let through =
                air_lights::transmission(at, self.eye, self.visibility_m) * self.cloud_gap(at.y);
            let mag = air_lights::magnitude(cd, dist, through);
            let blink = air_lights::blink(l.lamp, a.model_id(), a.id);
            let flash = blink.as_ref().map(|b| (b, share));
            let Some(p) = air_lights::shown(l.lamp, mag, self.sight, flash) else {
                continue;
            };
            let radius_m = p.radius_px * dist / self.focal;
            // In front of its lens, so that the wing it stands on does not
            // cut it; what is really before it still hides it.
            let toward = (radius_m + 0.3).min(0.5 * dist);
            out.push(Glow {
                at: at + to_eye / dist * toward,
                radius_m,
                rgb: l.lamp.rgb().map(|c| c * p.value),
                glare: p.glare(),
            });
        }
    }

    /// The share of the light a cloud layer between the eye and height `y`
    /// lets through: nothing when it is overcast.
    fn cloud_gap(&self, y: f32) -> f32 {
        match self.clouds {
            Some((base, cover)) if (self.eye.y < base) != (y < base) => {
                1.0 - ((cover - 0.6) / 0.35).clamp(0.0, 1.0)
            }
            _ => 1.0,
        }
    }
}

/// The lights of all aircraft in one mesh, rebuilt every frame: one draw
/// call, whatever flies.
#[allow(clippy::too_many_arguments)]
fn air_glows(
    mut commands: Commands,
    time: Res<Time>,
    view: Res<RideView>,
    pollution: Option<Res<crate::night_sky::LightPollution>>,
    clouds: Option<Res<crate::weather::clouds::CloudState>>,
    mut models: ResMut<AirModels>,
    mut planes: ResMut<Planes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cams: Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
    exposure: Query<&bevy::camera::Exposure, With<FollowCamera>>,
    roots: Query<&Transform, With<Plane>>,
    mut drawn: Query<&mut Visibility, With<LightGlow>>,
) {
    let list = view.air.as_ref().map_or(&[][..], |a| &a.aircraft[..]);
    let mut glows = Vec::new();
    let mut facing = Quat::IDENTITY;
    if let Some((eye, focal)) = eye_and_focal(&cams).filter(|_| !list.is_empty()) {
        facing = cams.iter().next().map_or(facing, |c| c.1.rotation());
        let sky = view.sky.as_ref().map(|s| &s.sky);
        let (limit, ev100) = sky.map_or((-4.5, ocw_sky::light::DAY_EV100), |s| {
            let limit = ocw_sky::night::limiting_magnitude(
                s.sun.elevation_deg,
                s.moon.elevation_deg,
                s.moon.illuminated,
                pollution.map_or(0.0, |p| f64::from(p.0)),
            );
            (limit, s.light.ev100)
        });
        let weather = view.weather.as_ref().map(|w| &w.state);
        let ground = clouds.and_then(|c| c.ground_y);
        let air = Air {
            eye,
            focal,
            sight: Eye {
                limit,
                ev100: exposure.iter().next().map_or(ev100, |e| e.ev100),
            },
            visibility_m: weather
                .map_or(ocw_weather::state::CLEAR_VISIBILITY_M, |w| w.visibility_m()),
            clouds: weather.and_then(|w| {
                let base = ground? + crate::weather::clouds::layer_shape(w).0;
                // Ice clouds are thin.
                (w.cloud_type != ocw_weather::CloudType::Cirrus).then_some((base, w.cloud_cover))
            }),
            dark: position_lights_on(&view),
            t: time.elapsed_secs_f64(),
            frame: time.delta_secs_f64(),
            kinds: &models.kinds,
        };
        for a in list {
            if let Some(tf) = planes.roots.get(&a.id).and_then(|e| roots.get(*e).ok()) {
                air.glows(a, tf, &mut glows);
            }
        }
    }
    if let Some(mut v) = planes.glow.and_then(|e| drawn.get_mut(e).ok()) {
        v.set_if_neq(if glows.is_empty() {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        });
    }
    if glows.is_empty() {
        return;
    }
    let (pos, col, idx) = air_lights::glow_mesh(&glows, facing);
    let n = pos.len();
    let handle = models
        .glow
        .get_or_insert_with(|| {
            meshes.add(Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            ))
        })
        .clone();
    if let Some(mut m) = meshes.get_mut(&handle) {
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; n]);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
        m.insert_indices(Indices::U32(idx));
    }
    if planes.glow.is_none() {
        let material = materials.add(StandardMaterial {
            base_color: Color::WHITE,
            unlit: true,
            alpha_mode: AlphaMode::Add,
            cull_mode: None,
            double_sided: true,
            fog_enabled: false,
            ..default()
        });
        planes.glow = Some(
            commands
                .spawn((
                    Mesh3d(handle),
                    MeshMaterial3d(material),
                    Transform::default(),
                    NoFrustumCulling,
                    NotShadowCaster,
                    LightGlow,
                    Visibility::default(),
                ))
                .id(),
        );
    }
}

/// The trails' ribbon: rebuilt every frame from [`AirView`].
#[allow(clippy::too_many_arguments)]
fn contrails(
    mut commands: Commands,
    view: Res<RideView>,
    mut models: ResMut<AirModels>,
    mut planes: ResMut<Planes>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    cams: Query<(&Camera, &GlobalTransform, &Projection), With<FollowCamera>>,
    mut ribbons: Query<&mut Visibility, With<TrailRibbon>>,
) {
    let trails: Vec<_> = view
        .air
        .as_ref()
        .map(|a| a.aircraft.iter().filter_map(|a| a.trail.as_ref()).collect())
        .unwrap_or_default();
    if trails.is_empty() {
        if let Some(e) = planes.trail
            && let Ok(mut v) = ribbons.get_mut(e)
        {
            v.set_if_neq(Visibility::Hidden);
        }
        return;
    }
    let Some((eye, focal)) = eye_and_focal(&cams) else {
        return;
    };
    let (mesh, _) = models
        .trail
        .get_or_insert_with(|| {
            let mut m = Mesh::new(
                PrimitiveTopology::TriangleList,
                RenderAssetUsages::default(),
            );
            m.insert_attribute(Mesh::ATTRIBUTE_POSITION, vec![[0.0f32; 3]; 3]);
            m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; 3]);
            m.insert_attribute(Mesh::ATTRIBUTE_COLOR, vec![[1.0f32; 4]; 3]);
            m.insert_indices(Indices::U32(vec![0, 1, 2]));
            let mat = materials.add(StandardMaterial {
                base_color: Color::WHITE,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                double_sided: true,
                fog_enabled: false,
                ..default()
            });
            (meshes.add(m), mat)
        })
        .clone();
    if planes.trail.is_none() {
        let mat = models.trail.as_ref().expect("trail").1.clone();
        planes.trail = Some(
            commands
                .spawn((
                    Mesh3d(mesh.clone()),
                    MeshMaterial3d(mat),
                    Transform::default(),
                    NoFrustumCulling,
                    NotShadowCaster,
                    TrailRibbon,
                    Visibility::default(),
                ))
                .id(),
        );
    } else if let Some(e) = planes.trail
        && let Ok(mut v) = ribbons.get_mut(e)
    {
        v.set_if_neq(Visibility::Inherited);
    }
    // The light on the trails: white by day, warm in a low sun, faint by
    // night (the moon).
    let sun = view
        .sky
        .as_ref()
        .map_or(30.0, |s| s.sky.sun.elevation_deg as f32);
    let day = ((sun + 6.0) / 10.0).clamp(0.08, 1.0);
    let warm = (1.0 - (sun / 12.0).clamp(0.0, 1.0)) * (sun > -4.0) as u8 as f32;
    let tint = Vec3::new(1.0, 1.0 - 0.25 * warm, 1.0 - 0.45 * warm) * day;
    let (pos, col, idx) = ribbon(&trails, eye, focal, tint);
    if let Some(mut m) = meshes.get_mut(&mesh) {
        let n = pos.len();
        m.insert_attribute(Mesh::ATTRIBUTE_POSITION, pos);
        m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0f32, 1.0, 0.0]; n]);
        m.insert_attribute(Mesh::ATTRIBUTE_COLOR, col);
        m.insert_indices(Indices::U32(idx));
    }
}

/// The trails' ribbon (positions, colours, triangles): two vertices per
/// point, facing the camera at `eye` (`focal` px per radian).
type Ribbon = (Vec<[f32; 3]>, Vec<[f32; 4]>, Vec<u32>);

fn ribbon(trails: &[&ocw_sim::air::Trail], eye: Vec3, focal: f32, tint: Vec3) -> Ribbon {
    let mut pos = Vec::new();
    let mut col = Vec::new();
    let mut idx = Vec::new();
    for tr in trails.iter().filter(|t| t.points.len() >= 2) {
        let life = tr.kind.lifetime_s() as f32;
        let pts: Vec<(Vec3, f32)> = tr
            .points
            .iter()
            .map(|p| {
                (
                    Vec3::new(p.pos[0] as f32, p.pos[1] as f32, p.pos[2] as f32),
                    p.age_s as f32,
                )
            })
            .collect();
        for (i, &(p, age)) in pts.iter().enumerate() {
            let next = pts
                .get(i + 1)
                .map_or_else(|| p - (pts[i - 1].0 - p), |n| n.0);
            let prev = if i > 0 { pts[i - 1].0 } else { p - (next - p) };
            let tangent = (next - prev).normalize_or(Vec3::X);
            let to_cam = (eye - p).normalize_or(Vec3::Y);
            let side = tangent.cross(to_cam).normalize_or(Vec3::Y);
            let grow = if tr.kind == Contrail::Persistent {
                0.12
            } else {
                0.5
            };
            let dist = eye.distance(p);
            let w = (3.0 + grow * age).max(1.6 * dist / focal);
            let fade = (1.0 - age / life).clamp(0.0, 1.0);
            let start = (age / 1.2).clamp(0.0, 1.0);
            let alpha = 0.7 * fade.powf(1.6) * start;
            let base = pos.len() as u32;
            pos.push((p + side * w * 0.5).to_array());
            pos.push((p - side * w * 0.5).to_array());
            let c = [tint.x, tint.y, tint.z, alpha];
            col.push(c);
            col.push(c);
            if i + 1 < pts.len() {
                idx.extend_from_slice(&[base, base + 1, base + 2, base + 1, base + 3, base + 2]);
            }
        }
    }
    (pos, col, idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression (the public server, 2026-11-27): the credit stood at a
    /// fixed 40 px from the bottom, over the elevation profile. It flows
    /// at the top of the bottom-left column now, above the profile and the
    /// GPS line (so it overlaps neither, at any size), wraps to the compact
    /// profile's width on a phone, and stays visible with the HUD hidden.
    #[test]
    fn the_credit_stands_above_the_elevation_profile() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(RideView::new(ocw_world::Route::test_loop()))
            .add_systems(Startup, (crate::hud::spawn_hud, spawn_credit))
            .add_systems(Update, (dock_credit, update_credit).chain());
        app.update();
        app.update();
        let w = app.world_mut();
        let credit = w
            .query_filtered::<Entity, With<AirCredit>>()
            .single(w)
            .unwrap();
        let column = w.get::<ChildOf>(credit).expect("docked").parent();
        assert!(w.get::<crate::hud::HudBottomLeft>(column).is_some());
        let kids: Vec<Entity> = w.get::<Children>(column).unwrap().iter().collect();
        assert_eq!(kids.first(), Some(&credit), "the first: above the others");
        assert!(
            kids.iter()
                .any(|k| w.get::<crate::hud::ProfilePanel>(*k).is_some()),
            "in the profile's column"
        );
        let node = w.get::<Node>(credit).unwrap();
        assert_eq!(node.position_type, PositionType::Relative, "it flows");
        assert_eq!(node.max_width, Val::Auto);
        assert_eq!(w.get::<Visibility>(credit), Some(&Visibility::Hidden));
        // Live aircraft drawn: shown, also with the HUD hidden.
        w.resource_mut::<RideView>().air = Some(AirView {
            attribution: Some("Aircraft data: adsb.lol (ODbL)".into()),
            ..Default::default()
        });
        // A phone: as wide as the compact profile.
        w.insert_resource(crate::hud_fit::HudLayout {
            compact: true,
            ui_px: Vec2::new(390.0, 700.0),
            ..Default::default()
        });
        app.update();
        let w = app.world_mut();
        assert_eq!(w.get::<Visibility>(credit), Some(&Visibility::Visible));
        assert_eq!(
            w.get::<Text>(credit).unwrap().0,
            "Aircraft data: adsb.lol (ODbL)"
        );
        let want = crate::hud::profile_size(Vec2::new(390.0, 700.0), true).x;
        assert_eq!(w.get::<Node>(credit).unwrap().max_width, px(want));
        assert_eq!(
            w.get::<ChildOf>(credit).unwrap().parent(),
            column,
            "docked once"
        );
    }

    /// The burner's dot is bright: an unlit material draws its base
    /// colour only – it was black until v6.96.
    #[test]
    fn the_burners_dot_is_bright() {
        let m = burner_material();
        assert!(m.unlit);
        assert!(m.base_color.to_linear().red >= 5.0);
    }

    use ocw_sim::air::Mission;

    fn plane(kind: AirKind, vel: [f64; 3], bank: f64) -> AircraftNow {
        AircraftNow {
            id: 7,
            kind,
            mission: Mission::Cruise,
            pos: [0.0, 1000.0, 0.0],
            vel,
            bank,
            on_ground: false,
            gear_down: false,
            rotor: 1.0,
            burner: false,
            look: 1,
            model: 0,
            trail: None,
        }
    }

    #[test]
    fn the_nose_points_along_the_flight_and_banks_into_turns() {
        // Flying east, banked right: the nose (−Z) east, the right wing (+X) down.
        let q = attitude(
            &plane(AirKind::Airliner, [200.0, 0.0, 0.0], 0.3),
            Quat::IDENTITY,
        );
        assert!((q * Vec3::NEG_Z).dot(Vec3::X) > 0.99);
        assert!((q * Vec3::X).y < -0.2, "{:?}", q * Vec3::X);
        // Climbing: the nose up.
        let q = attitude(
            &plane(AirKind::SmallPlane, [40.0, 6.0, 0.0], 0.0),
            Quat::IDENTITY,
        );
        assert!((q * Vec3::NEG_Z).y > 0.1);
        // A balloon stays upright.
        let q = attitude(
            &plane(AirKind::Balloon, [3.0, 0.5, 0.0], 0.4),
            Quat::IDENTITY,
        );
        assert!((q * Vec3::Y).y > 0.999);
    }

    #[test]
    fn the_ribbon_covers_every_trail_point() {
        use ocw_sim::air::{Trail, TrailPoint};
        let tr = Trail {
            kind: Contrail::Persistent,
            points: (0..5)
                .map(|i| TrailPoint {
                    pos: [f64::from(i) * -500.0, 10_000.0, 0.0],
                    age_s: f64::from(i) * 2.0 + 0.3,
                })
                .collect(),
        };
        let (pos, col, idx) = ribbon(&[&tr], Vec3::new(0.0, 0.0, 5000.0), 1000.0, Vec3::ONE);
        assert_eq!(pos.len(), 10);
        assert_eq!(col.len(), 10);
        assert_eq!(idx.len(), 4 * 6);
        assert!(idx.iter().all(|&i| (i as usize) < pos.len()));
        // Wider and fainter with age.
        let w = |i: usize| Vec3::from(pos[2 * i]).distance(Vec3::from(pos[2 * i + 1]));
        assert!(w(4) > w(0));
        assert!(col[8][3] < col[2][3]);
    }

    #[test]
    fn the_budget_follows_the_quality() {
        use crate::quality::QualityLevel as Q;
        assert_eq!(budget(Q::High), (30, true));
        assert_eq!(budget(Q::Low), (10, true));
        assert_eq!(budget(Q::Quest1), (6, false));
    }

    /// The models are drawn at their true size (metres, not centimetres):
    /// an airliner of 30–40 m span and length, a small plane of ~11 m, a
    /// helicopter's rotor ~11 m, a sailplane of 15–18 m, a balloon ~23 m
    /// tall with its basket – and the far model (`lod1`) as big as the near one.
    #[test]
    fn aircraft_are_drawn_at_their_true_size() {
        // (kind, span range (x), length range (z), height range (y)), m.
        type Range = (f32, f32);
        let real: [(&str, Range, Range, Range, Range); 7] = [
            (
                "vehicles/airliner-twinjet",
                (33.0, 40.0),
                (35.0, 42.0),
                (9.0, 14.0),
                (0.0, 0.0),
            ),
            (
                "vehicles/airliner-twinjet-split-winglet",
                (33.0, 40.0),
                (35.0, 42.0),
                (9.0, 14.0),
                (0.0, 0.0),
            ),
            (
                "vehicles/plane-high-wing",
                (9.5, 12.0),
                (7.0, 9.5),
                (2.2, 3.5),
                (0.0, 0.0),
            ),
            // The rotor's blades are not along x at rest: its disc below.
            (
                "vehicles/helicopter-light",
                (8.5, 12.0),
                (9.5, 13.5),
                (2.8, 4.0),
                (8.5, 12.0),
            ),
            // The medium transport: a rotor of ~19 m, ~21 m with it.
            (
                "vehicles/helicopter-medium-transport",
                (15.0, 20.0),
                (18.0, 23.0),
                (5.0, 6.8),
                (16.0, 20.0),
            ),
            (
                "vehicles/glider-sailplane",
                (14.0, 19.0),
                (6.0, 8.5),
                (1.0, 2.0),
                (0.0, 0.0),
            ),
            // The envelope ~18 m and the basket under it: ~21–24 m overall.
            (
                "vehicles/balloon-hot-air",
                (13.0, 20.0),
                (13.0, 20.0),
                (15.0, 25.0),
                (0.0, 0.0),
            ),
        ];
        for k in AirKind::ALL {
            for id in k.model_ids() {
                assert!(real.iter().any(|r| r.0 == *id), "{id} has its sizes here");
            }
        }
        for (k, span, len, high, rotor) in real {
            let m = ocw_assets::shipped::model(k);
            let (lo, hi) = m.near_bounds().expect("near model");
            let d = hi - lo;
            let within = |v: f32, (a, b): (f32, f32)| (a..=b).contains(&v);
            assert!(
                within(d.x, span) && within(d.z, len) && within(d.y, high),
                "{k:?}: {:.1} m span, {:.1} m long, {:.1} m high",
                d.x,
                d.z,
                d.y
            );
            if rotor.1 > 0.0 {
                let r = m.node("rotor_main").expect("rotor");
                let (rlo, rhi) = m.bounds_where(|i| m.is_below(i, r)).expect("rotor");
                // The blades' widest extent: at most the disc's diameter.
                let blades = (rhi - rlo).max_element();
                assert!(within(blades, rotor), "{k}: rotor {blades:.1} m");
            }
            let lod = m.node("lod1").expect("lod1");
            let (flo, fhi) = m.bounds_where(|i| m.is_below(i, lod)).expect("far model");
            let f = fhi - flo;
            assert!(
                (f.max_element() / d.max_element() - 1.0).abs() < 0.1,
                "{k:?}: lod1 {f:?} vs near {d:?}"
            );
        }
    }

    #[test]
    fn only_far_aircraft_grow_to_stay_visible() {
        // 1080 rows at the default field of view (~45°): ~1300 px per rad.
        let focal = 1080.0 / (2.0 * (0.785f32 / 2.0).tan());
        let mut meshes = Assets::<Mesh>::default();
        for (k, id) in AirKind::ALL
            .into_iter()
            .flat_map(|k| k.model_ids().iter().map(move |id| (k, *id)))
        {
            let km = kind_model(id, &ocw_assets::shipped::model(id), &mut meshes);
            // True size alongside, at the switch to lod1 and well past it.
            for d in [0.0, 5.0, 30.0, 120.0, lod_m(k), 3.0 * lod_m(k)] {
                assert_eq!(draw_scale(d, focal, km.size_m), 1.0, "{k:?} at {d} m");
            }
            // A dot of MIN_PX far away.
            let far = 60_000.0;
            let s = draw_scale(far, focal, km.size_m);
            assert!(s > 1.0, "{k:?}");
            let px = km.size_m * s / far * focal;
            assert!((px - MIN_PX).abs() < 0.01 || s == 80.0, "{k:?}: {px} px");
        }
    }

    #[test]
    fn every_aircraft_model_has_its_parts() {
        let mut meshes = Assets::<Mesh>::default();
        for (k, id) in AirKind::ALL
            .into_iter()
            .flat_map(|k| k.model_ids().iter().map(move |id| (k, *id)))
        {
            let m = kind_model(id, &ocw_assets::shipped::model(id), &mut meshes);
            assert!(!m.near.is_empty() && !m.far.is_empty(), "{id}");
            match k {
                AirKind::Airliner => {
                    assert!(!m.gear.is_empty());
                    // Red on the left wing tip, green on the right.
                    let at = |k| m.lamps.iter().find(|l| l.lamp == k).unwrap().at;
                    let (red, green) = (at(Lamp::Red), at(Lamp::Green));
                    assert!(red.x < -10.0 && green.x > 10.0);
                    assert!(m.size_m > 30.0);
                }
                AirKind::SmallPlane => assert_eq!(m.spinners.len(), 1),
                AirKind::Helicopter => assert_eq!(m.spinners.len(), 2),
                AirKind::Balloon => assert!(m.lamps.iter().any(|l| l.lamp == Lamp::Burner)),
                AirKind::Glider => assert!(m.spinners.is_empty()),
            }
            // The powered ones have a beacon and a strobe seen from every
            // side, gliders and balloons none.
            let count = |l| m.lamps.iter().filter(|s| s.lamp == l).count();
            let (beacons, strobes) = match k {
                AirKind::Airliner => (2, 2),
                AirKind::SmallPlane => (1, 2),
                AirKind::Helicopter => (2, 1),
                AirKind::Glider | AirKind::Balloon => (0, 0),
            };
            assert_eq!(
                (count(Lamp::Beacon), count(Lamp::Strobe)),
                (beacons, strobes),
                "{id}"
            );
            if beacons == 2 {
                let y = |c| m.lamps.iter().find(|s| s.cover == c).unwrap().at.y;
                let (top, low) = (y(Cover::Top), y(Cover::Belly));
                assert!(top - low > 1.0, "{id}: {top} {low}");
                assert!(y(Cover::Belly) > 0.0, "{id}: above the ground");
            }
        }
    }

    /// Real rotor and propeller speeds (v7.08, the user 2026-11-28): the
    /// light helicopter's main rotor ~450 rpm, the medium one's ~215, tail
    /// rotors 1,100 – 2,200, a propeller ~2,400 rpm.
    #[test]
    fn rotors_turn_at_their_real_rates() {
        let rpm = |m: &str, n: &str| spin_rate(m, n).0 * 60.0;
        assert!((390.0..=530.0).contains(&rpm("vehicles/helicopter-light", "rotor_main")));
        assert!(
            (190.0..=260.0).contains(&rpm("vehicles/helicopter-medium-transport", "rotor_main"))
        );
        for m in [
            "vehicles/helicopter-light",
            "vehicles/helicopter-medium-transport",
        ] {
            assert!((1100.0..=2200.0).contains(&rpm(m, "rotor_tail")), "{m}");
        }
        assert!((2300.0..=2700.0).contains(&rpm("vehicles/plane-high-wing", "prop")));
        assert_eq!(
            spin_rate("vehicles/helicopter-medium-transport", "rotor_main").1,
            5
        );
        // Every spinner of the shipped models has its blur disc.
        let mut meshes = Assets::<Mesh>::default();
        for id in [
            "vehicles/helicopter-light",
            "vehicles/helicopter-medium-transport",
            "vehicles/plane-high-wing",
        ] {
            let km = kind_model(id, &ocw_assets::shipped::model(id), &mut meshes);
            assert!(!km.spinners.is_empty());
            assert!(km.spinners.iter().all(|s| s.disc.is_some()), "{id}");
        }
    }

    /// Solid blades when still or spooling slowly, the blur disc at speed:
    /// by the blades' passing rate only, so the same at 30 and 60 fps; the
    /// angle after a second is the same at either frame rate.
    #[test]
    fn the_blur_disc_takes_over_by_rpm_alone() {
        assert_eq!(disc_blend(0.0, 5), 0.0);
        assert_eq!(disc_blend(0.5, 3), 0.0, "spooling up slowly: solid");
        assert_eq!(disc_blend(3.6, 5), 1.0);
        assert_eq!(disc_blend(7.5, 3), 1.0);
        assert_eq!(disc_blend(40.0, 2), 1.0);
        assert_eq!(disc_blend(0.4 * 40.0, 2), 1.0, "an idling propeller blurs");
        let mid = disc_blend(2.0, 5);
        assert!(mid > 0.0 && mid < 1.0);
        assert!(disc_blend(2.4, 5) > mid);
        let run = |fps: u32| (0..fps).fold(0.0f32, |a, _| spin_step(a, 1.0 / fps as f32, 3.3));
        assert!((run(30) - run(60)).abs() < 1e-3, "{} {}", run(30), run(60));
        assert!((run(60) - 0.3 * std::f32::consts::TAU).abs() < 1e-3);
    }

    /// The airliners' gear legs swing into their bays over GEAR_TRAVEL_S
    /// (nose forward, mains inwards).
    #[test]
    fn the_gear_swings_in_and_out() {
        let mut meshes = Assets::<Mesh>::default();
        for id in [
            "vehicles/airliner-twinjet",
            "vehicles/airliner-twinjet-split-winglet",
        ] {
            let km = kind_model(id, &ocw_assets::shipped::model(id), &mut meshes);
            assert_eq!(km.gear.len(), 3, "{id}: nose and two mains");
            for leg in &km.gear {
                assert!(leg.up_angle.abs() > 1.5, "{id}: retracts");
                assert!(
                    leg.pivot.translation.y > 1.5,
                    "{id}: pivots at the leg's top"
                );
            }
        }
        let mut e = 1.0;
        let mut t = 0.0;
        while e > 0.0 {
            e = gear_travel(e, false, 1.0 / 60.0);
            t += 1.0 / 60.0;
        }
        assert!((t - GEAR_TRAVEL_S).abs() < 0.05, "{t}");
        assert_eq!(gear_travel(0.5, true, 100.0), 1.0);
        // A left main leg folds its wheels inwards (+X).
        let left = GearPart {
            owner: 0,
            pivot: Transform::from_xyz(-3.8, 2.5, 1.0),
            axis: Vec3::Z,
            up_angle: std::f32::consts::FRAC_PI_2,
            ext: 0.0,
        };
        let wheel = left.transform() * Vec3::new(0.0, -1.9, 0.0);
        assert!(wheel.x > -2.0 && (wheel.y - 2.5).abs() < 0.01, "{wheel}");
    }

    /// The sky over a runway at 500 m: one airliner flying away from the
    /// camera to the left, so that its left side is seen; stepped frame by
    /// frame like the app.
    struct Stage(App);

    impl Stage {
        fn new(clock: &str, kind: AirKind, dist: f64, frame_ms: u64) -> Self {
            use bevy::time::TimeUpdateStrategy;
            let mut view = RideView::new(ocw_world::Route::test_loop());
            view.sky = Some(crate::sky::tests::sky_at(clock));
            // Ahead of the camera (−Z), flying to the left (−X): its left
            // side towards the eye.
            let mut a = plane(kind, [-80.0, 0.0, 0.0], 0.0);
            a.pos = [0.0, 100.0, -dist];
            view.air = Some(AirView {
                aircraft: vec![a],
                ..Default::default()
            });
            let mut app = App::new();
            app.add_plugins((MinimalPlugins, AssetPlugin::default(), TransformPlugin))
                .init_asset::<Mesh>()
                .init_asset::<StandardMaterial>()
                .insert_resource(view)
                .insert_resource(TimeUpdateStrategy::ManualDuration(
                    std::time::Duration::from_millis(frame_ms),
                ))
                .add_plugins(AircraftPlugin);
            app.world_mut().spawn((
                FollowCamera,
                Camera::default(),
                Projection::Perspective(PerspectiveProjection::default()),
                Transform::from_xyz(0.0, 100.0, 0.0),
            ));
            app.update();
            app.update();
            Self(app)
        }

        /// The points drawn now: colours (their middles).
        fn points(&mut self) -> Vec<[f32; 3]> {
            let w = self.0.world_mut();
            let mut q = w.query_filtered::<(&Mesh3d, &Visibility), With<LightGlow>>();
            let Ok((mesh, vis)) = q.single(w) else {
                return Vec::new();
            };
            if *vis == Visibility::Hidden {
                return Vec::new();
            }
            let mesh = w.resource::<Assets<Mesh>>().get(&mesh.0).unwrap();
            let Some(bevy::mesh::VertexAttributeValues::Float32x4(c)) =
                mesh.attribute(Mesh::ATTRIBUTE_COLOR)
            else {
                panic!("coloured points");
            };
            c.iter()
                .step_by(air_lights::GLOW_VERTICES)
                .map(|c| [c[0], c[1], c[2]])
                .collect()
        }

        /// Whether the lenses of `lamp` glow now.
        fn lens(&mut self, lamp: Lamp) -> bool {
            let w = self.0.world_mut();
            let mut q = w.query::<(&Lens, &MeshMaterial3d<StandardMaterial>)>();
            let on: Vec<bool> = q
                .iter(w)
                .filter(|(l, _)| l.lamp == lamp)
                .map(|(_, m)| {
                    let m = w.resource::<Assets<StandardMaterial>>().get(&m.0).unwrap();
                    m.emissive.red.max(m.emissive.green) > 0.5
                })
                .collect();
            assert!(!on.is_empty() && on.iter().all(|o| *o == on[0]));
            on[0]
        }
    }

    fn is_red(c: &[f32; 3]) -> bool {
        c[0] > 5.0 * c[1]
    }
    fn is_green(c: &[f32; 3]) -> bool {
        c[1] > 5.0 * c[0]
    }
    fn is_white(c: &[f32; 3]) -> bool {
        c[1] > 0.9 * c[0] && c[2] > 0.8 * c[0]
    }

    /// The user, 2026-12-23, on a phone: "planes have currently a steady
    /// position light, but in the reality its blinking". As drawn, at 20,
    /// 30 and 60 fps, over a minute: the strobes and the beacon flash at
    /// their rate, dark between the flashes, the red position light is
    /// steady, the green one on the far side is not seen, and the lenses on
    /// the model go on and off with the points.
    #[test]
    fn the_drawn_lights_flash_and_the_position_light_is_steady() {
        assert_eq!(
            AirKind::Airliner.model_ids()[0],
            "vehicles/airliner-twinjet"
        );
        for ms in [50, 33, 17] {
            let mut s = Stage::new("night", AirKind::Airliner, 150.0, ms);
            let (mut white, mut red) = (Vec::new(), Vec::new());
            let frames = 60_000 / ms;
            for _ in 0..frames {
                s.0.update();
                let p = s.points();
                assert!(!p.iter().any(is_green), "the far side's");
                let w = p.iter().any(is_white);
                assert_eq!(w, s.lens(Lamp::Strobe), "the lens with its light");
                let reds: Vec<f32> = p.iter().filter(|c| is_red(c)).map(|c| c[0]).collect();
                assert!(!reds.is_empty(), "the position light is steady");
                // The beacon (top and belly) beside the wing tip's.
                assert_eq!(reds.len() > 1, s.lens(Lamp::Beacon), "{p:?}");
                assert!(s.lens(Lamp::Red) && s.lens(Lamp::White));
                white.push(w);
                red.push(reds.len() > 1);
            }
            let starts = |v: &[bool]| v.windows(2).filter(|w| !w[0] && w[1]).count();
            let (strobes, beacons) = (starts(&white), starts(&red));
            assert!((85..=100).contains(&strobes), "{ms} ms: {strobes}");
            assert!((55..=65).contains(&beacons), "{ms} ms: {beacons}");
            let dark = white.iter().filter(|w| !**w).count();
            assert!(dark * 10 > white.len() * 7, "dark between the flashes");
        }
    }

    /// Far away a light is fainter, not a dot of the same strength; by day
    /// the position lights are off and only a near flash shows.
    #[test]
    fn the_drawn_lights_follow_the_distance_and_the_day() {
        let brightest = |clock: &str, kind, dist, pick: fn(&[f32; 3]) -> bool| {
            let mut s = Stage::new(clock, kind, dist, 33);
            let mut best = 0.0f32;
            for _ in 0..90 {
                s.0.update();
                for c in s.points().iter().filter(|c| pick(c)) {
                    best = best.max(c[0].max(c[1]));
                }
            }
            best
        };
        let strobe = |clock, d| brightest(clock, AirKind::Airliner, d, is_white);
        let (near, mid, far) = (
            strobe("night", 500.0),
            strobe("night", 3_000.0),
            strobe("night", 10_000.0),
        );
        assert!(near >= mid && mid > far && far > 0.2, "{near} {mid} {far}");
        // The steady red (between the beacon's flashes) at night: strong
        // near by, a clear point at 3 km, a faint one at 10 km (before: 7.5
        // at each); at dusk gone from 3 km on.
        let steady = |clock: &str, dist| {
            let mut s = Stage::new(clock, AirKind::Airliner, dist, 33);
            (0..90).fold(f32::MAX, |least, _| {
                s.0.update();
                let p = s.points();
                least.min(p.iter().filter(|c| is_red(c)).map(|c| c[0]).sum())
            })
        };
        let reds = [500.0, 3_000.0, 10_000.0].map(|d| steady("night", d));
        assert!((1.2..=2.0).contains(&reds[0]), "{reds:?}");
        assert!((0.35..=0.8).contains(&reds[1]), "{reds:?}");
        assert!((0.05..=0.25).contains(&reds[2]), "{reds:?}");
        assert!(steady("dusk", 500.0) > 0.0);
        assert_eq!(steady("dusk", 3_000.0), 0.0);
        assert!(strobe("dusk", 3_000.0) > 0.2);
        assert!(strobe("noon", 300.0) > 0.3);
        assert_eq!(strobe("noon", 5_000.0), 0.0);
        let mut day = Stage::new("noon", AirKind::Airliner, 150.0, 33);
        assert!(!day.lens(Lamp::Red) && !day.lens(Lamp::White));
        // Without lights: gliders and balloons.
        for k in [AirKind::Glider, AirKind::Balloon] {
            assert_eq!(brightest("night", k, 300.0, |_| true), 0.0);
        }
        for k in [AirKind::Helicopter, AirKind::SmallPlane] {
            assert!(brightest("night", k, 1_000.0, is_white) > 0.5);
            assert!(brightest("night", k, 1_000.0, is_red) > 0.2);
        }
    }
}
