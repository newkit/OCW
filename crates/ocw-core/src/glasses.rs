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

/// The kit slot of the glasses' lens (catalogue, garage): the fixed,
/// free lenses of [`LENSES`] or the self-tinting one.
pub const LENS_SLOT: &str = "lens";

/// The free base item of the lens slot: the fixed lens the rider chose.
pub const LENS_BASE_PART: &str = "lens.fixed.base";

/// The self-tinting lens (spec 14 Phase 4, 4C *Self-tinting lens*): bought
/// once, fits every pair, the free ones too.
pub const SELF_TINTING_PART: &str = "lens.self-tinting.mid";

/// Its model variant: no node of its own, it changes the lens' tint
/// ([`tint`]).
pub const SELF_TINTING_MODEL: &str = "lens-self-tinting";

/// The fixed lens an app that does not know the self-tinting one draws,
/// and everyone when the server refused it: the grey smoke, which the
/// self-tinting lens has in the sun.
pub const SELF_TINTING_FIXED: Rgb = LENSES[1].1;

/// Whether worn part ids hold the self-tinting lens.
pub fn self_tinting<S: AsRef<str>>(parts: &[S]) -> bool {
    parts.iter().any(|p| p.as_ref() == SELF_TINTING_PART)
}

/// How long the self-tinting lens takes to darken and to clear (s, to nine
/// tenths of the way). Real ones take about half a minute and a few
/// minutes; a tunnel of the game is ridden through in seconds, so both are
/// shortened, clearing still the slower.
pub const DARKEN_S: f32 = 10.0;
pub const CLEAR_S: f32 = 25.0;

/// How dark the self-tinting lens gets in this light (0 clear … 1 dark):
/// `sun_elevation_deg` the sun's height, `cloud_stops` the clouds' change
/// of the light on the ground (stops, 0 in a clear sky, about −2 under a
/// closed deck; `ocw_weather::light::CloudLight::stops`), `daylight` the
/// share of the daylight at the rider (0 deep in a tunnel).
pub fn tint_target(sun_elevation_deg: f32, cloud_stops: f32, daylight: f32) -> f32 {
    let step = |a: f32, b: f32, x: f32| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // The sky's brightness: nothing at dusk, full from a sun 25° up.
    let clear = step(-3.0, 25.0, sun_elevation_deg);
    let light = clear * cloud_stops.min(0.0).exp2() * daylight.clamp(0.0, 1.0);
    // Clear up to a tenth of full daylight, all dark from three quarters.
    step(0.1, 0.75, light)
}

/// The tint after `dt` seconds on the way from `now` to `target`: quick at
/// first, darkening faster than clearing ([`DARKEN_S`], [`CLEAR_S`]).
pub fn tint_after(now: f32, target: f32, dt: f32) -> f32 {
    let whole = if target > now { DARKEN_S } else { CLEAR_S };
    // Nine tenths of the way after `whole`.
    let left = 0.1f32.powf(dt.max(0.0) / whole);
    let next = target + (now - target) * left;
    if (next - target).abs() < 0.002 {
        target
    } else {
        next
    }
}

/// The self-tinting lens at `tint` (0 clear … 1 dark): its colour (sRGB
/// bytes) and how much it covers what is behind it.
pub fn tint(tint: f32) -> (Rgb, f32) {
    let t = tint.clamp(0.0, 1.0);
    let [r, g, b] = SELF_TINTING_CLEAR.channels();
    let [r1, g1, b1] = SELF_TINTING_FIXED.channels();
    let mix = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u32;
    let c = Rgb((mix(r, r1) << 16) | (mix(g, g1) << 8) | mix(b, b1));
    (c, CLEAR_COVER + (DARK_COVER - CLEAR_COVER) * t)
}

/// The self-tinting lens' own colour when clear: a grey, so that it takes a
/// little light away instead of laying a white veil over dark skin.
pub const SELF_TINTING_CLEAR: Rgb = Rgb(0x70767A);

/// How much of what is behind it the self-tinting lens covers, clear and
/// dark.
pub const CLEAR_COVER: f32 = 0.12;
pub const DARK_COVER: f32 = 0.96;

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
/// choice, in the pair's lens – with the self-tinting lens in the fixed
/// smoke ([`SELF_TINTING_FIXED`]). An app that knows the pair draws it (from
/// the parts); an older one, or everyone when the server refused a pair
/// the rider does not own, draws sensible free glasses.
pub fn sent<S: AsRef<str>>(mut c: crate::Character, parts: &[S]) -> crate::Character {
    if let Some(p) = Pair::worn(parts) {
        c.glasses = p.free;
        c.lens = Some(c.lens.unwrap_or(p.lens));
    }
    if self_tinting(parts) {
        c.lens = Some(SELF_TINTING_FIXED);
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

    /// The self-tinting lens (4C) for an app that does not know it: the
    /// fixed smoke, on every pair, whatever lens was chosen before.
    #[test]
    fn the_sent_look_has_a_fixed_smoke_for_the_self_tinting_lens() {
        assert!(lens_name(SELF_TINTING_FIXED).is_some());
        assert_eq!(Pair::of_part(SELF_TINTING_PART), None);
        let own = Character {
            glasses: 2,
            lens: Some(LENSES[4].1),
            ..Default::default()
        };
        let s = sent(own, &[SELF_TINTING_PART]);
        assert_eq!((s.glasses, s.lens), (2, Some(SELF_TINTING_FIXED)));
        let s = sent(own, &["glasses.shield-full.top", SELF_TINTING_PART]);
        assert_eq!((s.glasses, s.lens), (1, Some(SELF_TINTING_FIXED)));
        assert!(!self_tinting(&[LENS_BASE_PART, "glasses.retro.mid"]));
    }

    /// The tint follows the light (4C *Self-tinting lens*): clear at night,
    /// at dusk and in a tunnel, light under heavy cloud, dark at noon.
    #[test]
    fn the_tint_follows_the_light() {
        assert_eq!(tint_target(60.0, 0.0, 1.0), 1.0, "noon");
        assert_eq!(tint_target(25.0, 0.0, 1.0), 1.0, "a winter noon");
        for elevation in [-60.0, -10.0, -3.0, 2.0] {
            assert_eq!(tint_target(elevation, 0.0, 1.0), 0.0, "{elevation}");
        }
        assert_eq!(tint_target(60.0, 0.0, 0.0), 0.0, "a tunnel");
        let overcast = tint_target(60.0, -2.0, 1.0);
        assert!((0.05..0.3).contains(&overcast), "overcast: {overcast}");
        assert!(tint_target(60.0, -3.5, 1.0) < 0.02, "a thunderstorm");
        // More light is never a lighter lens.
        let mut last = 0.0;
        for e in -10..60 {
            let t = tint_target(e as f32, -0.5, 1.0);
            assert!(t >= last, "{e}");
            last = t;
        }
        // Brighter stops than the clear sky's change nothing.
        assert_eq!(tint_target(10.0, 0.4, 1.0), tint_target(10.0, 0.0, 1.0));
    }

    /// It changes slowly: nine tenths after ten seconds in the sun, after
    /// 25 in the dark, the same at every frame rate, and it arrives.
    #[test]
    fn the_tint_changes_slowly() {
        let run = |from: f32, to: f32, seconds: f32, fps: f32| {
            (0..(seconds * fps).round() as usize).fold(from, |t, _| tint_after(t, to, 1.0 / fps))
        };
        for fps in [20.0, 60.0, 144.0] {
            let dark = run(0.0, 1.0, DARKEN_S, fps);
            assert!((dark - 0.9).abs() < 0.01, "{fps}: {dark}");
            let clear = run(1.0, 0.0, CLEAR_S, fps);
            assert!((clear - 0.1).abs() < 0.01, "{fps}: {clear}");
        }
        let second = tint_after(0.0, 1.0, 1.0);
        assert!((0.1..0.3).contains(&second), "no jump: {second}");
        assert!(1.0 - tint_after(1.0, 0.0, 1.0) < second, "slower to clear");
        assert_eq!(run(1.0, 0.0, 120.0, 60.0), 0.0);
        assert_eq!(run(0.0, 1.0, 60.0, 60.0), 1.0);
        assert!((tint_after(0.4, 1.0, 0.0) - 0.4).abs() < 1e-6);
    }

    /// From a nearly clear glass to the dark smoke, darker all the way.
    #[test]
    fn the_tint_goes_from_clear_to_smoke() {
        assert_eq!(tint(0.0), (SELF_TINTING_CLEAR, CLEAR_COVER));
        assert_eq!(tint(1.0).0, SELF_TINTING_FIXED);
        assert!((tint(1.0).1 - DARK_COVER).abs() < 1e-6);
        assert_eq!(tint(-1.0), tint(0.0));
        let sum = |t: f32| {
            tint(t)
                .0
                .channels()
                .iter()
                .map(|c| u32::from(*c))
                .sum::<u32>()
        };
        for k in 0..20 {
            let (a, b) = (k as f32 / 20.0, (k + 1) as f32 / 20.0);
            assert!(sum(a) > sum(b) && tint(a).1 < tint(b).1, "{a}");
        }
    }
}
