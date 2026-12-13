//! Seeded looks of the riders the game makes itself (spec 14 Phase 4,
//! 4S F5 *Women in the world*): the bots, the cyclists in road traffic,
//! the kiosk show riders and the photographers. Pure and wasm: the
//! server, the desktop, the browser and `ocw-bot` call the same code, so
//! they agree on every look.
//!
//! **Exactly half of each group is female.** A group's members are
//! numbered 0, 1, 2, …; members 2k and 2k + 1 form a pair, and the
//! group's seed decides which of the two is the woman. So the first n
//! members of a group always hold n / 2 women (n even) – with an odd n
//! the extra one is a woman or a man by the seed of its pair, which
//! alternates between pairs and groups.
//!
//! A female look has body B, B-athletic or B-curvy (now and then C), the
//! face slider on the female side, a fitting hair style from the 4S F4
//! list (now and then a fringe, a coloured hair tie), make-up by chance
//! and the women's cut. A male look keeps the variety it had: body A or
//! C, the male face, any short or long style, facial hair now and then.
//! Every look is seeded – the same member always looks the same – and
//! nothing stores a sex or gender: it is only the look (4N). Looks never
//! change the physics (spec 2.5): only [`crate::Character`] and the kit's
//! cut are set here, never a profile.

use crate::RiderLook;
use crate::character::{
    self as ch, Age, BaseBody, BodyShape, Character, EYELINERS, FACE_SLIDER_MALE, HAIR_COLOURS,
    HAIR_TIES, LIP_MAKEUP, SKIN_TONES,
};
use crate::kit::KitCut;

/// The groups of riders the game makes (each balanced on its own).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Group {
    /// The game server's bots (`Bot 1`, …; also `ocw-bot`'s riders and
    /// the kiosk's field).
    Bots,
    /// Cyclists in road traffic (spec 14 Phase 18).
    Traffic,
    /// The kiosk show riders (one per kiosk).
    Show,
    /// The photographers of a ride (the n-th photo's photographer).
    Photographers,
}

impl Group {
    pub const ALL: [Group; 4] = [Self::Bots, Self::Traffic, Self::Show, Self::Photographers];

    /// The group's own seed (a ride's photographers take the ride's seed
    /// instead, [`female_in`]).
    pub fn seed(self) -> u64 {
        match self {
            Self::Bots => 0xB075_5EED_0000_0003,
            Self::Traffic => 0x7AFF_1C5E_ED00_0002,
            Self::Show => 0x5800_5EED_0000_0003,
            Self::Photographers => 0xF070_5EED_0000_0004,
        }
    }
}

/// splitmix64's finaliser: a well-mixed 64-bit value of `x`.
pub fn mix(x: u64) -> u64 {
    let mut z = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Whether member `index` of the group with seed `group_seed` is
/// female: of each pair (2k, 2k + 1) exactly one, the pair's seed says
/// which.
pub fn female_in(group_seed: u64, index: u32) -> bool {
    let pair = u64::from(index / 2);
    let first = mix(group_seed ^ pair.wrapping_mul(0xA24B_AED4_963E_E407)) & 1 == 0;
    index.is_multiple_of(2) == first
}

/// Whether member `index` of `group` is female ([`female_in`]).
pub fn female(group: Group, index: u32) -> bool {
    female_in(group.seed(), index)
}

/// How many of the first `n` members of the group with `group_seed` are
/// female (always n / 2, rounded down or up).
pub fn females_among(group_seed: u64, n: u32) -> u32 {
    (0..n).filter(|&i| female_in(group_seed, i)).count() as u32
}

/// The hair styles that fit a female look (4S F4's list: ponytails,
/// braids, buns, the long styles, the bob and the pixie).
pub const FEMALE_HAIR: [u8; 18] = [
    3,  // Ponytail
    4,  // Bun
    2,  // Long
    12, // Pixie
    13, // Mid-length
    14, // Long curly
    15, // Low ponytail
    16, // Single braid
    17, // Two braids
    18, // Low bun
    21, // French braid
    22, // Boxer braids
    23, // Messy bun
    24, // Braided bun
    25, // Half-up
    26, // Bob
    27, // Long bob
    28, // Long wavy
];

/// The hair styles of the male looks (the short ones, now and then a
/// longer one, as the bots and photographers wore before).
pub const MALE_HAIR: [u8; 14] = [
    0,  // Short
    1,  // Buzz cut
    5,  // Bald
    6,  // Shaved
    7,  // Crew cut
    8,  // Short textured
    9,  // Side part
    10, // Short curly
    11, // Afro
    13, // Mid-length
    19, // Locs tied back
    20, // Cornrows
    2,  // Long
    3,  // Ponytail
];

/// The feminine bodies a female look takes (C now and then: 4S F5 "body
/// B (or C)").
const FEMALE_BODIES: [BaseBody; 7] = [
    BaseBody::B,
    BaseBody::B,
    BaseBody::BAthletic,
    BaseBody::BAthletic,
    BaseBody::BCurvy,
    BaseBody::BCurvy,
    BaseBody::C,
];

/// The face shapes of a female look (the softer ones more often).
const FEMALE_FACES: [u8; 9] = [5, 6, 1, 0, 3, 5, 6, 1, 4];

/// The body shapes of the generated riders (riders are mostly fit: the
/// extremes are rare).
const SHAPES: [BodyShape; 10] = [
    BodyShape::Skinny,
    BodyShape::Slim,
    BodyShape::Slim,
    BodyShape::Slim,
    BodyShape::Normal,
    BodyShape::Normal,
    BodyShape::Normal,
    BodyShape::Normal,
    BodyShape::Ample,
    BodyShape::Fat,
];

/// A small seeded generator (splitmix64).
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn of<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len())]
    }
}

/// The character of `seed`, female or not: a varied, valid character
/// (height, body, shape, age, skin, face, hair, facial hair or make-up,
/// glasses, eyes). The same arguments give the same character.
pub fn person(seed: u64, female: bool) -> Character {
    let mut d = Dice(mix(seed ^ 0x0C5F_00D5_EED5_0001));
    let mut c = Character {
        age: d.of(&Age::ALL),
        shape: d.of(&SHAPES),
        skin: d.below(SKIN_TONES.len()) as u8,
        hair_colour: d.of(&HAIR_COLOURS),
        eyes: d.below(ch::EYES.len()) as u8,
        glasses: d.below(ch::GLASSES.len()) as u8,
        ..Character::default()
    };
    if female {
        c.height_cm = 155 + d.below(24) as u16;
        c.base = d.of(&FEMALE_BODIES);
        c.face = d.of(&FEMALE_FACES);
        c.face_slider = d.below(4) as u8;
        c.hair = d.of(&FEMALE_HAIR);
        c.fringe = d.one_in(4);
        c.hair_tie = if d.one_in(3) {
            1 + d.below(HAIR_TIES.len() - 1) as u8
        } else {
            0
        };
        // Make-up by chance: a lip colour, eyeliner, both or neither.
        if d.one_in(3) {
            c.lip_makeup = 1 + d.below(LIP_MAKEUP.len()) as u8;
        }
        if d.one_in(3) {
            c.eyeliner = 1 + d.below(EYELINERS.len()) as u8;
        }
    } else {
        c.height_cm = 166 + d.below(26) as u16;
        c.base = if d.one_in(4) {
            BaseBody::C
        } else {
            BaseBody::A
        };
        c.face = d.below(ch::FACES.len()) as u8;
        c.face_slider = FACE_SLIDER_MALE - (d.below(3) as u8).min(1);
        c.hair = d.of(&MALE_HAIR);
        // Facial hair now and then (4N N6).
        match d.below(6) {
            0 => c.moustache = 1 + d.below(ch::MOUSTACHES.len() - 1) as u8,
            1 => c.beard = 1 + d.below(ch::BEARDS.len() - 1) as u8,
            _ => {}
        }
    }
    c.validated()
}

/// Whether a look reads as female: the face on the female half of the
/// slider (what [`person`] gives every female look and no male one).
pub fn reads_female(c: &Character) -> bool {
    c.validated().face_slider < FACE_SLIDER_MALE / 2
}

/// The character of member `index` of the group with `group_seed`
/// ([`female_in`] decides, [`person`] draws it).
pub fn member_in(group_seed: u64, index: u32) -> Character {
    let female = female_in(group_seed, index);
    person(group_seed ^ mix(u64::from(index) + 1), female)
}

/// The character of member `index` of `group`.
pub fn member(group: Group, index: u32) -> Character {
    member_in(group.seed(), index)
}

/// A look seed that carries the female choice in its lowest bit (the
/// photographers: their seed travels to the other riders, who draw the
/// same person from it).
pub fn photographer_seed(seed: u64, female: bool) -> u64 {
    (seed & !1) | u64::from(female)
}

/// Whether a look seed made by [`photographer_seed`] is a female one.
pub fn seed_female(seed: u64) -> bool {
    seed & 1 == 1
}

/// `look` with `c` as its character and the fitting cut: the women's
/// cut on a female look (also on body C), the automatic one otherwise.
pub fn wear(mut look: RiderLook, c: Character) -> RiderLook {
    look.design.cut = if reads_female(&c) {
        KitCut::Women
    } else {
        KitCut::Auto
    };
    look.character = c;
    look
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exactly_half_of_every_group_for_even_and_odd_sizes() {
        for g in Group::ALL {
            for n in 0..=101u32 {
                let f = females_among(g.seed(), n);
                assert!(f == n / 2 || f == n.div_ceil(2), "{g:?} {n}: {f}");
                if n.is_multiple_of(2) {
                    assert_eq!(f, n / 2, "{g:?} {n}");
                }
            }
        }
        // Over many group seeds (a ride's photographers).
        let mut extra_female = 0;
        for s in 0..2_000u64 {
            let seed = mix(s);
            for n in [1u32, 2, 3, 7, 10, 11, 50] {
                let f = females_among(seed, n);
                assert!(f == n / 2 || f == n.div_ceil(2), "{seed} {n}");
            }
            extra_female += (females_among(seed, 9) == 5) as u32;
        }
        // With an odd number the extra one alternates by seed.
        assert!((800..1_200).contains(&extra_female), "{extra_female}");
    }

    #[test]
    fn the_extra_one_alternates_between_pairs() {
        let firsts: Vec<bool> = (0..40).map(|k| female(Group::Bots, 2 * k)).collect();
        assert!(firsts.iter().any(|&f| f) && firsts.iter().any(|&f| !f));
    }

    #[test]
    fn looks_are_stable_per_seed_and_vary() {
        for g in Group::ALL {
            for i in 0..50 {
                assert_eq!(member(g, i), member(g, i));
                assert_eq!(reads_female(&member(g, i)), female(g, i), "{g:?} {i}");
            }
        }
        let cs: Vec<Character> = (0..40).map(|i| member(Group::Bots, i)).collect();
        let set = |f: fn(&Character) -> u32| {
            cs.iter()
                .map(f)
                .collect::<std::collections::BTreeSet<_>>()
                .len()
        };
        assert!(set(|c| c.base as u32) >= 4);
        assert!(set(|c| u32::from(c.hair)) >= 10);
        assert!(set(|c| u32::from(c.face)) >= 5);
        assert!(set(|c| u32::from(c.height_cm)) >= 15);
        assert!(set(|c| u32::from(c.skin)) >= 8);
    }

    #[test]
    fn female_and_male_looks_follow_the_rules() {
        for s in 0..2_000u64 {
            let f = person(s, true);
            assert_eq!(f, f.validated());
            assert!(f.base.is_feminine() || f.base == BaseBody::C, "{s}");
            assert!(f.face_slider <= 3 && FEMALE_HAIR.contains(&f.hair));
            assert_eq!((f.moustache, f.beard), (0, 0));
            let m = person(s, false);
            assert_eq!(m, m.validated());
            assert!(matches!(m.base, BaseBody::A | BaseBody::C), "{s}");
            assert!(m.face_slider >= FACE_SLIDER_MALE - 1 && MALE_HAIR.contains(&m.hair));
            assert_eq!((m.lip_makeup, m.eyeliner, m.fringe), (0, 0, false));
        }
        // Make-up by chance: some with, some without.
        let made_up = (0..300).filter(|&s| person(s, true).lip_makeup > 0).count();
        assert!((50..170).contains(&made_up), "{made_up}");
        let worn = wear(RiderLook::default(), person(3, true));
        assert_eq!(worn.design.cut, KitCut::Women);
        let worn = wear(RiderLook::default(), person(3, false));
        assert_eq!(worn.design.cut, KitCut::Auto);
    }
}
