use std::collections::BTreeMap;

use ocw_world::graph::RoadClass;
use ocw_world::junction::fixtures::{self, t_junction};
use ocw_world::package::Tile;

use super::*;
use crate::lint::Case;

fn package(g: &RoadGraph) -> WorldPackage {
    let n = 101u32;
    let mut tiles = BTreeMap::new();
    for (x, z) in [(-1, -1), (0, -1), (-1, 0), (0, 0)] {
        let key = TileKey { x, z };
        let roads = fixtures::strips(g)
            .into_iter()
            .filter(|(_, s)| {
                let p = s.points[s.points.len() / 2];
                TileKey::containing([f64::from(p[0]), f64::from(p[2])], 1000.0) == key
            })
            .map(|(_, s)| s)
            .collect();
        tiles.insert(
            key,
            Tile {
                key,
                heights: vec![-2.0; (n * n) as usize],
                roads,
            },
        );
    }
    WorldPackage {
        name: "Fixture".into(),
        origin: (47.0, 9.0),
        tile_size_m: 1000.0,
        samples: n,
        tiles,
        graph: Some(g.clone().into()),
        landuse: None,
        buildings: None,
        bridges: None,
        routes: vec![],
        region: None,
        time_zone: None,
        look: Default::default(),
        obstacles: None,
        places: None,
        junctions: None,
        traffic: None,
        aero: None,
        projection: None,
    }
}

fn found(key: &str, at: [f64; 2], value: f64, place: Place) -> Found {
    Found {
        key: key.into(),
        amount: 1.0,
        case: Case {
            value,
            at,
            osm: 0,
            note: String::new(),
        },
        place,
    }
}

#[test]
fn every_check_has_its_class() {
    let c = classify("junction.height_mismatch").unwrap();
    assert_eq!((c.invariant, c.severity), ("I5", Severity::Safety));
    assert_eq!(c.gate, Gate::Fail);
    let c = classify("junction.no_surface.a_fork_arms_closer_than_4_degrees").unwrap();
    assert_eq!((c.invariant, c.severity), ("I4", Severity::Safety));
    // W2 (spec 4.8.10): junctions without a surface and holes fail now.
    assert_eq!(c.gate, Gate::Fail);
    assert_eq!(classify("road.holes").unwrap().gate, Gate::Fail);
    // A straight way split needs no surface.
    assert!(classify("junction.no_surface.a_straight_way_split").is_none());
    assert_eq!(classify("plants.on_road").unwrap().gate, Gate::Fail);
    assert_eq!(classify("water.on_land").unwrap().invariant, "I10");
    assert_eq!(classify("water.on_land").unwrap().gate, Gate::Fail);
    assert_eq!(classify("tunnel.exposed").unwrap().gate, Gate::Fail);
    assert_eq!(classify("road.buried.untagged").unwrap().invariant, "I9");
    // Floating is quality, buried safety.
    let f = classify("road.float.untagged.1.5-3m").unwrap();
    assert_eq!((f.invariant, f.severity), ("I9", Severity::Quality));
    assert_eq!(
        classify("road.vertical.kink.junction").unwrap().name,
        "junction_kink"
    );
    assert_eq!(classify("road.vertical.kink.other").unwrap().name, "kink");
    assert_eq!(classify("occupancy.on_road.post").unwrap().invariant, "I2");
    assert_eq!(
        classify("occupancy.building_on_road").unwrap().severity,
        Severity::Quality
    );
    assert_eq!(classify("side.corner").unwrap().invariant, "I13");
    assert_eq!(classify("seam.terrain").unwrap().invariant, "I16");
    // Buildings on slopes (spec 4.8.11 (d)): a buried window or door and a
    // plain base taller than a storey and the plinth fail the build.
    for k in [
        "building.window_buried",
        "building.door_buried",
        "building.base_over_storey",
    ] {
        let w = classify(k).unwrap();
        assert_eq!((w.severity, w.gate), (Severity::Safety, Gate::Fail), "{k}");
    }
    // The parents of a cause breakdown and plain counts are no finding.
    for k in [
        "road.vertical.kink",
        "road.vertical.grade_over_limit",
        "junction.seam.patch",
        "junction.height_mismatch.region_border",
        "lamp.placed",
        "bridge.water.beam",
        "road.float_cause.water",
    ] {
        assert!(classify(k).is_none(), "{k}");
    }
    for name in ["vertex_height_mismatch", "junction_seam", "tile_seam"] {
        assert_eq!(class_by_name(name).unwrap().name, name);
    }
}

#[test]
fn overlapping_stretches_count_once() {
    assert_eq!(union_len(vec![]), 0.0);
    assert_eq!(
        union_len(vec![(0.0, 10.0), (5.0, 15.0), (20.0, 25.0)]),
        20.0
    );
    assert_eq!(union_len(vec![(3.0, 3.0), (8.0, 2.0)]), 0.0);
}

#[test]
fn the_quality_level_is_the_share_of_road_free_of_findings() {
    let g = t_junction(RoadClass::Secondary, 0.0, 0.0);
    let pkg = package(&g);
    let total: f64 = g.edges.iter().map(|e| e.length_m()).sum();
    let mut r = LintReport {
        keep_all: true,
        ..Default::default()
    };
    // A kink over 10 m of the side road, far from the junction.
    r.found.push(found(
        "road.vertical.kink.other",
        [0.0, 80.0],
        9.0,
        Place::Edge {
            edge: 2,
            from_m: 70.0,
            to_m: 80.0,
        },
    ));
    // Another over the same stretch (counted once), a step inside it.
    r.found.push(found(
        "road.vertical.step",
        [0.0, 75.0],
        1.2,
        Place::Edge {
            edge: 2,
            from_m: 72.0,
            to_m: 78.0,
        },
    ));
    // A safety finding: no part of the level.
    r.found.push(found(
        "junction.height_mismatch",
        [0.0, 0.0],
        0.3,
        Place::Vertex(0),
    ));
    let q = quality_level(&pkg, &r);
    assert!((q.road_m - total).abs() < 1e-6);
    let want = 100.0 * (1.0 - 10.0 / total);
    assert!((q.level_pct - want).abs() < 1e-6, "{q:?}");
    assert!((q.classes["kink"].level_pct - want).abs() < 1e-6);
    assert!((q.classes["step"].level_pct - 100.0 * (1.0 - 6.0 / total)).abs() < 1e-6);
    assert_eq!(q.safety["vertex_height_mismatch"], 1);
    // The junction's finding marks its three arms, at least 10 m each.
    let v = &q.classes["vertex_height_mismatch"];
    assert!(v.affected_m >= 30.0 - 1e-6, "{v:?}");
    assert_eq!(
        q.tiles.iter().map(|t| t.safety + t.quality).sum::<usize>(),
        3
    );
    // A seam at the junction lowers the level by its arms.
    r.found
        .push(found("junction.seam", [0.0, 0.0], 0.1, Place::Vertex(0)));
    let q2 = quality_level(&pkg, &r);
    assert!(q2.level_pct < q.level_pct - 100.0 * 25.0 / total);
    // A finding off the roads marks the nearest road ±5 m.
    let mut r3 = LintReport::default();
    r3.found.push(found(
        "occupancy.building_on_road",
        [60.0, 3.0],
        1.5,
        Place::Point,
    ));
    let q3 = quality_level(&pkg, &r3);
    assert!(
        (q3.level_pct - 100.0 * (1.0 - 10.0 / total)).abs() < 1e-6,
        "{q3:?}"
    );
    // Nothing found: 100 %.
    assert_eq!(quality_level(&pkg, &LintReport::default()).level_pct, 100.0);
}

#[test]
fn quality_min_is_at_least_80_percent() {
    assert_eq!(check_quality_min(80.0), Ok(80.0));
    assert_eq!(check_quality_min(95.5), Ok(95.5));
    assert!(check_quality_min(79.9).unwrap_err().contains("refused"));
    assert!(check_quality_min(100.1).is_err());
    assert!(check_quality_min(f64::NAN).is_err());
    assert_eq!(quality_min(None, None), Ok(QUALITY_MIN_DEFAULT));
    assert_eq!(quality_min(None, Some(90.0)), Ok(90.0));
    assert_eq!(quality_min(Some(85.0), Some(90.0)), Ok(85.0));
    assert!(quality_min(Some(50.0), None).is_err());
}

fn level(pct: f64, classes: &[(&str, f64)], safety: &[(&str, usize)]) -> QualityLevel {
    QualityLevel {
        road_m: 1000.0,
        level_pct: pct,
        classes: classes
            .iter()
            .map(|&(n, l)| {
                (
                    n.to_string(),
                    ClassLevel {
                        invariant: "I6".into(),
                        severity: Some(Severity::Quality),
                        findings: 1,
                        affected_m: 0.0,
                        level_pct: l,
                    },
                )
            })
            .collect(),
        safety: safety.iter().map(|&(n, c)| (n.to_string(), c)).collect(),
        tiles: vec![],
    }
}

#[test]
fn acceptance_needs_the_level_no_failing_safety_class_and_the_ratchet() {
    let ok = level(91.0, &[("junction_seam", 97.0)], &[]);
    let a = accept(&ok, 80.0, None, Mode::Fail);
    assert!(a.accepted, "{a:?}");
    // Below its own minimum.
    assert!(!accept(&ok, 95.0, None, Mode::Fail).accepted);
    // A pending safety class is reported, fails only when strict.
    let pending = level(91.0, &[], &[("road_buried", 12)]);
    let a = accept(&pending, 80.0, None, Mode::Fail);
    assert!(a.accepted);
    assert_eq!(
        a.safety_pending,
        vec![("road_buried".to_string(), 12, "W4".to_string())]
    );
    assert!(!accept(&pending, 80.0, None, Mode::Strict).accepted);
    // Since W2 a junction without a surface fails the build, since W3 a
    // vertex with two heights.
    let unsurfaced = level(91.0, &[], &[("junction_without_surface", 1)]);
    assert!(!accept(&unsurfaced, 80.0, None, Mode::Fail).accepted);
    let mismatch = level(91.0, &[], &[("vertex_height_mismatch", 1)]);
    assert!(!accept(&mismatch, 80.0, None, Mode::Fail).accepted);
    // A failing one never passes, but in report mode.
    let plants = level(99.0, &[], &[("plant_on_road", 1)]);
    let a = accept(&plants, 80.0, None, Mode::Fail);
    assert!(!a.accepted);
    assert_eq!(a.safety_failures, vec![("plant_on_road".to_string(), 1)]);
    assert!(accept(&plants, 80.0, None, Mode::Report).accepted);
    // The ratchet: a class worse than the published version fails.
    let before = level(90.0, &[("junction_seam", 98.0)], &[]);
    let a = accept(&ok, 80.0, Some(&before), Mode::Fail);
    assert!(!a.accepted);
    assert_eq!(a.ratchet_failures.len(), 1);
    assert_eq!(a.ratchet_failures[0].0, "junction_seam");
    let worse = level(89.0, &[("junction_seam", 98.0)], &[]);
    let a = accept(&worse, 80.0, Some(&before), Mode::Fail);
    assert_eq!(a.ratchet_failures.len(), 1);
    assert_eq!(a.ratchet_failures[0].0, "(all)");
}

#[test]
fn the_ledger_names_the_stage_that_wrote_a_profile_last() {
    let mut g = t_junction(RoadClass::Secondary, 0.0, 0.0);
    let mut l = ProfileLedger::new();
    assert_eq!(l.record("profiles", &g), 3);
    assert_eq!(l.record("vertical curves", &g), 0);
    assert!(vertex_heights(&g, Some(&l)).is_empty());
    // A later stage lifts the side road: its end at the vertex no longer
    // meets the main road's.
    for h in &mut g.edges[2].profile {
        *h += 0.5;
    }
    assert_eq!(l.record("patch: road heights", &g), 1);
    let m = vertex_heights(&g, Some(&l));
    assert_eq!(m.len(), 1);
    assert_eq!(m[0].vertex, 0);
    assert_eq!(m[0].edge, 2);
    assert!((m[0].spread_m - 0.5).abs() < 1e-9);
    assert_eq!(m[0].stage, Some("patch: road heights"));
    assert_eq!(l.last(0), Some("profiles"));
    // The check after that stage fails in strict mode with the cause.
    let c = check_graph("patch: road heights", &g, &l, Mode::Strict);
    assert_eq!(c.counts["vertex_height_mismatch"], 1);
    let (_, text) = c.failure.unwrap();
    assert!(text.contains("patch: road heights"), "{text}");
    // Failing in the normal mode too since W3 (the joint height solve);
    // only measured with `report`.
    assert!(check_graph("x", &g, &l, Mode::Fail).failure.is_some());
    assert!(check_graph("x", &g, &l, Mode::Report).failure.is_none());
}

#[test]
fn nothing_writes_a_road_height_after_the_solve() {
    let mut g = t_junction(RoadClass::Secondary, 0.04, 0.08);
    let mut l = ProfileLedger::new();
    l.record("profiles", &g);
    let plan = crate::surface_plan::of_graph(&g);
    crate::surface_solve::surface_solve(
        &mut g,
        &crate::surface_solve::Inputs {
            plan: Some(&plan),
            ..Default::default()
        },
        &Default::default(),
    );
    l.record(crate::surface_solve::STAGE, &g);
    // The solve wrote every road last (Q2 (b)).
    assert!(written_after_b3(&l, g.edges.len()).is_empty());
    assert!(check_b3_last("solve", &g, &l, Mode::Fail).failure.is_none());
    // A later stage that moves a road fails the build.
    g.edges[1].profile[3] += 0.2;
    l.record("smooth through kinks", &g);
    assert_eq!(
        written_after_b3(&l, g.edges.len()),
        vec![(1, "smooth through kinks")]
    );
    let c = check_b3_last("smooth through kinks", &g, &l, Mode::Fail);
    assert!(c.failure.unwrap().1.contains("smooth through kinks"));
    assert!(check_b3_last("x", &g, &l, Mode::Report).failure.is_none());
}

#[test]
fn records_carry_place_tile_ways_and_stage() {
    let mut g = t_junction(RoadClass::Secondary, 0.0, 0.0);
    for (i, e) in g.edges.iter_mut().enumerate() {
        e.osm_way = 100 + i as i64;
    }
    for h in &mut g.edges[2].profile {
        *h += 0.5;
    }
    let pkg = package(&g);
    let r = crate::lint::lint_all(&pkg, None);
    let recs = records(&pkg, &r);
    let m = recs
        .iter()
        .find(|x| x.class == "vertex_height_mismatch")
        .expect("I5 found");
    assert_eq!(m.invariant, "I5");
    assert_eq!(m.severity, Severity::Safety);
    assert_eq!(m.vertex, Some(0));
    assert_eq!(m.tile, [0, 0]);
    assert!((m.lat - 47.0).abs() < 1e-6 && (m.lon - 9.0).abs() < 1e-6);
    let mut ways = m.osm_ways.clone();
    ways.sort_unstable();
    assert_eq!(ways, vec![100, 101, 102]);
    assert!((m.size - 0.5).abs() < 1e-6);
    // Its stage from the cause the lint gives on a built package.
    assert!(m.note.contains("cause: "), "{}", m.note);
    // One JSON line each, read back the same.
    let text = jsonl(&recs);
    assert_eq!(text.lines().count(), recs.len());
    let back: Record = serde_json::from_str(text.lines().next().unwrap()).unwrap();
    assert_eq!(back, recs[0]);
    // The safety checks of that lint after a stage.
    let c = check_report("junction sections", &pkg, &r, Mode::Strict);
    assert!(c.failure.is_some());
    assert!(c.summary().contains("vertex_height_mismatch"));
}

/// The road rules' classes (spec 4.8.10 W2c (0), (7)): safety classes of
/// I16, I18 – I24. Since W2c (7) the classes at 0 on the test builds are
/// gates – a default build fails at their first finding, like I1 and I14 –,
/// the others are reported until 4.8.10 Q11 (a strict build fails on them).
#[test]
fn the_road_rules_are_safety_classes_gated_at_zero() {
    for (key, inv, name, gate) in [
        ("road.overlap", "I18", "road_overlap", true),
        ("junction.mouth_step", "I19", "mouth_step", false),
        ("road.end_step", "I19", "end_step", false),
        ("kerb.on_road", "I20", "kerb_on_road", false),
        ("sidewalk.on_road", "I20", "sidewalk_on_road", false),
        ("island.open", "I20", "island_open", true),
        ("kerb.end", "I20", "kerb_end", false),
        ("surface.outline.spike", "I21", "outline_spike", false),
        ("surface.outline.notch", "I21", "outline_notch", true),
        (
            "marking.on_foreign_road",
            "I22",
            "marking_on_foreign_road",
            false,
        ),
        ("crossing.cut", "I22", "crossing_cut", false),
        ("crossing.twin", "I22", "crossing_twin", false),
        ("occupancy.barrier_on_road", "I23", "barrier_on_road", true),
        (
            "occupancy.barrier_on_sidewalk",
            "I23",
            "barrier_on_sidewalk",
            true,
        ),
        (
            "occupancy.barrier_in_barrier",
            "I23",
            "barrier_in_barrier",
            true,
        ),
        ("road.holes.zone_border", "I16", "zone_border_gap", true),
    ] {
        let c = classify(key).unwrap_or_else(|| panic!("{key}"));
        assert_eq!((c.invariant, c.name), (inv, name), "{key}");
        assert_eq!(c.severity, Severity::Safety);
        if gate {
            assert_eq!(c.gate, Gate::Fail, "{key}");
        } else {
            assert_eq!(c.gate, Gate::Pending(ROAD_RULES_PENDING), "{key}");
        }
        assert_eq!(ROAD_RULES_OPEN.contains(&key), !gate, "{key}");
        assert_eq!(fails(&c, Mode::Fail), gate, "{key}");
        assert!(fails(&c, Mode::Strict), "{key}");
        assert!(!fails(&c, Mode::Report), "{key}");
        assert_eq!(class_by_name(name).unwrap().name, name);
    }
    // R11 (I24) is no part of W2c (7)'s gates.
    let c = classify("road.sliver").unwrap();
    assert_eq!((c.invariant, c.gate), ("I24", Gate::Pending("W2c")));
}

/// W2c (7): one planted finding of each road rule after a build stage – a
/// gate stops the build, an open rule is reported (and stops a strict
/// build); with none the stage passes, and `accept` agrees.
#[test]
fn a_planted_road_rule_finding_fails_the_build_at_its_gate() {
    let g = t_junction(RoadClass::Secondary, 0.0, 0.0);
    let pkg = package(&g);
    let empty = LintReport {
        keep_all: true,
        ..Default::default()
    };
    for mode in [Mode::Fail, Mode::Strict] {
        let c = check_report("package", &pkg, &empty, mode);
        assert!(c.failure.is_none(), "{:?}", c.failure);
    }
    for key in ROAD_RULE_KEYS {
        let mut r = LintReport {
            keep_all: true,
            ..Default::default()
        };
        r.add_at(
            key,
            1.0,
            Case {
                value: 1.0,
                at: [10.0, 20.0],
                osm: 7,
                note: "planted".into(),
            },
            Place::Point,
        );
        let class = classify(key).unwrap();
        // (Ways over each other too near for a way through wait for 4.8.6 Q2.)
        let apart = key == "road.overlap.apart";
        let gate = !apart && !ROAD_RULES_OPEN.contains(&key);
        let c = check_report("package", &pkg, &r, Mode::Fail);
        assert_eq!(c.failure.is_some(), gate, "{key}: {:?}", c.failure);
        if let Some((name, text)) = &c.failure {
            assert_eq!(name, class.name);
            assert!(text.contains(key), "{text}");
        }
        assert_eq!(c.counts.get(class.name), Some(&1), "{key}");
        let c = check_report("package", &pkg, &r, Mode::Strict);
        assert!(c.failure.is_some(), "{key}");
        let c = check_report("package", &pkg, &r, Mode::Report);
        assert!(c.failure.is_none(), "{key}");
        // The verdict on the world: refused at a gate, pending otherwise.
        let level = quality_level(&pkg, &r);
        let acc = accept(&level, QUALITY_MIN_DEFAULT, None, Mode::Fail);
        assert_eq!(acc.accepted, !gate, "{key}: {acc:?}");
        assert_eq!(acc.safety_pending.len(), usize::from(!gate), "{key}");
        if !gate {
            let waits = if apart {
                "4.8.6 Q2"
            } else {
                ROAD_RULES_PENDING
            };
            assert_eq!(acc.safety_pending[0].2, waits);
        }
    }
}

/// The road rules' lint keys (`ocw_render::road_rules::KEYS` without
/// I24's slivers; the renderer is no dependency of this crate).
/// (With the barriers in barriers, `ocw_world::obstacles`.)
const ROAD_RULE_KEYS: [&str; 17] = [
    "road.overlap",
    "road.overlap.apart",
    "junction.mouth_step",
    "road.end_step",
    "kerb.on_road",
    "sidewalk.on_road",
    "island.open",
    "kerb.end",
    "surface.outline.spike",
    "surface.outline.notch",
    "marking.on_foreign_road",
    "crossing.cut",
    "crossing.twin",
    "occupancy.barrier_on_road",
    "occupancy.barrier_on_sidewalk",
    "occupancy.barrier_in_barrier",
    "road.holes.zone_border",
];

#[test]
fn the_steep_road_inventory_does_not_change_limits_or_the_grade_score() {
    let g = t_junction(RoadClass::Secondary, 0.0, 0.0);
    let pkg = package(&g);
    let mut r = LintReport {
        keep_all: true,
        ..Default::default()
    };
    let place = Place::Edge {
        edge: 2,
        from_m: 70.0,
        to_m: 80.0,
    };
    r.found.push(found(
        "road.vertical.grade_over_limit.other",
        [0.0, 75.0],
        38.0,
        place,
    ));
    let before = quality_level(&pkg, &r);
    assert!(before.level_pct < 100.0);
    r.found.push(found(
        "road.steep.surface_step",
        [0.0, 45.0],
        120.0,
        Place::Edge {
            edge: 2,
            from_m: 40.0,
            to_m: 47.0,
        },
    ));
    let rows = records(&pkg, &r);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].key, "road.steep.surface_step");
    assert_eq!(rows[1].class, "steep_road");
    assert_eq!(rows[1].size, 120.);
    assert_eq!(rows[1].unit, "%");
    assert_eq!(rows[1].edge, Some(2));
    assert_eq!(
        class_by_name("steep_road"),
        classify("road.steep.surface_step")
    );
    assert_eq!(quality_level(&pkg, &r), before);
}
