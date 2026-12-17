//! Which OSM ways are rideable by bike, and their road class (spec §4.4).

use ocw_world::graph::{Oneway, RoadClass};

use crate::osm::{OsmData, Way};

/// Road class of a rideable way, or `None` if it is not a road a bike can
/// be on (footpaths without bicycle access, driveways and parking aisles,
/// areas, construction, anything not a road).
///
/// Every road is in the world and rideable (spec 2.2.1, decision
/// 2026-12-17: "Include all the roads into the map. the ones with
/// bicycle=no get a sign post indicating that but are still rideable";
/// widened the same day: "yes, all roads should end up as ridable in
/// ocw"): `bicycle=no|dismount|use_sidepath`, motorways and their links,
/// `access=no|private` – like any road of their class. The roads closed
/// for bikes get "no bicycles" sign posts at their ends, the
/// `bicycle=dismount` ones "dismount" sign posts ([`bike_sign`]).
pub fn rideable(way: &Way) -> Option<RoadClass> {
    let bike = way.tag("bicycle");
    let bike_allowed = matches!(bike, Some("yes" | "designated" | "permissive"));
    if way.tag("area") == Some("yes") {
        return None;
    }
    let class = match way.tag("highway")? {
        // Motorways ride as the widest class there is (no class of their
        // own: the graph's classes are stored in packages).
        "motorway" | "motorway_link" | "trunk" | "trunk_link" => RoadClass::Trunk,
        "primary" | "primary_link" => RoadClass::Primary,
        "secondary" | "secondary_link" => RoadClass::Secondary,
        "tertiary" | "tertiary_link" => RoadClass::Tertiary,
        "unclassified" => RoadClass::Unclassified,
        "residential" | "living_street" => RoadClass::Residential,
        "service" => {
            // Driveways and parking aisles are left out entirely (spec §4.4).
            if matches!(
                way.tag("service"),
                Some("driveway" | "parking_aisle" | "drive-through")
            ) {
                return None;
            }
            RoadClass::Service
        }
        "track" => RoadClass::Track,
        "cycleway" => RoadClass::Cycleway,
        // Pedestrian streets open to bikes are paved town streets as wide
        // as residential ones (Freiburg's old town), not gravel paths.
        "pedestrian" if bike_allowed => RoadClass::Residential,
        "path" | "footway" | "bridleway" if bike_allowed => RoadClass::Path,
        _ => return None,
    };
    Some(class)
}

/// The sign posts a rideable road gets at the ends of its stretch (spec
/// 2.2.1, decision 2026-12-17).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BikeSign {
    /// "No bicycles": bikes are not allowed – `bicycle=no`; a motorway
    /// (or its link) or a `motorroad=yes` road; `access=no|private` or
    /// `vehicle=no` – each unless the way opens it for bikes
    /// (`bicycle=yes|designated|permissive`).
    NoBicycles,
    /// "Dismount": `bicycle=dismount`.
    Dismount,
}

/// The sign posts of a way: `None` for a way bikes may use (or one that is
/// not rideable at all). `use_sidepath` gets none.
pub fn bike_sign(way: &Way) -> Option<BikeSign> {
    rideable(way)?;
    let bike = way.tag("bicycle");
    if matches!(bike, Some("yes" | "designated" | "permissive")) {
        return None;
    }
    match bike {
        Some("no") => return Some(BikeSign::NoBicycles),
        Some("dismount") => return Some(BikeSign::Dismount),
        _ => {}
    }
    let closed = matches!(way.tag("highway"), Some("motorway" | "motorway_link"))
        || way.tag("motorroad") == Some("yes")
        || matches!(way.tag("access"), Some("no" | "private"))
        || way.tag("vehicle") == Some("no");
    closed.then_some(BikeSign::NoBicycles)
}

/// The OSM ids of the rideable ways of `osm` with sign posts
/// ([`bike_sign`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BikeSignWays {
    /// Closed for bikes: "no bicycles".
    pub no: std::collections::BTreeSet<i64>,
    /// `bicycle=dismount`: "dismount".
    pub dismount: std::collections::BTreeSet<i64>,
}

impl BikeSignWays {
    pub fn of(osm: &OsmData) -> Self {
        let mut out = Self::default();
        for w in &osm.ways {
            match bike_sign(w) {
                Some(BikeSign::NoBicycles) => out.no.insert(w.id),
                Some(BikeSign::Dismount) => out.dismount.insert(w.id),
                None => false,
            };
        }
        out
    }
}

/// One-way restriction for bicycles: `oneway=yes|true|1|-1`, roundabouts
/// (implied one-way); `oneway:bicycle=no` (contraflow cycling) lifts it.
pub fn oneway(way: &Way) -> Oneway {
    if matches!(way.tag("oneway:bicycle"), Some("no" | "false" | "0")) {
        return Oneway::No;
    }
    match way.tag("oneway") {
        Some("yes" | "true" | "1") => Oneway::Forward,
        Some("-1" | "reverse") => Oneway::Backward,
        Some(_) => Oneway::No,
        None if matches!(way.tag("junction"), Some("roundabout" | "circular")) => Oneway::Forward,
        None => Oneway::No,
    }
}

/// Carriageway width: the `width` tag if it is a plain number of metres,
/// otherwise the class default.
pub fn width_m(way: &Way, class: RoadClass) -> f64 {
    way.tag("width")
        .and_then(|w| w.trim_end_matches(" m").trim().parse::<f64>().ok())
        .filter(|w| (1.0..=30.0).contains(w))
        .unwrap_or_else(|| class.default_width_m())
}

/// The look of a rideable way (spec §4.4, Phase 8 T2): OSM `surface`,
/// `smoothness`, `tracktype`, else the category.
pub fn surface(way: &Way, class: RoadClass) -> ocw_world::RoadSurface {
    ocw_world::RoadSurface::from_osm(class, |k| way.tag(k))
}

/// The look of every rideable way of `osm` whose surface differs from its
/// category's default, by OSM way id (for
/// [`crate::package::apply_road_surfaces`]).
pub fn way_surfaces(osm: &OsmData) -> std::collections::HashMap<i64, ocw_world::RoadSurface> {
    osm.ways
        .iter()
        .filter_map(|w| {
            let class = rideable(w)?;
            let s = surface(w, class);
            (s != ocw_world::RoadSurface::of_class(class)).then_some((w.id, s))
        })
        .collect()
}

/// The OSM condition (`smoothness`, `tracktype`, the `surface` value) of
/// every rideable way of `osm` that has any of them, by OSM way id (for
/// [`crate::package::apply_road_condition`]; spec §4.6 *Road damage*).
pub fn way_conditions(osm: &OsmData) -> std::collections::HashMap<i64, ocw_world::RoadCondition> {
    osm.ways
        .iter()
        .filter(|w| rideable(w).is_some())
        .filter_map(|w| {
            let c = ocw_world::RoadCondition::from_osm(|k| w.tag(k));
            (!c.is_unknown()).then_some((w.id, c))
        })
        .collect()
}

/// Whether each rideable way of `osm` with a `lit` tag is lit at night
/// (spec §14 Phase 9 S2), by OSM way id (for
/// [`crate::package::apply_road_lit`]); untagged ways are left out.
pub fn way_lit(osm: &OsmData) -> std::collections::HashMap<i64, ocw_world::RoadLit> {
    osm.ways
        .iter()
        .filter(|w| rideable(w).is_some())
        .filter_map(|w| {
            let l = ocw_world::RoadLit::from_osm(w.tag("lit"));
            (l != ocw_world::RoadLit::Unknown).then_some((w.id, l))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn way(tags: &[(&str, &str)]) -> Way {
        Way {
            id: 1,
            nodes: vec![1, 2],
            tags: tags
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
        }
    }

    #[test]
    fn conditions_of_ways_by_id() {
        use ocw_world::road_condition::{Smoothness, SurfaceKind};
        let mut bad = way(&[
            ("highway", "unclassified"),
            ("surface", "asphalt"),
            ("smoothness", "bad"),
        ]);
        bad.id = 3;
        let mut track = way(&[("highway", "track"), ("tracktype", "grade4")]);
        track.id = 4;
        let mut plain = way(&[("highway", "residential")]);
        plain.id = 5;
        let mut footway = way(&[("highway", "footway"), ("smoothness", "good")]);
        footway.id = 6;
        let osm = OsmData {
            ways: vec![bad, track, plain, footway],
            ..Default::default()
        };
        let m = way_conditions(&osm);
        assert_eq!(m[&3].smoothness, Smoothness::Bad);
        assert_eq!(m[&3].kind, SurfaceKind::Asphalt);
        assert_eq!(m[&4].tracktype, 4);
        assert_eq!(m.len(), 2, "untagged and unrideable ways are left out");
    }

    #[test]
    fn lit_ways_by_id() {
        let mut lit = way(&[("highway", "residential"), ("lit", "yes")]);
        lit.id = 7;
        let mut dark = way(&[("highway", "tertiary"), ("lit", "no")]);
        dark.id = 8;
        let mut untagged = way(&[("highway", "residential")]);
        untagged.id = 9;
        let mut footway = way(&[("highway", "footway"), ("lit", "yes")]);
        footway.id = 10;
        let osm = OsmData {
            ways: vec![lit, dark, untagged, footway],
            ..Default::default()
        };
        let m = way_lit(&osm);
        assert_eq!(m.get(&7), Some(&ocw_world::RoadLit::Yes));
        assert_eq!(m.get(&8), Some(&ocw_world::RoadLit::No));
        assert_eq!(m.len(), 2, "untagged and unrideable ways are left out");
    }

    #[test]
    fn rideable_roads_and_classes() {
        assert_eq!(
            rideable(&way(&[("highway", "primary")])),
            Some(RoadClass::Primary)
        );
        assert_eq!(
            rideable(&way(&[("highway", "secondary_link")])),
            Some(RoadClass::Secondary)
        );
        assert_eq!(
            rideable(&way(&[("highway", "living_street")])),
            Some(RoadClass::Residential)
        );
        assert_eq!(
            rideable(&way(&[("highway", "cycleway")])),
            Some(RoadClass::Cycleway)
        );
        assert_eq!(
            rideable(&way(&[("highway", "track")])),
            Some(RoadClass::Track)
        );
        assert_eq!(
            rideable(&way(&[("highway", "service")])),
            Some(RoadClass::Service)
        );
    }

    #[test]
    fn excluded_ways() {
        assert_eq!(
            rideable(&way(&[("highway", "service"), ("service", "driveway")])),
            None
        );
        assert_eq!(
            rideable(&way(&[
                ("highway", "service"),
                ("service", "parking_aisle")
            ])),
            None
        );
        assert_eq!(rideable(&way(&[("highway", "footway")])), None);
        assert_eq!(
            rideable(&way(&[("highway", "pedestrian"), ("area", "yes")])),
            None
        );
        assert_eq!(rideable(&way(&[("highway", "construction")])), None);
        assert_eq!(rideable(&way(&[("building", "yes")])), None);
    }

    /// Regression (Black Forest, Freiburg): the old town's pedestrian
    /// streets (bicycle=yes) were narrow gravel paths ("unpaved").
    #[test]
    fn pedestrian_streets_open_to_bikes_are_paved_town_streets() {
        assert_eq!(
            rideable(&way(&[("highway", "pedestrian"), ("bicycle", "yes")])),
            Some(RoadClass::Residential)
        );
        assert_eq!(
            ocw_world::Surface::of_class(RoadClass::Residential),
            ocw_world::Surface::Asphalt
        );
        assert_eq!(rideable(&way(&[("highway", "pedestrian")])), None);
    }

    /// Decision 2026-12-17 (spec 2.2.1): every road is rideable like any
    /// road of its class; the ones closed for bikes get "no bicycles"
    /// signs, `bicycle=dismount` ones "dismount" signs, `use_sidepath`
    /// none.
    #[test]
    fn all_roads_are_rideable_with_their_signs() {
        let sec = |extra: &[(&str, &str)]| {
            let mut t = vec![("highway", "secondary")];
            t.extend_from_slice(extra);
            way(&t)
        };
        for v in ["no", "dismount", "use_sidepath"] {
            assert_eq!(
                rideable(&sec(&[("bicycle", v)])),
                Some(RoadClass::Secondary),
                "bicycle={v}"
            );
        }
        for v in ["no", "private"] {
            assert_eq!(
                rideable(&way(&[("highway", "residential"), ("access", v)])),
                Some(RoadClass::Residential),
                "access={v}"
            );
        }
        for h in ["motorway", "motorway_link"] {
            assert_eq!(rideable(&way(&[("highway", h)])), Some(RoadClass::Trunk));
        }
        let no = Some(BikeSign::NoBicycles);
        assert_eq!(bike_sign(&sec(&[("bicycle", "no")])), no);
        assert_eq!(
            bike_sign(&sec(&[("bicycle", "dismount")])),
            Some(BikeSign::Dismount)
        );
        assert_eq!(bike_sign(&sec(&[("bicycle", "use_sidepath")])), None);
        assert_eq!(bike_sign(&sec(&[])), None);
        assert_eq!(bike_sign(&way(&[("highway", "motorway")])), no);
        assert_eq!(bike_sign(&way(&[("highway", "motorway_link")])), no);
        assert_eq!(
            bike_sign(&way(&[("highway", "trunk"), ("motorroad", "yes")])),
            no
        );
        assert_eq!(bike_sign(&way(&[("highway", "trunk")])), None);
        assert_eq!(bike_sign(&sec(&[("access", "private")])), no);
        assert_eq!(bike_sign(&sec(&[("access", "no")])), no);
        assert_eq!(bike_sign(&sec(&[("vehicle", "no")])), no);
        // Opened for bikes: no sign.
        assert_eq!(
            bike_sign(&sec(&[("access", "no"), ("bicycle", "yes")])),
            None
        );
        assert_eq!(
            bike_sign(&way(&[("highway", "motorway"), ("bicycle", "yes")])),
            None
        );
        // Not rideable for other reasons: no sign either.
        assert_eq!(
            bike_sign(&way(&[("highway", "footway"), ("bicycle", "no")])),
            None
        );
        let mut a = sec(&[("bicycle", "no")]);
        a.id = 1;
        let mut b = sec(&[]);
        b.id = 2;
        let mut c = sec(&[("bicycle", "dismount")]);
        c.id = 3;
        let osm = OsmData {
            ways: vec![a, b, c],
            ..Default::default()
        };
        let w = BikeSignWays::of(&osm);
        assert_eq!(w.no.into_iter().collect::<Vec<_>>(), [1]);
        assert_eq!(w.dismount.into_iter().collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn bicycle_access_opens_paths_and_private_roads() {
        assert_eq!(
            rideable(&way(&[("highway", "footway"), ("bicycle", "yes")])),
            Some(RoadClass::Path)
        );
        assert_eq!(
            rideable(&way(&[("highway", "path"), ("bicycle", "designated")])),
            Some(RoadClass::Path)
        );
        assert_eq!(
            rideable(&way(&[
                ("highway", "track"),
                ("access", "no"),
                ("bicycle", "yes")
            ])),
            Some(RoadClass::Track)
        );
    }

    #[test]
    fn oneway_for_bicycles() {
        assert_eq!(oneway(&way(&[("highway", "primary")])), Oneway::No);
        assert_eq!(
            oneway(&way(&[("highway", "primary"), ("oneway", "yes")])),
            Oneway::Forward
        );
        assert_eq!(
            oneway(&way(&[("highway", "primary"), ("oneway", "-1")])),
            Oneway::Backward
        );
        assert_eq!(
            oneway(&way(&[("highway", "primary"), ("oneway", "no")])),
            Oneway::No
        );
        assert_eq!(
            oneway(&way(&[("highway", "tertiary"), ("junction", "roundabout")])),
            Oneway::Forward
        );
        // Contraflow cycling allowed.
        assert_eq!(
            oneway(&way(&[
                ("highway", "residential"),
                ("oneway", "yes"),
                ("oneway:bicycle", "no")
            ])),
            Oneway::No
        );
    }

    #[test]
    fn widths() {
        let w = way(&[("highway", "residential"), ("width", "4.5")]);
        assert_eq!(width_m(&w, RoadClass::Residential), 4.5);
        let w = way(&[("highway", "residential"), ("width", "3 m")]);
        assert_eq!(width_m(&w, RoadClass::Residential), 3.0);
        let w = way(&[("highway", "residential"), ("width", "narrow")]);
        assert_eq!(width_m(&w, RoadClass::Residential), 5.0);
        assert_eq!(width_m(&way(&[]), RoadClass::Primary), 7.5);
    }

    #[test]
    fn road_surfaces_of_ways() {
        use ocw_world::RoadSurface;
        let w = way(&[("highway", "residential"), ("surface", "sett")]);
        assert_eq!(surface(&w, RoadClass::Residential), RoadSurface::Paving);
        let w = way(&[("highway", "track"), ("tracktype", "grade1")]);
        assert_eq!(surface(&w, RoadClass::Track), RoadSurface::WornAsphalt);
        let mut osm = OsmData::default();
        let mut add = |id: i64, tags: &[(&str, &str)]| {
            let mut w = way(tags);
            w.id = id;
            osm.ways.push(w);
        };
        add(
            1,
            &[("highway", "residential"), ("surface", "paving_stones")],
        );
        add(2, &[("highway", "residential"), ("surface", "asphalt")]);
        add(3, &[("highway", "track"), ("surface", "dirt")]);
        add(4, &[("highway", "footway"), ("surface", "dirt")]);
        add(5, &[("highway", "track")]);
        let m = way_surfaces(&osm);
        // Only rideable ways that differ from their category's default.
        assert_eq!(m.len(), 2, "{m:?}");
        assert_eq!(m[&1], RoadSurface::Paving);
        assert_eq!(m[&3], RoadSurface::Dirt);
    }
}
