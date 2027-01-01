//! The ride's HUD on a phone as the UI lays it out (spec 3.2 *The HUD on an
//! upright phone*): the status line's box, the navi, the exit keys and the
//! first-ride tip drawn by the real layout with the real font – every part
//! inside its box, none over another. The four bugs of 2026-12-23 were all
//! in the drawn tree while the pure rules were right.

use ocw_world::Route;

use super::*;
use crate::hud::{HudSmallText, HudTopPanel, PANEL_PAD, TopPanelWidth};
use crate::junction::KeyHint;
use crate::navi_config::NaviValue;
use crate::navi_screens::{
    Cell, FieldsPanel, NaviScreen, NaviScreens, ProfileBars, draw_screens, draw_top, update_screens,
};
use crate::status_line::{Field, HudStatus, Slot, StatusRow, rows_height};
use crate::touch_hud::{TipPanel, TouchHud, ZoneLabel};

/// The phones: CSS px and device pixels per CSS px.
const PHONES: [(f32, f32, f32); 4] = [
    (360.0, 640.0, 2.0),
    (390.0, 844.0, 3.0),
    (412.0, 915.0, 2.625),
    (430.0, 932.0, 3.0),
];

/// The ride screen in a window of `w` × `h` CSS px at `dpr`: the HUD, the
/// junction picker, the touch controls and the navi, with the real layout.
fn app(w: f32, h: f32, dpr: f32, view: RideView) -> App {
    app_with(w, h, dpr, view, |_| {})
}

/// [`app`] with the plugins `more` adds.
fn app_with(w: f32, h: f32, dpr: f32, view: RideView, more: impl FnOnce(&mut App)) -> App {
    let physical = UVec2::new((w * dpr).round() as u32, (h * dpr).round() as u32);
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        bevy::asset::AssetPlugin::default(),
        bevy::window::WindowPlugin {
            primary_window: Some(Window {
                resolution: bevy::window::WindowResolution::new(physical.x, physical.y)
                    .with_scale_factor_override(dpr),
                ..default()
            }),
            ..default()
        },
        bevy::input::InputPlugin,
        bevy::transform::TransformPlugin,
        bevy::image::ImagePlugin::default(),
        bevy::picking::DefaultPickingPlugins,
        bevy::text::TextPlugin,
        bevy::ui::UiPlugin,
        crate::font::UiFontPlugin,
        crate::console::ConsoleCorePlugin,
    ))
    .init_asset::<NaviMapMaterial>()
    .init_asset::<TextureAtlasLayout>()
    .insert_resource(view)
    .add_plugins((
        crate::hud::HudPlugin,
        crate::junction::JunctionPlugin,
        crate::touch_hud::TouchHudPlugin,
    ))
    .add_systems(
        Startup,
        (spawn_device, move |mut c: Commands| {
            // What the renderer would work out from the window.
            let mut camera = Camera::default();
            camera.computed.target_info = Some(bevy::camera::RenderTargetInfo {
                physical_size: physical,
                scale_factor: dpr,
            });
            c.spawn((Camera2d, camera));
        }),
    )
    // (The renderer's part: what is visible.)
    .add_systems(PreUpdate, |world: &mut World| {
        let mut q = world.query_filtered::<Entity, With<InheritedVisibility>>();
        let all: Vec<Entity> = q.iter(world).collect();
        for e in all {
            let v = if shown(world, e) {
                InheritedVisibility::VISIBLE
            } else {
                InheritedVisibility::HIDDEN
            };
            world.entity_mut(e).insert(v);
        }
    })
    .add_systems(
        Update,
        (
            fit_device.in_set(MapFitSet),
            update_screens,
            draw_screens,
            draw_top,
            update_map,
        )
            .chain(),
    );
    add_logic(&mut app);
    more(&mut app);
    app.finish();
    app
}

/// The recording clock takes the top right of a desktop capture. Adding
/// or removing the distance to go must not slide the panel over it for a
/// single frame (the motion check flagged both Wild transitions).
#[test]
fn wild_switch_places_the_new_status_line_on_the_same_frame() {
    use crate::hud::HudTopRight;
    for width in [1440.0, 1920.0] {
        let mut view = crate::status_line::tests::full_view();
        view.recording_s = Some(1.0);
        view.damage = None;
        let mut app = app(width, 900.0, 1.0, view);
        settle(&mut app);
        for wild in [true, false] {
            app.world_mut().resource_mut::<RideView>().wild = wild;
            app.update();
            let first = only::<HudTopPanel>(&mut app);
            let clock = only::<HudTopRight>(&mut app);
            settle(&mut app);
            let settled = only::<HudTopPanel>(&mut app);
            assert!(first.max.x <= clock.min.x, "{first:?} overlaps {clock:?}");
            assert!(
                (first.min.x - settled.min.x).abs() <= 1.0,
                "{width} wild={wild} {first:?} then {settled:?}"
            );
        }
    }
}

fn settle(app: &mut App) {
    for _ in 0..6 {
        app.update();
    }
}

/// Where a node is (UI px).
fn rect(c: &ComputedNode, t: &UiGlobalTransform) -> Rect {
    let k = c.inverse_scale_factor();
    Rect::from_center_size(t.translation * k, c.size() * k)
}

/// Whether nothing above hides the node (no renderer runs here that would
/// work it out).
fn shown(world: &World, e: Entity) -> bool {
    let mut at = Some(e);
    while let Some(e) = at {
        if world.get::<Visibility>(e) == Some(&Visibility::Hidden) {
            return false;
        }
        at = world.get::<ChildOf>(e).map(ChildOf::parent);
    }
    true
}

/// The boxes of the shown nodes with `C`.
fn boxes<C: Component + Clone>(app: &mut App) -> Vec<(C, Rect)> {
    let world = app.world_mut();
    let mut q = world.query::<(Entity, &C, &ComputedNode, &UiGlobalTransform)>();
    let world = app.world();
    q.iter(world)
        .filter(|(e, _, c, _)| shown(world, *e) && c.size().x > 0.5 && c.size().y > 0.5)
        .map(|(_, m, c, t)| (m.clone(), rect(c, t)))
        .collect()
}

fn only<C: Component>(app: &mut App) -> Rect {
    let world = app.world_mut();
    let mut q = world.query_filtered::<(&ComputedNode, &UiGlobalTransform), With<C>>();
    let (c, t) = q.single(world).unwrap();
    rect(c, t)
}

/// The texts below the shown nodes with `C`: the owner, what it says, its
/// box.
fn texts<C: Component>(app: &mut App) -> Vec<(Rect, String, Rect)> {
    let world = app.world_mut();
    let mut owners = world.query_filtered::<Entity, With<C>>();
    let owners: Vec<Entity> = owners.iter(world).collect();
    let mut out = Vec::new();
    for o in owners {
        let node = |w: &World, e: Entity| {
            let c = w.get::<ComputedNode>(e)?;
            let t = w.get::<UiGlobalTransform>(e)?;
            (shown(w, e) && c.size().x > 0.5).then(|| rect(c, t))
        };
        let Some(own) = node(world, o) else { continue };
        let mut stack = vec![o];
        while let Some(e) = stack.pop() {
            if let (Some(t), Some(r)) = (world.get::<Text>(e), node(world, e)) {
                let mut s = t.0.clone();
                for c in world.get::<Children>(e).iter().flat_map(|c| c.iter()) {
                    if let Some(span) = world.get::<TextSpan>(c) {
                        s.push_str(&span.0);
                    }
                }
                if !s.is_empty() {
                    out.push((own, s, r));
                }
            }
            stack.extend(world.get::<Children>(e).iter().flat_map(|c| c.iter()));
        }
    }
    out
}

fn inside(inner: Rect, outer: Rect, slack: f32) -> bool {
    inner.min.x >= outer.min.x - slack
        && inner.max.x <= outer.max.x + slack
        && inner.min.y >= outer.min.y - slack
        && inner.max.y <= outer.max.y + slack
}

fn over(a: Rect, b: Rect) -> bool {
    let i = a.intersect(b);
    i.width() > 0.5 && i.height() > 0.5
}

/// A road named `name` with `grade` everywhere.
fn road(name: &str, grade: f64) -> Route {
    let pts = (0..600)
        .map(|i| {
            let x = f64::from(i) * 20.0;
            [x, 3000.0 + x * grade, 0.0]
        })
        .collect();
    Route::from_points("road", name, pts, false, 6.0).unwrap()
}

/// The status line as drawn: every field in the panel, on its row's one
/// line, over no other, its text not cut; the panel as high as its rows.
fn check_status(app: &mut App, what: &str) {
    let panel = only::<HudTopPanel>(app);
    let width = app.world().resource::<TopPanelWidth>().0;
    let status = app.world().resource::<HudStatus>().clone();
    let line = status.line.as_ref().unwrap();
    let rows = status.rows.iter().filter(|r| !r.is_empty()).count();
    let slots = boxes::<Slot>(app);
    let shown: usize = status.rows.iter().map(Vec::len).sum();
    assert_eq!(slots.len(), shown, "{what}: {:?}", status.text);
    let room = Rect::from_corners(panel.min + PANEL_PAD, panel.max - PANEL_PAD);
    for (i, (s, r)) in slots.iter().enumerate() {
        assert!(
            inside(*r, room, 1.0),
            "{what}: {:?} {r:?} sticks out of {panel:?}: {:?}",
            s.field,
            status.text
        );
        for (o, q) in &slots[i + 1..] {
            assert!(!over(*r, *q), "{what}: {:?} over {:?}", s.field, o.field);
            // One line per row.
            if s.row == o.row && rows > 1 {
                assert!(
                    (r.center().y - q.center().y).abs() < 2.0,
                    "{what}: {:?} and {:?} on two lines: {:?}",
                    s.field,
                    o.field,
                    status.text
                );
            }
        }
    }
    for (own, t, r) in texts::<Slot>(app) {
        // (The damage icons' marks stand over their corner.)
        if t.chars().count() > 1 {
            assert!(inside(r, own, 1.0), "{what}: {t:?} is cut: {r:?} {own:?}");
        }
    }
    // As high as its rows (and the key lines below them).
    let below: f32 = boxes::<HudSmallText>(app)
        .iter()
        .map(|(_, r)| {
            assert!(inside(*r, room, 1.0), "{what}: the lines {r:?} {panel:?}");
            for (s, q) in &slots {
                assert!(!over(*r, *q), "{what}: the lines over {:?}", s.field);
            }
            r.max.y
        })
        .fold(0.0, f32::max);
    let want = if below > 0.0 {
        below + PANEL_PAD - panel.min.y
    } else {
        2.0 * PANEL_PAD + rows_height(line, &status.rows, width - 2.0 * PANEL_PAD)
    };
    assert!(
        (panel.height() - want).abs() < 3.0,
        "{what}: {} high, its rows {want}: {:?}",
        panel.height(),
        status.text
    );
    assert_eq!(boxes::<StatusRow>(app).len(), rows, "{what}");
}

/// No text on the screen says "-0" or "-0.0".
fn no_minus_zero(app: &mut App, what: &str) {
    for (_, t, _) in texts::<HudTopPanel>(app)
        .into_iter()
        .chain(texts::<Cell>(app))
    {
        let zero = t.split_whitespace().any(|w| {
            w.strip_prefix('-')
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| matches!(c, '0' | '.')))
        });
        assert!(!zero, "{what}: {t:?}");
    }
}

/// Regression (2026-12-23, "-0 °C" on a phone): what rounds to zero shows no
/// minus in the status line and on every screen of the navi, in both units.
#[test]
fn nothing_says_minus_zero() {
    let mut view = crate::status_line::tests::full_view();
    view.route = road("track", -0.0004);
    view.climbing_m = Some(-0.0);
    view.riders[0].power_w = -0.3;
    if let Some(p) = &mut view.position {
        p.2 = -0.1;
    }
    let mut app = app(430.0, 932.0, 3.0, view);
    let mut fields = 0;
    for (units, temperature) in [(Units::Metric, -0.4), (Units::Imperial, -18.0)] {
        *app.world_mut().resource_mut::<Units>() = units;
        let w = &mut app.world_mut().resource_mut::<RideView>().weather;
        w.as_mut().unwrap().state.temperature_c = temperature;
        for some in NaviValue::ALL.chunks(8) {
            let words: Vec<_> = some.iter().map(|v| v.word()).collect();
            app.world_mut()
                .resource_mut::<NaviScreens>()
                .configure(|c| c.set_fields(NaviScreen::Ride, &words.join(", ")))
                .unwrap();
            app.world_mut()
                .resource_mut::<NaviScreens>()
                .choose(NaviScreen::Ride);
            settle(&mut app);
            no_minus_zero(&mut app, &format!("{units:?}"));
            fields += boxes::<Cell>(&mut app).len();
        }
    }
    assert!(fields >= 2 * NaviValue::ALL.len() - 8, "{fields} fields");
    let line = app.world().resource::<HudStatus>().line.clone().unwrap();
    assert_eq!(line.get(Field::Grade).unwrap().value, "0.0");
}

/// Regression (2026-12-23, pictures of an iPhone 430 px wide): on a road
/// named "track" the ride time stood on a third line, half below the box –
/// the box was exactly as wide as its row, and the layout broke the row.
/// Phones upright, road names short and long, metric and imperial, hours,
/// steep downhill, four digits of watts, damage on and off, a strap or none.
#[test]
fn the_status_box_holds_what_it_shows() {
    let names = [
        "track",
        "Ada",
        "K 9",
        "Hauptstrasse",
        "Adlerkreisel",
        "Bahnhofstrasse",
        "Route de l'Envalira",
        "Carretera General del Norte de Tenerife",
    ];
    // Ride time, gradient, power, speed, cadence, heart rate, damage.
    let rides = [
        (178.0, 0.015, 400.0, 12.1, 90.0, None, false),
        (180.0, 0.076, 400.0, 4.25, 90.0, None, true),
        (3780.0, -0.125, 1250.0, 22.0, 118.0, Some(188.0), true),
        (36_120.0, 0.0, 0.0, 0.0, 0.0, Some(62.0), false),
    ];
    for (w, h, dpr) in PHONES {
        let mut app = app(w, h, dpr, crate::status_line::tests::full_view());
        *app.world_mut().resource_mut::<TouchHud>() = touch_hud(true, false);
        settle(&mut app);
        for name in names {
            for (time, grade, power, speed, cadence, heart, damage) in rides {
                for units in [Units::Metric, Units::Imperial] {
                    let mut v = crate::status_line::tests::full_view();
                    v.route = road(name, grade);
                    v.elapsed_s = time;
                    v.riders[0].power_w = power;
                    v.riders[0].state.speed = speed;
                    v.riders[0].cadence_rpm = Some(cadence);
                    v.riders[0].heart_rate_bpm = heart;
                    if !damage {
                        v.damage = None;
                    }
                    *app.world_mut().resource_mut::<RideView>() = v;
                    *app.world_mut().resource_mut::<Units>() = units;
                    app.update();
                    app.update();
                    let what = format!("{w}×{h} {name:?} {time} s {units:?}");
                    check_status(&mut app, &what);
                    let rows = app.world().resource::<HudStatus>().rows.clone();
                    assert_eq!(rows.len(), 2, "{what}");
                    for f in [Field::Weather, Field::Wind, Field::Speed, Field::Power] {
                        assert!(rows[0].contains(&f), "{what}: {f:?} has room");
                    }
                    for f in [Field::Road, Field::Grade] {
                        assert!(rows[1].contains(&f), "{what}: {f:?} has room");
                    }
                }
            }
        }
    }
}

/// The desktop's one row has the same sums: it breaks only where the rule
/// says so, at every window width.
#[test]
fn the_desktop_status_box_holds_its_row() {
    for (w, h) in [
        (1280.0, 720.0),
        (1366.0, 768.0),
        (1920.0, 1080.0),
        (2560.0, 1440.0),
    ] {
        let mut app = app(w, h, 1.0, crate::status_line::tests::full_view());
        settle(&mut app);
        for name in ["track", "Adlerkreisel", "Carretera General del Norte"] {
            for power in [90.0, 245.0, 1250.0] {
                let mut v = crate::status_line::tests::full_view();
                v.route = road(name, 0.031);
                v.riders[0].power_w = power;
                *app.world_mut().resource_mut::<RideView>() = v;
                for _ in 0..4 {
                    app.update();
                }
                check_status(&mut app, &format!("{w}×{h} {name:?} {power} W"));
            }
        }
    }
}

/// The navi's device, the picker's exits, the touch controls as a phone has
/// them: `touch` – steered by touch, else with a keyboard.
fn touch_hud(touch: bool, tip: bool) -> TouchHud {
    TouchHud {
        shown: touch,
        no_keyboard: touch,
        buttons: touch,
        zone_top: 0.25,
        zone_bottom: 0.75,
        power: touch.then_some((0.25, 0.75)),
        tip: (touch && tip).then(|| {
            "Sides: steer \u{2013} top: faster \u{2013} bottom: slower \u{2013} two fingers: camera"
                .to_string()
        }),
        ..default()
    }
}

/// Regression (2026-12-23): on an upright phone the Climb screen's third
/// value was cut off at the device's lower edge. Every field screen at every
/// phone, both ways round, steered by touch or with a keyboard, at a
/// junction and between two: every value and the profile whole and inside
/// the device; where the navi shows on Climb, the way and the time to the
/// top are there.
#[test]
fn no_navi_screen_is_cut_on_a_phone() {
    let eight = NaviValue::ALL[..8]
        .iter()
        .map(|v| v.word())
        .collect::<Vec<_>>()
        .join(", ");
    let mut seen = 0;
    let mut climbs = 0;
    let sizes = PHONES
        .into_iter()
        .chain([(320.0, 568.0, 2.0), (375.0, 667.0, 2.0)])
        .flat_map(|(w, h, d)| [(w, h, d), (h, w, d)]);
    for (w, h, dpr) in sizes {
        let mut view = crate::status_line::tests::full_view();
        view.route = crate::navi_screens::tests::climb_route(2000.0, 0.076);
        view.riders[0].state.distance = 1200.0;
        let mut app = app(w, h, dpr, view);
        app.world_mut()
            .resource_mut::<NaviScreens>()
            .configure(|c| c.set_fields(NaviScreen::Ride, &eight))
            .unwrap();
        for touch in [true, false] {
            for junction in [false, true] {
                *app.world_mut().resource_mut::<TouchHud>() = touch_hud(touch, false);
                app.world_mut().resource_mut::<RideView>().junction =
                    junction.then(|| tests::junction_view(90.0, 0));
                for screen in [NaviScreen::Climb, NaviScreen::Ride, NaviScreen::Totals] {
                    app.world_mut().resource_mut::<NaviScreens>().choose(screen);
                    settle(&mut app);
                    settle(&mut app);
                    let what = format!("{w}×{h} touch {touch} junction {junction} {screen:?}");
                    if app.world().resource::<NaviMapInfo>().rect.is_none() {
                        continue;
                    }
                    seen += 1;
                    let device = only::<Device>(&mut app);
                    let panel = only::<FieldsPanel>(&mut app);
                    assert!(inside(panel, device, 0.5), "{what}: {panel:?} {device:?}");
                    let cells = boxes::<Cell>(&mut app);
                    assert!(!cells.is_empty(), "{what}");
                    for (c, r) in &cells {
                        assert!(inside(*r, panel, 0.5), "{what}: {} {r:?} {panel:?}", c.0);
                    }
                    let said = texts::<Cell>(&mut app);
                    for (own, t, r) in &said {
                        assert!(inside(*r, *own, 1.0), "{what}: {t:?} {r:?} in {own:?}");
                    }
                    if screen == NaviScreen::Climb {
                        climbs += 1;
                        for name in ["To the top", "Top in"] {
                            assert!(
                                said.iter().any(|(_, t, _)| t.starts_with(name)),
                                "{what}: {name}: {said:?}"
                            );
                        }
                        let bars = only::<ProfileBars>(&mut app);
                        assert!(inside(bars, panel, 0.5), "{what}: {bars:?} {panel:?}");
                    }
                }
            }
        }
    }
    assert!(seen >= 20 && climbs >= 8, "{seen} screens, {climbs} climbs");
}

/// Regression (2026-12-23): the navi lay over "Del/Q < exit > PgDn/E" at a
/// junction on an upright phone. Without a keyboard the exit keys are not
/// drawn, also while the touch hints are off; with one they and the navi
/// (or its slim bar) stand apart.
#[test]
fn the_exit_keys_and_the_navi_stand_apart() {
    let mut both = 0;
    let sizes = PHONES
        .into_iter()
        .flat_map(|(w, h, d)| [(w, h, d), (h, w, d)])
        .chain([(1280.0, 720.0, 1.0), (1920.0, 1080.0, 1.0)]);
    for (w, h, dpr) in sizes {
        let mut view = crate::status_line::tests::full_view();
        view.junction = Some(tests::junction_view(90.0, 0));
        let mut app = app(w, h, dpr, view);
        for (shown, no_keyboard) in [(true, true), (false, true), (false, false)] {
            *app.world_mut().resource_mut::<TouchHud>() = TouchHud {
                shown,
                no_keyboard,
                ..touch_hud(shown, false)
            };
            settle(&mut app);
            settle(&mut app);
            let what = format!("{w}×{h} touch {shown} no keyboard {no_keyboard}");
            let hint = boxes::<KeyHint>(&mut app);
            assert_eq!(hint.is_empty(), no_keyboard, "{what}: {hint:?}");
            let info = app.world().resource::<NaviMapInfo>().clone();
            for (_, r) in &hint {
                if info.rect.is_some() {
                    both += 1;
                    let device = only::<Device>(&mut app);
                    assert!(!over(*r, device), "{what}: {r:?} under {device:?}");
                }
                if let Some(b) = info.bar {
                    assert!(!over(*r, b.fit.rect), "{what}: {r:?} under {b:?}");
                }
            }
        }
    }
    assert!(both >= 6, "{both} with both");
}

/// Regression (2026-12-23): the first-ride tip lay over the *faster* zone's
/// own mark. On every phone, both ways round and for either hand, the tip
/// is clear of both marks, the status box, the buttons and the chevrons, in
/// the upper half.
#[test]
fn the_tip_is_clear_of_the_zone_marks() {
    for (w, h, dpr) in PHONES
        .into_iter()
        .flat_map(|(w, h, d)| [(w, h, d), (h, w, d)])
    {
        for left_handed in [false, true] {
            let mut app = app(w, h, dpr, crate::status_line::tests::full_view());
            *app.world_mut().resource_mut::<TouchHud>() = TouchHud {
                left_handed,
                ..touch_hud(true, true)
            };
            settle(&mut app);
            settle(&mut app);
            let what = format!("{w}×{h} left-handed {left_handed}");
            let ui = app.world().resource::<crate::hud_fit::HudLayout>().ui_px;
            let tip = only::<TipPanel>(&mut app);
            assert!(tip.height() > 20.0, "{what}: {tip:?}");
            assert!(tip.max.y <= ui.y * 0.5, "{what}: over the rider {tip:?}");
            let marks = boxes::<ZoneLabel>(&mut app);
            assert_eq!(marks.len(), 2, "{what}");
            for (_, m) in &marks {
                assert!(!over(tip, *m), "{what}: {tip:?} over the mark {m:?}");
            }
            let panel = only::<HudTopPanel>(&mut app);
            assert!(!over(tip, panel), "{what}: {tip:?} {panel:?}");
            let k = app.world().resource::<UiScale>().0;
            let layout = app.world().resource::<crate::touch_hud::TouchLayout>();
            for [x, y, bw, bh] in layout.chevrons.iter().chain(&layout.buttons) {
                let b = Rect::new(x / k, y / k, (x + bw) / k, (y + bh) / k);
                assert!(!over(tip, b), "{what}: {tip:?} {b:?}");
            }
            if let Some([x, y, bw, bh]) = layout.banner {
                let b = Rect::new(x / k, y / k, (x + bw) / k, (y + bh) / k);
                assert!(!over(tip, b), "{what}: the banner {tip:?} {b:?}");
                for z in &layout.zone_bands {
                    let z = Rect::new(z[0] / k, z[1] / k, (z[0] + z[2]) / k, (z[1] + z[3]) / k);
                    assert!(!over(b, z), "{what}: the banner on the mark {b:?} {z:?}");
                }
            }
        }
    }
}

/// Regression (2026-12-23): the page's *Devices* button lay over the right
/// steering arrow and the junction's arrows of a phone. It has a slot in the
/// button row now: on every phone from 320 px, both ways round, with and
/// without a notch and for either hand, the slot is clear of the status box,
/// the top-right column, the tip, power marks and chevrons and inside the
/// screen. The row's own buttons stay in place, frame after frame, even
/// when the status box had to make room.
#[test]
fn the_pages_buttons_stand_clear_in_the_row() {
    use crate::hud::HudTopRight;
    let mut moved = 0;
    let mut compact = 0;
    for (w, h, dpr) in PHONES
        .into_iter()
        .chain([(320.0, 568.0, 2.0)])
        .flat_map(|(w, h, d)| {
            // Upright, sideways, sideways between a notch and its mirror.
            [(w, h, d), (h, w, d), (h - 118.0, w - 21.0, d)]
        })
    {
        for left_handed in [false, true] {
            let what = format!("{w}×{h} left-handed {left_handed}");
            let mut app = app(w, h, dpr, crate::status_line::tests::full_view());
            let hud = |devices| TouchHud {
                left_handed,
                console: Some(false),
                devices,
                here: devices,
                ..touch_hud(true, true)
            };
            *app.world_mut().resource_mut::<TouchHud>() = hud(false);
            settle(&mut app);
            settle(&mut app);
            let row = |app: &App| {
                let l = app.world().resource::<crate::touch_hud::TouchLayout>();
                (l.buttons.clone(), l.console)
            };
            let (before, panel_before) = (row(&app), only::<HudTopPanel>(&mut app));
            *app.world_mut().resource_mut::<TouchHud>() = hud(true);
            settle(&mut app);
            settle(&mut app);
            for _ in 0..4 {
                assert_eq!(row(&app), before, "{what}: the row moved");
                app.update();
            }
            let k = app.world().resource::<UiScale>().0;
            let ui = app.world().resource::<crate::hud_fit::HudLayout>().ui_px;
            let layout = app
                .world()
                .resource::<crate::touch_hud::TouchLayout>()
                .clone();
            let in_ui =
                |[x, y, bw, bh]: [f32; 4]| Rect::new(x / k, y / k, (x + bw) / k, (y + bh) / k);
            let panel = only::<HudTopPanel>(&mut app);
            let column = only::<HudTopRight>(&mut app);
            let tip = only::<TipPanel>(&mut app);
            let marks = texts::<ZoneLabel>(&mut app);
            assert_eq!(marks.len(), 2, "{what}");
            // The phone-view control stands below the fifth button.
            let here = in_ui(layout.here.expect("a location button"));
            let y = here.max.y.max(panel.max.y) + crate::touch_hud::CORNER_GAP_PX / k;
            let phone = Rect::new(here.min.x, y, here.max.x, y + here.height());
            for (_, _, mark) in &marks {
                assert!(
                    !over(phone, *mark),
                    "{what}: {phone:?} over the mark {mark:?}"
                );
            }
            for slot in [layout.devices, layout.here] {
                let slot = in_ui(slot.expect("a slot"));
                assert!((slot.width() * k - 48.0).abs() < 0.1, "{what}: {slot:?}");
                assert!(
                    slot.min.x >= 0.0 && slot.max.x <= ui.x && slot.max.y <= ui.y,
                    "{what}: {slot:?} of {ui}"
                );
                assert!(
                    !over(slot, panel),
                    "{what}: {slot:?} over the status box {panel:?}"
                );
                assert!(
                    panel.min.x >= 0.0 && panel.max.x <= ui.x,
                    "{what}: {panel:?}"
                );
                assert!(!over(slot, column), "{what}: {slot:?} {column:?}");
                assert!(!over(panel, column), "{what}: {panel:?} {column:?}");
                assert!(!over(slot, tip), "{what}: {slot:?} over the tip {tip:?}");
                for (_, _, mark) in &marks {
                    assert!(
                        !over(slot, *mark),
                        "{what}: {slot:?} over the mark {mark:?}"
                    );
                }
                for b in layout
                    .buttons
                    .iter()
                    .chain(&layout.console)
                    .chain(&layout.chevrons)
                {
                    assert!(!over(slot, in_ui(*b)), "{what}: {slot:?} {b:?}");
                }
            }
            if marks.iter().any(|(_, label, _)| label == "▲") {
                compact += 1;
                app.world_mut().resource_mut::<TouchHud>().here = false;
                settle(&mut app);
                assert!(
                    texts::<ZoneLabel>(&mut app)
                        .iter()
                        .any(|(_, label, _)| label == "▲ faster"),
                    "{what}: the caption did not return"
                );
            }
            moved += usize::from((panel.min - panel_before.min).length() > 1.0);
        }
    }
    assert!(compact >= 2, "the small phone never needed the short mark");
    assert!(
        moved >= 2,
        "the status box never had to make room ({moved})"
    );
}

/// Nothing covers the choice at a junction (spec 2.2.1).
#[path = "junction_clear_tests.rs"]
mod junction_clear_tests;

/// The coordinates and the performance graph (user, 2026-12-29).
#[path = "gps_graph_tests.rs"]
mod gps_graph_tests;
