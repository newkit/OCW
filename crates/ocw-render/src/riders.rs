//! Rider avatars (spec §2.5, §2.6, §8): the shipped glTF bike of the
//! rider's physics profile and the rider model, in the rider's colours,
//! animated from the ride (wheels from the speed, cranks and legs from
//! the cadence, standing on steep climbs and in sprints, cranks level
//! when freewheeling, the bike rocking under a standing rider). The
//! models, the pose and the state selection are Bevy-free
//! (`ocw_assets`); this module only spawns entities and writes
//! transforms. Far riders switch to the models' one-node `lod1`.
//!
//! The character and the kit (spec §14 Phase 4, 4C, W4): the rider model's
//! optional nodes the look shows (`ocw_assets::rider::visible`: worn kit
//! variants, hair, face, glasses), the skin and hair colours, the body
//! height (the whole rider scaled; the saddle moved along the seat tube
//! so the legs fit, `ocw_assets::pose::BodyFit`) and the build (girth of
//! the torso and limbs).
//!
//! Materials (spec §14 Phase 8 T6, [`crate::gear`]): the near models are
//! drawn with the gear shader – carbon, metal, rubber, fabrics, plastics,
//! the jersey designer's pattern and race number; the far model keeps plain
//! materials in the kit's colours.

use std::collections::{BTreeMap, HashMap};

use bevy::asset::RenderAssetUsages;
use bevy::camera::primitives::{Aabb, MeshAabb};
use bevy::camera::visibility::VisibilityRange;
use bevy::mesh::PrimitiveTopology;
use bevy::prelude::*;
use ocw_assets::anim::{self, AnimInput, Animator, Riding};
use ocw_assets::model::Model;
use ocw_assets::pose::{self, BikeRig, Fit, PoseParams, RiderRig, bike_nodes, nodes};
use ocw_assets::rider::hand::HandShape;
use ocw_assets::slots::{self, Tint};
use ocw_core::{ProfileId, RiderId, RiderLook};

use ocw_world::Track;

use crate::bike_level::BikeLevelMode;
use crate::gear::{self, GearMaterial};
use crate::{Ground, Pavement, RideView, to_vec3};

pub struct RidersPlugin;

impl Plugin for RidersPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<RiderEntities>()
            .init_resource::<RiderBudget>()
            .init_resource::<RiderLibrary>()
            .init_resource::<BikeLevelMode>()
            .init_resource::<crate::bike_level::CloseBikeCap>()
            .add_systems(
                PostUpdate,
                (
                    sync_riders,
                    ghost_casts_no_shadow,
                    animate,
                    lod_shadows,
                    force_far_level,
                    bike_levels,
                    crate::lens::tint_lenses,
                )
                    .chain()
                    .before(TransformSystems::Propagate),
            );
        crate::bike_level::register_commands(app);
    }
}

/// Marks a rider avatar entity.
#[derive(Component)]
pub struct Avatar {
    pub id: RiderId,
    pub is_local: bool,
}

/// Marks a ghost avatar whose parts no longer take part in shadows.
#[derive(Component)]
struct ShadowsOff;

/// The translucent ghost neither casts nor receives shadows: a solid
/// shadow under a see-through bike looks wrong, and its own parts would
/// darken each other.
fn ghost_casts_no_shadow(
    mut commands: Commands,
    ghosts: Query<(Entity, &Avatar), Without<ShadowsOff>>,
    children: Query<&Children>,
    meshes: Query<(), With<Mesh3d>>,
) {
    for (e, a) in &ghosts {
        if a.id != GHOST_ID {
            continue;
        }
        for d in children.iter_descendants(e) {
            if meshes.contains(d) {
                commands
                    .entity(d)
                    .insert((bevy::light::NotShadowCaster, bevy::light::NotShadowReceiver));
            }
        }
        commands.entity(e).insert(ShadowsOff);
    }
}

/// A mesh of an avatar's model: of the near model (posed, close by) or
/// of the far model (`lod1`).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct LodPart {
    pub far: bool,
}

/// Which of an avatar's two models currently casts its shadow.
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShadowLod {
    pub far: bool,
}

/// Whether an avatar at `distance` m from the camera casts its shadow
/// with the far model (else with the near one).
///
/// The two models cross-fade between `LOD_DISTANCE_M ∓ LOD_FADE_M`; Bevy
/// dithers that fade only in the camera's passes. The shadow pass of an
/// opaque mesh has no fragment shader, so there both models would cast a
/// full shadow: two shadows of one rider (differently posed, the far one
/// seated and still). So exactly one model casts, switched at the middle
/// of the fade, where both are in range.
pub fn shadow_from_far_model(distance: f32) -> bool {
    distance >= LOD_DISTANCE_M
}

/// Lets exactly one of each avatar's two models cast a shadow
/// ([`shadow_from_far_model`]). The ghost casts none at all
/// ([`ghost_casts_no_shadow`]).
fn lod_shadows(
    mut commands: Commands,
    mode: Option<Res<BikeLevelMode>>,
    cameras: Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    avatars: Query<(Entity, &Avatar, &GlobalTransform, Option<&ShadowLod>)>,
    children: Query<&Children>,
    parts: Query<&LodPart>,
) {
    let eye = cameras.iter().next().map(GlobalTransform::translation);
    for (e, avatar, at, current) in &avatars {
        if avatar.id == GHOST_ID {
            continue;
        }
        // (`riders.bike_level far`: every rider's far model.)
        let far = mode.as_deref() == Some(&BikeLevelMode::Far)
            || eye.is_some_and(|eye| shadow_from_far_model(eye.distance(at.translation())));
        if current.is_some_and(|c| c.far == far) {
            continue;
        }
        for d in children.iter_descendants(e) {
            let Ok(part) = parts.get(d) else { continue };
            if part.far == far {
                commands.entity(d).remove::<bevy::light::NotShadowCaster>();
            } else {
                commands.entity(d).insert(bevy::light::NotShadowCaster);
            }
        }
        commands.entity(e).insert(ShadowLod { far });
    }
}

#[derive(Resource, Default)]
pub(crate) struct RiderEntities(pub(crate) BTreeMap<RiderId, Entity>);

/// Despawns all avatars (a ride switch, [`crate::rebuild_scene`]): the
/// riders of the new session are spawned afresh.
pub(crate) fn reset_avatars(world: &mut World) {
    let all = world
        .get_resource_mut::<RiderEntities>()
        .map(|mut r| std::mem::take(&mut r.0))
        .unwrap_or_default();
    for e in all.into_values() {
        if let Ok(e) = world.get_entity_mut(e) {
            e.despawn();
        }
    }
    crate::ragdoll::reset(world);
}

/// The time trial's ghost (spec §2.3) is drawn as a rider with this id.
pub const GHOST_ID: RiderId = RiderId(u32::MAX);
/// The ghost's colour: a pale, translucent blue.
pub const GHOST_COLOR: Color = Color::srgba(0.55, 0.8, 1.0, 0.35);

/// Jersey colour of the local rider: #FF1472.
pub const LOCAL_JERSEY: Color = Color::srgb(1.0, 20.0 / 255.0, 114.0 / 255.0);

/// Jersey colour: the local rider's own colour, greens to violets for others.
pub fn jersey_color(id: RiderId, is_local: bool) -> Color {
    if is_local {
        LOCAL_JERSEY
    } else {
        // Green to violet only (150°–290°), never the local rider's pink.
        Color::hsl(150.0 + (id.0 as f32 * 47.0) % 140.0, 0.6, 0.45)
    }
}

/// Position and orientation of a rider on the route.
pub fn rider_transform(track: &dyn Track, distance: f64, lateral_offset: f64) -> Transform {
    let p = track.sample(distance);
    let pos = to_vec3(p.offset_position(lateral_offset));
    // Bevy models face -Z; the route direction is (x, z).
    let forward = Vec3::new(p.direction[0] as f32, 0.0, p.direction[1] as f32);
    let pitch = (p.grade as f32).atan();
    let yaw = Transform::default().looking_to(forward, Vec3::Y).rotation;
    Transform::from_translation(pos).with_rotation(yaw * Quat::from_rotation_x(pitch))
}

/// Distance beside the road over which the avatar goes from the road's
/// height onto the ground (m).
pub const OFF_ROAD_BLEND_M: f64 = 2.0;

/// Largest lean angle (radians, ~35°).
#[cfg(test)]
const MAX_LEAN: f64 = anim::MAX_LEAN;

/// Lean into a curve (radians, positive = to the right): a bike in a
/// steady turn leans by atan(v² κ / g) ([`anim::lean_angle`]).
pub fn lean_angle(curvature: f64, speed_mps: f64) -> f64 {
    anim::lean_angle(curvature, speed_mps)
}

/// Rotation (about the travel direction) that leans the avatar; Bevy
/// models face -Z, so a lean to the right is a negative rotation about Z.
pub fn lean_rotation(lean: f64) -> Quat {
    Quat::from_rotation_z(-lean as f32)
}

/// Height of the surface under a point `along` metres ahead of the rider
/// (along its heading): the road surface as drawn there (the profile plus
/// [`crate::ROAD_SURFACE_LIFT_M`]), blended onto the ground beside the
/// road over [`OFF_ROAD_BLEND_M`] (no jump at the edge, no wheels in an
/// embankment). On a sidewalk (`pavement`, spec §14 Phase 8 T5) its
/// surface: the wheel rolls up the kerb ([`hub_height`] finds the edge)
/// instead of through it.
///
/// (One rider's: [`Contact::height`].) Its path's curvature at
/// the rider taken once (a hub's search asks for ~30 heights; spec 14
/// Phase 10, 10G *Draws by kind*: the riders' wheel contacts were a tenth
/// of the browser's frame).
struct Contact<'a> {
    track: &'a dyn Track,
    state: &'a ocw_sim::RiderState,
    ground: Option<&'a Ground>,
    pavement: Option<&'a Pavement>,
    k: f64,
    scale: f64,
}

impl<'a> Contact<'a> {
    fn new(
        track: &'a dyn Track,
        state: &'a ocw_sim::RiderState,
        ground: Option<&'a Ground>,
        pavement: Option<&'a Pavement>,
    ) -> Self {
        // Beside the centreline of a curve a metre of path is shorter (inside)
        // or longer (outside): the wheel `along` ahead lies that much further
        // along the path (tight junction corners on a climb, §4.8.8).
        // And the straight bike leaves the curve: its wheels lie ½ κ s² to the
        // curve's outside.
        let k = track.curvature(state.distance);
        let scale = (1.0 - k * state.lateral_offset).clamp(0.25, 4.0);
        Self {
            track,
            state,
            ground,
            pavement,
            k,
            scale,
        }
    }

    fn height(&self, along: f64) -> f32 {
        let (track, state, k) = (self.track, self.state, self.k);
        let d = state.distance + along * state.heading.cos() / self.scale;
        let lateral = state.lateral_offset + along * state.heading.sin() - 0.5 * k * along * along;
        let span = track.road_span_at(d);
        let beyond = (lateral - span.mid()).abs() - span.width() / 2.0;
        // The drawn surface (junction surfaces are not flat across, §4.8.8).
        let mut y = track.surface_height(d, lateral) as f32 + crate::ROAD_SURFACE_LIFT_M;
        if beyond <= -0.25 {
            return y;
        }
        let p = to_vec3(track.sample(d).offset_position(lateral));
        // Only at the road's edge or beyond (riders on the road keep 0.6 m
        // from it; the strips may be a little narrower than the track).
        if let Some(h) = self
            .pavement
            .and_then(|pv| pv.0.height([f64::from(p.x), f64::from(p.z)]))
        {
            return (h as f32).max(y);
        }
        if beyond > 0.0
            && let Some(h) = self
                .ground
                .and_then(|g| (g.0)(f64::from(p.x), f64::from(p.z)))
        {
            let w = (beyond / OFF_ROAD_BLEND_M).min(1.0) as f32;
            y += (h as f32 - y) * w;
        }
        y
    }
}

/// Height of a wheel's hub `along` metres ahead of the rider when the
/// wheel (radius `r`) rests on the surface: the highest support of the
/// circle by the surface within ±r (over a crest the tyre touches the
/// crest, in a dip one side of it), not the surface straight under the hub.
/// A coarse pass (17 heights, r/8 apart), then a golden-section search
/// within a coarse step either side of its best (12 heights, to r/500);
/// the highest support seen is the answer (66 heights before v10.16, the
/// same within 0.1 mm on the wheel-contact cases).
fn hub_height(contact: &Contact, along: f64, r: f64) -> f32 {
    let lift = |t: f64| {
        let dx = t - along;
        f64::from(contact.height(t)) + (r * r - dx * dx).max(0.0).sqrt()
    };
    let coarse = r / 8.0;
    let (mut best_t, mut best) = (along, f64::NEG_INFINITY);
    for k in 0..=16 {
        let t = along - r + f64::from(k) * coarse;
        let h = lift(t);
        if h > best {
            (best_t, best) = (t, h);
        }
    }
    const INV_PHI: f64 = 0.618_033_988_749_894_9;
    let (mut a, mut b) = (
        (best_t - coarse).max(along - r),
        (best_t + coarse).min(along + r),
    );
    let mut c = b - INV_PHI * (b - a);
    let mut e = a + INV_PHI * (b - a);
    let (mut hc, mut he) = (lift(c), lift(e));
    for _ in 0..10 {
        best = best.max(hc).max(he);
        if hc >= he {
            b = e;
            (e, he) = (c, hc);
            c = b - INV_PHI * (b - a);
            hc = lift(c);
        } else {
            a = c;
            (c, hc) = (e, he);
            e = a + INV_PHI * (b - a);
            he = lift(e);
        }
    }
    best.max(hc).max(he) as f32
}

/// The avatar: turned by the rider's heading relative to the road, leaning
/// for the curve it rides, and with both wheels of `bike` resting on the
/// surface (road, or the ground beside it; [`hub_height`]): over a bump
/// the front wheel rises first, then the rear. The bike leans about its
/// tyres' crown line ([`BikeRig::tyre_crown`] above the contact), so a
/// leaning tyre rolls onto its side instead of cutting into the road.
pub fn avatar_transform(
    track: &dyn Track,
    state: &ocw_sim::RiderState,
    ground: Option<&Ground>,
    bike: &BikeRig,
) -> Transform {
    avatar_transform_on(track, state, ground, None, bike)
}

/// [`avatar_transform`] with the sidewalks (`pavement`, spec §14 Phase 8
/// T5): beside the road the wheels roll up the kerbs onto them.
pub fn avatar_transform_on(
    track: &dyn Track,
    state: &ocw_sim::RiderState,
    ground: Option<&Ground>,
    pavement: Option<&Pavement>,
    bike: &BikeRig,
) -> Transform {
    let mut t = rider_transform(track, state.distance, state.lateral_offset);
    let r = f64::from(bike.wheel_radius);
    let wheelbase = f64::from(bike.wheelbase);
    // The hubs are a wheelbase apart along the pitched bike: horizontally
    // a little less on a slope (a few rounds settle it).
    let contact = Contact::new(track, state, ground, pavement);
    let mut pitch = 0.0f64;
    let (mut front, mut rear) = (0.0, 0.0);
    for _ in 0..3 {
        let half = 0.5 * wheelbase * pitch.cos();
        front = hub_height(&contact, half, r);
        rear = hub_height(&contact, -half, r);
        let next = (f64::from(front - rear) / wheelbase)
            .clamp(-1.0, 1.0)
            .asin();
        // Settled (the hubs move less than a hundredth of a millimetre).
        let settled = (next - pitch).abs() * wheelbase < 1e-5;
        pitch = next;
        if settled {
            break;
        }
    }
    let p = track.sample(state.distance);
    let road = Vec3::new(p.direction[0] as f32, 0.0, p.direction[1] as f32);
    let yaw = Transform::default().looking_to(road, Vec3::Y).rotation;
    // Positive heading = right; Bevy turns left for a positive Y rotation.
    let upright =
        Quat::from_rotation_y(-state.heading as f32) * yaw * Quat::from_rotation_x(pitch as f32);
    // The origin (the contacts' midpoint) lies a wheel radius below the
    // hubs' midpoint along the pitched bike's up direction.
    let mid = Vec3::new(t.translation.x, 0.5 * (front + rear), t.translation.z);
    t.translation = mid - upright * (Vec3::Y * bike.wheel_radius);
    let lean = lean_rotation(lean_angle(state.turn_curvature, state.speed));
    t.rotation = upright * lean;
    t.translation += upright * crown_shift(lean, bike.tyre_crown);
    t
}

/// Shift that turns a rotation about the contact line into one about the
/// tyre crown's centre line `crown` above it.
fn crown_shift(roll: Quat, crown: f32) -> Vec3 {
    let c = Vec3::Y * crown;
    c - roll * c
}

/// The sway node's transform: the bike rocking by `roll` (rad) about its
/// tyres' crown line, like the lean ([`avatar_transform`]).
pub fn sway_transform(roll: f32, bike: &BikeRig) -> Transform {
    let rotation = Quat::from_rotation_z(roll);
    Transform::from_translation(crown_shift(rotation, bike.tyre_crown)).with_rotation(rotation)
}

/// The colours an avatar is drawn with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AvatarColours {
    pub frame: Color,
    pub jersey: Color,
    pub helmet: Color,
    /// The kit pattern's colour: white on dark jerseys, black on light.
    pub accent: Color,
    /// The character's skin and hair colours (spec 4C) as drawn: the
    /// hair greyed by the age, the facial hair's own or the hair's, the
    /// face's lines (spec §14 Phase 4, 4N).
    pub skin: Color,
    pub hair: Color,
    pub facial_hair: Color,
    pub skin_line: Color,
    pub lips: Color,
    /// The iris (4N *Faces*: the character's eye colour).
    pub eye: Color,
    /// The eyeliner of the make-up (4S F3; its node is hidden without).
    pub liner: Color,
    /// The hair tie (4S F4): its chosen colour, or the hair's darker.
    pub hair_tie: Color,
    /// The glasses' lens (4C *Dressing room*, v7.96; `None`: the glasses'
    /// own) and whether it is a mirror lens.
    pub lens: Option<(Color, bool)>,
    /// The self-tinting lens (4C) instead, if worn.
    pub self_tint: Option<gear::LensTint>,
    /// How much of the open sky the glasses reflect (0 in a tunnel).
    pub open_sky: f32,
    /// The cycling glasses' frame (4C; `None`: the pair's own).
    pub glasses_frame: Option<Color>,
    /// How far the hair thins (4N Q36 (c): the hairline as drawn,
    /// `ocw_core::Hairline::thinning`): the receding front, the crown.
    pub hairline: (f32, f32),
    /// Full or winter gloves: the fingertips in the gloves' colour, else
    /// the skin (fingerless mitts; spec §14 Phase 4, 4N, the hands).
    pub gloved_tips: bool,
    /// The kit design (spec §14 Phase 8 T6).
    pub kit: KitColours,
    /// The jersey of the far model: the pattern's dominant colour.
    pub far_jersey: Color,
}

/// The jersey designer's choices as drawn (spec §14 Phase 8 T6).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KitColours {
    pub pattern: ocw_core::KitPattern,
    /// The pattern's second and third colour (the third is the second in
    /// a two-colour design).
    pub second: Color,
    pub third: Color,
    pub three: bool,
    pub number: u16,
    pub helmet_pattern: bool,
    /// Free kit colours (`None`: the model's).
    pub shorts: Option<Color>,
    pub socks: Option<Color>,
    pub shoes: Option<Color>,
    pub gloves: Option<Color>,
    pub helmet_finish: ocw_core::Finish,
    pub shoe_finish: ocw_core::Finish,
    /// The rider's name as the newk.it kit prints it
    /// (`ocw_core::kit::newkit::pack_name`; zero: none, and for the other
    /// patterns).
    pub name: [u32; 4],
}

pub(crate) fn rgb(c: ocw_core::Rgb) -> Color {
    let [r, g, b] = c.channels();
    Color::srgb_u8(r, g, b)
}

/// The rider's name as their kit prints it: packed for the shader when
/// the look is the newk.it kit (spec 14 Phase 8, 8E), else zero.
pub fn kit_name(look: Option<&RiderLook>, name: &str) -> [u32; 4] {
    match look {
        Some(l) if l.pattern == ocw_core::KitPattern::Newkit => {
            ocw_core::kit::newkit::pack_name(name)
        }
        _ => [0; 4],
    }
}

/// The colours of a rider: their look, or (an old server without looks)
/// the jersey colour by id with a dark frame.
pub fn avatar_colours(id: RiderId, is_local: bool, look: Option<&RiderLook>) -> AvatarColours {
    let (frame, jersey, helmet) = match look {
        Some(l) => (rgb(l.frame), rgb(l.jersey), rgb(l.helmet)),
        None => {
            let j = jersey_color(id, is_local);
            (Color::srgb(0.08, 0.08, 0.09), j, j)
        }
    };
    let s = jersey.to_srgba();
    let luminance = 0.2126 * s.red + 0.7152 * s.green + 0.0722 * s.blue;
    let accent = if luminance > 0.55 {
        Color::srgb(0.06, 0.06, 0.07)
    } else {
        Color::srgb(0.96, 0.96, 0.94)
    };
    let character = look.map(|l| l.character).unwrap_or_default();
    let (kit, far_jersey) = match look {
        Some(l) => {
            let d = l.design.validated();
            let [_, second, third] = l.kit_colours();
            (
                KitColours {
                    pattern: l.pattern,
                    second: rgb(second),
                    third: rgb(third),
                    three: d.third.is_some(),
                    number: d.number,
                    helmet_pattern: d.helmet_pattern,
                    shorts: d.shorts.map(rgb),
                    socks: d.socks.map(rgb),
                    shoes: d.shoes.map(rgb),
                    gloves: d.gloves.map(rgb),
                    helmet_finish: d.helmet_finish,
                    shoe_finish: d.shoe_finish,
                    name: [0; 4],
                },
                rgb(ocw_core::kit::dominant_jersey_colour(l)),
            )
        }
        None => (
            KitColours {
                pattern: ocw_core::KitPattern::Plain,
                second: accent,
                third: accent,
                three: false,
                number: 0,
                helmet_pattern: false,
                shorts: None,
                socks: None,
                shoes: None,
                gloves: None,
                helmet_finish: Default::default(),
                shoe_finish: Default::default(),
                name: [0; 4],
            },
            jersey,
        ),
    };
    AvatarColours {
        frame,
        jersey,
        helmet,
        // The zip and trims: the design's second colour.
        accent: if look.is_some() { kit.second } else { accent },
        skin: rgb(character.skin_colour()),
        hair: rgb(character.hair_shown()),
        facial_hair: rgb(character.facial_hair_shown()),
        skin_line: rgb(character.skin_line_colour()),
        lips: rgb(character.lip_colour()),
        eye: rgb(character.eye_colour()),
        liner: rgb(character
            .liner_colour()
            .unwrap_or(ocw_core::character::EYELINERS[0].1)),
        hair_tie: rgb(character.hair_tie_colour()),
        lens: character
            .validated()
            .lens
            .map(|c| (rgb(c), ocw_core::character::lens_mirrored(c))),
        self_tint: None,
        open_sky: 1.0,
        glasses_frame: character.validated().glasses_frame.map(rgb),
        hairline: character.hairline_shown().thinning(),
        gloved_tips: false,
        kit,
        far_jersey,
    }
}

/// The colour of paint slot `slot` (model colour `model_color`, linear
/// RGBA) for a rider in `colours`.
pub fn tint_color(slot: &str, model_color: [f32; 4], colours: &AvatarColours) -> Color {
    let s = slots::get(slot).unwrap_or(&slots::ALL[0]);
    let model = Color::linear_rgba(
        model_color[0],
        model_color[1],
        model_color[2],
        model_color[3],
    );
    match s.tint {
        Tint::Fixed => model,
        Tint::Shorts => colours.kit.shorts.unwrap_or(model),
        Tint::Socks => colours.kit.socks.unwrap_or(model),
        Tint::Shoes => colours.kit.shoes.unwrap_or(model),
        Tint::Gloves => colours.kit.gloves.unwrap_or(model),
        Tint::GlassesFrame => colours.glasses_frame.unwrap_or(model),
        Tint::Frame => colours.frame,
        Tint::Jersey => colours.jersey,
        Tint::Helmet => colours.helmet,
        Tint::Accent => colours.accent,
        Tint::Skin => colours.skin,
        Tint::Hair => colours.hair,
        Tint::FacialHair => colours.facial_hair,
        Tint::SkinLine => colours.skin_line,
        Tint::Lips => colours.lips,
        Tint::Eye => colours.eye,
        Tint::Liner => colours.liner,
        Tint::HairTie => colours.hair_tie,
        Tint::FingerTip if colours.gloved_tips => colours.kit.gloves.unwrap_or(model),
        Tint::FingerTip => colours.skin,
    }
}

/// The rider model's nodes a look leaves out (spec 4C): the optional
/// nodes ([`ocw_assets::rider::optional`]) it does not show.
pub fn hidden_rider_nodes(look: Option<&RiderLook>, kit: &[String]) -> Vec<&'static str> {
    let l = look.copied().unwrap_or_default();
    let ids: Vec<&str> = kit.iter().map(String::as_str).collect();
    let mut shown = ocw_assets::rider::visible(&l.character, &ids);
    // The hip plates of the race number (spec §14 Phase 8 T6).
    if l.design.number > 0 {
        shown.extend(ocw_assets::rider::opt::HIP_NUMBER);
    }
    // The pockets' top band in the pattern colour when the jersey
    // designer has a second colour (spec §2.6, Phase 8 T6).
    if l.design.second.is_some() && shown.contains(&ocw_assets::rider::POCKETS) {
        shown.push(ocw_assets::rider::POCKET_BAND);
    }
    ocw_assets::rider::optional()
        .into_iter()
        .filter(|n| !shown.contains(n))
        .collect()
}

/// Whether rider `id` is a unicorn now (god mode, spec §14 Phase 13C):
/// the avatar is hidden once the transformation has turned the rider.
pub fn flying(view: &RideView, id: RiderId) -> bool {
    view.unicorns.iter().any(|u| u.id == id && u.turned())
}

/// What an avatar was built from: rebuilt when it changes. Shared with
/// the rider's entry in [`BuiltLooks`], so an unchanged look is one
/// pointer compared a frame.
#[derive(Component, Debug, Clone)]
struct AvatarLook(std::sync::Arc<AvatarSpec>);

impl std::ops::Deref for AvatarLook {
    type Target = AvatarSpec;

    fn deref(&self) -> &AvatarSpec {
        &self.0
    }
}

impl PartialEq for AvatarLook {
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

/// See [`AvatarLook`].
#[derive(Debug, Clone, PartialEq)]
struct AvatarSpec {
    bike: ProfileId,
    look: Option<RiderLook>,
    /// The name the newk.it kit prints ([`kit_name`]; zero for the other
    /// kits, so a rename rebuilds only a rider in that kit).
    name: [u32; 4],
    /// The model variants of the fitted parts ([`part_variants`]).
    variants: Vec<String>,
    /// The rider variants of the worn kit ([`kit_variants`]).
    kit: Vec<String>,
}

/// The riders' looks as worked out from the view: again only when the
/// view's rider changes (the part and kit variants are lookups in the
/// catalogue and new strings, for every rider in every frame before).
#[derive(Default)]
struct BuiltLooks(HashMap<RiderId, BuiltLook>);

struct BuiltLook {
    /// What `built` was worked out from.
    bike: ProfileId,
    look: Option<RiderLook>,
    name: String,
    parts: Vec<String>,
    built: AvatarLook,
}

impl BuiltLooks {
    /// The look of rider `id` on `bike` with `look`, named `name`, with
    /// the fitted `parts`.
    fn get(
        &mut self,
        id: RiderId,
        bike: ProfileId,
        look: Option<&RiderLook>,
        name: &str,
        parts: &[String],
    ) -> AvatarLook {
        if let Some(b) = self.0.get(&id)
            && b.bike == bike
            && b.look.as_ref() == look
            && b.name == name
            && b.parts == parts
        {
            return b.built.clone();
        }
        let built = AvatarLook(std::sync::Arc::new(AvatarSpec {
            bike,
            look: look.copied(),
            name: kit_name(look, name),
            // The "newk it" livery travels as the frame colour (spec 14
            // Phase 4, 4B; Phase 15).
            variants: ocw_assets::livery::with_paint(part_variants(parts), look.map(|l| l.frame)),
            kit: kit_variants(parts),
        }));
        self.0.insert(
            id,
            BuiltLook {
                bike,
                look: look.copied(),
                name: name.to_owned(),
                parts: parts.to_vec(),
                built: built.clone(),
            },
        );
        built
    }
}

/// Where each rider is in the view's list, by id (the list's own order is
/// the local rider first): a lookup per avatar instead of a search.
#[derive(Default)]
pub(crate) struct ViewIndex(Vec<(RiderId, usize)>);

impl ViewIndex {
    pub(crate) fn fill(&mut self, riders: &[crate::RiderView]) {
        self.0.clear();
        self.0
            .extend(riders.iter().enumerate().map(|(i, r)| (r.id, i)));
        self.0.sort_unstable();
    }

    /// The (first) rider `id`'s place.
    pub(crate) fn get(&self, id: RiderId) -> Option<usize> {
        let at = self.0.partition_point(|r| r.0 < id);
        self.0.get(at).filter(|r| r.0 == id).map(|r| r.1)
    }
}

/// Turns `t` to `q`; a joint that stands still is not marked as changed
/// (its meshes' places are not worked out again).
fn turn(t: &mut Mut<Transform>, q: Quat) {
    if t.rotation != q {
        t.rotation = q;
    }
}

/// The bike model variants (`ocw_assets::bikes::VARIANTS`) of the parts
/// `parts` (catalogue ids; spec §14 Phase 4, 4B): base parts and frames
/// are the profile's own model; unknown ids are skipped. Sorted.
pub fn part_variants(parts: &[String]) -> Vec<String> {
    let cat = ocw_assets::shipped::catalogue();
    let mut v: Vec<String> = parts
        .iter()
        .filter_map(|id| cat.get(id))
        .filter(|p| !p.slot.is_kit())
        .map(|p| p.model.clone())
        .filter(|m| m != "stock" && !m.starts_with("bike-"))
        .collect();
    v.sort();
    v.dedup();
    v
}

/// The rider model variants (`ocw_assets::rider::VARIANTS`) of the worn
/// kit among `parts` (catalogue ids; spec 4C): base items and unknown ids
/// are skipped. Sorted.
pub fn kit_variants(parts: &[String]) -> Vec<String> {
    let cat = ocw_assets::shipped::catalogue();
    let mut v: Vec<String> = parts
        .iter()
        .filter_map(|id| cat.get(id))
        .filter(|p| p.slot.is_kit() && !p.is_base())
        .map(|p| p.model.clone())
        .filter(|m| ocw_assets::rider::variant(m).is_some())
        .collect();
    // The helmet taken off in the character editor (4N Q28).
    if parts.iter().any(|p| p == ocw_assets::rider::HELMET_OFF) {
        v.push(ocw_assets::rider::HELMET_OFF.to_string());
    }
    v.sort();
    v.dedup();
    v
}

/// The other riders drawn under the quality's cap (spec §14 Phase 14,
/// 14I W3: the `quest1` level draws the 8 nearest): `None` – all of them;
/// else the ids of the `cap` riders nearest to the local one along the
/// road (the local rider is never counted and always drawn; without one,
/// the first `cap` of the view).
pub fn riders_drawn(view: &RideView, cap: Option<usize>) -> Option<Vec<RiderId>> {
    let cap = cap?;
    let at = view.local().map(|l| l.state.distance);
    let mut others: Vec<(f64, RiderId)> = view
        .riders
        .iter()
        .filter(|r| !r.is_local)
        .enumerate()
        .map(|(i, r)| (at.map_or(i as f64, |d| (r.state.distance - d).abs()), r.id))
        .collect();
    if others.len() <= cap {
        return None;
    }
    others.sort_by(|a, b| a.0.total_cmp(&b.0));
    Some(others.into_iter().take(cap).map(|(_, id)| id).collect())
}

/// How an avatar is built (spec 14 Phase 10, 10G *Other riders' memory*).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AvatarTier {
    /// The full models, near and far; `signs`: with the status signs.
    Full { signs: bool },
    /// Only the bike's shared far model ([`spawn_cheap`]).
    Cheap,
}

/// How many other riders get what (spec 14 Phase 10, 10G *Other riders'
/// memory*: an iPhone that joined a ride of 45 bots died within a second,
/// every rider built in one frame). The own rider and the ghost always
/// get the full model with signs and are built at once.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct RiderBudget {
    /// The other riders built with their full models at most, the nearest
    /// first (`None`: all within [`Self::full_m`]); the others are cheap
    /// ([`AvatarTier::Cheap`]).
    pub full: Option<usize>,
    /// … and only within this distance of the camera (m; farther the far
    /// model shows anyway, from [`LOD_DISTANCE_M`] on). Desktops: no
    /// limit (all full, as before).
    pub full_m: f32,
    /// The status signs (headphones, headset, phone; spec 2.6) on the
    /// nearest this many full riders (`None`: on all).
    pub signs: Option<usize>,
    /// Avatars built in one frame at most, the nearest first (the own
    /// rider, the ghost and a remount after a fall are not counted).
    pub per_frame: usize,
    /// Riders farther than this from the camera are not built at all
    /// (m; `None`: all are).
    pub drop_m: Option<f32>,
}

impl Default for RiderBudget {
    fn default() -> Self {
        Self {
            full: None,
            full_m: f32::INFINITY,
            signs: None,
            per_frame: 4,
            drop_m: None,
        }
    }
}

impl RiderBudget {
    /// Phones (the browser's `memory` modes but `normal`, the memory
    /// guard): the 4 nearest in full (within 80 m), the 2 nearest with
    /// signs, one built a frame (a room's riders joining in a burst – a
    /// rejoin after the page was in the background – come over as many
    /// frames), none beyond 1.5 km. A full avatar costs about 1 MB of
    /// heap and GPU memory, a cheap one about 0.1 MB (10G *Other riders'
    /// memory*, v10.89: the iPhone 15 killed in a room of 43 riders).
    pub const LOW: Self = Self {
        full: Some(4),
        full_m: 80.0,
        signs: Some(2),
        per_frame: 1,
        drop_m: Some(1500.0),
    };

    /// The `minimal` memory mode (and the memory guard's later steps):
    /// the 2 nearest in full, one with signs, one built a frame, none
    /// beyond 800 m.
    pub const MINIMAL: Self = Self {
        full: Some(2),
        full_m: 80.0,
        signs: Some(1),
        per_frame: 1,
        drop_m: Some(800.0),
    };
}

/// Ranks a rider keeps its tier beyond the budget's edge, and the share of
/// the distances it keeps it beyond them (no rebuilds back and forth at
/// the edge).
const RANK_MARGIN: usize = 2;
const RANGE_MARGIN: f32 = 1.25;

/// The tier rider at `rank` (0: the nearest other) at `distance` m gets
/// (`None`: not built), given what it has now (`current`) – with the
/// margins for a tier it already has. `crashed` riders are full within
/// the range whatever their rank (the ragdoll needs the full model).
pub fn rider_tier(
    budget: &RiderBudget,
    rank: usize,
    distance: Option<f32>,
    current: Option<AvatarTier>,
    crashed: bool,
) -> Option<AvatarTier> {
    let has = |full: bool| match current {
        Some(AvatarTier::Full { .. }) => full,
        Some(AvatarTier::Cheap) => !full,
        None => false,
    };
    let within =
        |m: f32, kept: bool| distance.is_none_or(|d| d <= if kept { m * RANGE_MARGIN } else { m });
    if let Some(drop) = budget.drop_m
        && !within(drop, current.is_some())
    {
        return None;
    }
    let ranked = |n: Option<usize>, kept: bool| {
        n.is_none_or(|n| rank < if kept { n + RANK_MARGIN } else { n })
    };
    let full = within(budget.full_m, has(true)) && (crashed || ranked(budget.full, has(true)));
    if !full {
        return Some(AvatarTier::Cheap);
    }
    let had_signs = current == Some(AvatarTier::Full { signs: true });
    Some(AvatarTier::Full {
        signs: ranked(budget.signs, had_signs),
    })
}

/// An avatar keeps its tier at least this long after it was built (s):
/// in a bunch the ranks change all the time, and every change would
/// rebuild an avatar (the browser's frame rate fell from 17 to 5 fps).
pub const TIER_HOLD_S: f64 = 3.0;

/// When an avatar was built (s of app time).
#[derive(Component, Debug, Clone, Copy)]
struct BuiltAt(f64);

/// An avatar to build this frame.
struct Wanted {
    id: RiderId,
    is_local: bool,
    look: AvatarLook,
    tier: AvatarTier,
    transform: Transform,
    ragdoll: bool,
    /// Built before the others, not counted ([`RiderBudget::per_frame`]).
    first: bool,
    distance: f32,
}

/// What [`sync_riders`] reads and writes of a built avatar.
type AvatarParts = (
    &'static mut Transform,
    &'static AvatarLook,
    &'static AvatarTier,
    &'static mut Visibility,
    Option<&'static BuiltAt>,
);

#[allow(clippy::too_many_arguments)]
fn sync_riders(
    mut commands: Commands,
    view: Res<RideView>,
    quality: Option<Res<crate::quality::RenderQuality>>,
    budget: Option<Res<RiderBudget>>,
    cameras: Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    mut entities: ResMut<RiderEntities>,
    mut avatars: Query<AvatarParts, With<Avatar>>,
    time: Res<Time>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut gear_materials: ResMut<Assets<GearMaterial>>,
    ground: Option<Res<Ground>>,
    pavement: Option<Res<Pavement>>,
    ragdolls: Option<Res<crate::ragdoll::Ragdolls>>,
    mut library: ResMut<RiderLibrary>,
    (mut looks, mut index): (Local<BuiltLooks>, Local<ViewIndex>),
) {
    let lib = library.0.get_or_insert_with(Library::new);
    let budget = budget.map(|b| *b).unwrap_or_default();
    // What went last frame is let go now (its handles are dropped).
    lib.since_prune += 1;
    if lib.prune_due && lib.since_prune >= PRUNE_DUE_AFTER || lib.since_prune >= PRUNE_EVERY {
        lib.prune();
    }
    // The quality's cap on the other riders (14I W3).
    let drawn = riders_drawn(&view, quality.and_then(|q| q.0.max_riders));
    let eye = cameras.iter().next().map(GlobalTransform::translation);
    let local_at = view.local().map(|l| l.state.distance);
    // The ghost rides on the local rider's track.
    let ghost = view
        .ghost
        .zip(view.local())
        .map(|(g, l)| (GHOST_ID, g, l.id));
    // Remove riders that left.
    index.fill(&view.riders);
    let present = |id: &RiderId| ghost.is_some_and(|g| g.0 == *id) || index.get(*id).is_some();
    if looks.0.len() > view.riders.len() + usize::from(ghost.is_some()) {
        looks.0.retain(|id, _| present(id));
    }
    entities.0.retain(|id, e| {
        let keep = present(id);
        if !keep {
            commands.entity(*e).despawn();
            lib.prune_due = true;
        }
        keep
    });
    // The ghost: the local rider's bike, all translucent.
    let all = view
        .riders
        .iter()
        .map(|r| {
            let look = looks.get(r.id, r.bike, r.look.as_ref(), &r.name, &r.parts);
            (
                r.id,
                r.state,
                r.id,
                r.is_local,
                look,
                r.wobble,
                r.crash.is_some(),
            )
        })
        .collect::<Vec<_>>()
        .into_iter()
        .chain(ghost.and_then(|(id, state, on)| {
            let local = view.local()?;
            let look = looks.get(id, local.bike, None, "", &[]);
            Some((id, state, on, false, look, 0.0, false))
        }));
    // The riders shown this frame, with their place and distance.
    let mut shown = Vec::with_capacity(view.riders.len() + 1);
    for (id, state, track_of, is_local, look, wobble, crashed) in all {
        let rig = &lib.bike_rigs[profile_index(look.bike)];
        let mut t = avatar_transform_on(
            view.track(track_of),
            &state,
            ground.as_deref(),
            pavement.as_deref(),
            rig,
        );
        // The wobble after a soft bump (spec §14 Phase 12B): a lean swing.
        if wobble != 0.0 {
            t.rotation *= lean_rotation(wobble);
        }
        // Over the quality's cap: not drawn (hidden if built, else not
        // built until it comes near).
        let capped =
            !is_local && id != GHOST_ID && drawn.as_ref().is_some_and(|d| !d.contains(&id));
        if capped {
            if let Some(e) = entities.0.get(&id).copied()
                && let Ok((_, _, _, mut vis, _)) = avatars.get_mut(e)
            {
                vis.set_if_neq(Visibility::Hidden);
            }
            continue;
        }
        // From the camera; without one along the road from the own rider.
        let distance = match (eye, local_at) {
            (Some(eye), _) => eye.distance(t.translation),
            (None, Some(at)) => (state.distance - at).abs() as f32,
            (None, None) => 0.0,
        };
        shown.push((id, is_local, look, t, distance, crashed, eye.is_some()));
    }
    // The others nearest first: their ranks.
    let mut order: Vec<usize> = (0..shown.len())
        .filter(|&i| !shown[i].1 && shown[i].0 != GHOST_ID)
        .collect();
    order.sort_by(|&a, &b| shown[a].4.total_cmp(&shown[b].4));
    let mut rank = vec![0; shown.len()];
    for (k, &i) in order.iter().enumerate() {
        rank[i] = k;
    }
    let mut build: Vec<Wanted> = Vec::new();
    for (i, (id, is_local, look, t, distance, crashed, camera)) in shown.into_iter().enumerate() {
        // Falling or down as a ragdoll, or remounting: the ragdoll shows
        // the rider (spec §14 Phase 12C).
        let ragdoll = ragdolls.as_ref().is_some_and(|r| r.hidden.contains(&id));
        let own = is_local || id == GHOST_ID;
        let now = time.elapsed_secs_f64();
        let mut held = None;
        let existing = entities.0.get(&id).copied().and_then(|e| {
            avatars.get(e).ok().map(|(_, l, tier, _, at)| {
                if *l == look && at.is_some_and(|a| now - a.0 < TIER_HOLD_S) {
                    held = Some(*tier);
                }
                (*l == look, *tier)
            })
        });
        let tier = if own {
            Some(AvatarTier::Full {
                signs: id != GHOST_ID,
            })
        } else {
            rider_tier(
                &budget,
                rank[i],
                camera.then_some(distance),
                existing.filter(|(same, _)| *same).map(|(_, t)| t),
                crashed,
            )
            // Just built: kept for a while (a crash still gets the full
            // model at once).
            .map(|t| match (held, t) {
                (Some(AvatarTier::Cheap), AvatarTier::Full { .. }) if crashed => t,
                (Some(h), _) => h,
                (None, _) => t,
            })
            .or(held)
        };
        let Some(tier) = tier else {
            // Too far: not built (gone if it was).
            if let Some(e) = entities.0.remove(&id) {
                commands.entity(e).despawn();
                lib.prune_due = true;
            }
            continue;
        };
        if let Some(e) = entities.0.get(&id).copied()
            && let Ok((mut tr, _, _, mut vis, _)) = avatars.get_mut(e)
        {
            // Moved also while a rebuild waits for its turn.
            tr.set_if_neq(t);
            // God mode (spec §14 Phase 13C): the unicorn is the rider.
            let hidden = flying(&view, id) || ragdoll;
            vis.set_if_neq(if hidden {
                Visibility::Hidden
            } else {
                Visibility::Inherited
            });
            // A ragdoll's avatar is the ragdoll's until it remounts.
            if existing == Some((true, tier)) || ragdoll && existing.is_some_and(|(same, _)| same) {
                continue;
            }
        }
        build.push(Wanted {
            id,
            is_local,
            look,
            tier,
            transform: t,
            ragdoll,
            first: own || ragdoll || !entities.0.contains_key(&id) && crashed,
            distance,
        });
    }
    // The own rider, the ghost and remounts first, then the nearest.
    build.sort_by(|a, b| {
        b.first
            .cmp(&a.first)
            .then(a.distance.total_cmp(&b.distance))
    });
    let mut counted = 0;
    for w in build {
        if !w.first {
            if counted >= budget.per_frame {
                break;
            }
            counted += 1;
        }
        // Another bike, look or tier: build the avatar again.
        if let Some(e) = entities.0.remove(&w.id) {
            commands.entity(e).despawn();
            lib.prune_due = true;
        }
        let e = spawn_avatar(
            &mut commands,
            lib,
            &mut meshes,
            &mut Mats {
                standard: &mut materials,
                gear: &mut gear_materials,
            },
            w.id,
            w.is_local,
            w.look,
            w.tier,
            w.transform,
        );
        commands.entity(e).insert(BuiltAt(time.elapsed_secs_f64()));
        if w.ragdoll || flying(&view, w.id) {
            // A fresh avatar for the remount: hidden until it takes over.
            commands.entity(e).insert(Visibility::Hidden);
        }
        entities.0.insert(w.id, e);
    }
}

/// The ghost's material: translucent, lit only a little (it glows
/// faintly), so it reads as "not really there".
pub fn ghost_material() -> StandardMaterial {
    StandardMaterial {
        base_color: GHOST_COLOR,
        emissive: LinearRgba::rgb(0.08, 0.16, 0.25),
        alpha_mode: AlphaMode::Blend,
        perceptual_roughness: 0.8,
        ..default()
    }
}

/// Distance from the camera at which an avatar switches to its far model
/// (`lod1`: bike and seated rider in a few meshes), m. Beyond it the
/// avatar is not posed either (only its wheels' and cranks' angles go on).
pub const LOD_DISTANCE_M: f32 = 40.0;
/// Half the width of the cross-fade between the two models (m).
pub const LOD_FADE_M: f32 = 4.0;

/// The near model's visibility range (up to [`LOD_DISTANCE_M`];
/// [`crate::lod::RIDER`], the table of every kind's switch).
pub fn near_range() -> VisibilityRange {
    crate::lod::RIDER.near_range()
}

/// The far model's visibility range (from [`LOD_DISTANCE_M`] on).
pub fn far_range() -> VisibilityRange {
    crate::lod::RIDER.far_range(None)
}

/// The usage of the avatars' meshes: in the browser they live on the GPU
/// alone (`RENDER_WORLD`: no copy stays in the wasm heap, which never
/// shrinks – the iPhone's memory, spec 14 Phase 10, 10G *Other riders'
/// memory*); the desktop keeps the main world's copy as before.
pub(crate) fn part_usage() -> RenderAssetUsages {
    if cfg!(target_arch = "wasm32") {
        RenderAssetUsages::RENDER_WORLD
    } else {
        RenderAssetUsages::default()
    }
}

/// One primitive of a model on the GPU, shared by every avatar that shows
/// it, with its material index and its bounds (computed once: a mesh kept
/// only in the render world has no positions left for the next avatar's
/// bounds).
#[derive(Debug, Clone)]
pub(crate) struct Part {
    pub(crate) mesh: Handle<Mesh>,
    pub(crate) material: usize,
    pub(crate) aabb: Option<Aabb>,
}

/// Uploads `m` as a shared [`Part`] ([`part_usage`]).
pub(crate) fn upload_part(mut m: Mesh, material: usize, meshes: &mut Assets<Mesh>) -> Part {
    let aabb = m.get_aabb();
    m.asset_usage = part_usage();
    Part {
        mesh: meshes.add(m),
        material,
        aabb,
    }
}

/// Spawned with a [`Part`]: its mesh, its bounds (never recomputed).
pub(crate) fn part_bundle(p: &Part) -> impl Bundle {
    (
        Mesh3d(p.mesh.clone()),
        p.aabb.unwrap_or_default(),
        bevy::camera::visibility::NoAutoAabb,
    )
}

/// Whether a library's handle is held by anything but the library itself
/// (an avatar's mesh entity, a lens): else it can go.
pub(crate) fn in_use<A: Asset>(h: &Handle<A>) -> bool {
    match h {
        Handle::Strong(a) => std::sync::Arc::strong_count(a) > 1,
        _ => true,
    }
}

/// A model's parts per node (empty: the node is not shown or has none).
type NodeParts = Vec<Vec<Part>>;

/// Node `i` of `model` uploaded: near nodes with their rest coordinates
/// for the gear shader (spec 14 Phase 8 T6; `rider`: the rider model's
/// rest pose and body regions), the far LOD with positions and normals
/// only.
fn node_parts(model: &Model, i: usize, rider: bool, meshes: &mut Assets<Mesh>) -> Vec<Part> {
    node_parts_of(model, i, &model.nodes[i].primitives, rider, meshes)
}

/// [`node_parts`] with node `i`'s primitives `prims` (a figure's moved
/// torso and pelvis meshes on the rider model's node, 4S F2).
fn node_parts_of(
    model: &Model,
    i: usize,
    prims: &[ocw_assets::model::Primitive],
    rider: bool,
    meshes: &mut Assets<Mesh>,
) -> Vec<Part> {
    let far = model.node(bike_nodes::LOD1);
    let is_far = far.is_some_and(|f| model.is_below(i, f));
    let (rest, region) = gear::rest_frame(model, i, rider);
    prims
        .iter()
        .map(|p| {
            let m = if is_far {
                plain_mesh(p)
            } else {
                gear::gear_mesh(p, rest, region)
            };
            upload_part(m, p.material, meshes)
        })
        .collect()
}

/// A mesh with positions and normals only (the far LOD).
fn plain_mesh(p: &ocw_assets::model::Primitive) -> Mesh {
    let mut m = Mesh::new(
        PrimitiveTopology::TriangleList,
        RenderAssetUsages::default(),
    );
    m.insert_attribute(Mesh::ATTRIBUTE_POSITION, p.positions.clone());
    m.insert_attribute(Mesh::ATTRIBUTE_NORMAL, p.normals.clone());
    m.insert_indices(crate::package::indices(
        p.indices.clone(),
        p.positions.len(),
    ));
    m
}

/// The material assets an avatar is made with.
struct Mats<'a> {
    standard: &'a mut Assets<StandardMaterial>,
    gear: &'a mut Assets<GearMaterial>,
}

/// A part's material: the gear shader up close, a plain one far away and
/// for the ghost.
#[derive(Debug, Clone, PartialEq)]
pub enum PartMaterial {
    Gear(Handle<GearMaterial>),
    Plain(Handle<StandardMaterial>),
}

/// A fitted bike's key: the profile, the part variants and the rider's
/// figure (the far rider in its `lod1`, 4S F2).
type FittedKey = (ProfileId, Vec<String>, ocw_assets::figure::Figure);

/// What a set of uploaded nodes belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ModelKey {
    /// The rider model of a figure (4S F2).
    Rider(ocw_assets::figure::Figure),
    /// A face shape's nodes baked at a step of its slider (4S F3, N8).
    Face(u8, u8),
    /// A profile's shipped bike.
    Bike(ProfileId),
    /// A bike with fitted parts (4G) or the far rider of a figure.
    Fitted(FittedKey),
    /// A bike's close level (the realism plan's bikes, BK1): the shipped
    /// bike's (no variants) or a fitted one's.
    Close(ProfileId, Vec<String>),
}

/// The models' meshes on the GPU, their rigs, and the materials by slot
/// and colour (riders in the same colours share them). Every avatar
/// shares them: a node is uploaded when the first avatar shows it (not
/// the rider model's every hair, kit and helmet variant up front), and
/// what no avatar shows any more is let go ([`Library::prune`]) – the
/// iPhone's memory with 45 riders joining at once (spec 14 Phase 10, 10G
/// *Other riders' memory*).
struct Library {
    uploaded: HashMap<ModelKey, Vec<Option<Vec<Part>>>>,
    rider_rig: RiderRig,
    bike_rigs: Vec<BikeRig>,
    /// Bikes with fitted parts (the others' and the own, spec §14 Phase 4,
    /// 4G), built once per profile, variant set and figure (the far rider
    /// in the bike's `lod1` has the figure's outline and chest, 4S F2);
    /// kept while an avatar holds it ([`AvatarModel`]).
    fitted: HashMap<FittedKey, std::sync::Arc<Model>>,
    /// The close levels of bikes with fitted parts, built when the first
    /// such bike is shown close; kept while an avatar holds one
    /// ([`CloseParts`]).
    close: HashMap<CloseKey, std::sync::Arc<Model>>,
    /// The close level being made ready beside the ride, one at a time
    /// ([`CloseBuild`]).
    close_build: Option<CloseBuild>,
    /// The stock bikes whose close level has been read from its file.
    close_read: Vec<ProfileId>,
    /// Far materials by slot and colour; gear materials by surface.
    materials: HashMap<(&'static str, [u8; 4]), Handle<StandardMaterial>>,
    gear: HashMap<Vec<u32>, Handle<GearMaterial>>,
    /// Near parts without a shader of their own, by surface.
    plain_near: HashMap<Vec<u32>, Handle<StandardMaterial>>,
    ghost: Option<Handle<StandardMaterial>>,
    /// The status signs' meshes and materials (spec 2.6).
    signs: crate::status_signs::SignAssets,
    /// An avatar went: let its assets go on the next run.
    prune_due: bool,
    /// Runs since the last prune (a periodic one catches avatars others
    /// despawned, e.g. the ragdoll's).
    since_prune: u32,
}

/// Every how many runs the library prunes anyway.
const PRUNE_EVERY: u32 = 600;
/// … and after an avatar went, at the soonest (runs; not every frame
/// while riders come and go).
const PRUNE_DUE_AFTER: u32 = 30;

impl Library {
    fn new() -> Self {
        let rider_rig = ocw_assets::shipped::rider_rig();
        let bike_rigs: Vec<BikeRig> = ProfileId::ALL
            .iter()
            .map(|p| ocw_assets::shipped::bike_rig(*p))
            .collect();
        Self {
            uploaded: HashMap::new(),
            rider_rig,
            bike_rigs,
            fitted: HashMap::new(),
            close: HashMap::new(),
            close_build: None,
            close_read: Vec::new(),
            materials: HashMap::new(),
            gear: HashMap::new(),
            plain_near: HashMap::new(),
            ghost: None,
            signs: Default::default(),
            prune_due: false,
            since_prune: 0,
        }
    }

    /// Lets go of every mesh, material and fitted model no avatar uses
    /// any more (Bevy frees an asset with its last handle).
    fn prune(&mut self) {
        for list in self.uploaded.values_mut() {
            for slot in list.iter_mut() {
                if slot
                    .as_ref()
                    .is_some_and(|ps| !ps.iter().any(|p| in_use(&p.mesh)))
                {
                    *slot = None;
                }
            }
        }
        self.uploaded
            .retain(|_, l| l.iter().any(|s| s.as_ref().is_some_and(|p| !p.is_empty())));
        self.fitted
            .retain(|_, m| std::sync::Arc::strong_count(m) > 1);
        self.close
            .retain(|_, m| std::sync::Arc::strong_count(m) > 1);
        self.materials.retain(|_, h| in_use(h));
        self.gear.retain(|_, h| in_use(h));
        self.plain_near.retain(|_, h| in_use(h));
        self.signs.prune();
        self.prune_due = false;
        self.since_prune = 0;
    }

    /// The parts of `model` (`key`) for the nodes `wanted` (others empty),
    /// uploaded where no avatar had shown them yet.
    fn parts(
        &mut self,
        key: ModelKey,
        model: &Model,
        rider: bool,
        wanted: impl Fn(usize) -> bool,
        meshes: &mut Assets<Mesh>,
    ) -> NodeParts {
        let list = self
            .uploaded
            .entry(key)
            .or_insert_with(|| vec![None; model.nodes.len()]);
        (0..model.nodes.len())
            .map(|i| {
                if !wanted(i) {
                    return Vec::new();
                }
                list[i]
                    .get_or_insert_with(|| node_parts(model, i, rider, meshes))
                    .clone()
            })
            .collect()
    }

    /// The material of a part in paint slot `slot` on node `node` (model
    /// colour `model_color`, linear RGBA) for a rider in `colours`: the
    /// gear shader near, a plain material on the far LOD and the ghost.
    #[allow(clippy::too_many_arguments)]
    fn material(
        &mut self,
        mats: &mut Mats,
        slot: &str,
        node: &str,
        model_color: [f32; 4],
        colours: &AvatarColours,
        ghost: bool,
        far: bool,
    ) -> PartMaterial {
        if ghost {
            return PartMaterial::Plain(
                self.ghost
                    .get_or_insert_with(|| mats.standard.add(ghost_material()))
                    .clone(),
            );
        }
        let surface = gear::surface(slot, node, model_color, colours);
        if far || gear::off() {
            let s = slots::get(slot).unwrap_or(&slots::ALL[0]);
            let m = surface.far_material(colours, slot);
            return PartMaterial::Plain(
                self.materials
                    .entry((s.name, m.base_color.to_srgba().to_u8_array()))
                    .or_insert_with(|| mats.standard.add(m))
                    .clone(),
            );
        }
        // Keep plain parts that do not overlap a layer of gear on the
        // standard material. They batch across riders.
        if !surface.needs_shader() {
            return PartMaterial::Plain(
                self.plain_near
                    .entry(surface.key(false))
                    .or_insert_with(|| mats.standard.add(surface.plain_material()))
                    .clone(),
            );
        }
        PartMaterial::Gear(
            self.gear
                .entry(surface.key(false))
                .or_insert_with(|| mats.gear.add(surface.material(false)))
                .clone(),
        )
    }
}

/// The meshes of a face shape's nodes baked at one place of its slider
/// (4S F3): (node, its meshes) for every node with a morph target.
pub(crate) type FaceMeshes = Vec<(usize, Vec<(Handle<Mesh>, usize)>)>;

/// The female-to-male weight of face shape `face` at slider step
/// `slider` (0: the male end, the meshes as shipped).
fn face_weight(face: u8, slider: u8) -> (f32, u8) {
    let c = ocw_core::Character {
        face,
        face_slider: slider,
        ..Default::default()
    };
    (c.face_female(), c.validated().face)
}

/// Face shape `face`'s nodes of the rider `model` (every node with a
/// morph target: the face, its lips, lids, lines, jaw, eyeliner and its
/// facial hair) baked at slider step `slider` (4S F3, N8) and uploaded:
/// rest frames and regions as [`node_parts`] gives them, so they replace
/// those nodes' meshes one for one. Empty at the male end (the meshes as
/// shipped).
pub(crate) fn bake_face(
    model: &Model,
    face: u8,
    slider: u8,
    meshes: &mut Assets<Mesh>,
) -> FaceMeshes {
    let (w, shape) = face_weight(face, slider);
    if w == 0.0 {
        return Vec::new();
    }
    ocw_assets::faces::morph_nodes(model, shape)
        .into_iter()
        .map(|i| {
            let list = bake_node(model, i, w)
                .into_iter()
                .map(|(m, mat)| (meshes.add(m), mat))
                .collect();
            (i, list)
        })
        .collect()
}

/// Node `i` of the rider `model` with its morph target at weight `w`.
fn bake_node(model: &Model, i: usize, w: f32) -> Vec<(Mesh, usize)> {
    let (rest, region) = gear::rest_frame(model, i, true);
    model.nodes[i]
        .primitives
        .iter()
        .map(|p| (gear::gear_mesh(&p.morphed(&[w]), rest, region), p.material))
        .collect()
}

impl Library {
    /// The rider's parts for `look` and the nodes `wanted` (4S F2, F3):
    /// its figure's, with its face shape's nodes baked at its place of the
    /// female-to-male slider.
    fn look_parts(
        &mut self,
        look: Option<&RiderLook>,
        wanted: impl Fn(usize) -> bool,
        meshes: &mut Assets<Mesh>,
    ) -> NodeParts {
        let figure = look.map(ocw_assets::figure::Figure::of).unwrap_or_default();
        let rider = ocw_assets::shipped::rider_model();
        // Every figure shares the rider model's nodes it does not change
        // (hair, face, helmets, limbs: uploaded once for all figures);
        // only its torso and pelvis meshes are its own – no whole rider
        // model per figure on the heap or the GPU (10G *Other riders'
        // memory*, the iPhone in a room of 40 riders).
        let changed = ocw_assets::shipped::figure_nodes(figure);
        let own = |i: usize| changed.iter().any(|(n, _)| *n == i);
        let mut list = self.parts(
            ModelKey::Rider(ocw_assets::figure::Figure::default()),
            rider,
            true,
            |i| wanted(i) && !own(i),
            meshes,
        );
        if !changed.is_empty() {
            let shaped = self
                .uploaded
                .entry(ModelKey::Rider(figure))
                .or_insert_with(|| vec![None; rider.nodes.len()]);
            for (i, prims) in changed {
                if wanted(*i) {
                    list[*i] = shaped[*i]
                        .get_or_insert_with(|| node_parts_of(rider, *i, prims, true, meshes))
                        .clone();
                }
            }
        }
        let c = look.map(|l| l.character.validated()).unwrap_or_default();
        let (w, shape) = face_weight(c.face, c.face_slider);
        if w == 0.0 {
            return list;
        }
        let baked = self
            .uploaded
            .entry(ModelKey::Face(c.face, c.face_slider))
            .or_insert_with(|| vec![None; rider.nodes.len()]);
        for i in ocw_assets::faces::morph_nodes(rider, shape) {
            if !wanted(i) {
                continue;
            }
            list[i] = baked[i]
                .get_or_insert_with(|| {
                    bake_node(rider, i, w)
                        .into_iter()
                        .map(|(m, mat)| upload_part(m, mat, meshes))
                        .collect()
                })
                .clone();
        }
        list
    }

    /// The bike model of `profile` with the part `variants` and the far
    /// rider of `figure` (none and the plain figure: the shipped model,
    /// `None`) and its key.
    fn bike_model(
        &mut self,
        profile: ProfileId,
        variants: &[String],
        figure: ocw_assets::figure::Figure,
    ) -> (Option<std::sync::Arc<Model>>, ModelKey) {
        if variants.is_empty() && figure.is_plain() {
            return (None, ModelKey::Bike(profile));
        }
        let key = (profile, variants.to_vec(), figure);
        let m = self
            .fitted
            .entry(key.clone())
            .or_insert_with(|| {
                let low = ocw_assets::shipped::rider_low_model_for(figure);
                let ids: Vec<&str> = variants.iter().map(String::as_str).collect();
                std::sync::Arc::new(ocw_assets::bikes::build_with(
                    profile,
                    ocw_assets::shipped::rider_model(),
                    low,
                    &ids,
                ))
            })
            .clone();
        (Some(m), ModelKey::Fitted(key))
    }
}

/// A fitted bike model an avatar is built from (kept while it is shown).
#[derive(Component)]
struct AvatarModel(#[allow(dead_code)] std::sync::Arc<Model>);

/// The riders' library of meshes and materials ([`Library`]; made with
/// the first avatar).
#[derive(Resource, Default)]
pub(crate) struct RiderLibrary(Option<Library>);

/// A bike's close level as the library has it.
enum CloseModel {
    /// The shipped file's ([`ocw_assets::shipped::bike_close`]).
    Stock(&'static Model),
    /// A fitted bike's, built for it.
    Fitted(std::sync::Arc<Model>),
}

impl CloseModel {
    fn get(&self) -> &Model {
        match self {
            CloseModel::Stock(m) => m,
            CloseModel::Fitted(m) => m,
        }
    }
}

/// Which bike a close level is of: its profile and part variants.
type CloseKey = (ProfileId, Vec<String>);

/// How much of a frame a close level may take where there is one thread
/// for everything (a browser).
const CLOSE_BUILD_PER_FRAME: std::time::Duration = std::time::Duration::from_millis(3);

/// A bike's close level while it is made ready – a fitted bike's built
/// (100 ms and more for the first one on a frame), a stock one's read from
/// its file: on a background thread, in a browser a few milliseconds a
/// frame. No frame waits for it; the bike shows its group level until then.
struct CloseBuild {
    key: CloseKey,
    work: CloseWork,
}

enum CloseWork {
    Thread(bevy::tasks::Task<Option<CloseModel>>),
    /// (A cell: the steps are taken by one thread, the library is shared.)
    Steps(bevy::platform::cell::SyncCell<ocw_assets::steps::Steps<Option<CloseModel>>>),
}

impl CloseBuild {
    /// `in_steps`: on this thread, a few steps a [`CloseBuild::poll`].
    fn start(key: CloseKey, in_steps: bool) -> Self {
        let (profile, variants) = key.clone();
        let build = async move {
            if variants.is_empty() {
                return ocw_assets::shipped::bike_close(profile).map(CloseModel::Stock);
            }
            let ids: Vec<&str> = variants.iter().map(String::as_str).collect();
            let rider = ocw_assets::shipped::rider_model();
            let m = ocw_assets::bikes::build_close_in_steps(profile, rider, &ids).await;
            m.has_close_level()
                .then(|| CloseModel::Fitted(std::sync::Arc::new(m)))
        };
        let work = if in_steps {
            let steps = ocw_assets::steps::Steps::new(build);
            CloseWork::Steps(bevy::platform::cell::SyncCell::new(steps))
        } else {
            CloseWork::Thread(bevy::tasks::AsyncComputeTaskPool::get().spawn(build))
        };
        Self { key, work }
    }

    /// The close level once it is there (`Some(None)`: the bike has none).
    fn poll(&mut self) -> Option<Option<CloseModel>> {
        match &mut self.work {
            CloseWork::Thread(t) => bevy::tasks::futures::check_ready(t),
            CloseWork::Steps(s) => {
                let s = s.get();
                let start = bevy::platform::time::Instant::now();
                loop {
                    if let Some(m) = s.step() {
                        return Some(m);
                    }
                    if start.elapsed() >= CLOSE_BUILD_PER_FRAME {
                        return None;
                    }
                }
            }
        }
    }
}

/// What the library has of a bike's close level.
enum CloseState {
    Ready(CloseModel, ModelKey),
    /// Being made ready, or waiting for its turn: asked for again in the
    /// next frame.
    Building,
    /// The bike has none.
    None,
}

impl Library {
    /// The close level of the bike of `profile` with the part `variants`
    /// (none: the shipped file's); the first such bike shown close starts
    /// its [`CloseBuild`].
    fn close_model(&mut self, profile: ProfileId, variants: &[String]) -> CloseState {
        let key = (profile, variants.to_vec());
        let model_key = ModelKey::Close(profile, key.1.clone());
        if let Some(m) = self.close.get(&key) {
            return CloseState::Ready(CloseModel::Fitted(m.clone()), model_key);
        }
        if variants.is_empty() && self.close_read.contains(&profile) {
            return match ocw_assets::shipped::bike_close(profile) {
                Some(m) => CloseState::Ready(CloseModel::Stock(m), model_key),
                None => CloseState::None,
            };
        }
        let build = self
            .close_build
            .get_or_insert_with(|| CloseBuild::start(key.clone(), cfg!(target_arch = "wasm32")));
        if build.key != key {
            return CloseState::Building;
        }
        let Some(done) = build.poll() else {
            return CloseState::Building;
        };
        self.close_build = None;
        match done {
            None => CloseState::None,
            Some(CloseModel::Stock(m)) => {
                self.close_read.push(profile);
                CloseState::Ready(CloseModel::Stock(m), model_key)
            }
            Some(CloseModel::Fitted(m)) => {
                self.close.insert(key, m.clone());
                CloseState::Ready(CloseModel::Fitted(m), model_key)
            }
        }
    }

    /// Lets go of a finished or half-made close level whose bike does not
    /// want it any more (`wanted`: those that do), so that the next one
    /// gets its turn.
    fn drop_unwanted_build(&mut self, wanted: impl Fn(&CloseKey) -> bool) {
        if self.close_build.as_ref().is_some_and(|b| !wanted(&b.key)) {
            self.close_build = None;
        }
    }
}

/// A mesh of a bike's close level ([`crate::bike_level`]).
#[derive(Component, Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClosePart;

/// A full avatar's bike and its levels of detail ([`crate::bike_level`]):
/// what its close level is built from, and how far it shows now.
#[derive(Component)]
pub struct BikeLevels {
    profile: ProfileId,
    variants: Vec<String>,
    colours: AvatarColours,
    /// The bike's rig nodes (the near model's) by name.
    nodes: Vec<(String, Entity)>,
    /// Nearer than this the close level shows (m; 0: the group level
    /// alone).
    limit: f32,
    close: Option<CloseParts>,
    /// The bike has no close level: not asked for again.
    none: bool,
}

impl BikeLevels {
    /// Nearer than this the bike shows its close level (m; 0: never).
    pub fn limit(&self) -> f32 {
        self.limit
    }
}

/// A bike's close level while it is shown.
struct CloseParts {
    /// The `close_<node>` nodes (their meshes below them).
    nodes: Vec<Entity>,
    parts: Vec<Entity>,
    /// The group meshes they replace.
    group: Vec<Entity>,
    /// The limit's step and which level casts the shadow, as applied.
    applied: Option<(u16, bool)>,
    /// A fitted bike's close model (kept while it is shown).
    _model: Option<std::sync::Arc<Model>>,
}

/// How many bikes show their close level now (`riders.bike_level`).
pub(crate) fn close_bikes_shown(world: &mut World) -> usize {
    let mut q = world.query::<&BikeLevels>();
    q.iter(world).filter(|l| l.limit > 0.0).count()
}

/// Spawns the close level of `levels`' bike under its rig nodes: every
/// `close_<node>` of the close model with its meshes (the gear shader's
/// materials of the rig node, as the group meshes have them), and finds
/// the group meshes they replace. `None`: there was nothing to spawn.
#[allow(clippy::too_many_arguments)]
fn spawn_close(
    commands: &mut Commands,
    lib: &mut Library,
    (close, key): (CloseModel, ModelKey),
    meshes: &mut Assets<Mesh>,
    mats: &mut Mats,
    levels: &BikeLevels,
    children: &Query<&Children>,
    group_parts: &Query<&LodPart, With<Mesh3d>>,
) -> Option<CloseParts> {
    use ocw_assets::model::{is_close_level, rig_name};
    let model = close.get();
    let list = lib.parts(
        key,
        model,
        false,
        |i| is_close_level(&model.nodes[i].name),
        meshes,
    );
    let mut out = CloseParts {
        nodes: Vec::new(),
        parts: Vec::new(),
        group: Vec::new(),
        applied: None,
        _model: match &close {
            CloseModel::Fitted(m) => Some(m.clone()),
            CloseModel::Stock(_) => None,
        },
    };
    for (i, node) in model.nodes.iter().enumerate() {
        if !is_close_level(&node.name) || list[i].is_empty() {
            continue;
        }
        let rig = rig_name(&node.name);
        let Some((_, at)) = levels.nodes.iter().find(|(n, _)| n == rig) else {
            continue;
        };
        let e = commands
            .spawn((
                Transform {
                    translation: node.translation,
                    rotation: node.rotation,
                    scale: node.scale,
                },
                Visibility::Inherited,
                ChildOf(*at),
                Name::new(node.name.clone()),
            ))
            .id();
        out.nodes.push(e);
        for p in &list[i] {
            let m = &model.materials[p.material];
            // The group level casts until the close one is shown.
            let mut part = commands.spawn((
                part_bundle(p),
                Transform::IDENTITY,
                ClosePart,
                bevy::light::NotShadowCaster,
                ChildOf(e),
            ));
            // The rig node's materials (the saddle's leather, …).
            match lib.material(mats, &m.name, rig, m.color, &levels.colours, false, false) {
                PartMaterial::Gear(h) => part.insert(MeshMaterial3d(h)),
                PartMaterial::Plain(h) => part.insert(MeshMaterial3d(h)),
            };
            out.parts.push(part.id());
        }
        if let Ok(kids) = children.get(*at) {
            out.group.extend(
                kids.iter()
                    .filter(|k| group_parts.get(*k).is_ok_and(|l| !l.far)),
            );
        }
    }
    (!out.parts.is_empty()).then_some(out)
}

/// What decides the bikes' close level besides the camera.
type LevelRules<'w> = (
    Option<Res<'w, BikeLevelMode>>,
    Option<Res<'w, crate::bike_level::CloseBikeCap>>,
    Option<Res<'w, crate::quality::RenderQuality>>,
    Option<Res<'w, crate::webgl::OnWebGl>>,
    Option<Res<'w, RiderBudget>>,
);

/// Shows the close level on the nearest bikes ([`crate::bike_level`]:
/// which, how the two levels cross-fade, which one casts the shadow). A
/// bike's close level is spawned when it is first wanted and goes when
/// its fade has ended; without a camera (headless runs) no bike has one.
#[allow(clippy::too_many_arguments)]
fn bike_levels(
    mut commands: Commands,
    time: Res<Time>,
    (mode, cap, quality, gl, budget): LevelRules,
    cameras: Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    mut avatars: Query<(&Avatar, &GlobalTransform, &mut BikeLevels)>,
    children: Query<&Children>,
    group_parts: Query<&LodPart, With<Mesh3d>>,
    mut library: ResMut<RiderLibrary>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut gear_materials: ResMut<Assets<GearMaterial>>,
) {
    use crate::bike_level::{self, Candidate};
    let Some(eye) = cameras.iter().next().map(GlobalTransform::translation) else {
        return;
    };
    let Some(lib) = library.0.as_mut() else {
        return;
    };
    let mode = mode.map(|m| *m).unwrap_or_default();
    let preset = quality.map(|q| q.0).unwrap_or_default();
    let cap = cap.and_then(|c| c.0).unwrap_or_else(|| {
        bike_level::cap(
            &preset,
            gl.is_some_and(|g| g.0),
            budget.is_some_and(|b| b.full.is_some()),
        )
    });
    let full = bike_level::full_limit(mode);
    let dt = time.delta_secs();
    let bikes: Vec<Candidate> = avatars
        .iter()
        .map(|(a, at, l)| Candidate {
            distance: eye.distance(at.translation()),
            own: a.is_local,
            has: l.limit > 0.0,
        })
        .collect();
    let wanted = bike_level::wanted(&bikes, cap, mode);
    let mut mats = Mats {
        standard: &mut materials,
        gear: &mut gear_materials,
    };
    let mut waiting: Vec<CloseKey> = Vec::new();
    for ((_, _, mut levels), (bike, wanted)) in avatars.iter_mut().zip(bikes.iter().zip(wanted)) {
        let wanted = wanted && !levels.none;
        let limit = bike_level::step_limit(levels.limit, wanted, bike.distance, full, dt);
        let step = bike_level::quantised(limit);
        if step == 0 {
            // The fade has ended: the group level alone again.
            if let Some(close) = levels.close.take() {
                for e in close.nodes {
                    commands.entity(e).despawn();
                }
                for e in close.group {
                    commands
                        .entity(e)
                        .insert(near_range())
                        .remove::<bevy::light::NotShadowCaster>();
                }
                lib.prune_due = true;
            }
            if levels.limit != 0.0 {
                levels.limit = 0.0;
            }
            continue;
        }
        if levels.close.is_none() {
            let model = match lib.close_model(levels.profile, &levels.variants) {
                CloseState::Ready(m, key) => (m, key),
                // Its group level goes on; the fade starts when it is there.
                CloseState::Building => {
                    waiting.push((levels.profile, levels.variants.clone()));
                    continue;
                }
                CloseState::None => {
                    levels.none = true;
                    continue;
                }
            };
            let built = spawn_close(
                &mut commands,
                lib,
                model,
                &mut meshes,
                &mut mats,
                &levels,
                &children,
                &group_parts,
            );
            if built.is_none() {
                levels.none = true;
                continue;
            }
            levels.close = built;
        }
        levels.limit = limit;
        let casts = bike_level::shadow_from_close(limit, bike.distance);
        let Some(close) = levels.close.as_mut() else {
            continue;
        };
        if close.applied == Some((step, casts)) {
            continue;
        }
        let ranged = close.applied.map(|a| a.0) != Some(step);
        let cast = close.applied.map(|a| a.1) != Some(casts);
        for (list, is_close) in [(&close.parts, true), (&close.group, false)] {
            for e in list {
                let mut part = commands.entity(*e);
                if ranged {
                    part.insert(if is_close {
                        bike_level::close_range(step)
                    } else {
                        bike_level::group_range(step)
                    });
                }
                if cast {
                    if casts == is_close {
                        part.remove::<bevy::light::NotShadowCaster>();
                    } else {
                        part.insert(bevy::light::NotShadowCaster);
                    }
                }
            }
        }
        close.applied = Some((step, casts));
    }
    lib.drop_unwanted_build(|key| waiting.contains(key));
}

/// `riders.bike_level far`: every avatar shows its far model at any
/// distance (the near models' ranges closed, the far ones' opened), and
/// its own ranges again afterwards.
fn force_far_level(
    mode: Option<Res<BikeLevelMode>>,
    mut was: Local<bool>,
    mut parts: Query<(&LodPart, &mut VisibilityRange)>,
    mut levels: Query<&mut BikeLevels>,
) {
    let far = mode.as_deref() == Some(&BikeLevelMode::Far);
    if !far && !*was {
        return;
    }
    let (near, beyond) = if far {
        (
            VisibilityRange {
                start_margin: 0.0..0.0,
                end_margin: 0.0..0.0,
                use_aabb: false,
            },
            VisibilityRange {
                start_margin: 0.0..0.0,
                end_margin: 1.0e7..1.0e7,
                use_aabb: false,
            },
        )
    } else {
        (near_range(), far_range())
    };
    for (part, mut range) in &mut parts {
        let want = if part.far { &beyond } else { &near };
        if *range != *want {
            *range = want.clone();
        }
    }
    if !far {
        // The close levels' ranges are applied afresh.
        for mut l in &mut levels {
            if let Some(c) = l.close.as_mut() {
                c.applied = None;
            }
        }
    }
    *was = far;
}

fn profile_index(p: ProfileId) -> usize {
    ProfileId::ALL.iter().position(|q| *q == p).unwrap_or(0)
}

/// The entities an avatar's pose is written to, and its animation state.
#[derive(Component)]
pub struct AvatarRig {
    /// Rocks the bike and rider (bike roll about the ground contact line).
    sway: Entity,
    wheels: [Entity; 2],
    pelvis: Entity,
    /// In the order of [`ocw_assets::pose::Pose::rotations`].
    posed: Vec<Entity>,
    bike: BikeRig,
    /// The rider's rig at the body height, and that scale (spec 4C).
    rider: RiderRig,
    scale: f32,
    fit: Fit,
    /// The riding state, the pose weights and the cranks (spec §2.6).
    animator: Animator,
    wheel_angle: f32,
    bias: f64,
    /// The phone in the hand from the last pose (spec §2.6; `None`: in the
    /// pocket, or not posed far away).
    phone: Option<(Vec3, Quat)>,
    /// The hands' shape nodes (shape, side, entity) and the shapes shown.
    hand_nodes: Vec<(HandShape, usize, Entity)>,
    hands_shown: [HandShape; 2],
    /// The near model's lower lip and the mouth's pulses while the rider
    /// is heard speaking (spec 14 Phase 4 Q24).
    lower_lip: Option<Entity>,
    mouth: ocw_assets::mouth::MouthAnim,
    /// The near model's blink lids (spec 14 Phase 4 Q33 (b)), the
    /// rider's blink seed and how far they are closed now.
    lids: Vec<Entity>,
    blink_seed: u32,
    lids_closed: f32,
    /// The swinging ponytails and braids of the hair shown (4S F4): per
    /// lock its joints' entities, its reach and its spring; empty for the
    /// ghost and the styles without a free lock.
    locks: Vec<HairLock>,
}

/// One swinging lock of an avatar's hair (4S F4).
struct HairLock {
    joints: Vec<Entity>,
    reach: f32,
    swing: ocw_assets::hair_swing::Swing,
    /// Whether the joints are turned now (a still lock is not written).
    moving: bool,
}

impl AvatarRig {
    /// The riding state shown (tests, HUD).
    pub fn riding(&self) -> Riding {
        self.animator.state()
    }

    pub fn params(&self) -> PoseParams {
        self.animator.params
    }

    /// The saddle's top above the ground (m): where the bike's saddle sits
    /// for this rider's body height (spec 4C; WebXR's floor, 14I Q8).
    pub fn saddle_height(&self) -> f32 {
        self.bike.saddle.y
    }

    /// The rider's eyes in the avatar's frame (ground y = 0, −Z ahead),
    /// seated (`stand` 0) or out of the saddle (1), without the pedalling's
    /// sway (14I Q8: the VR eye point).
    pub fn eye_point(&self, stand: f32) -> Vec3 {
        ocw_assets::pose::eye_point_on(&self.rider, &self.bike, &self.fit, stand)
    }

    /// The bike's anchors (the damage marks sit on them, spec §14 Phase
    /// 12E).
    pub fn bike_rig(&self) -> &BikeRig {
        &self.bike
    }

    /// The entity that rocks bike and rider (the marks' parent).
    pub fn sway_entity(&self) -> Entity {
        self.sway
    }

    /// How far the lips are open (0 … 1; tests, Q24).
    pub fn mouth_open(&self) -> f32 {
        self.mouth.open()
    }

    /// The swinging locks' whole turns (back, side; rad) now (tests; 4S
    /// F4): empty without a free lock.
    pub fn hair_swing(&self) -> Vec<Vec2> {
        self.locks
            .iter()
            .map(|l| l.swing.total() * l.reach)
            .collect()
    }
}

/// The swinging locks of the hair pieces shown in `model` (4S F4): the
/// nodes not skipped (`rider_e` holds a placeholder for those).
fn hair_locks(model: &Model, rider_e: &[Entity], seed: u32) -> Vec<HairLock> {
    let mut out = Vec::new();
    for (i, n) in model.nodes.iter().enumerate() {
        if !n.name.starts_with("hair_") || rider_e[i] == Entity::PLACEHOLDER {
            continue;
        }
        for chain in ocw_assets::rider::swing_chains(model, &n.name) {
            let joints: Vec<Entity> = chain.iter().map(|j| rider_e[*j]).collect();
            if joints.contains(&Entity::PLACEHOLDER) {
                continue;
            }
            out.push(HairLock {
                joints,
                reach: ocw_assets::hair::swing_reach(&n.name),
                swing: ocw_assets::hair_swing::Swing::new(
                    seed.wrapping_mul(31).wrapping_add(out.len() as u32),
                ),
                moving: false,
            });
        }
    }
    out
}

/// A lamp's lens on a bike (the near model's `light_front` /
/// `light_rear` parts: every bike's default lamps or the fitted light
/// set's, spec §14 Phase 9 Q3): it glows while the lights are on
/// ([`crate::sky`]), else keeps `off`.
#[derive(Component, Debug, Clone)]
pub struct BikeLens {
    /// The avatar it belongs to.
    pub avatar: Entity,
    pub rear: bool,
    /// Its material while the lights are off.
    pub off: Handle<StandardMaterial>,
}

/// Where the lamps are on an avatar's bike (spec §14 Phase 9 Q3): the
/// node entity that carries each lens and the lens's centre in that
/// node's frame. Every bike model has lamps (its default ones or the
/// light set); a model without lenses (and the ghost) has none.
#[derive(Component, Debug, Clone, Copy, PartialEq)]
pub struct LampAnchors {
    pub front: Option<(Entity, Vec3)>,
    pub rear: Option<(Entity, Vec3)>,
}

/// The lenses of a bike model's near parts: (node index, centre in the
/// node's frame, rear) for every `light_front` / `light_rear` part.
pub fn lamp_lenses(model: &Model) -> Vec<(usize, Vec3, bool)> {
    let far = model.node(bike_nodes::LOD1);
    let mut out = Vec::new();
    for (i, node) in model.nodes.iter().enumerate() {
        if far.is_some_and(|f| model.is_below(i, f)) {
            continue;
        }
        for p in &node.primitives {
            let rear = match model.materials[p.material].name.as_str() {
                "light_front" => false,
                "light_rear" => true,
                _ => continue,
            };
            if p.positions.is_empty() {
                continue;
            }
            let sum: Vec3 = p.positions.iter().map(|v| Vec3::from(*v)).sum();
            out.push((i, sum / p.positions.len() as f32, rear));
        }
    }
    out
}

/// Spawns `model`'s nodes (but not the subtrees of `skip`) under `parent`;
/// returns the entity of every node (PLACEHOLDER for skipped ones). The
/// near lamp lenses are marked [`BikeLens`] of `owner`.
#[allow(clippy::too_many_arguments)]
fn spawn_model(
    commands: &mut Commands,
    parent: Entity,
    model: &Model,
    meshes: &NodeParts,
    skip: &[usize],
    hidden: &[usize],
    far: Option<usize>,
    body: Option<&ocw_core::Character>,
    owner: Option<Entity>,
    mut material: impl FnMut(&str, &str, [f32; 4], bool) -> PartMaterial,
) -> Vec<Entity> {
    let mut out = vec![Entity::PLACEHOLDER; model.nodes.len()];
    for (i, node) in model.nodes.iter().enumerate() {
        if skip.iter().any(|&s| model.is_below(i, s)) {
            continue;
        }
        let up = node.parent.map_or(parent, |p| out[p]);
        let visibility = if hidden.contains(&i) {
            Visibility::Hidden
        } else {
            Visibility::Inherited
        };
        let e = commands
            .spawn((
                Transform {
                    translation: body.map_or(node.translation, |c| {
                        ocw_assets::rider::node_translation(model, i, c)
                    }),
                    rotation: node.rotation,
                    scale: node.scale,
                },
                visibility,
                ChildOf(up),
                // The ragdoll finds the segments by name (spec §14 Phase 12C).
                Name::new(node.name.clone()),
            ))
            .id();
        out[i] = e;
        let is_far = far.is_some_and(|f| model.is_below(i, f));
        let range = if is_far { far_range() } else { near_range() };
        // The body's girth (spec 4C, 4N: shape, base body, age; the rider
        // model only), about the torso's pivot or the limb's joint.
        let (girth, shift) = body.map_or((Vec3::ONE, Vec3::ZERO), |c| {
            ocw_assets::rider::girth_transform(model, i, c)
        });
        for p in &meshes[i] {
            let m = &model.materials[p.material];
            let mut part = commands.spawn((
                part_bundle(p),
                Transform::from_translation(shift).with_scale(girth),
                range.clone(),
                LodPart { far: is_far },
                ChildOf(e),
            ));
            match material(&m.name, &node.name, m.color, is_far) {
                PartMaterial::Gear(h) => {
                    if let Some(avatar) = owner
                        && gear::is_lens(&m.name, &node.name)
                    {
                        part.insert(crate::lens::GlassesLens {
                            avatar,
                            slot: m.name.clone(),
                            node: node.name.clone(),
                            model_color: m.color,
                        });
                    }
                    part.insert(MeshMaterial3d(h))
                }
                PartMaterial::Plain(h) => {
                    let rear = m.name == "light_rear";
                    if let Some(avatar) = owner
                        && !is_far
                        && (rear || m.name == "light_front")
                    {
                        part.insert(BikeLens {
                            avatar,
                            rear,
                            off: h.clone(),
                        });
                    }
                    part.insert(MeshMaterial3d(h))
                }
            };
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn spawn_avatar(
    commands: &mut Commands,
    lib: &mut Library,
    meshes: &mut Assets<Mesh>,
    materials: &mut Mats,
    id: RiderId,
    is_local: bool,
    built: AvatarLook,
    tier: AvatarTier,
    transform: Transform,
) -> Entity {
    let mut colours = avatar_colours(id, is_local, built.look.as_ref());
    colours.kit.name = built.name;
    colours.gloved_tips = ocw_assets::rider::hand::covers_fingertips(&built.kit);
    // Dark until `crate::lens` knows the light where the rider is.
    colours.self_tint = crate::lens::worn(&built.kit).then_some(gear::LensTint::Level(1.0));
    if tier == AvatarTier::Cheap {
        return spawn_cheap(
            commands, lib, meshes, materials, id, is_local, built, &colours, transform,
        );
    }
    let ghost = id == GHOST_ID;
    let b = profile_index(built.bike);
    // The fitted parts' variants (the stock bike: the shipped model).
    // The figure (4S F2): the near rider's meshes and the far rider in
    // the bike's `lod1`.
    let figure = built
        .look
        .as_ref()
        .map(ocw_assets::figure::Figure::of)
        .unwrap_or_default();
    let (fitted, bike_key) = lib.bike_model(built.bike, &built.variants, figure);
    let bike_model: &Model = fitted
        .as_deref()
        .unwrap_or_else(|| ocw_assets::shipped::bike_model(built.bike));
    let rider_model = ocw_assets::shipped::rider_model();
    let character = built.look.map(|l| l.character).unwrap_or_default();
    // The body height (spec 4C): the rider scaled, the saddle moved so the
    // legs fit – the bike file's sizing data (spec §14 Phase 15, Q7: the
    // frames are made for the 1.78 m rider and fitted to every size).
    let body = pose::BodyFit::sized(
        &lib.rider_rig.for_body(&character),
        &lib.bike_rigs[b],
        character.scale(),
        &ocw_assets::shipped::bike_sizing(built.bike),
    );
    let bike = body.bike;
    let root = commands
        .spawn((
            transform,
            Visibility::default(),
            Avatar { id, is_local },
            built.clone(),
            tier,
        ))
        .id();
    if let Some(m) = &fitted {
        commands.entity(root).insert(AvatarModel(m.clone()));
    }
    // Whose glasses mirror the sky and tint with the light (4C).
    if !ghost {
        commands
            .entity(root)
            .insert(crate::lens::LensColours(colours));
    }
    let sway = commands
        .spawn((Transform::default(), Visibility::default(), ChildOf(root)))
        .id();
    let far = bike_model.node(bike_nodes::LOD1);
    // The ghost needs no far model: it is never far from the local rider.
    let skip: Vec<usize> = if ghost {
        far.into_iter().collect()
    } else {
        Vec::new()
    };
    // Handles are cheap to clone; the copies free `lib` for the materials.
    // Only the nodes shown are uploaded.
    let bike_list = lib.parts(
        bike_key,
        bike_model,
        false,
        |i| !skip.iter().any(|&s| bike_model.is_below(i, s)),
        meshes,
    );
    let bike_nodes_e = spawn_model(
        commands,
        sway,
        bike_model,
        &bike_list,
        &skip,
        &[],
        far,
        None,
        (!ghost).then_some(root),
        |slot, node, c, is_far| lib.material(materials, slot, node, c, &colours, ghost, is_far),
    );
    // The bike's levels of detail: the close one comes when the bike is
    // among the nearest ([`bike_levels`]).
    if !ghost {
        commands.entity(root).insert(BikeLevels {
            profile: built.bike,
            variants: built.variants.clone(),
            colours,
            nodes: bike_model
                .nodes
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    bike_nodes_e[*i] != Entity::PLACEHOLDER
                        && !far.is_some_and(|f| bike_model.is_below(*i, f))
                })
                .map(|(i, n)| (n.name.clone(), bike_nodes_e[i]))
                .collect(),
            limit: 0.0,
            close: None,
            none: false,
        });
    }
    // The bike's lamps (spec §14 Phase 9 Q3: the default ones or the light
    // set): where the lenses are, for the glow far away and the local
    // rider's beam.
    let lenses = lamp_lenses(bike_model);
    if !ghost && !lenses.is_empty() {
        let at = |rear: bool| {
            lenses
                .iter()
                .find(|l| l.2 == rear)
                .map(|(i, c, _)| (bike_nodes_e[*i], *c))
        };
        commands.entity(root).insert(LampAnchors {
            front: at(false),
            rear: at(true),
        });
    }
    // The saddle (and its post) at the rider's height.
    if body.saddle_offset != 0.0
        && let Some(i) = bike_model.node(bike_nodes::SADDLE)
    {
        let to = bike_model.nodes[i].translation + body.bike.seat_dir() * body.saddle_offset;
        commands
            .entity(bike_nodes_e[i])
            .insert(Transform::from_translation(to));
    }
    // The look's optional nodes (spec 4C): the worn kit (no item: the base
    // kit), the kit pattern, hair, face and glasses.
    let skip_rider: Vec<usize> = hidden_rider_nodes(built.look.as_ref(), &built.kit)
        .into_iter()
        .filter_map(|n| rider_model.node(n))
        .collect();
    // The figure's meshes with the face at its place of the slider (4S F2,
    // F3), of the nodes the look shows.
    let rider_list = lib.look_parts(
        built.look.as_ref(),
        |i| !skip_rider.iter().any(|&s| rider_model.is_below(i, s)),
        meshes,
    );
    // One hand shape shown per hand (the pose picks it; spec §14 Phase 4,
    // 4N, the hands).
    let hand_hidden: Vec<usize> = ocw_assets::rider::hand::others(HandShape::Relaxed)
        .into_iter()
        .filter_map(|n| rider_model.node(n))
        .collect();
    let rider_e = spawn_model(
        commands,
        sway,
        rider_model,
        &rider_list,
        &skip_rider,
        &hand_hidden,
        None,
        Some(&character),
        (!ghost).then_some(root),
        |slot, node, c, is_far| lib.material(materials, slot, node, c, &colours, ghost, is_far),
    );
    // The body height: the whole rider scaled about the hips.
    if body.scale != 1.0
        && let Some(i) = rider_model.node("rider")
    {
        commands
            .entity(rider_e[i])
            .insert(Transform::from_scale(Vec3::splat(body.scale)));
    }
    let find = |name: &str| -> Entity {
        if let Some(i) = rider_model.node(name) {
            return rider_e[i];
        }
        bike_model
            .node(name)
            .map_or(Entity::PLACEHOLDER, |i| bike_nodes_e[i])
    };
    // The character editor's close-up looks at the local rider's head
    // (`camera.closeup face … --rider N` at another rider's, Q24 scenes).
    if !ghost {
        let head = find(nodes::HEAD);
        if head != Entity::PLACEHOLDER {
            commands.entity(head).insert(crate::camera::RiderHead {
                root,
                rider: id,
                local: is_local,
            });
        }
    }
    if is_local && !ghost {
        for side in 0..2 {
            let hand = find(nodes::HAND[side]);
            if hand != Entity::PLACEHOLDER {
                commands
                    .entity(hand)
                    .insert(crate::camera::RiderHand { root, side });
            }
        }
    }
    let posed = pose::pose(&body.rider, &bike, &body.fit, &PoseParams::default())
        .rotations()
        .iter()
        .map(|(name, _)| find(name))
        .collect();
    let rig = AvatarRig {
        sway,
        wheels: [find(bike_nodes::WHEEL_FRONT), find(bike_nodes::WHEEL_REAR)],
        pelvis: find(nodes::PELVIS),
        posed,
        bike,
        // The back pocket (spec §2.6: the phone's) sits on the jersey,
        // which is as wide and deep as the build's girth (x and z).
        rider: RiderRig {
            pocket: body.rider.pocket
                * rider_model.node(nodes::TORSO).map_or(Vec3::ONE, |t| {
                    ocw_assets::rider::girth(rider_model, t, &character)
                }),
            ..body.rider
        },
        scale: body.scale,
        fit: body.fit,
        animator: Animator::new(id.0),
        wheel_angle: 0.0,
        bias: anim::bias(id.0),
        phone: None,
        hand_nodes: rider_model
            .nodes
            .iter()
            .enumerate()
            .filter_map(|(i, n)| {
                let (shape, side) = ocw_assets::rider::hand::of_node(&n.name)?;
                (rider_e[i] != Entity::PLACEHOLDER).then_some((shape, side, rider_e[i]))
            })
            .collect(),
        hands_shown: [HandShape::Relaxed; 2],
        // The face shape's own lips and blink lids (4N Q35 (b), Q33 (b)).
        lower_lip: (!ghost)
            .then(|| find(ocw_assets::rider::face_nodes(character.validated().face).lip_lower))
            .filter(|e| *e != Entity::PLACEHOLDER),
        mouth: ocw_assets::mouth::MouthAnim::new(id.0),
        lids: if ghost {
            Vec::new()
        } else {
            ocw_assets::rider::face_nodes(character.validated().face)
                .lids
                .iter()
                .map(|n| find(n))
                .filter(|e| *e != Entity::PLACEHOLDER)
                .collect()
        },
        blink_seed: ocw_assets::blink::seed(id.0),
        lids_closed: 0.0,
        locks: if ghost {
            Vec::new()
        } else {
            hair_locks(rider_model, &rider_e, id.0)
        },
    };
    commands.entity(root).insert(rig);
    // The status signs (spec §2.6): worn at the head, the phone in the
    // hand; not for the ghost, nor beyond the nearest riders on a phone
    // ([`RiderBudget::signs`]).
    if !ghost && tier == (AvatarTier::Full { signs: true }) {
        let glasses: Vec<Entity> = [
            ocw_assets::rider::opt::GLASSES_SPORT,
            ocw_assets::rider::opt::GLASSES_ROUND,
        ]
        .iter()
        .chain(&ocw_assets::rider::opt::GLASSES_PAIRS)
        .filter_map(|n| rider_model.node(n))
        .map(|i| rider_e[i])
        .filter(|e| *e != Entity::PLACEHOLDER)
        .collect();
        let parts = crate::status_signs::spawn(
            commands,
            &mut lib.signs,
            meshes,
            materials.standard,
            find(nodes::HEAD),
            sway,
            &bike,
            glasses,
            &colours,
        );
        commands.entity(root).insert(parts);
    }
    root
}

/// A rider beyond the nearest on a phone, or far from the camera
/// ([`RiderBudget`]): only the bike's far model (`lod1`: the bike and the
/// seated far rider of the figure, a few meshes every such rider of the
/// profile and figure shares) in plain materials by slot and colour, not
/// posed, without the status signs; its lamps glow at the lenses
/// ([`LampAnchors`] on the bike's frame). It takes over the full avatar's
/// far look, so the swap at the budget's edge shows no change but the
/// fitted parts' detail.
#[allow(clippy::too_many_arguments)]
fn spawn_cheap(
    commands: &mut Commands,
    lib: &mut Library,
    meshes: &mut Assets<Mesh>,
    materials: &mut Mats,
    id: RiderId,
    is_local: bool,
    built: AvatarLook,
    colours: &AvatarColours,
    transform: Transform,
) -> Entity {
    let figure = built
        .look
        .as_ref()
        .map(ocw_assets::figure::Figure::of)
        .unwrap_or_default();
    // The figure's far rider on the stock bike of the profile: shared by
    // every cheap rider of that profile and figure.
    let (fitted, key) = lib.bike_model(built.bike, &[], figure);
    let model: &Model = fitted
        .as_deref()
        .unwrap_or_else(|| ocw_assets::shipped::bike_model(built.bike));
    let root = commands
        .spawn((
            transform,
            Visibility::default(),
            Avatar { id, is_local },
            built,
            AvatarTier::Cheap,
        ))
        .id();
    if let Some(m) = &fitted {
        commands.entity(root).insert(AvatarModel(m.clone()));
    }
    let sway = commands
        .spawn((Transform::default(), Visibility::default(), ChildOf(root)))
        .id();
    let Some(far) = model.node(bike_nodes::LOD1) else {
        return root;
    };
    let parts = lib.parts(key, model, false, |i| model.is_below(i, far), meshes);
    let mut out = vec![Entity::PLACEHOLDER; model.nodes.len()];
    for (i, node) in model.nodes.iter().enumerate() {
        // The far model and the nodes above it (their frames).
        if !model.is_below(i, far) && !model.is_below(far, i) {
            continue;
        }
        let up = node.parent.map_or(sway, |p| out[p]);
        if up == Entity::PLACEHOLDER {
            continue;
        }
        out[i] = commands
            .spawn((
                Transform {
                    translation: node.translation,
                    rotation: node.rotation,
                    scale: node.scale,
                },
                Visibility::Inherited,
                ChildOf(up),
            ))
            .id();
        for p in &parts[i] {
            let m = &model.materials[p.material];
            let PartMaterial::Plain(h) = lib.material(
                materials, &m.name, &node.name, m.color, colours, false, true,
            ) else {
                continue;
            };
            commands.spawn((
                part_bundle(p),
                MeshMaterial3d(h),
                Transform::default(),
                ChildOf(out[i]),
            ));
        }
    }
    // The lamps at the near lenses' places, in the bike's frame.
    let lenses = lamp_lenses(model);
    if !lenses.is_empty() {
        let at = |rear: bool| {
            lenses
                .iter()
                .find(|l| l.2 == rear)
                .map(|(i, c, _)| (sway, model.world(*i).transform_point3(*c)))
        };
        commands.entity(root).insert(LampAnchors {
            front: at(false),
            rear: at(true),
        });
    }
    root
}

/// What the blinks do (spec 14 Phase 4 Q33 (b); the `blink` console
/// command): as scheduled (the default), never (`--screenshot` runs, so
/// no picture catches a half-closed eye by accident) or held at a share.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq)]
pub struct BlinkControl(pub ocw_assets::blink::Control);

/// A grip on the hoods held by every rider whatever the schedule says
/// (`dev.grip draped|handshake`, scenes; spec 14 Phase 4 Q31); `None`: the
/// schedule.
#[derive(Resource, Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GripOverride(pub Option<bool>);

/// Animates the avatars from the ride: riding state, cranks, wheels, pose.
#[allow(clippy::too_many_arguments)] // a Bevy system: one parameter per resource
pub(crate) fn animate(
    time: Res<Time>,
    view: Res<RideView>,
    grip_override: Option<Res<GripOverride>>,
    mut avatars: Query<
        (
            &Avatar,
            &mut AvatarRig,
            &GlobalTransform,
            Option<&crate::status_signs::SignParts>,
        ),
        Without<crate::ragdoll::Ragdolled>,
    >,
    cameras: Query<&GlobalTransform, With<crate::camera::FollowCamera>>,
    mut transforms: Query<&mut Transform>,
    mut visibility: Query<&mut Visibility>,
    // Who is heard speaking (the lips, Q24): the call and the dev fake.
    (voice, fake): (
        Option<Res<crate::voice::VoiceHud>>,
        Option<Res<crate::voice::FakeSpeaking>>,
    ),
    // The blinks' control (Q33).
    blinks: Option<Res<BlinkControl>>,
    mut index: Local<ViewIndex>,
) {
    index.fill(&view.riders);
    let dt = time.delta_secs();
    let blinks = blinks.map_or_else(Default::default, |b| b.0);
    let blink_t = time.elapsed_secs_f64();
    let eye = cameras.iter().next().map(GlobalTransform::translation);
    // The grip schedule's clock (Q31): the game time every client shares.
    let time_s = view.game_s.unwrap_or(view.elapsed_s);
    let grip_override = grip_override.and_then(|g| g.0);
    for (avatar, mut rig, at, signs) in &mut avatars {
        rig.animator.grip_override = grip_override;
        let mut bent = [0.0f32; 2];
        let input = if avatar.id == GHOST_ID {
            let Some(g) = view.ghost else { continue };
            let grade = view
                .local()
                .map_or(0.0, |l| view.track(l.id).sample(g.distance).grade);
            AnimInput {
                speed_mps: g.speed,
                cadence_rpm: None,
                power_w: if g.speed > 1.0 { 200.0 } else { 0.0 },
                grade,
                bias: 0.0,
                curvature: g.turn_curvature,
                cue: anim::Cue::default(),
                signs: Default::default(),
                time_s,
                sustained_w: 0.0,
            }
        } else {
            let Some(r) = index.get(avatar.id).map(|i| &view.riders[i]) else {
                continue;
            };
            // A buckled wheel wobbles (spec §14 Phase 12E, K5).
            if let Some(d) = r.damage {
                bent = d.bent;
            }
            AnimInput {
                speed_mps: r.state.speed,
                cadence_rpm: r.cadence_rpm,
                power_w: r.power_w,
                grade: view.track(r.id).sample(r.state.distance).grade,
                bias: rig.bias,
                curvature: r.state.turn_curvature,
                // The U-turn, the finish (from the client, spec §2.6).
                cue: r.cue,
                // The status signs (spec §2.6), as this viewer sees them.
                signs: r.signs,
                time_s,
                // Kept by the animator from the power (a sprint is a surge).
                sustained_w: 0.0,
            }
        };
        let rig = &mut *rig;
        // Cornering, the U-turn, the finish, victory and the foot at a
        // stop: all in the animator (pure), only applied here.
        let params = rig.animator.update(&input, rig.bike.aero_bars, dt);
        rig.wheel_angle =
            anim::advance_wheel(rig.wheel_angle, input.speed_mps, rig.bike.wheel_radius, dt);
        // Front and rear (a bent wheel swings sideways as it turns).
        for (w, b) in rig.wheels.into_iter().zip(bent) {
            if let Ok(mut t) = transforms.get_mut(w) {
                turn(&mut t, crate::damage_look::wheel_wobble(rig.wheel_angle, b));
            }
        }
        // Far away only the lod1 model shows: no pose needed.
        let far = eye.is_some_and(|e| e.distance(at.translation()) > LOD_DISTANCE_M + LOD_FADE_M);
        let p = (!far).then(|| pose::pose(&rig.rider, &rig.bike, &rig.fit, &params));
        rig.phone = p.and_then(|p| p.phone);
        if let Some(parts) = signs {
            crate::status_signs::update(
                parts,
                &rig.animator.status,
                rig.phone,
                &mut transforms,
                &mut visibility,
            );
        }
        // The lips while heard speaking (spec 14 Phase 4 Q24 (a)): the near
        // model only, never under the X mouth.
        if let Some(lip) = rig.lower_lip {
            let speaking = crate::voice::heard_speaking(
                voice.as_deref(),
                fake.as_deref(),
                avatar.id,
                avatar.is_local,
            );
            let muted = input.signs.voice_muted;
            let was = rig.mouth.open();
            let open = rig
                .mouth
                .update(ocw_assets::mouth::moves(speaking, muted, !far), muted, dt);
            if (open > 0.0 || was > 0.0)
                && let Ok(mut t) = transforms.get_mut(lip)
            {
                t.translation = ocw_assets::rider::lower_lip_offset(open);
            }
        }
        // Blinking (spec 14 Phase 4 Q33 (b)): within 6 m of the camera,
        // seeded per rider; open beyond, at no cost.
        if !rig.lids.is_empty() {
            let distance = eye.map_or(f32::MAX, |e| e.distance(at.translation()));
            let closed = blinks.closed(rig.blink_seed, blink_t, distance);
            if closed != rig.lids_closed {
                rig.lids_closed = closed;
                let turn = ocw_assets::rider::blink_lid_rotation(closed);
                for lid in &rig.lids {
                    if let Ok(mut t) = transforms.get_mut(*lid) {
                        t.rotation = turn;
                    }
                }
            }
        }
        // The ponytails and braids (4S F4): they swing near the camera
        // and keep the still pose beyond (and far away, in the lod1).
        if !rig.locks.is_empty() {
            // (No camera: posed as near, like the pose above.)
            let distance = eye.map_or(0.0, |e| e.distance(at.translation()));
            let near = !far && ocw_assets::hair_swing::active(distance);
            let wind = if avatar.is_local {
                view.weather.as_ref().and_then(|w| w.rider_wind)
            } else {
                None
            };
            let gust = view.weather.as_ref().map_or(0.0, |w| w.gust);
            let swing_in = ocw_assets::hair_swing::Input {
                dt,
                // (Others send no cadence: pedalling at a usual 85 rpm.)
                cadence_rpm: input
                    .cadence_rpm
                    .map_or(if input.power_w > 20.0 { 85.0 } else { 0.0 }, |c| c as f32),
                // The airflow: the speed and the headwind.
                speed_mps: (input.speed_mps as f32 + wind.map_or(0.0, |w| w.head_mps as f32))
                    .max(0.0),
                // From the rider's right blows the lock left (+).
                wind_side_mps: -wind.map_or(0.0, |w| w.cross_mps as f32),
                gust,
                gravity: Vec3::NEG_Y,
                time_s: time_s as f32,
            };
            for lock in &mut rig.locks {
                let turns = if near {
                    lock.swing.step(&swing_in);
                    lock.moving = true;
                    lock.swing.rotations_at(lock.reach)
                } else if lock.moving {
                    lock.swing.rest();
                    lock.moving = false;
                    ocw_assets::hair_swing::still()
                } else {
                    continue;
                };
                for (e, q) in lock.joints.iter().zip(turns) {
                    if let Ok(mut t) = transforms.get_mut(*e) {
                        turn(&mut t, q);
                    }
                }
            }
        }
        let Some(p) = p else {
            continue;
        };
        if let Ok(mut t) = transforms.get_mut(rig.sway) {
            t.set_if_neq(sway_transform(p.bike_roll, &rig.bike));
        }
        if let Ok(mut t) = transforms.get_mut(rig.pelvis) {
            // The pelvis in the bike frame, under the scaled rider root.
            let to = p.pelvis.0 / rig.scale;
            if t.translation != to {
                t.translation = to;
            }
            turn(&mut t, p.pelvis.1);
        }
        for ((_, q), e) in p.rotations().iter().zip(&rig.posed) {
            if let Ok(mut t) = transforms.get_mut(*e) {
                turn(&mut t, *q);
            }
        }
        // The hands' shapes: round the bar, the phone, open, loose.
        if p.hand_shapes != rig.hands_shown {
            rig.hands_shown = p.hand_shapes;
            show_hands(&rig.hand_nodes, p.hand_shapes, &mut visibility);
        }
    }
}

/// Shows hand shape `shapes[side]` on each hand, hides the others.
pub fn show_hands(
    nodes: &[(HandShape, usize, Entity)],
    shapes: [HandShape; 2],
    visibility: &mut Query<&mut Visibility>,
) {
    for (shape, side, e) in nodes {
        if let Ok(mut v) = visibility.get_mut(*e) {
            v.set_if_neq(if shapes[*side] == *shape {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            });
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use ocw_world::Route;

    use super::*;

    fn road_rig() -> BikeRig {
        ocw_assets::shipped::bike_rig(ProfileId::Road)
    }

    /// 14I W3: under a cap only the nearest others are drawn, the local
    /// rider always; no cap (or few riders): all.
    #[test]
    fn a_rider_cap_draws_the_nearest() {
        let mut v = view(vec![[0.0, 0.0, 0.0], [0.0, 0.0, 2000.0]]);
        let rider = |id: u32, d: f64, local: bool| crate::RiderView {
            id: RiderId(id),
            name: format!("Rider {id}"),
            state: ocw_sim::RiderState {
                distance: d,
                ..Default::default()
            },
            power_w: 200.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: local,
            bike: ProfileId::Road,
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        };
        v.riders.push(rider(1, 500.0, true));
        for (id, d) in [(2, 900.0), (3, 510.0), (4, 300.0), (5, 480.0)] {
            v.riders.push(rider(id, d, false));
        }
        assert_eq!(riders_drawn(&v, None), None);
        assert_eq!(riders_drawn(&v, Some(4)), None, "all fit");
        assert_eq!(
            riders_drawn(&v, Some(2)),
            Some(vec![RiderId(3), RiderId(5)])
        );
        assert_eq!(riders_drawn(&v, Some(0)), Some(vec![]));
    }

    fn view(points: Vec<[f64; 3]>) -> RideView {
        RideView::new(Route::from_points("t", "T", points, false, 6.0).unwrap())
    }

    fn close(a: Vec3, b: Vec3) -> bool {
        (a - b).length() < 1e-3
    }

    /// The fingertips (spec §14 Phase 4, 4N, the hands): the skin out of
    /// fingerless mitts and gel gloves, the gloves' colour (the kit
    /// colour when chosen) under full and winter gloves; the palm always
    /// the glove's.
    #[test]
    fn the_fingertips_are_skin_or_glove() {
        let look = RiderLook {
            design: ocw_core::KitDesign {
                gloves: Some(ocw_core::Rgb(0xE53935)),
                ..Default::default()
            },
            ..Default::default()
        };
        let model = [0.1, 0.1, 0.1, 1.0];
        for (kit, covered) in [
            (vec![], false),
            (vec!["gloves-gel".to_string()], false),
            (vec!["gloves-full".to_string()], true),
            (vec!["gloves-winter".to_string()], true),
        ] {
            let mut c = avatar_colours(RiderId(1), false, Some(&look));
            c.gloved_tips = ocw_assets::rider::hand::covers_fingertips(&kit);
            assert_eq!(c.gloved_tips, covered, "{kit:?}");
            let tip = tint_color("fingertip", model, &c);
            let palm = tint_color("glove", model, &c);
            assert_eq!(palm, Color::srgb_u8(0xE5, 0x39, 0x35), "{kit:?}");
            assert_eq!(tip, if covered { palm } else { c.skin }, "{kit:?}");
        }
    }

    #[test]
    fn the_ghost_is_a_translucent_rider_on_the_local_track() {
        let m = ghost_material();
        assert_eq!(m.alpha_mode, AlphaMode::Blend);
        assert!(m.base_color.alpha() < 0.5);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<StandardMaterial>>()
            .init_resource::<Assets<GearMaterial>>()
            .insert_resource(view(vec![[0.0, 0.0, 0.0], [500.0, 0.0, 0.0]]))
            .add_plugins(RidersPlugin);
        let local = crate::RiderView {
            id: RiderId(1),
            name: "me".into(),
            state: ocw_sim::RiderState {
                distance: 10.0,
                ..Default::default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: true,
            bike: Default::default(),
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        };
        {
            let mut v = app.world_mut().resource_mut::<RideView>();
            v.riders = vec![local];
            v.ghost = Some(ocw_sim::RiderState {
                distance: 42.0,
                lateral_offset: 1.0,
                speed: 9.0,
                ..Default::default()
            });
        }
        app.update();
        let mut q = app.world_mut().query::<(&Avatar, &Transform)>();
        let ghost: Vec<Vec3> = q
            .iter(app.world())
            .filter(|(a, _)| a.id == GHOST_ID)
            .map(|(_, t)| t.translation)
            .collect();
        assert_eq!(ghost.len(), 1);
        assert!(
            close(ghost[0], Vec3::new(42.0, crate::ROAD_SURFACE_LIFT_M, 1.0)),
            "{ghost:?}"
        );
        // No ghost part casts or receives a shadow; the local rider's
        // receive one, and its near model (no camera: close by) casts it.
        let mut parts = app.world_mut().query_filtered::<(
            &ChildOf,
            Has<bevy::light::NotShadowCaster>,
            Has<bevy::light::NotShadowReceiver>,
            &LodPart,
        ), With<Mesh3d>>();
        let mut avatars = app.world_mut().query::<&Avatar>();
        let root = |w: &World, mut e: Entity| {
            while let Some(p) = w.get::<ChildOf>(e) {
                e = p.parent();
            }
            e
        };
        let (mut ghost_parts, mut own_parts) = (0, 0);
        let rows: Vec<_> = parts
            .iter(app.world())
            .map(|(c, caster, receiver, lod)| (c.parent(), caster, receiver, lod.far))
            .collect();
        for (parent, caster, receiver, far) in rows {
            let a = avatars.get(app.world(), root(app.world(), parent)).unwrap();
            if a.id == GHOST_ID {
                assert!(caster && receiver);
                ghost_parts += 1;
            } else {
                assert_eq!(caster, far, "only one model casts");
                assert!(!receiver);
                own_parts += 1;
            }
        }
        assert!(
            ghost_parts > 10 && own_parts > 10,
            "{ghost_parts} {own_parts}"
        );
        // Gone with the view's ghost.
        app.world_mut().resource_mut::<RideView>().ghost = None;
        app.update();
        let mut q = app.world_mut().query::<&Avatar>();
        assert_eq!(q.iter(app.world()).count(), 1);
    }

    #[test]
    fn local_rider_wears_ff1472() {
        let c = jersey_color(RiderId(7), true).to_srgba();
        let hex = (
            (c.red * 255.0).round() as u8,
            (c.green * 255.0).round() as u8,
            (c.blue * 255.0).round() as u8,
        );
        assert_eq!(hex, (0xFF, 0x14, 0x72));
        // Other riders are never pink/red (hue 150°–290°).
        for id in 0..200 {
            let hue = Hsla::from(jersey_color(RiderId(id), false)).hue;
            assert!((150.0..=290.0).contains(&hue), "rider {id}: hue {hue}");
        }
    }

    /// 4S F5: every seeded look of the world's riders (bots, traffic,
    /// show, photographers; female and male) is valid and its drawn rider
    /// – the figure's model with the nodes the look hides left out and
    /// one hand shape – stays within the rider budget (9,000 triangles).
    #[test]
    fn every_seeded_look_is_valid_and_within_the_budget() {
        use ocw_core::looks::{self, Group};
        let hands = ocw_assets::rider::hand::others(ocw_assets::rider::hand::HandShape::Relaxed);
        let mut heaviest = 0;
        let mut seen_women = 0;
        for g in Group::ALL {
            for i in 0..60 {
                let c = looks::member(g, i);
                assert_eq!(c, c.validated(), "{g:?} {i}");
                let look = looks::wear(RiderLook::default(), c);
                seen_women += usize::from(looks::reads_female(&c));
                let model = ocw_assets::shipped::rider_model_of(&look);
                let hidden: Vec<&str> = hidden_rider_nodes(Some(&look), &[])
                    .into_iter()
                    .chain(hands.iter().copied())
                    .collect();
                // A hidden node hides everything below it (a face shape's
                // lines and jaw, a hair style's swing joints).
                let drawn = |mut i: usize| loop {
                    if hidden.contains(&model.nodes[i].name.as_str()) {
                        break false;
                    }
                    match model.nodes[i].parent {
                        Some(p) => i = p,
                        None => break true,
                    }
                };
                let tris: usize = (0..model.nodes.len())
                    .filter(|&i| drawn(i))
                    .map(|i| {
                        model.nodes[i]
                            .primitives
                            .iter()
                            .map(|p| p.triangles())
                            .sum::<usize>()
                    })
                    .sum();
                heaviest = heaviest.max(tris);
                assert!(
                    tris <= ocw_assets::manifest::MAX_TRIANGLES_RIDER,
                    "{g:?} {i}: {tris} triangles ({c:?})"
                );
            }
        }
        assert_eq!(seen_women, 4 * 30);
        println!("heaviest seeded look: {heaviest} triangles");
    }

    #[test]
    fn riders_wear_their_look() {
        let look = RiderLook {
            jersey: ocw_core::Rgb(0x1E88E5),
            frame: ocw_core::Rgb(0xFDD835),
            ..Default::default()
        };
        let c = avatar_colours(RiderId(3), false, Some(&look));
        assert_eq!(c.jersey, Color::srgb_u8(0x1E, 0x88, 0xE5));
        assert_eq!(c.frame, Color::srgb_u8(0xFD, 0xD8, 0x35));
        // White pattern on the dark blue jersey, black on a light one
        // (the design's automatic second colour, ocw_core::kit::contrast).
        assert_eq!(c.accent.to_srgba().to_u8_array(), [0xF5, 0xF5, 0xF0, 0xFF]);
        let light = RiderLook {
            jersey: ocw_core::Rgb(0xF2F2EE),
            ..look
        };
        assert_eq!(
            avatar_colours(RiderId(3), false, Some(&light))
                .accent
                .to_srgba()
                .to_u8_array(),
            [0x0F, 0x0F, 0x12, 0xFF]
        );
        // A chosen second colour is the accent; the kit colours apply to
        // their slots, the others keep the model's.
        let designed = RiderLook {
            design: ocw_core::KitDesign {
                second: Some(ocw_core::Rgb(0xE53935)),
                socks: Some(ocw_core::Rgb(0x43A047)),
                ..Default::default()
            },
            ..look
        };
        let d = avatar_colours(RiderId(3), false, Some(&designed));
        assert_eq!(d.accent, Color::srgb_u8(0xE5, 0x39, 0x35));
        assert_eq!(
            tint_color("sock", [1.0; 4], &d),
            Color::srgb_u8(0x43, 0xA0, 0x47)
        );
        assert_eq!(
            tint_color("shorts", [0.1, 0.1, 0.1, 1.0], &d),
            Color::linear_rgba(0.1, 0.1, 0.1, 1.0)
        );
        // No look (old server): the colour by id, as before.
        assert_eq!(
            avatar_colours(RiderId(3), false, None).jersey,
            jersey_color(RiderId(3), false)
        );
        // The default look is the local rider's #FF1472.
        assert_eq!(
            avatar_colours(RiderId(1), true, Some(&RiderLook::default())).jersey,
            LOCAL_JERSEY
        );
    }

    /// The lamps' lenses of a model: the front and the rear one in
    /// model space, each lens's size (largest extent).
    fn lens_places(m: &Model) -> [(Vec3, f32); 2] {
        let lenses = lamp_lenses(m);
        assert_eq!(lenses.len(), 2, "one front, one rear lens");
        [false, true].map(|rear| {
            let (i, c, _) = *lenses.iter().find(|l| l.2 == rear).expect("a lens");
            let node = &m.nodes[i];
            let size = node
                .primitives
                .iter()
                .filter(|p| {
                    m.materials[p.material].name == if rear { "light_rear" } else { "light_front" }
                })
                .flat_map(|p| p.positions.iter().map(|v| Vec3::from(*v)))
                .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)));
            (
                m.world(i).transform_point3(c),
                (size.1 - size.0).max_element(),
            )
        })
    }

    /// Spec §14 Phase 9 Q3 (changed 2026-11-19): every exported bike model
    /// – every bike type – has its lamp anchors: a small front lens at
    /// the bars, ahead of and above a small rear one on the seat post; the
    /// light set (where it fits) puts bigger lenses there.
    #[test]
    fn every_bike_model_has_a_front_and_a_rear_lamp() {
        let low = ocw_assets::shipped::rider_low_model();
        for p in ProfileId::ALL {
            let stock = ocw_assets::shipped::bike_model(p);
            let [(front, fs), (rear, rs)] = lens_places(stock);
            assert!(
                front.z < rear.z - 0.5,
                "{p:?}: front {front} ahead of rear {rear}"
            );
            assert!(front.y > 0.6 && rear.y > 0.5, "{p:?}: {front} {rear}");
            assert!(fs < 0.03 && rs < 0.03, "{p:?}: small lamps {fs} {rs}");
            if matches!(
                p.bike(),
                ocw_core::BikeType::TimeTrial | ocw_core::BikeType::Folding
            ) {
                continue; // the light set fits neither a TT nor a folding bike
            }
            let m = ocw_assets::bikes::build_with(
                p,
                ocw_assets::shipped::rider_model(),
                low,
                &["lights-set"],
            );
            let [(front, fs2), (rear, rs2)] = lens_places(&m);
            assert!(front.z < rear.z - 0.5 && front.y > 0.6 && rear.y > 0.5);
            assert!(fs2 > fs && rs2 > rs, "{p:?}: the set's lamps are bigger");
        }
    }

    /// A changed bike or look rebuilds the avatar; the same one keeps it.
    #[test]
    fn avatars_are_rebuilt_when_the_look_changes() {
        let route = Route::test_loop();
        let mut view = RideView::new(route);
        view.riders.push(crate::RiderView {
            id: RiderId(1),
            name: "a".into(),
            state: ocw_sim::RiderState {
                distance: 10.0,
                ..Default::default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: false,
            bike: ProfileId::Road,
            look: None,
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        });
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<GearMaterial>()
            .insert_resource(view)
            .add_plugins(RidersPlugin);
        app.update();
        let entity = |app: &App| app.world().resource::<RiderEntities>().0[&RiderId(1)];
        let first = entity(&app);
        app.update();
        assert_eq!(entity(&app), first);
        app.world_mut().resource_mut::<RideView>().riders[0].bike = ProfileId::Mountain;
        app.update();
        let second = entity(&app);
        assert_ne!(second, first);
        let built = app.world().get::<AvatarLook>(second).unwrap().clone();
        assert_eq!(built.bike, ProfileId::Mountain);
        assert!(built.variants.is_empty());
        // Fitted parts (spec §14 Phase 4, 4G): the others see them – a
        // new avatar with the parts' variants, other meshes than stock.
        let stock_meshes = shown_meshes(&mut app, second).len();
        app.world_mut().resource_mut::<RideView>().riders[0].parts = vec![
            "wheels.mtb.base".into(),
            "tyres.mtb.xc".into(),
            "lights.set".into(),
            // Every bike has lamps now (Phase 9 Q3): the computer adds
            // its screen's mesh.
            "computer.top".into(),
            "nonsense".into(),
        ];
        app.update();
        let third = entity(&app);
        assert_ne!(third, second);
        let built = app.world().get::<AvatarLook>(third).unwrap().clone();
        assert_eq!(
            built.variants,
            part_variants(&app.world().resource::<RideView>().riders[0].parts)
        );
        assert!(!built.variants.is_empty());
        assert_ne!(shown_meshes(&mut app, third).len(), stock_meshes);
        // The same parts again: kept.
        app.update();
        assert_eq!(entity(&app), third);
    }

    /// The newk.it kit (spec 14 Phase 8, 8E): two riders in it each wear
    /// their own name; a rename rebuilds the avatar with the new name, a
    /// rider in another kit is kept on a rename.
    #[test]
    fn riders_in_the_newkit_kit_wear_their_own_names() {
        let kit = ocw_core::kit::newkit::dress(RiderLook::default());
        let rider = |id: u32, name: &str, look: RiderLook| crate::RiderView {
            id: RiderId(id),
            name: name.into(),
            state: ocw_sim::RiderState {
                distance: 10.0 + f64::from(id),
                ..Default::default()
            },
            power_w: 0.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local: id == 1,
            bike: ProfileId::Road,
            look: Some(look),
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        };
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(rider(1, "Ada Rider", kit));
        view.riders.push(rider(2, "Bea Climber", kit));
        view.riders
            .push(rider(3, "Cleo Sprint", RiderLook::default()));
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<GearMaterial>()
            .insert_resource(view)
            .add_plugins(RidersPlugin);
        app.update();
        let pack = ocw_core::kit::newkit::pack_name;
        let names = |app: &App| -> Vec<[u32; 4]> {
            app.world()
                .resource::<Assets<GearMaterial>>()
                .iter()
                .map(|(_, m)| m.extension.look.name.to_array())
                .filter(|n| n[3] > 0)
                .collect()
        };
        let built = |app: &App, id: u32| {
            let e = app.world().resource::<RiderEntities>().0[&RiderId(id)];
            (e, app.world().get::<AvatarLook>(e).unwrap().name)
        };
        let n = names(&app);
        assert!(n.contains(&pack("Ada Rider")) && n.contains(&pack("Bea Climber")));
        assert_eq!(built(&app, 1).1, pack("Ada Rider"));
        assert_eq!(built(&app, 3).1, [0; 4], "other kits print no name");
        // A rename: rebuilt with the new name.
        let (ada, _) = built(&app, 1);
        let (cleo, _) = built(&app, 3);
        {
            let mut v = app.world_mut().resource_mut::<RideView>();
            v.riders[0].name = "Ada Climbs".into();
            v.riders[2].name = "Cleo Climbs".into();
        }
        app.update();
        assert_ne!(built(&app, 1).0, ada);
        assert_eq!(built(&app, 1).1, pack("Ada Climbs"));
        assert!(names(&app).contains(&pack("Ada Climbs")));
        assert_eq!(built(&app, 3).0, cleo, "not in the kit: kept");
        // The far model's jersey is the kit's black.
        let c = avatar_colours(RiderId(1), true, Some(&kit));
        assert_eq!(
            c.far_jersey.to_srgba().to_u8_array()[..3],
            [0x11, 0x11, 0x14]
        );
    }

    /// Part ids map to the generator's variants; base parts and frames
    /// are the profile's own model.
    #[test]
    fn parts_map_to_their_model_variants() {
        let cat = ocw_assets::shipped::catalogue();
        let v = part_variants(&[
            "tyres.road.race".into(),
            "tyres.road.base".into(),
            "frame.road-aero.top".into(),
            "wheels.road-carbon.top".into(),
            "wheels.road-carbon.top".into(),
            "rocket".into(),
        ]);
        let expect = |id: &str| cat.get(id).unwrap().model.clone();
        let mut want = vec![expect("tyres.road.race"), expect("wheels.road-carbon.top")];
        want.sort();
        assert_eq!(v, want);
        assert!(part_variants(&[]).is_empty());
        assert!(part_variants(&["frame.road.base".into()]).is_empty());
    }

    /// New snapshots move the riders every frame (multiplayer: 10 Hz
    /// snapshots, interpolated): the avatars are moved, never respawned,
    /// and no mesh or material is added after the first frame.
    #[test]
    fn moving_riders_keep_their_avatars_and_assets() {
        let mut view = RideView::new(Route::test_loop());
        view.riders = (1..=9)
            .map(|i| rider(i, ProfileId::ALL[i as usize % ProfileId::ALL.len()], i == 1))
            .collect();
        let mut app = app(view);
        // Built a few a frame (spec 14 Phase 10, 10G).
        settle(&mut app, 10);
        let entities = app.world().resource::<RiderEntities>().0.clone();
        let counts = |app: &mut App| {
            let w = app.world_mut();
            let spawned = w.query::<Entity>().iter(w).count();
            (
                w.resource::<Assets<Mesh>>().len(),
                w.resource::<Assets<StandardMaterial>>().len(),
                spawned,
            )
        };
        let before = counts(&mut app);
        for frame in 0..60 {
            for r in &mut app.world_mut().resource_mut::<RideView>().riders {
                r.state.distance += 0.2;
                r.state.lateral_offset = (f64::from(frame) * 0.1).sin();
            }
            app.update();
        }
        assert_eq!(app.world().resource::<RiderEntities>().0, entities);
        assert_eq!(counts(&mut app), before);
    }

    pub(crate) fn rider(id: u32, bike: ProfileId, is_local: bool) -> crate::RiderView {
        crate::RiderView {
            id: RiderId(id),
            name: format!("r{id}"),
            state: ocw_sim::RiderState {
                distance: 10.0 + f64::from(id) * 3.0,
                speed: 8.0,
                ..Default::default()
            },
            power_w: 200.0,
            cadence_rpm: None,
            heart_rate_bpm: None,
            is_local,
            bike,
            look: Some(RiderLook {
                pattern: ocw_core::KitPattern::Band,
                ..Default::default()
            }),
            parts: Vec::new(),
            crash: None,
            wobble: 0.0,
            damage: None,
            cue: Default::default(),
            signs: Default::default(),
        }
    }

    /// A headless app with the riders plugin and a fixed 20 ms time step.
    pub(crate) fn app(view: RideView) -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, AssetPlugin::default()))
            .init_asset::<Mesh>()
            .init_asset::<StandardMaterial>()
            .init_asset::<GearMaterial>()
            .insert_resource(bevy::time::TimeUpdateStrategy::ManualDuration(
                std::time::Duration::from_millis(20),
            ))
            .insert_resource(view)
            .add_plugins(RidersPlugin);
        app
    }

    /// The mesh entities of an avatar that are not under a hidden node.
    fn shown_meshes(app: &mut App, avatar: Entity) -> Vec<Handle<Mesh>> {
        let w = app.world_mut();
        let mut out = Vec::new();
        let mut stack = vec![avatar];
        while let Some(e) = stack.pop() {
            if w.get::<Visibility>(e) == Some(&Visibility::Hidden) {
                continue;
            }
            if let Some(m) = w.get::<Mesh3d>(e) {
                out.push(m.0.clone());
            }
            if let Some(c) = w.get::<Children>(e) {
                stack.extend(c.iter());
            }
        }
        out
    }

    /// The other riders' memory (spec 14 Phase 10, 10G *Other riders'
    /// memory*; the iPhone that died joining 45 bots): what an app holds
    /// with `n` others – meshes, their bytes, materials, entities.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct Held {
        meshes: usize,
        mesh_kb: usize,
        materials: usize,
        entities: usize,
    }

    fn held(app: &mut App) -> Held {
        let w = app.world_mut();
        let entities = w.query::<Entity>().iter(w).count();
        let m = w.resource::<Assets<Mesh>>();
        let bytes: usize = m
            .iter()
            .map(|(_, m)| {
                m.count_vertices() * m.get_vertex_size() as usize
                    + m.indices().map_or(0, |i| match i {
                        bevy::mesh::Indices::U16(i) => i.len() * 2,
                        bevy::mesh::Indices::U32(i) => i.len() * 4,
                    })
            })
            .sum();
        Held {
            meshes: m.len(),
            mesh_kb: bytes / 1024,
            materials: w.resource::<Assets<StandardMaterial>>().len()
                + w.resource::<Assets<GearMaterial>>().len(),
            entities,
        }
    }

    /// Bots as the load test sends them: seven bikes, seven kits.
    fn bot(id: u32) -> crate::RiderView {
        let k = (id as usize) % 7;
        let palette = ocw_core::bike::PALETTE;
        let mut r = rider(id, ProfileId::ALL[k % ProfileId::ALL.len()], false);
        // One name: the newk.it kit prints the rider's name, so riders in
        // it with their own names have their own jersey materials.
        r.name = "Bot Rider".into();
        r.look = Some(RiderLook {
            jersey: palette[1 + k],
            helmet: palette[2 + k],
            pattern: ocw_core::KitPattern::ALL[k % ocw_core::KitPattern::ALL.len()],
            ..Default::default()
        });
        r
    }

    fn crowd(others: u32) -> RideView {
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(rider(1, ProfileId::Road, true));
        view.riders.extend((2..2 + others).map(bot));
        view
    }

    /// Runs frames until every rider is built (at most `frames`).
    fn settle(app: &mut App, frames: usize) -> usize {
        for f in 0..frames {
            app.update();
            let built = app.world().resource::<RiderEntities>().0.len();
            if built == app.world().resource::<RideView>().riders.len() {
                return f + 1;
            }
        }
        frames
    }

    /// Runs until every close level asked for is there (they are made
    /// ready on another thread, one after the other) and its fade is over.
    fn levels_settle(app: &mut App) {
        let mut quiet = 0;
        for _ in 0..60_000 {
            app.update();
            let lib = app.world().resource::<RiderLibrary>().0.as_ref();
            if lib.is_some_and(|l| l.close_build.is_some()) {
                quiet = 0;
                std::thread::sleep(std::time::Duration::from_millis(1));
            } else {
                quiet += 1;
                if quiet == 40 {
                    return;
                }
            }
        }
        panic!("the close levels never came");
    }

    fn tiers(app: &mut App) -> (usize, usize, usize) {
        let w = app.world_mut();
        let mut q = w.query::<(
            &Avatar,
            &AvatarTier,
            Option<&crate::status_signs::SignParts>,
        )>();
        let (mut full, mut cheap, mut signs) = (0, 0, 0);
        for (a, t, s) in q.iter(w) {
            if a.is_local {
                continue;
            }
            match t {
                AvatarTier::Full { .. } => full += 1,
                AvatarTier::Cheap => cheap += 1,
            }
            signs += usize::from(s.is_some());
        }
        (full, cheap, signs)
    }

    /// 50 others share their meshes and materials (as many as 7 riders in
    /// the same seven looks), at most [`RiderBudget::per_frame`] are built
    /// a frame, nearest first, and when they leave everything they used
    /// is let go – the own rider's assets stay.
    #[test]
    fn fifty_riders_share_their_assets_and_let_them_go() {
        let mut alone = app(crowd(0));
        settle(&mut alone, 3);
        let one = held(&mut alone);
        let mut seven = app(crowd(7));
        settle(&mut seven, 10);
        for _ in 0..40 {
            seven.update();
        }
        let seven = held(&mut seven);
        let mut app = app(crowd(50));
        let per_frame = RiderBudget::default().per_frame;
        app.update();
        let built = app.world().resource::<RiderEntities>().0.clone();
        assert_eq!(
            built.len(),
            1 + per_frame,
            "the own rider and the first few"
        );
        // Nearest first: the bots are 3 m apart behind the own rider.
        for id in 2..2 + per_frame as u32 {
            assert!(
                built.contains_key(&RiderId(id)),
                "{id} is among the nearest"
            );
        }
        let mut before = built.len();
        for _ in 0..40 {
            app.update();
            let now = app.world().resource::<RiderEntities>().0.len();
            assert!(now - before <= per_frame, "{before} → {now} in a frame");
            before = now;
        }
        assert_eq!(before, 51, "all built after a few frames");
        let fifty = held(&mut app);
        eprintln!("held: alone {one:?}, 7 others {seven:?}, 50 others {fifty:?}");
        assert_eq!(
            fifty.meshes, seven.meshes,
            "50 riders share the 7 looks' meshes"
        );
        assert_eq!(fifty.materials, seven.materials, "… and their materials");
        // They leave: their meshes and materials go, the own rider's stay.
        app.world_mut()
            .resource_mut::<RideView>()
            .riders
            .retain(|r| r.is_local);
        // Let go at the next prune (not every frame).
        for _ in 0..PRUNE_DUE_AFTER + 3 {
            app.update();
        }
        let after = held(&mut app);
        eprintln!("held after they left: {after:?}");
        assert_eq!(app.world().resource::<RiderEntities>().0.len(), 1);
        assert_eq!(after.meshes, one.meshes);
        assert_eq!(after.materials, one.materials);
        assert_eq!(after.entities, one.entities, "no entity left behind");
    }

    /// Riders of every figure share the rider model's meshes: a figure
    /// uploads only its own torso and pelvis meshes (4S F2), not the
    /// rider model's every shown node again, and the heap keeps no whole
    /// rider model per figure (`shipped::figure_nodes`; the iPhone in a
    /// room of 43 riders, 10G *Other riders' memory*, v10.89). And a
    /// burst of 40 joining on a phone is built one a frame, at most the
    /// low budget's full avatars.
    #[test]
    fn riders_of_every_figure_share_the_rider_models_meshes() {
        use ocw_assets::figure::Figure;
        let figures: Vec<Figure> = Figure::all().collect();
        let field = |varied: bool| {
            let mut view = RideView::new(Route::test_loop());
            view.riders.push(rider(1, ProfileId::Road, true));
            for (k, f) in figures.iter().enumerate() {
                let mut r = bot(2 + k as u32);
                if varied && let Some(l) = r.look.as_mut() {
                    l.character.base = f.base;
                    l.design.cut = if f.women_cut {
                        ocw_core::KitCut::Women
                    } else {
                        ocw_core::KitCut::Standard
                    };
                }
                view.riders.push(r);
            }
            view
        };
        let mut plain = app(field(false));
        settle(&mut plain, 40);
        let plain = held(&mut plain);
        let mut varied = app(field(true));
        settle(&mut varied, 40);
        let varied = held(&mut varied);
        eprintln!("12 riders of one figure {plain:?}, of all 12 figures {varied:?}");
        assert!(
            varied.mesh_kb < plain.mesh_kb * 2,
            "every figure uploads the whole rider again: {varied:?} vs {plain:?}"
        );
        // A burst: 40 join at once on a phone.
        let mut phone = app(crowd(0));
        phone.insert_resource(RiderBudget::LOW);
        settle(&mut phone, 5);
        phone.world_mut().insert_resource(crowd(40));
        phone.update();
        let built = phone.world().resource::<RiderEntities>().0.len();
        assert!(
            built <= 1 + RiderBudget::LOW.per_frame,
            "{built} built in one frame"
        );
        settle(&mut phone, 120);
        let (full, cheap, _) = tiers(&mut phone);
        assert_eq!(
            (full, cheap),
            (
                RiderBudget::LOW.full.unwrap(),
                40 - RiderBudget::LOW.full.unwrap()
            )
        );
    }

    /// On a phone ([`RiderBudget::LOW`]) only the nearest are full, fewer
    /// of them with the signs; the rest share the bike's far model. A
    /// rider coming near is rebuilt in full, one going away cheap.
    #[test]
    fn phones_build_the_nearest_in_full_and_the_rest_cheap() {
        let low = RiderBudget::LOW;
        let mut full = app(crowd(50));
        settle(&mut full, 40);
        let all_full = held(&mut full);
        let mut app = app(crowd(50));
        app.insert_resource(low);
        let frames = settle(&mut app, 60);
        assert!(frames >= 50 / low.per_frame, "{frames} frames");
        let phone = held(&mut app);
        eprintln!("held: 50 others in full {all_full:?}, on a phone {phone:?}");
        let n = low.full.unwrap();
        assert_eq!(tiers(&mut app), (n, 50 - n, low.signs.unwrap()));
        assert!(
            phone.entities * 3 < all_full.entities,
            "{phone:?} {all_full:?}"
        );
        assert!(phone.meshes < all_full.meshes);
        // The nearest are full.
        let tier = |app: &App, id: u32| {
            let e = app.world().resource::<RiderEntities>().0[&RiderId(id)];
            *app.world().get::<AvatarTier>(e).unwrap()
        };
        assert_eq!(tier(&app, 2), AvatarTier::Full { signs: true });
        assert_eq!(
            tier(&app, 2 + n as u32 - 1),
            AvatarTier::Full { signs: false }
        );
        assert_eq!(tier(&app, 40), AvatarTier::Cheap);
        // Rider 40 rides up to the own rider: full; the old nearest drop
        // back past the margin.
        {
            let mut v = app.world_mut().resource_mut::<RideView>();
            let at = v.riders[0].state.distance;
            for r in v.riders.iter_mut().filter(|r| !r.is_local) {
                if r.id == RiderId(40) {
                    r.state.distance = at + 1.0;
                } else if r.id.0 < 12 {
                    r.state.distance += 400.0;
                }
            }
        }
        // Past the tiers' hold (3 s at 20 ms a frame).
        for _ in 0..200 {
            app.update();
        }
        assert_eq!(tier(&app, 40), AvatarTier::Full { signs: true });
        assert_eq!(tier(&app, 2), AvatarTier::Cheap);
        let (f, _, s) = tiers(&mut app);
        assert!(f <= n + RANK_MARGIN && s <= low.signs.unwrap() + RANK_MARGIN);
    }

    /// In a bunch the ranks change all the time: an avatar keeps its tier
    /// for [`TIER_HOLD_S`] after it was built, so the riders are not
    /// rebuilt every frame (the browser fell from 17 to 5 fps).
    #[test]
    fn a_bunch_is_not_rebuilt_every_frame() {
        let mut app = app(crowd(45));
        app.insert_resource(RiderBudget::LOW);
        settle(&mut app, 60);
        let ids = |app: &App| app.world().resource::<RiderEntities>().0.clone();
        let mut last = ids(&app);
        let mut rebuilt = 0;
        let frames = 400;
        for f in 0..frames {
            // Everyone within a metre of everyone, shuffled every frame.
            for r in &mut app.world_mut().resource_mut::<RideView>().riders {
                let k = f64::from(r.id.0 * 7919 + f * 104_729 % 997);
                r.state.distance = 30.0 + (k % 100.0) / 100.0;
            }
            app.update();
            let now = ids(&app);
            rebuilt += now.iter().filter(|(id, e)| last.get(id) != Some(e)).count();
            last = now;
        }
        let hold = (TIER_HOLD_S / 0.02) as u32;
        let most = 45 * (frames / hold + 1) as usize;
        eprintln!("rebuilt {rebuilt} avatars in {frames} frames (at most {most})");
        assert!(rebuilt <= most, "{rebuilt}");
    }

    /// The tiers' edges: ranks and distances, kept a little beyond them.
    #[test]
    fn rider_tiers_keep_their_level_a_little_beyond_the_edge() {
        let b = RiderBudget::LOW;
        let full = Some(AvatarTier::Full { signs: false });
        assert_eq!(
            rider_tier(&b, 0, Some(5.0), None, false),
            Some(AvatarTier::Full { signs: true })
        );
        let n = b.full.unwrap();
        assert_eq!(
            rider_tier(&b, n, Some(5.0), None, false),
            Some(AvatarTier::Cheap)
        );
        assert_eq!(
            rider_tier(&b, n, Some(5.0), full, false),
            full,
            "kept within the margin"
        );
        assert_eq!(
            rider_tier(&b, n + RANK_MARGIN, Some(5.0), full, false),
            Some(AvatarTier::Cheap)
        );
        assert_eq!(
            rider_tier(&b, 0, Some(90.0), None, false),
            Some(AvatarTier::Cheap)
        );
        assert_eq!(
            rider_tier(
                &b,
                0,
                Some(90.0),
                Some(AvatarTier::Full { signs: true }),
                false
            ),
            Some(AvatarTier::Full { signs: true })
        );
        assert_eq!(
            rider_tier(&b, 20, Some(5.0), None, true),
            Some(AvatarTier::Full { signs: false }),
            "a crash: full"
        );
        assert_eq!(
            rider_tier(&b, 0, Some(1600.0), None, false),
            None,
            "too far"
        );
        assert_eq!(
            rider_tier(&b, 0, Some(1600.0), Some(AvatarTier::Cheap), false),
            Some(AvatarTier::Cheap)
        );
        let d = RiderBudget::default();
        assert_eq!(
            rider_tier(&d, 49, None, None, false),
            Some(AvatarTier::Full { signs: true })
        );
        assert_eq!(
            rider_tier(&d, 0, Some(5000.0), None, false),
            Some(AvatarTier::Full { signs: true }),
            "desktops: all full"
        );
    }

    /// Regression (user report 2026-11-13, "two shadows of the rider"):
    /// at every camera distance exactly one of an avatar's two models
    /// (near or far LOD) casts a shadow, all of its parts, and the switch
    /// lies where both models are in range.
    #[test]
    fn one_model_casts_the_shadow_at_every_distance() {
        assert!(near_range().end_margin.end > LOD_DISTANCE_M);
        assert!(far_range().start_margin.start < LOD_DISTANCE_M);
        assert!(!shadow_from_far_model(near_range().end_margin.start - 0.01));
        assert!(shadow_from_far_model(far_range().start_margin.end));
        let mut view = RideView::new(Route::test_loop());
        view.riders.push(rider(1, ProfileId::Road, true));
        view.riders.push(rider(2, ProfileId::TimeTrial, false));
        let mut app = app(view);
        app.add_plugins(TransformPlugin);
        let cam = app
            .world_mut()
            .spawn((
                Camera3d::default(),
                Transform::default(),
                crate::camera::FollowCamera,
            ))
            .id();
        app.update();
        let entities = app.world().resource::<RiderEntities>().0.clone();
        for d in [3.0, 20.0, 36.5, 39.9, 40.1, 43.5, 60.0, 400.0, 10.0] {
            // One avatar at a time at distance d (the others elsewhere).
            for (i, e) in entities.values().enumerate() {
                let at = app
                    .world()
                    .get::<GlobalTransform>(*e)
                    .unwrap()
                    .translation();
                app.world_mut()
                    .get_mut::<Transform>(cam)
                    .unwrap()
                    .translation = at + Vec3::new(0.0, 0.0, d);
                app.update();
                app.update();
                let mut parts =
                    app.world_mut()
                        .query::<(Entity, &LodPart, Has<bevy::light::NotShadowCaster>)>();
                let mut close_parts = app
                    .world_mut()
                    .query_filtered::<(Entity, Has<bevy::light::NotShadowCaster>), With<ClosePart>>(
                    );
                let w = app.world();
                let root_of = |w: &World, mut r: Entity| {
                    while let Some(c) = w.get::<ChildOf>(r) {
                        r = c.parent();
                    }
                    r
                };
                let rows: Vec<(LodPart, bool)> = parts
                    .iter(w)
                    .filter(|(p, _, _)| root_of(w, *p) == *e)
                    .map(|(_, l, off)| (*l, !off))
                    .collect();
                let casting = |far: bool| rows.iter().filter(|(l, c)| l.far == far && *c).count();
                let all = |far: bool| rows.iter().filter(|(l, _)| l.far == far).count();
                let far = shadow_from_far_model(d);
                assert!(all(true) > 0 && all(false) > 0, "avatar {i}");
                // Close by, the bike's close level casts instead of the
                // group meshes it replaces (`bike_levels`): all of it or
                // none.
                let close: Vec<bool> = close_parts
                    .iter(w)
                    .filter(|(p, _)| root_of(w, *p) == *e)
                    .map(|(_, off)| !off)
                    .collect();
                let close_casts = close.iter().any(|c| *c);
                assert!(
                    !close_casts || close.iter().all(|c| *c),
                    "d {d}: part of the close level casts"
                );
                let handed = if close_casts {
                    all(false) - casting(false)
                } else {
                    0
                };
                assert!(!close_casts || (!far && handed > 0), "d {d}");
                assert_eq!(
                    casting(far) + handed,
                    all(far),
                    "d {d}: the whole model casts"
                );
                assert_eq!(casting(!far), 0, "d {d}: the other model casts none");
                assert_eq!(w.get::<ShadowLod>(*e), Some(&ShadowLod { far }));
            }
        }
    }

    /// What an avatar shows of its bike's levels: (close meshes in range
    /// at `d`, close meshes casting, group meshes the close level
    /// replaces that are in range at `d`, those casting).
    fn levels_at(app: &mut App, avatar: Entity, d: f32) -> (usize, usize, usize, usize) {
        let in_range = |r: &VisibilityRange| d >= r.start_margin.start && d < r.end_margin.end;
        let mut close = app.world_mut().query_filtered::<(
            Entity,
            &VisibilityRange,
            Has<bevy::light::NotShadowCaster>,
            &ChildOf,
        ), With<ClosePart>>();
        let mut group = app.world_mut().query_filtered::<(
            &VisibilityRange,
            Has<bevy::light::NotShadowCaster>,
            &ChildOf,
        ), With<LodPart>>();
        let w = app.world();
        let root_of = |mut r: Entity| {
            while let Some(c) = w.get::<ChildOf>(r) {
                r = c.parent();
            }
            r
        };
        let mine: Vec<_> = close
            .iter(w)
            .filter(|(e, ..)| root_of(*e) == avatar)
            .collect();
        // The rig nodes the close nodes hang on.
        let rigs: Vec<Entity> = mine
            .iter()
            .map(|(_, _, _, c)| w.get::<ChildOf>(c.parent()).unwrap().parent())
            .collect();
        let replaced: Vec<_> = group
            .iter(w)
            .filter(|(_, _, c)| rigs.contains(&c.parent()))
            .collect();
        (
            mine.iter().filter(|(_, r, ..)| in_range(r)).count(),
            mine.iter().filter(|(_, _, off, _)| !off).count(),
            replaced.iter().filter(|(r, ..)| in_range(r)).count(),
            replaced.iter().filter(|(_, off, _)| !off).count(),
        )
    }

    /// Riders' and bikes' meshes hold 16-bit indices: in a WebGL 2 browser
    /// all meshes' 32-bit indices share one buffer that grows by half and
    /// never shrinks, and the bikes' close level pushed it a step further
    /// (`make test-web-riders-memory`: 4 MB of GPU memory kept after 40
    /// riders had left).
    #[test]
    fn riders_and_bikes_hold_small_indices() {
        let mut meshes = Assets::<Mesh>::default();
        let mut seen = 0;
        let mut check = |m: &Model, rider: bool| {
            for i in 0..m.nodes.len() {
                for part in node_parts(m, i, rider, &mut meshes) {
                    let mesh = meshes.get(&part.mesh).unwrap();
                    assert!(
                        matches!(mesh.indices(), Some(bevy::mesh::Indices::U16(_))),
                        "{}",
                        m.nodes[i].name
                    );
                    seen += 1;
                }
            }
        };
        check(ocw_assets::shipped::rider_model(), true);
        for p in ProfileId::ALL {
            check(ocw_assets::shipped::bike_model(p), false);
            check(ocw_assets::shipped::bike_close(p).unwrap(), false);
        }
        assert!(seen > 200, "{seen}");
    }

    /// The bikes' close level (the realism plan's bikes, BK1): the
    /// nearest bikes within 12 m of the camera show it – at most the
    /// quality level's cap, the own bike among them –, under the wheels'
    /// rig nodes (so it turns with them), with the group meshes it
    /// replaces out of range and exactly one of the two casting; farther
    /// away, without a place or in the `group` mode a bike has none, and
    /// the console's modes force one level.
    #[test]
    fn the_nearest_bikes_show_their_close_level() {
        use crate::bike_level::{CLOSE_FADE_M, CLOSE_M, CloseBikeCap};
        let mut view = RideView::new(Route::test_loop());
        // Twelve riders 1 m apart, the own one first; the third on a bike
        // with fitted parts.
        for i in 0..12u32 {
            let mut r = rider(
                i + 1,
                ProfileId::ALL[i as usize % ProfileId::ALL.len()],
                i == 0,
            );
            r.state.distance = 10.0 + f64::from(i);
            if i == 2 {
                r.bike = ProfileId::Road;
                r.parts = vec!["wheels.road-carbon.top".into()];
            }
            view.riders.push(r);
        }
        let mut app = app(view);
        app.add_plugins(TransformPlugin);
        // No camera (headless runs): no close level at all.
        settle(&mut app, 10);
        for _ in 0..30 {
            app.update();
        }
        assert_eq!(close_bikes_shown(app.world_mut()), 0);
        let entities = app.world().resource::<RiderEntities>().0.clone();
        let own = entities[&RiderId(1)];
        let at =
            |app: &App, e: Entity| app.world().get::<GlobalTransform>(e).unwrap().translation();
        let own_at = at(&app, own);
        let cam = app
            .world_mut()
            .spawn((
                Camera3d::default(),
                Transform::from_translation(own_at),
                crate::camera::FollowCamera,
            ))
            .id();
        levels_settle(&mut app);
        // High: three bikes, the nearest (the riders are 1 m apart: the
        // first three), the own one among them.
        let shown = |app: &mut App| -> Vec<u32> {
            let mut q = app.world_mut().query::<(&Avatar, &BikeLevels)>();
            let mut ids: Vec<u32> = q
                .iter(app.world())
                .filter(|(_, l)| l.limit() > 0.0)
                .map(|(a, _)| a.id.0)
                .collect();
            ids.sort_unstable();
            ids
        };
        assert_eq!(shown(&mut app), (1..=3).collect::<Vec<_>>());
        for id in 1..=3u32 {
            let e = entities[&RiderId(id)];
            let d = at(&app, e).distance(own_at);
            let (close, close_casts, group, group_casts) = levels_at(&mut app, e, d);
            assert!(close >= 4, "rider {id}: {close} close meshes");
            assert_eq!(close_casts, close, "rider {id}: the close level casts");
            assert_eq!(group, 0, "rider {id}: the group wheels are out of range");
            assert_eq!(group_casts, 0, "rider {id}");
            // … and in range again beyond the fade, where the close
            // level is not.
            let (close, _, group, _) = levels_at(&mut app, e, CLOSE_M + CLOSE_FADE_M + 0.1);
            assert!(close == 0 && group >= 4, "rider {id}: {close} {group}");
        }
        // The close parts hang under their nodes: the wheels turn with
        // theirs, the cranks and rings with the pedals', the bars steer,
        // the pedals stay level, the frame and the seat post stand with
        // theirs.
        {
            let mut q = app
                .world_mut()
                .query_filtered::<(&Name, &ChildOf), Without<Mesh3d>>();
            let w = app.world();
            let under: Vec<String> = q
                .iter(w)
                .filter(|(n, _)| n.as_str().starts_with("close_"))
                .map(|(n, c)| format!("{n} under {}", w.get::<Name>(c.parent()).unwrap()))
                .collect();
            for node in [
                "wheel_front",
                "wheel_rear",
                "crank",
                "bike",
                "saddle",
                "handlebar",
                "pedal_l",
                "pedal_r",
            ] {
                let want = format!("close_{node} under {node}");
                let n = under.iter().filter(|u| **u == want).count();
                assert_eq!(n, 3, "{want}: {under:?}");
            }
            assert_eq!(under.len(), 24, "{under:?}");
        }
        // The others (3 – 11 m away, inside the range) have no place.
        for id in 4..=12u32 {
            let e = entities[&RiderId(id)];
            assert_eq!(levels_at(&mut app, e, 5.0).0, 0, "rider {id}");
        }
        // Medium: two; the one that loses its place fades out and its
        // group wheels cast again.
        app.insert_resource(crate::quality::RenderQuality(
            crate::quality::QualityPreset::of(crate::quality::QualityLevel::Medium),
        ));
        levels_settle(&mut app);
        assert_eq!(shown(&mut app), vec![1, 2]);
        let e = entities[&RiderId(3)];
        let mut q = app.world_mut().query_filtered::<(
            &ChildOf,
            &VisibilityRange,
            Has<bevy::light::NotShadowCaster>,
        ), With<LodPart>>();
        let w = app.world();
        let wheel = w
            .get::<BikeLevels>(e)
            .unwrap()
            .nodes
            .iter()
            .find(|(n, _)| n == bike_nodes::WHEEL_FRONT)
            .unwrap()
            .1;
        let rows: Vec<_> = q.iter(w).filter(|(c, ..)| c.parent() == wheel).collect();
        assert!(rows.len() >= 2);
        for (_, range, off) in rows {
            assert!(*range == near_range() && !off, "the group wheel is back");
        }
        // Low, phones, WebGL 2: the own bike alone.
        app.insert_resource(crate::quality::RenderQuality(
            crate::quality::QualityPreset::of(crate::quality::QualityLevel::Low),
        ));
        levels_settle(&mut app);
        assert_eq!(shown(&mut app), vec![1]);
        app.insert_resource(crate::quality::RenderQuality::default());
        app.insert_resource(crate::webgl::OnWebGl(true));
        levels_settle(&mut app);
        assert_eq!(shown(&mut app), vec![1], "WebGL 2");
        app.insert_resource(crate::webgl::OnWebGl(false));
        // A measured cap below the level's.
        app.insert_resource(CloseBikeCap(Some(2)));
        levels_settle(&mut app);
        assert_eq!(shown(&mut app), vec![1, 2]);
        app.insert_resource(CloseBikeCap(None));
        // The console's modes: all, none, the far model.
        app.insert_resource(BikeLevelMode::Close);
        levels_settle(&mut app);
        assert_eq!(shown(&mut app).len(), 12);
        app.insert_resource(BikeLevelMode::Group);
        levels_settle(&mut app);
        assert!(shown(&mut app).is_empty());
        let mut q = app.world_mut().query_filtered::<(), With<ClosePart>>();
        assert_eq!(q.iter(app.world()).count(), 0, "the close meshes are gone");
        app.insert_resource(BikeLevelMode::Far);
        app.update();
        app.update();
        let mut q = app.world_mut().query::<(&LodPart, &VisibilityRange)>();
        for (part, range) in q.iter(app.world()) {
            let seen = 5.0 < range.end_margin.end;
            assert_eq!(seen, part.far, "the far model alone");
        }
        app.insert_resource(BikeLevelMode::Auto);
        levels_settle(&mut app);
        let mut q = app.world_mut().query::<(&LodPart, &VisibilityRange)>();
        assert!(
            q.iter(app.world())
                .all(|(part, range)| part.far == (range.start_margin.end > 30.0)),
            "the ranges are back"
        );
        assert_eq!(shown(&mut app), (1..=3).collect::<Vec<_>>());
        // The camera leaves: beyond the fade no bike keeps its close level.
        app.world_mut()
            .get_mut::<Transform>(cam)
            .unwrap()
            .translation = own_at + Vec3::new(0.0, 60.0, 0.0);
        app.update();
        app.update();
        assert!(shown(&mut app).is_empty());
    }

    /// Regression (the review of the bikes): a fitted bike's close level
    /// was built within the frame that first showed it – 100 ms and more.
    /// It is made ready beside the ride: until it is there the bike shows
    /// its group level, and one that is not wanted any more is let go.
    #[test]
    fn no_frame_waits_for_a_close_bike() {
        let mut view = RideView::new(Route::test_loop());
        let mut r = rider(1, ProfileId::Road, true);
        r.state.distance = 10.0;
        r.parts = vec!["wheels.road-carbon.top".into()];
        view.riders.push(r);
        let mut app = app(view);
        app.add_plugins(TransformPlugin);
        settle(&mut app, 10);
        app.update();
        let own = app.world().resource::<RiderEntities>().0[&RiderId(1)];
        let fitted = app.world().get::<BikeLevels>(own).unwrap();
        assert!(!fitted.variants.is_empty());
        let at = app.world().get::<GlobalTransform>(own).unwrap();
        let cam = Transform::from_translation(at.translation());
        let cam = app
            .world_mut()
            .spawn((Camera3d::default(), cam, crate::camera::FollowCamera))
            .id();
        let building = |app: &App| {
            let lib = app.world().resource::<RiderLibrary>().0.as_ref().unwrap();
            lib.close_build.is_some()
        };
        let mut frames = 0;
        while !building(&app) {
            assert_eq!(close_bikes_shown(app.world_mut()), 0, "built in its frame");
            app.update();
            frames += 1;
            assert!(frames < 5, "the close level is asked for");
        }
        assert_eq!(close_bikes_shown(app.world_mut()), 0);
        let mut close = app.world_mut().query_filtered::<(), With<ClosePart>>();
        assert_eq!(close.iter(app.world()).count(), 0);
        let mut group = app.world_mut().query::<(&LodPart, &VisibilityRange)>();
        assert!(
            group
                .iter(app.world())
                .all(|(p, r)| p.far || *r == near_range()),
            "the group level is all there"
        );
        levels_settle(&mut app);
        assert_eq!(close_bikes_shown(app.world_mut()), 1);
        assert!(close.iter(app.world()).count() > 10);
        // Another bike's is begun, and the camera leaves before it is
        // there.
        let lib = app.world_mut().resource_mut::<RiderLibrary>().into_inner();
        let key = (ProfileId::Folding, vec!["computer-large".to_string()]);
        lib.0.as_mut().unwrap().close_build = Some(CloseBuild::start(key, false));
        app.world_mut()
            .get_mut::<Transform>(cam)
            .unwrap()
            .translation += Vec3::Y * 60.0;
        app.update();
        app.update();
        assert!(!building(&app), "nobody wants it");
    }

    /// Where there is one thread for everything (a browser), a close level
    /// is built a few milliseconds a frame.
    #[test]
    fn a_browser_builds_a_close_bike_over_many_frames() {
        let key = (ProfileId::RoadAero, vec!["wheel-carbon-50".to_string()]);
        let mut build = CloseBuild::start(key, true);
        let (mut frames, mut worst) = (0, 0.0f64);
        let model = loop {
            let t = std::time::Instant::now();
            let done = build.poll();
            worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
            frames += 1;
            if let Some(m) = done {
                break m.unwrap();
            }
        };
        println!("{frames} frames, the longest {worst:.1} ms");
        assert!(frames > 1, "{frames}");
        assert!(model.get().has_close_level());
    }

    /// Every bike type is its shipped model with the rider on it; head
    /// wear and kit follow the rider and the bike.
    #[test]
    fn avatars_are_the_shipped_models() {
        let mut view = RideView::new(Route::test_loop());
        for (i, p) in ProfileId::ALL.iter().enumerate() {
            view.riders.push(rider(i as u32 + 1, *p, i == 0));
        }
        let mut app = app(view);
        settle(&mut app, 10);
        let entities = app.world().resource::<RiderEntities>().0.clone();
        assert_eq!(entities.len(), ProfileId::ALL.len());
        let rider = ocw_assets::shipped::rider_model();
        let prims = |name: &str| {
            let i = rider.node(name).unwrap();
            (0..rider.nodes.len())
                .filter(|j| rider.is_below(*j, i))
                .map(|j| rider.nodes[j].primitives.len())
                .sum::<usize>()
        };
        let full = |m: &Model| m.nodes.iter().map(|n| n.primitives.len()).sum::<usize>();
        let look = RiderLook {
            pattern: ocw_core::KitPattern::Band,
            ..Default::default()
        };
        // (A hidden face shape's lines and jaw are hidden with it: counted
        // once, 4N Q35.)
        let skipped = hidden_rider_nodes(Some(&look), &[]);
        let hidden: usize = skipped
            .iter()
            .filter(|n| {
                let i = rider.node(n).unwrap();
                !skipped
                    .iter()
                    .any(|o| o != *n && rider.is_below(i, rider.node(o).unwrap()))
            })
            .map(|n| prims(n))
            .sum();
        for (i, p) in ProfileId::ALL.iter().enumerate() {
            let e = entities[&RiderId(i as u32 + 1)];
            let shown = shown_meshes(&mut app, e).len();
            let bike = full(ocw_assets::shipped::bike_model(*p));
            // The whole bike (with its far LOD), the rider in the base kit
            // (the road helmet on every bike) with the band.
            // One hand shape per hand shown (spec §14 Phase 4, 4N).
            let hands: usize = ocw_assets::rider::hand::others(HandShape::Relaxed)
                .iter()
                .map(|n| prims(n))
                .sum();
            let expect = bike + full(rider) - hidden - hands;
            assert_eq!(shown, expect, "{p:?}");
            assert!(app.world().get::<AvatarRig>(e).is_some());
        }
        assert!(hidden_rider_nodes(Some(&look), &[]).contains(&nodes::HELMET_AERO));
        assert!(!hidden_rider_nodes(Some(&look), &[]).contains(&nodes::HELMET_ROAD));
        // The back pockets (spec §2.6): on every jersey but the skinsuit,
        // their accent band only with the designer's second colour.
        use ocw_assets::rider::{POCKET_BAND, POCKETS};
        let plain = hidden_rider_nodes(Some(&look), &[]);
        assert!(!plain.contains(&POCKETS) && plain.contains(&POCKET_BAND));
        let mut accent = look;
        accent.design.second = Some(ocw_core::Rgb(0x101010));
        assert!(!hidden_rider_nodes(Some(&accent), &[]).contains(&POCKET_BAND));
        let suit = hidden_rider_nodes(Some(&accent), &["skinsuit".to_string()]);
        assert!(suit.contains(&POCKETS) && suit.contains(&POCKET_BAND));
    }

    /// Materials per node and LOD (spec §14 Phase 8 T6): near parts
    /// with the gear shader take their kind from slot and node, the
    /// jersey with the design's pattern and number –, every far part and
    /// the ghost with a plain material, the far jersey in the pattern's
    /// dominant colour; near meshes carry their rest coordinates.
    #[test]
    fn materials_follow_the_node_and_the_lod() {
        let mut view = RideView::new(Route::test_loop());
        let mut r = rider(1, ProfileId::Road, false);
        let look = RiderLook {
            jersey: ocw_core::Rgb(0x1E88E5),
            pattern: ocw_core::KitPattern::Stripes,
            design: ocw_core::KitDesign {
                second: Some(ocw_core::Rgb(0xF2F2EE)),
                number: 21,
                ..Default::default()
            },
            ..Default::default()
        };
        r.look = Some(look);
        view.riders.push(r);
        let mut app = app(view);
        app.update();
        let w = app.world_mut();
        let mut q = w.query::<(
            &ChildOf,
            &LodPart,
            &Mesh3d,
            Option<&MeshMaterial3d<GearMaterial>>,
            Option<&MeshMaterial3d<StandardMaterial>>,
        )>();
        let rows: Vec<_> = q
            .iter(w)
            .map(|(c, l, m, g, s)| (c.parent(), l.far, m.0.clone(), g.cloned(), s.cloned()))
            .collect();
        let (mut near, mut far, mut jerseys, mut far_jerseys) = (0, 0, 0, 0);
        let (mut plain_near, mut clear_coated) = (0, 0);
        let mut kinds = std::collections::BTreeSet::new();
        let mut saddle = std::collections::BTreeSet::new();
        let mut skin = std::collections::BTreeSet::new();
        for (parent, is_far, mesh, g, s) in rows {
            let node = w
                .get::<Name>(parent)
                .map(|n| n.to_string())
                .unwrap_or_default();
            let has_uv = w
                .resource::<Assets<Mesh>>()
                .get(&mesh)
                .unwrap()
                .attribute(Mesh::ATTRIBUTE_UV_1)
                .is_some();
            if is_far {
                far += 1;
                assert!(g.is_none() && !has_uv, "{node}: far parts are plain");
                let m = w
                    .resource::<Assets<StandardMaterial>>()
                    .get(&s.expect("a plain material").0)
                    .unwrap();
                if m.base_color == Color::srgb_u8(0x1E, 0x88, 0xE5) {
                    far_jerseys += 1;
                }
            } else {
                near += 1;
                assert!(has_uv, "{node}: near meshes carry their rest coordinates");
                let Some(g) = g else {
                    // Painted, plain and plastic parts: the standard material.
                    let m = w
                        .resource::<Assets<StandardMaterial>>()
                        .get(&s.expect("a material").0)
                        .unwrap();
                    plain_near += 1;
                    if m.clearcoat > 0.0 {
                        clear_coated += 1;
                    }
                    continue;
                };
                let m = w.resource::<Assets<GearMaterial>>().get(&g.0).unwrap();
                let l = m.extension.look;
                kinds.insert(l.kind());
                if l.kind() == gear::GearKind::Plain.code() {
                    skin.insert(node.clone());
                }
                if l.mode.y == 1.0 {
                    jerseys += 1;
                    assert_eq!(l.mode.z, ocw_core::KitPattern::Stripes.wire() as f32);
                    assert_eq!(l.params.x, 21.0, "the race number");
                }
                if node == ocw_assets::pose::bike_nodes::SADDLE {
                    saddle.insert(l.kind());
                }
            }
        }
        assert!(near > 20 && far > 3, "{near} {far}");
        // The scalp under the hair and both legs under the kit must
        // use the same eye-relative projection as their outer layer.
        for node in [nodes::HEAD]
            .into_iter()
            .chain(nodes::THIGH)
            .chain(nodes::SHIN)
        {
            assert!(skin.contains(node), "{node} missing from {skin:?}");
        }
        // The saddle: leather (its rails: metal).
        assert!(
            saddle.contains(&gear::GearKind::Leather.code()),
            "{saddle:?}"
        );
        assert!(jerseys > 0 && far_jerseys > 0);
        // Plain parts such as an unpatterned helmet still batch on
        // standard materials, some with a clear coat.
        assert!(
            plain_near > 5 && clear_coated > 0,
            "{plain_near} {clear_coated}"
        );
        for k in [
            gear::GearKind::Metal,
            gear::GearKind::Tyre,
            gear::GearKind::Knit,
            gear::GearKind::Lycra,
            gear::GearKind::Leather,
            gear::GearKind::Grip,
        ] {
            assert!(
                kinds.contains(&k.code()),
                "{k:?} on the road bike and rider"
            );
        }
    }

    /// Others see your look (spec 4C): the worn kit's variants, the
    /// character's skin and hair, the body height (scaled rider, saddle
    /// moved) and build (girth) on their avatar.
    #[test]
    fn avatars_wear_the_kit_and_the_character() {
        let mut view = RideView::new(Route::test_loop());
        let mut r = rider(1, ProfileId::Road, false);
        r.look = Some(RiderLook {
            character: ocw_core::Character {
                height_cm: 195,
                shape: ocw_core::BodyShape::Ample,
                skin: 10,
                hair: 3,
                ..Default::default()
            },
            ..Default::default()
        });
        r.parts = vec!["helmet.tt.top".into(), "wheels.road-carbon.top".into()];
        view.riders.push(r);
        let mut app = app(view);
        for _ in 0..3 {
            app.update();
        }
        let e = app.world().resource::<RiderEntities>().0[&RiderId(1)];
        let look = app.world().get::<AvatarLook>(e).unwrap().clone();
        assert_eq!(look.kit, vec!["helmet-tt".to_string()]);
        assert_eq!(
            look.variants,
            part_variants(&["wheels.road-carbon.top".into()])
        );
        assert!(!look.variants.is_empty());
        let rig = app.world().get::<AvatarRig>(e).unwrap();
        assert!((rig.scale - 195.0 / 178.0).abs() < 1e-5);
        let base = ocw_assets::shipped::bike_rig(ProfileId::Road);
        assert!(rig.bike.saddle.y > base.saddle.y + 0.03, "a higher saddle");
        // Named nodes: the TT helmet and the ponytail are there, the road
        // helmet is not.
        let mut names = app.world_mut().query::<&Name>();
        let names: Vec<String> = names.iter(app.world()).map(|n| n.to_string()).collect();
        assert!(names.iter().any(|n| n == nodes::HELMET_AERO));
        assert!(names.iter().any(|n| n == ocw_assets::rider::opt::HAIR_TAIL));
        assert!(!names.iter().any(|n| n == nodes::HELMET_ROAD));
        let c = avatar_colours(RiderId(1), false, look.look.as_ref());
        let [r8, g8, b8] = ocw_core::character::SKIN_TONES[10].channels();
        assert_eq!(c.skin, Color::srgb_u8(r8, g8, b8));
        assert_eq!(
            tint_color("skin", [1.0; 4], &c),
            c.skin,
            "the skin slot takes the look's tone"
        );
    }

    /// The pose follows the ride: standing on a steep climb, wheels
    /// turning, cranks level and still when freewheeling.
    #[test]
    fn animation_follows_the_ride() {
        // A 10 % climb.
        let mut view = view(vec![[0.0, 0.0, 0.0], [0.0, 50.0, -500.0]]);
        let mut r = rider(1, ProfileId::Road, false);
        r.power_w = 320.0;
        r.state.speed = 4.0;
        view.riders.push(r);
        let mut app = app(view);
        for _ in 0..60 {
            app.update();
        }
        let e = app.world().resource::<RiderEntities>().0[&RiderId(1)];
        let rig = |app: &App| {
            let r = app.world().get::<AvatarRig>(e).unwrap();
            (r.riding(), r.params(), r.pelvis, r.wheels[0])
        };
        let (state, params, pelvis, wheel) = rig(&app);
        assert_eq!(state, Riding::Standing);
        assert!(params.stand > 0.9, "{params:?}");
        // Standing: the hips are well above the saddle.
        let saddle = ocw_assets::shipped::bike_rig(ProfileId::Road).saddle;
        let y = app.world().get::<Transform>(pelvis).unwrap().translation.y;
        assert!(y > saddle.y + 0.12, "{y} vs saddle {}", saddle.y);
        // The wheels turn: 4 m/s for 20 ms on a 0.34 m wheel.
        let a = app.world().get::<Transform>(wheel).unwrap().rotation;
        app.update();
        let b = app.world().get::<Transform>(wheel).unwrap().rotation;
        assert!(a.angle_between(b) > 0.2, "{}", a.angle_between(b));
        // Freewheeling (no power): seated, cranks level and still.
        app.world_mut().resource_mut::<RideView>().riders[0].power_w = 0.0;
        for _ in 0..100 {
            app.update();
        }
        let (state, params, ..) = rig(&app);
        assert_eq!(state, Riding::Coasting);
        assert!(params.stand < 0.05);
        let level = (params.crank - std::f32::consts::FRAC_PI_2).abs() < 0.01
            || (params.crank - 3.0 * std::f32::consts::FRAC_PI_2).abs() < 0.01;
        assert!(level, "crank {}", params.crank);
    }

    /// The ponytails and braids swing (spec 14 Phase 4, 4S F4): a riding
    /// rider's ponytail and two braids turn their joints, within the
    /// swing's limits; short hair has no lock; far from the camera (beyond
    /// 25 m) every lock is back in the still pose and stays there.
    #[test]
    fn the_ponytails_and_braids_swing_near_and_rest_far() {
        use ocw_assets::hair_swing::{MAX_BACK, MAX_FORWARD, MAX_SIDE};
        let mut view = view(vec![[0.0, 0.0, 0.0], [0.0, 0.0, -500.0]]);
        let looks = [3u8, 17, 0];
        for (k, hair) in looks.iter().enumerate() {
            let mut r = rider(k as u32 + 1, ProfileId::Road, false);
            r.power_w = 250.0;
            r.state.speed = 9.0;
            r.look = Some(RiderLook {
                character: ocw_core::Character {
                    hair: *hair,
                    base: ocw_core::BaseBody::B,
                    ..Default::default()
                },
                ..Default::default()
            });
            view.riders.push(r);
        }
        let mut app = app(view);
        let ents = |app: &App| app.world().resource::<RiderEntities>().0.clone();
        let mut most = [0.0f32; 3];
        for _ in 0..120 {
            app.update();
            let e = ents(&app);
            for k in 0..3 {
                let rig = app
                    .world()
                    .get::<AvatarRig>(e[&RiderId(k as u32 + 1)])
                    .unwrap();
                for t in rig.hair_swing() {
                    assert!(t.x <= MAX_BACK + 1e-4 && t.x >= -MAX_FORWARD - 1e-4, "{t}");
                    assert!(t.y.abs() <= MAX_SIDE + 1e-4, "{t}");
                    most[k] = most[k].max(t.length());
                }
            }
        }
        let e = ents(&app);
        let locks = |app: &App, id: u32| {
            app.world()
                .get::<AvatarRig>(e[&RiderId(id)])
                .unwrap()
                .locks
                .iter()
                .map(|l| l.joints.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(locks(&app, 1).len(), 1, "one ponytail");
        assert_eq!(locks(&app, 2).len(), 2, "two braids");
        assert!(locks(&app, 3).is_empty(), "short hair");
        assert!(most[0] > 0.05 && most[1] > 0.02, "they swing: {most:?}");
        let turned = |app: &App| {
            locks(app, 1)
                .iter()
                .flatten()
                .map(|j| app.world().get::<Transform>(*j).unwrap().rotation)
                .any(|q| q.angle_between(Quat::IDENTITY) > 1e-3)
        };
        assert!(turned(&app));
        // Far away: back to the still pose.
        app.world_mut().spawn((
            Transform::from_xyz(0.0, 0.0, 400.0),
            GlobalTransform::from_translation(Vec3::new(0.0, 0.0, 400.0)),
            crate::camera::FollowCamera,
        ));
        for _ in 0..30 {
            app.update();
            let rig = app.world().get::<AvatarRig>(e[&RiderId(1)]).unwrap();
            assert!(rig.hair_swing().iter().all(|t| *t == Vec2::ZERO) || !turned(&app));
        }
        assert!(!turned(&app), "the still pose far away");
        let rig = app.world().get::<AvatarRig>(e[&RiderId(1)]).unwrap();
        assert!(rig.hair_swing().iter().all(|t| *t == Vec2::ZERO));
    }

    /// The lips while heard speaking (spec 14 Phase 4 Q24 (a)): the lower
    /// lip of a speaking rider pulses; a muted one (the X mouth) and a
    /// silent one stay closed; the own rider's moves while the own voice
    /// is heard; far away (lod1) nothing moves; the dev command's fake
    /// works without a call.
    #[test]
    fn the_lips_move_while_heard_speaking() {
        let mut view = view(vec![[0.0, 0.0, 0.0], [0.0, 0.0, -500.0]]);
        view.riders.push(rider(1, ProfileId::Road, true));
        view.riders.push(rider(2, ProfileId::Road, false));
        let mut muted = rider(3, ProfileId::Road, false);
        muted.signs.voice_muted = true;
        view.riders.push(muted);
        view.riders.push(rider(4, ProfileId::Road, false));
        let mut app = app(view);
        app.insert_resource(crate::voice::VoiceHud {
            visible: true,
            self_speaking: true,
            speaking: vec![RiderId(2), RiderId(3)],
            ..Default::default()
        });
        let ids = [1, 2, 3, 4];
        let mut max = [0.0f32; 4];
        let mut lip_max = [0.0f32; 4];
        for _ in 0..150 {
            app.update();
            let ents = app.world().resource::<RiderEntities>().0.clone();
            for (k, id) in ids.iter().enumerate() {
                let rig = app.world().get::<AvatarRig>(ents[&RiderId(*id)]).unwrap();
                max[k] = max[k].max(rig.mouth_open());
                let lip = rig.lower_lip.expect("the near model's lower lip");
                let y = app.world().get::<Transform>(lip).unwrap().translation.y;
                lip_max[k] = lip_max[k].max(-y);
            }
        }
        assert!(max[0] > 0.3 && lip_max[0] > 0.001, "own rider: {max:?}");
        assert!(max[1] > 0.3 && lip_max[1] > 0.001, "speaking: {max:?}");
        assert_eq!((max[2], lip_max[2]), (0.0, 0.0), "muted: the X mouth");
        assert_eq!((max[3], lip_max[3]), (0.0, 0.0), "silent");
        // The own voice muted: the own lips close.
        app.world_mut()
            .resource_mut::<crate::voice::VoiceHud>()
            .mic_muted = true;
        for _ in 0..30 {
            app.update();
        }
        let ents = app.world().resource::<RiderEntities>().0.clone();
        let open = |app: &App, id: u32| {
            app.world()
                .get::<AvatarRig>(ents[&RiderId(id)])
                .unwrap()
                .mouth_open()
        };
        assert_eq!(open(&app, 1), 0.0);
        // Far away only lod1 shows: nothing moves.
        let cam = app
            .world_mut()
            .spawn((
                Transform::from_xyz(0.0, 0.0, 400.0),
                GlobalTransform::from_translation(Vec3::new(0.0, 0.0, 400.0)),
                crate::camera::FollowCamera,
            ))
            .id();
        for _ in 0..30 {
            app.update();
        }
        let mut far_max = 0.0f32;
        for _ in 0..60 {
            app.update();
            far_max = far_max.max(open(&app, 2));
        }
        assert_eq!(far_max, 0.0, "lod1 never moves");
        // The dev command's fake speaking, near again, without a call.
        app.world_mut().despawn(cam);
        *app.world_mut().resource_mut::<crate::voice::VoiceHud>() = Default::default();
        app.insert_resource(crate::voice::FakeSpeaking {
            riders: vec![RiderId(4)],
            own: false,
        });
        let mut fake_max = 0.0f32;
        for _ in 0..60 {
            app.update();
            fake_max = fake_max.max(open(&app, 4));
        }
        assert!(fake_max > 0.3, "{fake_max}");
    }

    #[test]
    fn faces_along_the_road_and_offsets_to_the_right() {
        // Road heading east (+x); right of east is south (+z).
        let v = view(vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]]);
        let t = rider_transform(&v.route, 10.0, 0.0);
        assert!(close(t.translation, Vec3::new(10.0, 0.0, 0.0)));
        assert!(close(t.forward().as_vec3(), Vec3::X));
        let right = rider_transform(&v.route, 10.0, 1.5);
        assert!(close(right.translation, Vec3::new(10.0, 0.0, 1.5)));
        assert!(close(right.right().as_vec3(), Vec3::Z));
    }

    #[test]
    fn leans_into_curves() {
        // A circle of radius 50 m, clockwise seen from above (x east, z
        // south): heading east, then turning towards south = right.
        let r = 50.0;
        let pts: Vec<[f64; 3]> = (0..120)
            .map(|i| {
                let a = f64::from(i) / 120.0 * std::f64::consts::TAU;
                [r * a.sin(), 0.0, r - r * a.cos()]
            })
            .collect();
        let v = RideView::new(Route::from_points("c", "C", pts, true, 6.0).unwrap());
        let k = v.route.curvature(80.0);
        assert!((k - 1.0 / r).abs() < 0.002, "curvature {k}");
        // 10 m/s on R 50: atan(100 / (50 * 9.81)) = 11.5° to the right.
        let lean = lean_angle(k, 10.0);
        assert!(
            (lean.to_degrees() - 11.5).abs() < 0.6,
            "{}",
            lean.to_degrees()
        );
        let mut t = rider_transform(&v.route, 80.0, 0.0);
        let up_before = t.up().as_vec3();
        t.rotation *= lean_rotation(lean);
        // The top of the rider moves to the right (towards the centre).
        let shift = (t.up().as_vec3() - up_before).dot(t.right().as_vec3());
        assert!(shift > 0.15, "shift {shift}");
        // Straight road and standing still: upright; capped when too fast.
        let straight = view(vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]]);
        assert!(straight.route.curvature(50.0).abs() < 1e-9);
        assert_eq!(lean_angle(k, 0.0), 0.0);
        assert_eq!(lean_angle(k, 40.0), MAX_LEAN);
        assert_eq!(lean_angle(-k, 40.0), -MAX_LEAN);
    }

    #[test]
    fn lean_steering_turns_and_tilts_the_avatar() {
        let v = view(vec![[0.0, 0.0, 0.0], [500.0, 0.0, 0.0]]);
        let state = ocw_sim::RiderState {
            distance: 100.0,
            speed: 10.0,
            heading: 0.2,
            turn_curvature: 0.02,
            ..Default::default()
        };
        let t = avatar_transform(&v.route, &state, None, &road_rig());
        // Heading east, turned 0.2 rad to the right (towards +z, south).
        let f = t.forward().as_vec3();
        assert!((f.z - 0.2f32.sin()).abs() < 1e-3, "forward {f:?}");
        // Leaning right: the top tilts towards the rider's right.
        let upright = avatar_transform(
            &v.route,
            &ocw_sim::RiderState {
                turn_curvature: 0.0,
                ..state
            },
            None,
            &road_rig(),
        );
        let shift = (t.up().as_vec3() - upright.up().as_vec3()).dot(upright.right().as_vec3());
        assert!(shift > 0.15, "shift {shift}");
        // Off the road (wild mode), on the ground instead of the road plane.
        let ground = Ground(std::sync::Arc::new(|_, _| Some(12.0)));
        let off = ocw_sim::RiderState {
            lateral_offset: 20.0,
            ..state
        };
        // (Leaning about the tyre's crown lifts the origin by a fraction of
        // a millimetre.)
        let y_at = |s: &ocw_sim::RiderState| {
            avatar_transform(&v.route, s, Some(&ground), &road_rig())
                .translation
                .y
        };
        assert!((y_at(&off) - 12.0).abs() < 1e-3, "{}", y_at(&off));
        let on = y_at(&state);
        assert!((on - crate::ROAD_SURFACE_LIFT_M).abs() < 1e-3, "{on}");
        // Just beside the road (1 m of the 2 m blend): halfway onto the ground.
        let edge = ocw_sim::RiderState {
            lateral_offset: v.route.road_width_m() / 2.0 + 1.0,
            ..state
        };
        let y = avatar_transform(&v.route, &edge, Some(&ground), &road_rig())
            .translation
            .y;
        // (The wheels rest on the steep blend: a little higher than the
        // surface under the hubs.)
        let part = (y - crate::ROAD_SURFACE_LIFT_M) / (12.0 - crate::ROAD_SURFACE_LIFT_M);
        assert!((0.45..0.6).contains(&part), "{y}");
    }

    /// Regression (spec §14 Phase 8 T5, wild mode): riders leaving the road
    /// went through the kerbs and the sidewalks; now the wheels roll up
    /// the kerb and ride on the sidewalk.
    #[test]
    #[ignore = "kerbs off until W2d (spec 4.8.10)"]
    fn riders_beside_the_road_ride_up_the_kerb_onto_the_sidewalk() {
        use ocw_world::package::{PavementIndex, RoadStrip};
        let v = view(vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]]);
        // The package's strip under the route: 6 m wide, a 2 m sidewalk on
        // the right (+z) behind a 12 cm kerb.
        let mut dress =
            ocw_world::RoadDress::of_class(ocw_world::graph::RoadClass::Residential, 6.0);
        dress.sidewalk_m = [0.0, 2.0];
        dress.kerb_m = 0.12;
        let strip = RoadStrip {
            class: ocw_world::graph::RoadClass::Residential,
            width_m: 6.0,
            points: vec![[0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
            surface: ocw_world::RoadSurface::Asphalt,
            dress,
            lit: ocw_world::RoadLit::Unknown,
            condition: Default::default(),
        };
        let pavement = Pavement(std::sync::Arc::new(
            ocw_world::world_set::WorldPavement::from_index(PavementIndex::from_strips([&strip])),
        ));
        let ground = Ground(std::sync::Arc::new(|_, _| Some(0.0)));
        let at = |lateral: f64, heading: f64, pv: Option<&Pavement>| {
            let s = ocw_sim::RiderState {
                distance: 50.0,
                lateral_offset: lateral,
                heading,
                speed: 5.0,
                ..Default::default()
            };
            avatar_transform_on(&v.route, &s, Some(&ground), pv, &road_rig())
        };
        let lift = crate::ROAD_SURFACE_LIFT_M;
        // On the sidewalk (1 m beyond the kerb): on its surface.
        let top = lift + 0.12 + 0.02;
        let y = at(4.0, 0.0, Some(&pavement)).translation.y;
        assert!((y - top).abs() < 2e-3, "{y} vs {top}");
        // Before the fix: down in the blend towards the ground, 12 cm inside.
        let old = at(4.0, 0.0, None).translation.y;
        assert!(old < top - 0.1, "{old}");
        // On the road beside the kerb: the road.
        let y = at(2.8, 0.0, Some(&pavement)).translation.y;
        assert!((y - lift).abs() < 2e-3, "{y}");
        // Crossing the kerb at 30°: the front wheel is up on the sidewalk,
        // the rear one still on the road – the bike pitches up, by the kerb.
        let t = at(3.0, 0.5, Some(&pavement));
        let pitch = t.forward().as_vec3().y;
        assert!(pitch > 0.05, "{pitch}");
        // The left side has no sidewalk: the ground blend as before.
        let left = at(-4.0, 0.0, Some(&pavement)).translation.y;
        assert!((left - at(-4.0, 0.0, None).translation.y).abs() < 1e-6);
    }

    #[test]
    fn front_wheel_climbs_a_bump_first() {
        // Flat road at 0 m with a 0.3 m step up at x = 50 (5 cm ramp).
        let pts: Vec<[f64; 3]> = (0..=400)
            .map(|i| {
                let x = f64::from(i) * 0.25;
                [x, if x >= 50.0 { 0.3 } else { 0.0 }, 0.0]
            })
            .collect();
        let v = view(pts);
        let at = |d: f64| {
            let s = ocw_sim::RiderState {
                distance: d,
                speed: 5.0,
                ..Default::default()
            };
            let t = avatar_transform(&v.route, &s, None, &road_rig());
            (
                t.translation.y - crate::ROAD_SURFACE_LIFT_M,
                t.forward().as_vec3().y,
            )
        };
        // Before the step: level. Front wheel on it: nose up, half lifted.
        let (y0, f0) = at(48.0);
        assert!(y0.abs() < 1e-4 && f0.abs() < 1e-4, "{y0} {f0}");
        let (y1, f1) = at(50.0);
        assert!(f1 > 0.2 && (y1 - 0.15).abs() < 0.03, "{y1} {f1}");
        // Both wheels up: level again, 0.3 m higher.
        let (y2, f2) = at(52.0);
        assert!((y2 - 0.3).abs() < 1e-4 && f2.abs() < 1e-4, "{y2} {f2}");
    }

    #[test]
    fn pitches_up_on_climbs() {
        // 10 % climb heading north (-z).
        let v = view(vec![[0.0, 0.0, 0.0], [0.0, 10.0, -100.0]]);
        let t = rider_transform(&v.route, 50.0, 0.0);
        let f = t.forward().as_vec3();
        assert!(f.y > 0.09 && f.y < 0.11, "forward {f:?}");
        assert!(f.z < -0.99);
        assert!((t.translation.y - 5.0).abs() < 0.1);
    }
}
