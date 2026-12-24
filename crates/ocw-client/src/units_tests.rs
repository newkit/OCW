//! The texts the rider reads during a ride and in its menus follow the
//! units setting (spec 3.2 *Imperial units everywhere*): the list of them,
//! each worded in imperial without a metric unit and in metric as before.

use ocw_render::hud::Units;

/// The metric units a text must not show in imperial: a number followed
/// by (or a column named) m, km, km/h or m/h.
fn metric_unit(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || ",;()|·[]".contains(c))
        .filter(|w| !w.is_empty())
        .collect();
    words.iter().enumerate().any(|(i, w)| {
        let number_before = i > 0 && words[i - 1].ends_with(|c: char| c.is_ascii_digit());
        matches!(*w, "km" | "km/h" | "m/h") || (*w == "m" && number_before)
    })
}

/// Every listed text, worded in `units`.
fn texts(units: Units) -> Vec<String> {
    use crate::event;
    use crate::menu::{places, routes, streamed};
    use ocw_sim::damage::Damage;
    let race = ocw_sim::EventKind::Race {
        length_m: 8_100.0,
        laps: Some(2),
    };
    let mut flat = Damage::fresh();
    flat.flat[1] = true;
    let mut out = vec![
        event::title(&race, units),
        event::to_go(&race, 1_000.0, units).unwrap(),
        event::group_line(5, Some(40.0), units),
        event::group_line(5, Some(-1_500.0), units),
        routes::route_value(12_400.0, Some(830.0), units),
        places::distance_label(0.8, units),
        places::distance_label(23.0, units),
        streamed::road_label(
            &streamed::RoadNear {
                lat: 0.0,
                lon: 0.0,
                name: Some("Hauptstrasse".into()),
                distance_m: 1_400.0,
            },
            units,
        ),
        units.marker_text(12_400.0),
        units.short_text(350.0),
    ];
    out.extend(crate::damage::effect_labels(&flat, units));
    out.push(crate::menu::model::race_label(units));
    out.push(crate::history::distance_label(
        42_100.0,
        units == Units::Imperial,
    ));
    out.push(crate::recording::KeepRule::default().short_note(units));
    out
}

#[test]
fn imperial_texts_show_no_metric_unit() {
    for t in texts(Units::Imperial) {
        assert!(!metric_unit(&t), "{t}");
    }
}

#[test]
fn metric_texts_are_as_before() {
    let t = texts(Units::Metric);
    for want in [
        "Race - 2 laps (8.1 km)",
        "Lap 1/2 | 7.10 km to go",
        "5 riders | 40 m ahead of the group",
        "5 riders | 1500 m behind the group",
        "12.4 km, 830 m up",
        "800 m",
        "23 km",
        "Hauptstrasse, 1.4 km off",
        "km 12.4",
        "350 m",
        "rear puncture: max 15 km/h, stop to repair",
        "Race: 1 lap / 5 km, 5 bots",
        "42.1 km",
        "Short ride – not saved (under 5 min and 1 km).",
    ] {
        assert!(t.iter().any(|s| s == want), "{want}: {t:?}");
    }
}
