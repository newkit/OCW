//! Nothing covers the choice at a junction, on any screen (spec 2.2.1 *The
//! junction choice is never covered*): the whole HUD with the real layout
//! and every part of it on at once. The parts are not named here: every UI
//! node in the tree is looked at, and every hidden one is switched on.

use bevy::ecs::entity::EntityHashSet;
use bevy::ui::UiSystems;

use super::*;
use crate::ExitView;
use crate::junction::{FanGeometry, Overlay, fan_slots};
use crate::junction_clear::{JunctionBox, JunctionPart, MadeWay, StripText};
use crate::menu::{InputContext, MenuView};

/// Phones from the smallest, tablets and desktop windows: CSS px and device
/// pixels per CSS px. 430 × 731 is the iPhone of 2026-12-26 with Firefox's
/// bars.
const SCREENS: [(f32, f32, f32); 8] = [
    (320.0, 568.0, 2.0),
    (360.0, 640.0, 2.0),
    (390.0, 844.0, 3.0),
    (430.0, 731.0, 3.0),
    (768.0, 1024.0, 2.0),
    (1024.0, 1366.0, 2.0),
    (1280.0, 720.0, 1.0),
    (1920.0, 1080.0, 1.0),
];

fn sizes() -> impl Iterator<Item = (f32, f32, f32)> {
    SCREENS.into_iter().flat_map(|(w, h, d)| {
        // As held, turned, and a phone turned between its notch and the
        // mirror of it.
        let notch = (w.min(h) < 500.0).then_some((h - 118.0, w - 21.0, d));
        [Some((w, h, d)), Some((h, w, d)), notch]
            .into_iter()
            .flatten()
    })
}

fn junction(exits: usize) -> crate::JunctionView {
    let angles: &[f64] = match exits {
        2 => &[-90.0, 0.0],
        3 => &[-90.0, 0.0, 90.0],
        4 => &[-90.0, -45.0, 0.0, 90.0],
        5 => &[-90.0, -45.0, 0.0, 45.0, 90.0],
        _ => &[-135.0, -90.0, -45.0, 0.0, 90.0, 180.0],
    };
    crate::JunctionView {
        distance_m: 85.0,
        exits: angles
            .iter()
            .map(|a| ExitView {
                angle_deg: *a,
                name: "Carretera General del Norte".into(),
                dead_end: false,
                unpaved: true,
                steep: true,
                not_built: false,
            })
            .collect(),
        selected: 0,
        default: 1,
        locked: false,
        route: Some(1),
    }
}

/// The app with every HUD plugin that runs without a renderer.
fn full_app(w: f32, h: f32, dpr: f32) -> App {
    let mut view = crate::status_line::tests::full_view();
    view.route = crate::navi_screens::tests::climb_route(2000.0, 0.076);
    view.riders[0].state.distance = 1200.0;
    app_with(w, h, dpr, view, |app| {
        app.add_plugins((
            crate::event_hud::EventHudPlugin,
            crate::workout::WorkoutPanelPlugin,
            crate::voice::VoiceHudPlugin,
            crate::damage_hud::DamageHudPlugin,
            crate::aids_hud::AidsHudPlugin,
            crate::inspect_hud::InspectHudPlugin,
            crate::menu::MenuPlugin,
        ));
    })
}

#[derive(Resource)]
struct EverythingOn;

/// Switches on whatever the HUD has, each frame before the layout: shown,
/// with a text where it has none. (Not the menu's own tree.)
#[allow(clippy::type_complexity)] // a Bevy system
fn everything_on(
    mut nodes: Query<(Entity, &mut Node, &mut Visibility, Option<&mut Text>)>,
    parents: Query<&ChildOf>,
    not: Query<
        (),
        Or<(
            With<JunctionPart>,
            With<crate::junction_clear::OpenedOverRide>,
        )>,
    >,
) {
    for (e, mut n, mut v, text) in &mut nodes {
        if std::iter::once(e)
            .chain(parents.iter_ancestors(e))
            .any(|a| not.contains(a))
        {
            continue;
        }
        if n.display == Display::None {
            n.display = Display::Flex;
        }
        if *v == Visibility::Hidden {
            *v = Visibility::Inherited;
        }
        if let Some(mut t) = text
            && t.0.is_empty()
        {
            t.0 = "Something to say here".into();
        }
    }
}

fn with_everything_on(app: &mut App) {
    app.insert_resource(EverythingOn).add_systems(
        PostUpdate,
        everything_on
            .before(UiSystems::Prepare)
            .before(UiSystems::Content)
            .run_if(resource_exists::<EverythingOn>),
    );
}

fn family(world: &World, root: Entity) -> EntityHashSet {
    let mut out = EntityHashSet::default();
    let mut stack = vec![root];
    while let Some(e) = stack.pop() {
        out.insert(e);
        stack.extend(world.get::<Children>(e).iter().flat_map(|c| c.iter()));
    }
    out
}

/// Every drawn node over the fan's box or the exit keys above it, but for
/// the choice's own; and how many nodes are drawn at all.
fn over_the_choice(app: &mut App) -> (Vec<String>, usize) {
    let world = app.world_mut();
    let fan = world
        .query_filtered::<Entity, With<Overlay>>()
        .single(world)
        .unwrap();
    let mut q = world.query::<(
        Entity,
        &ComputedNode,
        &UiGlobalTransform,
        &InheritedVisibility,
    )>();
    let mut texts_out = world.query::<&Text>();
    let world = app.world();
    let own = family(world, fan);
    let mut choice = vec![
        q.get(world, fan)
            .map(|(_, c, t, v)| {
                assert!(v.get(), "no fan");
                rect(c, t)
            })
            .unwrap(),
    ];
    for e in &own {
        if texts_out.get(world, *e).is_ok_and(|t| !t.0.is_empty())
            && let Ok((_, c, t, v)) = q.get(world, *e)
            && v.get()
        {
            choice.push(rect(c, t));
        }
    }
    let mut n = 0;
    let bad = q
        .iter(world)
        .filter(|(e, c, _, v)| {
            let drawn = v.get() && c.size().min_element() > 0.0 && !own.contains(e);
            n += usize::from(drawn);
            let says = |e: Entity| {
                world.get::<Text>(e).is_some_and(|t| !t.0.is_empty())
                    || world.get::<TextSpan>(e).is_some_and(|t| !t.0.is_empty())
            };
            let paint = world
                .get::<BackgroundColor>(*e)
                .is_some_and(|b| b.0.alpha() > 0.0)
                || world.get::<Text>(*e).is_some() && family(world, *e).into_iter().any(says)
                || world.get::<ImageNode>(*e).is_some()
                || world.get::<BackgroundGradient>(*e).is_some()
                || world
                    .get::<BoxShadow>(*e)
                    .is_some_and(|s| s.iter().any(|s| s.color.alpha() > 0.0))
                || world
                    .get::<Outline>(*e)
                    .is_some_and(|o| o.color.alpha() > 0.0)
                || (c.border.min_inset + c.border.max_inset).max_element() > 0.0
                    && world
                        .get::<BorderColor>(*e)
                        .is_some_and(|b| b.top.alpha().max(b.left.alpha()) > 0.0);
            drawn && paint
        })
        .filter(|(_, c, t, _)| choice.iter().any(|f| over(rect(c, t), *f)))
        .map(|(e, c, t, _)| {
            format!(
                "{e} {:?} at {:?}, {:?}",
                world.get::<Name>(e),
                rect(c, t),
                world.get::<Text>(e).map(|t| t.0.clone())
            )
        })
        .collect();
    (bad, n)
}

/// Every screen, both hands, the HUD's sizes, two to six exits, by touch
/// and with a keyboard, with every part of the HUD switched on at once:
/// nothing is drawn over the fan or its keys. (Without
/// `junction_clear::clear_the_choice` this fails on every screen.)
#[test]
fn nothing_covers_the_choice_with_everything_on() {
    for (i, (w, h, dpr)) in sizes().enumerate() {
        let mut app = full_app(w, h, dpr);
        with_everything_on(&mut app);
        for case in 0..6 {
            // Two hands × touch or keys, the sizes and exits in turn.
            let left_handed = case % 2 == 1;
            let touch = case % 3 != 2;
            let exits = 2 + (case + i) % 5;
            let size = [0.75, 1.0, 1.25, 1.5][(case + i) % 4];
            *app.world_mut().resource_mut::<TouchHud>() = TouchHud {
                left_handed,
                console: Some(false),
                devices: true,
                here: true,
                ..touch_hud(touch, true)
            };
            app.world_mut().resource_mut::<crate::hud_fit::HudSize>().0 = size;
            app.world_mut().resource_mut::<RideView>().junction = Some(junction(exits));
            settle(&mut app);
            for _ in 0..3 {
                app.update();
                let (bad, drawn) = over_the_choice(&mut app);
                let what =
                    format!("{w}×{h} left {left_handed} touch {touch} ×{size}, {exits} exits");
                assert!(bad.is_empty(), "{what}: {bad:#?}");
                assert!(drawn > 10, "{what}: only {drawn} nodes drawn");
                let b = app.world().resource::<JunctionBox>();
                assert!(b.rect.is_some() && b.aside > 0, "{what}: {b:?}");
            }
        }
    }
}

/// An ordinary ride loses nothing it needs at a junction: the status line,
/// the navi or its slim bar and (by touch) the steering stay, the fan keeps
/// its place, and all is back when the junction is past.
#[test]
fn an_ordinary_ride_keeps_its_hud_at_a_junction() {
    for (w, h, dpr) in sizes() {
        for touch in [true, false] {
            let what = format!("{w}×{h} touch {touch}");
            let mut app = full_app(w, h, dpr);
            *app.world_mut().resource_mut::<TouchHud>() = touch_hud(touch, false);
            settle(&mut app);
            let drawn = |app: &mut App| -> EntityHashSet {
                let world = app.world_mut();
                let mut q = world.query::<(Entity, &InheritedVisibility, &ComputedNode)>();
                q.iter(world)
                    .filter(|(_, v, _)| v.get())
                    .map(|(e, ..)| e)
                    .collect()
            };
            let before = drawn(&mut app);
            app.world_mut().resource_mut::<RideView>().junction = Some(junction(3));
            settle(&mut app);
            settle(&mut app);
            let (bad, _) = over_the_choice(&mut app);
            assert!(bad.is_empty(), "{what}: {bad:#?}");
            let fan = app.world().resource::<JunctionBox>().rect;
            let status = {
                let world = app.world_mut();
                let mut q = world.query_filtered::<&InheritedVisibility, With<HudTopPanel>>();
                q.single(world).unwrap().get()
            };
            // (A keyboard's exit keys above the fan of a window 300 px high
            // reach up to it.)
            assert!(
                status || (!touch && h < 320.0),
                "{what}: the status line went"
            );
            // An upright phone from 375 px on has the elevation profile
            // beside the arrows too, a window from 1000 px on as well.
            // (Between them the arrows stay in the middle, so the navi
            // keeps its map, and the profile makes way.)
            if (h > w && (375.0..500.0).contains(&w)) || w >= 1000.0 {
                let world = app.world_mut();
                let mut q =
                    world.query_filtered::<&InheritedVisibility, With<crate::hud::ProfilePanel>>();
                assert!(q.single(world).unwrap().get(), "{what}: no profile");
            }
            for _ in 0..4 {
                app.update();
                assert_eq!(app.world().resource::<JunctionBox>().rect, fan, "{what}");
            }
            app.world_mut().resource_mut::<RideView>().junction = None;
            settle(&mut app);
            assert_eq!(*app.world().resource::<JunctionBox>(), default(), "{what}");
            assert_eq!(drawn(&mut app), before, "{what}: not all is back");
        }
    }
}

/// A part nobody has thought of, put right over the arrows by a system that
/// knows nothing of the rule, is hidden from its first frame, whole, and is
/// back with its hidden child still hidden; a screen of its own stays.
#[test]
fn a_new_part_makes_way_by_itself() {
    let mut app = full_app(430.0, 731.0, 3.0);
    app.world_mut().resource_mut::<RideView>().junction = Some(junction(3));
    settle(&mut app);
    let new = app
        .world_mut()
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: percent(10),
                right: percent(10),
                bottom: px(60),
                height: px(50),
                ..default()
            },
            BackgroundColor(Color::BLACK),
        ))
        .with_children(|p| {
            p.spawn(Text::new("Something new"));
            p.spawn((Text::new("not now"), Visibility::Hidden));
        })
        .id();
    let screen = app
        .world_mut()
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(100),
                height: percent(100),
                ..default()
            },
            BackgroundColor(Color::BLACK),
        ))
        .with_child(Text::new("Loading"))
        .id();
    let seen = |app: &App, e: Entity| -> Vec<bool> {
        std::iter::once(e)
            .chain(app.world().get::<Children>(e).unwrap().iter())
            .map(|e| app.world().get::<InheritedVisibility>(e).unwrap().get())
            .collect()
    };
    app.update();
    assert_eq!(seen(&app, new), [false; 3]);
    assert!(app.world().resource::<MadeWay>().contains(new));
    assert_eq!(seen(&app, screen), [true; 2]);
    app.world_mut().entity_mut(screen).despawn();
    app.world_mut().resource_mut::<RideView>().junction = None;
    app.update();
    app.update();
    assert_eq!(seen(&app, new), [true, true, false]);
}

/// Whatever a node draws with counts: words only in the text's spans, a
/// shadow, a gradient, an outline (also one that only reaches over from
/// beside the arrows) – and nothing that draws nothing.
#[test]
fn every_way_to_draw_makes_way() {
    let mut app = full_app(430.0, 731.0, 3.0);
    app.world_mut().resource_mut::<RideView>().junction = Some(junction(3));
    settle(&mut app);
    let (fan, k) = (
        app.world().resource::<JunctionBox>().rect.unwrap(),
        app.world().resource::<UiScale>().0,
    );
    let red = Color::srgb(0.8, 0.0, 0.0);
    // (In UI px, over the middle of the arrows, or right above their box.)
    let node = |above: f32| Node {
        position_type: PositionType::Absolute,
        left: px(fan.center().x / k - 30.0),
        top: px(if above > 0.0 {
            fan.min.y / k - 20.0 - above
        } else {
            fan.center().y / k
        }),
        width: px(60),
        height: px(20),
        ..default()
    };
    let world = app.world_mut();
    let spans = world.spawn((node(0.0), Text::new(""))).id();
    world.entity_mut(spans).with_child(TextSpan::new("12 km/h"));
    let hollow = world.spawn((node(0.0), Text::new(""))).id();
    world.entity_mut(hollow).with_child(TextSpan::new(""));
    let shadow = |c| BoxShadow::new(c, px(0), px(2), px(0), px(6));
    let gradient = LinearGradient::to_right(vec![red.into(), Color::BLACK.into()]);
    let way = [
        spans,
        world.spawn((node(0.0), shadow(red))).id(),
        world
            .spawn((node(0.0), BackgroundGradient::from(gradient)))
            .id(),
        world
            .spawn((node(0.0), Outline::new(px(2), px(0), red)))
            .id(),
        world
            .spawn((node(4.0), Outline::new(px(4), px(4), red)))
            .id(),
    ];
    let stay = [
        hollow,
        world.spawn((node(0.0), shadow(Color::NONE))).id(),
        world
            .spawn((node(0.0), Outline::new(px(2), px(0), Color::NONE)))
            .id(),
        world
            .spawn((node(4.0), Outline::new(px(2), px(0), red)))
            .id(),
    ];
    app.update();
    let made_way = app.world().resource::<MadeWay>();
    for (i, e) in way.into_iter().enumerate() {
        assert!(made_way.contains(e), "{i} stays over the arrows");
    }
    for (i, e) in stay.into_iter().enumerate() {
        assert!(!made_way.contains(e), "{i} went for nothing");
    }
    let (bad, _) = over_the_choice(&mut app);
    assert!(bad.is_empty(), "{bad:#?}");
}

/// The menu, opened on purpose, stays over the junction, and a line at the
/// lower edge that nothing covers says which way the ride takes; it goes
/// with the menu.
#[test]
fn the_open_menu_names_the_junction_it_hides() {
    for (w, h, dpr) in sizes() {
        let what = format!("{w}×{h}");
        let mut app = full_app(w, h, dpr);
        app.world_mut().resource_mut::<RideView>().junction = Some(junction(3));
        settle(&mut app);
        assert!(boxes_of_strip(&mut app).is_empty(), "{what}");
        app.world_mut().resource_mut::<MenuView>().open = true;
        app.insert_resource(InputContext::Menu);
        settle(&mut app);
        let strip = boxes_of_strip(&mut app);
        let [(said, r)] = &strip[..] else {
            panic!("{what}: {strip:?}")
        };
        assert!(
            said.contains("Carretera") && said.contains("close the menu"),
            "{said}"
        );
        let ui = app.world().resource::<crate::hud_fit::HudLayout>().ui_px;
        assert!(
            inside(*r, Rect::from_corners(Vec2::ZERO, ui), 0.5),
            "{what}: {r:?} of {ui}"
        );
        app.world_mut().resource_mut::<MenuView>().open = false;
        app.insert_resource(InputContext::Ride);
        settle(&mut app);
        assert!(boxes_of_strip(&mut app).is_empty(), "{what}");
    }
}

fn boxes_of_strip(app: &mut App) -> Vec<(String, Rect)> {
    let world = app.world_mut();
    let mut q =
        world.query_filtered::<(&Text, &ComputedNode, &UiGlobalTransform), With<StripText>>();
    q.iter(world)
        .filter(|(_, c, _)| c.size().x > 0.5)
        .map(|(t, c, g)| (t.0.clone(), rect(c, g)))
        .collect()
}

/// The point a finger aims at on each drawn arrow is that arrow for the
/// touch's own geometry, on every screen and for two to six exits.
#[test]
fn every_arrow_s_middle_is_in_the_fan() {
    for (w, h, dpr) in sizes() {
        let mut app = full_app(w, h, dpr);
        for exits in 2..=6 {
            let j = junction(exits);
            app.world_mut().resource_mut::<RideView>().junction = Some(j.clone());
            settle(&mut app);
            let fan = app.world().resource::<JunctionBox>().fan.unwrap();
            let g = FanGeometry::of_box(fan);
            let angles: Vec<f64> = j.exits.iter().map(|e| e.angle_deg).collect();
            for slot in fan_slots(&angles) {
                assert!(fan.contains(g.on_arm(slot)), "{w}×{h} {exits}: {slot}");
            }
        }
    }
}

#[path = "ride_line_tests.rs"]
mod ride_line_tests;
