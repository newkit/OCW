//! What OSM says about a building standing in a road (spec 4.8.13, for the
//! report `world-builder buildings-on-roads`): whether it is a canopy, a
//! raised building or one with a passage, of which kind, and the tags of
//! the buildings and roads concerned. Reports only: no build reads it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::osm::{Tags, par_elements};

/// What makes a building one that can stand over a road.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Raised {
    /// A roof over a fuel station's pumps.
    FuelCanopy,
    /// A roof at a shop or supermarket.
    ShopCanopy,
    /// A roof at a railway or bus stop.
    StopRoof,
    Carport,
    /// Any other `building=roof | canopy`.
    OtherRoof,
    /// The way under it is a passage (`tunnel=building_passage`, `covered`).
    Passage,
    /// `building=bridge`, a covered bridge between houses.
    Bridge,
    /// `layer` over 0.
    Layer,
    /// `min_height` or `building:min_level` over 0.
    MinHeight,
}

impl Raised {
    pub const ALL: [Raised; 9] = [
        Raised::FuelCanopy,
        Raised::ShopCanopy,
        Raised::StopRoof,
        Raised::Carport,
        Raised::OtherRoof,
        Raised::Passage,
        Raised::Bridge,
        Raised::Layer,
        Raised::MinHeight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Raised::FuelCanopy => "canopy: fuel station",
            Raised::ShopCanopy => "canopy: shop",
            Raised::StopRoof => "roof at a stop or station",
            Raised::Carport => "carport",
            Raised::OtherRoof => "other roof",
            Raised::Passage => "building with a passage",
            Raised::Bridge => "building bridge",
            Raised::Layer => "building with layer > 0",
            Raised::MinHeight => "building raised (min_height)",
        }
    }

    /// A roof on posts.
    pub fn is_roof(self) -> bool {
        matches!(
            self,
            Raised::FuelCanopy
                | Raised::ShopCanopy
                | Raised::StopRoof
                | Raised::Carport
                | Raised::OtherRoof
        )
    }

    /// The kind of a building by its own tags; `fuel`, `shop`: a fuel
    /// station round it, a shop's building beside it.
    pub fn of(tags: &Tags, fuel: bool, shop: bool) -> Option<Self> {
        let t = |k: &str| tags.get(k).map(String::as_str);
        let over = |k: &str| {
            t(k).and_then(|v| v.trim().trim_end_matches('m').trim().parse::<f64>().ok())
                .is_some_and(|v| v > 0.0)
        };
        let roof = |k: &str| matches!(t(k), Some("roof" | "canopy" | "carport"));
        if roof("building") || roof("building:part") {
            return Some(if fuel || t("amenity") == Some("fuel") {
                Raised::FuelCanopy
            } else if t("building") == Some("carport") {
                Raised::Carport
            } else if t("public_transport").is_some()
                || t("railway").is_some()
                || t("highway") == Some("bus_stop")
                || t("amenity") == Some("bus_station")
                || t("shelter_type") == Some("public_transport")
            {
                Raised::StopRoof
            } else if shop || t("shop").is_some() {
                Raised::ShopCanopy
            } else {
                Raised::OtherRoof
            });
        }
        if t("building") == Some("bridge")
            || t("man_made") == Some("bridge")
            || t("bridge").is_some_and(|v| v != "no")
        {
            Some(Raised::Bridge)
        } else if over("layer") {
            Some(Raised::Layer)
        } else if over("min_height") || over("building:min_level") {
            Some(Raised::MinHeight)
        } else {
            None
        }
    }
}

/// Whether a way leads through or under something by its tags.
pub fn is_passage(way: &Tags) -> bool {
    way.get("tunnel").is_some_and(|v| v == "building_passage")
        || matches!(
            way.get("covered").map(String::as_str),
            Some("yes" | "arcade" | "colonnade")
        )
}

/// A building under the ground (`location=underground`, `layer` below 0).
pub fn is_underground(tags: &Tags) -> bool {
    tags.get("location").is_some_and(|v| v == "underground")
        || tags
            .get("layer")
            .and_then(|v| v.trim().parse::<f64>().ok())
            .is_some_and(|l| l < 0.0)
}

/// A shop's building by its tags.
fn is_shop(tags: &Tags) -> bool {
    tags.contains_key("shop")
        || matches!(
            tags.get("building").map(String::as_str),
            Some("retail" | "supermarket")
        )
}

/// The full tags of the objects a report asks for, and where fuel stations
/// and shops are.
#[derive(Debug, Default)]
pub struct Facts {
    /// By way id; relations by their negative id.
    pub tags: HashMap<i64, Tags>,
    /// The places (lat, lon) of `amenity=fuel`: points and the corners of
    /// areas.
    pub fuel: Vec<(f64, f64)>,
    /// Buildings that are shops (ids as in `tags`).
    pub shops: HashSet<i64>,
}

enum Got {
    Tags(i64, Tags),
    Fuel((f64, f64)),
    FuelArea(Vec<i64>),
    Shop(i64),
}

impl Facts {
    /// Reads them from extracts; `wanted`: way ids, relations negative.
    pub fn read(paths: &[PathBuf], wanted: &HashSet<i64>) -> Result<Self, String> {
        let mut out = Self::default();
        for path in paths {
            let err = |e| format!("{}: {e}", path.display());
            let object = |id: i64, tags: Tags, got: &mut Vec<Got>| {
                if is_shop(&tags) && tags.contains_key("building") {
                    got.push(Got::Shop(id));
                }
                if wanted.contains(&id) {
                    got.push(Got::Tags(id, tags));
                }
            };
            fn own<'a>(tags: impl Iterator<Item = (&'a str, &'a str)>) -> Tags {
                tags.map(|(k, v)| (k.to_string(), v.to_string())).collect()
            }
            let is_fuel = |(k, v): (&str, &str)| k == "amenity" && v == "fuel";
            let found = par_elements(path, |el, got| match el {
                osmpbf::Element::Node(n) if n.tags().any(is_fuel) => {
                    got.push(Got::Fuel((n.lat(), n.lon())));
                }
                osmpbf::Element::DenseNode(n) if n.tags().any(is_fuel) => {
                    got.push(Got::Fuel((n.lat(), n.lon())));
                }
                osmpbf::Element::Way(w) => {
                    if w.tags().any(is_fuel) {
                        got.push(Got::FuelArea(w.refs().collect()));
                    }
                    object(w.id(), own(w.tags()), got);
                }
                osmpbf::Element::Relation(r) => object(-r.id(), own(r.tags()), got),
                _ => {}
            })
            .map_err(err)?;
            let mut corners: HashSet<i64> = HashSet::new();
            for g in found {
                match g {
                    Got::Tags(id, t) => {
                        out.tags.entry(id).or_insert(t);
                    }
                    Got::Fuel(p) => out.fuel.push(p),
                    Got::FuelArea(l) => corners.extend(l),
                    Got::Shop(id) => {
                        out.shops.insert(id);
                    }
                }
            }
            let more = par_elements(path, |el, got| match el {
                osmpbf::Element::Node(n) if corners.contains(&n.id()) => {
                    got.push((n.lat(), n.lon()));
                }
                osmpbf::Element::DenseNode(n) if corners.contains(&n.id()) => {
                    got.push((n.lat(), n.lon()));
                }
                _ => {}
            })
            .map_err(err)?;
            out.fuel.extend(more);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(l: &[(&str, &str)]) -> Tags {
        l.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect()
    }

    #[test]
    fn canopies_and_raised_buildings_are_told_apart() {
        let of = |l: &[(&str, &str)]| Raised::of(&tags(l), false, false);
        assert_eq!(of(&[("building", "yes")]), None);
        assert_eq!(of(&[("building", "yes"), ("layer", "0")]), None);
        assert_eq!(of(&[("building", "yes"), ("layer", "-1")]), None);
        assert_eq!(
            of(&[("building", "yes"), ("layer", "1")]),
            Some(Raised::Layer)
        );
        assert_eq!(
            of(&[("building", "house"), ("min_height", "4 m")]),
            Some(Raised::MinHeight)
        );
        assert_eq!(of(&[("building", "bridge")]), Some(Raised::Bridge));
        assert_eq!(of(&[("building", "carport")]), Some(Raised::Carport));
        let roof = tags(&[("building", "roof"), ("layer", "1")]);
        assert_eq!(Raised::of(&roof, false, false), Some(Raised::OtherRoof));
        assert_eq!(Raised::of(&roof, true, true), Some(Raised::FuelCanopy));
        assert_eq!(Raised::of(&roof, false, true), Some(Raised::ShopCanopy));
        assert_eq!(
            of(&[("building", "roof"), ("public_transport", "platform")]),
            Some(Raised::StopRoof)
        );
    }

    #[test]
    fn passages_and_the_underground() {
        assert!(is_passage(&tags(&[("tunnel", "building_passage")])));
        assert!(is_passage(&tags(&[("covered", "yes")])));
        assert!(!is_passage(&tags(&[("tunnel", "yes"), ("covered", "no")])));
        assert!(is_underground(&tags(&[("layer", "-1")])));
        assert!(is_underground(&tags(&[("location", "underground")])));
        assert!(!is_underground(&tags(&[("layer", "1")])));
    }
}
