//! The Open Cycling World game protocol (spec §6.2).
//!
//! Messages are defined in `proto/ocw/v1/messages.proto` and generated with
//! `prost`. This crate also converts between wire types and simulation types,
//! including the quantization of rider state. It is transport-independent:
//! the in-process local server and the QUIC transport (Phase 5) carry the same
//! encoded bytes.

pub mod v1 {
    #![allow(clippy::all)]
    include!(concat!(env!("OUT_DIR"), "/ocw.v1.rs"));
}

pub mod join;
pub mod live_air;
pub mod live_road;
pub mod photo;
#[cfg(any(test, feature = "testkit"))]
pub mod testkit;
pub mod traffic;
pub mod vehicles;
pub use photo::{photo_from_wire, photo_message, photo_to_wire};
mod weather;
pub use weather::{
    MAX_CELLS, PhysicsRule, WeatherChange, WeatherInfo, cell_middle, choice_from_wire,
    choice_to_wire, event_weather_from_wire, event_weather_to_wire, grid_pos,
    physics_rule_from_wire, physics_rule_to_wire, real_from_wire, real_to_wire, session_weather,
    session_weather_with, temperature_at_from_wire, temperature_at_to_wire, weather_cell_from_wire,
    weather_cell_to_wire, weather_change, weather_from_wire, weather_info, weather_request,
    weather_to_wire, weather_zone,
};

use ocw_core::RiderId;
use ocw_sim::{Event, EventKind, EventPhase, EventSpec, RiderState, Standing, TurnChoice};
use ocw_world::graph::{EdgeId, VertexId};
use ocw_world::network::ring::RingExit;
use ocw_world::{RoadNetwork, Segment, TurnReason};
use prost::Message;

/// Version exchanged in `Hello` / `Welcome`.
pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum ProtocolError {
    #[error("malformed message: {0}")]
    Decode(#[from] prost::DecodeError),
    #[error("message has no content")]
    Empty,
}

pub fn encode<M: Message>(msg: &M) -> Vec<u8> {
    msg.encode_to_vec()
}

pub fn decode_client(bytes: &[u8]) -> Result<v1::client_message::Msg, ProtocolError> {
    v1::ClientMessage::decode(bytes)?
        .msg
        .ok_or(ProtocolError::Empty)
}

pub fn decode_server(bytes: &[u8]) -> Result<v1::server_message::Msg, ProtocolError> {
    v1::ServerMessage::decode(bytes)?
        .msg
        .ok_or(ProtocolError::Empty)
}

pub fn client_message(msg: v1::client_message::Msg) -> v1::ClientMessage {
    v1::ClientMessage { msg: Some(msg) }
}

pub fn server_message(msg: v1::server_message::Msg) -> v1::ServerMessage {
    v1::ServerMessage { msg: Some(msg) }
}

impl From<ocw_core::RiderProfile> for v1::RiderProfile {
    fn from(p: ocw_core::RiderProfile) -> Self {
        Self {
            rider_mass_kg: p.rider_mass_kg as f32,
            bike_mass_kg: p.bike_mass_kg as f32,
            cda_m2: p.cda_m2 as f32,
            crr: p.crr as f32,
        }
    }
}

impl From<v1::RiderProfile> for ocw_core::RiderProfile {
    fn from(p: v1::RiderProfile) -> Self {
        Self {
            rider_mass_kg: f64::from(p.rider_mass_kg),
            bike_mass_kg: f64::from(p.bike_mass_kg),
            cda_m2: f64::from(p.cda_m2),
            crr: f64::from(p.crr),
            ..Self::default()
        }
    }
}

/// The full look with the character and the kit design (Hello,
/// BikeChange, RiderBuild).
///
/// Wire completeness (spec 11.4.3 T5): the look, the character and the
/// kit design are destructured without `..` and the wire look is built
/// without `..`, so a new field on either side does not compile until it
/// is mapped here (and in [`character`] / [`kit_design`] for the way
/// back; the property test `every_look_survives_the_wire` checks that).
impl From<ocw_core::RiderLook> for v1::RiderLook {
    fn from(l: ocw_core::RiderLook) -> Self {
        let ocw_core::RiderLook {
            frame,
            jersey,
            helmet,
            pattern,
            character,
            design,
        } = l;
        let c = character.validated();
        let ocw_core::Character {
            height_cm,
            base,
            shape,
            age,
            skin,
            face,
            hair,
            hair_colour,
            greying,
            moustache,
            beard,
            facial_hair_colour,
            glasses,
            eyes,
            hairline,
            lens,
            glasses_frame,
            face_slider,
            lip_makeup,
            eyeliner,
            fringe,
            hair_tie,
        } = c;
        let ocw_core::KitDesign {
            second,
            third,
            number,
            helmet_pattern,
            shorts,
            socks,
            shoes,
            gloves,
            helmet_finish,
            shoe_finish,
            cut,
        } = design.validated();
        Self {
            // The snapshots' part (`snapshot_look`).
            frame_rgb: frame.0,
            jersey_rgb: jersey.0,
            helmet_rgb: helmet.0,
            kit_pattern: pattern.wire(),
            height_cm: Some(u32::from(height_cm)),
            // For older apps: the nearest W4 build and face (spec §14
            // Phase 4, 4N N12).
            body_build: Some(shape.nearest_build().wire()),
            skin: Some(u32::from(ocw_core::character::skin_to_legacy(skin))),
            skin_tone: Some(u32::from(skin)),
            face: Some(u32::from(c.legacy_face())),
            // An older app draws the nearest of the styles it knows (4S
            // F4); the new style comes in `hair_style`.
            hair: Some(u32::from(ocw_core::character::hair_fallback(hair))),
            hair_style: (hair >= ocw_core::character::HAIR_F4_FIRST).then_some(u32::from(hair)),
            fringe: fringe.then_some(true),
            hair_tie: (hair_tie != 0).then_some(u32::from(hair_tie)),
            hair_rgb: Some(hair_colour.0),
            glasses: Some(u32::from(glasses)),
            eye_colour: (eyes != 0).then_some(u32::from(eyes)),
            face_shape: (face != 0).then_some(u32::from(face)),
            hairline: hairline.map(ocw_core::Hairline::wire),
            lens_rgb: lens.map(|c| c.0),
            glasses_frame_rgb: glasses_frame.map(|c| c.0),
            body_type: Some(base.legacy_wire()),
            body_kind: (base.legacy_wire() != base.wire()).then_some(base.wire()),
            appearance_age: Some(age.wire()),
            moustache: Some(u32::from(moustache)),
            beard: Some(u32::from(beard)),
            facial_hair_rgb: facial_hair_colour.map(|c| c.0),
            greying: (!greying).then_some(false),
            body_shape: Some(shape.wire()),
            kit_second_rgb: second.map(|c| c.0),
            kit_third_rgb: third.map(|c| c.0),
            race_number: (number > 0).then_some(u32::from(number)),
            helmet_pattern: helmet_pattern.then_some(true),
            shorts_rgb: shorts.map(|c| c.0),
            socks_rgb: socks.map(|c| c.0),
            shoes_rgb: shoes.map(|c| c.0),
            gloves_rgb: gloves.map(|c| c.0),
            helmet_finish: Some(helmet_finish.wire()),
            shoe_finish: Some(shoe_finish.wire()),
            kit_cut: (cut != ocw_core::KitCut::Auto).then_some(cut.wire()),
            face_slider: (face_slider != ocw_core::character::FACE_SLIDER_MALE)
                .then_some(u32::from(face_slider)),
            lip_makeup: (lip_makeup != 0).then_some(u32::from(lip_makeup)),
            eyeliner: (eyeliner != 0).then_some(u32::from(eyeliner)),
        }
    }
}

/// The look as the snapshots carry it: only the colours and the pattern
/// (the character comes once per change in `RiderBuild.look`, spec §14
/// Phase 4, 4C).
pub fn snapshot_look(l: &ocw_core::RiderLook) -> v1::RiderLook {
    v1::RiderLook {
        frame_rgb: l.frame.0,
        jersey_rgb: l.jersey.0,
        helmet_rgb: l.helmet.0,
        kit_pattern: l.pattern.wire(),
        ..Default::default()
    }
}

/// The largest encoded `RiderLook` a server takes (spec §14 Phase 4, 4N
/// N12): a larger one is replaced by the default look. 160 since the face
/// slider and the make-up (4S F3: the fullest look 137 bytes; it was 128,
/// which a server before F3 still applies – there only a look with nearly
/// every field set falls back to the default); the hair style, fringe and
/// tie of 4S F4 add up to 9 bytes (the fullest look 146), the frame colour
/// of the cycling glasses (4C) 6 (152).
pub const MAX_LOOK_BYTES: usize = 160;

/// A look a client sent (Hello, BikeChange), as the server takes it
/// (spec §14 Phase 4, 4N N12): the default look when it is larger than
/// [`MAX_LOOK_BYTES`], else validated. Any body shape for any weight
/// (Q23). Looks only, never physics.
pub fn look_from_client(l: &v1::RiderLook) -> ocw_core::RiderLook {
    if prost::Message::encoded_len(l) > MAX_LOOK_BYTES {
        return ocw_core::RiderLook::default();
    }
    ocw_core::RiderLook::from(l)
}

/// The character of a look from the network, validated (absent fields:
/// the default's).
pub fn character(l: &v1::RiderLook) -> ocw_core::Character {
    let d = ocw_core::Character::default();
    let small = |v: Option<u32>, d: u8| v.map_or(d, |v| v.min(255) as u8);
    // An older app's look: the shape from its build, the facial hair
    // from its face (spec §14 Phase 4, 4N N11 / N12).
    let shape = l
        .body_shape
        .and_then(ocw_core::BodyShape::from_wire)
        .or_else(|| {
            l.body_build
                .map(|b| ocw_core::BodyShape::from_build(ocw_core::BodyBuild::from_wire(b)))
        })
        .unwrap_or(d.shape);
    let new_app = l.moustache.is_some() || l.beard.is_some();
    let (moustache, beard) = if new_app {
        (small(l.moustache, 0), small(l.beard, 0))
    } else {
        ocw_core::character::legacy_face(small(l.face, 0))
    };
    ocw_core::Character {
        height_cm: l
            .height_cm
            .map_or(d.height_cm, |h| h.min(u32::from(u16::MAX)) as u16),
        base: l
            .body_kind
            .or(l.body_type)
            .map_or(d.base, ocw_core::BaseBody::from_wire),
        shape,
        age: l
            .appearance_age
            .map_or(d.age, ocw_core::character::Age::from_wire),
        // The 16-step tone; an older app's 12-step index migrated.
        skin: match (l.skin_tone, l.skin) {
            (Some(_), _) => small(l.skin_tone, d.skin),
            (None, Some(s)) if (s as usize) < ocw_core::character::LEGACY_SKIN_TONES.len() => {
                ocw_core::character::skin_from_legacy(s as u8)
            }
            _ => d.skin,
        },
        // The face's shape (4N Q35): its own field; `face` (8) is the W4
        // face of the facial hair in every app's look.
        face: small(l.face_shape, d.face),
        // The women's styles (4S F4) in their own field; an older app's
        // look has only `hair`.
        hair: match l.hair_style {
            Some(h) if h < ocw_core::character::HAIR_STYLES.len() as u32 => h as u8,
            _ => small(l.hair, d.hair),
        },
        hair_colour: l.hair_rgb.map_or(d.hair_colour, ocw_core::Rgb::from_wire),
        greying: l.greying.unwrap_or(d.greying),
        moustache,
        beard,
        facial_hair_colour: l.facial_hair_rgb.map(ocw_core::Rgb::from_wire),
        glasses: small(l.glasses, d.glasses),
        eyes: small(l.eye_colour, d.eyes),
        hairline: l.hairline.and_then(ocw_core::Hairline::from_wire),
        lens: l.lens_rgb.map(ocw_core::Rgb::from_wire),
        glasses_frame: l.glasses_frame_rgb.map(ocw_core::Rgb::from_wire),
        // The face's slider and the make-up (4S F3); an older app's look
        // has none: the face as drawn before, no make-up.
        face_slider: small(l.face_slider, d.face_slider),
        lip_makeup: small(l.lip_makeup, 0),
        eyeliner: small(l.eyeliner, 0),
        // The fringe and the hair tie (4S F4): none, the hair's.
        fringe: l.fringe.unwrap_or(false),
        hair_tie: small(l.hair_tie, 0),
    }
    .validated()
}

/// The kit design of a look from the network, validated (absent fields:
/// the default's; spec §14 Phase 8 T6).
pub fn kit_design(l: &v1::RiderLook) -> ocw_core::KitDesign {
    let rgb = |v: Option<u32>| v.map(ocw_core::Rgb::from_wire);
    ocw_core::KitDesign {
        second: rgb(l.kit_second_rgb),
        third: rgb(l.kit_third_rgb),
        number: l
            .race_number
            .map_or(0, |n| n.min(u32::from(u16::MAX)) as u16),
        helmet_pattern: l.helmet_pattern.unwrap_or(false),
        shorts: rgb(l.shorts_rgb),
        socks: rgb(l.socks_rgb),
        shoes: rgb(l.shoes_rgb),
        gloves: rgb(l.gloves_rgb),
        helmet_finish: l
            .helmet_finish
            .map_or_else(Default::default, ocw_core::Finish::from_wire),
        shoe_finish: l
            .shoe_finish
            .map_or_else(Default::default, ocw_core::Finish::from_wire),
        cut: l
            .kit_cut
            .map_or_else(Default::default, ocw_core::KitCut::from_wire),
    }
    .validated()
}

/// A look from the network, validated (spec §2.5): colours are cut to
/// 24-bit sRGB, unknown patterns are plain.
impl From<&v1::RiderLook> for ocw_core::RiderLook {
    fn from(l: &v1::RiderLook) -> Self {
        // Wire completeness (spec 11.4.3 T5): every field of the wire
        // look is named here, so a new one does not compile until it is
        // read – here, in `character` or in `kit_design`.
        let v1::RiderLook {
            frame_rgb,
            jersey_rgb,
            helmet_rgb,
            kit_pattern,
            // Read by `character`:
            height_cm: _,
            body_build: _,
            skin: _,
            face: _,
            hair: _,
            hair_rgb: _,
            glasses: _,
            body_type: _,
            body_kind: _,
            appearance_age: _,
            moustache: _,
            beard: _,
            facial_hair_rgb: _,
            greying: _,
            eye_colour: _,
            body_shape: _,
            skin_tone: _,
            face_shape: _,
            hairline: _,
            lens_rgb: _,
            glasses_frame_rgb: _,
            face_slider: _,
            lip_makeup: _,
            eyeliner: _,
            hair_style: _,
            fringe: _,
            hair_tie: _,
            // Read by `kit_design`:
            kit_second_rgb: _,
            kit_third_rgb: _,
            race_number: _,
            helmet_pattern: _,
            shorts_rgb: _,
            socks_rgb: _,
            shoes_rgb: _,
            gloves_rgb: _,
            helmet_finish: _,
            shoe_finish: _,
            kit_cut: _,
        } = l;
        Self {
            frame: ocw_core::Rgb::from_wire(*frame_rgb),
            jersey: ocw_core::Rgb::from_wire(*jersey_rgb),
            helmet: ocw_core::Rgb::from_wire(*helmet_rgb),
            pattern: ocw_core::KitPattern::from_wire(*kit_pattern),
            character: character(l),
            design: kit_design(l),
        }
    }
}

/// The bike (physics profile, which picks the model) and look of a
/// received rider update; `None` for the look when the server sent none.
pub fn rider_look(u: &v1::RiderUpdate) -> (ocw_core::ProfileId, Option<ocw_core::RiderLook>) {
    (
        ocw_core::ProfileId::from_wire(Some(&u.bike_profile)),
        u.look.as_ref().map(ocw_core::RiderLook::from),
    )
}

/// Quantizes a simulation snapshot entry for the wire.
pub fn quantize(s: &ocw_sim::RiderSnapshot) -> v1::RiderUpdate {
    v1::RiderUpdate {
        rider_id: s.id.0,
        distance_cm: (s.state.distance * 100.0)
            .round()
            .clamp(0.0, u32::MAX as f64) as u32,
        speed_mm_s: (s.state.speed.abs() * 1000.0)
            .round()
            .clamp(0.0, u32::MAX as f64) as u32,
        // Reversing (spec 3.2 *Negative watts reverse*).
        backwards: s.state.speed < -0.0005,
        power_negative: s.power_w < -0.5,
        lateral_offset_cm: (s.state.lateral_offset * 100.0).round() as i32,
        animation_state: 0,
        last_input_seq: s.last_input_seq,
        power_w: s.power_w.abs().round().min(u32::MAX as f64) as u32,
        display_name: s.name.clone(),
        bike_profile: s.bike.id().into(),
        look: Some(snapshot_look(&s.look)),
        heading_mrad: (s.state.heading * 1000.0).round() as i32,
        turn_curvature_e4: (s.state.turn_curvature * 1e4).round() as i32,
        mode: if s.god.is_some() {
            v1::RiderMode::God
        } else {
            v1::RiderMode::Riding
        } as i32,
        god: s.god.as_ref().map(|g| god_pose_to_wire(g, 0, false)),
        // The server marks its Echo rider (spec §7 *Echo bot*).
        echo: false,
        crash: s.crash.as_ref().map(crash_to_wire),
        // The server adds the credited hearts (spec §14 Phase 4, 4E).
        hearts: 0,
        build_hash: s.build_hash,
        // The server adds the damage at 2 Hz and on changes (spec §14
        // Phase 12E).
        damage: None,
        bump: s.bump.as_ref().map(|b| v1::Bump {
            tick: b.tick,
            strength_mrad: (b.strength * 1000.0).round().max(0.0) as u32,
            side: if b.side < 0.0 { -1 } else { 1 },
        }),
        // The server adds the rider's status signs (spec §2.6).
        status: None,
        // The server adds the account once a second (spec §7.1.7 Q9).
        account_id: String::new(),
        off_road: s.off_road.as_ref().map(off_road_to_wire),
        wild: s.wild.map(|p| match p.road {
            Some((edge, forward, offset)) => v1::WildPosition {
                edge_id: Some(edge.0),
                forward,
                offset_cm: (offset * 100.0).round() as u32,
            },
            None => v1::WildPosition::default(),
        }),
        // The server adds the restarts (spec 6.1 *Restart on a server*).
        restarts: 0,
        // The server adds the input ack (spec 6.2.1 O2).
        input_client_tick: 0,
        // The server adds the inputs it missed (spec 6.2.1 N12).
        inputs_missed: 0,
    }
}

/// A rider's [`v1::RiderInfo`] from its full update (spec 6.2.1 T1): what
/// a compact snapshot leaves out.
pub fn rider_info(u: &v1::RiderUpdate) -> v1::RiderInfo {
    v1::RiderInfo {
        rider_id: u.rider_id,
        display_name: u.display_name.clone(),
        bike_profile: u.bike_profile.clone(),
        look: u.look,
        build_hash: u.build_hash,
        account_id: u.account_id.clone(),
        left: false,
    }
}

/// The compact form of a full update (spec 6.2.1 T1): without the name,
/// bike, look, build hash and account (they come in [`v1::RiderInfo`]).
pub fn compact_update(mut u: v1::RiderUpdate) -> v1::RiderUpdate {
    u.display_name.clear();
    u.bike_profile.clear();
    u.look = None;
    u.build_hash = 0;
    u.account_id.clear();
    u
}

/// A compact update filled in from the rider's [`v1::RiderInfo`] again
/// (the client): the same update a full snapshot carries.
pub fn hydrate_update(u: &mut v1::RiderUpdate, info: &v1::RiderInfo) {
    u.display_name.clone_from(&info.display_name);
    u.bike_profile.clone_from(&info.bike_profile);
    u.look = info.look;
    u.build_hash = info.build_hash;
    u.account_id.clone_from(&info.account_id);
}

/// A rider's place off the road on the wire (spec §14 Phase 13A).
pub fn off_road_to_wire(p: &ocw_sim::offroad::OffRoadPose) -> v1::OffRoadPose {
    let yaw = p.yaw.rem_euclid(std::f64::consts::TAU);
    v1::OffRoadPose {
        x_mm: (p.x * 1000.0).round() as i64,
        z_mm: (p.z * 1000.0).round() as i64,
        yaw_e5: (yaw * 1e5).round() as i32,
    }
}

/// A rider's place off the road from a snapshot, if off the road.
pub fn rider_off_road(u: &v1::RiderUpdate) -> Option<ocw_sim::offroad::OffRoadPose> {
    u.off_road.as_ref().map(|p| ocw_sim::offroad::OffRoadPose {
        x: p.x_mm as f64 / 1000.0,
        z: p.z_mm as f64 / 1000.0,
        yaw: f64::from(p.yaw_e5) / 1e5,
    })
}

/// The collision model on the wire (spec §14 Phase 12A).
pub fn collision_mode_to_wire(mode: ocw_sim::collide::Mode) -> i32 {
    use ocw_sim::collide::Mode;
    (match mode {
        Mode::Off => v1::CollisionMode::Off,
        Mode::Soft => v1::CollisionMode::Soft,
        Mode::Full => v1::CollisionMode::Full,
    }) as i32
}

/// A received collision model (unknown or absent: an older server, off).
pub fn collision_mode_from_wire(v: i32) -> ocw_sim::collide::Mode {
    use ocw_sim::collide::Mode;
    match v1::CollisionMode::try_from(v) {
        Ok(v1::CollisionMode::Soft) => Mode::Soft,
        Ok(v1::CollisionMode::Full) => Mode::Full,
        _ => Mode::Off,
    }
}

fn contact_kind_to_wire(k: ocw_sim::collide::ContactKind) -> v1::ContactKind {
    use ocw_sim::collide::ContactKind as K;
    match k {
        K::Side => v1::ContactKind::Side,
        K::WheelToWheel => v1::ContactKind::WheelToWheel,
        K::WheelTouch => v1::ContactKind::WheelTouch,
        K::RearEnd => v1::ContactKind::RearEnd,
        K::HeadOn => v1::ContactKind::HeadOn,
        K::Object => v1::ContactKind::Object,
        K::World(_) => v1::ContactKind::World,
        K::RoadEdge => v1::ContactKind::RoadEdge,
        K::Slide => v1::ContactKind::Slide,
        K::Leaves => v1::ContactKind::Leaves,
        K::Vehicle => v1::ContactKind::Vehicle,
    }
}

fn contact_kind_from_wire(v: i32, obstacle: u32) -> ocw_sim::collide::ContactKind {
    use ocw_sim::collide::{ContactKind as K, ObstacleKind};
    match v1::ContactKind::try_from(v) {
        Ok(v1::ContactKind::World) => K::World(
            u8::try_from(obstacle)
                .ok()
                .and_then(ObstacleKind::from_code)
                .unwrap_or(ObstacleKind::Barrier),
        ),
        Ok(v1::ContactKind::RoadEdge) => K::RoadEdge,
        Ok(v1::ContactKind::Slide) => K::Slide,
        Ok(v1::ContactKind::Leaves) => K::Leaves,
        Ok(v1::ContactKind::Vehicle) => K::Vehicle,
        Ok(v1::ContactKind::WheelToWheel) => K::WheelToWheel,
        Ok(v1::ContactKind::WheelTouch) => K::WheelTouch,
        Ok(v1::ContactKind::RearEnd) => K::RearEnd,
        Ok(v1::ContactKind::HeadOn) => K::HeadOn,
        Ok(v1::ContactKind::Object) => K::Object,
        _ => K::Side,
    }
}

/// A crash for the wire (spec §14 Phase 12C).
pub fn crash_to_wire(c: &ocw_sim::collide::CrashView) -> v1::CrashState {
    use ocw_sim::collide::CrashPhase as P;
    let ms = |s: f64| (s * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32;
    let mm = |v: f64| (v * 1000.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32;
    v1::CrashState {
        phase: (match c.phase {
            P::Falling => v1::CrashPhase::Falling,
            P::Down => v1::CrashPhase::Down,
            P::Remount => v1::CrashPhase::Remount,
        }) as i32,
        elapsed_ms: ms(c.elapsed_s),
        down_ms: ms(c.down_s),
        kind: contact_kind_to_wire(c.kind) as i32,
        by_rider: c.by.map_or(0, |r| r.0),
        impulse_along_mm_s: mm(c.impulse[0]),
        impulse_right_mm_s: mm(c.impulse[1]),
        speed_mm_s: ms(c.speed),
        obstacle: match c.kind {
            ocw_sim::collide::ContactKind::World(k) => u32::from(k.code()),
            _ => 0,
        },
    }
}

/// A received rider's crash; `None` while riding (or from older servers).
pub fn rider_crash(u: &v1::RiderUpdate) -> Option<ocw_sim::collide::CrashView> {
    use ocw_sim::collide::CrashPhase as P;
    let c = u.crash.as_ref()?;
    let phase = match v1::CrashPhase::try_from(c.phase).ok()? {
        v1::CrashPhase::None => return None,
        v1::CrashPhase::Falling => P::Falling,
        v1::CrashPhase::Down => P::Down,
        v1::CrashPhase::Remount => P::Remount,
    };
    Some(ocw_sim::collide::CrashView {
        phase,
        elapsed_s: f64::from(c.elapsed_ms) / 1000.0,
        down_s: f64::from(c.down_ms) / 1000.0,
        kind: contact_kind_from_wire(c.kind, c.obstacle),
        by: (c.by_rider != 0).then_some(RiderId(c.by_rider)),
        impulse: [
            f64::from(c.impulse_along_mm_s) / 1000.0,
            f64::from(c.impulse_right_mm_s) / 1000.0,
        ],
        speed: f64::from(c.speed_mm_s) / 1000.0,
    })
}

/// A received rider's last soft bump.
pub fn rider_bump(u: &v1::RiderUpdate) -> Option<ocw_sim::collide::Bump> {
    let b = u.bump.as_ref()?;
    Some(ocw_sim::collide::Bump {
        tick: b.tick,
        strength: f64::from(b.strength_mrad) / 1000.0,
        side: if b.side < 0 { -1.0 } else { 1.0 },
    })
}

/// The rules request (spec §14 Phase 12A: `ride.collisions`,
/// `ride.chaotic_bots`, `ride.damage`).
pub fn rules_request(
    collisions: Option<bool>,
    chaotic_bots: Option<bool>,
    damage: Option<bool>,
) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Rules(v1::RulesRequest {
        collisions,
        chaotic_bots,
        damage,
    }))
}

/// A rider's damage for the wire (spec §14 Phase 12E, K4).
pub fn damage_to_wire(d: &ocw_sim::damage::Damage) -> v1::DamageState {
    use ocw_sim::damage::per_mille as pm;
    let hit = d.last_hit;
    v1::DamageState {
        rider_pm: pm(d.rider),
        bike_pm: pm(d.bike()),
        parts_pm: d.parts.iter().map(|c| pm(*c)).collect(),
        affected: d.affected(),
        injury: d.injury().code() as i32,
        flat: u32::from(d.flat[0]) | u32::from(d.flat[1]) << 1,
        chain_broken: d.chain_broken,
        stop: d.stop.map_or(0, |s| s.kind.code() as i32),
        stop_left_ms: d
            .stop
            .map_or(0, |s| (s.left_s.max(0.0) * 1000.0).round() as u32),
        limited: d.limited,
        spare: d.spare,
        crashes: d.crashes,
        abandoned: d.abandoned,
        hit_tick: hit.map_or(0, |h| h.tick),
        hit_rider_pm: hit.map_or(0, |h| pm(h.rider)),
        hit_bike_pm: hit.map_or(0, |h| pm(h.bike)),
        hit_parts: hit.map_or(0, |h| h.parts),
        hit_crash: hit.is_some_and(|h| h.crash),
    }
}

/// A received damage state (the parts missing on the wire are new).
pub fn damage_from_wire(s: &v1::DamageState) -> ocw_sim::damage::Damage {
    use ocw_sim::damage::{Damage, Loss, Stop, StopKind};
    let c = |v: u32| f64::from(v.min(1000)) / 1000.0;
    let mut d = Damage::fresh();
    d.rider = c(s.rider_pm);
    for (p, v) in d.parts.iter_mut().zip(&s.parts_pm) {
        *p = c(*v);
    }
    d.flat = [s.flat & 1 != 0, s.flat & 2 != 0];
    d.chain_broken = s.chain_broken;
    d.stop = StopKind::from_code(s.stop.max(0) as u32).map(|kind| Stop {
        kind,
        left_s: f64::from(s.stop_left_ms) / 1000.0,
    });
    d.limited = s.limited;
    d.spare = s.spare;
    d.crashes = s.crashes;
    d.abandoned = s.abandoned;
    d.last_hit = (s.hit_tick != 0 || s.hit_crash).then(|| Loss {
        tick: s.hit_tick,
        rider: c(s.hit_rider_pm),
        bike: c(s.hit_bike_pm),
        parts: s.hit_parts,
        crash: s.hit_crash,
    });
    d
}

/// The condition carried over from earlier rides for the hello (spec §14
/// Phase 12 Q6): the rider's and the parts'.
pub fn carried_damage(rider: f64, parts: &[f64; ocw_sim::damage::PARTS]) -> v1::DamageState {
    use ocw_sim::damage::per_mille as pm;
    v1::DamageState {
        rider_pm: pm(rider),
        parts_pm: parts.iter().map(|c| pm(*c)).collect(),
        ..Default::default()
    }
}

/// The condition a hello carries: (rider, parts).
pub fn carried_from_wire(s: &v1::DamageState) -> (f64, [f64; ocw_sim::damage::PARTS]) {
    let d = damage_from_wire(s);
    (d.rider, d.parts)
}

/// A received rider's damage (`None`: not in this snapshot).
pub fn rider_damage(u: &v1::RiderUpdate) -> Option<ocw_sim::damage::Damage> {
    u.damage.as_ref().map(damage_from_wire)
}

/// The organiser's damage rules for the wire.
pub fn damage_rules_to_wire(r: &ocw_sim::damage::Rules) -> v1::DamageRules {
    v1::DamageRules {
        damage: r.on,
        dnf_badly_injured: r.dnf_badly_injured,
        neutral_service: r.neutral_service,
        service_s: r.service_s,
    }
}

pub fn damage_rules_from_wire(r: &v1::DamageRules) -> ocw_sim::damage::Rules {
    ocw_sim::damage::Rules {
        on: r.damage,
        dnf_badly_injured: r.dnf_badly_injured,
        neutral_service: r.neutral_service,
        service_s: r.service_s.map(|s| s.min(ocw_sim::damage::MAX_SERVICE_S)),
    }
}

/// Why a DNF did not finish, for the wire (spec §14 Phase 12 K6).
pub fn dnf_reason_to_wire(r: Option<ocw_sim::event::DnfReason>) -> i32 {
    use ocw_sim::event::DnfReason as R;
    (match r {
        None => v1::DnfReason::Unspecified,
        Some(R::Left) => v1::DnfReason::Left,
        Some(R::TimeLimit) => v1::DnfReason::TimeLimit,
        Some(R::Injured) => v1::DnfReason::Injured,
        Some(R::BikeBroken) => v1::DnfReason::BikeBroken,
    }) as i32
}

pub fn dnf_reason_from_wire(v: i32) -> Option<ocw_sim::event::DnfReason> {
    use ocw_sim::event::DnfReason as R;
    match v1::DnfReason::try_from(v).ok()? {
        v1::DnfReason::Unspecified => None,
        v1::DnfReason::Left => Some(R::Left),
        v1::DnfReason::TimeLimit => Some(R::TimeLimit),
        v1::DnfReason::Injured => Some(R::Injured),
        v1::DnfReason::BikeBroken => Some(R::BikeBroken),
    }
}

/// The organiser's rules of an event request (spec §14 Phase 12 K6):
/// collisions, race mode, weather physics, damage, the riding aids,
/// chaotic bots and the time limit; absent fields: the defaults.
pub fn event_rules(s: &v1::EventStart) -> ocw_sim::event::Rules {
    ocw_sim::event::Rules {
        collisions: s.collisions.map(collision_mode_from_wire),
        physics: event_physics(s),
        weather_physics: s.weather_physics,
        damage: s.damage.as_ref().map(damage_rules_from_wire),
        aids: s.aids,
        allow_wild: s.allow_wild,
        chaotic_bots: s.chaotic_bots,
        time_limit_s: s.time_limit_s.map(f64::from),
        duration_s: s.duration_s.map(f64::from),
        pen_s: s.pen_s.map(f64::from),
    }
}

/// The organiser's rules on an event request (the other way).
pub fn with_event_rules(start: v1::EventStart, r: &ocw_sim::event::Rules) -> v1::EventStart {
    v1::EventStart {
        collisions: r.collisions.map(collision_mode_to_wire),
        physics: r.physics.map(physics_mode_to_wire),
        weather_physics: r.weather_physics,
        damage: r.damage.as_ref().map(damage_rules_to_wire),
        aids: r.aids,
        allow_wild: r.allow_wild,
        chaotic_bots: r.chaotic_bots,
        time_limit_s: r
            .time_limit_s
            .map(|t| t.round().clamp(0.0, f64::from(u32::MAX)) as u32),
        duration_s: r
            .duration_s
            .map(|t| t.round().clamp(0.0, f64::from(u32::MAX)) as u32),
        pen_s: r
            .pen_s
            .map(|t| t.round().clamp(0.0, f64::from(ocw_sim::event::MAX_PEN_S)) as u32),
        ..start
    }
}

/// The rider asks to mend a puncture now (spec §14 Phase 12E).
pub fn damage_request(repair: bool) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Damage(v1::DamageRequest {
        repair,
    }))
}

/// `dev.damage` (local servers only): stage damage for the asker.
pub fn stage_damage(target: &str, condition: f64) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Dev(v1::DevCommand {
        cmd: Some(v1::dev_command::Cmd::Damage(v1::StageDamage {
            target: target.into(),
            condition_pm: ocw_sim::damage::per_mille(condition),
        })),
    }))
}

/// What a received `dev.damage` stages (`None`: unknown target).
pub fn damage_stage(s: &v1::StageDamage) -> Option<ocw_sim::session::DamageStage> {
    use ocw_sim::session::DamageStage as D;
    let c = f64::from(s.condition_pm.min(1000)) / 1000.0;
    Some(match s.target.as_str() {
        "rider" => D::Rider(c),
        "puncture_front" | "puncture" => D::Puncture { rear: false },
        "puncture_rear" => D::Puncture { rear: true },
        "chain" => D::Chain,
        "reset" => D::Reset,
        part => D::Part(ocw_sim::damage::Part::from_id(part)?, c),
    })
}

/// A staged contact (`dev.bump` / `dev.crash`, local servers only).
pub fn stage_contact(crash: bool) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Dev(v1::DevCommand {
        cmd: Some(v1::dev_command::Cmd::Stage(v1::StageContact {
            crash,
            tree: false,
            lamp: false,
            house: false,
        })),
    }))
}

/// `dev.tree` (spec §14 Phase 12 K3): ride at the nearest tree.
pub fn stage_tree() -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Dev(v1::DevCommand {
        cmd: Some(v1::dev_command::Cmd::Stage(v1::StageContact {
            crash: false,
            tree: true,
            lamp: false,
            house: false,
        })),
    }))
}

/// `dev.house`: ride slowly at the nearest house wall beside the road.
pub fn stage_house() -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Dev(v1::DevCommand {
        cmd: Some(v1::dev_command::Cmd::Stage(v1::StageContact {
            house: true,
            ..Default::default()
        })),
    }))
}

/// `dev.lamp`: ride slowly at the nearest street lamp's pole (a bump).
pub fn stage_lamp() -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Dev(v1::DevCommand {
        cmd: Some(v1::dev_command::Cmd::Stage(v1::StageContact {
            crash: false,
            tree: false,
            lamp: true,
            house: false,
        })),
    }))
}

/// A unicorn pose for the wire (spec §14 Phase 13E).
pub fn god_pose_to_wire(p: &ocw_sim::god::GodPose, seq: u32, teleport: bool) -> v1::GodPose {
    v1::GodPose {
        seq,
        x_m: p.pos[0],
        y_m: p.pos[1],
        z_m: p.pos[2],
        yaw_rad: p.yaw as f32,
        pitch_rad: p.pitch as f32,
        speed_mps: p.speed as f32,
        teleport,
    }
}

/// A received unicorn pose.
pub fn god_pose_from_wire(p: &v1::GodPose) -> ocw_sim::god::GodPose {
    ocw_sim::god::GodPose {
        pos: [p.x_m, p.y_m, p.z_m],
        yaw: f64::from(p.yaw_rad),
        pitch: f64::from(p.pitch_rad),
        speed: f64::from(p.speed_mps),
    }
}

/// The unicorn's pose of a received rider update, if the rider is in god
/// mode.
pub fn rider_god(u: &v1::RiderUpdate) -> Option<ocw_sim::god::GodPose> {
    (u.mode == v1::RiderMode::God as i32)
        .then(|| u.god.as_ref().map(god_pose_from_wire).unwrap_or_default())
}

/// God mode requests (spec §14 Phase 13): enter, or leave (land at the
/// road nearest (x, z), or fly back).
pub fn god_enter() -> v1::ClientMessage {
    client_message(v1::client_message::Msg::God(v1::GodRequest {
        req: Some(v1::god_request::Req::Enter(true)),
    }))
}

pub fn god_leave(fly_back: bool, x_m: f64, z_m: f64) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::God(v1::GodRequest {
        req: Some(v1::god_request::Req::Leave(v1::GodLeave {
            fly_back,
            x_m,
            z_m,
        })),
    }))
}

/// A free-ride path change for the wire (edges by stable ID).
pub fn path_update(c: &ocw_sim::PathChange, net: &RoadNetwork) -> v1::PathUpdate {
    v1::PathUpdate {
        rider_id: c.rider.0,
        reset: c.reset,
        first_index: c.first_index,
        start_m: c.start_m,
        steps: c
            .segments
            .iter()
            .map(|s| match *s {
                Segment::Edge { edge, from_m, to_m } => v1::PathStep {
                    edge_id: net.edge(edge).id.0,
                    from_m,
                    to_m,
                    turnaround: 0,
                    track: 0,
                },
                // Off-road part i of the route (spec 2.2.1, M7): 1-based.
                Segment::Track(i) => v1::PathStep {
                    edge_id: 0,
                    from_m: 0.0,
                    to_m: 0.0,
                    turnaround: 0,
                    track: i + 1,
                },
                Segment::Turnaround(r) => v1::PathStep {
                    track: 0,
                    edge_id: 0,
                    from_m: 0.0,
                    to_m: 0.0,
                    turnaround: match r {
                        TurnReason::DeadEnd => 1,
                        TurnReason::Boundary => 2,
                        TurnReason::Manual => 3,
                        TurnReason::Uncached => 4,
                        TurnReason::BuiltEdge => 5,
                    },
                },
            })
            .collect(),
    }
}

/// The path segments of a received update; fails on edges this client's
/// world package does not have.
pub fn path_segments(u: &v1::PathUpdate, net: &RoadNetwork) -> Result<Vec<Segment>, String> {
    u.steps
        .iter()
        .map(|s| {
            if s.track > 0 {
                return Ok(Segment::Track(s.track - 1));
            }
            Ok(match s.turnaround {
                0 => {
                    let edge = net
                        .edge_index(EdgeId(s.edge_id))
                        .ok_or_else(|| format!("unknown edge {}", s.edge_id))?;
                    let len = net.geometry(edge).length();
                    Segment::Edge {
                        edge,
                        from_m: s.from_m.clamp(0.0, len),
                        to_m: s.to_m.clamp(0.0, len),
                    }
                }
                1 => Segment::Turnaround(TurnReason::DeadEnd),
                2 => Segment::Turnaround(TurnReason::Boundary),
                4 => Segment::Turnaround(TurnReason::Uncached),
                5 => Segment::Turnaround(TurnReason::BuiltEdge),
                _ => Segment::Turnaround(TurnReason::Manual),
            })
        })
        .collect()
}

/// An exit choice for the wire (`None` = no choice, the default exit).
pub fn turn_intent(
    seq: u32,
    junction: VertexId,
    choice: Option<&TurnChoice>,
    net: &RoadNetwork,
) -> v1::TurnIntent {
    v1::TurnIntent {
        seq,
        // The whole graph's vertex for a part of an OCWBLK02 grid zone's
        // graph (spec 4.7.4 *The browser's lean grid ride*); on OCWBLK03
        // blocks the junction's key (4.7.5 E1).
        junction_id: net.wire_vertex(junction),
        exit_edge_id: choice.map(|c| net.edge(c.edge).id.0),
        exit_forward: choice.is_some_and(|c| c.forward),
        chosen_at_cm: 0,
        junction_key: net.vertex_key(junction),
    }
}

/// The exit choice of a received intent (`None`: no choice, or an edge
/// this server does not know).
pub fn turn_choice(t: &v1::TurnIntent, net: &RoadNetwork) -> Option<TurnChoice> {
    let edge = net.edge_index(EdgeId(t.exit_edge_id?))?;
    Some(TurnChoice {
        junction: turn_junction(t, net)?,
        edge,
        forward: t.exit_forward,
    })
}

/// The junction a received intent names, in `net`'s numbering (`None`:
/// not in this graph).
pub fn turn_junction(t: &v1::TurnIntent, net: &RoadNetwork) -> Option<VertexId> {
    match t.junction_key {
        Some(k) => net.vertex_of_key(k),
        None => net.local_vertex(t.junction_id),
    }
}

/// The world package identity of a road network (Hello / Welcome, spec
/// §6.5): its package name and graph fingerprint.
pub fn world_id(net: &RoadNetwork) -> v1::WorldPackageId {
    v1::WorldPackageId {
        name: net.package.clone(),
        graph_hash: net.fingerprint(),
    }
}

/// A received rider's power (W): negative while the power keys reverse
/// (spec 3.2 *Negative watts reverse*).
pub fn update_power_w(u: &v1::RiderUpdate) -> f64 {
    let w = f64::from(u.power_w);
    if u.power_negative { -w } else { w }
}

/// Converts a received rider update back to simulation units.
pub fn dequantize(u: &v1::RiderUpdate) -> (RiderId, RiderState) {
    (
        RiderId(u.rider_id),
        RiderState {
            distance: f64::from(u.distance_cm) / 100.0,
            speed: f64::from(u.speed_mm_s) / 1000.0 * if u.backwards { -1.0 } else { 1.0 },
            lateral_offset: f64::from(u.lateral_offset_cm) / 100.0,
            heading: f64::from(u.heading_mrad) / 1000.0,
            turn_curvature: f64::from(u.turn_curvature_e4) / 1e4,
        },
    )
}

/// The race mode on the wire (spec §14 Phase 4, 4G).
pub fn physics_mode_to_wire(mode: ocw_sim::PhysicsMode) -> i32 {
    use ocw_sim::PhysicsMode as M;
    (match mode {
        M::Open => v1::PhysicsMode::Open,
        M::Profile => v1::PhysicsMode::Profile,
        M::Equal => v1::PhysicsMode::Equal,
    }) as i32
}

/// A received race mode (`None`: unspecified or unknown).
pub fn physics_mode_from_wire(v: i32) -> Option<ocw_sim::PhysicsMode> {
    use ocw_sim::PhysicsMode as M;
    match v1::PhysicsMode::try_from(v).ok()? {
        v1::PhysicsMode::Open => Some(M::Open),
        v1::PhysicsMode::Profile => Some(M::Profile),
        v1::PhysicsMode::Equal => Some(M::Equal),
        v1::PhysicsMode::Unspecified => None,
    }
}

/// An event request with the organiser's race mode (`None`: by its kind).
pub fn event_start_with(
    spec: &EventSpec,
    bots: Option<u32>,
    physics: Option<ocw_sim::PhysicsMode>,
) -> v1::EventStart {
    v1::EventStart {
        physics: physics.map(physics_mode_to_wire),
        ..event_start(spec, bots)
    }
}

/// The organiser's weather of an event request (spec §14 Phase 9, S5;
/// `None`: the session's weather stays).
pub fn event_weather(s: &v1::EventStart) -> Option<ocw_weather::machine::EventWeather> {
    s.weather.as_ref().and_then(event_weather_from_wire)
}

/// The organiser's weather-physics rule of an event request (spec §14
/// Phase 9, S6, Q4: absent = off).
pub fn event_weather_physics(s: &v1::EventStart) -> bool {
    s.weather_physics.unwrap_or(false)
}

/// The organiser's race mode of an event request (`None`: by its kind).
pub fn event_physics(s: &v1::EventStart) -> Option<ocw_sim::PhysicsMode> {
    s.physics.and_then(physics_mode_from_wire)
}

/// A rider's bike build for the wire (spec §14 Phase 4, 4G).
pub fn rider_build(
    rider: RiderId,
    profile: ocw_core::ProfileId,
    build: Option<&ocw_sim::Build>,
    look: Option<&ocw_core::RiderLook>,
) -> v1::RiderBuild {
    let stock = ocw_sim::Build::stock(profile);
    let b = build.unwrap_or(&stock);
    let e4 = |x: f64| (x * 1e4).round() as i32;
    v1::RiderBuild {
        rider_id: rider.0,
        build_hash: b.hash(),
        bike_profile: b.profile.id().into(),
        parts: b.parts.clone(),
        flat_gain_e4: e4(b.flat_gain),
        climb_gain_e4: e4(b.climb_gain),
        bike_mass_g: (b.params.bike_mass_kg * 1000.0).round().max(0.0) as u32,
        capped: b.capped(),
        look: look.map(|l| (*l).into()),
    }
}

/// A received bike build.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildInfo {
    pub rider: RiderId,
    pub hash: u32,
    pub profile: ocw_core::ProfileId,
    pub parts: Vec<String>,
    /// The server's effect against the profile's stock bike (4G).
    pub effect: ocw_sim::build::Effect,
    /// The rider's full look with the character (4C; `None`: an older
    /// server).
    pub look: Option<ocw_core::RiderLook>,
}

/// Decodes a bike build.
pub fn build_info(b: &v1::RiderBuild) -> BuildInfo {
    BuildInfo {
        rider: RiderId(b.rider_id),
        hash: b.build_hash,
        profile: ocw_core::ProfileId::from_wire(Some(&b.bike_profile)),
        parts: b.parts.clone(),
        effect: ocw_sim::build::Effect {
            flat: f64::from(b.flat_gain_e4) / 1e4,
            climb: f64::from(b.climb_gain_e4) / 1e4,
            mass_kg: f64::from(b.bike_mass_g) / 1000.0,
            capped: b.capped,
        },
        look: b.look.as_ref().map(ocw_core::RiderLook::from),
    }
}

/// An event request for the wire (`bots`: the field size, if given).
pub fn event_start(spec: &EventSpec, bots: Option<u32>) -> v1::EventStart {
    let len = |l: Option<f64>| l.map(|m| m.round().clamp(0.0, u32::MAX as f64) as u32);
    let (kind, laps, length_m, target_w) = match *spec {
        EventSpec::GroupRide { target_w } => (
            v1::EventKind::GroupRide,
            None,
            None,
            target_w.map(|w| w.round().max(0.0) as u32),
        ),
        EventSpec::Race { laps, length_m } => (v1::EventKind::Race, laps, len(length_m), None),
        EventSpec::TimeTrial { laps, length_m } => {
            (v1::EventKind::TimeTrial, laps, len(length_m), None)
        }
    };
    v1::EventStart {
        kind: kind as i32,
        laps,
        length_m,
        bots,
        target_w,
        collisions: None,
        physics: None,
        weather: None,
        weather_physics: None,
        damage: None,
        aids: None,
        allow_wild: false,
        chaotic_bots: None,
        time_limit_s: None,
        // No road traffic unless the organiser asks (spec 14 Phase 18, Q2).
        road_traffic: None,
        driver_manners: None,
        duration_s: None,
        pen_s: None,
    }
}

/// The request of a received event start (`None`: unknown kind).
pub fn event_spec(s: &v1::EventStart) -> Option<EventSpec> {
    let length_m = s.length_m.map(f64::from);
    Some(match v1::EventKind::try_from(s.kind).ok()? {
        v1::EventKind::GroupRide => EventSpec::GroupRide {
            target_w: s.target_w.map(f64::from),
        },
        v1::EventKind::Race => EventSpec::Race {
            laps: s.laps,
            length_m,
        },
        v1::EventKind::TimeTrial => EventSpec::TimeTrial {
            laps: s.laps,
            length_m,
        },
        v1::EventKind::Unspecified => return None,
    })
}

/// The event state for the wire at server tick `tick` (`None`: no event).
pub fn event_state(ev: Option<&Event>, standings: &[Standing], tick: u64) -> v1::EventState {
    let Some(ev) = ev else {
        return v1::EventState {
            server_tick: tick,
            ..Default::default()
        };
    };
    let (kind, target_w) = match ev.kind {
        EventKind::GroupRide { target_w } => (v1::EventKind::GroupRide, target_w.round() as u32),
        EventKind::Race { .. } => (v1::EventKind::Race, 0),
        EventKind::TimeTrial { .. } => (v1::EventKind::TimeTrial, 0),
    };
    let ms = |s: f64| (s * 1000.0).round().clamp(0.0, u32::MAX as f64) as u32;
    v1::EventState {
        event_id: ev.id,
        kind: kind as i32,
        phase: match ev.phase {
            EventPhase::Scheduled => v1::EventPhase::Scheduled,
            EventPhase::Countdown => v1::EventPhase::Countdown,
            EventPhase::Running => v1::EventPhase::Running,
            EventPhase::Finished => v1::EventPhase::Finished,
        } as i32,
        countdown_tick: ev.countdown_tick,
        go_tick: ev.go_tick,
        server_tick: tick,
        start_line_m: ev.start_line_m,
        length_m: ev.kind.length_m().unwrap_or(0.0),
        laps: ev.kind.laps().unwrap_or(0),
        target_w,
        standings: standings
            .iter()
            .map(|s| v1::EventStanding {
                rider_id: s.id.0,
                display_name: s.name.clone(),
                position: s.position,
                progress_cm: (s.progress_m * 100.0)
                    .round()
                    .clamp(i32::MIN as f64, i32::MAX as f64) as i32,
                finish_ms: s.finish_s.map(ms),
                dnf: s.dnf,
                dnf_reason: dnf_reason_to_wire(s.dnf_reason),
                gap_ahead_ms: s.gap_ahead_s.map(ms),
                // Crashes and the condition: set by the server (it owns
                // the riders' damage).
                ..Default::default()
            })
            .collect(),
        finished_tick: ev.finished_tick,
        // The event's own rule (the server puts the model in force here).
        collisions: collision_mode_to_wire(ev.collisions.unwrap_or(match ev.kind {
            EventKind::GroupRide { .. } => ocw_sim::collide::Mode::Soft,
            _ => ocw_sim::collide::Mode::Full,
        })),
        physics: physics_mode_to_wire(ev.physics),
        // The organiser's weather: set by the server (it owns the weather).
        weather: None,
        weather_physics: ev.weather_physics,
        damage: Some(damage_rules_to_wire(&ev.damage)),
        aids: Some(ev.aids_allowed()),
        allow_wild: ev.allow_wild,
        // The session's switch may decide: set by the server.
        chaotic_bots: ev.chaotic_bots.unwrap_or(false),
        time_limit_s: ev
            .time_limit_s
            .map(|t| t.round().clamp(0.0, f64::from(u32::MAX)) as u32),
        // The organiser's road traffic: set by the server (it owns it).
        road_traffic: 0,
        driver_manners: 0,
        // A scheduled event's start time: set by the server (it knows
        // the schedule).
        go_unix_ms: None,
        duration_s: ev
            .duration_s
            .map(|d| d.round().clamp(0.0, f64::from(u32::MAX)) as u32),
        announcer: announcer_to_wire(ocw_sim::event::Announcer::for_seed(u64::from(ev.id))) as i32,
    }
}

/// The announcer voice on the wire (spec 6.2 *Start pen*).
pub fn announcer_to_wire(a: ocw_sim::event::Announcer) -> v1::AnnouncerVoice {
    match a {
        ocw_sim::event::Announcer::Female => v1::AnnouncerVoice::Female,
        ocw_sim::event::Announcer::Male => v1::AnnouncerVoice::Male,
    }
}

/// The announcer voice of a received event: the server's, or (an older
/// server) drawn from the event id as the server would.
pub fn announcer_from_wire(v: i32, event_id: u32) -> ocw_sim::event::Announcer {
    match v1::AnnouncerVoice::try_from(v) {
        Ok(v1::AnnouncerVoice::Female) => ocw_sim::event::Announcer::Female,
        Ok(v1::AnnouncerVoice::Male) => ocw_sim::event::Announcer::Male,
        _ => ocw_sim::event::Announcer::for_seed(u64::from(event_id)),
    }
}

/// A received event state, in simulation units.
#[derive(Debug, Clone, PartialEq)]
pub struct EventInfo {
    pub id: u32,
    pub kind: EventKind,
    pub phase: EventPhase,
    pub countdown_tick: u64,
    pub go_tick: u64,
    /// The server tick the state is from.
    pub server_tick: u64,
    pub start_line_m: f64,
    pub finished_tick: Option<u64>,
    pub standings: Vec<Standing>,
    /// The collision model of the event (spec §14 Phase 12A).
    pub collisions: ocw_sim::collide::Mode,
    /// The race mode (spec §14 Phase 4, 4G; an older server: open).
    pub physics: ocw_sim::PhysicsMode,
    /// The organiser's weather of the event, for its info ("thunderstorm";
    /// spec §14 Phase 9, S5; `None`: the session's weather).
    pub weather: Option<String>,
    /// The weather affects the physics in this event (spec §14 Phase 9,
    /// S6, Q4: the organiser's rule).
    pub weather_physics: bool,
    /// The organiser's damage rules (spec §14 Phase 12E).
    pub damage: ocw_sim::damage::Rules,
    /// The riding aids allowed (spec §14 Phase 12 K6; an older server:
    /// yes).
    pub aids: bool,
    /// The organiser explicitly lets riders switch to wild mode.
    pub allow_wild: bool,
    /// Chaotic bots in the event (Q3, K6).
    pub chaotic_bots: bool,
    /// The organiser's time limit after the winner (s; `None`: the default
    /// rule).
    pub time_limit_s: Option<f64>,
    /// Per rider: crashes and the final condition (rider, bike; spec §14
    /// Phase 12E: the results show them).
    pub conditions: Vec<(RiderId, u32, Option<f64>, Option<f64>)>,
    /// A scheduled event's GO as wall time (Unix ms; spec 6.2 *Start
    /// pen*); `None`: started on demand.
    pub go_unix_ms: Option<i64>,
    /// A group ride's length from GO (s; spec 6.2 Q2).
    pub duration_s: Option<f64>,
    /// The start's announcer (spec 6.2 *Start pen*).
    pub announcer: ocw_sim::event::Announcer,
}

impl EventInfo {
    /// Seconds since GO at server tick `tick` (negative before).
    pub fn race_time_s(&self, tick: f64) -> f64 {
        (tick - self.go_tick as f64) * ocw_core::SIM_DT
    }
}

/// Decodes an event state; `None` = no event (none, or cancelled).
pub fn event_info(e: &v1::EventState) -> Option<EventInfo> {
    let phase = match v1::EventPhase::try_from(e.phase).ok()? {
        v1::EventPhase::None => return None,
        v1::EventPhase::Scheduled => EventPhase::Scheduled,
        v1::EventPhase::Countdown => EventPhase::Countdown,
        v1::EventPhase::Running => EventPhase::Running,
        v1::EventPhase::Finished => EventPhase::Finished,
    };
    let laps = (e.laps > 0).then_some(e.laps);
    let kind = match v1::EventKind::try_from(e.kind).ok()? {
        v1::EventKind::GroupRide => EventKind::GroupRide {
            target_w: f64::from(e.target_w),
        },
        v1::EventKind::Race => EventKind::Race {
            length_m: e.length_m,
            laps,
        },
        v1::EventKind::TimeTrial => EventKind::TimeTrial {
            length_m: e.length_m,
            laps,
        },
        v1::EventKind::Unspecified => return None,
    };
    Some(EventInfo {
        id: e.event_id,
        kind,
        phase,
        countdown_tick: e.countdown_tick,
        go_tick: e.go_tick,
        server_tick: e.server_tick,
        start_line_m: e.start_line_m,
        finished_tick: e.finished_tick,
        collisions: collision_mode_from_wire(e.collisions),
        physics: physics_mode_from_wire(e.physics).unwrap_or_default(),
        damage: e
            .damage
            .as_ref()
            .map(damage_rules_from_wire)
            .unwrap_or_default(),
        conditions: e
            .standings
            .iter()
            .filter(|s| s.crashes > 0 || s.rider_pm.is_some() || s.bike_pm.is_some())
            .map(|s| {
                let c = |v: u32| f64::from(v.min(1000)) / 1000.0;
                (
                    RiderId(s.rider_id),
                    s.crashes,
                    s.rider_pm.map(c),
                    s.bike_pm.map(c),
                )
            })
            .collect(),
        weather: e
            .weather
            .as_ref()
            .and_then(weather::event_weather_from_wire)
            .map(|w| w.label()),
        weather_physics: e.weather_physics,
        aids: e.aids.unwrap_or(true),
        allow_wild: e.allow_wild,
        chaotic_bots: e.chaotic_bots,
        time_limit_s: e.time_limit_s.map(f64::from),
        go_unix_ms: e.go_unix_ms,
        duration_s: e.duration_s.map(f64::from),
        announcer: announcer_from_wire(e.announcer, e.event_id),
        standings: e
            .standings
            .iter()
            .map(|s| Standing {
                id: RiderId(s.rider_id),
                name: s.display_name.clone(),
                position: s.position,
                progress_m: f64::from(s.progress_cm) / 100.0,
                finish_s: s.finish_ms.map(|m| f64::from(m) / 1000.0),
                dnf: s.dnf,
                dnf_reason: dnf_reason_from_wire(s.dnf_reason),
                gap_ahead_s: s.gap_ahead_ms.map(|m| f64::from(m) / 1000.0),
            })
            .collect(),
    })
}

/// Voice chat (spec §7): the LiveKit participant identity of a rider.
/// Server and clients derive it from the rider id, so a client maps the
/// voices it hears to riders on the road (spatial audio).
pub fn voice_identity(rider: RiderId) -> String {
    format!("rider-{}", rider.0)
}

/// The rider behind a LiveKit participant identity ([`voice_identity`]);
/// `None` for other participants.
pub fn rider_of_voice_identity(identity: &str) -> Option<RiderId> {
    let id = identity.strip_prefix("rider-")?;
    // No sign, no leading zeros: exactly the form `voice_identity` writes.
    if id.is_empty() || id.starts_with('+') || (id.len() > 1 && id.starts_with('0')) {
        return None;
    }
    id.parse().ok().map(RiderId)
}

/// Longest voice group name ([`v1::VoiceTokenRequest::group`]).
pub const MAX_VOICE_GROUP_LEN: usize = 32;

/// Checks a voice group name: 1 to [`MAX_VOICE_GROUP_LEN`] characters of
/// `a-z`, `0-9` and `-` (it becomes part of the LiveKit room name).
pub fn valid_voice_group(name: &str) -> bool {
    (1..=MAX_VOICE_GROUP_LEN).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// A voice token request (spec §7).
pub fn voice_request(channel: v1::VoiceChannel, group: &str) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Voice(v1::VoiceTokenRequest {
        channel: channel as i32,
        group: group.to_owned(),
    }))
}

/// The echo test's request (spec §7 *Echo bot*): the Echo rider on the
/// road (`here`: 20 m ahead of the asker) or away.
pub fn echo_request(on: bool, here: bool) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Echo(v1::EchoRequest { on, here }))
}

/// The workshop's bike when the rider leaves it (spec §14 Phase 4, 4A):
/// garage bike id, frame profile, look and the part ids on the bike.
pub fn bike_change(
    bike_id: &str,
    profile: ocw_core::ProfileId,
    look: ocw_core::RiderLook,
    parts: &[String],
) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::BikeChange(v1::BikeChange {
        bike_id: bike_id.into(),
        bike_profile: profile.id().into(),
        look: Some(look.into()),
        parts: parts.to_vec(),
        damage: None,
    }))
}

/// The session's Echo rider in a snapshot, if there is one.
pub fn echo_rider(s: &v1::Snapshot) -> Option<RiderId> {
    s.riders
        .iter()
        .find(|u| u.echo)
        .map(|u| RiderId(u.rider_id))
}

/// Who may change the world clock (spec §14 Phase 9, 9D).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ClockAccess {
    /// Every rider: a local server, where the single player is the host.
    Anyone,
    /// Only the host (the rider connected longest) in a shared session.
    #[default]
    Host,
    /// Nobody (set by the organizer on the server).
    Nobody,
}

impl ClockAccess {
    /// Whether `rider` may do it, with `host` the session's host.
    pub fn allows(self, rider: Option<RiderId>, host: Option<RiderId>) -> bool {
        match self {
            ClockAccess::Anyone => true,
            ClockAccess::Host => rider.is_some() && rider == host,
            ClockAccess::Nobody => false,
        }
    }
}

/// [`ClockAccess`] on the wire (`WorldClock.access`, `Welcome.world_access`).
pub fn access_to_wire(access: ClockAccess) -> i32 {
    (match access {
        ClockAccess::Anyone => v1::ClockAccess::Anyone,
        ClockAccess::Host => v1::ClockAccess::Host,
        ClockAccess::Nobody => v1::ClockAccess::Nobody,
    }) as i32
}

/// A received access value (unknown values: anyone, as an old server's 0).
pub fn access_from_wire(v: i32) -> ClockAccess {
    match v1::ClockAccess::try_from(v) {
        Ok(v1::ClockAccess::Host) => ClockAccess::Host,
        Ok(v1::ClockAccess::Nobody) => ClockAccess::Nobody,
        _ => ClockAccess::Anyone,
    }
}

/// A world switch request (spec §3.2.1): package and route (empty: free ride).
pub fn world_request(world: &str, route: Option<&str>) -> v1::ClientMessage {
    world_request_at(world, route, None)
}

/// [`world_request`] with a free ride's start: the point (local x, z
/// metres of the world) whose nearest road the ride starts on (spec 3.2.1
/// *Start point on the globe*).
pub fn world_request_at(
    world: &str,
    route: Option<&str>,
    start: Option<[f64; 2]>,
) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::World(v1::WorldRequest {
        world: world.to_owned(),
        route: route.unwrap_or_default().to_owned(),
        route_edges: None,
        start: start.map(|[x, z]| v1::TeleportPoint { x_m: x, z_m: z }),
    }))
}

/// A world switch request with a route the host's app matched onto the
/// package itself (spec 2.7 Q2 (a): a library route), sent as its edge
/// list.
pub fn world_request_edges(world: &str, route: v1::RouteEdges) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::World(v1::WorldRequest {
        world: world.to_owned(),
        route: route.name.clone(),
        route_edges: Some(route),
        start: None,
    }))
}

/// Most steps a sent route may have (a 300 km route crosses some 10 000
/// edges).
pub const MAX_ROUTE_EDGE_STEPS: usize = 100_000;

/// A route as an edge list on the wire (spec 2.7 Q2 (a)); `library`: the
/// library route it was matched from (id, version). An edge list carries
/// only road steps: off-road parts (`RouteStep::Track`, spec 2.2.1) are
/// not in it – library routes lie on the roads (2.7 *Routes come from GPX
/// files*), and a route with off-road parts reaches the clients as text
/// (`Welcome.graph_route_text`).
pub fn route_edges_to_wire(
    route: &ocw_world::GraphRoute,
    library: Option<(&str, u32)>,
) -> v1::RouteEdges {
    v1::RouteEdges {
        name: route.name.clone(),
        steps: route
            .steps
            .iter()
            .filter_map(|s| match *s {
                ocw_world::RouteStep::Edge { id, from_m, to_m } => Some(v1::RouteEdgeStep {
                    edge_id: id.0,
                    from_mm: (from_m * 1000.0).round() as i64,
                    to_mm: (to_m * 1000.0).round() as i64,
                    turnaround: false,
                }),
                ocw_world::RouteStep::Turnaround => Some(v1::RouteEdgeStep {
                    turnaround: true,
                    ..Default::default()
                }),
                ocw_world::RouteStep::Track(_) => None,
            })
            .collect(),
        is_loop: route.is_loop,
        library_id: library.map(|(id, _)| id.to_owned()).unwrap_or_default(),
        library_version: library.map_or(0, |(_, v)| v),
    }
}

/// A sent edge list as a route (whether it fits the road graph is
/// checked by `GraphRoute::resolve`): at least one edge step, at most
/// [`MAX_ROUTE_EDGE_STEPS`], metres within an edge's reach (100 km), a
/// name.
pub fn route_edges_from_wire(m: &v1::RouteEdges) -> Result<ocw_world::GraphRoute, String> {
    if m.steps.len() > MAX_ROUTE_EDGE_STEPS {
        return Err(format!(
            "the route has {} steps (at most {MAX_ROUTE_EDGE_STEPS})",
            m.steps.len()
        ));
    }
    let name = m.name.trim();
    if name.is_empty() || name.chars().count() > 120 {
        return Err("the route needs a name of at most 120 characters".into());
    }
    let mut steps = Vec::with_capacity(m.steps.len());
    const MAX_MM: i64 = 100_000_000;
    for (i, s) in m.steps.iter().enumerate() {
        if s.turnaround {
            steps.push(ocw_world::RouteStep::Turnaround);
        } else if (0..=MAX_MM).contains(&s.from_mm) && (0..=MAX_MM).contains(&s.to_mm) {
            steps.push(ocw_world::RouteStep::Edge {
                id: ocw_world::graph::EdgeId(s.edge_id),
                from_m: s.from_mm as f64 / 1000.0,
                to_m: s.to_mm as f64 / 1000.0,
            });
        } else {
            return Err(format!(
                "step {i}: the metres along the edge are out of range"
            ));
        }
    }
    if !steps
        .iter()
        .any(|s| matches!(s, ocw_world::RouteStep::Edge { .. }))
    {
        return Err("the route has no edges".into());
    }
    Ok(ocw_world::GraphRoute {
        name: name.to_owned(),
        steps,
        is_loop: m.is_loop,
        off_road: ocw_world::OffRoadRule::default(),
    })
}

/// Restart the ride at the session's start place (spec 6.1 *Restart on a
/// server*; only to servers whose `Welcome.ride_restart` is set).
pub fn ride_restart() -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Restart(v1::RideRestart {
        start_at: None,
    }))
}

/// What a server says when it did not start a rider at the place they
/// named (a `DevCommandResult` that is not ok): one of these, then why.
pub const NOT_MOVED: &str = "not moved: ";
pub const STARTS_AT_START: &str = "you start at the ride's start: ";

/// Whether `message` is one of them.
pub fn is_place_note(message: &str) -> bool {
    message.starts_with(NOT_MOVED) || message.starts_with(STARTS_AT_START)
}

/// A Restart at a place (degrees; spec 4.7.5 *A start picked in a room*;
/// only to servers whose `Welcome.starts_at_place` is set).
pub fn ride_restart_at(lat_deg: f64, lon_deg: f64) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Restart(v1::RideRestart {
        start_at: Some(v1::PlaceOnEarth { lat_deg, lon_deg }),
    }))
}

/// The rider's setting for roundabouts (spec 2.2.1 *Off the roundabout*).
pub fn roundabout_to_wire(exit: RingExit) -> i32 {
    (match exit {
        RingExit::Straight => v1::RoundaboutExit::Straight,
        RingExit::MainRoad => v1::RoundaboutExit::MainRoad,
        RingExit::First => v1::RoundaboutExit::First,
        RingExit::Random => v1::RoundaboutExit::Random,
    }) as i32
}

/// The setting as sent; absent or unknown: straight on.
pub fn roundabout_from_wire(exit: i32) -> RingExit {
    match v1::RoundaboutExit::try_from(exit) {
        Ok(v1::RoundaboutExit::MainRoad) => RingExit::MainRoad,
        Ok(v1::RoundaboutExit::First) => RingExit::First,
        Ok(v1::RoundaboutExit::Random) => RingExit::Random,
        Ok(v1::RoundaboutExit::Straight) | Err(_) => RingExit::Straight,
    }
}

/// The setting changed during the ride: for roundabouts entered by path
/// step `from_step` or a later one (only to servers whose
/// `Welcome.roundabout_exits` is set).
pub fn roundabout_choice(exit: RingExit, from_step: u64) -> v1::ClientMessage {
    client_message(v1::client_message::Msg::Roundabout(v1::RoundaboutChoice {
        exit: roundabout_to_wire(exit),
        from_step,
    }))
}

/// The world clock message for session time `t` (s).
pub fn world_clock(
    c: &ocw_sky::WorldClock,
    t: f64,
    access: ClockAccess,
    host: Option<RiderId>,
) -> v1::WorldClock {
    v1::WorldClock {
        world_unix_ms: c.now(t),
        rate: c.rate() as f32,
        mode: match c.mode() {
            ocw_sky::ClockMode::Real => v1::ClockMode::Real,
            ocw_sky::ClockMode::Fixed => v1::ClockMode::Fixed,
            ocw_sky::ClockMode::Offset => v1::ClockMode::Offset,
        } as i32,
        speed: c.speed() as f32,
        paused: c.paused(),
        offset_ms: c.offset_ms(t),
        access: access_to_wire(access),
        host_rider_id: host.map_or(0, |h| h.0),
    }
}

/// The clock as a client sees it (from a [`v1::WorldClock`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClockInfo {
    pub world_ms: i64,
    pub rate: f64,
    pub mode: ocw_sky::ClockMode,
    pub speed: f64,
    pub paused: bool,
    pub offset_ms: i64,
    pub access: ClockAccess,
    pub host: Option<RiderId>,
}

impl ClockInfo {
    /// Whether rider `me` may change the clock.
    pub fn may_change(&self, me: Option<RiderId>) -> bool {
        self.access.allows(me, self.host)
    }
}

pub fn clock_info(c: &v1::WorldClock) -> ClockInfo {
    ClockInfo {
        world_ms: c.world_unix_ms,
        rate: f64::from(c.rate),
        mode: match v1::ClockMode::try_from(c.mode) {
            Ok(v1::ClockMode::Fixed) => ocw_sky::ClockMode::Fixed,
            Ok(v1::ClockMode::Offset) => ocw_sky::ClockMode::Offset,
            _ => ocw_sky::ClockMode::Real,
        },
        speed: f64::from(c.speed),
        paused: c.paused,
        offset_ms: c.offset_ms,
        access: access_from_wire(c.access),
        host: (c.host_rider_id != 0).then_some(RiderId(c.host_rider_id)),
    }
}

/// A time-machine request (spec §14 Phase 9, 9D).
pub fn clock_request(change: ocw_sky::ClockChange) -> v1::ClientMessage {
    use ocw_sky::ClockChange as K;
    use v1::clock_request::Change;
    let change = match change {
        K::Real => Change::Real(true),
        K::Fixed(ms) => Change::FixedUnixMs(ms),
        K::Offset(ms) => Change::OffsetMs(ms),
        K::Step(ms) => Change::StepMs(ms),
        K::Speed(s) => Change::Speed(s as f32),
        K::Paused(p) => Change::Paused(p),
    };
    client_message(v1::client_message::Msg::Clock(v1::ClockRequest {
        change: Some(change),
    }))
}

/// The change a [`v1::ClockRequest`] asks for.
pub fn clock_change(r: &v1::ClockRequest) -> Option<ocw_sky::ClockChange> {
    use ocw_sky::ClockChange as K;
    use v1::clock_request::Change;
    Some(match r.change.as_ref()? {
        Change::Real(_) => K::Real,
        Change::FixedUnixMs(ms) => K::Fixed(*ms),
        Change::OffsetMs(ms) => K::Offset(*ms),
        Change::StepMs(ms) => K::Step(*ms),
        Change::Speed(s) => K::Speed(f64::from(*s)),
        Change::Paused(p) => K::Paused(*p),
    })
}

#[cfg(test)]
mod wire_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Spec 2.2.1 *Off the roundabout*: the choices survive the wire; an
    /// absent or unknown one is straight on.
    #[test]
    fn the_roundabout_exit_survives_the_wire() {
        for exit in RingExit::ALL {
            assert_eq!(roundabout_from_wire(roundabout_to_wire(exit)), exit);
        }
        assert_eq!(roundabout_from_wire(0), RingExit::Straight);
        assert_eq!(roundabout_from_wire(99), RingExit::Straight);
        assert_eq!(v1::Hello::default().roundabout_exit, 0);
        let sent = encode(&roundabout_choice(RingExit::First, 12));
        let Ok(v1::client_message::Msg::Roundabout(r)) = decode_client(&sent) else {
            panic!("a roundabout choice");
        };
        assert_eq!(
            (roundabout_from_wire(r.exit), r.from_step),
            (RingExit::First, 12)
        );
    }
    use v1::client_message::Msg;

    /// A route sent as an edge list (spec 2.7 Q2 (a)) arrives as the same
    /// `GraphRoute`; empty, nameless or non-finite lists are refused.
    #[test]
    fn route_edges_round_trip_and_bad_lists_are_refused() {
        use ocw_world::graph::EdgeId;
        use ocw_world::{GraphRoute, RouteStep};
        let route = GraphRoute {
            name: "Ada's climb".into(),
            steps: vec![
                RouteStep::Edge {
                    id: EdgeId(100),
                    from_m: 30.0,
                    to_m: 400.0,
                },
                RouteStep::Turnaround,
                RouteStep::Edge {
                    id: EdgeId(100),
                    from_m: 400.0,
                    to_m: 10.5,
                },
            ],
            is_loop: false,
            off_road: Default::default(),
        };
        let wire = route_edges_to_wire(&route, Some(("valley/ada-climb", 2)));
        let bytes = encode(&world_request_edges("fiction/valley", wire));
        let Msg::World(w) = decode_client(&bytes).unwrap() else {
            panic!("not a world request")
        };
        assert_eq!(w.route, "Ada's climb");
        let e = w.route_edges.unwrap();
        assert_eq!(
            (e.library_id.as_str(), e.library_version),
            ("valley/ada-climb", 2)
        );
        assert_eq!(route_edges_from_wire(&e).unwrap(), route);
        let mut bad = e.clone();
        bad.steps.clear();
        assert!(route_edges_from_wire(&bad).is_err());
        let mut bad = e.clone();
        bad.name = " ".into();
        assert!(route_edges_from_wire(&bad).is_err());
        let mut bad = e;
        bad.steps[0].to_mm = -5;
        assert!(route_edges_from_wire(&bad).is_err());
    }

    #[test]
    fn world_requests_and_access_round_trip() {
        let bytes = encode(&world_request(
            "europe/liechtenstein@3",
            Some("Vaduz - Malbun"),
        ));
        let Msg::World(w) = decode_client(&bytes).unwrap() else {
            panic!("not a world request")
        };
        assert_eq!(
            (w.world.as_str(), w.route.as_str()),
            ("europe/liechtenstein@3", "Vaduz - Malbun")
        );
        let Msg::World(w) = decode_client(&encode(&world_request("x", None))).unwrap() else {
            panic!()
        };
        assert!(w.route.is_empty(), "free ride");
        for a in [ClockAccess::Anyone, ClockAccess::Host, ClockAccess::Nobody] {
            assert_eq!(access_from_wire(access_to_wire(a)), a);
        }
        assert_eq!(access_from_wire(99), ClockAccess::Anyone);
        let (me, other) = (Some(RiderId(1)), Some(RiderId(2)));
        assert!(ClockAccess::Anyone.allows(other, me));
        assert!(ClockAccess::Host.allows(me, me) && !ClockAccess::Host.allows(other, me));
        assert!(!ClockAccess::Host.allows(None, None));
        assert!(!ClockAccess::Nobody.allows(me, me));
    }

    #[test]
    fn voice_identity_roundtrip() {
        for id in [0, 1, 42, u32::MAX] {
            let s = voice_identity(RiderId(id));
            assert_eq!(rider_of_voice_identity(&s), Some(RiderId(id)), "{s}");
        }
        for bad in [
            "",
            "rider-",
            "rider-x",
            "rider--1",
            "rider-+1",
            "rider-01",
            "bot-1",
            "rider-4294967296",
        ] {
            assert_eq!(rider_of_voice_identity(bad), None, "{bad}");
        }
    }

    #[test]
    fn voice_group_names() {
        assert!(valid_voice_group("team-7"));
        assert!(valid_voice_group(&"a".repeat(MAX_VOICE_GROUP_LEN)));
        for bad in ["", "Team", "a b", "ä", "a_b", "../x"] {
            assert!(!valid_voice_group(bad), "{bad}");
        }
        assert!(!valid_voice_group(&"a".repeat(MAX_VOICE_GROUP_LEN + 1)));
    }

    #[test]
    fn voice_request_roundtrip() {
        let bytes = encode(&voice_request(v1::VoiceChannel::Group, "team-7"));
        match decode_client(&bytes).unwrap() {
            Msg::Voice(r) => {
                assert_eq!(r.channel(), v1::VoiceChannel::Group);
                assert_eq!(r.group, "team-7");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn event_messages_roundtrip() {
        for spec in [
            EventSpec::GroupRide {
                target_w: Some(180.0),
            },
            EventSpec::Race {
                laps: Some(3),
                length_m: None,
            },
            EventSpec::TimeTrial {
                laps: None,
                length_m: Some(4200.0),
            },
            EventSpec::Race {
                laps: None,
                length_m: None,
            },
        ] {
            let start = event_start(&spec, Some(4));
            let bytes = encode(&client_message(Msg::Event(v1::EventRequest {
                req: Some(v1::event_request::Req::Start(start)),
            })));
            let Msg::Event(v1::EventRequest {
                req: Some(v1::event_request::Req::Start(back)),
            }) = decode_client(&bytes).unwrap()
            else {
                panic!()
            };
            assert_eq!(back.bots, Some(4));
            assert_eq!(event_spec(&back), Some(spec));
        }
        assert_eq!(event_spec(&v1::EventStart::default()), None);
        // The state, with standings.
        let mut ev = Event::new(
            7,
            EventKind::Race {
                length_m: 8000.0,
                laps: Some(2),
            },
            100,
            4000.0,
            vec![(RiderId(1), "Ana".into()), (RiderId(2), "Bot 1".into())],
        );
        ev.update(100, &[]);
        let standings = vec![
            Standing {
                id: RiderId(2),
                name: "Bot 1".into(),
                position: 1,
                progress_m: 8000.0,
                finish_s: Some(612.345),
                dnf: false,
                dnf_reason: None,
                gap_ahead_s: None,
            },
            Standing {
                id: RiderId(1),
                name: "Ana".into(),
                position: 2,
                progress_m: 7990.5,
                finish_s: None,
                dnf: true,
                dnf_reason: Some(ocw_sim::event::DnfReason::Injured),
                gap_ahead_s: Some(1.25),
            },
        ];
        let wire = event_state(Some(&ev), &standings, 123);
        let info = event_info(&wire).unwrap();
        assert_eq!(info.id, 7);
        assert_eq!(info.kind, ev.kind);
        assert_eq!(info.phase, EventPhase::Countdown);
        assert_eq!((info.go_tick, info.server_tick), (ev.go_tick, 123));
        assert_eq!(info.start_line_m, 4000.0);
        assert_eq!(info.standings, standings);
        assert_eq!(info.race_time_s(ev.go_tick as f64 + 25.0), 0.5);
        // No event (cancelled).
        assert_eq!(event_info(&event_state(None, &[], 5)), None);
        let group = Event::new(1, EventKind::GroupRide { target_w: 150.0 }, 0, 0.0, vec![]);
        let info = event_info(&event_state(Some(&group), &[], 0)).unwrap();
        assert_eq!(info.kind, EventKind::GroupRide { target_w: 150.0 });
    }

    #[test]
    fn roundtrip_client_message() {
        let sample = v1::SensorSample {
            seq: 7,
            client_time_us: 123,
            power_w: Some(250.0),
            cadence_rpm: Some(90.0),
            heart_rate_bpm: None,
            brake: Some(true),
            virtual_power: None,
            status: None,
            client_tick: 0,
            recent: Vec::new(),
            steer: None,
            turn: None,
        };
        let bytes = encode(&client_message(Msg::Sample(sample.clone())));
        match decode_client(&bytes).unwrap() {
            Msg::Sample(s) => assert_eq!(s, sample),
            other => panic!("unexpected {other:?}"),
        }
    }

    /// The world clock through the wire and back (spec §14 Phase 9).
    #[test]
    fn world_clock_round_trip() {
        use v1::server_message::Msg as S;
        let mut c = ocw_sky::WorldClock::new(1_781_000_000_000);
        c.set_speed(10.0, 600.0).unwrap();
        let msg = world_clock(&c, 20.0, ClockAccess::Host, Some(RiderId(3)));
        let snap = v1::Snapshot {
            server_tick: 1000,
            riders: Vec::new(),
            human_riders: 1,
            clock: Some(msg),
            ..Default::default()
        };
        let bytes = encode(&server_message(S::Snapshot(snap)));
        let S::Snapshot(s) = decode_server(&bytes).unwrap() else {
            panic!("a snapshot")
        };
        let info = clock_info(&s.clock.unwrap());
        assert_eq!(info.world_ms, c.now(20.0));
        assert_eq!(info.world_ms, 1_781_000_000_000 + 10_000 + 6_000_000);
        assert_eq!((info.rate, info.speed, info.paused), (600.0, 600.0, false));
        assert_eq!(info.mode, ocw_sky::ClockMode::Fixed);
        assert_eq!(info.offset_ms, 6_000_000 - 10_000);
        assert!(info.may_change(Some(RiderId(3))));
        assert!(!info.may_change(Some(RiderId(4))));
        assert!(!info.may_change(None));
        let anyone = ClockInfo {
            access: ClockAccess::Anyone,
            ..info
        };
        assert!(anyone.may_change(Some(RiderId(4))));
        let nobody = ClockInfo {
            access: ClockAccess::Nobody,
            ..info
        };
        assert!(!nobody.may_change(Some(RiderId(3))));
        // Requests.
        use ocw_sky::ClockChange as K;
        for change in [
            K::Real,
            K::Fixed(-5),
            K::Offset(7),
            K::Step(-9),
            K::Speed(60.0),
            K::Paused(true),
        ] {
            let bytes = encode(&clock_request(change));
            let Msg::Clock(r) = decode_client(&bytes).unwrap() else {
                panic!("a clock request")
            };
            assert_eq!(clock_change(&r), Some(change));
        }
        assert_eq!(clock_change(&v1::ClockRequest { change: None }), None);
    }

    #[test]
    fn roundtrip_server_snapshot() {
        use v1::server_message::Msg as S;
        let snapshot = v1::Snapshot {
            server_tick: 4242,
            riders: vec![
                quantize(&ocw_sim::RiderSnapshot {
                    id: RiderId(1),
                    name: "Ana".into(),
                    state: RiderState {
                        distance: 3949.99,
                        speed: 12.5,
                        lateral_offset: -1.2,
                        heading: 0.123,
                        turn_curvature: -0.0345,
                    },
                    power_w: 310.0,
                    last_input_seq: 77,
                    god: None,
                    off_road: None,
                    wild: None,
                    crash: None,
                    bump: None,
                    bike: ocw_core::ProfileId::Gravel,
                    look: ocw_core::RiderLook {
                        frame: ocw_core::Rgb(0x123456),
                        pattern: ocw_core::KitPattern::Sash,
                        ..Default::default()
                    },
                    build_hash: 0,
                }),
                quantize(&ocw_sim::RiderSnapshot {
                    id: RiderId(2),
                    name: "Bot".into(),
                    state: RiderState {
                        distance: 0.0,
                        speed: 0.0,
                        lateral_offset: 1.2,
                        ..Default::default()
                    },
                    power_w: 0.0,
                    last_input_seq: 0,
                    god: None,
                    off_road: None,
                    wild: None,
                    crash: None,
                    bump: None,
                    bike: Default::default(),
                    look: Default::default(),
                    build_hash: 0,
                }),
            ],
            human_riders: 2,
            clock: Some(v1::WorldClock {
                world_unix_ms: 1_781_000_000_000,
                rate: 600.0,
                mode: v1::ClockMode::Fixed as i32,
                speed: 600.0,
                paused: false,
                offset_ms: -3_600_000,
                access: v1::ClockAccess::Host as i32,
                host_rider_id: 1,
            }),
            collisions: v1::CollisionMode::Soft as i32,
            chaotic_bots: true,
            weather: None,
            damage: true,
            traffic: None,
            part: 0,
            parts: 0,
        };
        let bytes = encode(&server_message(S::Snapshot(snapshot.clone())));
        match decode_server(&bytes).unwrap() {
            S::Snapshot(s) => {
                assert_eq!(s, snapshot);
                let (id, st) = dequantize(&s.riders[0]);
                assert_eq!(id, RiderId(1));
                assert!((st.distance - 3949.99).abs() < 1e-9);
                assert!((st.lateral_offset + 1.2).abs() < 1e-9);
                assert_eq!(s.riders[0].last_input_seq, 77);
                let (bike, look) = rider_look(&s.riders[0]);
                assert_eq!(bike, ocw_core::ProfileId::Gravel);
                let look = look.unwrap();
                assert_eq!(look.frame, ocw_core::Rgb(0x123456));
                assert_eq!(look.pattern, ocw_core::KitPattern::Sash);
                assert_eq!(rider_look(&s.riders[1]).0, ocw_core::ProfileId::Road);
            }
            other => panic!("unexpected {other:?}"),
        }
        let welcome = v1::Welcome {
            protocol_version: PROTOCOL_VERSION,
            rider_id: 9,
            tick_rate_hz: 50,
            broadcast_rate_hz: 10,
            route_id: "test-loop".into(),
            free_ride: false,
            world: Some(v1::WorldPackageId {
                name: "Liechtenstein".into(),
                graph_hash: 0x0123_4567_89ab_cdef,
            }),
            graph_route: "Rheintal".into(),
            voice: true,
            clock: None,
            world_access: 2,
            god_access: 1,
            echo_bot: true,
            ..Default::default()
        };
        let bytes = encode(&server_message(S::Welcome(welcome.clone())));
        assert_eq!(decode_server(&bytes).unwrap(), S::Welcome(welcome));
    }

    #[test]
    fn quantization_clamps_out_of_range_values() {
        let u = quantize(&ocw_sim::RiderSnapshot {
            id: RiderId(1),
            name: String::new(),
            state: RiderState {
                distance: -3.0,
                speed: -1.0,
                lateral_offset: 0.004,
                ..Default::default()
            },
            power_w: -5.0,
            last_input_seq: 0,
            god: None,
            off_road: None,
            wild: None,
            crash: None,
            bump: None,
            bike: Default::default(),
            look: Default::default(),
            build_hash: 0,
        });
        assert_eq!(u.distance_cm, 0);
        assert_eq!(u.lateral_offset_cm, 0);
        // A negative speed and power travel as their sizes with a sign
        // flag (spec 3.2 *Negative watts reverse*).
        assert_eq!((u.speed_mm_s, u.power_w), (1000, 5));
        assert!(u.backwards && u.power_negative);
        assert_eq!(dequantize(&u).1.speed, -1.0);
        assert_eq!(update_power_w(&u), -5.0);
    }

    /// Forwards and 0 W or more: no flags, as older servers send.
    #[test]
    fn forward_riders_carry_no_reverse_flags() {
        let u = v1::RiderUpdate {
            speed_mm_s: 8000,
            power_w: 250,
            ..Default::default()
        };
        assert_eq!(dequantize(&u).1.speed, 8.0);
        assert_eq!(update_power_w(&u), 250.0);
    }

    /// God mode (spec §14 Phase 13E): the mode and the unicorn's pose
    /// travel with the rider update; riders without it are riding.
    #[test]
    fn god_mode_roundtrips_in_rider_updates_and_requests() {
        let pose = ocw_sim::god::GodPose {
            pos: [1234.5, 812.25, -77.0],
            yaw: 1.25,
            pitch: -0.5,
            speed: 220.0,
        };
        let snap = |god| ocw_sim::RiderSnapshot {
            id: RiderId(3),
            name: "Uni".into(),
            state: RiderState::default(),
            power_w: 180.0,
            last_input_seq: 0,
            god,
            off_road: None,
            wild: None,
            crash: None,
            bump: None,
            bike: Default::default(),
            look: Default::default(),
            build_hash: 0,
        };
        let u = quantize(&snap(Some(pose)));
        let bytes = encode(&u);
        let back = <v1::RiderUpdate as prost::Message>::decode(bytes.as_slice()).unwrap();
        assert_eq!(rider_god(&back), Some(pose));
        assert_eq!(rider_god(&quantize(&snap(None))), None);
        // Off the road (spec §14 Phase 13A): the pose round trips to the
        // millimetre, the yaw to 1e-5 rad (wrapped into 0 … 2π).
        let mut off = snap(None);
        off.off_road = Some(ocw_sim::offroad::OffRoadPose {
            x: 1234.5678,
            z: -987.6543,
            yaw: -0.75,
        });
        let back = <v1::RiderUpdate as prost::Message>::decode(encode(&quantize(&off)).as_slice())
            .unwrap();
        let p = rider_off_road(&back).unwrap();
        assert!(
            (p.x - 1234.5678).abs() < 1e-3 && (p.z + 987.6543).abs() < 1e-3,
            "{p:?}"
        );
        let dy = (p.yaw - (-0.75f64).rem_euclid(std::f64::consts::TAU)).abs();
        assert!(dy < 2e-5, "{p:?}");
        assert_eq!(rider_off_road(&quantize(&snap(None))), None);
        // An old server's update (no mode): riding.
        assert_eq!(rider_god(&v1::RiderUpdate::default()), None);
        let Msg::God(r) = decode_client(&encode(&god_leave(true, 1.0, 2.0))).unwrap() else {
            panic!("a god request")
        };
        assert_eq!(
            r.req,
            Some(v1::god_request::Req::Leave(v1::GodLeave {
                fly_back: true,
                x_m: 1.0,
                z_m: 2.0
            }))
        );
        assert!(matches!(
            decode_client(&encode(&god_enter())).unwrap(),
            Msg::God(v1::GodRequest {
                req: Some(v1::god_request::Req::Enter(true))
            })
        ));
        let w = god_pose_to_wire(&pose, 7, true);
        assert_eq!((w.seq, w.teleport), (7, true));
        assert_eq!(god_pose_from_wire(&w), pose);
    }

    #[test]
    fn empty_message_is_rejected() {
        let bytes = encode(&v1::ClientMessage { msg: None });
        assert!(matches!(decode_client(&bytes), Err(ProtocolError::Empty)));
        assert!(decode_client(&[0xff, 0xff]).is_err());
        let bytes = encode(&v1::ServerMessage { msg: None });
        assert!(matches!(decode_server(&bytes), Err(ProtocolError::Empty)));
    }

    #[test]
    fn free_ride_paths_and_turns_round_trip() {
        use ocw_world::graph::{Edge, Oneway, RoadClass, RoadGraph};
        let edge = |id: u64, a: u32, b: u32, p: [[f64; 2]; 2]| Edge {
            id: EdgeId(id),
            from: VertexId(a),
            to: VertexId(b),
            points: p.to_vec(),
            class: RoadClass::Residential,
            name: None,
            width_m: 5.0,
            bridge: false,
            tunnel: false,
            dead_end_m: None,
            boundary: false,
            oneway: Oneway::No,
            bike: Default::default(),
            osm_way: 1,
            profile: Vec::new(),
        };
        let net = RoadNetwork::new(RoadGraph {
            vertices: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 80.0]],
            edges: vec![
                edge(u64::MAX - 7, 0, 1, [[0.0, 0.0], [100.0, 0.0]]),
                edge(42, 1, 2, [[100.0, 0.0], [100.0, 80.0]]),
            ],
            boundary_vertices: Default::default(),
        });
        let change = ocw_sim::PathChange {
            rider: RiderId(4),
            reset: true,
            first_index: 17,
            start_m: 1234.5,
            segments: vec![
                Segment::Edge {
                    edge: 0,
                    from_m: 12.25,
                    to_m: 100.0,
                },
                Segment::Edge {
                    edge: 1,
                    from_m: 0.0,
                    to_m: 70.0,
                },
                Segment::Turnaround(TurnReason::Manual),
                Segment::Edge {
                    edge: 1,
                    from_m: 70.0,
                    to_m: 0.0,
                },
                // An off-road part of the route (spec 2.2.1, M7).
                Segment::Track(0),
            ],
        };
        let u = path_update(&change, &net);
        assert_eq!(u.steps[4].track, 1);
        assert_eq!(u.steps[0].track, 0);
        assert_eq!(u.steps[0].edge_id, u64::MAX - 7);
        let bytes = encode(&server_message(v1::server_message::Msg::Path(u.clone())));
        let v1::server_message::Msg::Path(back) = decode_server(&bytes).unwrap() else {
            panic!()
        };
        assert_eq!(back, u);
        assert_eq!(path_segments(&back, &net).unwrap(), change.segments);
        // Unknown edges are refused.
        let mut bad = back.clone();
        bad.steps[1].edge_id = 999;
        assert!(path_segments(&bad, &net).unwrap_err().contains("999"));
        // Turn intents.
        let c = TurnChoice {
            junction: VertexId(1),
            edge: 1,
            forward: true,
        };
        let t = turn_intent(3, VertexId(1), Some(&c), &net);
        assert_eq!(t.exit_edge_id, Some(42));
        assert_eq!(turn_choice(&t, &net), Some(c));
        let none = turn_intent(4, VertexId(1), None, &net);
        assert_eq!(none.exit_edge_id, None);
        assert_eq!(turn_choice(&none, &net), None);
    }

    #[test]
    fn quantization_keeps_centimetres() {
        let snap = ocw_sim::RiderSnapshot {
            id: RiderId(3),
            name: "x".into(),
            state: RiderState {
                distance: 1234.567,
                speed: 9.8765,
                lateral_offset: -1.234,
                heading: -0.2004,
                turn_curvature: 0.01234,
            },
            power_w: 201.6,
            last_input_seq: 9,
            god: None,
            off_road: None,
            wild: None,
            crash: None,
            bump: None,
            bike: Default::default(),
            look: Default::default(),
            build_hash: 0,
        };
        let u = quantize(&snap);
        assert_eq!(u.power_w, 202);
        let (id, s) = dequantize(&u);
        assert_eq!(id, RiderId(3));
        assert!((s.distance - 1234.57).abs() < 1e-9);
        assert!((s.speed - 9.877).abs() < 1e-9);
        assert!((s.lateral_offset + 1.23).abs() < 1e-9);
        assert!((s.heading + 0.2).abs() < 1e-9);
        assert!((s.turn_curvature - 0.0123).abs() < 1e-9);
    }

    /// The character (spec §14 Phase 4, 4C, W4) round-trips in the full
    /// look (Hello, BikeChange, RiderBuild), is left out of the snapshots'
    /// looks, and is validated on arrival.
    #[test]
    fn the_character_round_trips_once_per_change_not_in_snapshots() {
        let look = ocw_core::RiderLook {
            jersey: ocw_core::Rgb(0x43A047),
            character: ocw_core::Character {
                height_cm: 191,
                shape: ocw_core::BodyShape::Ample,
                skin: 9,
                moustache: 2,
                beard: 4,
                hair: 3,
                hair_colour: ocw_core::Rgb(0xB3482A),
                glasses: 2,
                ..Default::default()
            },
            ..Default::default()
        };
        let wire: v1::RiderLook = look.into();
        assert_eq!(ocw_core::RiderLook::from(&wire), look);
        let snap = snapshot_look(&look);
        assert_eq!(snap.height_cm, None);
        assert_eq!(snap.skin, None);
        let back = ocw_core::RiderLook::from(&snap);
        assert_eq!(back.jersey, look.jersey);
        assert_eq!(back.character, ocw_core::Character::default());
        // A RiderBuild carries it, with or without parts.
        let msg = rider_build(RiderId(3), ocw_core::ProfileId::Road, None, Some(&look));
        let bytes = encode(&server_message(v1::server_message::Msg::RiderBuild(msg)));
        let v1::server_message::Msg::RiderBuild(b) = decode_server(&bytes).unwrap() else {
            panic!("a rider build")
        };
        assert_eq!(build_info(&b).look, Some(look));
        // The kit design travels the same way (spec §14 Phase 8 T6).
        let designed = ocw_core::RiderLook {
            pattern: ocw_core::KitPattern::Chevrons,
            design: ocw_core::KitDesign {
                second: Some(ocw_core::Rgb(0x1E88E5)),
                third: Some(ocw_core::Rgb(0xF2F2EE)),
                number: 137,
                helmet_pattern: true,
                shorts: Some(ocw_core::Rgb(0x3949AB)),
                socks: None,
                shoes: Some(ocw_core::Rgb(0x1E1E22)),
                gloves: Some(ocw_core::Rgb(0xE53935)),
                helmet_finish: ocw_core::Finish::Matte,
                shoe_finish: ocw_core::Finish::Gloss,
                cut: ocw_core::KitCut::Standard,
            },
            ..look
        };
        let wire: v1::RiderLook = designed.into();
        assert_eq!(ocw_core::RiderLook::from(&wire), designed);
        let snap = snapshot_look(&designed);
        assert_eq!((snap.race_number, snap.shorts_rgb), (None, None));
        assert_eq!(snap.kit_pattern, 4, "the pattern is in the snapshots");
        assert_eq!(
            ocw_core::RiderLook::from(&snap).design,
            ocw_core::KitDesign::default()
        );
        let msg = rider_build(RiderId(4), ocw_core::ProfileId::Road, None, Some(&designed));
        let bytes = encode(&server_message(v1::server_message::Msg::RiderBuild(msg)));
        let v1::server_message::Msg::RiderBuild(b) = decode_server(&bytes).unwrap() else {
            panic!("a rider build")
        };
        assert_eq!(build_info(&b).look, Some(designed));
        // A plain look adds only the two finishes to the wire.
        let plain: v1::RiderLook = ocw_core::RiderLook::default().into();
        assert_eq!(
            (
                plain.kit_second_rgb,
                plain.race_number,
                plain.helmet_pattern
            ),
            (None, None, None)
        );
        // The skin (spec §14 Phase 4, 4N, v4.51): the 16-step tone round
        // trips, the 12-step index is written for older apps, and an older
        // app's index (no `skin_tone`) becomes the nearest new tone.
        for tone in 0..ocw_core::character::SKIN_TONES.len() as u8 {
            let mut l = ocw_core::RiderLook::default();
            l.character.skin = tone;
            let w = v1::RiderLook::from(l);
            assert_eq!(w.skin_tone, Some(u32::from(tone)));
            assert_eq!(
                w.skin,
                Some(u32::from(ocw_core::character::skin_to_legacy(tone)))
            );
            assert_eq!(character(&w).skin, tone);
        }
        for old in 0..12u32 {
            let w = v1::RiderLook {
                skin: Some(old),
                ..Default::default()
            };
            assert_eq!(
                character(&w).skin,
                ocw_core::character::skin_from_legacy(old as u8),
                "{old}"
            );
        }
        // Out of range from the wire: the default's values, height clamped.
        let odd = v1::RiderLook {
            height_cm: Some(900),
            skin: Some(40),
            hair: Some(99),
            body_build: Some(7),
            race_number: Some(70_000),
            kit_second_rgb: Some(0xFF00_0001),
            helmet_finish: Some(9),
            ..Default::default()
        };
        let k = kit_design(&odd);
        assert_eq!(k.number, 0, "no number past 999");
        assert_eq!(k.second, Some(ocw_core::Rgb(0x000001)));
        assert_eq!(k.helmet_finish, ocw_core::Finish::Gloss);
        let c = character(&odd);
        let d = ocw_core::Character::default();
        assert_eq!(c.height_cm, ocw_core::character::HEIGHT_RANGE_CM.1);
        assert_eq!((c.skin, c.hair, c.shape), (d.skin, d.hair, d.shape));
    }

    /// The refined character (spec §14 Phase 4, 4N N12): base body,
    /// shape, age, moustache, beard, their colour and greying round-trip;
    /// an older app's look (no new fields) is migrated – its build to the
    /// shape, its face to the facial hair; an older app reading ours gets
    /// the nearest build and the W4 face; the whole look stays within
    /// 128 bytes, and none of it is in the snapshots.
    #[test]
    fn the_refined_character_round_trips_and_older_apps_understand_it() {
        use ocw_core::character::Age;
        use ocw_core::{BaseBody, BodyShape, Character, Rgb};
        for base in BaseBody::ALL {
            for shape in BodyShape::ALL {
                for age in Age::ALL {
                    let c = Character {
                        base,
                        shape,
                        age,
                        hair: 20,
                        moustache: 5,
                        beard: 7,
                        facial_hair_colour: Some(Rgb(0x6B4426)),
                        greying: age != Age::Fifties,
                        ..Character::default()
                    };
                    let look = ocw_core::RiderLook {
                        character: c,
                        ..Default::default()
                    };
                    let wire: v1::RiderLook = look.into();
                    assert_eq!(character(&wire), c, "{base:?} {shape:?} {age:?}");
                    assert_eq!(snapshot_look(&look).body_shape, None);
                }
            }
        }
        // The biggest look on the wire: every field set.
        let full = ocw_core::RiderLook {
            frame: Rgb(0xFFFFFF),
            jersey: Rgb(0xFFFFFE),
            helmet: Rgb(0xFFFFFD),
            pattern: ocw_core::KitPattern::Gradient,
            character: Character {
                height_cm: 205,
                base: BaseBody::BAthletic,
                shape: BodyShape::Obese,
                age: Age::Seventies,
                skin: 11,
                face: 4,
                hair: 20,
                hair_colour: Rgb(0xFFFFFF),
                greying: false,
                moustache: 5,
                beard: 7,
                facial_hair_colour: Some(Rgb(0xFFFFFF)),
                glasses: 2,
                ..Character::default()
            },
            design: ocw_core::KitDesign {
                second: Some(Rgb(0xFFFFFF)),
                third: Some(Rgb(0xFFFFFF)),
                number: 999,
                helmet_pattern: true,
                shorts: Some(Rgb(0xFFFFFF)),
                socks: Some(Rgb(0xFFFFFF)),
                shoes: Some(Rgb(0xFFFFFF)),
                gloves: Some(Rgb(0xFFFFFF)),
                helmet_finish: ocw_core::Finish::Matte,
                shoe_finish: ocw_core::Finish::Matte,
                cut: ocw_core::KitCut::Women,
            },
        };
        let wire: v1::RiderLook = full.into();
        let bytes = prost::Message::encode_to_vec(&wire);
        assert!(bytes.len() <= MAX_LOOK_BYTES, "{} bytes", bytes.len());
        // What an older app reads: the nearest build, the W4 face.
        assert_eq!(wire.body_build, Some(ocw_core::BodyBuild::Strong.wire()));
        assert_eq!(wire.face, Some(1), "a long beard reads as the W4 beard");
        // An older app's look: build and face migrated.
        let old = v1::RiderLook {
            body_build: Some(0),
            face: Some(2),
            hair: Some(3),
            ..Default::default()
        };
        let c = character(&old);
        assert_eq!(c.shape, BodyShape::Slim);
        assert_eq!((c.face, c.moustache, c.beard), (0, 1, 0));
        assert_eq!(
            (c.base, c.age, c.greying),
            (BaseBody::A, Age::Thirties, true)
        );
        let stubble = character(&v1::RiderLook {
            face: Some(3),
            ..Default::default()
        });
        assert_eq!((stubble.moustache, stubble.beard), (0, 1));
        // The server's view: any shape for any weight (Q23), a look over
        // 128 bytes refused.
        let heavy = ocw_core::RiderLook {
            character: Character {
                shape: BodyShape::Obese,
                ..Character::default()
            },
            ..Default::default()
        };
        assert_eq!(
            look_from_client(&heavy.into()).character.shape,
            BodyShape::Obese
        );
        let mut huge: v1::RiderLook = heavy.into();
        huge.frame_rgb = 0xFFFF_FFFF;
        huge.facial_hair_rgb = Some(0xFFFF_FFFF);
        huge.race_number = Some(u32::MAX);
        huge.moustache = Some(u32::MAX);
        huge.beard = Some(u32::MAX);
        huge.appearance_age = Some(u32::MAX);
        huge.body_type = Some(u32::MAX);
        huge.height_cm = Some(u32::MAX);
        huge.skin = Some(u32::MAX);
        huge.skin_tone = Some(u32::MAX);
        huge.hair = Some(u32::MAX);
        huge.glasses = Some(u32::MAX);
        huge.helmet_finish = Some(u32::MAX);
        huge.shoe_finish = Some(u32::MAX);
        huge.kit_pattern = u32::MAX;
        huge.body_shape = Some(u32::MAX);
        huge.body_build = Some(u32::MAX);
        huge.face = Some(u32::MAX);
        huge.face_shape = Some(u32::MAX);
        huge.face_slider = Some(u32::MAX);
        huge.lip_makeup = Some(u32::MAX);
        huge.eyeliner = Some(u32::MAX);
        huge.hair_style = Some(u32::MAX);
        huge.hair_tie = Some(u32::MAX);
        huge.fringe = Some(true);
        for c in [
            &mut huge.kit_second_rgb,
            &mut huge.kit_third_rgb,
            &mut huge.shorts_rgb,
            &mut huge.socks_rgb,
            &mut huge.shoes_rgb,
            &mut huge.gloves_rgb,
            &mut huge.hair_rgb,
        ] {
            *c = Some(u32::MAX);
        }
        huge.helmet_pattern = Some(true);
        huge.greying = Some(false);
        assert!(prost::Message::encoded_len(&huge) > MAX_LOOK_BYTES);
        assert_eq!(look_from_client(&huge), ocw_core::RiderLook::default());
    }

    /// Looks from the network are validated: colours to 24 bits, unknown
    /// patterns plain, unknown bikes the default profile.
    #[test]
    fn looks_from_the_wire_are_validated() {
        let wire = v1::RiderLook {
            frame_rgb: 0xFF00_00FF,
            jersey_rgb: 0x00AB_CDEF,
            helmet_rgb: 0,
            kit_pattern: 77,
            ..Default::default()
        };
        let l = ocw_core::RiderLook::from(&wire);
        assert_eq!(l.frame, ocw_core::Rgb(0x0000FF));
        assert_eq!(l.jersey, ocw_core::Rgb(0xABCDEF));
        assert_eq!(l.pattern, ocw_core::KitPattern::Plain);
        let u = v1::RiderUpdate {
            bike_profile: "hovercraft".into(),
            ..Default::default()
        };
        assert_eq!(rider_look(&u), (ocw_core::ProfileId::Road, None));
        let back = v1::RiderLook::from(ocw_core::RiderLook::default());
        assert_eq!(
            ocw_core::RiderLook::from(&back),
            ocw_core::RiderLook::default()
        );
    }

    /// The workshop's `BikeChange` and the hearts total survive the wire
    /// (spec §14 Phase 4, 4A, 4E).
    #[test]
    fn bike_change_and_hearts_round_trip() {
        let look = ocw_core::RiderLook {
            frame: ocw_core::Rgb(0x1E88E5),
            ..Default::default()
        };
        let parts = vec!["wheels.road-carbon.top".to_string(), "lights.set".into()];
        let m = bike_change("tt", ocw_core::ProfileId::TimeTrial, look, &parts);
        let back = decode_client(&encode(&m)).unwrap();
        let v1::client_message::Msg::BikeChange(c) = back else {
            panic!("{back:?}")
        };
        assert_eq!(c.bike_id, "tt");
        assert_eq!(
            ocw_core::ProfileId::from_wire(Some(&c.bike_profile)),
            ocw_core::ProfileId::TimeTrial
        );
        assert_eq!(ocw_core::RiderLook::from(&c.look.unwrap()), look);
        assert_eq!(c.parts, parts);
        let u = v1::RiderUpdate {
            hearts: 1239,
            ..Default::default()
        };
        let snap = v1::Snapshot {
            riders: vec![u],
            ..Default::default()
        };
        let bytes = encode(&server_message(v1::server_message::Msg::Snapshot(snap)));
        let Ok(v1::server_message::Msg::Snapshot(s)) = decode_server(&bytes) else {
            panic!()
        };
        assert_eq!(s.riders[0].hearts, 1239);
        // Old clients' samples have no virtual-power flag: real power.
        let sample = v1::SensorSample::default();
        assert_eq!(sample.virtual_power, None);
    }

    /// The echo test's messages survive the wire (spec §7 *Echo bot*).
    #[test]
    fn echo_bot_round_trip() {
        let m = echo_request(true, true);
        let back = decode_client(&encode(&m)).unwrap();
        assert_eq!(
            back,
            v1::client_message::Msg::Echo(v1::EchoRequest {
                on: true,
                here: true
            })
        );
        let snap = v1::Snapshot {
            riders: vec![
                v1::RiderUpdate {
                    rider_id: 3,
                    ..Default::default()
                },
                v1::RiderUpdate {
                    rider_id: 7,
                    display_name: "Echo".into(),
                    echo: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let msg = server_message(v1::server_message::Msg::Snapshot(snap));
        let Ok(v1::server_message::Msg::Snapshot(back)) = decode_server(&encode(&msg)) else {
            panic!("no snapshot")
        };
        assert_eq!(echo_rider(&back), Some(RiderId(7)));
        assert!(!back.riders[0].echo, "others are not");
        let w = v1::Welcome {
            echo_bot: true,
            ..Default::default()
        };
        let msg = server_message(v1::server_message::Msg::Welcome(w));
        let Ok(v1::server_message::Msg::Welcome(back)) = decode_server(&encode(&msg)) else {
            panic!("no welcome")
        };
        assert!(back.echo_bot);
        // Older peers: absent means no Echo rider, no echo bot.
        assert_eq!(echo_rider(&v1::Snapshot::default()), None);
    }

    /// Spec 5.1: `Welcome.physics_model` round-trips; a Welcome without it
    /// (an older server: field 36 absent) decodes as model 0.
    #[test]
    fn the_physics_model_round_trips_and_an_old_welcome_is_model_0() {
        let back = |w: v1::Welcome| {
            let msg = server_message(v1::server_message::Msg::Welcome(w));
            match decode_server(&encode(&msg)) {
                Ok(v1::server_message::Msg::Welcome(w)) => w,
                other => panic!("no welcome: {other:?}"),
            }
        };
        let new = v1::Welcome {
            physics_model: 7,
            ..Default::default()
        };
        assert_eq!(back(new).physics_model, 7);
        // What an older server sends: `rider_id = 3` (field 2, varint),
        // nothing else.
        let old = v1::Welcome::decode([0x10, 0x03].as_slice()).unwrap();
        assert_eq!((old.rider_id, old.physics_model), (3, 0));
    }

    #[test]
    fn crashes_bumps_and_collision_modes_round_trip() {
        use ocw_sim::collide::{Bump, ContactKind, CrashPhase, CrashView, Mode};
        let crash = CrashView {
            phase: CrashPhase::Down,
            elapsed_s: 1.234,
            down_s: 4.5,
            kind: ContactKind::WheelTouch,
            by: Some(RiderId(7)),
            impulse: [-1.25, 0.75],
            speed: 9.876,
        };
        let snap = ocw_sim::RiderSnapshot {
            id: RiderId(3),
            name: "R".into(),
            bike: ocw_core::ProfileId::default(),
            look: ocw_core::RiderLook::default(),
            state: RiderState::default(),
            power_w: 0.0,
            last_input_seq: 0,
            god: None,
            off_road: None,
            wild: None,
            crash: Some(crash),
            bump: Some(Bump {
                tick: 99,
                strength: 0.08,
                side: -1.0,
            }),
            build_hash: 0,
        };
        let bytes = encode(&quantize(&snap));
        let u = v1::RiderUpdate::decode(bytes.as_slice()).unwrap();
        assert_eq!(rider_crash(&u), Some(crash));
        let b = rider_bump(&u).unwrap();
        assert_eq!((b.tick, b.side), (99, -1.0));
        assert!((b.strength - 0.08).abs() < 1e-9);
        // A crash into the world (spec §14 Phase 12 K3): what was hit.
        for kind in [
            ContactKind::World(ocw_sim::collide::ObstacleKind::Tree),
            ContactKind::World(ocw_sim::collide::ObstacleKind::Railing),
            ContactKind::RoadEdge,
            ContactKind::Slide,
            ContactKind::Leaves,
            ContactKind::Vehicle,
        ] {
            let tree = quantize(&ocw_sim::RiderSnapshot {
                crash: Some(CrashView {
                    kind,
                    by: None,
                    ..crash
                }),
                ..snap.clone()
            });
            let bytes = encode(&tree);
            let u = v1::RiderUpdate::decode(bytes.as_slice()).unwrap();
            assert_eq!(rider_crash(&u).unwrap().kind, kind);
        }
        // Riding: no crash; an old server's update has none either.
        let riding = quantize(&ocw_sim::RiderSnapshot {
            crash: None,
            bump: None,
            ..snap
        });
        assert_eq!(rider_crash(&riding), None);
        assert_eq!(rider_bump(&riding), None);
        for m in [Mode::Off, Mode::Soft, Mode::Full] {
            assert_eq!(collision_mode_from_wire(collision_mode_to_wire(m)), m);
        }
        assert_eq!(collision_mode_from_wire(0), Mode::Off, "older servers");
        // The rules request and the staged contact decode.
        let m = decode_client(&encode(&rules_request(Some(true), None, None))).unwrap();
        assert!(
            matches!(m, v1::client_message::Msg::Rules(r) if r.collisions == Some(true) && r.chaotic_bots.is_none())
        );
        let m = decode_client(&encode(&stage_contact(true))).unwrap();
        assert!(
            matches!(m, v1::client_message::Msg::Dev(v1::DevCommand { cmd: Some(v1::dev_command::Cmd::Stage(s)) }) if s.crash)
        );
    }

    /// K4 (spec §14 Phase 12E): a rider's damage, the carried condition of
    /// the hello, the rules and the requests survive the wire.
    #[test]
    fn damage_round_trip() {
        use ocw_sim::damage::{Damage, Loss, Part, Rules, Stop, StopKind};
        let mut d = Damage::fresh();
        d.rider = 0.437;
        d.parts[Part::RearWheel.index()] = 0.25;
        d.parts[Part::Drivetrain.index()] = 0.6;
        d.flat = [false, true];
        d.chain_broken = true;
        d.stop = Some(Stop {
            kind: StopKind::Puncture,
            left_s: 12.5,
        });
        d.limited = true;
        d.spare = true;
        d.crashes = 3;
        d.abandoned = true;
        d.last_hit = Some(Loss {
            tick: 9001,
            rider: 0.12,
            bike: 0.2,
            parts: Part::RearWheel.bit(),
            crash: true,
        });
        let msg = v1::RiderUpdate {
            rider_id: 4,
            damage: Some(damage_to_wire(&d)),
            ..Default::default()
        };
        let back = v1::RiderUpdate::decode(encode(&msg).as_slice()).unwrap();
        let got = rider_damage(&back).expect("damage in the update");
        assert_eq!(got, d);
        assert_eq!(
            back.damage.as_ref().unwrap().bike_pm,
            ocw_sim::damage::per_mille(d.bike())
        );
        assert_eq!(
            rider_damage(&v1::RiderUpdate::default()),
            None,
            "absent: unchanged"
        );
        // An older server's update without parts: a fresh bike.
        let old = damage_from_wire(&v1::DamageState {
            rider_pm: 800,
            ..Default::default()
        });
        assert_eq!(old.bike(), 1.0);
        // The hello's carried condition.
        let mut parts = [1.0; ocw_sim::damage::PARTS];
        parts[Part::Frame.index()] = 0.5;
        let (r, p) = carried_from_wire(&carried_damage(0.6, &parts));
        assert_eq!((r, p), (0.6, parts));
        // The organiser's rules and the requests.
        let rules = Rules {
            on: Some(true),
            dnf_badly_injured: true,
            neutral_service: true,
            service_s: Some(20),
        };
        assert_eq!(damage_rules_from_wire(&damage_rules_to_wire(&rules)), rules);
        // The neutral service's wait at most 10 minutes.
        let long = damage_rules_from_wire(&v1::DamageRules {
            service_s: Some(99_999),
            ..Default::default()
        });
        assert_eq!(long.service_s, Some(ocw_sim::damage::MAX_SERVICE_S));
        let m = decode_client(&encode(&rules_request(None, None, Some(true)))).unwrap();
        assert!(matches!(m, v1::client_message::Msg::Rules(r) if r.damage == Some(true)));
        let m = decode_client(&encode(&damage_request(true))).unwrap();
        assert!(matches!(m, v1::client_message::Msg::Damage(r) if r.repair));
        let m = decode_client(&encode(&stage_damage("rear_wheel", 0.3))).unwrap();
        let v1::client_message::Msg::Dev(v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::Damage(st)),
        }) = m
        else {
            panic!("a staged damage");
        };
        assert_eq!(
            damage_stage(&st),
            Some(ocw_sim::session::DamageStage::Part(Part::RearWheel, 0.3))
        );
        assert_eq!(
            damage_stage(&v1::StageDamage {
                target: "wings".into(),
                condition_pm: 0
            }),
            None
        );
    }

    /// K6 (spec §14 Phase 12): the organiser's rules survive the request,
    /// the event's state carries them and every DNF's reason; an older
    /// server's state allows the aids.
    #[test]
    fn organiser_rules_and_dnf_reasons_round_trip() {
        use ocw_sim::event::{DnfReason, Rules};
        let rules = Rules {
            collisions: Some(ocw_sim::collide::Mode::Soft),
            physics: Some(ocw_sim::PhysicsMode::Equal),
            weather_physics: Some(true),
            damage: Some(ocw_sim::damage::Rules {
                on: Some(true),
                dnf_badly_injured: true,
                neutral_service: true,
                service_s: Some(15),
            }),
            aids: Some(true),
            allow_wild: true,
            chaotic_bots: Some(true),
            time_limit_s: Some(300.0),
            duration_s: None,
            // A start pen asked for (spec 6.2 *Start pen*).
            pen_s: Some(90.0),
        };
        let spec = EventSpec::Race {
            laps: Some(1),
            length_m: None,
        };
        let start = with_event_rules(event_start(&spec, Some(3)), &rules);
        let bytes = encode(&client_message(Msg::Event(v1::EventRequest {
            req: Some(v1::event_request::Req::Start(start)),
        })));
        let Msg::Event(v1::EventRequest {
            req: Some(v1::event_request::Req::Start(back)),
        }) = decode_client(&bytes).unwrap()
        else {
            panic!()
        };
        assert_eq!(event_rules(&back), rules);
        assert_eq!(event_rules(&event_start(&spec, None)), Rules::default());
        // In the state.
        let mut ev = Event::new(
            3,
            EventKind::Race {
                length_m: 1000.0,
                laps: None,
            },
            0,
            0.0,
            vec![(RiderId(1), "Ana".into())],
        );
        let wire = event_state(Some(&ev), &[], 1);
        let info = event_info(&wire).unwrap();
        assert!(info.aids, "a race: aids allowed by default (Phase 12 Q8)");
        assert!(!info.allow_wild);
        assert_eq!((info.chaotic_bots, info.time_limit_s), (false, None));
        ev.set_rules(&rules);
        let info = event_info(&event_state(Some(&ev), &[], 1)).unwrap();
        assert!(info.aids && info.chaotic_bots);
        assert!(info.allow_wild);
        assert_eq!(info.time_limit_s, Some(300.0));
        assert_eq!(info.damage.service_s, Some(15));
        // Every reason.
        for r in [
            None,
            Some(DnfReason::Left),
            Some(DnfReason::TimeLimit),
            Some(DnfReason::Injured),
            Some(DnfReason::BikeBroken),
        ] {
            assert_eq!(dnf_reason_from_wire(dnf_reason_to_wire(r)), r);
        }
        // An older server sends no aids rule: allowed.
        let mut old = event_state(Some(&ev), &[], 1);
        old.aids = None;
        assert!(event_info(&old).unwrap().aids);
    }

    /// W3 (spec §14 Phase 4, 4G): the race mode in the event request and
    /// state, the build of a rider, its hash in the snapshots and the
    /// parts in the hello survive the wire.
    #[test]
    fn race_modes_and_builds_round_trip() {
        use ocw_sim::PhysicsMode as M;
        for m in M::ALL {
            assert_eq!(physics_mode_from_wire(physics_mode_to_wire(m)), Some(m));
            let spec = EventSpec::Race {
                laps: None,
                length_m: Some(2000.0),
            };
            let start = event_start_with(&spec, Some(2), Some(m));
            let back = v1::EventStart::decode(encode(&start).as_slice()).unwrap();
            assert_eq!(event_physics(&back), Some(m));
            assert_eq!(event_spec(&back), Some(spec));
            let mut ev = Event::new(
                1,
                EventKind::Race {
                    length_m: 2000.0,
                    laps: None,
                },
                0,
                0.0,
                vec![],
            );
            ev.physics = m;
            let state =
                v1::EventState::decode(encode(&event_state(Some(&ev), &[], 0)).as_slice()).unwrap();
            assert_eq!(event_info(&state).unwrap().physics, m);
        }
        // Absent: by the kind on the server; an older server's state: open.
        assert_eq!(
            event_physics(&event_start(&EventSpec::GroupRide { target_w: None }, None)),
            None
        );
        let old = v1::EventState {
            phase: v1::EventPhase::Running as i32,
            kind: v1::EventKind::Race as i32,
            ..Default::default()
        };
        assert_eq!(event_info(&old).unwrap().physics, M::Open);
        assert_eq!(physics_mode_from_wire(99), None);

        let parts: Vec<String> = ["wheels.road-carbon.top", "tyres.road.race"]
            .map(String::from)
            .to_vec();
        let b = ocw_sim::build::build(
            ocw_sim::PartTable::shipped(),
            ocw_core::ProfileId::Road,
            &parts,
        );
        let wire = rider_build(RiderId(4), ocw_core::ProfileId::Road, Some(&b), None);
        let msg = server_message(v1::server_message::Msg::RiderBuild(wire));
        let v1::server_message::Msg::RiderBuild(back) = decode_server(&encode(&msg)).unwrap()
        else {
            panic!("a rider build");
        };
        let info = build_info(&back);
        assert_eq!(info.rider, RiderId(4));
        assert_eq!(info.hash, b.hash());
        assert_eq!(info.profile, ocw_core::ProfileId::Road);
        assert_eq!(info.parts, b.parts);
        assert!((info.effect.flat - b.flat_gain).abs() < 1e-4);
        assert!((info.effect.climb - b.climb_gain).abs() < 1e-4);
        assert!((info.effect.mass_kg - b.params.bike_mass_kg).abs() < 1e-3);
        assert_eq!(info.effect.capped, b.capped());
        // The stock bike: hash 0, no parts.
        let stock = build_info(&rider_build(
            RiderId(5),
            ocw_core::ProfileId::Gravel,
            None,
            None,
        ));
        assert_eq!((stock.hash, stock.parts.len()), (0, 0));
        assert_eq!(stock.profile, ocw_core::ProfileId::Gravel);
        // The hash rides in every rider update (6 bytes: a 2-byte tag and
        // 4), the parts not.
        let snap = ocw_sim::RiderSnapshot {
            id: RiderId(4),
            name: "A".into(),
            bike: ocw_core::ProfileId::Road,
            look: Default::default(),
            state: RiderState::default(),
            power_w: 0.0,
            last_input_seq: 0,
            god: None,
            off_road: None,
            wild: None,
            crash: None,
            bump: None,
            build_hash: b.hash(),
        };
        let u = quantize(&snap);
        assert_eq!(u.build_hash, b.hash());
        let plain = quantize(&ocw_sim::RiderSnapshot {
            build_hash: 0,
            ..snap
        });
        assert_eq!(encode(&u).len(), encode(&plain).len() + 6);
        // Hello carries the start build.
        let hello = v1::Hello {
            parts: parts.clone(),
            ..Default::default()
        };
        assert_eq!(
            v1::Hello::decode(encode(&hello).as_slice()).unwrap().parts,
            parts
        );
        // A bot's bike for the dev tools.
        let dev = v1::DevCommand {
            cmd: Some(v1::dev_command::Cmd::BotBike(v1::BotBike {
                rider_id: 2,
                bike_profile: "road".into(),
                parts: parts.clone(),
                power_w: Some(300.0),
                lane_m: Some(-2.4),
                name: "Stock".into(),
            })),
        };
        assert_eq!(
            v1::DevCommand::decode(encode(&dev).as_slice()).unwrap(),
            dev
        );
    }

    /// The eye colour (4N *Faces*) crosses the wire in `eye_colour` (30);
    /// brown is not sent, a look without the field (an older app) has
    /// brown eyes, a number past the list reads as brown.
    #[test]
    fn the_eye_colour_round_trips_and_older_looks_are_brown() {
        for eyes in 0..ocw_core::character::EYE_COLOURS.len() as u8 {
            let look = ocw_core::RiderLook {
                character: ocw_core::Character {
                    eyes,
                    beard: 3,
                    ..Default::default()
                },
                ..Default::default()
            };
            let wire: v1::RiderLook = look.into();
            assert_eq!(wire.eye_colour, (eyes != 0).then_some(u32::from(eyes)));
            assert_eq!(character(&wire).eyes, eyes);
            assert!(prost::Message::encoded_len(&wire) <= MAX_LOOK_BYTES);
        }
        let old = v1::RiderLook {
            hair: Some(2),
            glasses: Some(1),
            ..Default::default()
        };
        assert_eq!(character(&old).eyes, 0);
        let odd = v1::RiderLook {
            eye_colour: Some(77),
            ..Default::default()
        };
        assert_eq!(character(&odd).eyes, 0);
    }

    /// The hair of 4S F4 crosses the wire: the women's styles in
    /// `hair_style` (44) with the nearest older style in `hair` (10) for
    /// older apps, which read that one; the older styles only in `hair`;
    /// the fringe (45) and the hair tie (46) only when set; a look
    /// without them (an older app) has no fringe and the hair's tie;
    /// values past the lists read as the default.
    #[test]
    fn the_f4_hair_round_trips_and_older_apps_read_the_nearest_style() {
        use ocw_core::character::{HAIR_F4_FIRST, HAIR_STYLES, HAIR_TIES, hair_fallback};
        for hair in 0..HAIR_STYLES.len() as u8 {
            for (fringe, tie) in [(false, 0u8), (true, 0), (false, 3), (true, 7)] {
                let c = ocw_core::Character {
                    hair,
                    fringe,
                    hair_tie: tie,
                    ..Default::default()
                };
                let wire: v1::RiderLook = ocw_core::RiderLook {
                    character: c,
                    ..Default::default()
                }
                .into();
                assert_eq!(wire.hair, Some(u32::from(hair_fallback(hair))));
                assert!(wire.hair.unwrap() < u32::from(HAIR_F4_FIRST));
                assert_eq!(
                    wire.hair_style,
                    (hair >= HAIR_F4_FIRST).then_some(u32::from(hair))
                );
                assert_eq!(wire.fringe, fringe.then_some(true));
                assert_eq!(wire.hair_tie, (tie != 0).then_some(u32::from(tie)));
                assert_eq!(character(&wire), c.validated(), "{hair}");
                // What an app before F4 reads: the nearest style.
                let older = v1::RiderLook {
                    hair_style: None,
                    fringe: None,
                    hair_tie: None,
                    ..wire
                };
                assert_eq!(character(&older).hair, hair_fallback(hair));
            }
        }
        let odd = v1::RiderLook {
            hair: Some(2),
            hair_style: Some(99),
            hair_tie: Some(HAIR_TIES.len() as u32),
            ..Default::default()
        };
        let c = character(&odd);
        assert_eq!((c.hair, c.fringe, c.hair_tie), (2, false, 0));
    }

    /// The face's slider and the make-up (4S F3) cross the wire in
    /// `face_slider` (41), `lip_makeup` (42) and `eyeliner` (43), sent only
    /// when they differ from the default; every value round-trips with the
    /// two new face shapes; a look without them (an older app) has the face
    /// as drawn before (the male end) and no make-up; values past the lists
    /// read as the default; the biggest look stays within the server's
    /// bytes.
    #[test]
    fn the_face_slider_and_the_makeup_round_trip_and_older_looks_keep_their_face() {
        use ocw_core::character::{EYELINERS, FACE_SLIDER_MALE, FACES, LIP_MAKEUP};
        for face in [0u8, 5, 6] {
            for slider in 0..=FACE_SLIDER_MALE {
                for (lips, liner) in [(0u8, 0u8), (1, 0), (0, 4), (5, 2)] {
                    let c = ocw_core::Character {
                        face,
                        face_slider: slider,
                        lip_makeup: lips,
                        eyeliner: liner,
                        ..Default::default()
                    };
                    let look = ocw_core::RiderLook {
                        character: c,
                        ..Default::default()
                    };
                    let wire: v1::RiderLook = look.into();
                    assert_eq!(
                        wire.face_slider,
                        (slider != FACE_SLIDER_MALE).then_some(u32::from(slider))
                    );
                    assert_eq!(wire.lip_makeup, (lips != 0).then_some(u32::from(lips)));
                    assert_eq!(wire.eyeliner, (liner != 0).then_some(u32::from(liner)));
                    assert_eq!(character(&wire), c.validated(), "{face} {slider}");
                    assert!(prost::Message::encoded_len(&wire) <= MAX_LOOK_BYTES);
                }
            }
        }
        assert_eq!(FACES.len(), 7);
        let old = v1::RiderLook {
            face_shape: Some(2),
            ..Default::default()
        };
        let c = character(&old);
        assert_eq!(
            (c.face, c.face_slider, c.lip_makeup, c.eyeliner),
            (2, FACE_SLIDER_MALE, 0, 0)
        );
        let odd = v1::RiderLook {
            face_slider: Some(99),
            lip_makeup: Some(LIP_MAKEUP.len() as u32 + 1),
            eyeliner: Some(EYELINERS.len() as u32 + 1),
            ..Default::default()
        };
        let c = character(&odd);
        assert_eq!(
            (c.face_slider, c.lip_makeup, c.eyeliner),
            (FACE_SLIDER_MALE, 0, 0)
        );
    }

    /// The face's shape (4N Q35 (b)) crosses the wire in `face_shape`
    /// (36): Classic is not sent; every shape round-trips with every
    /// facial hair, whose W4 face in `face` (8) an older app still reads;
    /// a look without the field (an older app, or this app before the
    /// shapes – whose `face` holds the facial hair) is Classic; a number
    /// past the list reads as Classic; the biggest look stays within the
    /// server's 128 bytes.
    #[test]
    fn the_face_shape_round_trips_and_older_looks_are_classic() {
        use ocw_core::character::{BEARDS, FACES, MOUSTACHES};
        for face in 0..FACES.len() as u8 {
            for (moustache, beard) in [(0, 0), (0, 4), (1, 0), (0, 1), (5, 7)] {
                let c = ocw_core::Character {
                    face,
                    moustache,
                    beard,
                    ..Default::default()
                };
                let look = ocw_core::RiderLook {
                    character: c,
                    ..Default::default()
                };
                let wire: v1::RiderLook = look.into();
                assert_eq!(wire.face_shape, (face != 0).then_some(u32::from(face)));
                assert_eq!(wire.face, Some(u32::from(c.legacy_face())));
                assert_eq!(
                    character(&wire),
                    c.validated(),
                    "{face} {moustache} {beard}"
                );
                assert!(moustache < MOUSTACHES.len() as u8 && beard < BEARDS.len() as u8);
                // What the app before the shapes reads: the facial hair
                // from the new fields, the shape not at all (Classic).
                let before = v1::RiderLook {
                    face_shape: None,
                    ..wire
                };
                let b = character(&before);
                assert_eq!((b.face, b.moustache, b.beard), (0, moustache, beard));
            }
        }
        // The look of the app before the shapes: `face` was the W4 face of
        // its beard (1) – never a shape.
        let bearded = v1::RiderLook {
            face: Some(1),
            beard: Some(4),
            moustache: Some(0),
            ..Default::default()
        };
        assert_eq!(character(&bearded).face, 0);
        let odd = v1::RiderLook {
            face_shape: Some(77),
            ..Default::default()
        };
        assert_eq!(character(&odd).face, 0);
        // The decoded bytes of an older app (no field 36) decode.
        let old_bytes = prost::Message::encode_to_vec(&bearded);
        let back = <v1::RiderLook as prost::Message>::decode(old_bytes.as_slice()).unwrap();
        assert_eq!(back.face_shape, None);
    }

    /// The glasses' lens (4C *Dressing room*, v7.96) crosses the wire in
    /// `lens_rgb` (38): every lens round trips, a look without it (an
    /// older app) has the glasses' own lens; it reaches the other riders
    /// with the rest of the look.
    #[test]
    fn the_lens_round_trips_and_older_looks_keep_the_glasses_own() {
        for lens in
            std::iter::once(None).chain(ocw_core::character::LENSES.iter().map(|(_, c)| Some(*c)))
        {
            let look = ocw_core::RiderLook {
                character: ocw_core::Character {
                    glasses: 2,
                    lens,
                    ..Default::default()
                },
                ..Default::default()
            };
            let wire = v1::RiderLook::from(look);
            assert_eq!(wire.lens_rgb, lens.map(|c| c.0));
            let bytes = prost::Message::encode_to_vec(&wire);
            let back: v1::RiderLook = prost::Message::decode(bytes.as_slice()).unwrap();
            assert_eq!(look_from_client(&back).character.lens, lens);
        }
        let older = v1::RiderLook {
            lens_rgb: None,
            ..v1::RiderLook::from(ocw_core::RiderLook::default())
        };
        assert_eq!(character(&older).lens, None);
    }

    /// The frame colour of the glasses that cost hearts (4C *Cycling
    /// glasses*) crosses the wire in `glasses_frame_rgb` (47); a look
    /// without it (an older app's) has the pair's own frame, and an older
    /// app that skips the field reads the rest of the look as before.
    #[test]
    fn the_glasses_frame_round_trips_and_older_looks_have_the_pairs_own() {
        for frame in [None, Some(ocw_core::Rgb(0xD81E3A))] {
            let look = ocw_core::RiderLook {
                character: ocw_core::Character {
                    glasses_frame: frame,
                    ..Default::default()
                },
                ..Default::default()
            };
            let wire = v1::RiderLook::from(look);
            assert_eq!(wire.glasses_frame_rgb, frame.map(|c| c.0));
            let bytes = prost::Message::encode_to_vec(&wire);
            let back: v1::RiderLook = prost::Message::decode(bytes.as_slice()).unwrap();
            assert_eq!(look_from_client(&back).character.glasses_frame, frame);
            let older = v1::RiderLook {
                glasses_frame_rgb: None,
                ..wire
            };
            assert_eq!(
                character(&older),
                ocw_core::Character {
                    glasses_frame: None,
                    ..look.character.validated()
                }
            );
        }
    }

    /// The hairline (4N Q36 (c)) crosses the wire in `hairline` (37) only
    /// when it was picked by hand; a look without the field – an older
    /// app's, or one following the age – shows the age's proposal, and an
    /// unknown number does too. The fullest look stays in the size limit.
    #[test]
    fn the_hairline_round_trips_and_older_looks_follow_the_age() {
        use ocw_core::character::{Age, Hairline};
        for h in Hairline::ALL.map(Some).into_iter().chain([None]) {
            let look = ocw_core::RiderLook {
                character: ocw_core::Character {
                    hairline: h,
                    age: Age::Sixties,
                    ..Default::default()
                },
                ..Default::default()
            };
            let wire: v1::RiderLook = look.into();
            assert_eq!(wire.hairline, h.map(Hairline::wire));
            let back = character(&wire);
            assert_eq!(back.hairline, h);
            assert_eq!(back, look.character.validated());
            let bytes = prost::Message::encode_to_vec(&wire);
            let decoded = <v1::RiderLook as prost::Message>::decode(bytes.as_slice()).unwrap();
            assert_eq!(character(&decoded).hairline, h);
        }
        // An older app's look (no field): the age's proposal, body A in
        // the 50s receding.
        let old = v1::RiderLook {
            hair: Some(0),
            appearance_age: Some(Age::Fifties.wire()),
            ..Default::default()
        };
        let c = character(&old);
        assert_eq!(c.hairline, None);
        assert_eq!(c.hairline_shown(), Hairline::Receding);
        let odd = v1::RiderLook {
            hairline: Some(42),
            ..Default::default()
        };
        assert_eq!(character(&odd).hairline, None);
        // An older app ignores the field: the rest of the look decodes the
        // same without it.
        let full: v1::RiderLook = ocw_core::RiderLook {
            character: ocw_core::Character {
                hairline: Some(Hairline::Both),
                ..Default::default()
            },
            ..Default::default()
        }
        .into();
        let without = v1::RiderLook {
            hairline: None,
            ..full
        };
        assert_eq!(
            ocw_core::Character {
                hairline: None,
                ..character(&full)
            },
            character(&without)
        );
        // The fullest look a new app sends stays in the server's limit.
        let rgb = Some(ocw_core::Rgb(0xFE_DC_BA));
        let fullest = ocw_core::RiderLook {
            frame: ocw_core::Rgb(0xFF_FF_FF),
            jersey: ocw_core::Rgb(0xFF_FF_FE),
            helmet: ocw_core::Rgb(0xFF_FE_FF),
            pattern: ocw_core::KitPattern::Gradient,
            character: ocw_core::Character {
                height_cm: 205,
                base: ocw_core::BaseBody::BCurvy,
                shape: ocw_core::BodyShape::Obese,
                age: Age::Seventies,
                skin: 15,
                hair: (ocw_core::character::HAIR_STYLES.len() - 1) as u8,
                hair_colour: ocw_core::Rgb(0xFE_FE_FE),
                greying: false,
                moustache: 5,
                beard: 7,
                facial_hair_colour: rgb,
                glasses: 2,
                eyes: 6,
                hairline: Some(Hairline::Both),
                face: (ocw_core::character::FACES.len() - 1) as u8,
                lens: rgb,
                glasses_frame: rgb,
                face_slider: 0,
                lip_makeup: ocw_core::character::LIP_MAKEUP.len() as u8,
                eyeliner: ocw_core::character::EYELINERS.len() as u8,
                fringe: true,
                hair_tie: (ocw_core::character::HAIR_TIES.len() - 1) as u8,
            },
            design: ocw_core::KitDesign {
                second: rgb,
                third: rgb,
                number: 999,
                helmet_pattern: true,
                shorts: rgb,
                socks: rgb,
                shoes: rgb,
                gloves: rgb,
                helmet_finish: ocw_core::Finish::Matte,
                shoe_finish: ocw_core::Finish::Matte,
                cut: ocw_core::KitCut::Women,
            },
        };
        let wire: v1::RiderLook = fullest.into();
        let n = prost::Message::encoded_len(&wire);
        assert!(n <= MAX_LOOK_BYTES, "{n} bytes");
        assert_eq!(
            look_from_client(&wire).character.hairline,
            Some(Hairline::Both)
        );
    }
}
