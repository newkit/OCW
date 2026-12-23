use super::*;
use crate::navi_config::NaviConfig;
use crate::navi_screens::RideTotals;
use crate::status_line::tests::full_view;
use ocw_core::ProfileId;
use ocw_xr::computer::{ComputerSetup, LEGIBLE_DEG, Placement};

fn source<'a>(
    view: &'a RideView,
    screens: &'a NaviScreens,
    totals: &'a RideTotals,
    screen: Option<NaviScreen>,
) -> ComputerSource<'a> {
    ComputerSource {
        fields: FieldSource {
            view,
            track: Some(&view.route),
            climb: None,
            totals,
            units: Units::Metric,
        },
        screens,
        screen,
        automatic: false,
        link: "",
        frame: "",
        voice: "",
        toast: None,
        heart_rising: false,
        map: None,
    }
}

fn show(view: &RideView, screens: &NaviScreens, screen: Option<NaviScreen>) -> ComputerView {
    let totals = RideTotals::default();
    computer_view(
        &source(view, screens, &totals, screen),
        &mut BTreeSet::new(),
    )
}

/// The seated rider's eye and the unit of every bike.
fn bikes() -> Vec<(ProfileId, Vec3, Placement)> {
    let rig = ocw_assets::shipped::rider_rig();
    ProfileId::ALL
        .into_iter()
        .map(|p| {
            let bike = ocw_assets::shipped::bike_rig(p);
            let body = ocw_assets::pose::BodyFit::new(&rig, &bike, 1.0);
            let eye = ocw_assets::pose::eye_point(&body, 0.0);
            let bar = super::super::computer::bar_mount(&bike);
            (
                p,
                eye,
                computer::place(&bar, eye, &ComputerSetup::default()),
            )
        })
        .collect()
}

/// Everything fits: the rows into the screen, the texts into their cells,
/// no text smaller than what a headset can show.
fn check_fits(v: &ComputerView, what: &str) {
    let l = layout(v);
    let mut fonts = Vec::new();
    for (c, b) in v.body.cells.iter().zip(&l.cells) {
        let room = b.w - 2.0 * CELL_PAD + 0.5;
        assert_ne!(b.unit, UnitPlace::Out, "{what}: {c:?}");
        let up = b.unit == UnitPlace::Name;
        let beside = if up { "" } else { c.unit.as_str() };
        let unit = beside.chars().count() as f32 * MIN_FONT_PX * EM;
        let gap = if beside.is_empty() { 0.0 } else { 6.0 };
        let value = c.value.chars().count() as f32 * b.value * EM;
        assert!(value + gap + unit <= room, "{what}: {c:?} in {b:?}");
        let icon = if b.icon { ICON_PX + 8.0 } else { 0.0 };
        let label = b.label(c).chars().count() as f32 * MIN_FONT_PX * EM;
        assert!(label + icon <= room, "{what}: label {:?}", b.label(c));
        assert!(LABEL_H + b.value * LINE_EM <= b.h, "{what}: {c:?} in {b:?}");
        fonts.push(b.value);
    }
    if v.header.is_some() {
        fonts.push(l.header);
    }
    if let Some(m) = &v.body.map {
        fonts.extend(m.names.iter().map(|n| n.font));
    }
    // The rows of cells, the profile and the lines fill the body at most.
    let mut used = l.bars_h + v.body.lines.len() as f32 * LINE_H;
    let mut x = 0.0;
    let mut rows = 0;
    for b in &l.cells {
        if x == 0.0 || x + b.w > W - 2.0 * PAD + 0.5 {
            rows += 1;
            used += b.h;
            x = 0.0;
        }
        x += b.w + GAP;
    }
    let items = rows + v.body.lines.len() + usize::from(l.bars_h > 0.0);
    used += items.saturating_sub(1) as f32 * GAP;
    assert!(used <= l.body_h + 0.5, "{what}: {used} of {}", l.body_h);
    for (s, _) in &v.body.lines {
        let w = s.chars().count() as f32 * MIN_FONT_PX * EM;
        assert!(w <= W - 2.0 * PAD - 12.0, "{what}: line {s:?}");
    }
    for f in fonts {
        assert!(f >= MIN_FONT_PX, "{what}: font {f}");
    }
}

/// The size in degrees: the smallest text of the screen is readable from
/// the saddle of every bike, and no bike has the unit over the road.
#[test]
fn every_text_is_large_enough_on_every_bike() {
    for (p, eye, place) in bikes() {
        let per_deg = place.texture_px_per_degree(eye);
        println!(
            "{p:?}: text {:.2}°, {per_deg:.1} layout px per degree, {:.1}° below, texture {} {} {}",
            place.glyph_deg(eye, MIN_FONT_PX),
            place.below_horizon_deg(eye),
            computer::texture_scale(per_deg, 11.4),
            computer::texture_scale(per_deg, 14.0),
            computer::texture_scale(per_deg, 25.0),
        );
        let deg = place.glyph_deg(eye, MIN_FONT_PX);
        assert!(deg >= LEGIBLE_DEG, "{p:?}: {deg}°");
        let down = place.below_horizon_deg(eye);
        assert!(down >= 25.0, "{p:?}: only {down}° below the horizon");
        // A glance, not a wall: at most 13° wide.
        let wide = 2.0
            * (0.5 * place.screen_m().0 / (eye - place.screen().0).length())
                .atan()
                .to_degrees();
        println!("  {wide:.1}° wide");
        assert!((6.0..=13.0).contains(&wide), "{p:?}: {wide}° wide");
    }
}

/// Each screen fits with everything on it, in both units, with the longest
/// values, with and without damage.
#[test]
fn every_screen_fits() {
    let mut v = full_view();
    v.riders[0].state.speed = 28.0;
    v.riders[0].power_w = 1245.0;
    v.riders[0].cadence_rpm = Some(118.0);
    v.riders[0].heart_rate_bpm = Some(188.0);
    v.climbing_m = Some(12_345.0);
    v.route_to_go_m = Some(231_700.0);
    v.elapsed_s = 36_000.0 + 3725.0;
    v.status = "Wahoo KICKR 1234: 245 W, 88 rpm, ERG target 250 W".into();
    let mut hurt = crate::damage_hud::tests::fresh();
    hurt.rider.pct = 52;
    hurt.rider_effect = Some("at most 50 % power".into());
    hurt.stop = Some("Medical stop: 42 s".into());
    for g in &mut hurt.groups {
        g.status = ocw_sim::damage::Status::Serious;
        g.word = "damaged";
    }
    let totals = RideTotals::default();
    let screens = NaviScreens::default();
    for damage in [None, Some(hurt)] {
        v.damage = damage;
        for units in [Units::Metric, Units::Imperial] {
            for s in NaviScreen::DEFAULT.map(Some).into_iter().chain([None]) {
                let mut from = source(&v, &screens, &totals, s);
                from.fields.units = units;
                from.voice = "MIC on (6) Bea+4";
                from.link = "Bridge wait";
                let what = format!("{s:?} {units:?} damage {}", v.damage.is_some());
                check_fits(&computer_view(&from, &mut BTreeSet::new()), &what);
            }
        }
    }
}

/// On the Ride screen the speed is as large as its cell allows: its long
/// unit stands behind the label instead of making the number small.
#[test]
fn the_speed_is_not_small_on_the_ride_screen() {
    let v = full_view();
    let s = show(&v, &NaviScreens::default(), Some(NaviScreen::Ride));
    let l = layout(&s);
    let at = |label: &str| {
        let i = s.body.cells.iter().position(|c| c.label == label).unwrap();
        (l.cells[i], &s.body.cells[i])
    };
    let (speed, cell) = at("Speed");
    assert_eq!(speed.label(cell), "Speed km/h");
    let chars = cell.value.chars().count() as f32;
    let widest = (speed.w - 2.0 * CELL_PAD) / (chars * EM);
    assert!(speed.value >= widest - 1.0, "{speed:?}");
    // One character more than the power, no more difference than that.
    assert!(speed.value >= at("Power").0.value * 0.8, "{speed:?}");
}

/// Every value there is, on own screens of one to eight fields.
#[test]
fn every_value_fits_on_an_own_screen() {
    let v = full_view();
    let own = NaviScreen::Own(1);
    let all = NaviValue::ALL;
    for n in [1, 2, 4, 6, 8] {
        for from in (0..all.len()).step_by(n) {
            let values: Vec<NaviValue> = (from..from + n).map(|i| all[i % all.len()]).collect();
            let words: Vec<&str> = values.iter().map(|x| x.word()).collect();
            let mut screens = NaviScreens::default();
            screens
                .configure(|c| {
                    c.set_screens("own1, map")?;
                    c.set_fields(own, &words.join(", "))
                })
                .unwrap();
            let s = show(&v, &screens, Some(own));
            assert_eq!(s.body.cells.len(), values.len(), "{words:?}");
            check_fits(&s, &words.join(" "));
        }
    }
}

/// The rider's own screens, order and fields, as on the desktop's navi.
#[test]
fn the_screens_are_the_riders_own() {
    let v = full_view();
    let mut screens = NaviScreens::default();
    screens
        .configure(|c: &mut NaviConfig| {
            c.set_screens("climb, own2, ride")?;
            c.set_fields(NaviScreen::Own(2), "clock, cadence")
        })
        .unwrap();
    let s = show(&v, &screens, Some(NaviScreen::Own(2)));
    assert_eq!(s.top.title, "OWN 2 · 2/3");
    let labels: Vec<&str> = s.body.cells.iter().map(|c| c.label.as_str()).collect();
    assert_eq!(labels, ["Clock", "Cadence"]);
    assert!(
        s.body.cells.iter().all(|c| c.wide),
        "two fields: full width"
    );
    let ride = show(&v, &screens, Some(NaviScreen::Ride));
    assert_eq!(ride.top.title, "RIDE 3/3");
}

/// Speed and power are on every screen: on it, or over it.
#[test]
fn speed_and_power_are_always_there() {
    let v = full_view();
    let screens = NaviScreens::default();
    for s in NaviScreen::DEFAULT.map(Some).into_iter().chain([None]) {
        let c = show(&v, &screens, s);
        let own = ["Speed", "Power"]
            .iter()
            .all(|l| c.body.cells.iter().any(|x| x.label == *l));
        assert_eq!(c.header.is_none(), own, "{s:?}");
        assert!(c.header.is_some() || own, "{s:?}");
    }
    let hidden = show(&v, &screens, None);
    assert_eq!(hidden.top.title, "");
    assert_eq!(hidden.body.bars.len(), BARS, "the elevation profile stays");
    assert!(hidden.body.rider_at.is_some());
}

/// The status row: the call, a bridge that does not send, damage, the
/// frame time – one at a time.
#[test]
fn the_status_row_shows_what_matters_most() {
    let mut d = crate::damage_hud::tests::fresh();
    let frame = "11.8 ms · 72 fps";
    assert_eq!(
        status_text("MIC off (3)", "Bridge err", Some(&d), frame).as_deref(),
        Some("MIC off (3)")
    );
    assert_eq!(
        status_text("", "Bridge err", Some(&d), frame).as_deref(),
        Some("Bridge err")
    );
    assert_eq!(
        status_text("", "Bridge ok", Some(&d), frame).as_deref(),
        Some(frame),
        "nothing broken: no damage"
    );
    d.rider.pct = 52;
    d.rider.status = ocw_sim::damage::Status::Warning;
    assert_eq!(
        status_text("", "Bridge off", Some(&d), frame).as_deref(),
        Some("R▲52 B●100")
    );
    assert_eq!(status_text("", "Bridge off", None, ""), None);
}

#[test]
fn the_next_turn_keeps_its_distance_whole() {
    let t = TurnView::of(&Banner {
        angle_deg: Some(-82.0),
        distance: Some("250 m".into()),
        street: "Bergstrasse am Talweg".into(),
    });
    assert_eq!((t.deg, t.distance.as_str()), (-80, "250 m"));
    assert!(t.street.ends_with('…'), "{t:?}");
    let used = ARROW_FONT
        + t.distance.chars().count() as f32 * DISTANCE_FONT * EM
        + t.street.chars().count() as f32 * MIN_FONT_PX * EM
        + 40.0;
    assert!(used <= W - 2.0 * PAD, "{used}");
    assert_eq!(wrap("one two three four", 9, 2), ["one two", "three fo…"]);
}

fn frame_at(x: f64, heading_deg: f64) -> NaviMapFrame {
    NaviMapFrame {
        at: [x, 0.0],
        heading: heading_deg.to_radians(),
        arrow: heading_deg.to_radians(),
        anchor_uv: ocw_map::view::RIDER_ANCHOR,
        m_per_px: 4.0,
        ..default()
    }
}

/// The map's picture changes only when the eye could see it: not by a few
/// centimetres or a tenth of a degree.
#[test]
fn a_standing_map_stays_the_same_picture() {
    let v = full_view();
    let labels = [PlaceLabel {
        pos: [150.0, -300.0],
        name: "Testdorf".into(),
        rank: 1,
        ..default()
    }];
    let h = body_height(false, true);
    let map = |f: &NaviMapFrame| map_view(f, &labels, &v, h, false, &mut BTreeSet::new());
    let a = map(&frame_at(100.0, 30.0));
    assert_eq!(map(&frame_at(100.05, 30.1)), a);
    assert_ne!(map(&frame_at(110.0, 30.0)), a, "10 m on");
    assert_ne!(map(&frame_at(100.0, 34.0)), a, "turned");
    // Its names are readable and inside.
    let n = a.names.first().expect("the village");
    assert!(n.font >= MIN_FONT_PX, "{n:?}");
    assert!(n.at[0] >= 0.0 && n.at[0] + n.at[2] <= W - 2.0 * PAD);
    // The largest map covers the one with a status row.
    let (big, small) = (largest_map(), map_points(body_height(true, true)));
    assert!(big[0] >= small[0] && big[1] >= small[1]);
}

/// Pictures only on a change, at most four a second; a new screen or a
/// message at once; a new screen is drawn until it is compiled.
#[test]
fn the_redraw_rule() {
    let v = full_view();
    let screens = NaviScreens::default();
    let mut r = Redraw::default();
    let ride = Urgent {
        screen: Some(NaviScreen::Ride),
        ..default()
    };
    assert!(!r.draw(0.0, 0), "nothing to draw yet");
    assert!(r.look(0.0, &ride));
    assert!(r.take(show(&v, &screens, ride.screen)));
    assert!(r.draw(0.0, 0));
    // The start is drawn for a while, then the screen rests.
    assert!(r.draw(1.9, 0));
    r.draw(2.1, 0);
    assert!(!r.draw(2.2, 0));
    assert!(r.look(2.3, &ride), "time to look");
    assert!(!r.look(2.4, &ride), "too soon");
    assert!(!r.take(show(&v, &screens, ride.screen)), "the same");
    assert!(!r.draw(2.4, 5), "other pipelines do not matter");
    // A message at once, for its frames only.
    let toast = Urgent {
        toast: Some("Dead end in 800 m".into()),
        ..ride.clone()
    };
    assert!(r.look(2.41, &toast));
    let mut t = show(&v, &screens, ride.screen);
    t.toast = toast.toast.clone();
    assert!(r.take(t));
    assert_eq!(
        [2.41, 2.42, 2.43].map(|s| r.draw(s, 0)),
        [true, true, false]
    );
    // A new screen: until its pipelines are there, not for ever.
    let map = Urgent {
        screen: Some(NaviScreen::Map),
        ..default()
    };
    assert!(r.look(3.0, &map));
    assert!(r.take(show(&v, &screens, map.screen)));
    for s in [3.0, 3.1, 3.2, 4.0] {
        assert!(r.draw(s, 1), "{s}");
    }
    assert!(!r.draw(4.1, 0), "compiled");
    assert_eq!(r.pictures, 3);
}
