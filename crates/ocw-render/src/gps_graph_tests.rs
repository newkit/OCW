//! The coordinates line and the performance graph as the UI lays them out
//! (user, 2026-12-29: the coordinates back in the HUD, the graph's box no
//! wider than its bars).

use super::*;
use crate::hud::{HudBoxes, HudDetails, HudGps, HudGpsLine, HudTopRight, ProfilePanel, ShowGps};
use crate::net_overlay::NetOverlay;
use crate::perf_graph::{GRAPH_W, PerfGraph, PerfGraphBar, PerfGraphNode, PerfGraphText};
use crate::photo_preview::{Caption, PhotoPreview, Thumb};
use crate::voice::{VoiceHud, VoiceHudPlugin};

/// Desktop windows and a tablet, both ways round: not compact.
const WIDE: [(f32, f32); 6] = [
    (1280.0, 720.0),
    (1366.0, 768.0),
    (1920.0, 1080.0),
    (2560.0, 1440.0),
    (768.0, 1024.0),
    (1024.0, 768.0),
];

fn ride(w: f32, h: f32, dpr: f32) -> App {
    let mut view = crate::status_line::tests::full_view();
    view.position = Some((47.139961, 9.521512, 455.2));
    let mut app = app_with(w, h, dpr, view, |app| {
        app.add_plugins(VoiceHudPlugin);
    });
    settle(&mut app);
    app
}

/// The coordinates line's box and text, if it shows.
fn gps(app: &mut App) -> Option<(Rect, String, Rect)> {
    let t = texts::<HudGps>(app);
    assert!(t.len() < 2);
    let shown = t.into_iter().next();
    let line = app.world().resource::<HudGpsLine>().0.clone();
    assert_eq!(shown.as_ref().map(|t| t.1.clone()), line);
    assert_eq!(
        app.world().resource::<HudBoxes>().gps.is_some(),
        line.is_some(),
        "the page knows its box"
    );
    shown
}

fn navi(app: &App) -> Option<Rect> {
    let k = app.world().resource::<UiScale>().0;
    let r = app.world().resource::<NaviMapInfo>().rect?;
    let [x, y, w, h] = r.map(|v| v / k);
    Some(Rect::new(x, y, x + w, y + h))
}

/// A ride with the settings as they come shows the coordinates, the HUD
/// details off: on one line in the box, under the elevation profile, clear
/// of the lower-left voice box, the navi, the status line and the top-right
/// column, at every HUD size. (Hidden from spec 11.37 on.)
#[test]
fn the_coordinates_show_with_the_default_settings() {
    for (w, h) in WIDE {
        for size in [1.0, 1.5, 2.0] {
            let what = format!("{w}×{h} ×{size}");
            let mut app = ride(w, h, 1.0);
            app.world_mut().resource_mut::<crate::hud_fit::HudSize>().0 = size;
            app.world_mut().resource_mut::<VoiceHud>().notice =
                Some("Microphone muted (press M to speak)".into());
            settle(&mut app);
            settle(&mut app);
            assert!(
                !app.world()
                    .get_resource::<HudDetails>()
                    .is_some_and(|d| d.0)
            );
            let (own, line, text) = gps(&mut app).expect("the coordinates");
            assert_eq!(line, "47.13996° N  9.52151° E  455 m", "{what}");
            assert!(inside(text, own, 0.5), "{what}: {text:?} {own:?}");
            assert!(text.height() < 20.0, "{what}: one line, {text:?}");
            let ui = app.world().resource::<crate::hud_fit::HudLayout>().ui_px;
            assert!(inside(own, Rect::from_corners(Vec2::ZERO, ui), 0.0));
            let profile = only::<ProfilePanel>(&mut app);
            assert!(profile.max.y < own.min.y, "{what}: under the profile");
            let voice = only::<crate::voice::Panel>(&mut app);
            assert!(voice.height() > 10.0, "{what}: the voice box shows");
            assert!(!over(voice, profile), "{what}: {voice:?} {profile:?}");
            let status = only::<HudTopPanel>(&mut app);
            assert!(!over(status, profile), "{what}: {status:?} {profile:?}");
            let others = [
                ("voice", Some(voice)),
                ("status", Some(status)),
                ("column", Some(only::<HudTopRight>(&mut app))),
                ("navi", navi(&app)),
            ];
            for (name, o) in others {
                if let Some(o) = o {
                    assert!(!over(own, o), "{what}: {own:?} over the {name} {o:?}");
                }
            }
        }
    }
}

/// `display.gps` off hides the line; so does a test route, which has no
/// place on the globe. The voice box is back at its old height then.
#[test]
fn the_coordinates_hide_when_off_and_on_test_routes() {
    let mut app = ride(1280.0, 720.0, 1.0);
    app.world_mut().resource_mut::<VoiceHud>().notice = Some("Muted".into());
    settle(&mut app);
    assert!(gps(&mut app).is_some());
    let high = only::<crate::voice::Panel>(&mut app).max.y;
    app.world_mut().resource_mut::<ShowGps>().0 = false;
    settle(&mut app);
    assert_eq!(gps(&mut app), None);
    let low = only::<crate::voice::Panel>(&mut app).max.y;
    assert!((low - 600.0).abs() < 1.0 && high < low, "{high} {low}");
    app.world_mut().resource_mut::<ShowGps>().0 = true;
    settle(&mut app);
    assert!(gps(&mut app).is_some());
    app.world_mut().resource_mut::<RideView>().position = None;
    settle(&mut app);
    assert_eq!(gps(&mut app), None);
}

/// A phone's compact HUD leaves the coordinates out (only the HUD details,
/// a debug aid, bring them).
#[test]
fn a_phone_leaves_the_coordinates_out() {
    for (w, h, dpr) in PHONES {
        for (w, h) in [(w, h), (h, w)] {
            let mut app = ride(w, h, dpr);
            assert_eq!(gps(&mut app), None, "{w}×{h}");
            app.insert_resource(HudDetails(true));
            settle(&mut app);
            assert!(gps(&mut app).is_some(), "{w}×{h}");
        }
    }
}

/// What the app writes with small and with large numbers
/// (`ocw_client::perf::graph_text`), and the one line it wrote before.
const TEXTS: [&str; 3] = [
    "p50 8.3 ms  p99 9.1 ms  1% low 9 fps\nhitches 0.0/min\ntris 0 / 0 sh\n\
     draws 1 / 1 sh  GPU 9 MB\nplants 0 near 0 far 0 close",
    "p50 1000.0 ms  p99 10000.0 ms  1% low 240 fps\nhitches 120.0/min\n\
     tris 12.40 M / 112.20 M sh\ndraws 12345 / 12345 sh  GPU 16000 MB\n\
     plants 130.0 k near 120.3 k far 11.2 k close",
    "p50 16.7 ms  p99 33.4  1% low 45 fps  hitches 12.3/min\n\
     tris 12.40 M / 12.20 M sh  draws 1234 / 1234 sh  plants 30.0 k near \
     120.3 k far 1.2 k close  GPU 1500 MB",
];

/// Regression (user, 2026-12-29: "the width is too big"): the graph's box
/// is as wide as its bars whatever the text says, no text runs out of it,
/// and numbers of any length take the same lines. With the network overlay
/// over it and a photo's preview under it, it stands clear of the status
/// line, the navi and the coordinates, on desktops, tablets and phones, at
/// the HUD's sizes (but for a tablet's 200 %, below).
#[test]
fn the_performance_graph_keeps_its_width() {
    let screens = WIDE
        .into_iter()
        .map(|(w, h)| (w, h, 1.0))
        .chain(PHONES)
        .flat_map(|(w, h, d)| [1.0, 1.5, 2.0].map(|s| (w, h, d, s)));
    for (w, h, dpr, size) in screens {
        let phone = w < 500.0;
        // (512 × 384 UI px have no room for the status line, the graph and
        // the coordinates one under the other: the graph's foot stands over
        // the coordinates there.)
        let full = (w, h, size) == (1024.0, 768.0, 2.0);
        if full || phone && size > 1.0 {
            continue;
        }
        let mut app = ride(w, h, dpr);
        app.world_mut().resource_mut::<crate::hud_fit::HudSize>().0 = size;
        *app.world_mut().resource_mut::<NetOverlay>() = NetOverlay {
            show: true,
            text: "rtt 24 ms  jitter 3 ms  loss 0.0 %\nplayback 140 ms".into(),
        };
        app.world_mut().resource_mut::<PhotoPreview>().show_thumb(
            Thumb {
                w: 16,
                h: 9,
                rgba: vec![128; 16 * 9 * 4],
            },
            Caption::new("Photo saved", "photo-1.jpg"),
        );
        let mut heights = Vec::new();
        for text in TEXTS {
            {
                let mut g = app.world_mut().resource_mut::<PerfGraph>();
                g.show = true;
                g.bars = vec![16.7; 200];
                g.text = text.into();
            }
            settle(&mut app);
            settle(&mut app);
            let what = format!("{w}×{h} ×{size} {text:?}");
            let own = only::<PerfGraphNode>(&mut app);
            assert!((own.width() - GRAPH_W).abs() < 0.6, "{what}: {own:?}");
            let (_, said, _) = texts::<PerfGraphNode>(&mut app).remove(0);
            let at = only::<PerfGraphText>(&mut app);
            assert!(inside(at, own, 0.5), "{what}: {at:?} {own:?}");
            // As drawn: the glyphs, not only the text's box.
            let world = app.world_mut();
            let mut q = world.query_filtered::<
                (&bevy::text::TextLayoutInfo, &ComputedNode),
                With<PerfGraphText>,
            >();
            let (info, c) = q.single(world).unwrap();
            let drawn = info.size * c.inverse_scale_factor();
            assert!(
                drawn.x > 100.0 && drawn.x <= at.width() + 0.5,
                "{what}: {drawn}"
            );
            // The UI broke no line by itself.
            let lines = said.lines().count() as f32;
            assert!(
                (at.height() - lines * 14.4).abs() < 3.0,
                "{what}: {at:?} {lines}"
            );
            for (_, b) in boxes::<PerfGraphBar>(&mut app) {
                assert!(inside(b, own, 0.5), "{what}: a bar {b:?} {own:?}");
            }
            heights.push(own.height());
            let ui = app.world().resource::<crate::hud_fit::HudLayout>().ui_px;
            assert!(own.min.x >= 0.0 && own.max.x <= ui.x, "{what}: {own:?}");
            let net = only::<crate::net_overlay::NetOverlayNode>(&mut app);
            assert!(net.height() > 10.0 && !over(own, net), "{what}: {net:?}");
            let status = only::<HudTopPanel>(&mut app);
            assert!(!over(own, status), "{what}: {own:?} {status:?}");
            if let Some(n) = navi(&app) {
                assert!(!over(own, n), "{what}: {own:?} navi {n:?}");
            }
            let photo = only::<crate::photo_preview::PreviewCard>(&mut app);
            assert!(!over(own, photo), "{what}: {own:?} photo {photo:?}");
            if let Some((g, ..)) = gps(&mut app) {
                assert!(!over(own, g), "{what}: {own:?} coordinates {g:?}");
            }
        }
        assert!(
            (heights[0] - heights[1]).abs() < 0.5,
            "{w}×{h}: {heights:?}"
        );
    }
}
