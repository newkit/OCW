//! Wire completeness (spec 11.4.3 T5): random looks – every field, every
//! enum value, every palette index – cross the wire the way a rider's
//! look travels (`Hello` → the server's take → `RiderBuild` → the other
//! client) and come back equal. With the exhaustive destructuring in the
//! conversions a new field cannot be forgotten: it does not compile until
//! it is mapped, and a mapping that drops it fails here.

use std::collections::BTreeSet;

use ocw_core::character::{
    Age, BEARDS, BaseBody, BodyShape, EYE_COLOURS, FACES, GLASSES, HAIR_STYLES, Hairline,
    MOUSTACHES, SKIN_TONES,
};
use ocw_core::{Character, Finish, KitDesign, KitPattern, Rgb, RiderLook};
use prost::Message;

use super::testkit::{Rng, random_look};
use super::*;

/// The look as another client gets it: the rider's `Hello` (encoded and
/// decoded), the server's take (`look_from_client`), its `RiderBuild`
/// (encoded and decoded), the other client's conversion.
fn through_the_wire(look: RiderLook) -> RiderLook {
    let hello: v1::RiderLook = look.into();
    let hello = v1::RiderLook::decode(hello.encode_to_vec().as_slice()).unwrap();
    let server = look_from_client(&hello);
    let build: v1::RiderLook = server.into();
    let build = v1::RiderLook::decode(build.encode_to_vec().as_slice()).unwrap();
    RiderLook::from(&build)
}

/// T5: 1,000 random looks survive the way to the other riders, every
/// enum value and palette index among them; a look with values out of
/// range arrives as its validated self.
#[test]
fn every_look_survives_the_wire() {
    let mut r = Rng::new(0x0C_57_11_4E);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for i in 0..1000 {
        let look = random_look(&mut r);
        let wire: v1::RiderLook = look.into();
        assert!(
            wire.encoded_len() <= MAX_LOOK_BYTES,
            "look {i} is {} bytes: {look:?}",
            wire.encoded_len()
        );
        assert_eq!(through_the_wire(look), look, "look {i}");
        let c = look.character;
        let d = look.design;
        for s in [
            format!("pattern {:?}", look.pattern),
            format!("base {:?}", c.base),
            format!("shape {:?}", c.shape),
            format!("age {:?}", c.age),
            format!("hairline {:?}", c.hairline),
            format!("skin {}", c.skin),
            format!("face {}", c.face),
            format!("hair {}", c.hair),
            format!("moustache {}", c.moustache),
            format!("beard {}", c.beard),
            format!("glasses {}", c.glasses),
            format!("eyes {}", c.eyes),
            format!("greying {}", c.greying),
            format!("face slider {}", c.face_slider),
            format!("lip makeup {}", c.lip_makeup),
            format!("eyeliner {}", c.eyeliner),
            format!("fringe {}", c.fringe),
            format!("hair tie {}", c.hair_tie),
            format!("helmet finish {:?}", d.helmet_finish),
            format!("shoe finish {:?}", d.shoe_finish),
            format!("cut {:?}", d.cut),
            format!("helmet pattern {}", d.helmet_pattern),
            format!("number {}", d.number > 0),
        ] {
            seen.insert(s);
        }
    }
    // Every value of every enum and palette was drawn at least once.
    let wanted = KitPattern::ALL.len()
        + BaseBody::ALL.len()
        + BodyShape::ALL.len()
        + Age::ALL.len()
        + (Hairline::ALL.len() + 1)
        + SKIN_TONES.len()
        + FACES.len()
        + HAIR_STYLES.len()
        + MOUSTACHES.len()
        + BEARDS.len()
        + GLASSES.len()
        + EYE_COLOURS.len()
        + 2
        + 2 * Finish::ALL.len()
        + ocw_core::KitCut::ALL.len()
        + (usize::from(ocw_core::character::FACE_SLIDER_MALE) + 1)
        + (ocw_core::character::LIP_MAKEUP.len() + 1)
        + (ocw_core::character::EYELINERS.len() + 1)
        + 2
        + ocw_core::character::HAIR_TIES.len()
        + 2
        + 2;
    assert_eq!(seen.len(), wanted, "{seen:?}");
    // Out of range: the validated look arrives.
    for _ in 0..200 {
        let mut look = random_look(&mut r);
        look.character.skin = 200;
        look.character.hair = 99;
        look.character.height_cm = 20 + r.below(400) as u16;
        look.design.number = 1000 + r.below(9000) as u16;
        look.design.shorts = Some(Rgb(0xFF00_0000 | r.rgb().0));
        let expected = RiderLook {
            character: look.character.validated(),
            design: look.design.validated(),
            ..look
        };
        assert_eq!(through_the_wire(look), expected);
    }
}

/// T5: the wire look carries a value for every field a full look has –
/// no field of the schema stays at its default for a look that sets
/// everything (a field added to the schema but never filled fails here).
#[test]
fn a_full_look_fills_every_wire_field() {
    let look = RiderLook {
        frame: Rgb(0x123456),
        jersey: Rgb(0x654321),
        helmet: Rgb(0xABCDEF),
        pattern: KitPattern::Chevrons,
        character: Character {
            height_cm: 190,
            base: BaseBody::BCurvy,
            shape: BodyShape::Ample,
            age: Age::Sixties,
            skin: 9,
            face: 3,
            hair: 24,
            hair_colour: Rgb(0x332211),
            greying: false,
            moustache: 2,
            beard: 4,
            facial_hair_colour: Some(Rgb(0x443322)),
            glasses: 2,
            eyes: 5,
            hairline: Some(Hairline::Both),
            lens: Some(Rgb(0x2F6FD6)),
            glasses_frame: Some(Rgb(0xD81E3A)),
            face_slider: 3,
            lip_makeup: 2,
            eyeliner: 1,
            fringe: true,
            hair_tie: 2,
        },
        design: KitDesign {
            second: Some(Rgb(0x010203)),
            third: Some(Rgb(0x040506)),
            number: 42,
            helmet_pattern: true,
            shorts: Some(Rgb(0x070809)),
            socks: Some(Rgb(0x0A0B0C)),
            shoes: Some(Rgb(0x0D0E0F)),
            gloves: Some(Rgb(0x101112)),
            helmet_finish: Finish::Matte,
            shoe_finish: Finish::Matte,
            cut: ocw_core::KitCut::Women,
        },
    };
    let wire: v1::RiderLook = look.into();
    // Each field encoded alone differs from the default's encoding.
    let names = testkit::fields("RiderLook");
    let encoded = wire.encode_to_vec();
    let mut tags = BTreeSet::new();
    let mut buf = encoded.as_slice();
    while !buf.is_empty() {
        let (tag, wire_type) = prost::encoding::decode_key(&mut buf).unwrap();
        tags.insert(tag);
        prost::encoding::skip_field(
            wire_type,
            tag,
            &mut buf,
            prost::encoding::DecodeContext::default(),
        )
        .unwrap();
    }
    assert_eq!(
        tags.len(),
        names.len(),
        "fields set {tags:?} of {names:?}: a schema field the conversion never fills"
    );
}
