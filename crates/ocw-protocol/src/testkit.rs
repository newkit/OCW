//! Test helpers for the wire-completeness and parity tests (spec 11.4.3
//! T1 / T5): the compiled schema's field lists – a table of per-rider
//! attributes fails when a message gets a field it has no row for – and
//! a seeded generator of random looks (every field, every enum value).
//! Only with the feature `testkit` (and in this crate's tests), never in
//! the apps.

use ocw_core::character::{
    Age, BEARDS, BaseBody, BodyShape, EYE_COLOURS, FACES, GLASSES, HAIR_STYLES, HEIGHT_RANGE_CM,
    Hairline, MOUSTACHES, SKIN_TONES,
};
use ocw_core::{Character, Finish, KitDesign, KitPattern, Rgb, RiderLook};
use prost::Message;

/// The encoded `FileDescriptorSet` of `proto/ocw/v1/messages.proto`
/// (without comments), written by `build.rs`.
const DESCRIPTOR_SET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/ocw_descriptor.bin"));

/// The field names of message `name` of package `ocw.v1` (e.g.
/// `"RiderUpdate"`), in their number order; empty for an unknown message.
pub fn fields(name: &str) -> Vec<String> {
    let set = prost_types::FileDescriptorSet::decode(DESCRIPTOR_SET)
        .expect("build.rs wrote a valid descriptor set");
    let mut out: Vec<(i32, String)> = set
        .file
        .iter()
        .filter(|f| f.package() == "ocw.v1")
        .flat_map(|f| &f.message_type)
        .filter(|m| m.name() == name)
        .flat_map(|m| &m.field)
        .map(|f| (f.number(), f.name().to_string()))
        .collect();
    out.sort();
    out.into_iter().map(|(_, n)| n).collect()
}

/// A small seeded generator (SplitMix64): the same values on every run.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// 0 … n − 1.
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }

    pub fn pick<T: Copy>(&mut self, all: &[T]) -> T {
        all[self.below(all.len())]
    }

    pub fn coin(&mut self) -> bool {
        self.next_u64() & 1 == 1
    }

    pub fn rgb(&mut self) -> Rgb {
        Rgb(self.next_u64() as u32 & 0xFF_FFFF)
    }

    pub fn some_rgb(&mut self) -> Option<Rgb> {
        self.coin().then(|| self.rgb())
    }
}

/// A random valid look: every field drawn from its whole range (and
/// `None` for the optional ones).
pub fn random_look(r: &mut Rng) -> RiderLook {
    let small = |r: &mut Rng, n: usize| r.below(n) as u8;
    let (lo, hi) = HEIGHT_RANGE_CM;
    RiderLook {
        frame: r.rgb(),
        jersey: r.rgb(),
        helmet: r.rgb(),
        pattern: r.pick(&KitPattern::ALL),
        character: Character {
            height_cm: lo + r.below(usize::from(hi - lo) + 1) as u16,
            base: r.pick(&BaseBody::ALL),
            shape: r.pick(&BodyShape::ALL),
            age: r.pick(&Age::ALL),
            skin: small(r, SKIN_TONES.len()),
            face: small(r, FACES.len()),
            hair: small(r, HAIR_STYLES.len()),
            hair_colour: r.rgb(),
            greying: r.coin(),
            moustache: small(r, MOUSTACHES.len()),
            beard: small(r, BEARDS.len()),
            facial_hair_colour: r.some_rgb(),
            glasses: small(r, GLASSES.len()),
            eyes: small(r, EYE_COLOURS.len()),
            hairline: r.coin().then(|| r.pick(&Hairline::ALL)),
            lens: r.some_rgb(),
            glasses_frame: r.some_rgb(),
            face_slider: small(r, usize::from(ocw_core::character::FACE_SLIDER_MALE) + 1),
            lip_makeup: small(r, ocw_core::character::LIP_MAKEUP.len() + 1),
            eyeliner: small(r, ocw_core::character::EYELINERS.len() + 1),
            fringe: r.coin(),
            hair_tie: small(r, ocw_core::character::HAIR_TIES.len()),
        },
        design: KitDesign {
            second: r.some_rgb(),
            third: r.some_rgb(),
            number: if r.coin() { 0 } else { 1 + r.below(999) as u16 },
            helmet_pattern: r.coin(),
            shorts: r.some_rgb(),
            socks: r.some_rgb(),
            shoes: r.some_rgb(),
            gloves: r.some_rgb(),
            helmet_finish: r.pick(&Finish::ALL),
            shoe_finish: r.pick(&Finish::ALL),
            cut: r.pick(&ocw_core::KitCut::ALL),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_schema_lists_the_messages_fields() {
        let u = fields("RiderUpdate");
        assert_eq!(u.first().map(String::as_str), Some("rider_id"));
        assert!(u.iter().any(|f| f == "restarts"), "{u:?}");
        let l = fields("RiderLook");
        assert!(l.iter().any(|f| f == "hairline"), "{l:?}");
        // The reserved number 27 is no field.
        assert_eq!(l.len(), 42, "{l:?}");
        assert!(fields("NoSuchMessage").is_empty());
    }

    #[test]
    fn the_generator_is_seeded() {
        let a = random_look(&mut Rng::new(7));
        assert_eq!(a, random_look(&mut Rng::new(7)));
        assert_ne!(a, random_look(&mut Rng::new(8)));
    }
}
