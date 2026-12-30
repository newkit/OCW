//! The part of `world-builder walls-check` for the general rule *nothing
//! obstructs the road* (decided 2026-12-24, spec 4.8.6; I25): the clear
//! profile of every rideable way swept through everything drawn or collided
//! there (`ocw_render::road_rules::clear`), its counts per class, the
//! listed cases and the lint findings. A class that is not in
//! [`CLEAR_OPEN`] fails the package at its first case; those in it are
//! listed with what they wait for (the stages of the rule).

use std::fmt::Write;

use ocw_render::road_rules::clear::{APART, KEYS};
use ocw_render::road_rules::{RuleFinding, RuleReport};
use ocw_world::WorldPackage;
use ocw_worldgen::findings::CLEAR_OPEN;
use ocw_worldgen::lint::{Case, Found, LintReport, Place};

/// Whether a class only gets listed yet, and what it waits for.
fn open(key: &str) -> Option<&'static str> {
    if key == APART {
        // (Two carriageways over each other: the heights' class, listed
        // wherever it is found.)
        return Some("4.8.6 Q2");
    }
    CLEAR_OPEN.iter().find(|(k, _)| *k == key).map(|(_, s)| *s)
}

/// Everything standing in the clear profile of a way of a package.
pub struct Clear(pub RuleReport);

impl Clear {
    fn of(&self, key: &str) -> impl Iterator<Item = &RuleFinding> {
        self.0.findings.iter().filter(move |f| f.key == key)
    }

    /// The places of the classes that are gates.
    pub fn failing(&self) -> usize {
        self.0
            .findings
            .iter()
            .filter(|f| open(f.key).is_none())
            .count()
    }

    /// The counts per class, then the first `list` places of each.
    pub fn text(&self, pkg: &WorldPackage, list: usize) -> String {
        let mut out = String::from("in the roads' clear profile:\n");
        for key in KEYS.iter().copied().chain([APART]) {
            let (n, a) = self
                .of(key)
                .fold((0, 0.0), |(n, a), f| (n + 1, a + f64::from(f.value)));
            let state = open(key).map_or("gate".into(), |s| format!("listed: {s}"));
            let _ = writeln!(out, "  {key:<16} {n} place(s), {a:.1} m² ({state})");
        }
        let proj = pkg.projection();
        for f in (KEYS.iter().copied().chain([APART])).flat_map(|k| self.of(k).take(list)) {
            let (lat, lon) = proj.unproject([f.at[0], f.at[2]]);
            let _ = writeln!(
                out,
                "  x {:.1} z {:.1} ({lat:.6},{lon:.6}) tile {},{}: {}: {} – {}",
                f.at[0],
                f.at[2],
                f.tile.x,
                f.tile.z,
                f.key,
                f.note,
                f.other
                    .map_or_else(String::new, |o| crate::walls_cmd::describe(pkg, o)),
            );
        }
        out
    }

    /// The places as lint findings.
    pub fn lint(&self, pkg: &WorldPackage, r: &mut LintReport) {
        let osm = |f: &RuleFinding| {
            let e = f.other?.edge()?;
            Some(pkg.graph.as_deref()?.edges.get(e)?.osm_way)
        };
        r.found.extend(self.0.findings.iter().map(|f| Found {
            key: f.key.into(),
            amount: f64::from(f.value),
            case: Case {
                value: f64::from(f.value),
                at: [f.at[0], f.at[2]],
                osm: osm(f).unwrap_or(0),
                note: f.note.clone(),
            },
            place: Place::Point,
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocw_worldgen::findings::{Gate, classify};

    /// Rocks, plants, ground and water on a road fail a package; what is only
    /// listed is a class of the check with the stage it waits for.
    #[test]
    fn every_class_is_a_gate_or_waits_for_a_stage() {
        for (k, stage) in CLEAR_OPEN {
            assert!(KEYS.contains(k), "{k}");
            assert!(stage.starts_with("4.8."), "{k}: {stage}");
        }
        for k in KEYS {
            let c = classify(k).expect(k);
            assert_eq!(c.invariant, "I25");
            assert_eq!(matches!(c.gate, Gate::Fail), open(k).is_none(), "{k}");
        }
        for k in ["detail", "plant", "terrain", "water"] {
            assert!(open(&format!("clear.{k}")).is_none(), "{k}");
        }
    }

    #[test]
    fn a_find_of_a_gate_fails_and_a_listed_one_does_not() {
        let find = |key| RuleFinding {
            key,
            at: [0.0; 3],
            value: 1.0,
            samples: 16,
            tile: ocw_world::package::TileKey { x: 0, z: 0 },
            who: ocw_render::road_rules::Who::Joint,
            other: None,
            note: String::new(),
        };
        let of = |key| {
            let mut r = RuleReport::default();
            r.findings.push(find(key));
            Clear(r).failing()
        };
        assert_eq!(of("clear.detail"), 1);
        assert_eq!(of("clear.terrain"), 1);
        assert_eq!(of("clear.water"), 1);
        assert_eq!(of("clear.building"), 0);
    }
}
