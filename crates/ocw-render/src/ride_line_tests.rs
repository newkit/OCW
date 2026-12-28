//! The line of a planned ride whose room is open (spec 3.2.8 stage 9) in the
//! whole ride's HUD with the real layout: it lies on nothing that is drawn,
//! never on the junction choice, whatever the window.

use super::*;
use crate::ride_line::{LineRoot, RideLineBoxes, RideLineText, RideLineView};

/// Desktop windows from 4:3 to 21:9, small and narrow ones.
const WINDOWS: [(f32, f32); 10] = [
    (1024.0, 768.0),
    (1600.0, 1200.0),
    (1280.0, 720.0),
    (1920.0, 1080.0),
    (2560.0, 1080.0),
    (3440.0, 1440.0),
    (800.0, 600.0),
    (720.0, 1080.0),
    (600.0, 900.0),
    (480.0, 800.0),
];

fn line(join: bool, finger: bool) -> RideLineView {
    RideLineView(Some(RideLineText {
        title: "Tuesday ride over the three passes …".into(),
        says: "The room is open, it starts in 14 min.".into(),
        join: join.then(|| "Join".into()),
        away: if join { "Not now" } else { "OK" }.into(),
        keys: if finger {
            Default::default()
        } else {
            ["Select + A".into(), "Select + B".into()]
        },
        finger,
    }))
}

/// Everything drawn on the window that the line lies on (UI px), and its own
/// box while it is seen.
fn under(app: &mut App) -> (Option<Rect>, Vec<String>) {
    let world = app.world_mut();
    let Ok(root) = world
        .query_filtered::<Entity, With<LineRoot>>()
        .single(world)
    else {
        return (None, Vec::new());
    };
    let own = family(world, root);
    let mut q = world.query::<(
        Entity,
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
    )>();
    let (_, c, t, v) = q.get(world, root).unwrap();
    if !v.get() || c.is_empty() {
        return (None, Vec::new());
    }
    let r = rect(c, t);
    // (The veil of the workout, of the warnings: the whole window.)
    let area = {
        let k = world.resource::<UiScale>().0;
        let mut w = world.query::<&Window>();
        let w = w.single(world).unwrap();
        Vec2::new(w.width(), w.height()) / k
    };
    let bad = q
        .iter(world)
        .filter(|(e, c, _, v)| {
            let says = |e: Entity| {
                world.get::<Text>(e).is_some_and(|t| !t.0.is_empty())
                    || world.get::<TextSpan>(e).is_some_and(|t| !t.0.is_empty())
            };
            let paints = world
                .get::<BackgroundColor>(*e)
                .is_some_and(|b| b.0.alpha() > 0.0)
                || world.get::<ImageNode>(*e).is_some()
                || world.get::<Text>(*e).is_some() && family(world, *e).into_iter().any(says);
            let k = c.inverse_scale_factor();
            let whole = (c.size() * k / area).min_element() > 0.97;
            v.get() && !c.is_empty() && !own.contains(e) && !whole && paints
        })
        .filter(|(_, c, t, _)| over(rect(c, t), r))
        .map(|(e, c, t, _)| {
            format!(
                "{e} {:?} at {:?}, {:?}",
                world.get::<Name>(e),
                rect(c, t),
                world.get::<Text>(e).map(|t| t.0.clone())
            )
        })
        .collect();
    (Some(r), bad)
}

fn long(app: &mut App) {
    for _ in 0..80 {
        app.update();
    }
}

/// In a ride, beside the junction choice and without one, by touch and with
/// keys, with and without *Join*: seen in every window, whole, on nothing.
#[test]
fn the_line_lies_on_nothing_in_a_ride() {
    for (i, (w, h)) in WINDOWS.into_iter().enumerate() {
        let mut app = full_app(w, h, 1.0);
        for case in 0..6 {
            let touch = case % 2 == 1;
            let join = case < 4;
            let exits = 2 + (case + i) % 5;
            let what = format!("{w}×{h} touch {touch} join {join} {exits} exits");
            *app.world_mut().resource_mut::<TouchHud>() = touch_hud(touch, touch);
            app.insert_resource(line(join, touch));
            app.world_mut().resource_mut::<RideView>().junction = None;
            long(&mut app);
            let (at, bad) = under(&mut app);
            assert!(bad.is_empty(), "{what}: {bad:#?}");
            let at = at.unwrap_or_else(|| panic!("{what}: not seen"));
            let k = app.world().resource::<UiScale>().0;
            assert!(
                at.min.min_element() >= 0.0 && at.max.x * k <= w && at.max.y * k <= h,
                "{what}: {at:?}"
            );
            let boxes = *app.world().resource::<RideLineBoxes>();
            assert_eq!(boxes.join.is_some(), join, "{what}");
            let away = boxes.away.expect("its button");
            if touch {
                for b in boxes.join.into_iter().chain([away]) {
                    assert!(b.size().min_element() >= 47.0, "{what}: {b:?}");
                }
            }
            // The choice comes: the line is off it from the first frame.
            app.world_mut().resource_mut::<RideView>().junction = Some(junction(exits));
            for n in 0..80 {
                app.update();
                // (The fan itself comes a frame or two after its junction.)
                let world = app.world_mut();
                let seen = world
                    .query_filtered::<&InheritedVisibility, With<Overlay>>()
                    .single(world)
                    .is_ok_and(|v| v.get());
                let fan = app.world().resource::<JunctionBox>().rect;
                let Some(fan) = fan.filter(|_| seen) else {
                    assert!(n < 3, "{what}, frame {n}: no fan");
                    continue;
                };
                let (bad, _) = over_the_choice(&mut app);
                assert!(bad.is_empty(), "{what}, frame {n}: {bad:#?}");
                if let Some(b) = app.world().resource::<RideLineBoxes>().body {
                    let i = b.intersect(fan);
                    assert!(i.width() < 1.0 || i.height() < 1.0, "{what}: {b:?} {fan:?}");
                }
            }
            let (seen, bad) = under(&mut app);
            assert!(bad.is_empty(), "{what}, at the junction: {bad:#?}");
            // (On a narrow window by touch it may wait until the junction is
            // past.)
            assert!(
                seen.is_some() || w < 700.0,
                "{what}: not seen at the junction"
            );
        }
    }
}

/// Phones and everything the HUD has at once: seen or not, never on
/// anything; once there is room it is seen.
#[test]
fn without_room_the_line_waits() {
    for (w, h, dpr) in sizes() {
        let what = format!("{w}×{h}");
        let mut app = full_app(w, h, dpr);
        *app.world_mut().resource_mut::<TouchHud>() = touch_hud(true, true);
        app.insert_resource(line(true, true));
        with_everything_on(&mut app);
        app.world_mut().resource_mut::<RideView>().junction = Some(junction(4));
        long(&mut app);
        // (Everything on: its own hidden root too; the choice stays free.)
        let (bad, _) = over_the_choice(&mut app);
        assert!(bad.is_empty(), "{what}: {bad:#?}");
        let fan = app.world().resource::<JunctionBox>().rect.unwrap();
        if let Some(b) = app.world().resource::<RideLineBoxes>().body {
            assert!(!over(b, fan), "{what}: {b:?} {fan:?}");
        }
    }
    // A window with a sheet over nearly all of it, then without.
    let mut app = full_app(1280.0, 720.0, 1.0);
    app.insert_resource(line(true, false));
    let sheet = app
        .world_mut()
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(96),
                height: percent(96),
                left: percent(2),
                top: percent(2),
                ..default()
            },
            BackgroundColor(Color::BLACK),
        ))
        .id();
    long(&mut app);
    assert_eq!(under(&mut app).0, None);
    assert_eq!(
        *app.world().resource::<RideLineBoxes>(),
        RideLineBoxes::default(),
        "what is not seen takes no press"
    );
    app.world_mut().entity_mut(sheet).despawn();
    long(&mut app);
    assert!(under(&mut app).0.is_some());
    // Steady: it stays where it is while its place is free.
    let at = under(&mut app).0;
    for _ in 0..60 {
        app.update();
        assert_eq!(under(&mut app).0, at);
    }
    // Gone with its line.
    app.insert_resource(RideLineView(None));
    app.update();
    app.update();
    assert_eq!(under(&mut app).0, None);
    assert_eq!(app.world().resource::<RideLineBoxes>().body, None);
}

/// An open page of the menu that fills the window: the line stands on its
/// empty ground, beside the title, on none of its texts and rows. (It was not
/// seen there at all.)
#[test]
fn over_a_page_that_fills_the_window_it_is_seen() {
    for (w, h) in [(1920.0, 1080.0), (1440.0, 1080.0), (2560.0, 1080.0)] {
        for finger in [false, true] {
            let what = format!("{w}x{h} finger {finger}");
            let mut app = full_app(w, h, 1.0);
            app.insert_resource(line(true, finger));
            app.insert_resource(crate::menu::MenuView {
                open: true,
                title: "Voice".into(),
                text: vec!["Who hears you, and whom you hear: a long line.".into(); 3],
                items: (0..7).map(|i| format!("Row {i}:  < value >")).collect(),
                hint: "Up/Down move   Enter/A select   Esc/B back".into(),
                ..default()
            });
            long(&mut app);
            let world = app.world_mut();
            let panel = world
                .query_filtered::<Entity, With<crate::menu::MenuPanel>>()
                .single(world)
                .unwrap();
            let (at, bad) = under(&mut app);
            assert!(at.is_some(), "{what}: not seen");
            let title = format!("{:?}", Some("Voice"));
            // (What lies behind the page's veil is not looked at.)
            let world = app.world();
            let page = family(world, world.get::<ChildOf>(panel).unwrap().parent());
            let of_page = |b: &str| page.iter().any(|e| b.starts_with(&format!("{e} ")));
            let bad: Vec<_> = (bad.iter())
                .filter(|b| of_page(b))
                .filter(|b| !b.starts_with(&format!("{panel} ")) && !b.contains(&title))
                .collect();
            assert!(bad.is_empty(), "{what}: {bad:#?}");
        }
    }
}
