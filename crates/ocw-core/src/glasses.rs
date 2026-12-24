//! The glasses that cost hearts (spec 14 Phase 4, 4C *Cycling glasses*):
//! seven own, unbranded pairs beside the three free choices of
//! [`crate::character::GLASSES`]. Each pair is an item of the kit slot
//! `glasses` in the parts catalogue (`glasses.<kind>.<tier>`, bought and
//! owned like a helmet); this table is what the model, the renderer, the
//! dressing room and the client share about them: the name, the lens and
//! the frame colour it comes with, and the free glasses an app that does
//! not know the pair draws instead. Looks only, never physics.

use crate::Rgb;
use crate::character::LENSES;

/// The kit slot of the glasses (catalogue, garage).
pub const SLOT: &str = "glasses";

/// The free base item of the slot: the character's own free choice.
pub const BASE_PART: &str = "glasses.free.base";

/// A pair of glasses that costs hearts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pair {
    /// "shield-full": the kind in its catalogue id, its model
    /// (`glasses-shield-full`) and its node (`glasses_shield_full`).
    pub kind: &'static str,
    /// The generic name, as in the catalogue.
    pub name: &'static str,
    /// The node of the rider model.
    pub node: &'static str,
    /// The model variant (`ocw_assets::rider::VARIANTS`).
    pub model: &'static str,
    /// The lens it comes with (`Character::lens` `None`).
    pub lens: Rgb,
    /// The frame it comes with (`Character::glasses_frame` `None`).
    pub frame: Rgb,
    /// The free glasses (index into [`crate::character::GLASSES`]) an app
    /// that does not know the pair draws, with [`Pair::free_lens`].
    pub free: u8,
}

const fn pair(
    kind: &'static str,
    name: &'static str,
    node: &'static str,
    model: &'static str,
    lens: Rgb,
    frame: u32,
    free: u8,
) -> Pair {
    Pair {
        kind,
        name,
        node,
        model,
        lens,
        frame: Rgb(frame),
        free,
    }
}

/// The pairs, in the catalogue's order.
pub const PAIRS: [Pair; 7] = [
    pair(
        "budget",
        "Entry-level shield glasses",
        "glasses_budget",
        "glasses-budget",
        LENSES[1].1,
        0x1B1D21,
        1,
    ),
    pair(
        "retro",
        "Retro square shield glasses",
        "glasses_retro",
        "glasses-retro",
        LENSES[7].1,
        0xE9E6DC,
        1,
    ),
    pair(
        "casual",
        "Casual sunglasses",
        "glasses_casual",
        "glasses-casual",
        LENSES[2].1,
        0x4A2E1C,
        2,
    ),
    pair(
        "shield-half",
        "Half-frame shield glasses",
        "glasses_shield_half",
        "glasses-shield-half",
        LENSES[5].1,
        0x1B1D21,
        1,
    ),
    pair(
        "twin-half",
        "Twin-lens sport glasses",
        "glasses_twin_half",
        "glasses-twin-half",
        LENSES[6].1,
        0x1B1D21,
        1,
    ),
    pair(
        "shield-rimless",
        "Rimless shield glasses",
        "glasses_shield_rimless",
        "glasses-shield-rimless",
        LENSES[4].1,
        0xE4E7EA,
        1,
    ),
    pair(
        "shield-full",
        "Full-frame shield glasses",
        "glasses_shield_full",
        "glasses-shield-full",
        LENSES[8].1,
        0xF2F3F0,
        1,
    ),
];

impl Pair {
    /// The pair of catalogue item `id` ("glasses.retro.mid"); `None` for
    /// the free base item and every other part.
    pub fn of_part(id: &str) -> Option<&'static Pair> {
        let mut it = id.split('.');
        if it.next() != Some(SLOT) {
            return None;
        }
        let kind = it.next()?;
        PAIRS.iter().find(|p| p.kind == kind)
    }

    /// The first pair among worn part ids.
    pub fn worn<S: AsRef<str>>(parts: &[S]) -> Option<&'static Pair> {
        parts.iter().find_map(|p| Self::of_part(p.as_ref()))
    }

    /// The pair of the rider model's node `name`.
    pub fn of_node(name: &str) -> Option<&'static Pair> {
        PAIRS.iter().find(|p| p.node == name)
    }

    /// The pair of model variant `id`.
    pub fn of_model(id: &str) -> Option<&'static Pair> {
        PAIRS.iter().find(|p| p.model == id)
    }
}

/// The look as it is sent for a rider wearing `parts`: with a pair that
/// costs hearts, the free glasses closest to it take the character's
/// choice, in the pair's lens. An app that knows the pair draws it (from
/// the parts); an older one, or everyone when the server refused a pair
/// the rider does not own, draws sensible free glasses.
pub fn sent<S: AsRef<str>>(mut c: crate::Character, parts: &[S]) -> crate::Character {
    if let Some(p) = Pair::worn(parts) {
        c.glasses = p.free;
        c.lens = Some(c.lens.unwrap_or(p.lens));
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Character;
    use crate::character::{GLASSES, lens_name};

    #[test]
    fn the_pairs_are_found_by_part_node_and_model() {
        for p in &PAIRS {
            assert_eq!(p.node, format!("glasses_{}", p.kind.replace('-', "_")));
            assert_eq!(p.model, format!("glasses-{}", p.kind));
            assert_eq!(Pair::of_part(&format!("glasses.{}.mid", p.kind)), Some(p));
            assert_eq!(Pair::of_node(p.node), Some(p));
            assert_eq!(Pair::of_model(p.model), Some(p));
            assert!(
                lens_name(p.lens).is_some(),
                "{}: a lens of the list",
                p.kind
            );
            assert!(p.free > 0 && (p.free as usize) < GLASSES.len());
            assert_eq!(PAIRS.iter().filter(|q| q.name == p.name).count(), 1);
        }
        assert_eq!(Pair::of_part(BASE_PART), None);
        assert_eq!(Pair::of_part("helmet.retro.mid"), None);
        assert_eq!(Pair::of_node("glasses_sport"), None);
    }

    /// An older app draws the free glasses closest to the pair, in the
    /// lens it is worn with; without a pair the choice is sent as it is.
    #[test]
    fn the_sent_look_has_free_glasses_for_older_apps() {
        let none = Character {
            glasses: 0,
            ..Default::default()
        };
        assert_eq!(sent(none, &["helmet.light.top"]), none);
        assert_eq!(sent::<&str>(none, &[]), none);
        let s = sent(none, &["helmet.light.top", "glasses.casual.mid"]);
        assert_eq!((s.glasses, s.lens), (2, Some(LENSES[2].1)));
        let own = Character {
            lens: Some(LENSES[5].1),
            ..none
        };
        let s = sent(own, &["glasses.shield-full.top"]);
        assert_eq!((s.glasses, s.lens), (1, Some(LENSES[5].1)));
    }
}
