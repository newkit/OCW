//! Seeded varied looks (the golden images, screenshots): a rider document
//! as an app writes it, so the look hash is the service's.

use ocw_client::riders::Rider;
use ocw_core::character::{self as ch, Age, HAIR_COLOURS, SKIN_TONES};
use ocw_core::{BaseBody, BodyShape, KitDesign, KitPattern, Rgb, RiderLook};

/// Jersey colours and second colours to pick from.
const JERSEYS: [u32; 10] = [
    0xC0392B, 0x1F6FB2, 0x2E8B57, 0xF2C230, 0x5A3F6E, 0xFF1472, 0x1E1E22, 0xE67E22, 0x16A085,
    0xECF0F1,
];
const SECONDS: [u32; 6] = [0xFFFFFF, 0x111111, 0xF1C40F, 0x2C3E50, 0xE74C3C, 0x3498DB];

/// A small seeded generator (splitmix64): the same seed, the same look on
/// every machine.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The rider of `seed` (a made-up name) and the worn kit's variants.
pub fn rider(seed: u64) -> (Rider, Vec<String>) {
    const NAMES: [&str; 6] = [
        "Ada Rider",
        "Bea Climber",
        "Cem Sprinter",
        "Dora Descent",
        "Eli Tempo",
        "Fay Cadence",
    ];
    let mut d = Dice(seed);
    let mut look = RiderLook {
        jersey: Rgb(JERSEYS[d.below(JERSEYS.len())]),
        helmet: Rgb(SECONDS[d.below(SECONDS.len())]),
        pattern: KitPattern::ALL[d.below(KitPattern::ALL.len())],
        ..RiderLook::default()
    };
    look.design = KitDesign {
        second: Some(Rgb(SECONDS[d.below(SECONDS.len())])),
        ..KitDesign::default()
    };
    let c = &mut look.character;
    c.height_cm = 152 + d.below(50) as u16;
    c.base = BaseBody::ALL[d.below(BaseBody::ALL.len())];
    c.shape = BodyShape::ALL[d.below(BodyShape::ALL.len())];
    c.age = Age::ALL[d.below(Age::ALL.len())];
    c.skin = d.below(SKIN_TONES.len()) as u8;
    c.hair = d.below(ch::HAIR_STYLES.len()) as u8;
    c.hair_colour = HAIR_COLOURS[d.below(HAIR_COLOURS.len())];
    match d.below(4) {
        0 => c.moustache = 1 + d.below(ch::MOUSTACHES.len() - 1) as u8,
        1 => c.beard = 1 + d.below(ch::BEARDS.len() - 1) as u8,
        _ => {}
    }
    c.glasses = d.below(ch::GLASSES.len()) as u8;
    c.eyes = d.below(ch::EYES.len()) as u8;
    c.face = d.below(ch::FACES.len()) as u8;
    let mut r = Rider {
        name: NAMES[(seed as usize) % NAMES.len()].into(),
        height_cm: Some(f64::from(look.character.height_cm)),
        ..Rider::default()
    };
    r.set_character(look.character);
    r.set_look(look);
    let mut kit = Vec::new();
    if d.below(3) == 0 {
        kit.push("cap-cotton".to_string());
    }
    if d.below(2) == 0 {
        kit.push("jersey-long-sleeve".to_string());
    }
    (r, kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seeds_vary_and_repeat() {
        let (a, ka) = rider(1);
        assert_eq!(rider(1), (a.clone(), ka));
        let looks: Vec<_> = (1..=12).map(|s| rider(s).0.look()).collect();
        let jerseys: std::collections::BTreeSet<u32> = looks.iter().map(|l| l.jersey.0).collect();
        let hair: std::collections::BTreeSet<u8> = looks.iter().map(|l| l.character.hair).collect();
        let heights: std::collections::BTreeSet<u16> =
            looks.iter().map(|l| l.character.height_cm).collect();
        assert!(jerseys.len() >= 4 && hair.len() >= 4 && heights.len() >= 4);
        // The document reads back to the same look (what the worker does
        // with a job).
        let json = serde_json::to_value(&a).unwrap();
        let back: Rider = serde_json::from_value(json).unwrap();
        assert_eq!(back.look(), a.look());
    }
}
