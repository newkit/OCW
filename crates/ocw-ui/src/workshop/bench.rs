//! New bikes (spec 14 Phase 4, 4D), pure: the **framesets** of a bike type
//! by tier – a bought frameset comes with the base parts (entry tier) and
//! hangs on a new hook, to be built up on the stand – and the **complete
//! builds** (the frameset with the mid-tier groupset and wheels in one
//! purchase, at the sum of the prices, no discount). They are chosen on the
//! page *My bikes* ([`super::order`]).

use ocw_assets::parts::{Catalogue, Part, Slot, Tier};
use ocw_core::BikeType;

/// The parts of a complete build: the groupset and the wheels of the mid
/// tier (or the tier nearest to it the shop has: upper, top, entry).
pub const BUILD_SLOTS: [Slot; 2] = [Slot::Groupset, Slot::Wheels];

/// The tiers a complete build takes its parts from, in order.
const BUILD_TIERS: [Tier; 4] = [Tier::Mid, Tier::Upper, Tier::Top, Tier::Entry];

/// The framesets of `bike` for sale, by tier, cheapest first.
pub fn framesets(cat: &Catalogue, bike: BikeType) -> Vec<&Part> {
    let mut v: Vec<&Part> = cat
        .parts
        .iter()
        .filter(|p| p.slot == Slot::Frame && p.hearts > 0)
        .filter(|p| p.profile.is_some_and(|q| q.bike() == bike))
        .collect();
    v.sort_by_key(|p| (p.tier, p.hearts));
    v
}

/// The parts of `frame`'s complete build ([`BUILD_SLOTS`] at the mid tier
/// or the nearest; a slot the shop has nothing for is left out).
pub fn complete_build<'c>(cat: &'c Catalogue, frame: &Part) -> Vec<&'c Part> {
    let Some(profile) = frame.profile else {
        return Vec::new();
    };
    let bike = profile.bike();
    BUILD_SLOTS
        .iter()
        .filter_map(|slot| {
            let options: Vec<&Part> = cat
                .for_slot(*slot, bike)
                .into_iter()
                .filter(|p| p.hearts > 0 && !cat.is_included(&p.id))
                .collect();
            BUILD_TIERS.iter().find_map(|t| {
                options
                    .iter()
                    .filter(|p| p.tier == *t)
                    .min_by_key(|p| p.hearts)
                    .copied()
            })
        })
        .collect()
}

/// The price of a frameset with parts (no discount).
pub fn price(frame: &Part, parts: &[&Part]) -> i64 {
    i64::from(frame.hearts) + parts.iter().map(|p| i64::from(p.hearts)).sum::<i64>()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn cat() -> &'static Catalogue {
        ocw_assets::shipped::catalogue()
    }

    /// The framesets of a bike type, cheapest first within their tier.
    #[test]
    fn framesets_by_type_and_tier() {
        // The folding bike (2.5.1) has only its starter frame.
        assert!(framesets(cat(), BikeType::Folding).is_empty());
        for t in BikeType::ALL
            .into_iter()
            .filter(|t| *t != BikeType::Folding)
        {
            let frames = framesets(cat(), t);
            assert!(!frames.is_empty(), "{t:?}");
            assert!(
                frames
                    .iter()
                    .all(|f| f.hearts > 0 && f.profile.unwrap().bike() == t)
            );
            assert!(frames.is_sorted_by_key(|f| (f.tier, f.hearts)));
            assert!(frames.iter().any(|f| !complete_build(cat(), f).is_empty()));
        }
        // Road: the alloy, carbon, climbing and aero framesets, and the
        // "newk it" frameset (spec 14 Phase 15, 15Q).
        assert_eq!(framesets(cat(), BikeType::Road).len(), 5);
    }

    /// A complete build takes the mid-tier groupset and wheels (the
    /// nearest tier the shop has), all fitting, none a groupset's own part.
    #[test]
    fn complete_builds_take_the_mid_tier_groupset_and_wheels() {
        let road = cat().get("frame.road.upper").unwrap();
        let ids: Vec<&str> = complete_build(cat(), road)
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["groupset.road-mech.mid", "wheels.road-alloy.mid"]);
        assert_eq!(
            price(road, &complete_build(cat(), road)),
            2_839 + 1_441 + 600
        );
        // Gravel has no mid wheels: the upper ones.
        let gravel = cat().get("frame.gravel.upper").unwrap();
        let ids: Vec<&str> = complete_build(cat(), gravel)
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["groupset.gravel.mid", "wheels.gravel.carbon"]);
        for t in BikeType::ALL {
            for f in framesets(cat(), t) {
                for p in complete_build(cat(), f) {
                    assert!(
                        p.fits(t) && p.hearts > 0 && !cat().is_included(&p.id),
                        "{}",
                        p.id
                    );
                }
            }
        }
    }
}
